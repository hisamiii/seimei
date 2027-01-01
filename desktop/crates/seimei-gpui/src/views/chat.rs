//! Chat and Trajectory lanes, compacted timeline, cards (approval, secret, worker, artifact, file/audio),
//! floating slash menu, composer dock (paste/drop/pending), dictation bar, and voice callbar.

use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use gpui::prelude::*;
use gpui::{
    Animation, AnimationExt, AnyElement, Context, Div, ElementId, ExternalPaths, Focusable, FontWeight, KeyDownEvent,
    MouseButton, MouseDownEvent, SharedString, Window, div, px,
};
use seimei_client::format::{clock_local, format_bytes, now_ms, now_secs, phase_ms, shape_of};
use seimei_client::models::{EventRecord, LiveStream, is_quick_stream};
use serde_json::Value;

use crate::app::{SeimeiApp, local_image_api_path};
use crate::assets::{Icon, icon};
use crate::components::markdown::render_markdown;
use crate::components::widgets::{
    apply_stateful_group_radii, count_badge, filled_pill, icon_btn, text_btn, tonal_pill,
};
use crate::motion::{
    effects_fast, effects_slow, fade_in_fast_animation, flash_intensity, flash_ring_animation, is_reduced_motion,
    pulse_opacity, pulse_repeat_animation, rise_enter_animation, spatial_fast, spring_standard_eval, stop_in_animation,
};
use crate::shapes::{animated_chevron, morph_loader, pulsing_dots, shaped_badge};
use crate::state::{ChatLane, MessageContextMenu, OffscreenPing, PendingMessage, QuoteReply};
use crate::theme::{
    AlphaExt, M3Shape, SeimeiTheme, mono_font, state_layer_hover, state_layer_press, tabular_font, tabular_mono_font,
};

use timeline::{
    ActivityEntry, ActivityGroup, ReducedTimeline, TimelineItem, ToolCallRow, TraceEntry, TurnTraceData,
    live_insert_index, reduce_timeline,
};

type EventIdPair = (Option<u64>, Option<u64>);

const KEEP_FILE_SECS: f64 = 30.0 * 86400.0;
const MAX_DOM_ITEMS: usize = 600;
const TRIM_TARGET_ITEMS: usize = 450;
const VIRT_MIN_ITEMS: usize = 18;
const VIRT_ITEM_GAP: f32 = 14.0;
const VIRT_DEFAULT_ITEM_H: f32 = 96.0;
const VIRT_OVERSCAN_PX: f32 = 650.0;

#[derive(Default)]
struct VirtHeightCache {
    events_rev: u64,
    width_bucket: u32,
    heights: Vec<f32>,
}

impl VirtHeightCache {
    fn sync(&mut self, events_rev: u64, width_bucket: u32, count: usize) {
        if self.events_rev != events_rev || self.width_bucket != width_bucket || self.heights.len() != count {
            self.events_rev = events_rev;
            self.width_bucket = width_bucket;
            self.heights.clear();
            self.heights.resize(count, VIRT_DEFAULT_ITEM_H);
        }
    }

    /// Computes `(start_slot, end_slot, top_pad, bot_pad)` for the visible scroll range plus overscan.
    fn window_for(&self, scroll_y: f32, vp_h: f32, pinned_tail: bool) -> (usize, usize, f32, f32) {
        let n = self.heights.len();
        if n <= VIRT_MIN_ITEMS {
            return (0, n, 0.0, 0.0);
        }
        let (start, end) = if vp_h <= 1.0 && pinned_tail {
            (n.saturating_sub(VIRT_MIN_ITEMS), n)
        } else {
            let eff_vp = if vp_h > 1.0 { vp_h } else { 800.0 };
            let min_y = (scroll_y - VIRT_OVERSCAN_PX).max(0.0);
            let max_y = scroll_y + eff_vp + VIRT_OVERSCAN_PX;
            let mut y = 0.0_f32;
            let mut first = n;
            let mut last = 0usize;
            for (i, &h) in self.heights.iter().enumerate() {
                let top = y;
                let bot = top + h;
                if bot >= min_y && top <= max_y {
                    if first == n {
                        first = i;
                    }
                    last = i + 1;
                }
                y = bot + VIRT_ITEM_GAP;
            }
            if first >= last {
                if pinned_tail { (n.saturating_sub(VIRT_MIN_ITEMS), n) } else { (0, VIRT_MIN_ITEMS.min(n)) }
            } else {
                (first, last)
            }
        };

        let top_pad: f32 =
            if start > 0 { self.heights[..start].iter().sum::<f32>() + (start as f32) * VIRT_ITEM_GAP } else { 0.0 };
        let bot_count = n.saturating_sub(end);
        let bot_pad: f32 = if bot_count > 0 {
            self.heights[end..].iter().sum::<f32>() + (bot_count as f32) * VIRT_ITEM_GAP
        } else {
            0.0
        };
        (start, end, top_pad, bot_pad)
    }
}

#[derive(Clone, PartialEq, Eq)]
struct TimelineCacheKey {
    events_rev: u64,
    len: usize,
    is_traj: bool,
    busy: bool,
    day_bucket: i64,
}

type TimelineCacheEntry = (TimelineCacheKey, Arc<ReducedTimeline>);

static TIMELINE_CACHE: OnceLock<Mutex<Option<TimelineCacheEntry>>> = OnceLock::new();

thread_local! {
    static CHAT_ITEM_BOUNDS: RefCell<HashMap<u64, (f32, f32)>> = RefCell::new(HashMap::new());
    static TRAJ_ITEM_BOUNDS: RefCell<HashMap<u64, (f32, f32)>> = RefCell::new(HashMap::new());
    static CHAT_VIRT: RefCell<VirtHeightCache> = RefCell::new(VirtHeightCache::default());
    static TRAJ_VIRT: RefCell<VirtHeightCache> = RefCell::new(VirtHeightCache::default());
}

/// Returns the last prepainted `(top, bottom)` Y span in scroll-content coordinates for `event_id`.
pub(crate) fn item_content_bounds(is_traj: bool, event_id: u64) -> Option<(f32, f32)> {
    let slot = if is_traj { &TRAJ_ITEM_BOUNDS } else { &CHAT_ITEM_BOUNDS };
    slot.with(|m| m.borrow().get(&event_id).copied())
}

fn timeline_item_event_ids(item: &TimelineItem) -> (Option<u64>, Option<u64>) {
    match item {
        TimelineItem::User { event, .. } => (Some(event.id), None),
        TimelineItem::Assistant { event, root_id, .. } => (Some(event.id), (*root_id != event.id).then_some(*root_id)),
        TimelineItem::Activity(group) => (Some(group.id), None),
        TimelineItem::Approval(ev) => (Some(ev.id), None),
        TimelineItem::Worker { event, .. } => (Some(event.id), None),
        TimelineItem::Artifact(ev) | TimelineItem::Image(ev) | TimelineItem::File(ev) | TimelineItem::Hop(ev) => {
            (Some(ev.id), None)
        }
        TimelineItem::TrajectoryFold { first_id, .. } => (Some(*first_id), None),
        TimelineItem::DayDivider(_) | TimelineItem::Trigger { .. } | TimelineItem::SystemNote { .. } => (None, None),
    }
}

fn cached_reduce_timeline(
    events: &[EventRecord],
    events_rev: u64,
    is_traj: bool,
    brand: &str,
    now: f64,
    busy: bool,
) -> Arc<ReducedTimeline> {
    let key =
        TimelineCacheKey { events_rev, len: events.len(), is_traj, busy, day_bucket: (now / 3600.0).floor() as i64 };
    if let Ok(guard) = TIMELINE_CACHE.get_or_init(Default::default).lock()
        && let Some((k, v)) = guard.as_ref()
        && *k == key
    {
        return v.clone();
    }
    let built = Arc::new(reduce_timeline(events, is_traj, brand, now, busy));
    if let Ok(mut guard) = TIMELINE_CACHE.get_or_init(Default::default).lock() {
        *guard = Some((key, built.clone()));
    }
    built
}

/// Trims timelines beyond `MAX_DOM_ITEMS` down to `TRIM_TARGET_ITEMS` while retaining any open approval/asking cards
fn trim_timeline_indices(items: &[TimelineItem], outcomes: &std::collections::HashMap<String, Value>) -> Vec<usize> {
    if items.len() <= MAX_DOM_ITEMS {
        return (0..items.len()).collect();
    }
    let cutoff = items.len().saturating_sub(TRIM_TARGET_ITEMS);
    let mut keep = Vec::with_capacity(TRIM_TARGET_ITEMS + 16);
    for (idx, item) in items.iter().enumerate() {
        if idx >= cutoff {
            keep.push(idx);
            continue;
        }
        let is_open_card = match item {
            TimelineItem::Approval(ev) => {
                let aid = ev.str_field("aid").unwrap_or("");
                let settled = (!aid.is_empty() && outcomes.contains_key(aid))
                    || ev.str_field("status").is_some()
                    || ev.str_field("decision").is_some();
                !settled
            }
            TimelineItem::Worker { event, asking_settled_label } => {
                let st = event.str_field("state").or_else(|| event.str_field("event")).unwrap_or("");
                st == "asking" && asking_settled_label.is_none()
            }
            _ => false,
        };
        if is_open_card {
            keep.push(idx);
        }
    }
    keep
}

/// Window-aware Chat/Trajectory renderer supporting live composer focus-ring detection
pub fn render_chat_or_trajectory_with_window(
    app: &SeimeiApp,
    is_traj: bool,
    window: Option<&Window>,
    cx: &mut Context<SeimeiApp>,
) -> Div {
    let t = &app.theme;
    let now = now_secs();
    let reduced_motion = is_reduced_motion();
    app.sync_composer_placeholder(cx);

    let offline = !app.state.online && !app.state.connecting;
    let away_elapsed_ms = app.state.away_since_ms.map(|s| now_ms().saturating_sub(s)).unwrap_or(0);
    let show_away_banner = offline && away_elapsed_ms >= 4000;

    let scroll_key = if is_traj { crate::smooth_scroll::TRAJ } else { crate::smooth_scroll::CHAT };
    let scroll_handle = if is_traj { &app.traj_scroll } else { &app.chat_scroll };
    crate::smooth_scroll::track(scroll_key, scroll_handle);
    let wheel_handle = scroll_handle.clone();
    let mut scroll_col = div()
        .id(if is_traj { "traj-scroll" } else { "chat-scroll" })
        .track_scroll(scroll_handle)
        .on_scroll_wheel(cx.listener(move |app, ev, window, cx| {
            crate::smooth_scroll::on_wheel(scroll_key, &wheel_handle, ev, window, cx);
            app.sync_chat_scroll_pin(is_traj, cx);
        }))
        .flex_1()
        .min_h_0()
        .overflow_y_scroll()
        .flex()
        .flex_col()
        .px(px(16.0))
        .pt(px(12.0))
        .pb(px(48.0));

    let has_live_in_lane =
        app.state.live_streams.iter().any(|(_, ls)| !ls.text.trim().is_empty() && ls.is_trajectory() == is_traj);

    if app.state.connecting && app.state.events.is_empty() {
        scroll_col = scroll_col.child(
            div()
                .w_full()
                .min_h(px(360.0))
                .flex_1()
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap(px(12.0))
                .child(morph_loader(48.0, t.primary_container, t.primary, app.freeze_motion))
                .child(div().text_size(px(14.0)).text_color(t.text_3).child("Connecting\u{2026}")),
        );
    } else if offline && app.state.events.is_empty() {
        scroll_col = scroll_col.child(render_away_card(app, cx));
    } else {
        let mut thread = div()
            .id(ElementId::Name(SharedString::from(format!("chat-thread-{}", u8::from(is_traj)))))
            .w_full()
            .max_w(px(720.0))
            .min_w_0()
            .flex_shrink_0()
            .mx_auto()
            .flex()
            .flex_col()
            .gap(px(14.0))
            .opacity(if offline { 0.45 } else { 1.0 });
        if !reduced_motion {
            thread = thread.transitions(|tr| tr.opacity(effects_slow()));
        }

        if show_away_banner {
            thread = thread.child(render_away_banner(app, cx));
        }

        // Pagination: "Load earlier" pill when older history exists
        let first_id = app.state.events.iter().filter(|e| e.id > 0).map(|e| e.id).min();
        if app.state.chat_has_more && first_id.is_some_and(|id| id > 1) {
            let loading = app.state.chat_loading_earlier;
            let mut btn = tonal_pill(
                if is_traj { "traj-load-earlier" } else { "chat-load-earlier" },
                if loading { "Loading\u{2026}" } else { "Load earlier" },
                t,
            )
            .self_center()
            .h(px(36.0))
            .px(px(18.0));
            if loading {
                btn = btn.opacity(0.6);
            } else {
                btn = btn.on_click(cx.listener(move |app, _, _, cx| {
                    app.load_earlier_chat(is_traj, cx);
                }));
            }
            thread = thread.child(btn);
        }

        let reduced = cached_reduce_timeline(
            &app.state.events,
            app.state.events_rev,
            is_traj,
            &app.state.brand,
            now,
            app.state.session.busy,
        );
        let visible_indices = trim_timeline_indices(&reduced.items, &app.state.approval_outcomes);

        let pending_visible: Vec<&PendingMessage> = if is_traj || app.state.pending_messages.is_empty() {
            Vec::new()
        } else {
            let arrived_cids: std::collections::HashSet<&str> =
                app.state.events.iter().filter_map(|e| e.cid.as_deref()).collect();
            app.state.pending_messages.iter().filter(|p| !arrived_cids.contains(p.cid.as_str())).collect()
        };

        // Live streams by render position: hoisted above a user item (visible slot), above the
        // pending bubbles, or last. Filled once the scroll window is known.
        let mut live_top: Vec<(&String, &LiveStream)> = Vec::new();
        let mut live_in: Vec<(usize, &String, &LiveStream)> = Vec::new();
        let mut live_before_pending: Vec<(&String, &LiveStream)> = Vec::new();
        let mut live_bottom: Vec<(&String, &LiveStream)> = Vec::new();

        if visible_indices.is_empty() && !has_live_in_lane && pending_visible.is_empty() {
            if is_traj {
                thread = thread.child(
                    div()
                        .w_full()
                        .min_h(px(300.0))
                        .flex()
                        .items_center()
                        .justify_center()
                        .text_size(px(14.0))
                        .text_color(t.text_3)
                        .child("Nothing yet"),
                );
            } else {
                thread = thread.child(render_hello(app));
            }
        } else {
            let flashed = app.active_flash_event_id();
            let newest_id = app.state.last_id;
            let total_vis = visible_indices.len();
            let vp_bounds = scroll_handle.bounds();
            let vp_h: f32 = vp_bounds.size.height.into();
            let vp_w: f32 =
                window.map(|w| f32::from(w.viewport_size().width)).unwrap_or_else(|| vp_bounds.size.width.into());
            // The chat column caps at 720px, so resizes above that width keep text wrapping and heights unchanged.
            let content_w = if vp_w >= crate::app::header::RAIL_BREAKPOINT_PX { vp_w - 280.0 } else { vp_w };
            let width_bucket = (content_w.clamp(0.0, 720.0) / 32.0).round() as u32;
            let scroll_y = f32::from(-scroll_handle.offset().y).max(0.0);
            let virt_slot = if is_traj { &TRAJ_VIRT } else { &CHAT_VIRT };
            let (win_start, win_end, top_pad, bot_pad) = virt_slot.with(|v| {
                let mut cache = v.borrow_mut();
                cache.sync(app.state.events_rev, width_bucket, total_vis);
                cache.window_for(scroll_y, vp_h, app.state.chat_pinned)
            });

            // A stream replying to an earlier user message hoists above the next unanswered one
            // (`liveInsertIndex`); one answering the last user message stays above pending bubbles.
            let last_user_mark = reduced.user_marks.last().map(|m| m.id);
            for (key, stream) in &app.state.live_streams {
                if stream.text.is_empty() || stream.is_trajectory() != is_traj {
                    continue;
                }
                if is_quick_stream(key) {
                    live_bottom.push((key, stream));
                    continue;
                }
                match live_insert_index(&reduced, is_traj, stream.re) {
                    Some(item_idx) => match visible_indices.iter().position(|&vi| vi >= item_idx) {
                        Some(pos) if pos < win_start => live_top.push((key, stream)),
                        Some(pos) if pos < win_end => live_in.push((pos, key, stream)),
                        _ => live_bottom.push((key, stream)),
                    },
                    None if stream.re.is_some() && stream.re == last_user_mark && !pending_visible.is_empty() => {
                        live_before_pending.push((key, stream));
                    }
                    _ => live_bottom.push((key, stream)),
                }
            }

            let all_item_ids: Vec<EventIdPair> =
                visible_indices.iter().map(|&idx| timeline_item_event_ids(&reduced.items[idx])).collect();
            let mut rendered_slots: Vec<(usize, EventIdPair)> = Vec::with_capacity(win_end.saturating_sub(win_start));
            let mut items_col = div().w_full().flex().flex_col().gap(px(VIRT_ITEM_GAP));
            if top_pad > 0.0 {
                items_col = items_col.pt(px(top_pad));
            }
            if bot_pad > 0.0 {
                items_col = items_col.pb(px(bot_pad));
            }
            // Hoisted streams whose target scrolled above the window render at its top. The
            // sentinel slot keeps the prepainted-bounds zip aligned with the column's children.
            for (key, stream) in &live_top {
                rendered_slots.push((usize::MAX, (None, None)));
                items_col = items_col.child(render_live_stream(app, key, stream, is_traj, cx));
            }
            for (slot_idx, &idx) in visible_indices.iter().enumerate().take(win_end).skip(win_start) {
                let item = &reduced.items[idx];
                let item_el = render_timeline_item(app, item, is_traj, flashed, newest_id, reduced_motion, cx);
                let mut row = div().w_full().flex().flex_col().gap(px(VIRT_ITEM_GAP));
                let mut has_live = false;
                for (pos, key, stream) in &live_in {
                    if *pos == slot_idx {
                        row = row.child(render_live_stream(app, key, stream, is_traj, cx));
                        has_live = true;
                    }
                }
                if !has_live {
                    if let Some(el) = item_el {
                        rendered_slots.push((slot_idx, all_item_ids[slot_idx]));
                        items_col = items_col.child(el);
                    }
                    continue;
                }
                let ids = if item_el.is_some() { all_item_ids[slot_idx] } else { (None, None) };
                if let Some(el) = item_el {
                    row = row.child(el);
                }
                rendered_slots.push((slot_idx, ids));
                items_col = items_col.child(row);
            }
            let bounds_handle = scroll_handle.clone();
            items_col = items_col.on_children_prepainted(move |bounds, _, _| {
                let vp_top: f32 = bounds_handle.bounds().origin.y.into();
                let off_y: f32 = bounds_handle.offset().y.into();
                let virt_slot = if is_traj { &TRAJ_VIRT } else { &CHAT_VIRT };
                let heights_snap = virt_slot.with(|v| {
                    let mut cache = v.borrow_mut();
                    for ((slot_idx, _), b) in rendered_slots.iter().zip(bounds.iter()) {
                        if let Some(h) = cache.heights.get_mut(*slot_idx) {
                            let measured = f32::from(b.size.height);
                            if measured > 0.5 {
                                *h = measured;
                            }
                        }
                    }
                    cache.heights.clone()
                });

                let slot = if is_traj { &TRAJ_ITEM_BOUNDS } else { &CHAT_ITEM_BOUNDS };
                slot.with(|m| {
                    let mut map = m.borrow_mut();
                    map.clear();
                    // Populate estimated bounds for off-screen slots so jump-to-event targets remain reachable.
                    let mut est_y = 0.0_f32;
                    for (slot_idx, &(id_a, id_b)) in all_item_ids.iter().enumerate() {
                        let h = heights_snap.get(slot_idx).copied().unwrap_or(VIRT_DEFAULT_ITEM_H);
                        let top = est_y;
                        let bot = top + h;
                        if let Some(id) = id_a
                            && id > 0
                        {
                            map.insert(id, (top, bot));
                        }
                        if let Some(id) = id_b
                            && id > 0
                        {
                            map.insert(id, (top, bot));
                        }
                        est_y = bot + VIRT_ITEM_GAP;
                    }
                    // Overwrite rendered slots with exact prepainted coordinates.
                    for ((_, (id_a, id_b)), b) in rendered_slots.iter().zip(bounds.iter()) {
                        let top = f32::from(b.origin.y) - vp_top - off_y;
                        let bot = top + f32::from(b.size.height);
                        if let Some(id) = *id_a
                            && id > 0
                        {
                            map.insert(id, (top, bot));
                        }
                        if let Some(id) = *id_b
                            && id > 0
                        {
                            map.insert(id, (top, bot));
                        }
                    }
                });
            });
            thread = thread.child(items_col);
        }

        // A stream answering the last user message stays above a newer pending bubble.
        for (key, stream) in &live_before_pending {
            thread = thread.child(render_live_stream(app, key, stream, is_traj, cx));
        }

        // Optimistic pending user bubbles
        for pm in pending_visible {
            thread = thread.child(render_pending_bubble(app, pm, cx));
        }

        // Streaming assistant text from `state.live_streams` (`"main"` + `"q:<id>"` quick replies)
        for (key, stream) in &live_bottom {
            thread = thread.child(render_live_stream(app, key, stream, is_traj, cx));
        }

        // Working indicator: 40px morph_loader, hidden while offline, streaming in lane, or approvals open
        let open_approvals = app.open_approval_count();
        let show_working = app.state.online
            && (app.state.session.busy || app.state.session.quick_busy > 0)
            && !has_live_in_lane
            && open_approvals == 0;
        if show_working {
            thread = thread.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(12.0))
                    .child(morph_loader(40.0, t.primary_container, t.primary, app.freeze_motion))
                    .child(
                        div().text_size(px(14.0)).font_weight(FontWeight::MEDIUM).text_color(t.text_2).child(
                            app.state
                                .session
                                .turn_doing
                                .as_deref()
                                .filter(|s| !s.is_empty())
                                .map(|s| format!("{s}\u{2026}"))
                                .unwrap_or_else(|| "Working\u{2026}".into()),
                        ),
                    ),
            );
        }

        // Shared-axis horizontal slide animation on lane switch., gated by !is_reduced_motion().
        if reduced_motion {
            scroll_col = scroll_col.child(thread);
        } else {
            let dir = app.lane_slide_direction();
            let anim_id = ElementId::Name(SharedString::from(format!(
                "lane-slide-{}-{}",
                u8::from(is_traj),
                app.state.lane_anim_gen
            )));
            scroll_col = scroll_col.child(thread.with_animation(
                anim_id,
                Animation::new(Duration::from_millis(240)).with_easing(spring_standard_eval),
                move |el, delta| {
                    let t_clamped = delta.clamp(0.0, 1.0);
                    let shift = dir * 24.0 * (1.0 - t_clamped);
                    let el = el.opacity((0.35 + 0.65 * t_clamped).min(1.0));
                    if shift.abs() > 0.05 { el.relative().left(px(shift)) } else { el }
                },
            ));
        }
    }

    let bottom_bar = if app.state.voice_call.as_ref().is_some_and(|v| v.active) {
        render_voice_callbar(app, cx)
    } else {
        render_composer_dock(app, window, offline, cx)
    };

    let mut container = div()
        .relative()
        .flex_1()
        .min_h_0()
        .flex()
        .flex_col()
        .on_drop::<ExternalPaths>(cx.listener(|app, paths: &ExternalPaths, _, cx| {
            app.attach_paths(paths.paths().to_vec(), cx);
        }))
        .child(scroll_col)
        .child(bottom_bar);

    // Floating offscreen "updated above" / "task finished" ping pill
    if let Some(ping) = &app.state.offscreen_ping
        && (ping.target_lane == ChatLane::Trajectory) == is_traj
    {
        container = container.child(render_offscreen_ping(ping, t, cx));
    }

    // Floating "Latest" jump button with missed count and unsettled-approval priority
    let (pinned, show_jump) = app.chat_scroll_metrics(is_traj);
    let has_attention = !is_traj && app.newest_unsettled_attention_event_id().is_some();
    if !pinned && (show_jump || app.state.chat_missed > 0) {
        container = container.child(render_latest_jump_button(app.state.chat_missed, has_attention, is_traj, t, cx));
    }

    if app.is_voice_confirm_open() {
        container = container.child(render_voice_confirm_overlay(app, cx));
    }

    container
}

fn render_offscreen_ping(ping: &OffscreenPing, t: &SeimeiTheme, cx: &mut Context<SeimeiApp>) -> Div {
    let target_id = ping.target_event_id;
    let target_lane = if ping.target_lane == ChatLane::Trajectory { "t" } else { "c" };
    let label = ping.label.clone();
    let hover = state_layer_hover(t.on_primary_container, t.primary_container);
    let reduced = is_reduced_motion();
    let mut jump_btn = div()
        .id("offscreen-ping-jump")
        .bg(t.primary_container)
        .flex()
        .items_center()
        .gap(px(6.0))
        .text_size(px(13.0))
        .font_weight(FontWeight::MEDIUM)
        .cursor_pointer()
        .rounded_full()
        .px(px(4.0))
        .hover(move |s| s.bg(hover))
        .on_click(cx.listener(move |app, _, _, cx| {
            app.jump_to_chat_event_in_lane(target_lane, target_id, cx);
        }))
        .child(icon(Icon::ChevronUp, 15.0, t.on_primary_container))
        .child(label);
    if !reduced {
        jump_btn = jump_btn.transitions(|tr| tr.bg(effects_fast()));
    }
    let pill = div()
        .occlude()
        .h(px(36.0))
        .pl(px(14.0))
        .pr(px(4.0))
        .rounded_full()
        .bg(t.primary_container)
        .text_color(t.on_primary_container)
        .shadow_md()
        .flex()
        .items_center()
        .gap(px(6.0))
        .child(jump_btn)
        .child(
            icon_btn("offscreen-ping-dismiss", Icon::Close, 14.0, t.on_primary_container)
                .size(px(28.0))
                .on_click(cx.listener(|app, _, _, cx| app.dismiss_offscreen_ping(cx))),
        )
        .with_animation(
            ElementId::Name(SharedString::from(format!("up-ping-{target_id}"))),
            fade_in_fast_animation(reduced),
            move |el, delta| {
                if reduced {
                    el
                } else {
                    let v = delta.clamp(0.0, 1.0);
                    el.opacity(v).mt(px(-6.0 * (1.0 - v)))
                }
            },
        );
    div().absolute().top(px(10.0)).left_0().right_0().flex().justify_center().child(pill)
}

fn render_latest_jump_button(
    missed: usize,
    attention: bool,
    is_traj: bool,
    t: &SeimeiTheme,
    cx: &mut Context<SeimeiApp>,
) -> Div {
    let bg = if attention { t.warn_container } else { t.container_high };
    let fg = if attention { t.on_warn_container } else { t.text };
    let hover = state_layer_hover(fg, bg);
    let press = state_layer_press(fg, bg);
    let reduced = is_reduced_motion();
    let mut btn = div()
        .id(if is_traj { "traj-jump-latest" } else { "chat-jump-latest" })
        .occlude()
        .h(px(40.0))
        .px(px(14.0))
        .rounded(px(20.0))
        .bg(bg)
        .border_1()
        .border_color(t.outline_variant)
        .text_color(fg)
        .text_size(px(13.0))
        .font_weight(FontWeight::MEDIUM)
        .shadow_md()
        .flex()
        .items_center()
        .gap(px(6.0))
        .cursor_pointer()
        .hover(move |s| s.bg(hover))
        .active(move |s| {
            let s = s.bg(press);
            if reduced { s } else { s.rounded(px(M3Shape::MD)) }
        })
        .on_click(cx.listener(move |app, _, _, cx| {
            app.jump_to_latest_chat(is_traj, cx);
        }))
        .child(icon(Icon::ChevronDown, 16.0, fg))
        .child(if attention { "Needs attention" } else { "Latest" });

    if missed > 0 {
        btn = btn.child(count_badge(missed.min(999) as u32, attention, t));
    }
    if !reduced {
        btn = btn.transitions(|tr| tr.bg(effects_fast()).rounded(spatial_fast()));
    }

    let animated = div().child(btn).with_animation(
        ElementId::Name(SharedString::from(format!("jump-in-{}", u8::from(is_traj)))),
        fade_in_fast_animation(reduced),
        move |el, delta| {
            if reduced {
                el
            } else {
                let v = delta.clamp(0.0, 1.0);
                el.opacity(v).mb(px(-6.0 * (1.0 - v)))
            }
        },
    );

    div().absolute().right(px(20.0)).bottom(px(88.0)).child(animated)
}

pub(crate) fn render_message_context_menu(
    menu: &MessageContextMenu,
    is_traj: bool,
    viewport: gpui::Size<gpui::Pixels>,
    t: &SeimeiTheme,
    cx: &mut Context<SeimeiApp>,
) -> gpui::Stateful<Div> {
    let eid = menu.event_id;
    let text_copy = menu.text.clone();
    let preview: String = menu.text.chars().take(120).collect();
    let preview_side = preview.clone();
    let lane_str = if is_traj { "t" } else { "c" };
    let row_count = 1 + usize::from(menu.can_reply) + usize::from(menu.can_quote_side);
    let menu_w = 196.0;
    let menu_h = 14.0 + row_count as f32 * 40.0;
    let (left, top) = crate::components::widgets::clamp_context_menu_pos(
        menu.x,
        menu.y,
        menu_w,
        menu_h,
        viewport.width.into(),
        viewport.height.into(),
    );
    let hover = state_layer_hover(t.text, t.container_high);

    let mut items = div()
        .w(px(196.0))
        .p(px(6.0))
        .rounded(px(M3Shape::MD))
        .bg(t.container_high)
        .border_1()
        .border_color(t.outline_variant)
        .shadow_lg()
        .flex()
        .flex_col()
        .gap(px(2.0))
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation());

    if menu.can_reply {
        items = items.child(
            div()
                .id("ctx-msg-reply")
                .h(px(38.0))
                .px(px(12.0))
                .rounded(px(M3Shape::SM))
                .hover(move |s| s.bg(hover))
                .flex()
                .items_center()
                .gap(px(10.0))
                .text_size(px(14.0))
                .text_color(t.text)
                .cursor_pointer()
                .on_click(cx.listener(move |app, _, window, cx| {
                    app.state.chat_context_menu = None;
                    app.state.quote =
                        Some(QuoteReply { event_id: eid, preview: preview.clone(), lane: lane_str.into() });
                    app.state.lane = ChatLane::Chat;
                    let focus = app.composer_input.read(cx).focus_handle(cx);
                    window.focus(&focus, cx);
                    cx.notify();
                }))
                .child(icon(Icon::Reply, 17.0, t.text_2))
                .child("Reply"),
        );
    }

    if menu.can_quote_side {
        items = items.child(
            div()
                .id("ctx-msg-side")
                .h(px(38.0))
                .px(px(12.0))
                .rounded(px(M3Shape::SM))
                .hover(move |s| s.bg(hover))
                .flex()
                .items_center()
                .gap(px(10.0))
                .text_size(px(14.0))
                .text_color(t.text)
                .cursor_pointer()
                .on_click(cx.listener(move |app, _, _, cx| {
                    app.state.chat_context_menu = None;
                    app.open_draft_thread(
                        Some(QuoteReply { event_id: eid, preview: preview_side.clone(), lane: lane_str.into() }),
                        cx,
                    );
                }))
                .child(icon(Icon::Thread, 17.0, t.text_2))
                .child("Ask on the side"),
        );
    }

    items = items.child(
        div()
            .id("ctx-msg-copy")
            .h(px(38.0))
            .px(px(12.0))
            .rounded(px(M3Shape::SM))
            .hover(move |s| s.bg(hover))
            .flex()
            .items_center()
            .gap(px(10.0))
            .text_size(px(14.0))
            .text_color(t.text)
            .cursor_pointer()
            .on_click(cx.listener(move |app, _, _, cx| {
                app.state.chat_context_menu = None;
                crate::app::chat_actions::write_clipboard_text(text_copy.clone(), cx);
                app.show_snack("Copied".into(), None, cx);
            }))
            .child(icon(Icon::Copy, 17.0, t.text_2))
            .child("Copy"),
    );

    div()
        .id("chat-ctx-scrim")
        .absolute()
        .inset_0()
        .occlude()
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(|app, _, _, cx| {
                app.state.chat_context_menu = None;
                cx.notify();
            }),
        )
        .on_mouse_down(
            MouseButton::Right,
            cx.listener(|app, _, _, cx| {
                app.state.chat_context_menu = None;
                cx.notify();
            }),
        )
        .child(div().absolute().left(px(left)).top(px(top)).child(items))
}

fn wrap_rise_if_newest(el: Div, event_id: u64, newest_id: u64, reduced_motion: bool) -> AnyElement {
    if reduced_motion || event_id == 0 || event_id != newest_id {
        return el.into_any_element();
    }
    el.with_animation(
        ElementId::Name(SharedString::from(format!("rise-ev-{event_id}"))),
        rise_enter_animation(false),
        |d, delta| {
            let t = delta.clamp(0.0, 1.0);
            d.opacity(t).mt(px(6.0 * (1.0 - t)))
        },
    )
    .into_any_element()
}

/// Shared hover reply button (`.rbtn`) attached to assistant messages, worker `done` reports, and approval cards
fn render_hover_reply_btn(
    id: String,
    group_name: String,
    event_id: u64,
    preview: String,
    t: &SeimeiTheme,
    cx: &mut Context<SeimeiApp>,
) -> gpui::Stateful<Div> {
    let hover = state_layer_hover(t.text_2, t.surface);
    let reduced = is_reduced_motion();
    let el = div()
        .id(ElementId::Name(SharedString::from(id)))
        .absolute()
        .top(px(-4.0))
        .right_0()
        .size(px(32.0))
        .rounded(px(M3Shape::LG))
        .bg(t.surface)
        .border_1()
        .border_color(t.outline)
        .flex()
        .items_center()
        .justify_center()
        .opacity(0.0)
        .group_hover(SharedString::from(group_name), |s| s.opacity(1.0))
        .hover(move |s| s.bg(hover))
        .cursor_pointer()
        .on_click(cx.listener(move |app, _, window, cx| {
            cx.stop_propagation();
            let lane = if app.state.lane == ChatLane::Trajectory { "t" } else { "c" };
            app.state.quote = Some(QuoteReply { event_id, preview: preview.clone(), lane: lane.into() });
            app.state.lane = ChatLane::Chat;
            let focus = app.composer_input.read(cx).focus_handle(cx);
            window.focus(&focus, cx);
            cx.notify();
        }))
        .child(icon(Icon::Reply, 15.0, t.text_2));
    if reduced { el } else { el.transitions(|tr| tr.opacity(effects_fast()).bg(effects_fast())) }
}

fn render_timeline_item(
    app: &SeimeiApp,
    item: &TimelineItem,
    is_traj: bool,
    flashed: Option<u64>,
    newest_id: u64,
    reduced_motion: bool,
    cx: &mut Context<SeimeiApp>,
) -> Option<AnyElement> {
    let t = &app.theme;
    match item {
        TimelineItem::DayDivider(label) => Some(
            div()
                .self_center()
                .text_size(px(12.0))
                .font_weight(FontWeight::MEDIUM)
                .text_color(t.text_3)
                .child(label.clone())
                .into_any_element(),
        ),
        TimelineItem::Trigger { text, .. } => Some(
            div()
                .self_start()
                .text_size(px(12.0))
                .font_weight(FontWeight::MEDIUM)
                .text_color(t.text_3)
                .child(text.clone())
                .into_any_element(),
        ),
        TimelineItem::TrajectoryFold { first_id, goto_id, label } => {
            Some(render_trajectory_fold(*first_id, *goto_id, label, t, cx).into_any_element())
        }
        TimelineItem::User { event, handoff_tag, voiced } => {
            let is_flashed = flashed == Some(event.id);
            let el = render_user_bubble(app, event, *handoff_tag, *voiced, is_flashed, cx);
            Some(wrap_rise_if_newest(el, event.id, newest_id, reduced_motion))
        }
        TimelineItem::Assistant { event, root_id, trace, re_quote, voiced, has_offer, watch_trig } => {
            let is_flashed = flashed == Some(event.id) || flashed == Some(*root_id);
            let el = render_assistant_message(
                app,
                event,
                *root_id,
                trace.as_ref(),
                re_quote.as_ref(),
                *voiced,
                *has_offer,
                watch_trig.as_deref(),
                is_traj,
                is_flashed,
                cx,
            );
            Some(wrap_rise_if_newest(el, event.id, newest_id, reduced_motion))
        }
        TimelineItem::Activity(group) => {
            let el = render_activity_group(app, group, cx);
            Some(wrap_rise_if_newest(el, group.id, newest_id, reduced_motion))
        }
        TimelineItem::Approval(ev) => {
            let group_name = format!("appr-grp-{}", ev.id);
            let preview: String = ev
                .str_field("title")
                .or_else(|| ev.str_field("target"))
                .or_else(|| ev.str_field("detail"))
                .unwrap_or("Approval")
                .chars()
                .take(120)
                .collect();
            let mut wrap = div()
                .group(SharedString::from(group_name.clone()))
                .relative()
                .w_full()
                .child(render_approval_card_with_prefix(app, ev, "chat", cx));
            if ev.id > 0 {
                wrap = wrap.child(render_hover_reply_btn(
                    format!("rbtn-appr-{}", ev.id),
                    group_name,
                    ev.id,
                    preview,
                    t,
                    cx,
                ));
            }
            Some(wrap_rise_if_newest(wrap, ev.id, newest_id, reduced_motion))
        }
        TimelineItem::Worker { event, asking_settled_label } => {
            let el = render_worker_card(app, event, *asking_settled_label, cx);
            Some(wrap_rise_if_newest(div().w_full().flex().flex_col().child(el), event.id, newest_id, reduced_motion))
        }
        TimelineItem::Artifact(ev) => {
            let mut fig = div().w_full().max_w(px(360.0)).flex().flex_col().gap(px(6.0));
            if let Some(sh) = render_sharer(app, ev, "showed you an artifact", cx) {
                fig = fig.child(sh);
            }
            Some(fig.child(render_artifact_card(ev, t, cx)).into_any_element())
        }
        TimelineItem::Image(ev) => Some(render_image_event(app, ev, cx).into_any_element()),
        TimelineItem::File(ev) => Some(render_file_event_interactive(app, ev, cx).into_any_element()),
        TimelineItem::Hop(ev) => {
            let el = render_hop_card(app, ev, cx);
            Some(wrap_rise_if_newest(el, ev.id, newest_id, reduced_motion))
        }
        TimelineItem::SystemNote { text, level, count, handoff, .. } => {
            let color = match level.as_str() {
                "error" => t.error,
                "warn" => t.warn,
                _ => t.text_3,
            };
            let display = if *count > 1 { format!("{text} \u{00D7}{count}") } else { text.clone() };
            let mut el = div()
                .self_center()
                .px(px(if *handoff { 10.0 } else { 0.0 }))
                .py(px(if *handoff { 4.0 } else { 0.0 }))
                .rounded_full()
                .text_size(px(12.0))
                .font_weight(FontWeight::MEDIUM)
                .text_color(color)
                .child(display);
            if *handoff {
                el = el.bg(t.container);
            }
            Some(el.into_any_element())
        }
    }
}

// ---------------------------------------------------------------------------
// Image events & sharer line
// ---------------------------------------------------------------------------

fn render_sharer(app: &SeimeiApp, ev: &EventRecord, what: &str, cx: &mut Context<SeimeiApp>) -> Option<AnyElement> {
    let from = ev.from_str().filter(|s| !s.is_empty())?;
    let t = &app.theme;
    if let Some(wid) = ev.str_field("worker").or_else(|| ev.str_field("worker_id")).filter(|s| !s.is_empty()) {
        let wid_open = wid.to_string();
        return Some(
            div()
                .id(ElementId::Name(SharedString::from(format!("sharer-{}", ev.id))))
                .flex()
                .items_center()
                .gap(px(4.0))
                .text_size(px(12.0))
                .text_color(t.text_3)
                .cursor_pointer()
                .hover(|s| s.text_color(t.primary))
                .on_click(cx.listener(move |app, _, _, cx| {
                    app.open_worker_detail(wid_open.clone(), cx);
                }))
                .child(div().font_weight(FontWeight::SEMIBOLD).text_color(t.text_2).child(from.to_string()))
                .child(what.to_string())
                .into_any_element(),
        );
    }
    Some(div().text_size(px(12.0)).text_color(t.text_3).child(format!("{from} {what}")).into_any_element())
}

pub(crate) fn render_image_event(
    app: &SeimeiApp,
    ev: &EventRecord,
    cx: &mut Context<SeimeiApp>,
) -> gpui::Stateful<Div> {
    let t = &app.theme;
    let file = ev.str_field("file").unwrap_or("").to_string();
    let caption = ev.str_field("caption").or(ev.text.as_deref()).unwrap_or("").to_string();
    let full_path = format!("api/files/{file}");
    let thumb_path = format!("api/files/{file}?w=thumb");
    let cached = app.media.get(&thumb_path).or_else(|| app.media.get(&full_path));

    let (disp_w, disp_h) = match (ev.f64_field("w"), ev.f64_field("h")) {
        (Some(w), Some(h)) if w > 0.0 && h > 0.0 => {
            let scale = (420.0 / w).min(360.0 / h).min(1.0);
            ((w * scale).round() as f32, Some((h * scale).round() as f32))
        }
        _ => (360.0, None),
    };

    let mut card = div()
        .id(ElementId::Name(SharedString::from(format!("img-ev-{}", ev.id))))
        .w(px(disp_w))
        .rounded(px(M3Shape::LG))
        .bg(t.container)
        .overflow_hidden()
        .flex()
        .flex_col()
        .cursor_pointer()
        .on_click(cx.listener(move |app, _, _, cx| {
            cx.stop_propagation();
            app.open_lightbox(full_path.clone(), Some(thumb_path.clone()), cx);
        }));

    let sharer = render_sharer(app, ev, "showed you an image", cx);
    let has_sharer = sharer.is_some();
    if let Some(sh) = sharer {
        card = card.child(div().px(px(12.0)).pt(px(8.0)).pb(px(4.0)).child(sh));
    }

    if let Some(path) = cached {
        let mut img_el = gpui::img(path)
            .w(px(disp_w))
            .max_h(px(360.0))
            .rounded_b(px(M3Shape::LG))
            .when(!has_sharer, |el| el.rounded_t(px(M3Shape::LG)))
            .object_fit(gpui::ObjectFit::Contain);
        if let Some(h) = disp_h {
            img_el = img_el.h(px(h));
        }
        card = card.child(img_el);
    } else {
        card = card.child(
            div()
                .w(px(disp_w))
                .h(px(disp_h.unwrap_or(180.0)))
                .rounded_b(px(M3Shape::LG))
                .when(!has_sharer, |el| el.rounded_t(px(M3Shape::LG)))
                .bg(t.container_high)
                .flex()
                .items_center()
                .justify_center()
                .child(icon(Icon::Files, 24.0, t.text_3)),
        );
    }
    if !caption.is_empty() {
        card = card.child(div().px(px(12.0)).py(px(8.0)).text_size(px(13.0)).text_color(t.text_2).child(caption));
    }
    card
}

// ---------------------------------------------------------------------------
// User bubble and optimistic pending bubble
// ---------------------------------------------------------------------------

fn render_quote_anchor(
    id: String,
    preview: &str,
    target_id: u64,
    lane: &str,
    fg: gpui::Hsla,
    bg: gpui::Hsla,
    cx: &mut Context<SeimeiApp>,
) -> gpui::Stateful<Div> {
    let lane_owned = lane.to_string();
    let snippet: String = preview.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(120).collect();
    div()
        .id(ElementId::Name(SharedString::from(id)))
        .max_w_full()
        .px(px(8.0))
        .py(px(3.0))
        .rounded(px(M3Shape::SM))
        .bg(bg)
        .text_color(fg)
        .text_size(px(12.0))
        .flex()
        .items_center()
        .gap(px(5.0))
        .cursor_pointer()
        .on_click(cx.listener(move |app, _, _, cx| {
            cx.stop_propagation();
            app.jump_to_chat_event_in_lane(&lane_owned, target_id, cx);
        }))
        .child(icon(Icon::Reply, 13.0, fg))
        .child(div().flex_1().min_w_0().truncate().child(snippet))
}

fn render_user_bubble(
    app: &SeimeiApp,
    ev: &EventRecord,
    handoff_tag: Option<&'static str>,
    voiced: bool,
    flashed: bool,
    cx: &mut Context<SeimeiApp>,
) -> Div {
    let t = &app.theme;
    let text = ev.text.as_deref().unwrap_or("");
    let show_time = app.is_timestamp_expanded(ev.id);
    let eid = ev.id;

    let mut outer = div().w_full().min_w_0().flex().flex_col().gap(px(4.0));

    // Side-thread origin line above user bubble (`ev.thread`).
    if let Some(tid) = ev.thread.as_deref().filter(|s| !s.is_empty()) {
        let tid_open = tid.to_string();
        let tname = ev.thread_name.as_deref().filter(|s| !s.is_empty()).unwrap_or("Side thread").to_string();
        outer = outer.child(
            div()
                .id(ElementId::Name(SharedString::from(format!("u-thr-{}", ev.id))))
                .self_end()
                .flex()
                .items_center()
                .gap(px(5.0))
                .text_size(px(12.0))
                .text_color(t.text_3)
                .cursor_pointer()
                .hover(|s| s.text_color(t.primary))
                .on_click(cx.listener(move |app, _, _, cx| {
                    app.open_thread_detail(tid_open.clone(), cx);
                }))
                .child(icon(Icon::Thread, 13.0, t.text_3))
                .child(format!("From {tname}")),
        );
    }

    // Sender line above user bubble (`ev.from`).
    if let Some(from) = ev.from_str().filter(|s| !s.is_empty()) {
        let label = if from == "seimei" { app.state.brand.clone() } else { from.to_string() };
        outer = outer.child(
            div().self_end().text_size(px(12.0)).font_weight(FontWeight::MEDIUM).text_color(t.text_3).child(label),
        );
    }

    let reduced = is_reduced_motion();
    let primary = t.primary;
    let ctx_text = text.to_string();
    let mut bubble = div()
        .id(ElementId::Name(SharedString::from(format!("u-msg-{}", ev.id))))
        .self_end()
        .max_w(gpui::relative(0.80))
        .px(px(16.0))
        .py(px(11.0))
        .rounded_tl(px(M3Shape::LG_INC))
        .rounded_tr(px(M3Shape::LG_INC))
        .rounded_bl(px(M3Shape::LG_INC))
        .rounded_br(px(M3Shape::XS))
        .bg(t.primary_container)
        .text_color(t.on_primary_container)
        .text_size(px(16.0))
        .line_height(px(23.0))
        .flex()
        .flex_col()
        .gap(px(6.0))
        .cursor_pointer()
        .on_mouse_down(
            MouseButton::Right,
            cx.listener(move |app, ev_mouse: &MouseDownEvent, _, cx| {
                cx.stop_propagation();
                app.state.chat_context_menu = Some(MessageContextMenu {
                    event_id: eid,
                    text: ctx_text.clone(),
                    x: ev_mouse.position.x.into(),
                    y: ev_mouse.position.y.into(),
                    can_reply: eid > 0,
                    can_quote_side: false,
                });
                cx.notify();
            }),
        )
        .on_click(cx.listener(move |app, _, _, cx| {
            app.toggle_timestamp_expanded(eid, cx);
        }));

    // Tag: handoff upgrade (`Steered`/`Queued`) or `ev.parallel` / `ev.queued` / `ev.steered` / `ev.mode`.
    let tag = handoff_tag.or({
        if ev.steered {
            Some("Steered")
        } else if ev.parallel {
            Some("Alongside")
        } else if ev.queued {
            Some("Queued")
        } else {
            match ev.mode.as_deref() {
                Some("parallel") => Some("Alongside"),
                Some("queued") => Some("Queued"),
                Some("steered") => Some("Steered"),
                _ => None,
            }
        }
    });
    if let Some(label) = tag {
        bubble = bubble.child(
            div()
                .self_end()
                .px(px(8.0))
                .py(px(1.0))
                .rounded_full()
                .bg(t.on_primary_container.with_alpha(0.14))
                .text_size(px(11.0))
                .font_weight(FontWeight::MEDIUM)
                .child(label),
        );
    }

    // Clickable quote anchor (`ev.quote` / `ev.quote_id` / `ev.quote_lane`).
    if let Some(q_text) = ev.quote.as_deref().filter(|s| !s.is_empty()) {
        let q_id = ev.quote_id.or(ev.re).unwrap_or(0);
        let q_lane = ev.quote_lane.as_deref().unwrap_or("t");
        bubble = bubble.child(
            render_quote_anchor(
                format!("u-quote-{}", ev.id),
                q_text,
                q_id,
                q_lane,
                t.on_primary_container,
                t.on_primary_container.with_alpha(0.12),
                cx,
            )
            .self_end(),
        );
    } else if let Some(re_id) = ev.re {
        let preview = app
            .state
            .events
            .iter()
            .find(|e| e.id == re_id)
            .and_then(|e| e.text.as_deref())
            .map(String::from)
            .unwrap_or_else(|| format!("Reply to #{re_id}"));
        bubble = bubble.child(
            render_quote_anchor(
                format!("u-re-{}", ev.id),
                &preview,
                re_id,
                ev.quote_lane.as_deref().unwrap_or("c"),
                t.on_primary_container,
                t.on_primary_container.with_alpha(0.12),
                cx,
            )
            .self_end(),
        );
    }

    // Images grid (`n1`/`n2`/`n3` matching web/chat.js:1615-1622).
    let mut pic_items: Vec<(String, Option<String>)> = Vec::new();
    if let Some(arr) = ev.extra.get("images").and_then(Value::as_array) {
        for fname in arr.iter().filter_map(Value::as_str) {
            pic_items.push((format!("api/files/{fname}"), Some(format!("api/files/{fname}?w=thumb"))));
        }
    }
    let mut doc_attachments: Vec<&Value> = Vec::new();
    if let Some(atts) = ev.extra.get("attachments").and_then(Value::as_array) {
        for a in atts {
            if a["kind"].as_str() == Some("image")
                && let Some(p) = a["path"].as_str()
                && !p.is_empty()
            {
                pic_items.push((local_image_api_path(p), None));
            } else {
                doc_attachments.push(a);
            }
        }
    }
    if !pic_items.is_empty() {
        let n = pic_items.len();
        let (cell_w, cell_h) = match n {
            1 => (260.0, 220.0),
            2 => (148.0, 148.0),
            _ => (108.0, 108.0),
        };
        let mut grid = div().flex().flex_wrap().gap(px(6.0));
        for (ii, (full_path, thumb_path)) in pic_items.into_iter().enumerate() {
            let cached = thumb_path.as_deref().and_then(|p| app.media.get(p)).or_else(|| app.media.get(&full_path));
            let mut thumb = div()
                .id(ElementId::Name(SharedString::from(format!("chat-uimg-{}-{ii}", ev.id))))
                .w(px(cell_w))
                .h(px(cell_h))
                .rounded(px(M3Shape::MD))
                .bg(t.surface_lowest)
                .overflow_hidden()
                .cursor_pointer()
                .on_click(cx.listener(move |app, _, _, cx| {
                    cx.stop_propagation();
                    app.open_lightbox(full_path.clone(), thumb_path.clone(), cx);
                }));
            if let Some(p) = cached {
                thumb =
                    thumb.child(gpui::img(p).size_full().rounded(px(M3Shape::MD)).object_fit(gpui::ObjectFit::Cover));
            } else {
                thumb = thumb.flex().items_center().justify_center().child(icon(Icon::Files, 20.0, t.text_3));
            }
            grid = grid.child(thumb);
        }
        bubble = bubble.child(grid);
    }

    // Uploaded files & non-image host attachments chips.
    let uploaded_files = ev.extra.get("files").and_then(Value::as_array);
    if uploaded_files.is_some_and(|f| !f.is_empty()) || !doc_attachments.is_empty() {
        let mut frow = div().flex().flex_col().gap(px(4.0));
        if let Some(files) = uploaded_files {
            for (fi, f) in files.iter().enumerate() {
                let fid = f["id"].as_str().unwrap_or("").to_string();
                let fname = f["name"].as_str().unwrap_or("file").to_string();
                let fsize = f["size"].as_u64().unwrap_or(0);
                let fkind = f["kind"].as_str().unwrap_or("file");
                let expired = ev.t > 0.0 && (now_secs() - ev.t) > KEEP_FILE_SECS;
                let sub = if expired {
                    format!("{} {} (Expired)", format_bytes(fsize), file_kind_label(fkind))
                } else {
                    format!("{} {}", format_bytes(fsize), file_kind_label(fkind))
                };
                let mut chip = div()
                    .id(ElementId::Name(SharedString::from(format!("uf-{}-{fi}", ev.id))))
                    .px(px(10.0))
                    .py(px(6.0))
                    .rounded(px(M3Shape::MD))
                    .bg(t.on_primary_container.with_alpha(0.12))
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .child(icon(file_kind_icon(fkind), 16.0, t.on_primary_container))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .child(
                                div()
                                    .text_size(px(13.0))
                                    .font_weight(FontWeight::MEDIUM)
                                    .truncate()
                                    .child(fname.clone()),
                            )
                            .child(div().text_size(px(11.0)).opacity(0.75).child(sub)),
                    );
                if !expired && !fid.is_empty() {
                    let api_path = format!("api/uploads/{fid}?download=1");
                    chip = chip.cursor_pointer().child(icon(Icon::Download, 15.0, t.on_primary_container)).on_click(
                        cx.listener(move |app, _, _, cx| {
                            cx.stop_propagation();
                            app.download_chat_file(api_path.clone(), fname.clone(), cx);
                        }),
                    );
                } else {
                    chip = chip.opacity(0.6);
                }
                frow = frow.child(chip);
            }
        }
        for (ai, a) in doc_attachments.into_iter().enumerate() {
            let name = a["name"].as_str().unwrap_or("file").to_string();
            let path = a["path"].as_str().unwrap_or("").to_string();
            let kind = a["kind"].as_str().unwrap_or("file");
            let denied = a["denied"].as_bool().unwrap_or(false);
            let sub = if denied {
                "Denied path".into()
            } else if let Some(sz) = a["size"].as_u64() {
                format!("{} {}", format_bytes(sz), file_kind_label(kind))
            } else {
                format!("{} (Missing)", file_kind_label(kind))
            };
            let mut chip = div()
                .id(ElementId::Name(SharedString::from(format!("ua-{}-{ai}", ev.id))))
                .px(px(10.0))
                .py(px(6.0))
                .rounded(px(M3Shape::MD))
                .bg(t.on_primary_container.with_alpha(0.12))
                .flex()
                .items_center()
                .gap(px(8.0))
                .child(icon(file_kind_icon(kind), 16.0, t.on_primary_container))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .child(div().text_size(px(13.0)).font_weight(FontWeight::MEDIUM).truncate().child(name))
                        .child(div().text_size(px(11.0)).opacity(0.75).child(sub)),
                );
            if !path.is_empty() && !denied {
                let p_open = path.clone();
                chip = chip.cursor_pointer().on_click(cx.listener(move |app, _, _, cx| {
                    cx.stop_propagation();
                    app.open_local_file(p_open.clone(), 0, 0, cx);
                }));
            } else {
                chip = chip.opacity(0.6);
            }
            frow = frow.child(chip);
        }
        bubble = bubble.child(frow);
    }

    if !text.is_empty() {
        if voiced {
            let text_row = div()
                .max_w_full()
                .min_w_0()
                .flex()
                .items_start()
                .gap(px(6.0))
                .child(div().pt(px(3.0)).flex_shrink_0().child(icon(Icon::Voice, 15.0, t.on_primary_container)))
                .child(div().min_w_0().flex_shrink(1.0).child(text.to_string()));
            bubble = bubble.child(text_row);
        } else {
            bubble = bubble.child(text.to_string());
        }
    } else if voiced {
        bubble = bubble.child(icon(Icon::Voice, 16.0, t.on_primary_container));
    }

    if show_time && ev.t > 0.0 {
        bubble = bubble.child(
            div()
                .self_end()
                .text_size(px(12.0))
                .text_color(t.on_primary_container.with_alpha(0.7))
                .child(clock_local(ev.t)),
        );
    }

    if flashed {
        outer.child(bubble.border_2().border_color(primary).with_animation(
            ElementId::Name(SharedString::from(format!("flash-u-{}", ev.id))),
            flash_ring_animation(reduced),
            move |el, delta| {
                let a = if reduced { 1.0 } else { flash_intensity(delta) };
                el.border_color(primary.with_alpha(a))
            },
        ))
    } else {
        outer.child(bubble)
    }
}

fn render_pending_bubble(app: &SeimeiApp, pm: &PendingMessage, cx: &mut Context<SeimeiApp>) -> Div {
    let t = &app.theme;
    let is_failed = pm.failed.is_some();
    let mut bubble = div()
        .self_end()
        .max_w(gpui::relative(0.80))
        .px(px(16.0))
        .py(px(11.0))
        .rounded_tl(px(M3Shape::LG_INC))
        .rounded_tr(px(M3Shape::LG_INC))
        .rounded_bl(px(M3Shape::LG_INC))
        .rounded_br(px(M3Shape::XS))
        .bg(t.primary_container)
        .text_color(t.on_primary_container)
        .text_size(px(16.0))
        .line_height(px(23.0))
        .flex()
        .flex_col()
        .gap(px(6.0));

    if is_failed {
        bubble = bubble.border_2().border_color(t.error);
    } else {
        bubble = bubble.opacity(0.6);
    }

    if let Some(mode) = pm.mode.as_deref() {
        let lbl = match mode {
            "parallel" => "Alongside",
            "queue" | "queued" => "Queued",
            _ => "Steered",
        };
        bubble = bubble.child(
            div()
                .self_end()
                .px(px(8.0))
                .py(px(1.0))
                .rounded_full()
                .bg(t.on_primary_container.with_alpha(0.14))
                .text_size(px(11.0))
                .font_weight(FontWeight::MEDIUM)
                .child(lbl),
        );
    }

    if !pm.files.is_empty() {
        let mut frow = div().flex().flex_wrap().gap(px(4.0));
        for f in &pm.files {
            frow = frow.child(
                div()
                    .px(px(8.0))
                    .py(px(2.0))
                    .rounded_full()
                    .bg(t.on_primary_container.with_alpha(0.14))
                    .text_size(px(12.0))
                    .child(f.clone()),
            );
        }
        bubble = bubble.child(frow);
    }

    if !pm.text.is_empty() {
        bubble = bubble.child(pm.text.clone());
    }

    if is_failed {
        let cid_retry = pm.cid.clone();
        let cid_edit = pm.cid.clone();
        let cid_del = pm.cid.clone();
        bubble = bubble.child(
            div()
                .mt(px(4.0))
                .flex()
                .items_center()
                .flex_wrap()
                .gap(px(8.0))
                .text_size(px(12.5))
                .child(div().text_color(t.error).font_weight(FontWeight::MEDIUM).child("Failed to send."))
                .child(
                    div()
                        .id(ElementId::Name(SharedString::from(format!("pm-retry-{}", pm.cid))))
                        .px(px(8.0))
                        .py(px(2.0))
                        .rounded_full()
                        .bg(t.surface)
                        .text_color(t.primary)
                        .font_weight(FontWeight::SEMIBOLD)
                        .cursor_pointer()
                        .on_click(cx.listener(move |app, _, _, cx| app.retry_pending_message(cid_retry.clone(), cx)))
                        .child("Retry"),
                )
                .child(
                    div()
                        .id(ElementId::Name(SharedString::from(format!("pm-edit-{}", pm.cid))))
                        .px(px(8.0))
                        .py(px(2.0))
                        .rounded_full()
                        .bg(t.surface)
                        .text_color(t.text)
                        .font_weight(FontWeight::MEDIUM)
                        .cursor_pointer()
                        .on_click(cx.listener(move |app, _, window, cx| {
                            app.edit_pending_message(cid_edit.clone(), window, cx);
                        }))
                        .child("Edit"),
                )
                .child(
                    div()
                        .id(ElementId::Name(SharedString::from(format!("pm-del-{}", pm.cid))))
                        .px(px(8.0))
                        .py(px(2.0))
                        .rounded_full()
                        .bg(t.surface)
                        .text_color(t.error)
                        .font_weight(FontWeight::MEDIUM)
                        .cursor_pointer()
                        .on_click(cx.listener(move |app, _, _, cx| app.delete_pending_message(cid_del.clone(), cx)))
                        .child("Delete"),
                ),
        );
    }

    div().w_full().flex().flex_col().child(bubble)
}

// ---------------------------------------------------------------------------
// Assistant message, TurnTrace, Offer button
// ---------------------------------------------------------------------------

#[allow(clippy::too_many_arguments)]
fn render_assistant_message(
    app: &SeimeiApp,
    ev: &EventRecord,
    root_id: u64,
    trace: Option<&TurnTraceData>,
    re_quote: Option<&(u64, String, String)>,
    voiced: bool,
    has_offer: bool,
    watch_trig: Option<&str>,
    is_traj: bool,
    flashed: bool,
    cx: &mut Context<SeimeiApp>,
) -> Div {
    let t = &app.theme;
    let text = ev.text.as_deref().unwrap_or("");
    let is_quick = ev.quick || ev.mode.as_deref() == Some("parallel") || ev.str_field("stream") == Some("quick");
    let show_time = app.is_timestamp_expanded(root_id);
    let preview: String = text.chars().take(120).collect();
    let quote_side = preview.clone();
    let ctx_text = text.to_string();

    let mut outer = div().w_full().min_w_0().flex().flex_col().gap(px(4.0));

    if let Some(wt) = watch_trig {
        outer = outer.child(
            div().text_size(px(12.0)).font_weight(FontWeight::MEDIUM).text_color(t.text_3).child(wt.to_string()),
        );
    }

    let reduced = is_reduced_motion();
    let primary = t.primary;
    let flash_bg = t.primary_container;
    let mut box_el = div()
        .id(ElementId::Name(SharedString::from(format!("a-msg-{root_id}"))))
        .group(SharedString::from(format!("amsg-{root_id}")))
        .relative()
        .w_full()
        .min_w_0()
        .flex()
        .flex_col()
        .gap(px(6.0))
        .when(flashed, |el| el.px(px(8.0)).py(px(6.0)).rounded(px(M3Shape::MD)).border_2())
        .on_mouse_down(
            MouseButton::Right,
            cx.listener(move |app, ev_mouse: &MouseDownEvent, _, cx| {
                cx.stop_propagation();
                app.state.chat_context_menu = Some(MessageContextMenu {
                    event_id: root_id,
                    text: ctx_text.clone(),
                    x: ev_mouse.position.x.into(),
                    y: ev_mouse.position.y.into(),
                    can_reply: true,
                    can_quote_side: true,
                });
                cx.notify();
            }),
        )
        .on_click(cx.listener(move |app, _, _, cx| {
            app.toggle_timestamp_expanded(root_id, cx);
        }));

    if is_quick {
        box_el = box_el
            .px(px(14.0))
            .py(px(10.0))
            .rounded(px(M3Shape::LG))
            .bg(t.container)
            .border_l(px(3.0))
            .border_color(t.primary)
            .child(
                div()
                    .self_start()
                    .px(px(8.0))
                    .py(px(1.0))
                    .rounded_full()
                    .bg(t.primary_container)
                    .text_color(t.on_primary_container)
                    .text_size(px(11.0))
                    .font_weight(FontWeight::MEDIUM)
                    .child("Alongside"),
            );
    }

    if let Some((re_id, re_preview, re_lane)) = re_quote {
        box_el = box_el.child(
            render_quote_anchor(format!("a-re-{root_id}"), re_preview, *re_id, re_lane, t.text_2, t.container_high, cx)
                .self_start(),
        );
    }

    if let Some(tr) = trace {
        let open = app.state.expanded_traces.contains(&root_id);
        box_el = box_el.child(render_turn_trace(app, root_id, tr, open, t, cx));
    }

    if voiced {
        box_el = box_el.child(
            div()
                .flex()
                .items_center()
                .gap(px(4.0))
                .text_size(px(11.5))
                .text_color(t.text_3)
                .child(icon(Icon::Voice, 13.0, t.text_3))
                .child("Voice"),
        );
    }

    box_el = box_el.child(render_markdown(text, false, &format!("ev-{root_id}"), t, &app.media, cx));

    if is_traj {
        let reply_preview = preview.clone();
        box_el = box_el.child(
            tonal_pill(ElementId::Name(SharedString::from(format!("t-reply-{root_id}"))), "Reply in chat", t)
                .self_start()
                .h(px(36.0))
                .px(px(16.0))
                .mt(px(4.0))
                .on_click(cx.listener(move |app, _, window, cx| {
                    cx.stop_propagation();
                    app.state.quote =
                        Some(QuoteReply { event_id: root_id, preview: reply_preview.clone(), lane: "t".into() });
                    app.state.lane = ChatLane::Chat;
                    let focus = app.composer_input.read(cx).focus_handle(cx);
                    window.focus(&focus, cx);
                    cx.notify();
                })),
        );
    }

    // Hover reply action button (`.rbtn`).
    box_el = box_el.child(render_hover_reply_btn(
        format!("rbtn-{root_id}"),
        format!("amsg-{root_id}"),
        root_id,
        preview,
        t,
        cx,
    ));

    if show_time && ev.t > 0.0 {
        box_el =
            box_el.child(div().font(tabular_font()).text_size(px(12.0)).text_color(t.text_3).child(clock_local(ev.t)));
    }

    if flashed {
        outer = outer.child(box_el.with_animation(
            ElementId::Name(SharedString::from(format!("flash-a-{root_id}"))),
            flash_ring_animation(reduced),
            move |el, delta| {
                let a = if reduced { 1.0 } else { flash_intensity(delta) };
                el.border_color(primary.with_alpha(a)).bg(flash_bg.with_alpha(0.35 * a))
            },
        ));
    } else {
        outer = outer.child(box_el);
    }

    // "Ask on the side" tonal button from `type == "offer"` events
    if has_offer {
        let q = quote_side;
        outer = outer.child(
            tonal_pill(ElementId::Name(SharedString::from(format!("offer-{root_id}"))), "Ask on the side", t)
                .self_start()
                .h(px(40.0))
                .px(px(18.0))
                .child(icon(Icon::Thread, 18.0, t.on_tonal))
                .on_click(cx.listener(move |app, _, _, cx| {
                    let lane = if app.state.lane == ChatLane::Trajectory { "t" } else { "c" };
                    app.open_draft_thread(
                        Some(QuoteReply { event_id: root_id, preview: q.clone(), lane: lane.into() }),
                        cx,
                    );
                })),
        );
    }

    outer
}

fn render_turn_trace(
    app: &SeimeiApp,
    event_id: u64,
    trace: &TurnTraceData,
    open: bool,
    t: &SeimeiTheme,
    cx: &mut Context<SeimeiApp>,
) -> Div {
    let label = trace.pill_label();
    let has_err = trace.failed > 0;
    let reduced = is_reduced_motion();
    let pill_bg = if has_err { t.error_container } else { t.container };
    let pill_fg = if has_err { t.on_error_container } else { t.text_3 };
    let pill_hover = state_layer_hover(pill_fg, pill_bg);
    let pill_press = state_layer_press(pill_fg, pill_bg);
    let mut pill = div()
        .id(ElementId::Name(SharedString::from(format!("trace-{event_id}"))))
        .h(px(28.0))
        .px(px(10.0))
        .rounded(px(14.0))
        .bg(pill_bg)
        .text_color(pill_fg)
        .text_size(px(12.0))
        .font_weight(FontWeight::MEDIUM)
        .flex()
        .items_center()
        .gap(px(6.0))
        .cursor_pointer()
        .hover(move |s| s.bg(pill_hover))
        .active(move |s| {
            let s = s.bg(pill_press);
            if reduced { s } else { s.rounded(px(M3Shape::SM)) }
        })
        .on_click(cx.listener(move |app, _, _, cx| {
            cx.stop_propagation();
            if !app.state.expanded_traces.remove(&event_id) {
                app.state.expanded_traces.insert(event_id);
            }
            cx.notify();
        }))
        .child(label)
        .child(animated_chevron(format!("trc-chev-{event_id}"), open, 14.0, pill_fg, app.freeze_motion));
    if !reduced {
        pill = pill.transitions(|tr| tr.bg(effects_fast()).rounded(spatial_fast()));
    }
    let mut wrap = div().flex().flex_col().items_start().gap(px(6.0)).child(pill);

    if open && !trace.entries.is_empty() {
        let mut body = div().w_full().p(px(8.0)).rounded(px(14.0)).bg(t.surface_lowest).flex().flex_col().gap(px(4.0));
        for (idx, entry) in trace.entries.iter().enumerate() {
            match entry {
                TraceEntry::Call(row) => {
                    body = body.child(render_call_row(app, &format!("tr-{event_id}-{idx}"), row, t, cx));
                }
                TraceEntry::Thought(txt) => {
                    body = body.child(
                        div().px(px(8.0)).py(px(4.0)).text_size(px(12.5)).text_color(t.text_3).child(txt.clone()),
                    );
                }
                TraceEntry::Interim { text, .. } => {
                    body = body.child(
                        div()
                            .px(px(8.0))
                            .py(px(4.0))
                            .rounded(px(M3Shape::SM))
                            .bg(t.container)
                            .text_size(px(12.5))
                            .text_color(t.text_2)
                            .child(text.clone()),
                    );
                }
            }
        }
        wrap = wrap.child(body);
    }
    wrap
}

// ---------------------------------------------------------------------------
// Activity groups
// ---------------------------------------------------------------------------

fn activity_icon(kind: &str) -> Icon {
    match kind {
        "Bash" => Icon::Terminal,
        "Read" => Icon::Files,
        "Edit" => Icon::Compose,
        "Search" => Icon::Search,
        "Web" => Icon::Webhook,
        "Think" => Icon::Spark,
        _ => Icon::Code,
    }
}

fn render_call_row(app: &SeimeiApp, key: &str, row: &ToolCallRow, t: &SeimeiTheme, cx: &mut Context<SeimeiApp>) -> Div {
    let has_detail = row.command.is_some() || row.output.is_some();
    let expanded = app.is_call_row_expanded(key);
    let key_owned = key.to_string();
    let reduced = is_reduced_motion() || app.freeze_motion;
    let mut wrap = div().w_full().flex().flex_col().gap(px(4.0));
    let name_el: AnyElement = {
        let base = div()
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(if row.failed { t.error } else { t.text })
            .child(row.short_name.clone());
        if row.running && !reduced {
            base.with_animation(
                ElementId::Name(SharedString::from(format!("call-run-{key}"))),
                pulse_repeat_animation(1600),
                |el, delta| el.opacity(pulse_opacity(delta)),
            )
            .into_any_element()
        } else {
            base.into_any_element()
        }
    };
    let mut header = div()
        .id(ElementId::Name(SharedString::from(format!("call-{key}"))))
        .w_full()
        .px(px(8.0))
        .py(px(5.0))
        .rounded(px(8.0))
        .bg(t.surface_lowest)
        .hover(|s| s.bg(t.container))
        .flex()
        .items_center()
        .gap(px(8.0))
        .text_size(px(12.5))
        .child(name_el)
        .child(div().flex_1().min_w_0().truncate().text_color(t.text_2).child(row.summary.clone()));
    if !reduced {
        header = header.transitions(|tr| tr.bg(effects_fast()));
    }
    if has_detail {
        header = header
            .cursor_pointer()
            .on_click(cx.listener(move |app, _, _, cx| {
                cx.stop_propagation();
                app.toggle_call_row_expanded(key_owned.clone());
                cx.notify();
            }))
            .child(animated_chevron(format!("call-chev-{key}"), expanded, 14.0, t.text_3, app.freeze_motion));
    }
    wrap = wrap.child(header);

    if expanded && has_detail {
        let mut det = div()
            .w_full()
            .px(px(10.0))
            .py(px(8.0))
            .rounded(px(10.0))
            .bg(t.container)
            .font(mono_font())
            .text_size(px(11.5))
            .line_height(px(17.0))
            .flex()
            .flex_col()
            .gap(px(6.0));
        if let Some(cmd) = &row.command {
            det = det.child(div().text_color(t.text).child(format!("$ {cmd}")));
        }
        if let Some(out) = &row.output {
            det = det.child(
                div()
                    .text_color(if row.failed { t.error } else { t.text_2 })
                    .child(out.chars().take(2000).collect::<String>()),
            );
        }
        wrap = wrap.child(det);
    }
    wrap
}

fn format_elapsed_clock(started_t: f64, now: f64) -> String {
    if started_t <= 0.0 {
        return String::new();
    }
    let s = (now - started_t).max(0.0).floor() as u64;
    if s < 60 {
        format!("{s}s")
    } else if s < 3600 {
        format!("{}m {}s", s / 60, s % 60)
    } else {
        format!("{}h {}m", s / 3600, (s % 3600) / 60)
    }
}

fn render_activity_group(app: &SeimeiApp, group: &ActivityGroup, cx: &mut Context<SeimeiApp>) -> Div {
    let t = &app.theme;
    let gid = group.id;
    let open = app.state.expanded_activities.contains(&gid);
    let running = group.running > 0;
    let failed = group.failed > 0;

    if running {
        app.ensure_live_clock_ticker(cx);
    }
    let elapsed_txt = if running { format_elapsed_clock(group.started_t, now_secs()) } else { String::new() };

    let chip_bg = if failed { t.error_container } else { t.container };
    let chip_fg = if failed { t.on_error_container } else { t.text_2 };
    let chip_hover = state_layer_hover(chip_fg, chip_bg);
    let chip_press = state_layer_press(chip_fg, chip_bg);
    let reduced = is_reduced_motion();

    let lead: AnyElement = if running {
        morph_loader(18.0, t.primary_container, t.primary, app.freeze_motion).into_any_element()
    } else {
        icon(activity_icon(group.icon_kind()), 16.0, if failed { t.on_error_container } else { t.text_3 })
            .into_any_element()
    };

    let mut chip = div()
        .id(ElementId::Name(SharedString::from(format!("act-{gid}"))))
        .min_h(px(40.0))
        .px(px(12.0))
        .py(px(6.0))
        .rounded(px(M3Shape::MD))
        .bg(chip_bg)
        .text_color(chip_fg)
        .text_size(px(14.0))
        .flex()
        .items_center()
        .gap(px(8.0))
        .cursor_pointer()
        .hover(move |s| s.bg(chip_hover))
        .active(move |s| {
            let s = s.bg(chip_press);
            if reduced { s } else { s.rounded(px(M3Shape::SM)) }
        })
        .on_click(cx.listener(move |app, _, _, cx| {
            if !app.state.expanded_activities.remove(&gid) {
                app.state.expanded_activities.insert(gid);
            }
            cx.notify();
        }))
        .child(lead)
        .child(group.summary_label())
        .when(!elapsed_txt.is_empty(), |el| {
            el.child(
                div().font(tabular_mono_font()).text_size(px(12.0)).text_color(t.text_3).child(elapsed_txt.clone()),
            )
        })
        .child(animated_chevron(format!("act-chev-{gid}"), open, 16.0, chip_fg, app.freeze_motion));
    if !reduced {
        chip = chip.transitions(|tr| tr.bg(effects_fast()).rounded(spatial_fast()));
    }
    let mut wrap = div().w_full().flex().flex_col().items_start().gap(px(6.0)).child(chip);

    // Live command tail box when running
    if running && let Some(live) = group.live_call() {
        let mut livebox = div()
            .w_full()
            .px(px(12.0))
            .py(px(8.0))
            .rounded(px(M3Shape::MD))
            .bg(t.surface_lowest)
            .font(mono_font())
            .text_size(px(12.0))
            .text_color(t.text_2)
            .flex()
            .items_center()
            .justify_between()
            .gap(px(8.0));
        let cmd_text = if let Some(cmd) = &live.command { format!("$ {cmd}") } else { live.summary.clone() };
        livebox = livebox.child(div().flex_1().min_w_0().text_color(t.text).truncate().child(cmd_text));
        if !elapsed_txt.is_empty() {
            livebox = livebox
                .child(div().font(tabular_mono_font()).text_size(px(11.5)).text_color(t.text_3).child(elapsed_txt));
        }
        wrap = wrap.child(livebox);
    }

    if open && !group.entries.is_empty() {
        let mut drawer =
            div().w_full().p(px(10.0)).rounded(px(M3Shape::LG)).bg(t.surface_lowest).flex().flex_col().gap(px(4.0));
        for (idx, entry) in group.entries.iter().enumerate() {
            match entry {
                ActivityEntry::Call(row) => {
                    drawer = drawer.child(render_call_row(app, &format!("ag-{gid}-{idx}"), row, t, cx));
                }
                ActivityEntry::Thought(txt) => {
                    drawer = drawer.child(
                        div()
                            .px(px(8.0))
                            .py(px(4.0))
                            .text_size(px(12.5))
                            .line_height(px(18.0))
                            .text_color(t.text_3)
                            .child(txt.clone()),
                    );
                }
            }
        }
        wrap = wrap.child(drawer);
    }
    wrap
}

// ---------------------------------------------------------------------------
// Approval & Secret Cards
// ---------------------------------------------------------------------------

fn who_name<'a>(who: Option<&'a str>, brand: &'a str) -> &'a str {
    match who {
        None | Some("") | Some("seimei") => brand,
        Some(other) => other,
    }
}

fn shorten_home(path: &str) -> String {
    static HOME_DIR: OnceLock<String> = OnceLock::new();
    let home = HOME_DIR.get_or_init(|| std::env::var("HOME").unwrap_or_default());
    if !home.is_empty()
        && let Some(rest) = path.strip_prefix(home.as_str())
    {
        return format!("~{rest}");
    }
    path.to_string()
}

fn approval_sub(app: &SeimeiApp, ev: &EventRecord) -> String {
    let action = ev.str_field("action").unwrap_or("");
    let detail = ev.str_field("detail").or_else(|| ev.str_field("cmd")).unwrap_or("");
    let has_options = ev.extra.get("options").and_then(Value::as_array).is_some();
    if has_options {
        if let Some(sub) = ev.str_field("sub").or_else(|| ev.str_field("subtitle")).filter(|s| !s.is_empty()) {
            return sub.to_string();
        }
        if action == "edit" {
            let first = shorten_home(detail.lines().next().unwrap_or(""));
            return first.rsplit('/').next().unwrap_or(&first).to_string();
        }
        return String::new();
    }
    if action == "edit" {
        return shorten_home(detail.lines().next().unwrap_or(""));
    }
    if action != "command" {
        return match action {
            "desktop" => "Desktop action".into(),
            "browser" => "Browser action".into(),
            "computer" => "Computer action".into(),
            _ => ev.str_field("sub").or_else(|| ev.str_field("subtitle")).unwrap_or("").to_string(),
        };
    }
    let words: std::collections::HashSet<&str> =
        detail.split(|c: char| c.is_whitespace() || matches!(c, '\'' | '"' | '=')).collect();
    if let Some(s) = app.state.sessions.iter().find(|s| !s.name.is_empty() && words.contains(s.name.as_str())) {
        if let Some(proj) = s.project.as_deref().filter(|p| !p.is_empty()) {
            return format!("session {} ({proj})", s.name);
        }
        return format!("session {}", s.name);
    }
    String::new()
}

fn format_expiry(expires: f64, now: f64) -> (String, &'static str) {
    let rem = (expires - now).ceil() as i64;
    let tone = if rem <= 10 {
        "urgent"
    } else if rem <= 30 {
        "soon"
    } else {
        ""
    };
    if rem <= 0 {
        return ("Expiring\u{2026}".into(), "urgent");
    }
    if rem < 60 {
        return (format!("{rem}s left"), tone);
    }
    if rem < 3600 {
        return (format!("{}:{:02} left", rem / 60, rem % 60), tone);
    }
    (format!("{}h {}m left", rem / 3600, (rem % 3600) / 60), tone)
}

fn render_diff_body(detail: &str, expanded: bool, t: &SeimeiTheme) -> (Div, bool) {
    let mut lines = detail.lines();
    let path = shorten_home(lines.next().unwrap_or(""));
    let mut rest: Vec<&str> = lines.collect();
    if rest.first().is_some_and(|l| l.is_empty()) {
        rest.remove(0);
    }
    let is_long = rest.len() > 14;
    let shown = if is_long && !expanded { &rest[..14] } else { &rest[..] };

    let mut box_el = div()
        .w_full()
        .px(px(14.0))
        .py(px(12.0))
        .rounded(px(M3Shape::LG))
        .bg(t.surface_lowest)
        .font(mono_font())
        .text_size(px(12.5))
        .line_height(px(19.0))
        .flex()
        .flex_col()
        .gap(px(1.0));

    if !path.is_empty() {
        box_el = box_el.child(div().mb(px(4.0)).text_color(t.text_3).child(path));
    }
    for line in shown {
        if line.starts_with('-') {
            box_el = box_el.child(
                div()
                    .px(px(4.0))
                    .rounded(px(3.0))
                    .bg(t.error_container.with_alpha(0.35))
                    .text_color(t.error)
                    .child((*line).to_string()),
            );
        } else if line.starts_with('+') {
            box_el = box_el.child(
                div()
                    .px(px(4.0))
                    .rounded(px(3.0))
                    .bg(t.ok_container.with_alpha(0.35))
                    .text_color(t.ok)
                    .child((*line).to_string()),
            );
        } else {
            box_el = box_el.child(div().px(px(4.0)).text_color(t.text).child((*line).to_string()));
        }
    }
    (box_el, is_long)
}

fn render_secret_card(app: &SeimeiApp, ev: &EventRecord, prefix: &str, cx: &mut Context<SeimeiApp>) -> Div {
    let t = &app.theme;
    let aid = ev.str_field("aid").unwrap_or("").to_string();
    let sec = ev.extra.get("secret").and_then(Value::as_object);
    let sec_name = sec.and_then(|s| s.get("name")).and_then(Value::as_str).unwrap_or("").to_string();
    let sec_label = sec.and_then(|s| s.get("label")).and_then(Value::as_str).unwrap_or("").to_string();
    let sec_reason = sec.and_then(|s| s.get("reason")).and_then(Value::as_str).unwrap_or("").to_string();
    let sec_multiline = sec.and_then(|s| s.get("multiline")).and_then(Value::as_bool).unwrap_or(false);
    let sec_replaces = sec.and_then(|s| s.get("replaces")).and_then(Value::as_bool).unwrap_or(false);

    let actor = who_name(ev.who.as_deref().or_else(|| ev.str_field("who")), &app.state.brand);
    let done = (!aid.is_empty()).then(|| app.state.approval_outcomes.get(&aid)).flatten();
    let status = done
        .and_then(|d| d["outcome"].as_str())
        .or_else(|| ev.str_field("status"))
        .or_else(|| ev.str_field("decision"));
    let settled = status.is_some();
    let inflight = !aid.is_empty() && app.state.approval_inflight.contains(&aid);
    let inline_err = (!aid.is_empty()).then(|| app.state.approval_errors.get(&aid)).flatten();
    let expires = ev.f64_field("expires").unwrap_or(0.0);

    if !settled && expires > 0.0 {
        app.ensure_expiry_ticker(cx);
    }

    // Ensure per-aid TextInput exists on SeimeiApp.
    let per_aid_input = if !settled && !aid.is_empty() {
        if let Some(inp) = app.secret_inputs.get(&aid) {
            Some(inp.clone())
        } else {
            let aid_init = aid.clone();
            cx.spawn(async move |weak, cx| {
                let _ = weak.update(cx, |app, cx| {
                    app.ensure_secret_input(&aid_init, sec_multiline, cx);
                    cx.notify();
                });
            })
            .detach();
            None
        }
    } else {
        None
    };

    let (badge_bg, badge_fg) = match status {
        Some("approved") | Some("allow") => (t.ok_container, t.ok),
        Some("denied") | Some("expired") => (t.error_container, t.error),
        Some(_) => (t.container_high, t.text_2),
        None => (t.primary_container, t.on_primary_container),
    };

    let mut card = div()
        .w_full()
        .p(px(16.0))
        .rounded(px(M3Shape::XL))
        .bg(t.container)
        .border(px(1.5))
        .border_color(if settled { gpui::transparent_black() } else { t.primary })
        .flex()
        .flex_col()
        .gap(px(10.0))
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(12.0))
                .child(
                    div()
                        .flex_none()
                        .size(px(40.0))
                        .rounded(px(12.0))
                        .bg(badge_bg)
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(icon(Icon::Key, 20.0, badge_fg)),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .child(
                            div()
                                .text_size(px(14.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(t.text)
                                .child(format!("{actor} requested a secret")),
                        )
                        .when(!sec_name.is_empty(), |el| {
                            el.child(
                                div().text_size(px(12.0)).text_color(t.text_3).child(format!("saved as {sec_name}")),
                            )
                        }),
                ),
        );

    if !sec_label.is_empty() || !sec_reason.is_empty() {
        let mut body = div()
            .w_full()
            .px(px(14.0))
            .py(px(10.0))
            .rounded(px(M3Shape::LG))
            .bg(t.surface_lowest)
            .flex()
            .flex_col()
            .gap(px(4.0));
        if !sec_label.is_empty() {
            body = body
                .child(div().text_size(px(14.0)).font_weight(FontWeight::SEMIBOLD).text_color(t.text).child(sec_label));
        }
        if !sec_reason.is_empty() {
            body = body.child(div().text_size(px(13.5)).line_height(px(19.0)).text_color(t.text_2).child(sec_reason));
        }
        card = card.child(body);
    }

    if let Some(st) = status {
        let label = match st {
            "approved" | "allow" => {
                if sec_name.is_empty() {
                    "Saved".into()
                } else {
                    format!("Saved as {sec_name}")
                }
            }
            "expired" => "Timed out (not given)".into(),
            "denied" => "Refused".into(),
            other => other.to_string(),
        };
        let color = match st {
            "approved" | "allow" => t.ok,
            "denied" | "expired" => t.error,
            _ => t.text_3,
        };
        return card.child(div().text_size(px(13.0)).font_weight(FontWeight::MEDIUM).text_color(color).child(label));
    }

    if !aid.is_empty() {
        if sec_replaces && !sec_name.is_empty() {
            card = card.child(
                div()
                    .px(px(10.0))
                    .py(px(6.0))
                    .rounded(px(M3Shape::SM))
                    .bg(t.warn_container)
                    .text_color(t.on_warn_container)
                    .text_size(px(12.5))
                    .font_weight(FontWeight::MEDIUM)
                    .child(format!("Replaces existing secret {sec_name}.")),
            );
        }

        // never fall back to the shared `app.secret_input` - that would
        // show/submit a secret typed for a different approval card. Render a
        // disabled placeholder until the per-aid input exists.
        let Some(input_entity) = per_aid_input else {
            card = card.child(
                div()
                    .w_full()
                    .min_h(px(48.0))
                    .px(px(12.0))
                    .py(px(12.0))
                    .rounded(px(M3Shape::MD))
                    .bg(t.surface_lowest)
                    .border_1()
                    .border_color(t.outline_variant)
                    .text_size(px(13.0))
                    .text_color(t.text_3)
                    .child("Loading secure input..."),
            );
            return card;
        };
        let val_empty = input_entity.read(cx).value().trim().is_empty();
        let revealed = app.state.secret_revealed.contains(&aid);
        let aid_eye = aid.clone();

        if sec_multiline {
            card = card.child(
                div()
                    .w_full()
                    .min_h(px(92.0))
                    .p(px(12.0))
                    .rounded(px(M3Shape::MD))
                    .bg(t.surface_lowest)
                    .border_1()
                    .border_color(t.outline_variant)
                    .flex()
                    .flex_col()
                    .gap(px(8.0))
                    .child(input_entity.clone())
                    .child(
                        div().flex().justify_end().child(
                            icon_btn(
                                ElementId::Name(SharedString::from(format!("{prefix}-sec-eye-{}", ev.id))),
                                if revealed { Icon::EyeOff } else { Icon::Eye },
                                18.0,
                                t.text_3,
                            )
                            .on_click(cx.listener(move |app, _, _, cx| {
                                let next_rev = !app.state.secret_revealed.remove(&aid_eye);
                                if next_rev {
                                    app.state.secret_revealed.insert(aid_eye.clone());
                                }
                                if let Some(inp) = app.secret_inputs.get(&aid_eye) {
                                    inp.update(cx, |i, cx| i.set_masked(!next_rev, cx));
                                }
                                cx.notify();
                            })),
                        ),
                    ),
            );
        } else {
            card = card.child(
                div()
                    .w_full()
                    .min_h(px(48.0))
                    .px(px(12.0))
                    .rounded(px(M3Shape::MD))
                    .bg(t.surface_lowest)
                    .border_1()
                    .border_color(t.outline_variant)
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .child(div().flex_1().min_w_0().child(input_entity.clone()))
                    .child(
                        icon_btn(
                            ElementId::Name(SharedString::from(format!("{prefix}-sec-eye-{}", ev.id))),
                            if revealed { Icon::EyeOff } else { Icon::Eye },
                            18.0,
                            t.text_3,
                        )
                        .on_click(cx.listener(move |app, _, _, cx| {
                            let next_rev = !app.state.secret_revealed.remove(&aid_eye);
                            if next_rev {
                                app.state.secret_revealed.insert(aid_eye.clone());
                            }
                            if let Some(inp) = app.secret_inputs.get(&aid_eye) {
                                inp.update(cx, |i, cx| i.set_masked(!next_rev, cx));
                            }
                            cx.notify();
                        })),
                    ),
            );
        }

        card = card.child(
            div()
                .text_size(px(12.0))
                .text_color(t.text_3)
                .child("Stored in a private file on the server and never posted to chat."),
        );

        if let Some(err) = inline_err {
            card = card.child(
                div().text_size(px(12.5)).text_color(t.error).font_weight(FontWeight::MEDIUM).child(err.clone()),
            );
        }

        let aid_deny = aid.clone();
        let aid_give = aid.clone();
        let give_disabled = val_empty || inflight;
        let mut foot = div().flex().items_center().gap(px(8.0)).mt(px(4.0));
        if expires > 0.0 {
            let (exp_txt, exp_tone) = format_expiry(expires, now_secs());
            let exp_col = match exp_tone {
                "urgent" => t.error,
                "soon" => t.warn,
                _ => t.text_3,
            };
            foot = foot.child(
                div().flex_1().text_size(px(12.0)).font_weight(FontWeight::MEDIUM).text_color(exp_col).child(exp_txt),
            );
        } else {
            foot = foot.child(div().flex_1());
        }

        let mut refuse_btn =
            tonal_pill(ElementId::Name(SharedString::from(format!("{prefix}-sec-deny-{}", ev.id))), "Refuse", t)
                .h(px(52.0));
        if inflight {
            refuse_btn = refuse_btn.opacity(0.38);
        } else {
            refuse_btn = refuse_btn.on_click(cx.listener(move |app, _, _, cx| {
                app.decide_approval(aid_deny.clone(), "deny", None, None, cx);
            }));
        }

        let mut give_btn =
            filled_pill(ElementId::Name(SharedString::from(format!("{prefix}-sec-give-{}", ev.id))), "Give", t)
                .h(px(52.0))
                .child(icon(Icon::Check, 20.0, t.on_primary));
        if give_disabled {
            give_btn = give_btn.opacity(0.38);
        } else {
            give_btn = give_btn.on_click(cx.listener(move |app, _, _, cx| {
                app.submit_secret(aid_give.clone(), cx);
            }));
        }

        card = card.child(foot.child(refuse_btn).child(give_btn));
    }

    card
}

pub(crate) fn render_approval_card_with_prefix(
    app: &SeimeiApp,
    ev: &EventRecord,
    prefix: &str,
    cx: &mut Context<SeimeiApp>,
) -> Div {
    let action = ev.str_field("action").unwrap_or("");
    let is_secret = action == "secret" || ev.str_field("kind") == Some("secret") || ev.extra.get("secret").is_some();
    if is_secret {
        return render_secret_card(app, ev, prefix, cx);
    }

    let t = &app.theme;
    let aid = ev.str_field("aid").unwrap_or("").to_string();
    let is_question = action == "question";
    let is_plan = action == "plan";
    let is_edit = action == "edit";
    let is_perm = ev.extra.get("options").and_then(Value::as_array).is_some();

    let actor = who_name(ev.who.as_deref().or_else(|| ev.str_field("who")), &app.state.brand);
    let who_display = if ev.bool_field("subagent") { format!("{actor}'s subagent") } else { actor.to_string() };
    let target = ev.str_field("target").unwrap_or("");
    let title = ev.str_field("title").or(ev.text.as_deref()).map(String::from).unwrap_or_else(|| {
        if is_question {
            format!("{who_display} asked a question")
        } else if !target.is_empty() {
            format!("{who_display} wants to {target}")
        } else {
            "Approval needed".into()
        }
    });
    let sub = approval_sub(app, ev);
    let detail = ev
        .str_field("detail")
        .or_else(|| ev.str_field("cmd"))
        .or_else(|| ev.str_field("command"))
        .or_else(|| ev.str_field("body"))
        .unwrap_or("");

    let done = (!aid.is_empty()).then(|| app.state.approval_outcomes.get(&aid)).flatten();
    let status = done
        .and_then(|d| d["outcome"].as_str())
        .or_else(|| ev.str_field("status"))
        .or_else(|| ev.str_field("decision"));
    let settled = status.is_some();
    let inflight = !aid.is_empty() && app.state.approval_inflight.contains(&aid);
    let expires = ev.f64_field("expires").unwrap_or(0.0);

    if !settled && expires > 0.0 {
        app.ensure_expiry_ticker(cx);
    }

    let (badge_bg, badge_fg) = match status {
        Some("approved") | Some("allow") => (t.ok_container, t.ok),
        Some("denied") | Some("expired") => (t.error_container, t.error),
        Some(_) => (t.container_high, t.text_2),
        None if is_question => (t.warn, t.on_warn),
        None => (t.primary_container, t.on_primary_container),
    };
    let badge_icon = if is_plan {
        Icon::List
    } else if is_question {
        Icon::Question
    } else {
        Icon::Lock
    };

    // Open question cards use warm `warn_container` surface; settled questions collapse to neutral container without header.
    let card_bg = if !settled && is_question { t.warn_container } else { t.container };
    let border_col = if settled {
        gpui::transparent_black()
    } else if is_question {
        t.warn
    } else {
        t.primary
    };

    let mut card = div()
        .w_full()
        .p(px(16.0))
        .rounded(px(M3Shape::XL))
        .bg(card_bg)
        .border(px(1.5))
        .border_color(border_col)
        .flex()
        .flex_col()
        .gap(px(10.0));

    if !(settled && is_question) {
        let head_fg = if !settled && is_question { t.on_warn_container } else { t.text };
        let sub_fg = if !settled && is_question { t.on_warn_container.with_alpha(0.75) } else { t.text_3 };
        card = card.child(
            div()
                .flex()
                .items_center()
                .gap(px(12.0))
                .child(
                    div()
                        .flex_none()
                        .size(px(40.0))
                        .rounded(px(12.0))
                        .bg(badge_bg)
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(icon(badge_icon, 20.0, badge_fg)),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .child(
                            div().flex().flex_wrap().items_center().gap(px(6.0)).child(
                                div()
                                    .text_size(px(14.0))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(head_fg)
                                    .child(title),
                            ),
                        )
                        .when(!sub.is_empty(), |el| el.child(div().text_size(px(12.0)).text_color(sub_fg).child(sub))),
                ),
        );
    }

    if !detail.is_empty() {
        let expanded = app.state.expanded_cards.contains(&ev.id);
        let eid_exp = ev.id;
        let is_long: bool;
        if is_perm && is_edit {
            let (diff_el, long) = render_diff_body(detail, expanded, t);
            is_long = long;
            card = card.child(diff_el);
        } else if is_perm && is_plan {
            is_long = detail.lines().count() > 14 || detail.len() > 900;
            let shown = if is_long && !expanded {
                detail.lines().take(14).collect::<Vec<_>>().join("\n")
            } else {
                detail.to_string()
            };
            card = card.child(
                div()
                    .w_full()
                    .px(px(14.0))
                    .py(px(12.0))
                    .rounded(px(M3Shape::LG))
                    .bg(t.surface_lowest)
                    .child(render_markdown(&shown, false, &format!("{prefix}-plan-{}", ev.id), t, &app.media, cx)),
            );
        } else {
            is_long = detail.lines().count() > 8 || detail.len() > 480;
            let display_cmd = if is_long && !expanded {
                detail.lines().take(8).collect::<Vec<_>>().join("\n")
            } else {
                detail.to_string()
            };
            card = card.child(
                div()
                    .w_full()
                    .px(px(14.0))
                    .py(px(12.0))
                    .rounded(px(M3Shape::LG))
                    .bg(if !settled && is_question { t.surface.with_alpha(0.7) } else { t.surface_lowest })
                    .when(!is_question, |el| el.font(mono_font()))
                    .text_size(px(13.5))
                    .line_height(px(20.0))
                    .text_color(t.text)
                    .child(display_cmd),
            );
        }
        if is_long {
            card = card.child(
                div()
                    .id(ElementId::Name(SharedString::from(format!("{prefix}-card-more-{}", ev.id))))
                    .self_start()
                    .text_size(px(12.5))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(t.primary)
                    .cursor_pointer()
                    .on_click(cx.listener(move |app, _, _, cx| {
                        if !app.state.expanded_cards.remove(&eid_exp) {
                            app.state.expanded_cards.insert(eid_exp);
                        }
                        cx.notify();
                    }))
                    .child(if expanded { "Show less" } else { "Show more" }),
            );
        }
    }

    if let Some(st) = status {
        let chosen = done.and_then(|d| d["chosen"].as_str()).filter(|s| !s.is_empty());
        let note = done.and_then(|d| d["note"].as_str()).filter(|s| !s.is_empty());
        let by = done.and_then(|d| d["by"].as_str()).unwrap_or("");
        let label = format_settled_approval(st, is_question, is_plan, expires > 0.0, chosen, note, by, ev);
        let color = match st {
            "approved" | "allow" => t.ok,
            "denied" | "expired" => t.error,
            _ => t.text_3,
        };
        return card.child(div().text_size(px(13.0)).font_weight(FontWeight::MEDIUM).text_color(color).child(label));
    }

    if !aid.is_empty() {
        let opts = ev.extra.get("options").and_then(Value::as_array);
        let once_label = opts
            .and_then(|arr| arr.iter().find(|o| o["id"].as_str() == Some("once")))
            .and_then(|o| o["label"].as_str())
            .unwrap_or("Allow");
        let deny_label = opts
            .and_then(|arr| arr.iter().find(|o| o["id"].as_str() == Some("deny")))
            .and_then(|o| o["label"].as_str())
            .unwrap_or(if is_question { "Skip" } else { "Deny" });

        // Stacked full-width `.m3x-seg` option rows with `<code>rule</code>`, `o.sub`, `o.where`, and `broad` warning.
        let extra_opts: Vec<&Value> =
            opts.into_iter().flatten().filter(|o| !matches!(o["id"].as_str(), Some("once" | "deny") | None)).collect();
        if !extra_opts.is_empty() {
            let total = extra_opts.len();
            let mut seg_col = div().w_full().flex().flex_col().gap(px(2.0));
            for (oi, o) in extra_opts.into_iter().enumerate() {
                let oid = o["id"].as_str().unwrap_or("").to_string();
                let olabel = o["label"].as_str().unwrap_or(&oid);
                let okind = o["kind"].as_str().unwrap_or("");
                let orule = o["rule"].as_str().unwrap_or("");
                let owhere = o["where"].as_str().unwrap_or("");
                let osub = o["sub"].as_str().unwrap_or("");
                let broad = o["broad"].as_bool().unwrap_or(false);
                let aid_opt = aid.clone();

                let opt_bg = if is_question { t.surface } else { t.container_high };
                let opt_reduced = is_reduced_motion();
                let mut row = apply_stateful_group_radii(
                    div()
                        .id(ElementId::Name(SharedString::from(format!("{prefix}-opt-{}-{oi}", ev.id))))
                        .w_full()
                        .min_h(px(44.0))
                        .px(px(14.0))
                        .py(px(10.0))
                        .bg(opt_bg)
                        .hover(|s| s.bg(t.container_highest))
                        .active(move |s| if opt_reduced { s } else { s.rounded(px(M3Shape::MD)) })
                        .flex()
                        .flex_col()
                        .gap(px(3.0)),
                    oi,
                    total,
                    M3Shape::LG,
                    M3Shape::XS,
                );
                if !opt_reduced {
                    row = row.transitions(|tr| tr.bg(effects_fast()).rounded(spatial_fast()));
                }

                if okind == "rule" && !orule.is_empty() {
                    let prefix_txt = if olabel.starts_with("Always") { "Always allow " } else { "Allow " };
                    row = row.child(
                        div()
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .gap(px(5.0))
                            .text_size(px(13.5))
                            .text_color(t.text)
                            .child(prefix_txt)
                            .child(
                                div()
                                    .px(px(6.0))
                                    .py(px(1.0))
                                    .rounded(px(5.0))
                                    .bg(t.surface_lowest)
                                    .font(mono_font())
                                    .text_size(px(12.5))
                                    .child(orule.to_string()),
                            )
                            .when(!owhere.is_empty(), |el| {
                                el.child(div().text_size(px(12.0)).text_color(t.text_3).child(owhere.to_string()))
                            }),
                    );
                    if broad {
                        row = row.child(
                            div()
                                .mt(px(2.0))
                                .px(px(8.0))
                                .py(px(4.0))
                                .rounded(px(M3Shape::SM))
                                .bg(t.warn_container)
                                .text_color(t.on_warn_container)
                                .text_size(px(12.0))
                                .font_weight(FontWeight::MEDIUM)
                                .flex()
                                .items_center()
                                .gap(px(5.0))
                                .child(icon(Icon::Alert, 14.0, t.on_warn_container))
                                .child("Allows arbitrary commands"),
                        );
                    }
                } else if okind == "choice" || !osub.is_empty() {
                    row = row
                        .child(
                            div()
                                .text_size(px(14.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(t.text)
                                .child(olabel.to_string()),
                        )
                        .when(!osub.is_empty(), |el| {
                            el.child(div().text_size(px(12.5)).text_color(t.text_2).child(osub.to_string()))
                        });
                } else {
                    row = row.child(
                        div()
                            .text_size(px(13.5))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(t.text)
                            .child(olabel.to_string()),
                    );
                }

                if inflight {
                    row = row.opacity(0.38);
                } else {
                    row = row.cursor_pointer().on_click(cx.listener(move |app, _, _, cx| {
                        app.decide_approval(aid_opt.clone(), "approve", Some(oid.clone()), None, cx);
                    }));
                }
                seg_col = seg_col.child(row);
            }
            card = card.child(seg_col);
        }

        let note_open = app.state.deny_note_card.as_deref() == Some(aid.as_str());
        if note_open {
            let note_input = app.approval_notes.get(&aid).cloned().unwrap_or_else(|| app.deny_note_input.clone());
            let note_val = note_input.read(cx).value().trim().to_string();
            let send_disabled = inflight || (is_question && note_val.is_empty());
            let send_label = if is_question {
                "Answer"
            } else if is_plan {
                "Keep planning"
            } else {
                "Deny with note"
            };
            let aid_send = aid.clone();
            let aid_key = aid.clone();
            let note_inp_key = note_input.clone();

            card = card.child(
                div()
                    .w_full()
                    .flex()
                    .flex_col()
                    .gap(px(8.0))
                    .capture_key_down(cx.listener(move |app, ev: &KeyDownEvent, _, cx| {
                        let mods = ev.keystroke.modifiers;
                        if ev.keystroke.key.as_str() == "escape" {
                            cx.stop_propagation();
                            app.state.deny_note_card = None;
                            cx.notify();
                        } else if ev.keystroke.key.as_str() == "enter" && (mods.control || mods.platform) {
                            cx.stop_propagation();
                            let val = note_inp_key.read(cx).value().trim().to_string();
                            if is_question && val.is_empty() {
                                return;
                            }
                            let n = (!val.is_empty()).then_some(val);
                            if is_question {
                                app.decide_approval(aid_key.clone(), "approve", Some("other".into()), n, cx);
                            } else {
                                app.decide_approval(aid_key.clone(), "deny", Some("deny".into()), n, cx);
                            }
                        }
                    }))
                    .child(
                        div()
                            .w_full()
                            .min_h(px(56.0))
                            .p(px(10.0))
                            .rounded(px(M3Shape::MD))
                            .bg(t.surface_lowest)
                            .border_1()
                            .border_color(t.outline_variant)
                            .child(note_input.clone()),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_end()
                            .gap(px(8.0))
                            .child(
                                text_btn(
                                    ElementId::Name(SharedString::from(format!("{prefix}-note-cancel-{}", ev.id))),
                                    "Cancel",
                                    false,
                                    t,
                                )
                                .h(px(40.0))
                                .on_click(cx.listener(|app, _, _, cx| {
                                    app.state.deny_note_card = None;
                                    cx.notify();
                                })),
                            )
                            .child({
                                let mut go = filled_pill(
                                    ElementId::Name(SharedString::from(format!("{prefix}-deny-go-{}", ev.id))),
                                    send_label,
                                    t,
                                )
                                .h(px(40.0));
                                if send_disabled {
                                    go = go.opacity(0.38);
                                } else {
                                    let note_inp_click = note_input.clone();
                                    go = go.on_click(cx.listener(move |app, _, _, cx| {
                                        let val = note_inp_click.read(cx).value().trim().to_string();
                                        if is_question && val.is_empty() {
                                            return;
                                        }
                                        let n = (!val.is_empty()).then_some(val);
                                        if is_question {
                                            app.decide_approval(
                                                aid_send.clone(),
                                                "approve",
                                                Some("other".into()),
                                                n,
                                                cx,
                                            );
                                        } else {
                                            app.decide_approval(aid_send.clone(), "deny", Some("deny".into()), n, cx);
                                        }
                                    }));
                                }
                                go
                            }),
                    ),
            );
        } else {
            let aid_deny = aid.clone();
            let aid_note = aid.clone();
            let aid_allow = aid.clone();
            let actor_owned = actor.to_string();

            let mut foot = div().flex().items_center().gap(px(8.0)).mt(px(4.0));
            if expires > 0.0 {
                let (exp_txt, exp_tone) = format_expiry(expires, now_secs());
                let exp_col = match exp_tone {
                    "urgent" => t.error,
                    "soon" => t.warn,
                    _ => t.text_3,
                };
                foot = foot.child(
                    div()
                        .flex_1()
                        .font(tabular_font())
                        .text_size(px(12.0))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(exp_col)
                        .child(exp_txt),
                );
            } else {
                foot = foot.child(div().flex_1());
            }

            // Guard Note pen button strictly on `Array.isArray(ev.options)`.
            if is_perm {
                let mut note_btn = icon_btn(
                    ElementId::Name(SharedString::from(format!("{prefix}-dnote-{}", ev.id))),
                    Icon::Compose,
                    18.0,
                    if is_question { t.on_warn_container } else { t.text_2 },
                )
                .size(px(48.0));
                if inflight {
                    note_btn = note_btn.opacity(0.38);
                } else {
                    note_btn = note_btn.on_click(cx.listener(move |app, _, window, cx| {
                        let inp = app.ensure_approval_note_input(&aid_note, is_question, &actor_owned, cx);
                        app.state.deny_note_card = Some(aid_note.clone());
                        let focus = inp.read(cx).focus_handle(cx);
                        window.focus(&focus, cx);
                        cx.notify();
                    }));
                }
                foot = foot.child(note_btn);
            }

            let mut deny_btn =
                tonal_pill(ElementId::Name(SharedString::from(format!("{prefix}-deny-{}", ev.id))), deny_label, t)
                    .h(px(52.0))
                    .min_w(px(96.0));
            if inflight {
                deny_btn = deny_btn.opacity(0.38);
            } else {
                deny_btn = deny_btn.on_click(cx.listener(move |app, _, _, cx| {
                    app.decide_approval(aid_deny.clone(), "deny", Some("deny".into()), None, cx);
                }));
            }
            foot = foot.child(deny_btn);

            if !is_question {
                let mut allow_btn = filled_pill(
                    ElementId::Name(SharedString::from(format!("{prefix}-allow-{}", ev.id))),
                    once_label,
                    t,
                )
                .h(px(52.0))
                .min_w(px(124.0))
                .child(icon(Icon::Check, 20.0, t.on_primary));
                if inflight {
                    allow_btn = allow_btn.opacity(0.38);
                } else {
                    allow_btn = allow_btn.on_click(cx.listener(move |app, _, _, cx| {
                        app.decide_approval(aid_allow.clone(), "approve", Some("once".into()), None, cx);
                    }));
                }
                foot = foot.child(allow_btn);
            }
            card = card.child(foot);
        }
    }

    card
}

#[allow(clippy::too_many_arguments)]
fn format_settled_approval(
    st: &str,
    is_question: bool,
    is_plan: bool,
    had_expires: bool,
    chosen: Option<&str>,
    note: Option<&str>,
    by: &str,
    ev: &EventRecord,
) -> String {
    if is_question {
        return match st {
            "approved" | "allow" => {
                if let Some(c) = chosen {
                    format!("Answered: {c}")
                } else if let Some(n) = note {
                    format!("Answered: \u{201C}{n}\u{201D}")
                } else {
                    "Answered".into()
                }
            }
            "expired" => "Timed out".into(),
            "denied" => {
                if by == "chat" {
                    "Answered in chat".into()
                } else {
                    "Skipped".into()
                }
            }
            other => other.to_string(),
        };
    }
    match st {
        "expired" => {
            if had_expires {
                "Timed out (denied)".into()
            } else {
                "No answer (denied)".into()
            }
        }
        "approved" | "allow" => {
            if is_plan {
                return "Approved".into();
            }
            match chosen {
                None | Some("Allow") => "Allowed once".into(),
                Some(c) if c.starts_with("Always allow") => c.replacen("Always allow", "Always allowed", 1),
                Some(c) if c.starts_with("Allow ") => c.replacen("Allow ", "Allowed ", 1),
                Some(c) => c.to_string(),
            }
        }
        "denied" => {
            if by == "chat" {
                "Denied (replied in chat)".into()
            } else if let Some(n) = note {
                format!("Denied: \u{201C}{n}\u{201D}")
            } else {
                "Denied".into()
            }
        }
        "cancelled" => "Cancelled".into(),
        "restart" => "Server restarted (denied)".into(),
        other => ev.str_field("outcome").unwrap_or(other).to_string(),
    }
}

// ---------------------------------------------------------------------------
// Worker cards
// ---------------------------------------------------------------------------

fn first_line_sentence(text: &str) -> String {
    let first = text.lines().find(|l| !l.trim().is_empty()).unwrap_or("").trim();
    if let Some(pos) = first.find(". ") {
        return first[..=pos].to_string();
    }
    if first.chars().count() > 160 {
        let s: String = first.chars().take(157).collect();
        return format!("{s}\u{2026}");
    }
    first.to_string()
}

fn worker_model_label(ev: &EventRecord) -> String {
    let model = ev.str_field("model").unwrap_or("").trim();
    let effort = ev.str_field("effort").unwrap_or("").trim();
    let short_model: String = match model.to_ascii_lowercase().as_str() {
        m if m.contains("opus") => "Opus".into(),
        m if m.contains("sonnet") => "Sonnet".into(),
        m if m.contains("haiku") => "Haiku".into(),
        _ => {
            let mut ch = model.chars();
            match ch.next() {
                Some(c) => format!("{}{}", c.to_uppercase(), ch.as_str()),
                None => String::new(),
            }
        }
    };
    let cap_effort = if effort.is_empty() {
        String::new()
    } else {
        let mut ch = effort.chars();
        match ch.next() {
            Some(c) => format!("{}{}", c.to_uppercase(), ch.as_str()),
            None => String::new(),
        }
    };
    match (short_model.is_empty(), cap_effort.is_empty()) {
        (false, false) => format!("{short_model}, {cap_effort}"),
        (false, true) => short_model,
        (true, false) => cap_effort,
        (true, true) => String::new(),
    }
}

fn render_worker_card(
    app: &SeimeiApp,
    ev: &EventRecord,
    asking_settled_label: Option<&'static str>,
    cx: &mut Context<SeimeiApp>,
) -> AnyElement {
    let t = &app.theme;
    let wid = ev.str_field("worker_id").or_else(|| ev.str_field("worker")).unwrap_or("").to_string();
    let name = ev.str_field("name").unwrap_or("agent");
    let state = ev.str_field("state").or_else(|| ev.str_field("event")).unwrap_or("done");
    let body = ev.text.as_deref().or_else(|| ev.str_field("summary")).unwrap_or("");
    let eid = ev.id;
    let is_long = body.lines().count() > 10 || body.len() > 600;
    let expanded = app.state.expanded_cards.contains(&eid);
    let shown_body =
        if is_long && !expanded { body.lines().take(10).collect::<Vec<_>>().join("\n") } else { body.to_string() };

    if state == "asking" {
        if let Some(settled_lbl) = asking_settled_label {
            // Settled asking card collapses cleanly to neutral container with Done/Answered/Closed badge
            let mut card = div()
                .w_full()
                .p(px(16.0))
                .rounded(px(M3Shape::XL))
                .bg(t.container)
                .flex()
                .flex_col()
                .gap(px(10.0))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(8.0))
                        .child(
                            div().flex().flex_wrap().items_center().gap(px(6.0)).child(
                                div()
                                    .id(ElementId::Name(SharedString::from(format!("wc-asked-{}", ev.id))))
                                    .text_size(px(15.0))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(t.text)
                                    .cursor_pointer()
                                    .on_click(cx.listener(move |app, _, _, cx| {
                                        if !wid.is_empty() {
                                            app.open_worker_detail(wid.clone(), cx);
                                        }
                                    }))
                                    .child(name.to_string()),
                            ),
                        )
                        .child(
                            div()
                                .px(px(10.0))
                                .py(px(2.0))
                                .rounded_full()
                                .bg(t.container_high)
                                .text_color(t.text_3)
                                .text_size(px(12.0))
                                .font_weight(FontWeight::MEDIUM)
                                .child(settled_lbl),
                        ),
                );
            if !shown_body.is_empty() {
                card = card.child(render_markdown(&shown_body, false, &format!("wask-s-{}", ev.id), t, &app.media, cx));
            }
            return card.into_any_element();
        }

        let wid_open = wid.clone();
        let wid_ans = wid.clone();
        let wid_settle = wid.clone();
        let mut card = div()
            .w_full()
            .p(px(16.0))
            .rounded(px(M3Shape::XL))
            .bg(t.warn_container)
            .flex()
            .flex_col()
            .gap(px(12.0))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(12.0))
                    .child(shaped_badge(
                        shape_of(name),
                        40.0,
                        t.warn,
                        t.on_warn,
                        Some((Icon::Question, 20.0)),
                        false,
                        phase_ms(name),
                        app.freeze_motion,
                    ))
                    .child(
                        div().flex_1().flex().flex_wrap().items_center().gap(px(6.0)).child(
                            div()
                                .text_size(px(16.0))
                                .font_weight(FontWeight::BOLD)
                                .text_color(t.on_warn_container)
                                .child(name.to_string()),
                        ),
                    )
                    .child(
                        div()
                            .id(ElementId::Name(SharedString::from(format!("wc-settle-{}", ev.id))))
                            .h(px(36.0))
                            .px(px(12.0))
                            .rounded_full()
                            .bg(t.surface.with_alpha(0.55))
                            .text_color(t.on_warn_container)
                            .text_size(px(12.5))
                            .font_weight(FontWeight::MEDIUM)
                            .flex()
                            .items_center()
                            .gap(px(5.0))
                            .cursor_pointer()
                            .on_click(cx.listener(move |app, _, _, cx| {
                                if !wid_settle.is_empty() {
                                    app.settle_worker_card(wid_settle.clone(), cx);
                                }
                            }))
                            .child(icon(Icon::Check, 15.0, t.on_warn_container))
                            .child("Mark done"),
                    ),
            );
        if !shown_body.is_empty() {
            card = card.child(render_markdown(&shown_body, false, &format!("wask-{}", ev.id), t, &app.media, cx));
            if is_long {
                card = card.child(
                    div()
                        .id(ElementId::Name(SharedString::from(format!("wc-ask-more-{}", ev.id))))
                        .self_start()
                        .text_size(px(12.5))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(t.on_warn_container)
                        .cursor_pointer()
                        .on_click(cx.listener(move |app, _, _, cx| {
                            if !app.state.expanded_cards.remove(&eid) {
                                app.state.expanded_cards.insert(eid);
                            }
                            cx.notify();
                        }))
                        .child(if expanded { "Show less" } else { "Show more" }),
                );
            }
        }
        return card
            .child(
                div()
                    .flex()
                    .gap(px(8.0))
                    .child(
                        tonal_pill(ElementId::Name(SharedString::from(format!("wc-open-{}", ev.id))), "Open", t)
                            .flex_1()
                            .h(px(48.0))
                            .on_click(cx.listener(move |app, _, window, cx| {
                                if !wid_open.is_empty() {
                                    app.open_worker_and_focus(wid_open.clone(), false, window, cx);
                                }
                            })),
                    )
                    .child(
                        div()
                            .id(ElementId::Name(SharedString::from(format!("wc-ans-{}", ev.id))))
                            .flex_1()
                            .h(px(48.0))
                            .rounded(px(24.0))
                            .bg(t.warn)
                            .text_color(t.on_warn)
                            .text_size(px(14.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor_pointer()
                            .on_click(cx.listener(move |app, _, window, cx| {
                                if !wid_ans.is_empty() {
                                    app.open_worker_and_focus(wid_ans.clone(), true, window, cx);
                                }
                            }))
                            .child("Answer"),
                    ),
            )
            .into_any_element();
    }

    // Compact `.evline` for `summoned` showing model/effort (web/chat.js:638,663 + web/style.css:1569).
    if state == "summoned" {
        let model_lbl = worker_model_label(ev);
        return div()
            .id(ElementId::Name(SharedString::from(format!("wc-sum-{}", ev.id))))
            .self_start()
            .max_w_full()
            .min_h(px(48.0))
            .pl(px(16.0))
            .pr(px(8.0))
            .py(px(8.0))
            .rounded(px(M3Shape::MD))
            .bg(t.container)
            .hover(|s| s.bg(t.container_high))
            .active(|s| s.rounded(px(M3Shape::LG)))
            .flex()
            .items_center()
            .gap(px(8.0))
            .cursor_pointer()
            .on_click(cx.listener(move |app, _, _, cx| {
                if !wid.is_empty() {
                    app.open_worker_detail(wid.clone(), cx);
                }
            }))
            .child(
                div()
                    .min_w_0()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .child(
                        div()
                            .text_size(px(14.0))
                            .line_height(px(20.0))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(t.text)
                            .child(name.to_string()),
                    )
                    .when(!model_lbl.is_empty(), |el| {
                        el.child(div().text_size(px(12.0)).line_height(px(16.0)).text_color(t.text_3).child(model_lbl))
                    }),
            )
            .child(icon(Icon::ChevronRight, 20.0, t.text_3))
            .into_any_element();
    }

    if state == "failed" {
        let summary = first_line_sentence(body);
        return div()
            .id(ElementId::Name(SharedString::from(format!("wc-fail-{}", ev.id))))
            .w_full()
            .px(px(18.0))
            .py(px(12.0))
            .rounded(px(M3Shape::XL))
            .bg(t.error_container)
            .text_color(t.on_error_container)
            .flex()
            .items_center()
            .gap(px(10.0))
            .cursor_pointer()
            .on_click(cx.listener(move |app, _, _, cx| {
                if !wid.is_empty() {
                    app.open_worker_detail(wid.clone(), cx);
                }
            }))
            .child(
                div()
                    .flex_1()
                    .flex()
                    .flex_col()
                    .gap(px(2.0))
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .gap(px(6.0))
                            .child(div().font_weight(FontWeight::MEDIUM).child(format!("{name} failed"))),
                    )
                    .when(!summary.is_empty(), |el| el.child(div().text_size(px(12.5)).opacity(0.85).child(summary))),
            )
            .child(icon(Icon::ChevronRight, 18.0, t.on_error_container))
            .into_any_element();
    }

    if state == "stopped" {
        return div()
            .self_center()
            .text_size(px(12.0))
            .font_weight(FontWeight::MEDIUM)
            .text_color(t.text_3)
            .child(format!("{name} was stopped"))
            .into_any_element();
    }

    if state == "interrupted" {
        return div()
            .self_center()
            .text_size(px(12.0))
            .font_weight(FontWeight::MEDIUM)
            .text_color(t.text_3)
            .child(format!("{name} was interrupted by a restart"))
            .into_any_element();
    }

    // Standard grouped report card (`done`) with Show more clip and hover `.rbtn` reply button
    let group_name = format!("wrep-grp-{}", ev.id);
    let mut wrap =
        div().group(SharedString::from(group_name.clone())).relative().w_full().flex().flex_col().gap(px(2.0));
    let has_body = !shown_body.is_empty();
    let header_row = div()
        .id(ElementId::Name(SharedString::from(format!("wc-rep-{}", ev.id))))
        .w_full()
        .min_h(px(48.0))
        .px(px(16.0))
        .py(px(10.0))
        .bg(t.container)
        .rounded_t(px(M3Shape::XL))
        .rounded_b(px(if has_body { M3Shape::XS } else { M3Shape::XL }))
        .flex()
        .items_center()
        .gap(px(8.0))
        .cursor_pointer()
        .on_click(cx.listener(move |app, _, _, cx| {
            if !wid.is_empty() {
                app.open_worker_detail(wid.clone(), cx);
            }
        }))
        .child(
            div()
                .flex_1()
                .flex()
                .flex_wrap()
                .items_center()
                .gap(px(6.0))
                .child(div().font_weight(FontWeight::MEDIUM).text_color(t.text).child(name.to_string()))
                .child(div().text_color(t.text_2).child(match state {
                    "done" => "finished".to_string(),
                    other => other.to_string(),
                })),
        )
        .child(icon(Icon::ChevronRight, 18.0, t.text_3));
    wrap = wrap.child(header_row);

    if has_body {
        let mut body_box = div()
            .w_full()
            .px(px(16.0))
            .py(px(12.0))
            .bg(t.container)
            .rounded_t(px(M3Shape::XS))
            .rounded_b(px(M3Shape::XL))
            .text_size(px(14.0))
            .line_height(px(20.0))
            .text_color(t.text)
            .flex()
            .flex_col()
            .gap(px(6.0))
            .child(render_markdown(&shown_body, false, &format!("wrep-{}", ev.id), t, &app.media, cx));
        if is_long {
            body_box = body_box.child(
                div()
                    .id(ElementId::Name(SharedString::from(format!("wc-rep-more-{}", ev.id))))
                    .self_start()
                    .text_size(px(12.5))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(t.primary)
                    .cursor_pointer()
                    .on_click(cx.listener(move |app, _, _, cx| {
                        if !app.state.expanded_cards.remove(&eid) {
                            app.state.expanded_cards.insert(eid);
                        }
                        cx.notify();
                    }))
                    .child(if expanded { "Show less" } else { "Show more" }),
            );
        }
        wrap = wrap.child(body_box);
    }

    if state == "done" && ev.id > 0 {
        let reply_preview: String =
            if body.is_empty() { format!("{name} finished") } else { body.chars().take(120).collect() };
        wrap =
            wrap.child(render_hover_reply_btn(format!("rbtn-wrep-{}", ev.id), group_name, ev.id, reply_preview, t, cx));
    }

    wrap.into_any_element()
}

// ---------------------------------------------------------------------------
// Artifact & File / Inline Audio Events
// ---------------------------------------------------------------------------

pub(crate) fn render_artifact_card(ev: &EventRecord, t: &SeimeiTheme, cx: &mut Context<SeimeiApp>) -> impl IntoElement {
    let id = ev.str_field("artifact").unwrap_or("").to_string();
    let title = ev.str_field("title").unwrap_or("Artifact").to_string();
    let kind = ev.str_field("kind").unwrap_or("html").to_uppercase();
    let size = ev.u64_field("size").unwrap_or(0);
    let (id_c, title_c, kind_c) = (id.clone(), title.clone(), kind.clone());

    div()
        .id(ElementId::Name(SharedString::from(format!("art-{}", ev.id))))
        .w_full()
        .max_w(px(360.0))
        .p(px(10.0))
        .rounded(px(M3Shape::LG))
        .bg(t.container_high)
        .flex()
        .items_center()
        .gap(px(12.0))
        .cursor_pointer()
        .on_click(cx.listener(move |app, _, _, cx| {
            app.open_artifact_modal(id_c.clone(), title_c.clone(), kind_c.clone(), size, cx);
        }))
        .child(
            div()
                .flex_none()
                .size(px(40.0))
                .rounded(px(M3Shape::SM))
                .bg(t.tonal)
                .flex()
                .items_center()
                .justify_center()
                .child(icon(Icon::Code, 20.0, t.on_tonal)),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap(px(3.0))
                .child(
                    div()
                        .text_size(px(14.0))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(t.text)
                        .truncate()
                        .child(title),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.0))
                        .child(
                            div()
                                .px(px(6.0))
                                .py(px(1.0))
                                .rounded(px(M3Shape::XS))
                                .bg(t.tonal)
                                .text_color(t.on_tonal)
                                .font(mono_font())
                                .text_size(px(11.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .child(kind),
                        )
                        .child(div().text_size(px(12.0)).text_color(t.text_3).child(format_bytes(size))),
                ),
        )
        .child({
            let tonal_hover = state_layer_hover(t.on_tonal, t.tonal);
            let tonal_press = state_layer_press(t.on_tonal, t.tonal);
            div()
                .id(("art-open", ev.id))
                .h(px(36.0))
                .px(px(14.0))
                .rounded_full()
                .bg(t.tonal)
                .text_color(t.on_tonal)
                .hover(move |s| s.bg(tonal_hover))
                .active(move |s| s.bg(tonal_press))
                .text_size(px(13.0))
                .font_weight(FontWeight::MEDIUM)
                .flex()
                .items_center()
                .child("Open")
        })
}

fn file_kind_label(kind: &str) -> &'static str {
    match kind {
        "pdf" => "PDF",
        "archive" => "Zip",
        "audio" => "Audio",
        "video" => "Video",
        "image" => "Image",
        "code" => "Code",
        "text" => "Text",
        _ => "File",
    }
}

fn file_kind_icon(kind: &str) -> Icon {
    match kind {
        "archive" => Icon::FileArchive,
        "audio" => Icon::FileAudio,
        "video" => Icon::FileVideo,
        "image" => Icon::FileImage,
        "code" => Icon::Code,
        "text" | "pdf" => Icon::FileDoc,
        _ => Icon::FileDoc,
    }
}

fn audio_ext_for_event(ev: &EventRecord) -> Option<String> {
    let name = ev.str_field("name").unwrap_or("");
    if let Some((_, ext)) = name.rsplit_once('.') {
        let lower = ext.to_ascii_lowercase();
        if matches!(lower.as_str(), "flac" | "mp3" | "wav" | "m4a" | "aac" | "ogg" | "oga" | "opus" | "weba") {
            return Some(lower);
        }
    }
    let mime = ev.str_field("mime").unwrap_or("").to_ascii_lowercase();
    if mime.starts_with("audio/") && !mime.contains("midi") {
        return Some("audio".into());
    }
    None
}

fn fmt_audio_time(secs: f32) -> String {
    if !secs.is_finite() || secs < 0.0 {
        return "0:00".into();
    }
    let s = secs.floor() as u64;
    let h = s / 3600;
    let m = (s % 3600) / 60;
    let r = s % 60;
    if h > 0 { format!("{h}:{m:02}:{r:02}") } else { format!("{m}:{r:02}") }
}

/// Interactive file event (authenticated download, 30-day expiry, sharer, caption, inline `.achip` audio player).
fn render_file_event_interactive(app: &SeimeiApp, ev: &EventRecord, cx: &mut Context<SeimeiApp>) -> Div {
    let t = &app.theme;
    let upload_id = ev.str_field("file").or_else(|| ev.str_field("id")).unwrap_or("").to_string();
    let name = ev.str_field("name").unwrap_or("file").to_string();
    let size = ev.u64_field("size").unwrap_or(0);
    let kind = ev.str_field("kind").unwrap_or("file");
    let caption = ev.str_field("caption").unwrap_or("");
    let expired = ev.t > 0.0 && (now_secs() - ev.t) > KEEP_FILE_SECS;

    let mut fig = div().max_w(px(380.0)).flex().flex_col().gap(px(6.0));
    if let Some(sh) = render_sharer(app, ev, "sent you a file", cx) {
        fig = fig.child(sh);
    }

    if !expired
        && !upload_id.is_empty()
        && let Some(ext) = audio_ext_for_event(ev)
    {
        fig = fig.child(render_audio_chip(app, ev.id, upload_id, name, size, ext, cx));
    } else {
        let what = format!("{} {}", format_bytes(size), file_kind_label(kind));
        let sub = if expired { format!("{what} (Expired)") } else { what };
        let mut chip = div()
            .id(ElementId::Name(SharedString::from(format!("fchip-{}", ev.id))))
            .w_full()
            .max_w(px(340.0))
            .p(px(10.0))
            .rounded(px(M3Shape::LG))
            .bg(t.container_high)
            .flex()
            .items_center()
            .gap(px(12.0))
            .child(
                div()
                    .flex_none()
                    .size(px(40.0))
                    .rounded(px(M3Shape::SM))
                    .bg(t.tonal)
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(icon(file_kind_icon(kind), 20.0, t.on_tonal)),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .text_size(px(14.0))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(t.text)
                            .truncate()
                            .child(name.clone()),
                    )
                    .child(div().text_size(px(12.0)).text_color(t.text_3).child(sub)),
            );

        if !expired && !upload_id.is_empty() {
            let api_path = format!("api/uploads/{upload_id}?download=1");
            chip = chip
                .cursor_pointer()
                .hover(|s| s.bg(t.container_highest))
                .child(icon(Icon::Download, 18.0, t.text_3))
                .on_click(cx.listener(move |app, _, _, cx| {
                    app.download_chat_file(api_path.clone(), name.clone(), cx);
                }));
        } else {
            chip = chip.opacity(0.55);
        }
        fig = fig.child(chip);
    }

    if !caption.is_empty() {
        fig = fig.child(div().text_size(px(13.0)).text_color(t.text_2).child(caption.to_string()));
    }
    fig
}

fn render_audio_chip(
    app: &SeimeiApp,
    event_id: u64,
    upload_id: String,
    name: String,
    size: u64,
    ext: String,
    cx: &mut Context<SeimeiApp>,
) -> Div {
    let t = &app.theme;
    let active = app.state.audio_playing.as_ref().filter(|s| s.event_id == event_id);
    let playing = active.is_some_and(|s| s.playing);
    let elapsed = active.map(|s| s.elapsed_secs).unwrap_or(0.0);
    let duration = active.map(|s| s.duration_secs).unwrap_or(0.0);
    let pct = if duration > 0.0 { (elapsed / duration).clamp(0.0, 1.0) } else { 0.0 };
    let time_label = if duration > 0.0 {
        format!("{} / {}", fmt_audio_time(elapsed), fmt_audio_time(duration))
    } else {
        fmt_audio_time(elapsed)
    };
    let err = app.audio_error_for(event_id);

    let uid_play = upload_id.clone();
    let name_play = name.clone();
    let ext_play = ext.clone();
    let dl_path = format!("api/uploads/{upload_id}?download=1");
    let name_dl = name.clone();

    let mut card =
        div().w_full().p(px(12.0)).rounded(px(M3Shape::LG)).bg(t.container_high).flex().flex_col().gap(px(10.0)).child(
            div()
                .flex()
                .items_center()
                .gap(px(10.0))
                .child(
                    div()
                        .id(ElementId::Name(SharedString::from(format!("achip-play-{event_id}"))))
                        .flex_none()
                        .size(px(40.0))
                        .rounded_full()
                        .bg(t.primary)
                        .text_color(t.on_primary)
                        .text_size(px(14.0))
                        .font_weight(FontWeight::BOLD)
                        .flex()
                        .items_center()
                        .justify_center()
                        .cursor_pointer()
                        .on_click(cx.listener(move |app, _, _, cx| {
                            app.toggle_audio_play(event_id, uid_play.clone(), name_play.clone(), ext_play.clone(), cx);
                        }))
                        .child(if playing { "\u{275A}\u{275A}" } else { "\u{25B6}" }),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .gap(px(2.0))
                        .child(
                            div()
                                .text_size(px(14.0))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(t.text)
                                .truncate()
                                .child(name),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(6.0))
                                .when(ext != "audio", |el| {
                                    el.child(
                                        div()
                                            .px(px(6.0))
                                            .py(px(1.0))
                                            .rounded(px(M3Shape::XS))
                                            .bg(t.tonal)
                                            .text_color(t.on_tonal)
                                            .font(mono_font())
                                            .text_size(px(10.5))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .child(ext.to_uppercase()),
                                    )
                                })
                                .child(div().text_size(px(12.0)).text_color(t.text_3).child(format_bytes(size))),
                        ),
                )
                .child(
                    icon_btn(
                        ElementId::Name(SharedString::from(format!("achip-dl-{event_id}"))),
                        Icon::Download,
                        18.0,
                        t.text_3,
                    )
                    .size(px(36.0))
                    .on_click(cx.listener(move |app, _, _, cx| {
                        app.download_chat_file(dl_path.clone(), name_dl.clone(), cx);
                    })),
                ),
        );

    // Seek bar (20 clickable segments for smooth scrubbing across 0%..100%) + elapsed/duration clock.
    let mut seek_row = div().flex_1().h(px(20.0)).flex().items_center().gap(px(2.0));
    let segs = 20usize;
    for i in 0..segs {
        let ratio = (i as f32 + 0.5) / (segs as f32);
        let filled = ((i as f32) / (segs as f32)) <= pct && pct > 0.0;
        seek_row = seek_row.child(
            div()
                .id(ElementId::Name(SharedString::from(format!("achip-seek-{event_id}-{i}"))))
                .flex_1()
                .h(px(6.0))
                .rounded_full()
                .bg(if filled { t.primary } else { t.outline_variant })
                .cursor_pointer()
                .on_click(cx.listener(move |app, _, _, cx| {
                    app.seek_audio(event_id, ratio, cx);
                })),
        );
    }

    card = card.child(
        div()
            .flex()
            .items_center()
            .gap(px(10.0))
            .child(seek_row)
            .child(div().font(mono_font()).text_size(px(11.5)).text_color(t.text_3).child(time_label)),
    );

    if let Some(e) = err {
        card = card.child(div().text_size(px(12.0)).text_color(t.error).child(e));
    }
    card
}

/// Static file chip helper preserved for `views/agents.rs`.
pub(crate) fn render_file_event(ev: &EventRecord, t: &SeimeiTheme) -> Div {
    let name = ev.str_field("name").unwrap_or("file");
    let size = ev.u64_field("size").unwrap_or(0);
    let kind = ev.str_field("kind").unwrap_or("file");
    let expired = ev.t > 0.0 && (now_secs() - ev.t) > KEEP_FILE_SECS;
    let sub = if expired {
        format!("{} {} (Expired)", format_bytes(size), file_kind_label(kind))
    } else {
        format!("{} {}", format_bytes(size), file_kind_label(kind))
    };
    div()
        .max_w(px(340.0))
        .p(px(10.0))
        .rounded(px(M3Shape::LG))
        .bg(t.container_high)
        .when(expired, |el| el.opacity(0.55))
        .flex()
        .items_center()
        .gap(px(12.0))
        .child(
            div()
                .size(px(40.0))
                .rounded(px(M3Shape::SM))
                .bg(t.tonal)
                .flex()
                .items_center()
                .justify_center()
                .child(icon(file_kind_icon(kind), 20.0, t.on_tonal)),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .child(
                    div()
                        .text_size(px(14.0))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(t.text)
                        .truncate()
                        .child(name.to_string()),
                )
                .child(div().text_size(px(12.0)).text_color(t.text_3).child(sub)),
        )
        .when(!expired, |el| el.child(icon(Icon::Download, 18.0, t.text_3)))
}

/// A compact expandable pill for a peer-to-peer or shared-channel message (`hopCard` in web/chat.js).
pub(crate) fn render_hop_card(app: &SeimeiApp, ev: &EventRecord, cx: &mut Context<SeimeiApp>) -> Div {
    let t = &app.theme;
    let parts = timeline::hop_parts(ev);
    let key = ev.id_key();
    let open = app.state.expanded_hops.contains(&key);
    let toggle_key = key.clone();
    let mut chip = div()
        .id(ElementId::Name(SharedString::from(format!("hop-chip-{key}"))))
        .flex()
        .items_center()
        .gap(px(8.0))
        .cursor_pointer()
        .on_click(cx.listener(move |app, _, _, cx| {
            if !app.state.expanded_hops.remove(&toggle_key) {
                app.state.expanded_hops.insert(toggle_key.clone());
            }
            cx.notify();
        }))
        .child(icon(if parts.channel { Icon::Webhook } else { Icon::Reply }, 15.0, t.text_2))
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(5.0))
                .text_size(px(13.0))
                .text_color(t.text_2)
                .child(div().font_weight(FontWeight::SEMIBOLD).text_color(t.text).child(parts.from.clone()))
                .child(div().text_color(t.text_3).child("\u{2192}"))
                .child(div().font_weight(FontWeight::SEMIBOLD).text_color(t.text).child(parts.to.clone())),
        );
    if parts.rotated {
        chip = chip.child(
            div()
                .px(px(6.0))
                .py(px(1.0))
                .rounded_full()
                .bg(t.container_high)
                .text_size(px(11.0))
                .text_color(t.text_3)
                .child("rotated"),
        );
    }
    if parts.hop > 0 && parts.cap > 0 {
        chip = chip.child(div().text_size(px(11.0)).text_color(t.text_3).child(format!("{}/{}", parts.hop, parts.cap)));
    }
    chip = chip.child(icon(if open { Icon::ChevronUp } else { Icon::ChevronDown }, 16.0, t.text_3));
    let mut card = div()
        .w_full()
        .px(px(14.0))
        .py(px(10.0))
        .rounded(px(M3Shape::LG))
        .bg(t.container)
        .flex()
        .flex_col()
        .gap(px(6.0))
        .child(chip);
    if open {
        if let Some(sub) = &parts.sub {
            card = card.child(div().text_size(px(12.0)).text_color(t.text_3).child(sub.clone()));
        }
        if !parts.text.trim().is_empty() {
            card = card.child(render_markdown(&parts.text, true, &format!("hop-{key}"), t, &app.media, cx));
        }
    } else if !parts.preview.is_empty() {
        card = card.child(div().text_size(px(12.0)).text_color(t.text_3).truncate().child(parts.preview.clone()));
    }
    card
}

/// One streaming assistant bubble (`onDelta` in web/chat.js): quick replies get the Alongside box.
fn render_live_stream(
    app: &SeimeiApp,
    key: &str,
    stream: &LiveStream,
    is_traj: bool,
    cx: &mut Context<SeimeiApp>,
) -> Div {
    let t = &app.theme;
    if !is_quick_stream(key) {
        return render_markdown(&stream.text, true, &format!("live-{key}"), t, &app.media, cx);
    }
    let mut qbox = div()
        .w_full()
        .px(px(14.0))
        .py(px(10.0))
        .rounded(px(M3Shape::LG))
        .bg(t.container)
        .border_l(px(3.0))
        .border_color(t.primary)
        .flex()
        .flex_col()
        .gap(px(6.0))
        .child(
            div()
                .self_start()
                .px(px(8.0))
                .py(px(1.0))
                .rounded_full()
                .bg(t.primary_container)
                .text_color(t.on_primary_container)
                .text_size(px(11.0))
                .font_weight(FontWeight::MEDIUM)
                .child("Alongside"),
        );
    if let Some(re_id) = stream.re {
        let preview = app
            .state
            .events
            .iter()
            .find(|e| e.id == re_id)
            .and_then(|e| e.text.as_deref())
            .unwrap_or("Message")
            .chars()
            .take(80)
            .collect::<String>();
        qbox = qbox.child(render_quote_anchor(
            format!("live-re-{key}"),
            &preview,
            re_id,
            if is_traj { "t" } else { "c" },
            t.text_2,
            t.container_high,
            cx,
        ));
    }
    qbox.child(render_markdown(&stream.text, true, &format!("live-{key}"), t, &app.media, cx))
}

fn render_trajectory_fold(
    first_id: u64,
    goto_id: u64,
    label: &str,
    t: &SeimeiTheme,
    cx: &mut Context<SeimeiApp>,
) -> impl IntoElement {
    div()
        .id(ElementId::Name(SharedString::from(format!("fold-{first_id}"))))
        .w_full()
        .min_h(px(48.0))
        .px(px(18.0))
        .py(px(12.0))
        .rounded(px(M3Shape::XL))
        .bg(t.container)
        .flex()
        .items_center()
        .justify_between()
        .gap(px(12.0))
        .cursor_pointer()
        .on_click(cx.listener(move |app, _, _, cx| app.jump_to_chat_event_in_lane("t", goto_id, cx)))
        .child(div().text_size(px(14.0)).text_color(t.text_3).child(label.to_string()))
        .child(div().text_size(px(14.0)).font_weight(FontWeight::MEDIUM).text_color(t.primary).child("Trajectory"))
}

fn render_hello(app: &SeimeiApp) -> Div {
    let t = &app.theme;
    div()
        .w_full()
        .min_h(px(420.0))
        .flex_1()
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .gap(px(10.0))
        .child(shaped_badge(
            "soft-burst",
            72.0,
            t.primary_container,
            t.on_primary_container,
            Some((Icon::Mark, 40.0)),
            false,
            0,
            app.freeze_motion,
        ))
        .child(
            div()
                .text_size(px(22.0))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(t.text)
                .child(app.state.brand.clone()),
        )
        .child(div().text_size(px(14.0)).text_color(t.text_3).child("Ask anything, or hand off a task"))
}

fn away_since_subtitle(away_since_ms: Option<u64>) -> String {
    match away_since_ms {
        Some(ms) if ms > 0 => format!("Since {}. Reconnects on its own.", clock_local(ms as f64 / 1000.0)),
        _ => "Reconnects on its own.".into(),
    }
}

fn render_away_banner(app: &SeimeiApp, cx: &mut Context<SeimeiApp>) -> Div {
    let t = &app.theme;
    let sub = away_since_subtitle(app.state.away_since_ms);
    let err = app.state.stream_error.clone();
    div()
        .w_full()
        .px(px(16.0))
        .py(px(12.0))
        .rounded(px(M3Shape::LG))
        .bg(t.container_high)
        .flex()
        .items_center()
        .justify_between()
        .gap(px(12.0))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap(px(2.0))
                .child(
                    div()
                        .text_size(px(14.0))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(t.text)
                        .child("Can't reach the server"),
                )
                .child(div().font(tabular_font()).text_size(px(12.5)).text_color(t.text_2).child(sub))
                .when_some(err, |el, e| el.child(div().text_size(px(12.0)).text_color(t.error).truncate().child(e))),
        )
        .child(tonal_pill("away-banner-retry", "Try now", t).h(px(36.0)).px(px(14.0)).on_click(cx.listener(
            |app, _, _, cx| {
                app.wake_stream_now(cx);
            },
        )))
}

fn render_away_card(app: &SeimeiApp, cx: &mut Context<SeimeiApp>) -> Div {
    let t = &app.theme;
    let sub = away_since_subtitle(app.state.away_since_ms);
    let err = app.state.stream_error.clone();
    let reduced = is_reduced_motion();
    let inner = div()
        .w_full()
        .max_w(px(360.0))
        .min_h(px(400.0))
        .mx_auto()
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .gap(px(12.0))
        .child(icon(Icon::Mark, 48.0, t.primary))
        .child(
            div()
                .text_size(px(22.0))
                .font_weight(FontWeight::MEDIUM)
                .text_color(t.text)
                .child("Can't reach the server"),
        )
        .child(div().font(tabular_font()).text_size(px(15.0)).text_color(t.text_2).child(sub))
        .when_some(err, |el, e| el.child(div().text_size(px(12.5)).text_color(t.error).child(e)))
        .child(tonal_pill("away-retry", "Try now", t).on_click(cx.listener(|app, _, _, cx| {
            app.wake_stream_now(cx);
            if app.state.events.is_empty()
                && let Some(c) = app.client.clone()
            {
                app.load_initial_after_auth(c, cx);
            }
        })))
        .with_animation("away-card-rise", rise_enter_animation(reduced), move |el, delta| {
            if reduced {
                el
            } else {
                let v = delta.clamp(0.0, 1.0);
                el.opacity(v).mt(px(6.0 * (1.0 - v)))
            }
        });
    div().w_full().child(inner)
}

// ---------------------------------------------------------------------------
// Voice Callbar & Confirm Sheet
// ---------------------------------------------------------------------------

/// Persistent `.callbar` replacing the composer during an active `/api/voice/ws` call.
pub(crate) fn render_voice_callbar(app: &SeimeiApp, cx: &mut Context<SeimeiApp>) -> Div {
    let t = &app.theme;
    let (snap_status, snap_muted, snap_talking, snap_playing, snap_elapsed, snap_levels) = app.voice_ui_snapshot();
    let muted = app.state.voice_call.as_ref().map(|v| v.muted).unwrap_or(snap_muted);
    let status = app.state.voice_call.as_ref().map(|v| v.status.as_str()).unwrap_or(snap_status.as_str());
    let state_label: String = if muted {
        "Muted".into()
    } else {
        match status {
            "connecting" => "Connecting\u{2026}".into(),
            "listening" => "Listening".into(),
            "speaking" => "Speaking".into(),
            "reconnecting" => "Reconnecting\u{2026}".into(),
            other if !other.is_empty() => other.to_string(),
            _ => "Connected".into(),
        }
    };
    let pill_bg = if snap_talking && !muted {
        t.primary_container
    } else if snap_playing {
        t.tonal
    } else {
        t.container_high
    };
    let pill_fg = if snap_talking && !muted {
        t.on_primary_container
    } else if snap_playing {
        t.on_tonal
    } else {
        t.text_2
    };
    let dur = format!("{}:{:02}", snap_elapsed / 60, snap_elapsed % 60);
    let speed = format!("{:.1}\u{00D7}", app.voice_speed_pref());

    let mut bars = div().flex_1().h(px(28.0)).flex().items_center().justify_center().gap(px(2.0));
    for lvl in snap_levels {
        let h = 4.0 + 24.0 * lvl.clamp(0.0, 1.0);
        bars = bars.child(div().w(px(3.0)).h(px(h)).rounded_full().bg(if muted {
            t.text_3.with_alpha(0.35)
        } else {
            t.primary
        }));
    }

    div()
        .relative()
        .occlude()
        .flex_none()
        .mt(px(-28.0))
        .px(px(12.0))
        .pt(px(10.0))
        .pb(px(12.0))
        .rounded_t(px(M3Shape::XL))
        .bg(t.container)
        .child(
            div()
                .w_full()
                .max_w(px(720.0))
                .mx_auto()
                .min_h(px(52.0))
                .px(px(10.0))
                .py(px(6.0))
                .rounded(px(28.0))
                .bg(t.container_high)
                .flex()
                .items_center()
                .gap(px(8.0))
                .child(
                    div()
                        .id("call-mute")
                        .size(px(40.0))
                        .flex_none()
                        .rounded_full()
                        .bg(if muted { t.error_container } else { t.tonal })
                        .flex()
                        .items_center()
                        .justify_center()
                        .cursor_pointer()
                        .on_click(cx.listener(|app, _, _, cx| app.toggle_voice_mute(cx)))
                        .child(icon(
                            if muted { Icon::MicOff } else { Icon::Mic },
                            20.0,
                            if muted { t.error } else { t.on_tonal },
                        )),
                )
                .child(
                    div()
                        .px(px(10.0))
                        .py(px(4.0))
                        .rounded_full()
                        .bg(pill_bg)
                        .text_color(pill_fg)
                        .text_size(px(12.5))
                        .font_weight(FontWeight::MEDIUM)
                        .child(state_label),
                )
                .child(bars)
                .child(div().font(mono_font()).text_size(px(12.5)).text_color(t.text_2).child(dur))
                .child(
                    div()
                        .id("call-speed")
                        .h(px(32.0))
                        .px(px(10.0))
                        .rounded_full()
                        .bg(t.tonal)
                        .text_color(t.on_tonal)
                        .font(mono_font())
                        .text_size(px(12.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .flex()
                        .items_center()
                        .cursor_pointer()
                        .on_click(cx.listener(|app, _, _, cx| app.cycle_voice_speed(cx)))
                        .child(speed),
                )
                .child(
                    div()
                        .id("call-end")
                        .h(px(40.0))
                        .px(px(16.0))
                        .rounded_full()
                        .bg(t.error)
                        .text_color(t.on_error)
                        .text_size(px(13.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .flex()
                        .items_center()
                        .cursor_pointer()
                        .on_click(cx.listener(|app, _, _, cx| app.hang_up_voice_call(cx)))
                        .child("Hang up"),
                ),
        )
}

fn render_voice_confirm_overlay(app: &SeimeiApp, cx: &mut Context<SeimeiApp>) -> Div {
    let t = &app.theme;
    div()
        .absolute()
        .inset_0()
        .occlude()
        .flex()
        .items_center()
        .justify_center()
        .p(px(24.0))
        .child(
            div()
                .id("voice-confirm-scrim")
                .absolute()
                .inset_0()
                .bg(gpui::black().with_alpha(0.5))
                .on_click(cx.listener(|app, _, _, cx| app.close_voice_call_confirm(cx))),
        )
        .child(
            div()
                .relative()
                .w(px(340.0))
                .p(px(24.0))
                .rounded(px(M3Shape::XL))
                .bg(t.container_high)
                .shadow_lg()
                .flex()
                .flex_col()
                .gap(px(14.0))
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .child(
                    div()
                        .text_size(px(20.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(t.text)
                        .child("Start voice call?"),
                )
                .child(
                    div().text_size(px(14.0)).line_height(px(20.0)).text_color(t.text_2).child(format!(
                        "Connects your microphone for a live voice conversation with {}.",
                        app.state.brand
                    )),
                )
                .child(
                    div()
                        .flex()
                        .justify_end()
                        .gap(px(8.0))
                        .child(text_btn("vc-cancel", "Cancel", false, t).on_click(cx.listener(|app, _, _, cx| {
                            app.close_voice_call_confirm(cx);
                        })))
                        .child(filled_pill("vc-start", "Start call", t).on_click(cx.listener(|app, _, _, cx| {
                            app.start_voice_call(cx);
                        }))),
                ),
        )
}

// ---------------------------------------------------------------------------
// Composer dock, floating slash menu, dictation bar
// ---------------------------------------------------------------------------

fn render_composer_dock(app: &SeimeiApp, window: Option<&Window>, offline: bool, cx: &mut Context<SeimeiApp>) -> Div {
    let t = &app.theme;
    let reduced_motion = is_reduced_motion();
    let typed = app.composer_input.read(cx).value().to_string();
    let busy = app.state.session.busy;
    let composer_focused = window.is_some_and(|w| app.composer_input.read(cx).focus_handle(cx).is_focused(w));
    let slash_matches = app.chat_slash_matches(&typed);
    let slash_active = if slash_matches.is_empty() { 0 } else { app.state.slash_active.min(slash_matches.len() - 1) };

    let asr_active = app.state.asr_recording.as_ref().is_some_and(|r| !r.target_detail);
    let asr_snap = asr_active.then(|| app.asr_ui_snapshot()).flatten();

    let mut dock = div()
        .relative()
        .occlude()
        .flex_none()
        .mt(px(-28.0))
        .px(px(12.0))
        .pt(px(10.0))
        .pb(px(12.0))
        .rounded_t(px(M3Shape::XL))
        .bg(t.container)
        .when(offline, |el| el.opacity(0.5))
        .flex()
        .flex_col()
        .gap(px(8.0))
        .on_drop::<ExternalPaths>(cx.listener(|app, paths: &ExternalPaths, _, cx| {
            cx.stop_propagation();
            app.attach_paths(paths.paths().to_vec(), cx);
        }))
        .capture_key_down(cx.listener(|app, ev: &KeyDownEvent, window, cx| {
            if app.handle_chat_slash_key(ev, window, cx) {
                return;
            }
            let mods = ev.keystroke.modifiers;
            if (mods.control || mods.platform)
                && !mods.alt
                && ev.keystroke.key.eq_ignore_ascii_case("v")
                && app.try_paste_clipboard_image(cx)
            {
                cx.stop_propagation();
                return;
            }
            // Schedule 300ms debounced chat draft persistence on typing edits
            if !mods.control && !mods.alt && !mods.platform {
                app.schedule_save_chat_draft(cx);
            }
        }));

    // Floating slash command menu anchored absolute above composer with 360px scroll cap
    if !slash_matches.is_empty() && !asr_active {
        let slash_handle = crate::smooth_scroll::handle_for(crate::smooth_scroll::SLASH);
        let mut menu = crate::smooth_scroll::bind(
            div()
                .id("chat-slash-menu")
                .occlude()
                .w_full()
                .max_w(px(520.0))
                .max_h(px(360.0))
                .overflow_y_scroll()
                .mx_auto()
                .p(px(6.0))
                .rounded(px(M3Shape::LG))
                .bg(t.container_high)
                .border_1()
                .border_color(t.outline_variant)
                .shadow_lg()
                .flex()
                .flex_col()
                .gap(px(2.0)),
            crate::smooth_scroll::SLASH,
            &slash_handle,
        );
        for (idx, cmd) in slash_matches.into_iter().enumerate() {
            let is_active = idx == slash_active;
            let cmd_pick = cmd.clone();
            menu = menu.child(
                div()
                    .id(ElementId::Name(SharedString::from(format!("slash-{}", cmd.name))))
                    .w_full()
                    .min_h(px(36.0))
                    .px(px(12.0))
                    .py(px(8.0))
                    .rounded(px(10.0))
                    .when(is_active, |el| el.bg(t.container_highest))
                    .hover(|s| s.bg(t.container_highest))
                    .cursor_pointer()
                    .flex()
                    .items_center()
                    .gap(px(12.0))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(cx.listener(move |app, _, window, cx| {
                        app.pick_slash_command(cmd_pick.clone(), true, window, cx);
                    }))
                    .child(
                        div()
                            .min_w(px(140.0))
                            .flex()
                            .items_baseline()
                            .gap(px(6.0))
                            .child(
                                div()
                                    .font(mono_font())
                                    .text_size(px(13.0))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(t.primary)
                                    .child(format!("/{}", cmd.name)),
                            )
                            .when(!cmd.args.is_empty(), |el| {
                                el.child(
                                    div()
                                        .font(mono_font())
                                        .text_size(px(12.0))
                                        .text_color(t.text_3)
                                        .child(cmd.args.clone()),
                                )
                            }),
                    )
                    .child(div().flex_1().text_size(px(13.0)).text_color(t.text_2).truncate().child(cmd.summary)),
            );
        }
        dock = dock.child(div().absolute().left(px(12.0)).right(px(12.0)).bottom(px(76.0)).child(menu));
    }

    // Live dictation partial text preview above composer
    if let Some((ref partial, transcribing, _, _)) = asr_snap
        && (!partial.is_empty() || transcribing)
    {
        let preview_txt = if transcribing {
            if partial.is_empty() { "Transcribing\u{2026}".to_string() } else { format!("{partial} \u{2026}") }
        } else {
            partial.clone()
        };
        dock = dock.child(
            div()
                .w_full()
                .max_w(px(720.0))
                .mx_auto()
                .px(px(14.0))
                .py(px(8.0))
                .rounded(px(M3Shape::MD))
                .bg(t.container_high)
                .flex()
                .items_center()
                .gap(px(8.0))
                .text_size(px(14.0))
                .text_color(t.primary)
                .when(transcribing, |el| el.child(pulsing_dots(t.primary, app.freeze_motion)))
                .child(preview_txt),
        );
    }

    if let Some(q) = &app.state.quote {
        dock = dock.child(
            div()
                .w_full()
                .max_w(px(720.0))
                .mx_auto()
                .pl(px(12.0))
                .pr(px(4.0))
                .py(px(4.0))
                .rounded(px(M3Shape::MD))
                .bg(t.container_high)
                .flex()
                .items_center()
                .gap(px(8.0))
                .child(icon(Icon::Reply, 16.0, t.text_3))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .text_size(px(14.0))
                        .text_color(t.text_2)
                        .truncate()
                        .child(format!("Replying to: {}", q.preview)),
                )
                .child(icon_btn("quote-cancel", Icon::Close, 16.0, t.text_3).size(px(36.0)).on_click(cx.listener(
                    |app, _, _, cx| {
                        app.state.quote = None;
                        cx.notify();
                    },
                ))),
        );
    }

    let uploading = app.uploading_attachment_names();
    if !app.state.attachments.is_empty() || !uploading.is_empty() {
        let mut strip = div().w_full().max_w(px(720.0)).mx_auto().flex().flex_wrap().items_end().gap(px(8.0));
        for (idx, att) in app.state.attachments.iter().enumerate() {
            if att.image_b64.is_some() {
                // 72x72 rounded-12px image thumbnail with overlay remove button
                let preview_path = app.attachment_preview_path(&att.name);
                let mut tile = div()
                    .relative()
                    .size(px(72.0))
                    .rounded(px(12.0))
                    .bg(t.container_high)
                    .overflow_hidden()
                    .flex()
                    .items_center()
                    .justify_center();
                if let Some(p) = preview_path {
                    tile = tile.child(gpui::img(p).size_full().rounded(px(12.0)).object_fit(gpui::ObjectFit::Cover));
                } else {
                    tile = tile.child(icon(Icon::FileImage, 24.0, t.text_3));
                }
                tile = tile.child(
                    div()
                        .id(ElementId::Name(SharedString::from(format!("att-rm-{idx}"))))
                        .absolute()
                        .top(px(4.0))
                        .right(px(4.0))
                        .size(px(22.0))
                        .rounded_full()
                        .bg(gpui::black().with_alpha(0.62))
                        .flex()
                        .items_center()
                        .justify_center()
                        .cursor_pointer()
                        .on_click(cx.listener(move |app, _, _, cx| {
                            cx.stop_propagation();
                            if idx < app.state.attachments.len() {
                                app.state.attachments.remove(idx);
                                cx.notify();
                            }
                        }))
                        .child(icon(Icon::Close, 12.0, gpui::white())),
                );
                strip = strip.child(tile);
            } else {
                strip = strip.child(
                    div()
                        .max_w(px(180.0))
                        .px(px(10.0))
                        .py(px(5.0))
                        .rounded_full()
                        .bg(t.container_high)
                        .text_color(t.text)
                        .text_size(px(12.5))
                        .flex()
                        .items_center()
                        .gap(px(6.0))
                        .child(icon(Icon::FileDoc, 14.0, t.text_3))
                        .child(div().flex_1().min_w_0().truncate().child(att.name.clone()))
                        .child(
                            div()
                                .id(ElementId::Name(SharedString::from(format!("att-rm-{idx}"))))
                                .cursor_pointer()
                                .on_click(cx.listener(move |app, _, _, cx| {
                                    if idx < app.state.attachments.len() {
                                        app.state.attachments.remove(idx);
                                        cx.notify();
                                    }
                                }))
                                .child(icon(Icon::Close, 13.0, t.text_3)),
                        ),
                );
            }
        }
        // Upload-in-progress chips dimmed to 0.55 opacity
        for fname in uploading {
            strip = strip.child(
                div()
                    .max_w(px(180.0))
                    .px(px(10.0))
                    .py(px(5.0))
                    .rounded_full()
                    .bg(t.container_high)
                    .opacity(0.55)
                    .text_color(t.text)
                    .text_size(px(12.5))
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .child(icon(Icon::FileDoc, 14.0, t.text_3))
                    .child(div().flex_1().min_w_0().truncate().child(fname)),
            );
        }
        dock = dock.child(strip);
    }

    // Recording dictation UI replacing text input while recording
    if asr_active {
        let (_, _, elapsed_secs, levels) = asr_snap.unwrap_or_else(|| (String::new(), false, 0, [0.0; 24]));
        let dur = format!("{}:{:02}", elapsed_secs / 60, elapsed_secs % 60);
        let mut bars = div().flex_1().h(px(30.0)).flex().items_center().justify_center().gap(px(3.0));
        for lvl in levels {
            let h = 4.0 + 26.0 * lvl.clamp(0.0, 1.0);
            bars = bars.child(div().w(px(3.0)).h(px(h)).rounded_full().bg(t.error));
        }

        return dock.child(
            div()
                .w_full()
                .max_w(px(720.0))
                .mx_auto()
                .flex()
                .items_center()
                .gap(px(8.0))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .h(px(52.0))
                        .px(px(8.0))
                        .rounded(px(28.0))
                        .bg(t.container_high)
                        .border_1()
                        .border_color(t.error.with_alpha(0.5))
                        .flex()
                        .items_center()
                        .gap(px(10.0))
                        .child(
                            icon_btn("mic-discard", Icon::Close, 20.0, t.text_2)
                                .size(px(40.0))
                                .on_click(cx.listener(|app, _, _, cx| app.discard_dictation(cx))),
                        )
                        .child(bars)
                        .child(div().font(mono_font()).text_size(px(13.0)).text_color(t.text_2).pr(px(8.0)).child(dur)),
                )
                .child(
                    div()
                        .id("mic-stop")
                        .size(px(52.0))
                        .flex_none()
                        .rounded(px(M3Shape::LG))
                        .bg(t.error)
                        .flex()
                        .items_center()
                        .justify_center()
                        .cursor_pointer()
                        .on_click(cx.listener(|app, _, _, cx| app.toggle_dictation(cx)))
                        .child(div().size(px(14.0)).rounded(px(4.0)).bg(t.on_error)),
                ),
        );
    }

    let empty_composer = typed.trim().is_empty() && app.state.attachments.is_empty();
    let stop_pending = app.state.stop_pending;

    let action_btn: AnyElement = if busy && empty_composer {
        let bg = t.primary_container;
        let hover = state_layer_hover(t.on_primary_container, bg);
        let mut btn = div()
            .id("chat-stop")
            .size(px(52.0))
            .flex_none()
            .rounded(px(M3Shape::LG))
            .bg(bg)
            .flex()
            .items_center()
            .justify_center()
            .when(stop_pending, |el| el.opacity(0.55))
            .when(!stop_pending, |el| {
                el.cursor_pointer()
                    .hover(move |s| s.bg(hover))
                    .active(|s| s.rounded(px(M3Shape::MD)))
                    .on_click(cx.listener(|app, _, _, cx| app.interrupt_chat(cx)))
            })
            .child(if stop_pending {
                morph_loader(22.0, t.primary_container, t.on_primary_container, app.freeze_motion).into_any_element()
            } else {
                div().size(px(14.0)).rounded(px(4.0)).bg(t.on_primary_container).into_any_element()
            });
        if !reduced_motion {
            btn = btn.transitions(|tr| tr.rounded(spatial_fast()).bg(effects_fast()));
        }
        btn.with_animation("chat-stop-in", stop_in_animation(reduced_motion), move |el, delta| {
            if reduced_motion {
                el
            } else {
                let r = 26.0 + (M3Shape::LG - 26.0) * delta.clamp(0.0, 1.0);
                el.rounded(px(r))
            }
        })
        .into_any_element()
    } else if app.state.voice_enabled && empty_composer && !offline {
        let bg = t.primary_container;
        let hover = state_layer_hover(t.on_primary_container, bg);
        let mut btn = div()
            .id("chat-voice-start")
            .size(px(52.0))
            .flex_none()
            .rounded_full()
            .bg(bg)
            .flex()
            .items_center()
            .justify_center()
            .cursor_pointer()
            .hover(move |s| s.bg(hover))
            .active(|s| s.rounded(px(M3Shape::MD)))
            .on_click(cx.listener(|app, _, _, cx| app.open_voice_call_confirm(cx)))
            .child(icon(Icon::Voice, 22.0, t.on_primary_container));
        if !reduced_motion {
            btn = btn.transitions(|tr| tr.rounded(spatial_fast()).bg(effects_fast()));
        }
        btn.into_any_element()
    } else {
        let can_send = !empty_composer && !offline;
        let bg = if can_send { t.primary } else { t.text.with_alpha(0.12) };
        let hover = state_layer_hover(t.on_primary, bg);
        let mut btn = div()
            .id("chat-send")
            .size(px(52.0))
            .flex_none()
            .rounded_full()
            .bg(bg)
            .flex()
            .items_center()
            .justify_center()
            .when(can_send, |el| {
                el.cursor_pointer()
                    .hover(move |s| s.bg(hover))
                    .active(|s| s.rounded(px(M3Shape::MD)))
                    .on_click(cx.listener(|app, _, window, cx| app.send_chat_message(window, cx)))
            })
            .child(icon(Icon::Send, 20.0, if can_send { t.on_primary } else { t.text.with_alpha(0.38) }));
        if !reduced_motion {
            btn = btn.transitions(|tr| tr.rounded(spatial_fast()).bg(effects_fast()));
        }
        btn.into_any_element()
    };

    let mic_btn = (app.state.asr_enabled && !offline).then(|| {
        div()
            .id("chat-mic")
            .size(px(44.0))
            .flex_none()
            .rounded_full()
            .flex()
            .items_center()
            .justify_center()
            .cursor_pointer()
            .on_click(cx.listener(|app, _, _, cx| app.toggle_dictation(cx)))
            .child(icon(Icon::Mic, 20.0, t.text_3))
    });

    dock.child(
        div()
            .w_full()
            .max_w(px(720.0))
            .mx_auto()
            .flex()
            .items_end()
            .gap(px(8.0))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .min_h(px(52.0))
                    .rounded(px(28.0))
                    .bg(t.container_high)
                    .border_2()
                    .border_color(if composer_focused { t.primary } else { gpui::transparent_black() })
                    .flex()
                    .items_end()
                    .pl(px(4.0))
                    .pr(px(8.0))
                    .child(icon_btn("chat-attach", Icon::Attach, 22.0, t.text_3).when(!offline, |el| {
                        el.on_click(cx.listener(|app, _, _, cx| {
                            app.pick_attachments(cx);
                        }))
                    }))
                    .child(div().flex_1().min_w_0().py(px(14.0)).child(app.composer_input.clone()))
                    .when_some(mic_btn, |el, b| el.child(b)),
            )
            .child(action_btn),
    )
}

pub(crate) mod timeline {

    use std::collections::{HashMap, HashSet};

    use seimei_client::format::{clock_local, day_key, day_label, fmt_pct};
    use seimei_client::models::EventRecord;

    const REPEAT_WINDOW_SECS: f64 = 900.0;
    const AFTER_CARD_SECS: f64 = 300.0;

    #[derive(Clone, Debug)]
    pub struct ToolCallRow {
        pub tool_id: String,
        pub name: String,
        pub short_name: String,
        pub summary: String,
        pub command: Option<String>,
        pub output: Option<String>,
        pub running: bool,
        pub failed: bool,
    }

    #[derive(Clone, Debug)]
    pub enum ActivityEntry {
        Call(ToolCallRow),
        Thought(String),
    }

    #[derive(Clone, Debug)]
    pub struct ActivityGroup {
        pub id: u64,
        pub turn_id: Option<u64>,
        pub entries: Vec<ActivityEntry>,
        pub counts: Vec<(String, usize)>,
        pub first_tool: Option<String>,
        pub running: usize,
        pub failed: usize,
        pub thoughts: usize,
        pub started_t: f64,
    }

    impl ActivityGroup {
        fn new(id: u64, turn_id: Option<u64>, started_t: f64) -> Self {
            Self {
                id,
                turn_id,
                entries: Vec::new(),
                counts: Vec::new(),
                first_tool: None,
                running: 0,
                failed: 0,
                thoughts: 0,
                started_t,
            }
        }

        fn add_call(&mut self, ev: &EventRecord) {
            let name = ev.str_field("name").or_else(|| ev.str_field("tool")).unwrap_or("tool").to_string();
            if self.first_tool.is_none() {
                self.first_tool = Some(name.clone());
            }
            if let Some((_, c)) = self.counts.iter_mut().find(|(n, _)| n == &name) {
                *c += 1;
            } else {
                self.counts.push((name.clone(), 1));
            }
            let short_name = if name.starts_with("mcp__") {
                name.split("__").last().unwrap_or(&name).to_string()
            } else {
                name.clone()
            };
            let tool_id = ev.str_field("tool_id").unwrap_or("").to_string();
            let summary = ev.str_field("summary").or(ev.text.as_deref()).unwrap_or("").to_string();
            let command = ev.str_field("command").or_else(|| ev.str_field("cmd")).map(String::from);
            self.entries.push(ActivityEntry::Call(ToolCallRow {
                tool_id,
                name,
                short_name,
                summary,
                command,
                output: None,
                running: true,
                failed: false,
            }));
            self.running += 1;
        }

        fn apply_result(&mut self, ev: &EventRecord) -> bool {
            let tid = ev.str_field("tool_id").unwrap_or("");
            if tid.is_empty() {
                return false;
            }
            for entry in self.entries.iter_mut().rev() {
                if let ActivityEntry::Call(row) = entry
                    && row.tool_id == tid
                {
                    if row.running {
                        row.running = false;
                        self.running = self.running.saturating_sub(1);
                    }
                    let err = ev.bool_field("is_error") || ev.bool_field("failed") || ev.bool_field("error");
                    if err && !row.failed {
                        row.failed = true;
                        self.failed += 1;
                    }
                    let out = ev.str_field("output").or(ev.text.as_deref()).unwrap_or("");
                    if !out.is_empty() {
                        row.output = Some(out.to_string());
                    }
                    return true;
                }
            }
            false
        }

        fn add_thought(&mut self, text: String) {
            self.entries.push(ActivityEntry::Thought(text));
            self.thoughts += 1;
        }

        fn finish_running(&mut self) {
            for entry in &mut self.entries {
                if let ActivityEntry::Call(row) = entry {
                    row.running = false;
                }
            }
            self.running = 0;
        }

        pub fn icon_kind(&self) -> &'static str {
            match self.first_tool.as_deref() {
                Some(n) => tool_icon_kind(n),
                None => "Think",
            }
        }

        pub fn summary_label(&self) -> String {
            if self.counts.is_empty() {
                return if self.thoughts > 0 { "Thought".into() } else { "Working".into() };
            }
            let mut parts: Vec<String> = Vec::new();
            let active_call = self.entries.iter().rev().find_map(|e| match e {
                ActivityEntry::Call(r) if r.running => Some(r.name.as_str()),
                _ => None,
            });
            for (name, count) in &self.counts {
                if active_call == Some(name.as_str()) && *count == 1 {
                    parts.push(format!("{}\u{2026}", doing_phrase(name)));
                } else {
                    parts.push(tool_phrase(name, *count));
                }
            }
            let joined = parts.join(", ");
            capitalize_first(&joined)
        }

        pub fn live_call(&self) -> Option<&ToolCallRow> {
            self.entries.iter().rev().find_map(|e| match e {
                ActivityEntry::Call(r) if r.running => Some(r),
                _ => None,
            })
        }
    }

    #[derive(Clone, Debug)]
    pub enum TraceEntry {
        Call(ToolCallRow),
        Thought(String),
        Interim { text: String },
    }

    #[derive(Clone, Debug, Default)]
    pub struct TurnTraceData {
        pub steps: usize,
        pub thoughts: usize,
        pub duration: f64,
        pub failed: usize,
        pub entries: Vec<TraceEntry>,
    }

    impl TurnTraceData {
        pub fn pill_label(&self) -> String {
            let head = if self.steps > 0 {
                plural(self.steps, "1 step", "steps")
            } else if self.thoughts > 0 {
                "Thought".into()
            } else {
                "Steps".into()
            };
            let mut parts = vec![head];
            let dur = format_trace_duration(self.duration);
            if !dur.is_empty() {
                parts.push(dur);
            }
            if self.failed > 0 {
                parts.push(format!("{} failed", self.failed));
            }
            parts.join(" \u{00B7} ")
        }

        fn merge(&mut self, other: TurnTraceData) {
            self.steps += other.steps;
            self.thoughts += other.thoughts;
            self.duration += other.duration;
            self.failed += other.failed;
            self.entries.extend(other.entries);
        }
    }

    #[derive(Clone, Debug)]
    pub enum TimelineItem {
        DayDivider(String),
        Trigger {
            text: String,
        },
        TrajectoryFold {
            first_id: u64,
            goto_id: u64,
            label: String,
        },
        User {
            event: EventRecord,
            handoff_tag: Option<&'static str>,
            voiced: bool,
        },
        Assistant {
            event: EventRecord,
            root_id: u64,
            trace: Option<TurnTraceData>,
            re_quote: Option<(u64, String, String)>,
            voiced: bool,
            has_offer: bool,
            watch_trig: Option<String>,
        },
        Activity(ActivityGroup),
        Approval(EventRecord),
        Worker {
            event: EventRecord,
            asking_settled_label: Option<&'static str>,
        },
        Artifact(EventRecord),
        Image(EventRecord),
        File(EventRecord),
        /// A peer-to-peer or shared-channel message pill (`hopCard` in web/chat.js).
        Hop(EventRecord),
        SystemNote {
            text: String,
            level: String,
            count: usize,
            handoff: bool,
        },
    }

    /// A user message tracked for late-reply hoisting, matching the `users` entries in
    /// web/chat.js: `prev_user`/`prev_between` describe what came before it.
    #[derive(Clone, Copy, Debug, PartialEq)]
    pub struct UserMark {
        pub id: u64,
        pub slot: usize,
        pub prev_user: Option<u64>,
        pub prev_between: bool,
    }

    #[derive(Clone, Debug, Default)]
    pub struct ReducedTimeline {
        pub items: Vec<TimelineItem>,
        pub user_marks: Vec<UserMark>,
        pub max_answered_re: u64,
    }

    /// The next user mark after `re` that no reply has answered yet, matching `hoistTarget`
    /// in web/chat.js. Returns the mark's index in `marks`.
    pub fn hoist_target(marks: &[UserMark], max_answered_re: u64, re: u64) -> Option<usize> {
        if re == 0 {
            return None;
        }
        let idx = marks.iter().position(|m| m.id > re)?;
        (max_answered_re < marks[idx].id).then_some(idx)
    }

    /// Where a streaming reply to user event `re` renders: the item index of the next unanswered
    /// user message, so live text hoists above it instead of staying at the bottom
    /// (`hoistTarget`/`onDelta` in web/chat.js). None keeps the stream last.
    pub fn live_insert_index(timeline: &ReducedTimeline, is_traj: bool, re: Option<u64>) -> Option<usize> {
        if is_traj {
            return None;
        }
        let re = re.filter(|&r| r > 0)?;
        let mark = timeline.user_marks.iter().find(|m| m.id > re)?;
        (timeline.max_answered_re < mark.id).then_some(mark.slot)
    }

    #[allow(clippy::large_enum_variant)]
    enum Slot {
        Item(TimelineItem),
        Removed,
    }

    struct WatchEntry {
        slot_idx: usize,
        trig_slot: Option<usize>,
        base_why: String,
        text: String,
        turn_id: Option<u64>,
        count: usize,
        counted_turns: HashSet<u64>,
        updated_at: f64,
        applied_ids: HashSet<u64>,
    }

    struct FoldState {
        slot_idx: usize,
        reports: Vec<String>,
        notes: Vec<String>,
        reply_res: HashSet<u64>,
        goto_id: u64,
        other_goto: Option<u64>,
    }

    impl FoldState {
        fn label(&self) -> String {
            let mut all: Vec<&str> = Vec::new();
            for r in &self.reports {
                all.push(r.as_str());
            }
            for n in &self.notes {
                all.push(n.as_str());
            }
            if all.is_empty() {
                return String::new();
            }
            let show_n = self.reports.len().clamp(1, 3).min(all.len());
            let shown = all[..show_n].join(", ");
            if all.len() > show_n {
                let sep = if show_n > 1 { "," } else { "" };
                format!("{shown}{sep} and {} more", all.len() - show_n)
            } else {
                shown
            }
        }
    }

    struct LegacyTurn {
        user_id: Option<u64>,
        from_id: Option<u64>,
        slots: Vec<usize>,
    }

    /// Projects raw server events into the compacted, deduplicated timeline for Chat or Trajectory.
    pub fn reduce_timeline(
        events: &[EventRecord],
        is_traj: bool,
        brand: &str,
        now: f64,
        busy: bool,
    ) -> ReducedTimeline {
        let mut slots: Vec<Slot> = Vec::with_capacity(events.len());
        let mut last_day: Option<(i32, i32)> = None;
        let mut seen_ids: HashSet<String> = HashSet::new();
        let mut said: HashMap<u64, String> = HashMap::new();
        let mut by_id: HashMap<u64, usize> = HashMap::new();
        let mut user_slots: HashMap<u64, usize> = HashMap::new();
        let mut spoken_users: HashSet<u64> = HashSet::new();
        let mut tool_to_activity: HashMap<String, usize> = HashMap::new();
        let mut live_activities: HashMap<u64, usize> = HashMap::new();
        let mut cur_activity: Option<usize> = None;
        let mut turn_slots: HashMap<u64, Vec<usize>> = HashMap::new();
        let mut turn_watch_id: HashMap<u64, String> = HashMap::new();
        let mut turn_why: HashMap<u64, String> = HashMap::new();
        let mut seen_from_trig: HashMap<u64, Option<usize>> = HashMap::new();
        let mut watch_entries: HashMap<String, WatchEntry> = HashMap::new();
        let mut watch_by_msg: HashMap<u64, String> = HashMap::new();
        let mut replaced_map: HashMap<u64, usize> = HashMap::new();
        let mut handoff_notes: HashMap<u64, usize> = HashMap::new();
        let mut recent_notes: HashMap<String, (usize, f64)> = HashMap::new();
        let mut open_worker_asks: HashMap<String, Vec<usize>> = HashMap::new();
        let mut chat_replied_to: HashSet<u64> = HashSet::new();
        let mut reply_folds: HashMap<u64, usize> = HashMap::new();
        let mut active_fold: Option<FoldState> = None;
        let mut cur_traj_turn: Option<String> = None;
        let mut last_user_id: Option<u64> = None;
        let mut between_user = false;
        let mut user_marks: Vec<UserMark> = Vec::new();
        let mut max_answered_re: u64 = 0;
        let mut hoists: Vec<(u64, u64)> = Vec::new();
        let mut last_card_done: Option<(String, f64)> = None;
        let mut approval_cards: HashMap<String, usize> = HashMap::new();
        let mut legacy: Option<LegacyTurn> = None;
        let mut last_said_label: Option<String> = None;

        let push_day = |ev_t: f64, last_day: &mut Option<(i32, i32)>, slots: &mut Vec<Slot>| {
            if ev_t > 0.0 {
                let dk = day_key(ev_t);
                if *last_day != Some(dk) {
                    *last_day = Some(dk);
                    slots.push(Slot::Item(TimelineItem::DayDivider(day_label(ev_t, now))));
                }
            }
        };

        let finish_legacy =
            |legacy: &mut Option<LegacyTurn>, slots: &mut Vec<Slot>, cur_activity: &mut Option<usize>| {
                if let Some(idx) = cur_activity.take()
                    && let Some(Slot::Item(TimelineItem::Activity(act))) = slots.get_mut(idx)
                {
                    act.finish_running();
                }
                let Some(leg) = legacy.take() else { return };
                if leg.slots.len() < 2 {
                    return;
                }
                let assistants: Vec<usize> = leg
                    .slots
                    .iter()
                    .copied()
                    .filter(|&i| matches!(slots.get(i), Some(Slot::Item(TimelineItem::Assistant { .. }))))
                    .collect();
                let Some(&final_idx) = assistants.last() else { return };
                let trace_indices: Vec<usize> = leg
                    .slots
                    .iter()
                    .copied()
                    .filter(|&i| i != final_idx && !matches!(slots.get(i), Some(Slot::Removed)))
                    .collect();
                if trace_indices.is_empty() {
                    return;
                }
                let mut tools = 0usize;
                let mut interim = 0usize;
                let mut thoughts = 0usize;
                let mut failed = 0usize;
                let mut first_t = 0.0f64;
                let mut entries = Vec::new();
                for &ti in &trace_indices {
                    let taken = std::mem::replace(&mut slots[ti], Slot::Removed);
                    match taken {
                        Slot::Item(TimelineItem::Activity(mut act)) => {
                            act.finish_running();
                            if act.started_t > 0.0 && (first_t == 0.0 || act.started_t < first_t) {
                                first_t = act.started_t;
                            }
                            failed += act.failed;
                            for e in act.entries {
                                match e {
                                    ActivityEntry::Call(r) => {
                                        tools += 1;
                                        entries.push(TraceEntry::Call(r));
                                    }
                                    ActivityEntry::Thought(t) => {
                                        thoughts += 1;
                                        entries.push(TraceEntry::Thought(t));
                                    }
                                }
                            }
                        }
                        Slot::Item(TimelineItem::Assistant { event, .. }) => {
                            if event.t > 0.0 && (first_t == 0.0 || event.t < first_t) {
                                first_t = event.t;
                            }
                            let txt = event.text.as_deref().unwrap_or("").trim().to_string();
                            if !txt.is_empty() {
                                interim += 1;
                                entries.push(TraceEntry::Interim { text: txt });
                            }
                        }
                        other => {
                            slots[ti] = other;
                        }
                    }
                }
                let steps = tools + interim;
                if steps == 0 && thoughts == 0 {
                    return;
                }
                if let Some(Slot::Item(TimelineItem::Assistant { event, trace, .. })) = slots.get_mut(final_idx) {
                    let duration = if first_t > 0.0 && event.t > first_t { event.t - first_t } else { 0.0 };
                    let tdata = TurnTraceData { steps, thoughts, duration, failed, entries };
                    if let Some(existing) = trace {
                        existing.merge(tdata);
                    } else {
                        *trace = Some(tdata);
                    }
                }
            };

        let flush_fold = |active_fold: &mut Option<FoldState>, slots: &mut [Slot]| {
            if let Some(f) = active_fold.take() {
                let lbl = f.label();
                if lbl.is_empty() {
                    slots[f.slot_idx] = Slot::Removed;
                } else if let Some(Slot::Item(TimelineItem::TrajectoryFold { goto_id, label, .. })) =
                    slots.get_mut(f.slot_idx)
                {
                    *goto_id = f.goto_id;
                    *label = lbl;
                }
            }
        };

        for raw_ev in events {
            // Dedup by event id key.
            let key = raw_ev.id_key();
            if !key.is_empty() && !seen_ids.insert(key) {
                continue;
            }

            // Convert legacy `voice` events into `user`/`assistant` with `voice = Some(true)`.
            let mut owned_ev;
            let ev: &EventRecord = if raw_ev.kind == "voice" {
                owned_ev = raw_ev.clone();
                owned_ev.kind = if raw_ev.who.as_deref() == Some("user") { "user".into() } else { "assistant".into() };
                owned_ev.voice = Some(true);
                &owned_ev
            } else {
                raw_ev
            };

            // Lane filtering: Trajectory only shows `lane == "t"`. Chat folds `lane == "t"` into TrajectoryFold pills.
            if is_traj {
                if !ev.is_trajectory() {
                    continue;
                }
            } else if ev.is_trajectory() {
                if ev.kind == "tool_result" || ev.kind == "approval_done" || is_quiet_system(ev) {
                    continue;
                }
                if let Some((_, done_t)) = &last_card_done
                    && ev.t > 0.0
                    && (ev.t - *done_t) <= AFTER_CARD_SECS
                {
                    continue;
                }
                let reply_re = if ev.kind == "assistant" { ev.re.filter(|&r| r > 0) } else { None };
                if let Some(r) = reply_re
                    && (chat_replied_to.contains(&r) || reply_folds.contains_key(&r))
                {
                    continue;
                }
                let lbl = fold_label(ev);
                if lbl.is_none() && active_fold.is_none() {
                    continue;
                }
                push_day(ev.t, &mut last_day, &mut slots);
                if active_fold.is_none() {
                    let slot_idx = slots.len();
                    slots.push(Slot::Item(TimelineItem::TrajectoryFold {
                        first_id: ev.id,
                        goto_id: ev.id,
                        label: String::new(),
                    }));
                    active_fold = Some(FoldState {
                        slot_idx,
                        reports: Vec::new(),
                        notes: Vec::new(),
                        reply_res: HashSet::new(),
                        goto_id: ev.id,
                        other_goto: None,
                    });
                    cur_activity = None;
                    between_user = true;
                }
                if let Some(f) = active_fold.as_mut() {
                    if let Some(r) = reply_re {
                        f.reply_res.insert(r);
                        reply_folds.insert(r, f.slot_idx);
                    } else if lbl.is_some() && f.other_goto.is_none() {
                        f.other_goto = Some(ev.id);
                    }
                    if let Some(l) = lbl {
                        let list = if ev.kind == "worker" { &mut f.reports } else { &mut f.notes };
                        if !list.contains(&l) {
                            list.push(l);
                        }
                    }
                    let txt = f.label();
                    if let Some(Slot::Item(TimelineItem::TrajectoryFold { label, goto_id, .. })) =
                        slots.get_mut(f.slot_idx)
                    {
                        *label = txt;
                        *goto_id = f.goto_id;
                    }
                }
                continue;
            }

            // Quiet system notices filtered on Chat lane.
            if !is_traj && is_quiet_system(ev) {
                continue;
            }

            // approval_done settles cards (handled via state.approval_outcomes), track timestamp for AFTER_CARD.
            if ev.kind == "approval_done" {
                if let Some(aid) = ev.str_field("aid")
                    && approval_cards.contains_key(aid)
                {
                    last_card_done = Some((aid.to_string(), if ev.t > 0.0 { ev.t } else { now }));
                }
                continue;
            }

            // `offer` attaches "Ask on the side" button under the referenced assistant message.
            if ev.kind == "offer" {
                if let Some(re_id) = ev.re
                    && let Some(&idx) = by_id.get(&re_id)
                    && let Some(Slot::Item(TimelineItem::Assistant { has_offer, .. })) = slots.get_mut(idx)
                {
                    *has_offer = true;
                }
                continue;
            }

            // `turn_done` compaction.
            if ev.kind == "turn_done" {
                let tid = ev.turn_id;
                let mut all_tids: Vec<u64> = Vec::new();
                for &m in &ev.merged_turn_ids {
                    if !all_tids.contains(&m) {
                        all_tids.push(m);
                    }
                }
                if let Some(t) = tid
                    && !all_tids.contains(&t)
                {
                    all_tids.push(t);
                }
                let final_id = ev.u64_field("final_id");
                let watch_id = ev
                    .watch_id
                    .clone()
                    .or_else(|| tid.and_then(|t| turn_watch_id.get(&t).cloned()))
                    .or_else(|| ev.replaces.and_then(|r| watch_by_msg.get(&r).cloned()));

                let existing_watch_key = watch_id.as_ref().and_then(|wid| {
                    if watch_entries.contains_key(wid) {
                        Some(wid.clone())
                    } else {
                        ev.replaces.and_then(|r| watch_by_msg.get(&r).cloned())
                    }
                });
                let replaced_target_idx = if existing_watch_key.is_none() {
                    ev.replaces.and_then(|r| replaced_map.get(&r).or_else(|| by_id.get(&r)).copied())
                } else {
                    None
                };

                let final_idx = final_id.and_then(|fid| by_id.get(&fid).copied()).or_else(|| {
                    existing_watch_key
                        .as_ref()
                        .and_then(|k| watch_entries.get(k))
                        .filter(|w| final_id.is_some_and(|fid| w.applied_ids.contains(&fid)))
                        .map(|w| w.slot_idx)
                });

                let Some(final_idx) = final_idx else { continue };

                let target_keep = existing_watch_key
                    .as_ref()
                    .and_then(|k| watch_entries.get(k))
                    .map(|w| w.slot_idx)
                    .or(replaced_target_idx)
                    .unwrap_or(final_idx);

                let mut trace_entries = Vec::new();
                let mut failed_total = 0usize;
                let mut seen_slot = HashSet::new();
                for &id in &all_tids {
                    if let Some(bucket) = turn_slots.remove(&id) {
                        for si in bucket {
                            if si == final_idx || si == target_keep || !seen_slot.insert(si) {
                                continue;
                            }
                            let taken = std::mem::replace(&mut slots[si], Slot::Removed);
                            match taken {
                                Slot::Item(TimelineItem::Activity(mut act)) => {
                                    act.finish_running();
                                    failed_total += act.failed;
                                    for e in act.entries {
                                        match e {
                                            ActivityEntry::Call(r) => trace_entries.push(TraceEntry::Call(r)),
                                            ActivityEntry::Thought(t) => trace_entries.push(TraceEntry::Thought(t)),
                                        }
                                    }
                                }
                                Slot::Item(TimelineItem::Assistant { event, .. }) => {
                                    let txt = event.text.as_deref().unwrap_or("").trim().to_string();
                                    if !txt.is_empty() {
                                        trace_entries.push(TraceEntry::Interim { text: txt });
                                    }
                                }
                                other => {
                                    slots[si] = other;
                                }
                            }
                        }
                    }
                    if let Some(act_idx) = live_activities.remove(&id)
                        && let Some(Slot::Item(TimelineItem::Activity(act))) = slots.get_mut(act_idx)
                    {
                        act.finish_running();
                    }
                }
                if let Some(act_idx) = cur_activity
                    && let Some(Slot::Item(TimelineItem::Activity(act))) = slots.get(act_idx)
                    && act.turn_id.is_some_and(|t| all_tids.contains(&t))
                {
                    cur_activity = None;
                }

                let steps = ev.u64_field("steps").unwrap_or(0) as usize;
                let thoughts = ev.u64_field("thoughts").unwrap_or(0) as usize;
                let duration = ev.f64_field("duration").unwrap_or(0.0);
                let has_trace = steps > 0 || thoughts > 0 || !trace_entries.is_empty();
                let new_trace = has_trace.then_some(TurnTraceData {
                    steps,
                    thoughts,
                    duration,
                    failed: failed_total,
                    entries: trace_entries,
                });

                if let Some(ref wkey) = existing_watch_key
                    && let Some(w) = watch_entries.get_mut(wkey)
                {
                    let w_slot = w.slot_idx;
                    let fid = final_id.unwrap_or(0);
                    if fid > 0 && !w.applied_ids.contains(&fid) {
                        if let Some(Slot::Item(TimelineItem::Assistant { event: final_ev, .. })) = slots.get(final_idx)
                        {
                            let new_text = final_ev.text.clone();
                            let new_t = if final_ev.t > 0.0 { final_ev.t } else { ev.t };
                            if let Some(Slot::Item(TimelineItem::Assistant { event: dst_ev, .. })) =
                                slots.get_mut(w_slot)
                            {
                                dst_ev.text = new_text.clone();
                                if new_t > 0.0 {
                                    dst_ev.t = new_t;
                                }
                            }
                            w.text = new_text.unwrap_or_default();
                            if new_t > 0.0 {
                                w.updated_at = new_t;
                            }
                        }
                        if tid.is_none_or(|t| w.counted_turns.insert(t)) {
                            w.count += 1;
                        }
                        w.applied_ids.insert(fid);
                        if final_idx != w_slot {
                            slots[final_idx] = Slot::Removed;
                        }
                    }
                    // Remove duplicate triggers for merged turns.
                    for &id in &all_tids {
                        if let Some(Some(t_slot)) = seen_from_trig.get(&id)
                            && Some(*t_slot) != w.trig_slot
                        {
                            slots[*t_slot] = Slot::Removed;
                        }
                    }
                    let trig_lbl = watch_trig_text(&w.base_why, w.updated_at, w.count);
                    if let Some(ts) = w.trig_slot
                        && let Some(Slot::Item(TimelineItem::Trigger { text, .. })) = slots.get_mut(ts)
                    {
                        *text = trig_lbl.clone();
                    }
                    if let Some(Slot::Item(TimelineItem::Assistant { trace, watch_trig, .. })) = slots.get_mut(w_slot) {
                        *trace = new_trace;
                        if w.trig_slot.is_none() && w.count > 1 {
                            *watch_trig = Some(trig_lbl);
                        }
                    }
                    if fid > 0 {
                        watch_by_msg.insert(fid, wkey.clone());
                        by_id.insert(fid, w_slot);
                    }
                } else if let Some(rep_idx) = replaced_target_idx {
                    let fid = final_id.unwrap_or(0);
                    if rep_idx != final_idx {
                        if let Some(Slot::Item(TimelineItem::Assistant { event: final_ev, .. })) = slots.get(final_idx)
                        {
                            let new_text = final_ev.text.clone();
                            let new_t = if final_ev.t > 0.0 { final_ev.t } else { ev.t };
                            if let Some(Slot::Item(TimelineItem::Assistant { event: dst_ev, .. })) =
                                slots.get_mut(rep_idx)
                            {
                                dst_ev.text = new_text;
                                if new_t > 0.0 {
                                    dst_ev.t = new_t;
                                }
                            }
                        }
                        slots[final_idx] = Slot::Removed;
                    }
                    if let Some(nt) = new_trace
                        && let Some(Slot::Item(TimelineItem::Assistant { trace, .. })) = slots.get_mut(rep_idx)
                    {
                        if let Some(existing) = trace {
                            existing.merge(nt);
                        } else {
                            *trace = Some(nt);
                        }
                    }
                    if fid > 0 {
                        by_id.insert(fid, rep_idx);
                    }
                } else {
                    if let Some(nt) = new_trace
                        && let Some(Slot::Item(TimelineItem::Assistant { trace, .. })) = slots.get_mut(final_idx)
                    {
                        if let Some(existing) = trace {
                            existing.merge(nt);
                        } else {
                            *trace = Some(nt);
                        }
                    }
                    let trig_slot = all_tids.iter().filter_map(|id| seen_from_trig.get(id).copied().flatten()).next();
                    if let Some(wid) = watch_id {
                        let base_why = tid.and_then(|t| turn_why.get(&t).cloned()).unwrap_or_default();
                        let (root_id, text, updated_at) = match slots.get(final_idx) {
                            Some(Slot::Item(TimelineItem::Assistant { event, root_id, .. })) => (
                                *root_id,
                                event.text.clone().unwrap_or_default(),
                                if event.t > 0.0 { event.t } else { ev.t },
                            ),
                            _ => (final_id.unwrap_or(0), String::new(), ev.t),
                        };
                        let mut applied = HashSet::new();
                        if root_id > 0 {
                            applied.insert(root_id);
                        }
                        if let Some(fid) = final_id {
                            applied.insert(fid);
                        }
                        let mut counted = HashSet::new();
                        if let Some(t) = tid {
                            counted.insert(t);
                        }
                        for &mid in &applied {
                            watch_by_msg.insert(mid, wid.clone());
                        }
                        watch_entries.insert(
                            wid,
                            WatchEntry {
                                slot_idx: final_idx,
                                trig_slot,
                                base_why,
                                text,
                                turn_id: tid,
                                count: 1,
                                counted_turns: counted,
                                updated_at,
                                applied_ids: applied,
                            },
                        );
                    } else if let Some(rep) = ev.replaces {
                        replaced_map.insert(rep, final_idx);
                    }
                }
                continue;
            }

            // System handoff event: upgrade referenced user bubble to Steered/Queued and emit handoff note.
            if ev.kind == "system" && ev.bool_field("handoff") {
                flush_fold(&mut active_fold, &mut slots);
                push_day(ev.t, &mut last_day, &mut slots);
                if let Some(re_id) = ev.re
                    && let Some(&u_slot) = user_slots.get(&re_id)
                    && let Some(Slot::Item(TimelineItem::User { handoff_tag, .. })) = slots.get_mut(u_slot)
                {
                    let action = ev.str_field("handoff_action").unwrap_or("queue");
                    *handoff_tag = Some(if action == "steer" { "Steered" } else { "Queued" });
                }
                if let Some(tid) = ev.turn_id {
                    if let Some(pre) = turn_slots.remove(&tid) {
                        for si in pre {
                            slots[si] = Slot::Removed;
                        }
                    }
                    live_activities.remove(&tid);
                }
                let txt = note_text(ev);
                if !txt.is_empty() {
                    let idx = slots.len();
                    slots.push(Slot::Item(TimelineItem::SystemNote {
                        text: txt,
                        level: String::new(),
                        count: 1,
                        handoff: true,
                    }));
                    if let Some(re_id) = ev.re {
                        handoff_notes.insert(re_id, idx);
                    }
                }
                continue;
            }

            // Record watch_id & why metadata for turns.
            if let Some(wid) = ev.watch_id.as_deref() {
                if let Some(tid) = ev.turn_id {
                    turn_watch_id.insert(tid, wid.to_string());
                }
                if let Some(fid) = ev.from_u64() {
                    turn_watch_id.insert(fid, wid.to_string());
                }
            }
            if let Some(why) = ev.str_field("why") {
                if let Some(tid) = ev.turn_id {
                    turn_why.insert(tid, why.to_string());
                }
                if let Some(fid) = ev.from_u64() {
                    turn_why.insert(fid, why.to_string());
                }
            }

            // Hidden / suppressed events.
            let tool_name = ev.str_field("name").or_else(|| ev.str_field("tool")).unwrap_or("");
            if ev.kind == "tool" && matches!(tool_name, "mcp__seimei__summon" | "AskUserQuestion" | "mcp__seimei__ask")
            {
                continue;
            }
            if matches!(ev.kind.as_str(), "voice_end" | "voice_summary") {
                continue;
            }
            if ev.kind == "worker"
                && let Some(st @ ("replied" | "settled")) = ev.str_field("state").or_else(|| ev.str_field("event"))
            {
                // Settle earlier open "asking" cards before suppressing `replied`/`settled`
                let wid = ev.str_field("worker_id").or_else(|| ev.str_field("worker")).unwrap_or("");
                if !wid.is_empty()
                    && let Some(prev_asks) = open_worker_asks.get(wid)
                {
                    let settle_lbl = if st == "replied" { "Answered" } else { "Done" };
                    for &ai in prev_asks {
                        if let Some(Slot::Item(TimelineItem::Worker { asking_settled_label, .. })) = slots.get_mut(ai) {
                            *asking_settled_label = Some(settle_lbl);
                        }
                    }
                }
                continue;
            }
            if matches!(ev.kind.as_str(), "update" | "reasoning") && ev.text.as_deref().unwrap_or("").trim().is_empty()
            {
                continue;
            }

            // Handle tool_result immediately without touching day headers or folds.
            if ev.kind == "tool_result" {
                let tid = ev.str_field("tool_id").unwrap_or("");
                if let Some(&act_idx) = tool_to_activity.get(tid)
                    && let Some(Slot::Item(TimelineItem::Activity(act))) = slots.get_mut(act_idx)
                {
                    act.apply_result(ev);
                }
                continue;
            }

            // Check if an assistant message will replace an existing row in-place.
            let will_replace_watch = ev.kind == "assistant"
                && ev.replaces.is_some()
                && ev.watch_id.as_deref().is_some_and(|wid| {
                    watch_entries.contains_key(wid) || ev.replaces.and_then(|r| watch_by_msg.get(&r)).is_some()
                });
            let will_replace_plain = ev.kind == "assistant"
                && !will_replace_watch
                && ev.replaces.is_some_and(|r| replaced_map.contains_key(&r) || by_id.contains_key(&r));
            let will_replace = will_replace_watch || will_replace_plain;

            // A late reply to an earlier user message hoists above the next unanswered one.
            let hoist = if !is_traj && ev.kind == "assistant" && !ev.quick && !ev.bool_field("re_pin") {
                ev.re.filter(|&r| r > 0).and_then(|r| hoist_target(&user_marks, max_answered_re, r).map(|mi| (r, mi)))
            } else {
                None
            };

            if !will_replace && hoist.is_none() {
                flush_fold(&mut active_fold, &mut slots);
                push_day(ev.t, &mut last_day, &mut slots);
            }

            // Trigger headers in Trajectory (per `ev.turn`) or Chat (per `ev.from`).
            if is_traj {
                let turn_key = ev.str_field("turn").map(String::from);
                if turn_key.is_some() && turn_key != cur_traj_turn {
                    cur_traj_turn = turn_key;
                    if let Some(idx) = cur_activity.take()
                        && let Some(Slot::Item(TimelineItem::Activity(act))) = slots.get_mut(idx)
                    {
                        act.finish_running();
                    }
                    if let Some(trig_text) = trigger_text(ev, last_said_label.as_deref()) {
                        slots.push(Slot::Item(TimelineItem::Trigger { text: trig_text }));
                    }
                } else if turn_key.is_none() {
                    cur_traj_turn = None;
                }
            } else if let Some(from_id) = ev.from_u64()
                && ev.kind != "user"
                && !seen_from_trig.contains_key(&from_id)
                && !will_replace
                && hoist.is_none()
            {
                if let Some(idx) = cur_activity.take()
                    && let Some(Slot::Item(TimelineItem::Activity(act))) = slots.get_mut(idx)
                {
                    act.finish_running();
                }
                let trig_slot = trigger_text(ev, last_said_label.as_deref()).map(|trig_text| {
                    let s = slots.len();
                    slots.push(Slot::Item(TimelineItem::Trigger { text: trig_text }));
                    s
                });
                seen_from_trig.insert(from_id, trig_slot);
                if ev.turn_id.is_none() {
                    finish_legacy(&mut legacy, &mut slots, &mut cur_activity);
                    legacy = Some(LegacyTurn { user_id: None, from_id: Some(from_id), slots: Vec::new() });
                }
            }

            // Grouped Activity blocks: `tool`, `update`, `reasoning`.
            if ev.kind == "tool" || ev.kind == "update" || ev.kind == "reasoning" {
                let tid = ev.turn_id;
                let act_idx = if let Some(t) = tid {
                    live_activities.get(&t).copied()
                } else {
                    cur_activity.filter(
                        |&i| matches!(slots.get(i), Some(Slot::Item(TimelineItem::Activity(a))) if a.turn_id.is_none()),
                    )
                };
                let idx = match act_idx {
                    Some(i) if !matches!(slots.get(i), Some(Slot::Removed)) => i,
                    _ => {
                        let i = slots.len();
                        slots.push(Slot::Item(TimelineItem::Activity(ActivityGroup::new(ev.id, tid, ev.t))));
                        if let Some(t) = tid {
                            live_activities.insert(t, i);
                            turn_slots.entry(t).or_default().push(i);
                        } else {
                            cur_activity = Some(i);
                            if let Some(leg) = legacy.as_mut() {
                                leg.slots.push(i);
                            }
                        }
                        i
                    }
                };
                if let Some(Slot::Item(TimelineItem::Activity(act))) = slots.get_mut(idx) {
                    if ev.kind == "tool" {
                        act.add_call(ev);
                        if let Some(tool_id) = ev.str_field("tool_id")
                            && !tool_id.is_empty()
                        {
                            tool_to_activity.insert(tool_id.to_string(), idx);
                        }
                    } else {
                        act.add_thought(ev.text.as_deref().unwrap_or("").trim().to_string());
                    }
                }
                continue;
            }

            if !ev.parallel
                && !ev.quick
                && !ev.bool_field("command")
                && hoist.is_none()
                && let Some(idx) = cur_activity.take()
                && let Some(Slot::Item(TimelineItem::Activity(act))) = slots.get_mut(idx)
            {
                act.finish_running();
            }

            match ev.kind.as_str() {
                "user" => {
                    // A message delivered from a peer or channel renders as a hop pill, not a user bubble.
                    if ev.str_field("from_worker").is_some() {
                        slots.push(Slot::Item(TimelineItem::Hop(ev.clone())));
                        last_said_label = None;
                        continue;
                    }
                    let prev_user = last_user_id;
                    let prev_between = between_user;
                    if let Some(t) = ev.text.as_deref()
                        && !t.is_empty()
                    {
                        said.insert(ev.id, t.to_string());
                    }
                    if !ev.parallel {
                        finish_legacy(&mut legacy, &mut slots, &mut cur_activity);
                        legacy = Some(LegacyTurn { user_id: Some(ev.id), from_id: None, slots: Vec::new() });
                        last_user_id = Some(ev.id);
                        between_user = false;
                    } else {
                        between_user = true;
                    }
                    let voiced = ev.voice == Some(true);
                    if voiced {
                        spoken_users.insert(ev.id);
                    }
                    let idx = slots.len();
                    slots.push(Slot::Item(TimelineItem::User { event: ev.clone(), handoff_tag: None, voiced }));
                    if ev.id > 0 {
                        user_slots.insert(ev.id, idx);
                    }
                    if !is_traj && ev.id > 0 {
                        user_marks.push(UserMark { id: ev.id, slot: idx, prev_user, prev_between });
                        if user_marks.len() > 64 {
                            user_marks.remove(0);
                        }
                    }
                    last_said_label = None;
                }
                "assistant" => {
                    if !is_traj {
                        if let Some(re_id) = ev.re.filter(|&r| r > 0) {
                            chat_replied_to.insert(re_id);
                            if let Some(f_idx) = reply_folds.remove(&re_id)
                                && let Some(Slot::Item(TimelineItem::TrajectoryFold { label, .. })) =
                                    slots.get_mut(f_idx)
                                && label == "a reply to you"
                            {
                                slots[f_idx] = Slot::Removed;
                            }
                        }
                        if ev.from.is_none()
                            && let Some(tid) = ev.turn_id.filter(|&t| t > 0)
                        {
                            chat_replied_to.insert(tid);
                        }
                    }
                    if !ev.quick
                        && let Some(re_id) = ev.re
                        && let Some(h_idx) = handoff_notes.remove(&re_id)
                    {
                        slots[h_idx] = Slot::Removed;
                    }
                    if let Some(tid) = ev.turn_id {
                        live_activities.remove(&tid);
                    }
                    if let Some(t) = ev.text.as_deref()
                        && !t.is_empty()
                    {
                        said.insert(ev.id, t.to_string());
                    }

                    // In-place watch update.
                    if will_replace_watch && let Some(wid) = ev.watch_id.as_deref() {
                        let wkey = if watch_entries.contains_key(wid) {
                            wid.to_string()
                        } else {
                            ev.replaces.and_then(|r| watch_by_msg.get(&r).cloned()).unwrap_or_else(|| wid.to_string())
                        };
                        if let Some(w) = watch_entries.get_mut(&wkey)
                            && !w.applied_ids.contains(&ev.id)
                        {
                            let same_turn = ev.turn_id.is_some() && w.turn_id == ev.turn_id;
                            let prev_text = w.text.clone();
                            let w_slot = w.slot_idx;
                            if let Some(Slot::Item(TimelineItem::Assistant {
                                event: dst_ev, trace, watch_trig, ..
                            })) = slots.get_mut(w_slot)
                            {
                                dst_ev.text = ev.text.clone();
                                if ev.t > 0.0 {
                                    dst_ev.t = ev.t;
                                }
                                if !same_turn {
                                    *trace = None;
                                } else if !prev_text.trim().is_empty() {
                                    let entry = TraceEntry::Interim { text: prev_text };
                                    trace.get_or_insert_with(TurnTraceData::default).entries.push(entry);
                                }
                                w.text = ev.text.clone().unwrap_or_default();
                                if ev.turn_id.is_some() {
                                    w.turn_id = ev.turn_id;
                                }
                                if ev.turn_id.is_none_or(|t| w.counted_turns.insert(t)) {
                                    w.count += 1;
                                }
                                if ev.t > 0.0 {
                                    w.updated_at = ev.t;
                                }
                                if ev.id > 0 {
                                    w.applied_ids.insert(ev.id);
                                    watch_by_msg.insert(ev.id, wkey.clone());
                                    by_id.insert(ev.id, w_slot);
                                }
                                let trig_lbl = watch_trig_text(&w.base_why, w.updated_at, w.count);
                                if w.trig_slot.is_none() && w.count > 1 {
                                    *watch_trig = Some(trig_lbl.clone());
                                }
                                if let Some(ts) = w.trig_slot
                                    && let Some(Slot::Item(TimelineItem::Trigger { text, .. })) = slots.get_mut(ts)
                                {
                                    *text = trig_lbl;
                                }
                            }
                            if let Some(fid) = ev.from_u64()
                                && let Some(Some(dup_t)) = seen_from_trig.get(&fid)
                                && Some(*dup_t) != w.trig_slot
                            {
                                slots[*dup_t] = Slot::Removed;
                            }
                            continue;
                        }
                    }

                    // In-place plain `replaces` update.
                    if will_replace_plain
                        && let Some(rep_id) = ev.replaces
                        && let Some(&target_idx) = replaced_map.get(&rep_id).or_else(|| by_id.get(&rep_id))
                    {
                        if let Some(Slot::Item(TimelineItem::Assistant { event: dst_ev, .. })) =
                            slots.get_mut(target_idx)
                        {
                            dst_ev.text = ev.text.clone();
                            if ev.t > 0.0 {
                                dst_ev.t = ev.t;
                            }
                        }
                        if ev.id > 0 {
                            by_id.insert(ev.id, target_idx);
                        }
                        replaced_map.insert(rep_id, target_idx);
                        continue;
                    }

                    // Quote anchor on assistant replies (quick replies or non-adjacent / pinned `re`).
                    let prev_id = slots.iter().rev().find_map(|s| match s {
                        Slot::Item(TimelineItem::User { event, .. })
                        | Slot::Item(TimelineItem::Assistant { event, .. }) => Some(event.id),
                        _ => None,
                    });
                    let re_quote = if let Some((re_id, mark_idx)) = hoist {
                        // Hoisted late reply: anchor only when it does not directly follow the answered message.
                        max_answered_re = max_answered_re.max(re_id);
                        let mark = user_marks[mark_idx];
                        user_marks[mark_idx].prev_between = false;
                        if ev.id > 0 {
                            hoists.push((ev.id, mark.id));
                        }
                        if mark.prev_user != Some(re_id) || mark.prev_between {
                            said.get(&re_id)
                                .cloned()
                                .or_else(|| ev.str_field("re_text").map(String::from))
                                .map(|txt| (re_id, txt, "c".to_string()))
                        } else {
                            None
                        }
                    } else if ev.quick {
                        ev.re.filter(|&r| Some(r) != prev_id).and_then(|r| {
                            let txt = said.get(&r).cloned().or_else(|| ev.str_field("re_text").map(String::from))?;
                            Some((r, txt, "c".to_string()))
                        })
                    } else {
                        let re_pin = ev.bool_field("re_pin");
                        ev.re.filter(|&r| re_pin || Some(r) != last_user_id || between_user).and_then(|r| {
                            let txt = said.get(&r).cloned().or_else(|| ev.str_field("re_text").map(String::from))?;
                            between_user = false;
                            Some((r, txt, "c".to_string()))
                        })
                    };
                    if hoist.is_none()
                        && let Some(r) = ev.re.filter(|&r| r > 0)
                    {
                        max_answered_re = max_answered_re.max(r);
                    }

                    // Fallback pre-attached `ev.extra["trace"]` array if present.
                    let fallback_trace =
                        ev.extra.get("trace").and_then(|v| v.as_array()).filter(|a| !a.is_empty()).map(|arr| {
                            let entries: Vec<TraceEntry> = arr
                                .iter()
                                .map(|s| {
                                    let name =
                                        s["tool"].as_str().or_else(|| s["type"].as_str()).unwrap_or("step").to_string();
                                    let detail =
                                        s["summary"].as_str().or_else(|| s["text"].as_str()).unwrap_or("").to_string();
                                    TraceEntry::Call(ToolCallRow {
                                        tool_id: String::new(),
                                        short_name: name.clone(),
                                        name,
                                        summary: detail,
                                        command: None,
                                        output: None,
                                        running: false,
                                        failed: false,
                                    })
                                })
                                .collect();
                            TurnTraceData { steps: entries.len(), thoughts: 0, duration: 0.0, failed: 0, entries }
                        });

                    let voiced = ev.voice == Some(true) || ev.re.is_some_and(|r| spoken_users.contains(&r));
                    let has_offer = ev.bool_field("offer_thread") || ev.str_field("offer").is_some();
                    let idx = slots.len();
                    slots.push(Slot::Item(TimelineItem::Assistant {
                        event: ev.clone(),
                        root_id: ev.id,
                        trace: fallback_trace,
                        re_quote,
                        voiced,
                        has_offer,
                        watch_trig: None,
                    }));
                    if ev.id > 0 {
                        by_id.insert(ev.id, idx);
                    }
                    if ev.watch_id.is_none()
                        && let Some(rep) = ev.replaces
                    {
                        replaced_map.insert(rep, idx);
                    }
                    if let Some(wid) = ev.watch_id.as_deref()
                        && ev.turn_id.is_none()
                        && !watch_entries.contains_key(wid)
                    {
                        let trig_slot = ev.from_u64().and_then(|f| seen_from_trig.get(&f).copied().flatten());
                        let base_why = ev.str_field("why").unwrap_or("").to_string();
                        let mut applied = HashSet::new();
                        if ev.id > 0 {
                            applied.insert(ev.id);
                            watch_by_msg.insert(ev.id, wid.to_string());
                        }
                        watch_entries.insert(
                            wid.to_string(),
                            WatchEntry {
                                slot_idx: idx,
                                trig_slot,
                                base_why,
                                text: ev.text.clone().unwrap_or_default(),
                                turn_id: None,
                                count: 1,
                                counted_turns: HashSet::new(),
                                updated_at: ev.t,
                                applied_ids: applied,
                            },
                        );
                    }
                    if let Some(tid) = ev.turn_id {
                        turn_slots.entry(tid).or_default().push(idx);
                    } else if !ev.quick
                        && let Some(leg) = legacy.as_mut()
                    {
                        let matches_leg = ev.re.is_none()
                            || ev.re == leg.user_id
                            || (ev.from_u64().is_some() && ev.from_u64() == leg.from_id);
                        if matches_leg {
                            leg.slots.push(idx);
                        }
                    }
                    last_said_label = None;
                }
                "approval" => {
                    if let Some(aid) = ev.str_field("aid")
                        && !aid.is_empty()
                    {
                        approval_cards.insert(aid.to_string(), slots.len());
                    }
                    slots.push(Slot::Item(TimelineItem::Approval(ev.clone())));
                    last_said_label = None;
                }
                "worker" => {
                    let wid = ev.str_field("worker_id").or_else(|| ev.str_field("worker")).unwrap_or("").to_string();
                    let st = ev.str_field("state").or_else(|| ev.str_field("event")).unwrap_or("done");
                    // Any newer non-summoned worker event settles earlier open "asking" cards for the same worker
                    if !wid.is_empty()
                        && st != "summoned"
                        && let Some(prev_asks) = open_worker_asks.get(&wid)
                    {
                        let settle_lbl = match st {
                            "done" | "settled" => "Done",
                            "replied" => "Answered",
                            _ => "Closed",
                        };
                        for &ai in prev_asks {
                            if let Some(Slot::Item(TimelineItem::Worker { asking_settled_label, .. })) =
                                slots.get_mut(ai)
                            {
                                *asking_settled_label = Some(settle_lbl);
                            }
                        }
                    }
                    // Suppress `replied`/`settled` cards after settling earlier asking cards
                    if matches!(st, "replied" | "settled") {
                        continue;
                    }
                    let idx = slots.len();
                    slots.push(Slot::Item(TimelineItem::Worker { event: ev.clone(), asking_settled_label: None }));
                    if st == "asking" && !wid.is_empty() {
                        open_worker_asks.entry(wid).or_default().push(idx);
                    }
                    last_said_label = fold_label(ev);
                }
                "artifact" => {
                    slots.push(Slot::Item(TimelineItem::Artifact(ev.clone())));
                    last_said_label = None;
                }
                "image" => {
                    slots.push(Slot::Item(TimelineItem::Image(ev.clone())));
                    last_said_label = None;
                }
                "file" => {
                    slots.push(Slot::Item(TimelineItem::File(ev.clone())));
                    last_said_label = None;
                }
                "peer_message" | "channel_message" => {
                    slots.push(Slot::Item(TimelineItem::Hop(ev.clone())));
                    last_said_label = None;
                }
                "rate_limit" => {
                    let text = format_rate_limit(ev);
                    if !text.is_empty() {
                        let level = match ev.str_field("status") {
                            Some("rejected") => "error",
                            Some("allowed") => "",
                            _ => "warn",
                        };
                        slots.push(Slot::Item(TimelineItem::SystemNote {
                            text,
                            level: level.into(),
                            count: 1,
                            handoff: false,
                        }));
                    }
                    last_said_label = None;
                }
                "system" | "note" => {
                    let raw = ev.text.as_deref().unwrap_or("").trim();
                    if raw.is_empty() {
                        continue;
                    }
                    let text = note_text(ev);
                    if let Some((prev_idx, prev_t)) = recent_notes.get(raw).copied()
                        && (ev.t - prev_t).abs() < REPEAT_WINDOW_SECS
                        && let Some(Slot::Item(TimelineItem::SystemNote { count, .. })) = slots.get_mut(prev_idx)
                    {
                        *count += 1;
                        recent_notes.insert(raw.to_string(), (prev_idx, ev.t));
                        continue;
                    }
                    let level = ev.str_field("level").or_else(|| ev.str_field("tone")).unwrap_or("").to_string();
                    let idx = slots.len();
                    slots.push(Slot::Item(TimelineItem::SystemNote { text, level, count: 1, handoff: false }));
                    recent_notes.insert(raw.to_string(), (idx, ev.t));
                    last_said_label = None;
                }
                _ => {}
            }
        }

        flush_fold(&mut active_fold, &mut slots);
        if !busy {
            finish_legacy(&mut legacy, &mut slots, &mut cur_activity);
        }

        // Move hoisted late replies above the user message they answer.
        for (assistant_id, target_user_id) in hoists {
            let from = slots.iter().position(
                |s| matches!(s, Slot::Item(TimelineItem::Assistant { event, .. }) if event.id == assistant_id),
            );
            let to = slots
                .iter()
                .position(|s| matches!(s, Slot::Item(TimelineItem::User { event, .. }) if event.id == target_user_id));
            if let (Some(f), Some(t)) = (from, to)
                && f > t
            {
                let item = slots.remove(f);
                slots.insert(t, item);
            }
        }

        // Remove empty day dividers left behind if every event under a day was compacted away.
        let mut items: Vec<(usize, TimelineItem)> = slots
            .into_iter()
            .enumerate()
            .filter_map(|(si, s)| match s {
                Slot::Item(it) => Some((si, it)),
                Slot::Removed => None,
            })
            .collect();

        // Deduplicate consecutive day dividers (e.g. if items between them were compacted/removed).
        let mut deduped: Vec<(usize, TimelineItem)> = Vec::with_capacity(items.len());
        for (si, item) in items.drain(..) {
            if let TimelineItem::DayDivider(ref d) = item
                && matches!(deduped.last(), Some((_, TimelineItem::DayDivider(prev))) if prev == d)
            {
                continue;
            }
            deduped.push((si, item));
        }
        // Hoist moves shift slot indices, so re-anchor each mark by event id against the final
        // items instead of trusting its pre-hoist slot.
        let user_marks: Vec<UserMark> = user_marks
            .iter()
            .filter_map(|m| {
                deduped
                    .iter()
                    .position(|(_, it)| matches!(it, TimelineItem::User { event, .. } if event.id == m.id))
                    .map(|i| UserMark { slot: i, ..*m })
            })
            .collect();
        let _ = brand;
        ReducedTimeline { items: deduped.into_iter().map(|(_, it)| it).collect(), user_marks, max_answered_re }
    }

    pub fn is_quiet_system(ev: &EventRecord) -> bool {
        if ev.kind != "system" && ev.kind != "note" {
            return false;
        }
        if ev.bool_field("quiet") {
            return true;
        }
        let t = ev.text.as_deref().unwrap_or("").trim();
        t.starts_with("cache invalidated:")
            || t == "Context compacted."
            || t.starts_with("Context compacted")
            || t.starts_with("Session resumed")
    }

    pub fn note_text(ev: &EventRecord) -> String {
        let raw = ev.text.as_deref().unwrap_or("").trim();
        if let Some(c) = ev.f64_field("clock")
            && c > 0.0
        {
            return raw.replace("{clock}", &clock_local(c));
        }
        if let Some(cs) = ev.str_field("clock").filter(|s| !s.is_empty()) {
            return raw.replace("{clock}", cs);
        }
        raw.to_string()
    }

    pub fn format_rate_limit(ev: &EventRecord) -> String {
        let window = ev.str_field("window").unwrap_or("");
        let name = match window {
            "five_hour" => "5-hour",
            "seven_day" => "Weekly",
            other if !other.is_empty() => other,
            _ => "Usage",
        };
        let used = ev.f64_field("utilization").map(|u| format!("{} used, ", fmt_pct(u))).unwrap_or_default();
        let status = ev.str_field("status").unwrap_or("");
        let what = match status {
            "rejected" => "limit reached".to_string(),
            "allowed" => "limit cleared".to_string(),
            _ => format!("{used}ahead of pace"),
        };
        let reset = ev
            .f64_field("resets_at")
            .filter(|&r| r > 0.0 && status != "allowed")
            .map(|r| format!(". Resets {}", clock_local(r)))
            .unwrap_or_default();
        format!("{name} {what}{reset}")
    }

    fn watch_trig_text(base_why: &str, updated_at: f64, count: usize) -> String {
        let mut parts = Vec::new();
        if !base_why.is_empty() {
            parts.push(format!("after {base_why}"));
        }
        if updated_at > 0.0 {
            parts.push(format!("updated {}", clock_local(updated_at)));
        }
        if count > 1 {
            parts.push(format!("\u{00D7}{count}"));
        }
        parts.join(" \u{00B7} ")
    }

    fn trigger_text(ev: &EventRecord, last_said: Option<&str>) -> Option<String> {
        let why = ev.str_field("why").unwrap_or("");
        if !why.is_empty() {
            if last_said == Some(why) {
                return None;
            }
            return Some(format!("after {why}"));
        }
        Some("on its own".into())
    }

    pub fn fold_label(ev: &EventRecord) -> Option<String> {
        match ev.kind.as_str() {
            "worker" => {
                let name = ev.str_field("name").unwrap_or("shikigami");
                let state = ev.str_field("event").or_else(|| ev.str_field("state")).unwrap_or("done");
                let verb = match state {
                    "done" => "finished",
                    "asking" => "asked",
                    "failed" => "failed",
                    "summoned" => "started",
                    "stopped" | "interrupted" => "stopped",
                    other => other,
                };
                Some(format!("{name} {verb}"))
            }
            "assistant" => {
                if ev.re.is_some_and(|r| r > 0) {
                    Some("a reply to you".into())
                } else if let Some(why) = ev.str_field("why").filter(|s| !s.is_empty()) {
                    Some(why.to_string())
                } else {
                    Some("a note".into())
                }
            }
            "system" | "note" => {
                let t = ev.text.as_deref().unwrap_or("").trim();
                if t.is_empty() { None } else { Some("a note".into()) }
            }
            "peer_message" => {
                let from = ev.str_field("from_name").or_else(|| ev.str_field("from_worker")).unwrap_or("peer");
                let to = ev.str_field("to_name").or_else(|| ev.str_field("to_worker")).unwrap_or("peer");
                Some(format!("{from} \u{2192} {to}"))
            }
            "channel_message" => {
                let from = ev.str_field("from_name").or_else(|| ev.str_field("from_worker")).unwrap_or("peer");
                let channel = ev.str_field("channel").unwrap_or("");
                Some(format!("{from} \u{2192} #{channel}"))
            }
            _ => None,
        }
    }

    /// Strips the `[from peer ...]` / `[from #channel]` header a delivered peer message carries,
    /// matching `stripPeerHeader` in web/chat.js.
    pub fn strip_peer_header(text: &str) -> String {
        let rest = if let Some(r) = text.strip_prefix("[from peer") {
            r
        } else if let Some(r) = text.strip_prefix("[from #") {
            r
        } else {
            return text.to_string();
        };
        let Some(end) = rest.find(']') else { return text.to_string() };
        let after = &rest[end + 1..];
        after.strip_prefix('\n').unwrap_or(after).to_string()
    }

    /// Display fields of a peer-to-peer or shared-channel hop pill, matching `hopCard` in web/chat.js.
    #[derive(Clone, Debug, Default, PartialEq)]
    pub struct HopParts {
        pub channel: bool,
        pub from: String,
        pub to: String,
        pub hop: u64,
        pub cap: u64,
        pub rotated: bool,
        pub preview: String,
        pub sub: Option<String>,
        pub text: String,
    }

    pub fn hop_parts(ev: &EventRecord) -> HopParts {
        let is_user = ev.kind == "user";
        let channel_name = ev.str_field("channel").filter(|c| !c.is_empty());
        let channel = ev.kind == "channel_message" || (is_user && channel_name.is_some());
        let from = ev.str_field("from_name").or_else(|| ev.str_field("from_worker")).unwrap_or("peer").to_string();
        let to = if channel {
            format!("#{}", channel_name.unwrap_or(""))
        } else {
            ev.str_field("to_name").or_else(|| ev.str_field("to_worker")).unwrap_or("peer").to_string()
        };
        let hop = ev.u64_field("hop").or_else(|| ev.u64_field("peer_hop")).unwrap_or(0);
        let cap = ev.u64_field("cap").or_else(|| ev.u64_field("peer_cap")).unwrap_or(0);
        let raw = ev.text.as_deref().unwrap_or("");
        let text = if is_user { strip_peer_header(raw) } else { raw.to_string() };
        // First non-empty line without leading markdown markers, matching `firstLine` in web/chat.js.
        let preview = text
            .lines()
            .find(|l| !l.trim().is_empty())
            .unwrap_or("")
            .trim_start_matches(['#', '>', '*', '-', ' ', '\t'])
            .trim()
            .to_string();
        let sub = if channel {
            let recipients: Vec<&str> = ev
                .extra
                .get("recipients")
                .and_then(|v| v.as_array())
                .map(|a| a.iter().filter_map(|r| r.as_str()).collect())
                .unwrap_or_default();
            (!recipients.is_empty()).then(|| format!("To: {}", recipients.join(", ")))
        } else {
            channel_name.map(|c| format!("via #{c}"))
        };
        HopParts { channel, from, to, hop, cap, rotated: ev.bool_field("rotated"), preview, sub, text }
    }

    fn normalize_tool_name(name: &str) -> String {
        for prefix in
            ["mcp__desktop__", "mcp__browser__", "mcp__computer__", "mcp__music__", "mcp__queue__", "mcp__watch__"]
        {
            if let Some(rest) = name.strip_prefix(prefix) {
                return format!("mcp__seimei__{rest}");
            }
        }
        name.to_string()
    }

    pub fn tool_phrase(raw_name: &str, n: usize) -> String {
        let name = normalize_tool_name(raw_name);
        match name.as_str() {
            "Bash" => format!("ran {}", plural(n, "a command", "commands")),
            "Read" => format!("read {}", plural(n, "a file", "files")),
            "Edit" | "Write" | "MultiEdit" | "NotebookEdit" => format!("edited {}", plural(n, "a file", "files")),
            "Grep" | "Glob" => {
                if n == 1 {
                    "searched the files".into()
                } else {
                    format!("searched {n} times")
                }
            }
            "WebSearch" => "searched the web".into(),
            "WebFetch" => format!("opened {}", plural(n, "a page", "pages")),
            "Agent" | "Task" => format!("started {}", plural(n, "a subagent", "subagents")),
            "TodoWrite" | "TaskCreate" | "TaskUpdate" | "TaskList" | "TaskGet" => "updated its steps".into(),
            "ToolSearch" => "loaded tools".into(),
            "AskUserQuestion" | "mcp__seimei__ask" => {
                if n == 1 {
                    "asked you a question".into()
                } else {
                    format!("asked you {n} questions")
                }
            }
            "mcp__seimei__workers" => "checked the shikigami".into(),
            "mcp__seimei__peek" => {
                if n == 1 {
                    "checked a shikigami".into()
                } else {
                    format!("checked shikigami {n} times")
                }
            }
            "mcp__seimei__session_peek" => {
                if n == 1 {
                    "checked a session".into()
                } else {
                    format!("checked sessions {n} times")
                }
            }
            "mcp__seimei__screenshot" => {
                if n == 1 {
                    "took a screenshot".into()
                } else {
                    format!("took {n} screenshots")
                }
            }
            "mcp__seimei__message" => {
                if n == 1 {
                    "messaged a shikigami".into()
                } else {
                    format!("sent {n} shikigami messages")
                }
            }
            "mcp__shikigami__message_peer" => {
                if n == 1 {
                    "messaged a peer".into()
                } else {
                    format!("sent {n} peer messages")
                }
            }
            "mcp__shikigami__broadcast_channel" => {
                if n == 1 {
                    "broadcast to a channel".into()
                } else {
                    format!("sent {n} channel broadcasts")
                }
            }
            "mcp__seimei__stop" => "stopped a shikigami".into(),
            "mcp__seimei__archive" => {
                if n == 1 {
                    "archived a shikigami".into()
                } else {
                    format!("archived {n} shikigami")
                }
            }
            "mcp__seimei__show_image" => {
                if n == 1 {
                    "showed you an image".into()
                } else {
                    format!("showed you {n} images")
                }
            }
            "mcp__seimei__send_file" => {
                if n == 1 {
                    "sent you a file".into()
                } else {
                    format!("sent you {n} files")
                }
            }
            "mcp__seimei__show_artifact" => {
                if n == 1 {
                    "showed you an artifact".into()
                } else {
                    format!("showed you {n} artifacts")
                }
            }
            "mcp__seimei__browser_tabs" => "looked at your tabs".into(),
            "mcp__seimei__browser_read" => {
                if n == 1 {
                    "read a page".into()
                } else {
                    format!("read {n} page parts")
                }
            }
            "mcp__seimei__browser_open" => {
                if n == 1 {
                    "opened a tab".into()
                } else {
                    format!("opened {n} tabs")
                }
            }
            "mcp__seimei__browser_switch" => "switched tabs".into(),
            "mcp__seimei__browser_close" => "closed tabs".into(),
            "mcp__seimei__browser_download" => {
                if n == 1 {
                    "started a download".into()
                } else {
                    format!("started {n} downloads")
                }
            }
            "mcp__seimei__browser_downloads" => "checked the downloads".into(),
            other => {
                let short = if other.starts_with("mcp__") {
                    other.split("__").last().unwrap_or(other).replace('_', " ")
                } else {
                    other.to_string()
                };
                if n == 1 { format!("used {short}") } else { format!("used {short} {n} times") }
            }
        }
    }

    use seimei_client::format::capitalize_first;
    pub use seimei_client::format::doing_phrase;

    pub fn tool_icon_kind(name: &str) -> &'static str {
        match name {
            "Bash" => "Bash",
            "Read" => "Read",
            "Edit" | "Write" | "MultiEdit" | "NotebookEdit" => "Edit",
            "Grep" | "Glob" => "Search",
            n if n.starts_with("Web") => "Web",
            _ => "Tool",
        }
    }

    pub fn format_trace_duration(sec: f64) -> String {
        let s = sec.round().max(0.0) as u64;
        if s < 1 {
            return String::new();
        }
        if s < 60 {
            return format!("{s}s");
        }
        let m = s / 60;
        let r = s % 60;
        if m < 60 {
            return if r > 0 { format!("{m}m {r}s") } else { format!("{m}m") };
        }
        let h = m / 60;
        let rm = m % 60;
        if rm > 0 { format!("{h}h {rm}m") } else { format!("{h}h") }
    }

    fn plural(n: usize, one: &str, many: &str) -> String {
        if n == 1 { one.to_string() } else { format!("{n} {many}") }
    }

    #[cfg(test)]
    mod tests {
        use serde_json::json;

        use super::*;

        fn ev(v: serde_json::Value) -> EventRecord {
            EventRecord::from_value(v).expect("valid event")
        }

        #[test]
        fn groups_tool_tool_result_update_and_suppresses_hidden_tools() {
            let events = vec![
                ev(
                    json!({"id": 1, "type": "tool", "t": 100.0, "tool_id": "t1", "name": "Bash", "summary": "ls", "command": "ls -la"}),
                ),
                ev(
                    json!({"id": 2, "type": "tool", "t": 101.0, "tool_id": "t2", "name": "mcp__seimei__summon", "summary": "ignored"}),
                ),
                ev(json!({"id": 3, "type": "tool_result", "t": 102.0, "tool_id": "t1", "output": "README.md"})),
                ev(json!({"id": 4, "type": "update", "t": 103.0, "text": "Checking files"})),
                ev(json!({"id": 5, "type": "reasoning", "t": 104.0, "text": "Looks good"})),
            ];
            let tl = reduce_timeline(&events, false, "seimei", 200.0, true);
            let acts: Vec<_> = tl
                .items
                .iter()
                .filter_map(|it| match it {
                    TimelineItem::Activity(a) => Some(a),
                    _ => None,
                })
                .collect();
            assert_eq!(acts.len(), 1);
            assert_eq!(acts[0].entries.len(), 3);
            assert_eq!(acts[0].thoughts, 2);
            assert_eq!(acts[0].running, 0);
            assert_eq!(acts[0].summary_label(), "Ran a command");
            match &acts[0].entries[0] {
                ActivityEntry::Call(r) => {
                    assert_eq!(r.output.as_deref(), Some("README.md"));
                    assert!(!r.running);
                }
                _ => panic!("expected call"),
            }
        }

        #[test]
        fn turn_done_compacts_activity_and_interim_into_trace() {
            let events = vec![
                ev(json!({"id": 10, "type": "user", "t": 100.0, "text": "check status"})),
                ev(
                    json!({"id": 11, "type": "tool", "t": 101.0, "turn_id": 10, "tool_id": "t1", "name": "Read", "summary": "Cargo.toml"}),
                ),
                ev(
                    json!({"id": 12, "type": "tool_result", "t": 102.0, "turn_id": 10, "tool_id": "t1", "output": "ok"}),
                ),
                ev(json!({"id": 13, "type": "assistant", "t": 103.0, "turn_id": 10, "text": "Interim note"})),
                ev(json!({"id": 14, "type": "assistant", "t": 105.0, "turn_id": 10, "text": "Final answer"})),
                ev(
                    json!({"id": 15, "type": "turn_done", "t": 105.0, "turn_id": 10, "final_id": 14, "steps": 2, "thoughts": 0, "duration": 5.0}),
                ),
            ];
            let tl = reduce_timeline(&events, false, "seimei", 200.0, false);
            let assistants: Vec<_> = tl
                .items
                .iter()
                .filter_map(|it| match it {
                    TimelineItem::Assistant { event, trace, .. } => Some((event, trace)),
                    _ => None,
                })
                .collect();
            assert_eq!(assistants.len(), 1);
            assert_eq!(assistants[0].0.id, 14);
            let trace = assistants[0].1.as_ref().expect("trace attached");
            assert_eq!(trace.steps, 2);
            assert_eq!(trace.pill_label(), "2 steps \u{00B7} 5s");
            assert_eq!(trace.entries.len(), 2);
        }

        #[test]
        fn watch_id_and_replaces_collapse_in_place_and_attach_offer() {
            let events = vec![
                ev(
                    json!({"id": 20, "type": "assistant", "t": 100.0, "watch_id": "w1", "why": "ci watch", "text": "Build running"}),
                ),
                ev(
                    json!({"id": 21, "type": "assistant", "t": 160.0, "watch_id": "w1", "replaces": 20, "text": "Build passed"}),
                ),
                ev(json!({"id": 22, "type": "offer", "t": 161.0, "re": 20})),
            ];
            let tl = reduce_timeline(&events, false, "seimei", 200.0, false);
            let assistants: Vec<_> = tl
                .items
                .iter()
                .filter_map(|it| match it {
                    TimelineItem::Assistant { event, watch_trig, has_offer, .. } => {
                        Some((event, watch_trig, *has_offer))
                    }
                    _ => None,
                })
                .collect();
            assert_eq!(assistants.len(), 1);
            assert_eq!(assistants[0].0.text.as_deref(), Some("Build passed"));
            assert!(assistants[0].1.as_deref().is_some_and(|s| s.contains("\u{00D7}2")));
            assert!(assistants[0].2);
        }

        #[test]
        fn legacy_turn_compacts_when_not_busy() {
            let events = vec![
                ev(json!({"id": 30, "type": "user", "t": 100.0, "text": "legacy"})),
                ev(json!({"id": 31, "type": "tool", "t": 101.0, "tool_id": "lt1", "name": "Grep", "summary": "foo"})),
                ev(json!({"id": 32, "type": "tool_result", "t": 102.0, "tool_id": "lt1", "output": "bar"})),
                ev(json!({"id": 33, "type": "assistant", "t": 106.0, "re": 30, "text": "Done"})),
            ];
            let tl = reduce_timeline(&events, false, "seimei", 200.0, false);
            let assistants: Vec<_> = tl
                .items
                .iter()
                .filter_map(|it| match it {
                    TimelineItem::Assistant { event, trace, .. } => Some((event.id, trace.as_ref())),
                    _ => None,
                })
                .collect();
            assert_eq!(assistants.len(), 1);
            assert_eq!(assistants[0].0, 33);
            assert_eq!(assistants[0].1.unwrap().steps, 1);
        }

        #[test]
        fn worker_asking_card_settles_on_replied_settled_and_stopped() {
            let events = vec![
                ev(
                    json!({"id": 40, "type": "worker", "t": 100.0, "worker_id": "w1", "name": "alpha", "state": "asking", "text": "Proceed?"}),
                ),
                ev(
                    json!({"id": 41, "type": "worker", "t": 110.0, "worker_id": "w1", "name": "alpha", "state": "replied"}),
                ),
                ev(
                    json!({"id": 42, "type": "worker", "t": 120.0, "worker_id": "w2", "name": "beta", "state": "asking", "text": "Deploy?"}),
                ),
                ev(
                    json!({"id": 43, "type": "worker", "t": 130.0, "worker_id": "w2", "name": "beta", "state": "settled"}),
                ),
                ev(
                    json!({"id": 44, "type": "worker", "t": 140.0, "worker_id": "w3", "name": "gamma", "state": "asking", "text": "Wait?"}),
                ),
                ev(
                    json!({"id": 45, "type": "worker", "t": 150.0, "worker_id": "w3", "name": "gamma", "state": "stopped"}),
                ),
            ];
            let tl = reduce_timeline(&events, false, "seimei", 200.0, false);
            let workers: Vec<_> = tl
                .items
                .iter()
                .filter_map(|it| match it {
                    TimelineItem::Worker { event, asking_settled_label } => {
                        Some((event.id, event.str_field("state").unwrap_or(""), *asking_settled_label))
                    }
                    _ => None,
                })
                .collect();
            // `replied` and `settled` emit no cards, while `stopped` emits a compact note.
            assert_eq!(
                workers,
                vec![
                    (40, "asking", Some("Answered")),
                    (42, "asking", Some("Done")),
                    (44, "asking", Some("Closed")),
                    (45, "stopped", None),
                ]
            );
        }

        #[test]
        fn trim_timeline_preserves_open_approvals_and_asking_cards() {
            let mut events = Vec::new();
            events.push(ev(json!({
                "id": 1,
                "type": "approval",
                "t": 100.0,
                "approval_id": "open-aid",
                "tool": "Bash",
                "options": [{"id": "allow", "label": "Allow"}]
            })));
            events.push(ev(json!({
                "id": 2,
                "type": "worker",
                "t": 101.0,
                "worker_id": "w-open",
                "name": "scout",
                "state": "asking",
                "text": "Need input"
            })));
            for i in 3..=620u64 {
                events.push(ev(json!({
                    "id": i,
                    "type": "assistant",
                    "t": 100.0 + i as f64,
                    "text": format!("msg {i}")
                })));
            }
            let tl = reduce_timeline(&events, false, "seimei", 1000.0, false);
            let indices = super::super::trim_timeline_indices(&tl.items, &HashMap::new());
            assert!(indices.len() <= super::super::TRIM_TARGET_ITEMS + 2);
            let kept_ids: HashSet<u64> = indices
                .iter()
                .filter_map(|&idx| match &tl.items[idx] {
                    TimelineItem::Approval(e) | TimelineItem::Worker { event: e, .. } => Some(e.id),
                    _ => None,
                })
                .collect();
            assert!(kept_ids.contains(&1), "open approval must survive trimming");
            assert!(kept_ids.contains(&2), "open asking card must survive trimming");
        }

        #[test]
        fn worker_helpers_format_sentence_and_model() {
            assert_eq!(
                super::super::first_line_sentence("Build failed on line 10. More details follow.\nSecond line"),
                "Build failed on line 10."
            );
            let e = ev(json!({"id": 99, "type": "worker", "t": 100.0, "model": "claude-sonnet-4-6", "effort": "high"}));
            let label = super::super::worker_model_label(&e);
            assert_eq!(label, "Sonnet, High");
        }

        #[test]
        fn virt_height_cache_windows_long_timelines_with_exact_spacers() {
            let mut cache = super::super::VirtHeightCache::default();
            cache.sync(1, 70, 450);
            cache.heights.fill(100.0);
            // Mid-scroll at y=20000 with 800px viewport should only render the visible slice + overscan.
            let (start, end, top_pad, bot_pad) = cache.window_for(20_000.0, 800.0, false);
            assert!(start > 150 && end < 220, "expected narrow slice, got {start}..{end}");
            assert!(end - start < 25, "expected <25 rendered items, got {}", end - start);
            assert!((top_pad - (start as f32) * (100.0 + super::super::VIRT_ITEM_GAP)).abs() < 0.1);
            assert!((bot_pad - ((450 - end) as f32) * (100.0 + super::super::VIRT_ITEM_GAP)).abs() < 0.1);

            // Unmeasured first frame pinned to bottom anchors to the tail.
            let (tail_start, tail_end, _, tail_bot) = cache.window_for(0.0, 0.0, true);
            assert_eq!(tail_end, 450);
            assert_eq!(tail_start, 450 - super::super::VIRT_MIN_ITEMS);
            assert_eq!(tail_bot, 0.0);
        }

        fn user_assistant_seq(tl: &ReducedTimeline) -> Vec<(u64, &'static str)> {
            tl.items
                .iter()
                .filter_map(|it| match it {
                    TimelineItem::User { event, .. } => Some((event.id, "user")),
                    TimelineItem::Assistant { event, .. } => Some((event.id, "assistant")),
                    _ => None,
                })
                .collect()
        }

        fn assert_marks_point_at_their_user_items(tl: &ReducedTimeline) {
            for m in &tl.user_marks {
                assert!(
                    matches!(&tl.items[m.slot], TimelineItem::User { event, .. } if event.id == m.id),
                    "mark {} points at the wrong item",
                    m.id
                );
            }
        }

        #[test]
        fn strip_peer_header_removes_peer_and_channel_prefixes() {
            assert_eq!(strip_peer_header("[from peer alice]\nhello there"), "hello there");
            assert_eq!(strip_peer_header("[from #general] hi"), " hi");
            assert_eq!(strip_peer_header("[from peer bob]"), "");
            assert_eq!(strip_peer_header("plain text"), "plain text");
            assert_eq!(strip_peer_header("[from peer alice"), "[from peer alice");
        }

        #[test]
        fn hop_parts_parse_peer_channel_and_delivered_user_events() {
            // Shapes as emitted by crates/core/src/workers/mod.rs.
            let peer = ev(json!({
                "id": 11, "type": "peer_message", "t": 100.0,
                "from_worker": "w1", "from_name": "alice",
                "to_worker": "w2", "to_name": "bob",
                "hop": 2, "cap": 6, "rotated": true,
                "text": "first line\nsecond line",
            }));
            let p = hop_parts(&peer);
            assert!(!p.channel);
            assert_eq!(p.from, "alice");
            assert_eq!(p.to, "bob");
            assert_eq!((p.hop, p.cap), (2, 6));
            assert!(p.rotated);
            assert_eq!(p.preview, "first line");
            assert_eq!(p.sub, None);
            assert_eq!(p.text, "first line\nsecond line");
            assert_eq!(fold_label(&peer).as_deref(), Some("alice \u{2192} bob"));

            let chan = ev(json!({
                "id": 12, "type": "channel_message", "t": 101.0,
                "channel": "general", "from_worker": "w1", "from_name": "alice",
                "recipients": ["bob", "carol"], "hop": 1, "cap": 20,
                "text": "standup notes",
            }));
            let c = hop_parts(&chan);
            assert!(c.channel);
            assert_eq!(c.to, "#general");
            assert_eq!(c.sub.as_deref(), Some("To: bob, carol"));
            assert_eq!(fold_label(&chan).as_deref(), Some("alice \u{2192} #general"));

            // A user event delivered from a peer carries from_worker/peer_hop/peer_cap and a header.
            let delivered = ev(json!({
                "id": 13, "type": "user", "t": 102.0,
                "from_worker": "w1", "from_name": "alice",
                "peer_hop": 3, "peer_cap": 6,
                "text": "[from peer alice]\nplease review",
            }));
            let d = hop_parts(&delivered);
            assert!(!d.channel);
            assert_eq!(d.from, "alice");
            assert_eq!((d.hop, d.cap), (3, 6));
            assert_eq!(d.text, "please review");
            assert_eq!(d.preview, "please review");

            let via_channel = ev(json!({
                "id": 14, "type": "user", "t": 103.0,
                "from_worker": "w1", "from_name": "alice", "channel": "general",
                "peer_hop": 1, "peer_cap": 20,
                "text": "[from #general] standup",
            }));
            let v = hop_parts(&via_channel);
            assert!(v.channel);
            assert_eq!(v.to, "#general");
            // The header strip consumes one newline at most, matching stripPeerHeader in web/chat.js.
            assert_eq!(v.text, " standup");
        }

        #[test]
        fn peer_and_channel_events_render_hop_pills_and_fold_in_chat() {
            let events = vec![
                ev(json!({"id": 1, "type": "user", "t": 100.0, "text": "hi"})),
                ev(json!({
                    "id": 2, "type": "peer_message", "t": 101.0, "lane": "t",
                    "from_worker": "w1", "from_name": "alice", "to_worker": "w2", "to_name": "bob",
                    "hop": 1, "cap": 6, "text": "ping",
                })),
                ev(json!({
                    "id": 3, "type": "user", "t": 102.0,
                    "from_worker": "w1", "from_name": "alice", "peer_hop": 1, "peer_cap": 6,
                    "text": "[from peer alice]\nhello back",
                })),
            ];
            // Trajectory lane: the peer message renders as a hop pill.
            let traj = reduce_timeline(&events, true, "seimei", 200.0, false);
            let hops: Vec<u64> = traj
                .items
                .iter()
                .filter_map(|it| match it {
                    TimelineItem::Hop(e) => Some(e.id),
                    _ => None,
                })
                .collect();
            assert_eq!(hops, vec![2]);

            // Chat lane: the lane-t peer message folds into the trajectory pill; the delivered
            // user event renders as a hop pill, not a user bubble, and is not tracked as a user mark.
            let chat = reduce_timeline(&events, false, "seimei", 200.0, false);
            let hop_ids: Vec<u64> = chat
                .items
                .iter()
                .filter_map(|it| match it {
                    TimelineItem::Hop(e) => Some(e.id),
                    _ => None,
                })
                .collect();
            assert_eq!(hop_ids, vec![3]);
            assert!(!chat.items.iter().any(|it| matches!(it, TimelineItem::User { event, .. } if event.id == 3)));
            let fold = chat.items.iter().find_map(|it| match it {
                TimelineItem::TrajectoryFold { label, .. } => Some(label.as_str()),
                _ => None,
            });
            assert_eq!(fold, Some("alice \u{2192} bob"));
            let mark_ids: Vec<u64> = chat.user_marks.iter().map(|m| m.id).collect();
            assert_eq!(mark_ids, vec![1]);
        }

        #[test]
        fn tool_phrase_names_peer_and_channel_verbs() {
            assert_eq!(tool_phrase("mcp__shikigami__message_peer", 1), "messaged a peer");
            assert_eq!(tool_phrase("mcp__shikigami__message_peer", 3), "sent 3 peer messages");
            assert_eq!(tool_phrase("mcp__shikigami__broadcast_channel", 1), "broadcast to a channel");
            assert_eq!(tool_phrase("mcp__shikigami__broadcast_channel", 2), "sent 2 channel broadcasts");
        }

        #[test]
        fn late_reply_hoists_above_the_next_unanswered_user_message() {
            // Normal turn: the reply directly follows its user message, nothing hoists.
            let events = vec![
                ev(json!({"id": 1, "type": "user", "t": 100.0, "text": "first"})),
                ev(json!({"id": 2, "type": "assistant", "t": 101.0, "re": 1, "text": "answer one"})),
            ];
            let tl = reduce_timeline(&events, false, "seimei", 200.0, false);
            assert_eq!(user_assistant_seq(&tl), vec![(1, "user"), (2, "assistant")]);
            assert_eq!(tl.max_answered_re, 1);
            assert_eq!(live_insert_index(&tl, false, Some(1)), None);
            assert_eq!(live_insert_index(&tl, false, None), None);
            assert_eq!(live_insert_index(&tl, true, Some(1)), None);

            // Late reply: user 2 was sent before the reply to user 1 arrived, so the reply
            // hoists above user 2 and a live stream for it inserts at user 2's item.
            let events = vec![
                ev(json!({"id": 1, "type": "user", "t": 100.0, "text": "first"})),
                ev(json!({"id": 2, "type": "user", "t": 101.0, "text": "second"})),
                ev(json!({"id": 3, "type": "assistant", "t": 102.0, "re": 1, "text": "late answer"})),
            ];
            let tl = reduce_timeline(&events, false, "seimei", 200.0, false);
            assert_eq!(user_assistant_seq(&tl), vec![(1, "user"), (3, "assistant"), (2, "user")]);
            assert_eq!(tl.max_answered_re, 1);
            assert_marks_point_at_their_user_items(&tl);
            let idx = live_insert_index(&tl, false, Some(1)).expect("live reply hoists above user 2");
            assert!(matches!(&tl.items[idx], TimelineItem::User { event, .. } if event.id == 2));
            assert_eq!(live_insert_index(&tl, false, Some(2)), None);
        }

        #[test]
        fn answered_user_message_blocks_the_hoist() {
            let events = vec![
                ev(json!({"id": 1, "type": "user", "t": 100.0, "text": "first"})),
                ev(json!({"id": 2, "type": "user", "t": 101.0, "text": "second"})),
                ev(json!({"id": 3, "type": "assistant", "t": 102.0, "re": 2, "text": "answer two"})),
                ev(json!({"id": 4, "type": "assistant", "t": 103.0, "re": 1, "text": "late answer one"})),
            ];
            let tl = reduce_timeline(&events, false, "seimei", 200.0, false);
            // User 2 already has an answer, so the late reply to user 1 stays at the bottom.
            assert_eq!(user_assistant_seq(&tl), vec![(1, "user"), (2, "user"), (3, "assistant"), (4, "assistant")]);
            assert_eq!(tl.max_answered_re, 2);
            assert_eq!(live_insert_index(&tl, false, Some(1)), None);
        }

        #[test]
        fn multi_turn_interleaving_hoists_only_before_unanswered_turns() {
            let events = vec![
                ev(json!({"id": 1, "type": "user", "t": 100.0, "text": "one"})),
                ev(json!({"id": 2, "type": "assistant", "t": 101.0, "re": 1, "text": "answer one"})),
                ev(json!({"id": 3, "type": "user", "t": 102.0, "text": "two"})),
                ev(json!({"id": 4, "type": "assistant", "t": 103.0, "re": 3, "text": "answer two"})),
                ev(json!({"id": 5, "type": "user", "t": 104.0, "text": "three"})),
                ev(json!({"id": 6, "type": "assistant", "t": 105.0, "re": 3, "text": "late answer two"})),
            ];
            let tl = reduce_timeline(&events, false, "seimei", 200.0, false);
            // The late reply to user 3 hoists above user 5, the next unanswered user message.
            assert_eq!(
                user_assistant_seq(&tl),
                vec![(1, "user"), (2, "assistant"), (3, "user"), (4, "assistant"), (6, "assistant"), (5, "user"),]
            );
            assert_marks_point_at_their_user_items(&tl);
            let idx = live_insert_index(&tl, false, Some(3)).expect("live reply hoists above user 5");
            assert!(matches!(&tl.items[idx], TimelineItem::User { event, .. } if event.id == 5));
            assert_eq!(live_insert_index(&tl, false, Some(5)), None);
        }

        #[test]
        fn hoist_keeps_user_marks_on_their_final_items() {
            let events = vec![
                ev(json!({"id": 1, "type": "user", "t": 100.0, "text": "one"})),
                ev(json!({"id": 2, "type": "user", "t": 101.0, "text": "two"})),
                ev(json!({"id": 3, "type": "user", "t": 102.0, "text": "three"})),
                ev(json!({"id": 4, "type": "assistant", "t": 103.0, "re": 1, "text": "late answer one"})),
            ];
            let tl = reduce_timeline(&events, false, "seimei", 200.0, false);
            // The late reply to user 1 hoists above user 2, shifting users 2 and 3 right by one.
            assert_eq!(user_assistant_seq(&tl), vec![(1, "user"), (4, "assistant"), (2, "user"), (3, "user")]);
            assert_marks_point_at_their_user_items(&tl);
            // A live reply to user 1 inserts above user 2; to user 2, above user 3.
            let idx1 = live_insert_index(&tl, false, Some(1)).expect("live reply hoists above user 2");
            assert!(matches!(&tl.items[idx1], TimelineItem::User { event, .. } if event.id == 2));
            let idx2 = live_insert_index(&tl, false, Some(2)).expect("live reply hoists above user 3");
            assert!(matches!(&tl.items[idx2], TimelineItem::User { event, .. } if event.id == 3));
            assert_eq!(live_insert_index(&tl, false, Some(3)), None);
        }

        #[test]
        fn re_pin_reply_does_not_hoist() {
            let events = vec![
                ev(json!({"id": 1, "type": "user", "t": 100.0, "text": "first"})),
                ev(json!({"id": 2, "type": "user", "t": 101.0, "text": "second"})),
                ev(json!({"id": 3, "type": "assistant", "t": 102.0, "re": 1, "re_pin": true, "text": "pinned answer"})),
            ];
            let tl = reduce_timeline(&events, false, "seimei", 200.0, false);
            assert_eq!(user_assistant_seq(&tl), vec![(1, "user"), (2, "user"), (3, "assistant")]);
            let anchor = tl.items.iter().find_map(|it| match it {
                TimelineItem::Assistant { re_quote, .. } => re_quote.as_ref(),
                _ => None,
            });
            assert_eq!(anchor.map(|(id, txt, _)| (*id, txt.as_str())), Some((1, "first")));
        }
    }
}
