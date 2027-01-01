//! Tasks lane (`Now`, `All tasks`, and `Archived`) matching web/tasks.js and web/style.css.

use std::cell::RefCell;
use std::collections::HashSet;

use gpui::prelude::*;
use gpui::{
    AnyElement, Context, Div, ElementId, FontWeight, HighlightStyle, Hsla, KeyDownEvent, MouseButton, MouseMoveEvent,
    MouseUpEvent, SharedString, StyledText, div, px,
};
use seimei_client::format::{clock_local, day_label, now_secs, phase_ms, shape_of};
use serde_json::Value;

use super::{icon_tile_round, page_scroll, section_heading_with_count};
use crate::app::SeimeiApp;
use crate::assets::{Icon, icon};
use crate::components::widgets::{
    apply_group_radii, apply_stateful_group_radii, connected_segmented_button, empty_state, focus_ring_style,
    is_activate_key, tonal_pill,
};
use crate::motion::{effects_fast, is_reduced_motion, spatial_fast};
use crate::shapes::{animated_chevron, shaped_badge, shaped_badge_arrive, wavy_progress};
use crate::theme::{AlphaExt, M3Shape, M3Type, SeimeiTheme, state_layer_hover, state_layer_press, tabular_font};

const STALE_SECS: f64 = 3.0 * 86_400.0;
const SWIPE_LOCK_PX: f32 = 12.0;
const SWIPE_ARM_PX: f32 = 96.0;
const SWIPE_MAX_PX: f32 = 160.0;

#[derive(Clone, Debug)]
struct SwipeDrag {
    tid: String,
    start_x: f32,
    start_y: f32,
    locked: bool,
}

thread_local! {
    static SWIPE_DRAG: RefCell<Option<SwipeDrag>> = const { RefCell::new(None) };
    static LAST_SWIPE_END_MS: RefCell<u64> = const { RefCell::new(0) };
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum TaskNavTarget {
    Worker(String),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum TaskKind {
    Ask,
    Review,
    You,
    Run,
    Open,
    Done,
}

#[derive(Clone, Debug)]
enum SubPart {
    Plain(String),
    Warn(String),
    Accent(String),
}

fn task_nav_target(item: &Value) -> Option<TaskNavTarget> {
    item["worker"].as_str().filter(|s| !s.is_empty()).map(|wid| TaskNavTarget::Worker(wid.to_string()))
}

fn open_task_target(app: &mut SeimeiApp, target: &TaskNavTarget, cx: &mut Context<SeimeiApp>) {
    match target {
        TaskNavTarget::Worker(wid) => app.open_worker_detail(wid.clone(), cx),
    }
}

fn meta_parts(item: &Value, show_project: bool) -> Vec<SubPart> {
    let mut out = Vec::new();
    let proj = item["project"].as_str().unwrap_or("");
    let owner = item["owner"].as_str().unwrap_or("");
    if !owner.is_empty() && owner != "you" && (show_project || owner != proj) {
        out.push(SubPart::Plain(owner.to_string()));
    }
    out
}

fn stale_days(item: &Value, paused_projects: &HashSet<&str>, now: f64) -> u64 {
    let state = item["state"].as_str().unwrap_or("open");
    if state == "done" {
        return 0;
    }
    let proj = item["project"].as_str().unwrap_or("");
    let parked = state == "paused" || paused_projects.contains(proj);
    if !parked {
        return 0;
    }
    let last = item["since"].as_f64().unwrap_or(0.0).max(item["updated"].as_f64().unwrap_or(0.0));
    let idle = now - last;
    if idle >= STALE_SECS { (idle / 86_400.0).floor() as u64 } else { 0 }
}

fn task_steps(item: &Value) -> Option<(u64, u64, String)> {
    if let Some(ss) = item["steps"].as_array()
        && !ss.is_empty()
    {
        let done = ss.iter().filter(|s| s["state"].as_str() == Some("completed")).count() as u64;
        let cur = ss
            .iter()
            .find(|s| s["state"].as_str() == Some("in_progress"))
            .and_then(|s| s["title"].as_str())
            .unwrap_or("")
            .to_string();
        return Some((done, ss.len() as u64, cur));
    }
    let total = item["total"].as_u64().or_else(|| item["progress"]["total"].as_u64()).unwrap_or(0);
    if total > 0 {
        let done = item["done"].as_u64().or_else(|| item["progress"]["done"].as_u64()).unwrap_or(0);
        let cur = item["step"].as_str().or_else(|| item["doing"].as_str()).unwrap_or("").to_string();
        return Some((done, total, cur));
    }
    None
}

fn by_pos(a: &Value, b: &Value) -> std::cmp::Ordering {
    a["pos"].as_i64().unwrap_or(0).cmp(&b["pos"].as_i64().unwrap_or(0))
}

fn is_mine(item: &Value) -> bool {
    item["owner"].as_str() == Some("you") && item["state"].as_str() == Some("open")
}

fn project_rank(live: &[&Value]) -> u8 {
    if live.iter().any(|t| t["state"].as_str() == Some("asks")) {
        0
    } else if live.iter().any(|t| t["state"].as_str() == Some("review")) {
        1
    } else if live.iter().any(|t| t["state"].as_str() == Some("running")) {
        2
    } else {
        3
    }
}

fn live_task_order(state: &str) -> u8 {
    match state {
        "review" => 0,
        "asks" | "running" => 1,
        "open" => 2,
        _ => 3,
    }
}

fn paused_project_set(data: &Value) -> HashSet<&str> {
    data["projects"]
        .as_array()
        .map(|ps| {
            ps.iter().filter(|p| p["paused"].as_bool().unwrap_or(false)).filter_map(|p| p["name"].as_str()).collect()
        })
        .unwrap_or_default()
}

fn collect_tasks(data: &Value) -> Vec<&Value> {
    if let Some(arr) = data["tasks"].as_array() {
        return arr.iter().collect();
    }
    if let Some(arr) = data["items"].as_array() {
        return arr.iter().collect();
    }
    let mut out = Vec::new();
    if let Some(projects) = data["projects"].as_array() {
        for p in projects {
            if let Some(ts) = p["tasks"].as_array() {
                out.extend(ts.iter());
            }
        }
    }
    out
}

/// Live tasks belonging to non-paused projects (matching `active()` in web/tasks.js).
fn active_tasks(data: &Value) -> Vec<&Value> {
    let paused = paused_project_set(data);
    collect_tasks(data)
        .into_iter()
        .filter(|t| {
            let state = t["state"].as_str().unwrap_or("open");
            let proj = t["project"].as_str().unwrap_or("");
            state != "done" && state != "paused" && !paused.contains(proj)
        })
        .collect()
}

/// Each shikigami's next open task in `pos` order (matching `nexts()` in web/tasks.js).
fn next_per_owner<'a>(ts: &[&'a Value]) -> Vec<&'a Value> {
    let mut sorted = ts.to_vec();
    sorted.sort_by(|a, b| by_pos(a, b));
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for item in sorted {
        let state = item["state"].as_str().unwrap_or("open");
        let owner = item["owner"].as_str().unwrap_or("");
        if state == "open" && owner != "you" && seen.insert(owner) {
            out.push(item);
        }
    }
    out
}

/// Collapsed project summary capped to top 2 priority states plus optional stale warning.
fn collapsed_summary_parts(live: &[&Value], paused_projects: &HashSet<&str>, now: f64) -> Vec<SubPart> {
    let (mut asks, mut review, mut you, mut running, mut open) = (0usize, 0, 0, 0, 0);
    let mut max_stale = 0u64;
    for t in live {
        match t["state"].as_str() {
            Some("asks") => asks += 1,
            Some("review") => review += 1,
            Some("running") => running += 1,
            Some("open") if t["owner"].as_str() == Some("you") => you += 1,
            Some("open") => open += 1,
            _ => {}
        }
        max_stale = max_stale.max(stale_days(t, paused_projects, now));
    }
    let mut parts = Vec::new();

    if asks > 0 {
        parts.push(SubPart::Warn(if asks == 1 { "1 question".into() } else { format!("{asks} questions") }));
    }
    if review > 0 {
        parts.push(SubPart::Warn(format!("{review} review")));
    }
    if you > 0 {
        parts.push(SubPart::Warn(format!("{you} for you")));
    }
    if running > 0 {
        parts.push(SubPart::Accent(format!("{running} running")));
    }
    if open > 0 {
        parts.push(SubPart::Plain(format!("{open} open")));
    }
    parts.truncate(2);

    if max_stale > 0 {
        parts.push(SubPart::Warn(format!("untouched {max_stale} days")));
    }
    parts
}

/// Merges today's done tasks from the live board with server archive rows, deduplicated by id and newest-first.
fn merge_archive_tasks<'a>(board: Option<&'a Value>, archive: Option<&'a Value>) -> Vec<&'a Value> {
    let arch_rows: &[Value] = archive.and_then(|v| v["tasks"].as_array()).map(Vec::as_slice).unwrap_or(&[]);
    let mut seen: HashSet<&str> = arch_rows.iter().filter_map(|t| t["id"].as_str()).collect();
    let mut out: Vec<&'a Value> = Vec::with_capacity(arch_rows.len());
    if let Some(b) = board {
        for t in collect_tasks(b) {
            if t["state"].as_str() == Some("done") {
                let id = t["id"].as_str().unwrap_or("");
                if id.is_empty() || seen.insert(id) {
                    out.push(t);
                }
            }
        }
    }
    out.extend(arch_rows.iter());
    out.sort_by(|a, b| {
        let ta = a["done_at"].as_f64().or_else(|| a["updated"].as_f64()).unwrap_or(0.0);
        let tb = b["done_at"].as_f64().or_else(|| b["updated"].as_f64()).unwrap_or(0.0);
        tb.total_cmp(&ta)
    });
    out
}

fn archive_matches(item: &Value, query_lower: &str) -> bool {
    if query_lower.is_empty() {
        return true;
    }
    for key in ["id", "title", "project", "owner"] {
        if item[key].as_str().is_some_and(|s| s.to_lowercase().contains(query_lower)) {
            return true;
        }
    }
    false
}

/// Computes case-insensitive byte highlight ranges for inline archive search matching.
fn match_highlight_ranges(text: &str, query: &str) -> Vec<std::ops::Range<usize>> {
    let q = query.trim();
    if q.is_empty() {
        return Vec::new();
    }
    let lower_text = text.to_lowercase();
    let lower_q = q.to_lowercase();
    if lower_text.len() != text.len() {
        return Vec::new();
    }
    let mut ranges = Vec::new();
    let mut start = 0;
    while let Some(pos) = lower_text[start..].find(&lower_q) {
        let abs = start + pos;
        let end = abs + lower_q.len();
        if text.is_char_boundary(abs) && text.is_char_boundary(end) {
            ranges.push(abs..end);
        }
        start = end;
    }
    ranges
}

fn render_marked_text(text: String, query: &str, t: &SeimeiTheme) -> AnyElement {
    let ranges = match_highlight_ranges(&text, query);
    if ranges.is_empty() {
        return div().truncate().child(text).into_any_element();
    }
    let style = HighlightStyle {
        color: Some(t.on_primary_container),
        background_color: Some(t.primary_container),
        ..Default::default()
    };
    let highlights: Vec<(std::ops::Range<usize>, HighlightStyle)> = ranges.into_iter().map(|r| (r, style)).collect();
    div().truncate().child(StyledText::new(text).with_highlights(highlights)).into_any_element()
}

#[allow(clippy::too_many_arguments)]
fn render_sub_parts(
    parts: &[SubPart],
    item: Option<&Value>,
    show_ref: bool,
    plain_color: Hsla,
    wrap_lines: bool,
    t: &SeimeiTheme,
) -> Div {
    let mut text_row = div().flex_1().min_w_0().flex().items_center().gap(px(0.0));
    if wrap_lines {
        text_row = text_row.flex_wrap();
    } else {
        text_row = text_row.overflow_hidden();
    }

    for (i, part) in parts.iter().enumerate() {
        if i > 0 {
            text_row =
                text_row.child(div().text_size(px(14.0)).line_height(px(20.0)).text_color(plain_color).child(", "));
        }
        let span = match part {
            SubPart::Plain(s) => {
                div().text_size(px(14.0)).line_height(px(20.0)).text_color(plain_color).child(s.clone())
            }
            SubPart::Warn(s) => div()
                .text_size(px(14.0))
                .line_height(px(20.0))
                .font_weight(FontWeight::MEDIUM)
                .text_color(t.warn)
                .child(s.clone()),
            SubPart::Accent(s) => div()
                .text_size(px(14.0))
                .line_height(px(20.0))
                .font_weight(FontWeight::MEDIUM)
                .text_color(t.primary)
                .child(s.clone()),
        };
        text_row = text_row.child(span);
    }

    let mut row = div().w_full().flex().items_center().gap(px(8.0)).child(text_row);

    if let Some(it) = item
        && show_ref
        && let Some(id) = it["id"].as_str()
        && id.starts_with('#')
    {
        row = row.child(
            div()
                .flex_none()
                .font(tabular_font())
                .text_size(px(12.0))
                .line_height(px(16.0))
                .text_color(t.text_3)
                .child(id.to_string()),
        );
    }

    row
}

fn render_user_tick_button(
    id: String,
    key_prefix: &str,
    idx: usize,
    done: bool,
    t: &SeimeiTheme,
    cx: &mut Context<SeimeiApp>,
) -> gpui::Stateful<Div> {
    let id_tick = id.clone();
    let visual: AnyElement = if done {
        icon(Icon::Check, 20.0, t.ok).into_any_element()
    } else {
        div().size(px(24.0)).rounded_full().border_2().border_color(t.warn).into_any_element()
    };

    div()
        .id(ElementId::Name(SharedString::from(format!("tick-{key_prefix}-{id}-{idx}"))))
        .size(px(40.0))
        .flex_none()
        .rounded_full()
        .flex()
        .items_center()
        .justify_center()
        .cursor_pointer()
        .focus_visible(|s| focus_ring_style(s, t))
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .on_click(cx.listener(move |app, _, _, cx| {
            cx.stop_propagation();
            if !id_tick.is_empty() {
                app.tick_task_with_undo(id_tick.clone(), !done, true, cx);
            }
        }))
        .child(visual)
}

pub fn render_tasks(app: &SeimeiApp, cx: &mut Context<SeimeiApp>) -> impl IntoElement {
    let t = &app.theme;
    let view = app.state.tasks_view.as_str();
    let all_view = view == "all";
    let watches_view = view == "watches";
    let bottom_pad = if app.state.snack.is_some() { 96.0 } else { 36.0 };

    if app.state.tasks_show_archived {
        let body = render_tasks_archive(app, cx);
        return page_scroll(
            "tasks-scroll",
            div().w_full().max_w(px(720.0)).mx_auto().flex().flex_col().child(body),
            12.0,
            bottom_pad,
            app,
        );
    }

    let switcher = div()
        .w_full()
        .flex()
        .gap(px(2.0))
        .mb(px(8.0))
        .child(connected_segmented_button("tv-now", "Now", 0, 3, view == "now", true, t.container, t).on_click(
            cx.listener(|app, _, _, cx| {
                app.state.tasks_view = "now".into();
                app.prefs.tasks_view = "now".into();
                seimei_client::cache::write_prefs(&app.data_dir, &app.prefs);
                cx.notify();
            }),
        ))
        .child(connected_segmented_button("tv-all", "All", 1, 3, all_view, true, t.container, t).on_click(cx.listener(
            |app, _, _, cx| {
                app.state.tasks_view = "all".into();
                app.prefs.tasks_view = "all".into();
                seimei_client::cache::write_prefs(&app.data_dir, &app.prefs);
                cx.notify();
            },
        )))
        .child(connected_segmented_button("tv-watches", "Watches", 2, 3, watches_view, true, t.container, t).on_click(
            cx.listener(|app, _, _, cx| {
                app.state.tasks_view = "watches".into();
                app.prefs.tasks_view = "watches".into();
                seimei_client::cache::write_prefs(&app.data_dir, &app.prefs);
                app.refresh_watches(cx);
                cx.notify();
            }),
        ));

    if watches_view {
        return page_scroll(
            "tasks-scroll",
            div()
                .w_full()
                .max_w(px(720.0))
                .mx_auto()
                .flex()
                .flex_col()
                .child(switcher)
                .child(crate::views::secondary::render_watches_content(app, cx)),
            12.0,
            bottom_pad,
            app,
        );
    }
    let content: AnyElement = match &app.state.tasks {
        None => {
            if let Some(err) = &app.state.tasks_error
                && !app.state.tasks_loading
            {
                div()
                    .w_full()
                    .py(px(48.0))
                    .px(px(24.0))
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap(px(12.0))
                    .child(M3Type::TITLE_MD.apply(div().text_color(t.text)).child("Couldn't load tasks"))
                    .child(M3Type::BODY_MD.apply(div().text_color(t.text_3)).child(err.clone()))
                    .child(
                        tonal_pill("tasks-retry", "Retry", t)
                            .on_click(cx.listener(|app, _, _, cx| app.refresh_tasks(cx))),
                    )
                    .into_any_element()
            } else {
                div()
                    .w_full()
                    .flex()
                    .flex_col()
                    .child(switcher)
                    .child(empty_state("Tasks", "Loading board...", t))
                    .into_any_element()
            }
        }
        Some(data) => {
            let all_items = collect_tasks(data);
            let archived_count = data["archived"].as_u64().unwrap_or(0);
            if all_items.is_empty() && archived_count == 0 {
                div()
                    .w_full()
                    .flex()
                    .flex_col()
                    .child(switcher)
                    .child(empty_state(
                        "No tasks",
                        if all_view { "No tasks on the board yet." } else { "Tasks agents need from you appear here." },
                        t,
                    ))
                    .into_any_element()
            } else {
                let mut wrap = div().w_full().flex().flex_col().child(switcher);
                if let Some(err) = &app.state.tasks_error
                    && !app.state.tasks_loading
                {
                    wrap = wrap.child(
                        div()
                            .w_full()
                            .mt(px(8.0))
                            .px(px(16.0))
                            .py(px(10.0))
                            .rounded(px(M3Shape::MD))
                            .bg(t.error_container)
                            .text_color(t.on_error_container)
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap(px(12.0))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .text_size(px(13.0))
                                    .truncate()
                                    .child(format!("Couldn't refresh tasks: {err}")),
                            )
                            .child(
                                div()
                                    .id("tasks-inline-retry")
                                    .px(px(10.0))
                                    .py(px(4.0))
                                    .rounded_full()
                                    .text_size(px(13.0))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(t.on_error_container)
                                    .cursor_pointer()
                                    .on_click(cx.listener(|app, _, _, cx| app.refresh_tasks(cx)))
                                    .child("Retry"),
                            ),
                    );
                }
                if all_view {
                    wrap = wrap.child(render_all_tasks(app, data, cx));
                } else {
                    wrap = wrap.child(render_now_tasks(app, data, cx));
                }
                wrap.into_any_element()
            }
        }
    };

    page_scroll(
        "tasks-scroll",
        div().w_full().max_w(px(720.0)).mx_auto().flex().flex_col().child(content),
        12.0,
        bottom_pad,
        app,
    )
}

fn render_now_tasks(app: &SeimeiApp, data: &Value, cx: &mut Context<SeimeiApp>) -> Div {
    let t = &app.theme;
    let now = now_secs();
    let ts = active_tasks(data);

    let mut asks: Vec<&Value> = ts.iter().copied().filter(|x| x["state"].as_str() == Some("asks")).collect();
    let mut review: Vec<&Value> = ts.iter().copied().filter(|x| x["state"].as_str() == Some("review")).collect();
    let mut yours: Vec<&Value> = ts.iter().copied().filter(|x| is_mine(x)).collect();
    let mut running: Vec<&Value> = ts.iter().copied().filter(|x| x["state"].as_str() == Some("running")).collect();
    for list in [&mut asks, &mut review, &mut yours, &mut running] {
        list.sort_by(|a, b| by_pos(a, b));
    }

    let needs_count = asks.len() + review.len() + yours.len();
    let up_next = next_per_owner(&ts);
    let mut col = div().w_full().flex().flex_col();

    // Needs you section (all asks, then all review, then 1 user task + "Show N more").
    if needs_count == 0 {
        let clear_since = app.state.tasks_clear_since.unwrap_or_else(|| {
            collect_tasks(data).iter().filter_map(|x| x["done_at"].as_f64()).fold(0.0_f64, f64::max).max(0.0)
        });
        let clear_ts = if clear_since > 0.0 { clear_since } else { now };
        let animated_badge = shaped_badge_arrive(
            format!("all-clear-arrive-{}", clear_ts as u64),
            "very-sunny",
            40.0,
            t.ok,
            t.on_ok,
            Some((Icon::Check, 24.0)),
            app.freeze_motion,
        );
        col = col.child(
            div()
                .w_full()
                .mt(px(16.0))
                .px(px(16.0))
                .py(px(12.0))
                .min_h(px(68.0))
                .rounded(px(M3Shape::XL))
                .bg(t.ok_container)
                .text_color(t.on_ok_container)
                .flex()
                .items_center()
                .gap(px(16.0))
                .child(animated_badge)
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .child(M3Type::TITLE_MD_EMPH.apply(div().text_color(t.on_ok_container)).child("All clear"))
                        .child(
                            M3Type::BODY_MD
                                .apply(div().font(tabular_font()).text_color(t.on_ok_container))
                                .child(format!("Since {}", clock_local(clear_ts))),
                        ),
                ),
        );
    } else {
        col = col.child(section_heading_with_count("Needs you", needs_count, t.warn));
        let expanded = app.state.tasks_needs_expanded || app.state.show_all_needs;
        let shown_yours = if expanded { yours.len() } else { yours.len().min(1) };
        let has_more = yours.len() > shown_yours;
        let total_rows = asks.len() + review.len() + shown_yours + usize::from(has_more);

        let mut grp = div().w_full().flex().flex_col().gap(px(2.0));
        let mut idx = 0usize;
        for item in &asks {
            let mut parts = meta_parts(item, true);
            parts.push(SubPart::Plain("question".into()));
            grp = grp.child(render_needs_row(app, item, TaskKind::Ask, parts, idx, total_rows, cx));
            idx += 1;
        }
        for item in &review {
            let mut parts = meta_parts(item, true);
            parts.push(SubPart::Plain("review".into()));
            grp = grp.child(render_needs_row(app, item, TaskKind::Review, parts, idx, total_rows, cx));
            idx += 1;
        }
        for item in yours.iter().take(shown_yours) {
            grp = grp.child(render_needs_row(
                app,
                item,
                TaskKind::You,
                vec![SubPart::Plain("your task".into())],
                idx,
                total_rows,
                cx,
            ));
            idx += 1;
        }
        if has_more {
            let rem = yours.len() - shown_yours;
            let hover = state_layer_hover(t.on_warn_container, t.warn_container);
            let press = state_layer_press(t.on_warn_container, t.warn_container);
            grp = grp.child(
                apply_stateful_group_radii(
                    div().id("needs-more").w_full().min_h(px(48.0)).px(px(16.0)).bg(t.warn_container),
                    idx,
                    total_rows,
                    M3Shape::XL,
                    M3Shape::SM,
                )
                .flex()
                .items_center()
                .text_size(px(14.0))
                .font_weight(FontWeight::MEDIUM)
                .text_color(t.on_warn_container)
                .cursor_pointer()
                .hover(move |s| s.bg(hover))
                .active(move |s| s.bg(press))
                .on_click(cx.listener(|app, _, _, cx| {
                    app.state.tasks_needs_expanded = true;
                    app.state.show_all_needs = true;
                    cx.notify();
                }))
                .child(format!("Show {rem} more")),
            );
        }
        col = col.child(grp);
    }

    // Running section with wavy progress bar.
    if !running.is_empty() {
        col = col.child(section_heading_with_count("Running", running.len(), t.primary));
        let mut grp = div().w_full().flex().flex_col().gap(px(2.0));
        let n = running.len();
        for (i, item) in running.iter().enumerate() {
            grp = grp.child(render_running_row(app, item, i, n, cx));
        }
        col = col.child(grp);
    }

    // Up next section (all shikigami's next open task; no 6-item cap).
    if !up_next.is_empty() {
        col = col.child(section_heading_with_count("Up next", up_next.len(), t.text_2));
        let mut grp = div().w_full().flex().flex_col().gap(px(2.0));
        let n = up_next.len();
        for (i, item) in up_next.iter().enumerate() {
            let owner = item["owner"].as_str().unwrap_or("");
            let parts = if owner.is_empty() { Vec::new() } else { vec![SubPart::Plain(owner.to_string())] };
            grp = grp.child(render_task_row(app, item, TaskKind::Open, parts, "upnext", i, n, false, false, "", cx));
        }
        col = col.child(grp);
    }

    col
}

struct ProjectBucket<'a> {
    name: String,
    paused: bool,
    live: Vec<&'a Value>,
    done: Vec<&'a Value>,
    orig_idx: usize,
    rank: u8,
}

enum BoardRowItem<'a> {
    ProjectHeader { name: String, live_len: usize, summary_parts: Vec<SubPart>, open: bool, idx_tag: String },
    DoneFold { name: String, done_count: usize, shown: bool, idx_tag: String },
    Task { item: &'a Value, kind: TaskKind, parts: Vec<SubPart>, run: bool, key_prefix: String },
}

fn build_project_buckets(data: &Value) -> (Vec<ProjectBucket<'_>>, Vec<ProjectBucket<'_>>, Vec<String>) {
    let all = collect_tasks(data);
    let mut entries: Vec<(String, bool)> = Vec::new();
    if let Some(ps) = data["projects"].as_array() {
        for p in ps {
            let name = p["name"].as_str().or_else(|| p["id"].as_str()).unwrap_or("").to_string();
            if !name.is_empty() && !entries.iter().any(|(n, _)| n == &name) {
                entries.push((name, p["paused"].as_bool().unwrap_or(false)));
            }
        }
    }
    for item in &all {
        let proj = item["project"].as_str().unwrap_or("");
        if !proj.is_empty() && !entries.iter().any(|(n, _)| n == proj) {
            entries.push((proj.to_string(), false));
        }
    }

    let mut active = Vec::new();
    let mut held = Vec::new();
    let mut gone = Vec::new();

    for (orig_idx, (name, paused)) in entries.into_iter().enumerate() {
        let mut live = Vec::new();
        let mut done = Vec::new();
        for &item in &all {
            if item["project"].as_str() == Some(name.as_str()) {
                if item["state"].as_str() == Some("done") {
                    done.push(item);
                } else {
                    live.push(item);
                }
            }
        }
        done.sort_by(|a, b| {
            let da = a["done_at"].as_f64().unwrap_or(0.0);
            let db = b["done_at"].as_f64().unwrap_or(0.0);
            db.total_cmp(&da)
        });

        if live.is_empty() {
            gone.push(name);
            continue;
        }
        let rank = project_rank(&live);
        let bucket = ProjectBucket { name, paused, live, done, orig_idx, rank };
        if bucket.paused {
            held.push(bucket);
        } else {
            active.push(bucket);
        }
    }

    active.sort_by(|a, b| a.rank.cmp(&b.rank).then_with(|| a.orig_idx.cmp(&b.orig_idx)));
    held.sort_by(|a, b| a.rank.cmp(&b.rank).then_with(|| a.orig_idx.cmp(&b.orig_idx)));
    (active, held, gone)
}

fn flatten_board_rows<'a>(
    app: &SeimeiApp,
    buckets: Vec<ProjectBucket<'a>>,
    next_ids: &HashSet<&str>,
    paused_projects: &HashSet<&str>,
    now: f64,
    group_tag: &str,
) -> Vec<BoardRowItem<'a>> {
    let mut rows = Vec::new();
    for (pi, bucket) in buckets.into_iter().enumerate() {
        let open = app.state.open_projects.contains(&bucket.name);
        let name = bucket.name.clone();
        let summary_parts = if open { Vec::new() } else { collapsed_summary_parts(&bucket.live, paused_projects, now) };
        rows.push(BoardRowItem::ProjectHeader {
            name: name.clone(),
            live_len: bucket.live.len(),
            summary_parts,
            open,
            idx_tag: format!("{group_tag}-p{pi}"),
        });
        if !open {
            continue;
        }
        // Done fold sits ABOVE live tasks, oldest at top when expanded.
        if !bucket.done.is_empty() {
            let shown = app.state.tasks_done_open.contains(&name) || app.state.open_done_projects.contains(&name);
            rows.push(BoardRowItem::DoneFold {
                name: name.clone(),
                done_count: bucket.done.len(),
                shown,
                idx_tag: format!("{group_tag}-p{pi}-fold"),
            });
            if shown {
                for item in bucket.done.into_iter().rev() {
                    let mut parts = meta_parts(item, false);
                    parts.push(SubPart::Plain("done".into()));
                    rows.push(BoardRowItem::Task {
                        item,
                        kind: TaskKind::Done,
                        parts,
                        run: false,
                        key_prefix: format!("{group_tag}-p{pi}-done"),
                    });
                }
            }
        }

        let mut plain: Vec<&'a Value> = bucket.live;

        let push_live_task = |rows: &mut Vec<BoardRowItem<'a>>, item: &'a Value, key_prefix: String| {
            let state = item["state"].as_str().unwrap_or("open");
            let owner = item["owner"].as_str().unwrap_or("");
            let id = item["id"].as_str().unwrap_or("");
            let days = stale_days(item, paused_projects, now);
            let mut parts = meta_parts(item, false);
            let (kind, run) = if days > 0 {
                parts.push(SubPart::Plain(if state == "paused" { "paused".into() } else { state.to_string() }));
                parts.push(SubPart::Warn(format!("untouched {days} days")));
                (if owner == "you" { TaskKind::You } else { TaskKind::Open }, false)
            } else if state == "asks" {
                parts.push(SubPart::Plain("question".into()));
                (TaskKind::Ask, false)
            } else if state == "review" {
                parts.push(SubPart::Plain("review".into()));
                (TaskKind::Review, false)
            } else if state == "running" {
                let step =
                    task_steps(item).map(|(_, _, c)| c).filter(|s| !s.is_empty()).unwrap_or_else(|| "running".into());
                parts.push(SubPart::Plain(step));
                (TaskKind::Run, true)
            } else if owner == "you" {
                parts.clear();
                parts.push(SubPart::Plain(if state == "paused" { "paused".into() } else { "your task".into() }));
                (TaskKind::You, false)
            } else {
                if next_ids.contains(id) {
                    parts.push(SubPart::Accent("next".into()));
                } else {
                    parts.push(SubPart::Plain(if state == "paused" { "paused".into() } else { "open".into() }));
                }
                (TaskKind::Open, false)
            };

            rows.push(BoardRowItem::Task { item, kind, parts, run, key_prefix });
        };

        let sort_live = |list: &mut Vec<&'a Value>| {
            list.sort_by(|a, b| {
                let oa = live_task_order(a["state"].as_str().unwrap_or(""));
                let ob = live_task_order(b["state"].as_str().unwrap_or(""));
                oa.cmp(&ob).then_with(|| by_pos(a, b))
            });
        };

        sort_live(&mut plain);
        for item in plain {
            push_live_task(&mut rows, item, format!("{group_tag}-p{pi}-live"));
        }
    }
    rows
}

fn render_board_group(app: &SeimeiApp, rows: Vec<BoardRowItem<'_>>, cx: &mut Context<SeimeiApp>) -> Div {
    let t = &app.theme;
    let total = rows.len();
    let mut grp = div().w_full().flex().flex_col().gap(px(2.0));
    let reduced = is_reduced_motion();

    for (idx, row_item) in rows.into_iter().enumerate() {
        match row_item {
            BoardRowItem::ProjectHeader { name, live_len, summary_parts, open, idx_tag } => {
                let name_click = name.clone();
                let bg = t.container;
                let hover = state_layer_hover(t.text, bg);
                let press = state_layer_press(t.text, bg);
                let mut hdr = apply_stateful_group_radii(
                    div()
                        .id(ElementId::Name(SharedString::from(format!("prow-{idx_tag}"))))
                        .w_full()
                        .min_h(px(64.0))
                        .px(px(16.0))
                        .py(px(12.0))
                        .bg(bg),
                    idx,
                    total,
                    M3Shape::LG_INC,
                    M3Shape::XS,
                )
                .flex()
                .items_center()
                .gap(px(12.0))
                .cursor_pointer()
                .focus_visible(|s| focus_ring_style(s, t))
                .hover(move |s| s.bg(hover))
                .active(move |s| s.bg(press))
                .on_click(cx.listener(move |app, _, _, cx| {
                    app.toggle_task_project_open(name_click.clone(), cx);
                }))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .gap(px(2.0))
                        .child(
                            M3Type::TITLE_MD
                                .apply(div().font_weight(FontWeight::SEMIBOLD).text_color(t.text).truncate())
                                .child(name),
                        )
                        .when(!open && !summary_parts.is_empty(), |el| {
                            el.child(render_sub_parts(&summary_parts, None, false, t.text_3, false, t))
                        }),
                );

                if open && live_len > 0 {
                    hdr = hdr.child(
                        div()
                            .flex_none()
                            .min_w(px(24.0))
                            .h(px(24.0))
                            .px(px(8.0))
                            .rounded_full()
                            .bg(t.container_highest)
                            .font(tabular_font())
                            .text_color(t.text_2)
                            .text_size(px(12.0))
                            .font_weight(FontWeight::MEDIUM)
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(live_len.to_string()),
                    );
                }

                hdr = hdr.child(animated_chevron(
                    format!("tprow-chev-{idx_tag}"),
                    open,
                    20.0,
                    t.text_3,
                    app.freeze_motion,
                ));
                if !reduced {
                    hdr = hdr.transitions(|tr| tr.bg(effects_fast()).rounded(spatial_fast()));
                }
                grp = grp.child(hdr);
            }
            BoardRowItem::DoneFold { name, done_count, shown, idx_tag } => {
                let done_name = name.clone();
                let bg = t.container_high;
                let hover = state_layer_hover(t.text, bg);
                let press = state_layer_press(t.text, bg);
                let label = if shown { "Hide done".to_string() } else { format!("{done_count} done") };
                let mut fold = apply_stateful_group_radii(
                    div()
                        .id(ElementId::Name(SharedString::from(format!("tfold-{idx_tag}"))))
                        .w_full()
                        .min_h(px(48.0))
                        .pl(px(24.0))
                        .pr(px(16.0))
                        .py(px(10.0))
                        .bg(bg),
                    idx,
                    total,
                    M3Shape::LG_INC,
                    M3Shape::XS,
                )
                .flex()
                .items_center()
                .gap(px(16.0))
                .text_size(px(14.0))
                .text_color(t.text_3)
                .cursor_pointer()
                .hover(move |s| s.bg(hover))
                .active(move |s| s.bg(press))
                .on_click(cx.listener(move |app, _, _, cx| {
                    if !app.state.tasks_done_open.remove(&done_name) {
                        app.state.tasks_done_open.insert(done_name.clone());
                    }
                    app.state.open_done_projects.remove(&done_name);
                    cx.notify();
                }))
                .child(icon(Icon::Check, 18.0, t.ok))
                .child(label);
                if !reduced {
                    fold = fold.transitions(|tr| tr.bg(effects_fast()).rounded(spatial_fast()));
                }
                grp = grp.child(fold);
            }
            BoardRowItem::Task { item, kind, parts, run, key_prefix } => {
                grp = grp.child(render_task_row(app, item, kind, parts, &key_prefix, idx, total, true, run, "", cx));
            }
        }
    }
    grp
}

fn render_all_tasks(app: &SeimeiApp, data: &Value, cx: &mut Context<SeimeiApp>) -> Div {
    let t = &app.theme;
    let now = now_secs();
    let paused_projects = paused_project_set(data);
    let active = active_tasks(data);
    let next_ids: HashSet<&str> = next_per_owner(&active).into_iter().filter_map(|x| x["id"].as_str()).collect();

    let (active_buckets, held_buckets, gone_names) = build_project_buckets(data);
    let mut col = div().w_full().mt(px(12.0)).flex().flex_col();

    let active_rows = flatten_board_rows(app, active_buckets, &next_ids, &paused_projects, now, "act");
    if !active_rows.is_empty() {
        col = col.child(render_board_group(app, active_rows, cx));
    }

    if !held_buckets.is_empty() {
        let held_count = held_buckets.len();
        let held_names = held_buckets.iter().map(|b| b.name.as_str()).collect::<Vec<_>>().join(", ");
        let paused_open = app.state.tasks_paused_open;
        let title = if held_count == 1 { "1 paused project".into() } else { format!("{held_count} paused projects") };
        let bg = t.container;
        let hover = state_layer_hover(t.text, bg);
        let press = state_layer_press(t.text, bg);

        let toggle = div()
            .id("tasks-paused-toggle")
            .w_full()
            .mt(px(16.0))
            .min_h(px(64.0))
            .px(px(16.0))
            .py(px(12.0))
            .rounded_tl(px(M3Shape::LG_INC))
            .rounded_tr(px(M3Shape::LG_INC))
            .rounded_bl(px(if paused_open { M3Shape::XS } else { M3Shape::LG_INC }))
            .rounded_br(px(if paused_open { M3Shape::XS } else { M3Shape::LG_INC }))
            .bg(bg)
            .flex()
            .items_center()
            .gap(px(12.0))
            .cursor_pointer()
            .hover(move |s| s.bg(hover))
            .active(move |s| s.bg(press))
            .on_click(cx.listener(|app, _, _, cx| {
                app.state.tasks_paused_open = !app.state.tasks_paused_open;
                cx.notify();
            }))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(2.0))
                    .child(
                        M3Type::TITLE_MD
                            .apply(div().font_weight(FontWeight::SEMIBOLD).text_color(t.text_2))
                            .child(title),
                    )
                    .child(M3Type::BODY_MD.apply(div().text_color(t.text_3).truncate()).child(held_names)),
            )
            .child(icon(if paused_open { Icon::ChevronUp } else { Icon::ChevronDown }, 20.0, t.text_3));

        col = col.child(toggle);
        if paused_open {
            let held_rows = flatten_board_rows(app, held_buckets, &next_ids, &paused_projects, now, "held");
            col = col.child(div().w_full().mt(px(2.0)).child(render_board_group(app, held_rows, cx)));
        }
    }

    let live_done_count = collect_tasks(data).iter().filter(|x| x["state"].as_str() == Some("done")).count() as u64;
    let done_count = data["archived"].as_u64().unwrap_or(0) + live_done_count;
    if done_count > 0 {
        let subtitle = if !gone_names.is_empty() {
            format!("{}: all done", gone_names.join(", "))
        } else {
            format!("{done_count} done")
        };
        let bg = t.container;
        let hover = state_layer_hover(t.text, bg);
        let press = state_layer_press(t.text, bg);
        col = col.child(
            div()
                .id("tasks-archived-entry")
                .w_full()
                .mt(px(16.0))
                .min_h(px(64.0))
                .px(px(16.0))
                .py(px(12.0))
                .rounded(px(M3Shape::LG_INC))
                .bg(bg)
                .flex()
                .items_center()
                .gap(px(14.0))
                .cursor_pointer()
                .hover(move |s| s.bg(hover))
                .active(move |s| s.bg(press))
                .on_click(cx.listener(|app, _, _, cx| app.open_tasks_archive(cx)))
                .child(icon_tile_round(Icon::Archive, 20.0, 40.0, t.container_high, t.text_2))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .gap(px(2.0))
                        .child(M3Type::TITLE_MD.apply(div().text_color(t.text)).child("Archived"))
                        .child(M3Type::BODY_MD.apply(div().text_color(t.text_3).truncate()).child(subtitle)),
                )
                .child(icon(Icon::ChevronRight, 20.0, t.text_3)),
        );
    }

    col
}

fn render_tasks_archive(app: &SeimeiApp, cx: &mut Context<SeimeiApp>) -> Div {
    let t = &app.theme;
    let now = now_secs();
    let all_items = merge_archive_tasks(app.state.tasks.as_ref(), app.state.tasks_archive.as_ref());
    let query_raw = app.state.tasks_archive_query.trim();
    let query_lower = query_raw.to_lowercase();
    let hits: Vec<&Value> = all_items.iter().copied().filter(|item| archive_matches(item, &query_lower)).collect();

    let count_text = if query_raw.is_empty() {
        all_items.len().to_string()
    } else {
        format!("{} of {}", hits.len(), all_items.len())
    };

    let back_base_bg = t.text.with_alpha(0.0);
    let back_hover = state_layer_hover(t.text, back_base_bg);
    let header = div()
        .w_full()
        .min_h(px(48.0))
        .flex()
        .items_center()
        .gap(px(8.0))
        .child(
            div()
                .id("tarch-back")
                .size(px(40.0))
                .rounded_full()
                .bg(back_base_bg)
                .flex()
                .items_center()
                .justify_center()
                .cursor_pointer()
                .hover(move |s| s.bg(back_hover))
                .on_click(cx.listener(|app, _, _, cx| app.close_tasks_archive(cx)))
                .child(icon(Icon::Back, 20.0, t.text)),
        )
        .child(
            div()
                .flex_1()
                .flex()
                .items_baseline()
                .gap(px(8.0))
                .child(
                    M3Type::TITLE_MD
                        .apply(div().font_weight(FontWeight::SEMIBOLD).text_color(t.text))
                        .child("Archived"),
                )
                .child(M3Type::BODY_SM.apply(div().font(tabular_font()).text_color(t.text_3)).child(count_text)),
        );

    let mut search_bar = div()
        .w_full()
        .mt(px(8.0))
        .min_h(px(44.0))
        .px(px(14.0))
        .rounded_full()
        .bg(t.container)
        .flex()
        .items_center()
        .gap(px(10.0))
        .child(icon(Icon::Search, 18.0, t.text_3))
        .child(div().flex_1().min_w_0().child(app.tasks_archive_input.clone()));

    if !query_raw.is_empty() {
        search_bar = search_bar.child(
            div()
                .id("tarch-clear")
                .size(px(28.0))
                .rounded_full()
                .flex()
                .items_center()
                .justify_center()
                .cursor_pointer()
                .on_click(cx.listener(|app, _, _, cx| {
                    app.state.tasks_archive_query.clear();
                    app.tasks_archive_input.update(cx, |i, cx| i.set_value(String::new(), cx));
                    cx.notify();
                }))
                .child(icon(Icon::Close, 16.0, t.text_3)),
        );
    }

    let mut col = div().w_full().flex().flex_col().child(header).child(search_bar);

    if app.state.tasks_archive_loading && hits.is_empty() {
        return col.child(
            div()
                .w_full()
                .py(px(48.0))
                .flex()
                .justify_center()
                .child(M3Type::BODY_MD.apply(div().text_color(t.text_3)).child("Loading archive...")),
        );
    }

    if hits.is_empty() {
        let msg =
            if query_raw.is_empty() { "Nothing done yet. Done items move here a day after." } else { "No matches" };
        return col.child(
            div()
                .w_full()
                .py(px(48.0))
                .flex()
                .justify_center()
                .child(M3Type::BODY_MD.apply(div().text_color(t.text_3)).child(msg)),
        );
    }

    let mut groups: Vec<(String, Vec<&Value>)> = Vec::new();
    for item in hits {
        let ts = item["done_at"].as_f64().or_else(|| item["updated"].as_f64()).unwrap_or(0.0);
        let d = day_label(ts, now);
        if let Some((last_day, rows)) = groups.last_mut()
            && last_day == &d
        {
            rows.push(item);
        } else {
            groups.push((d, vec![item]));
        }
    }

    for (gi, (day, rows)) in groups.into_iter().enumerate() {
        col =
            col.child(div().mt(px(20.0)).mb(px(8.0)).px(px(16.0)).child(
                M3Type::TITLE_SM.apply(div().font_weight(FontWeight::SEMIBOLD).text_color(t.text_2)).child(day),
            ));
        let n = rows.len();
        let mut grp = div().w_full().flex().flex_col().gap(px(2.0));
        let prefix = format!("arch-{gi}");
        for (i, item) in rows.iter().enumerate() {
            let proj = item["project"].as_str().unwrap_or("");
            let owner = item["owner"].as_str().unwrap_or("");
            let mut parts = Vec::new();
            if !proj.is_empty() {
                parts.push(SubPart::Plain(proj.to_string()));
            }
            if !owner.is_empty() && owner != "you" && owner != proj {
                parts.push(SubPart::Plain(owner.to_string()));
            }
            grp =
                grp.child(render_task_row(app, item, TaskKind::Done, parts, &prefix, i, n, true, false, query_raw, cx));
        }
        col = col.child(grp);
    }

    col
}

fn render_needs_row(
    app: &SeimeiApp,
    item: &Value,
    kind: TaskKind,
    parts: Vec<SubPart>,
    idx: usize,
    total: usize,
    cx: &mut Context<SeimeiApp>,
) -> gpui::Stateful<Div> {
    let t = &app.theme;
    let id = item["id"].as_str().unwrap_or("").to_string();
    let title = item["title"].as_str().unwrap_or("Task").to_string();
    let owner = item["owner"].as_str().unwrap_or("");
    let state = item["state"].as_str().unwrap_or("open");
    let nav_target = task_nav_target(item);

    let leading: AnyElement = if kind == TaskKind::You {
        render_user_tick_button(id.clone(), "need", idx, state == "done", t, cx).into_any_element()
    } else {
        let ic = if kind == TaskKind::Review { Icon::Review } else { Icon::Question };
        shaped_badge(
            shape_of(owner),
            40.0,
            t.warn,
            t.on_warn,
            Some((ic, 20.0)),
            false,
            phase_ms(owner),
            app.freeze_motion,
        )
        .into_any_element()
    };

    let swipe_dx =
        if kind == TaskKind::You && state != "done" && app.state.tasks_swipe_tid.as_deref() == Some(id.as_str()) {
            app.state.tasks_swipe_dx
        } else {
            0.0
        };
    let swiping_this = swipe_dx > 0.0;
    let armed = swipe_dx >= SWIPE_ARM_PX;

    let inner = apply_group_radii(
        div().w_full().min_h(px(64.0)).px(px(16.0)).py(px(12.0)).ml(px(swipe_dx)).bg(t.warn_container),
        idx,
        total,
        M3Shape::XL,
        M3Shape::SM,
    )
    .flex()
    .items_center()
    .gap(px(16.0))
    .child(leading)
    .child(
        div()
            .flex_1()
            .min_w_0()
            .flex()
            .flex_col()
            .gap(px(2.0))
            .child(M3Type::TITLE_MD_EMPH.apply(div().text_color(t.on_warn_container).line_clamp(2)).child(title))
            .child(render_sub_parts(&parts, Some(item), false, t.on_warn_container.with_alpha(0.85), true, t)),
    );

    let mut row = apply_stateful_group_radii(
        div()
            .id(ElementId::Name(SharedString::from(format!("tneed-{id}-{idx}"))))
            .relative()
            .w_full()
            .overflow_hidden()
            .bg(if swiping_this { t.ok_container } else { t.warn_container }),
        idx,
        total,
        M3Shape::XL,
        M3Shape::SM,
    )
    .focus_visible(|s| focus_ring_style(s, t))
    .when(swiping_this, |el| {
        el.child(
            div()
                .absolute()
                .left(px(20.0))
                .top_0()
                .bottom_0()
                .flex()
                .items_center()
                .text_size(px(14.0))
                .font_weight(FontWeight::BOLD)
                .text_color(t.on_ok_container.with_alpha(if armed { 1.0 } else { 0.55 }))
                .child("Done"),
        )
    })
    .child(inner);

    if kind == TaskKind::You && state != "done" && !id.is_empty() {
        row = attach_swipe_to_tick(row, id, cx);
    }

    attach_row_activation(row, nav_target, cx)
}

fn render_running_row(
    app: &SeimeiApp,
    item: &Value,
    idx: usize,
    total: usize,
    cx: &mut Context<SeimeiApp>,
) -> gpui::Stateful<Div> {
    let t = &app.theme;
    let id = item["id"].as_str().unwrap_or("");
    let title = item["title"].as_str().unwrap_or("Task").to_string();
    let step_info = task_steps(item);
    let mut parts = meta_parts(item, true);
    let (frac, prog_label) = if let Some((done, of, cur)) = step_info {
        if !cur.is_empty() {
            parts.push(SubPart::Plain(cur));
        }
        let f = if of > 0 { Some(done as f32 / of as f32) } else { None };
        let lbl = if of > 0 { format!("{done} of {of}") } else { String::new() };
        (f, lbl)
    } else {
        (None, String::new())
    };
    let nav_target = task_nav_target(item);

    let bg = t.container;
    let hover = state_layer_hover(t.text, bg);
    let reduced = is_reduced_motion();
    let mut row = apply_stateful_group_radii(
        div()
            .id(ElementId::Name(SharedString::from(format!("trun-{id}-{idx}"))))
            .w_full()
            .min_h(px(64.0))
            .px(px(16.0))
            .py(px(12.0))
            .bg(bg),
        idx,
        total,
        M3Shape::LG_INC,
        M3Shape::XS,
    )
    .flex()
    .flex_col()
    .gap(px(2.0))
    .focus_visible(|s| focus_ring_style(s, t))
    .when(nav_target.is_some(), |el| el.hover(move |s| s.bg(hover)))
    .child(M3Type::TITLE_MD.apply(div().text_color(t.text).truncate()).child(title))
    .when(!parts.is_empty(), |el| el.child(render_sub_parts(&parts, Some(item), false, t.text_3, false, t)))
    .child(render_progress_bar(frac, &prog_label, app.freeze_motion, t));
    if !reduced {
        row = row.transitions(|tr| tr.bg(effects_fast()).rounded(spatial_fast()));
    }

    attach_row_activation(row, nav_target, cx)
}

fn render_progress_bar(frac: Option<f32>, prog_label: &str, freeze_motion: bool, t: &SeimeiTheme) -> Div {
    div()
        .mt(px(8.0))
        .w_full()
        .flex()
        .items_center()
        .gap(px(12.0))
        .child(div().flex_1().child(wavy_progress(frac, t.primary, t.container_highest, freeze_motion)))
        .when(!prog_label.is_empty(), |el| {
            el.child(
                M3Type::BODY_SM
                    .apply(div().flex_none().font(tabular_font()).text_color(t.text_3))
                    .child(prog_label.to_string()),
            )
        })
}

#[allow(clippy::too_many_arguments)]
fn render_task_row(
    app: &SeimeiApp,
    item: &Value,
    kind: TaskKind,
    parts: Vec<SubPart>,
    key_prefix: &str,
    idx: usize,
    total: usize,
    in_project: bool,
    show_bar: bool,
    highlight_query: &str,
    cx: &mut Context<SeimeiApp>,
) -> gpui::Stateful<Div> {
    let t = &app.theme;
    let id = item["id"].as_str().unwrap_or("").to_string();
    let title = item["title"].as_str().unwrap_or("Task").to_string();
    let owner = item["owner"].as_str().unwrap_or("");
    let state = item["state"].as_str().unwrap_or("open");
    let done = state == "done" || kind == TaskKind::Done;
    let nav_target = task_nav_target(item);
    let is_ask_in = in_project && kind == TaskKind::Ask;

    let base_bg = if is_ask_in {
        t.warn_container
    } else if in_project {
        t.container_high
    } else {
        t.container
    };
    let title_fg = if is_ask_in {
        t.on_warn_container
    } else if done {
        t.text_3
    } else {
        t.text
    };
    let sub_fg = if is_ask_in { t.on_warn_container.with_alpha(0.85) } else { t.text_3 };

    let leading: Option<AnyElement> = if owner == "you" {
        Some(render_user_tick_button(id.clone(), key_prefix, idx, done, t, cx).into_any_element())
    } else if in_project {
        let (ic, ic_color) = match kind {
            TaskKind::Ask => (Icon::Question, t.on_warn_container),
            TaskKind::Review => (Icon::Review, t.on_warn_container),
            TaskKind::Run => (Icon::Timer, t.primary),
            TaskKind::Done => (Icon::Check, t.ok),
            TaskKind::Open | TaskKind::You => (Icon::OpenDot, t.text_3),
        };
        Some(
            div()
                .size(px(40.0))
                .flex_none()
                .flex()
                .items_center()
                .justify_center()
                .child(icon(ic, 18.0, ic_color))
                .into_any_element(),
        )
    } else {
        None
    };

    let swipe_dx = if owner == "you" && !done && app.state.tasks_swipe_tid.as_deref() == Some(id.as_str()) {
        app.state.tasks_swipe_dx
    } else {
        0.0
    };
    let swiping_this = swipe_dx > 0.0;
    let armed = swipe_dx >= SWIPE_ARM_PX;

    let mut tx_col =
        div().flex_1().min_w_0().flex().flex_col().justify_center().gap(px(2.0)).child(
            M3Type::TITLE_MD.apply(div().text_color(title_fg)).child(render_marked_text(title, highlight_query, t)),
        );

    if !parts.is_empty() || (in_project && id.starts_with('#')) {
        tx_col = tx_col.child(render_sub_parts(&parts, Some(item), in_project, sub_fg, false, t));
    }
    if show_bar {
        let step_info = task_steps(item);
        let (frac, prog_label) = match step_info {
            Some((d, of, _)) if of > 0 => (Some(d as f32 / of as f32), format!("{d} of {of}")),
            _ => (None, String::new()),
        };
        tx_col = tx_col.child(render_progress_bar(frac, &prog_label, app.freeze_motion, t));
    }

    let hover = state_layer_hover(title_fg, base_bg);
    let reduced = is_reduced_motion();
    let mut inner = apply_stateful_group_radii(
        div()
            .id(ElementId::Name(SharedString::from(format!("trow-in-{key_prefix}-{id}-{idx}"))))
            .w_full()
            .min_h(px(if in_project { 56.0 } else { 64.0 }))
            .px(px(16.0))
            .py(px(10.0))
            .ml(px(swipe_dx))
            .bg(base_bg),
        idx,
        total,
        M3Shape::LG_INC,
        M3Shape::XS,
    )
    .when(nav_target.is_some() && !swiping_this, |el| el.hover(move |s| s.bg(hover)))
    .flex()
    .items_center()
    .gap(px(12.0))
    .children(leading)
    .child(tx_col);
    if !reduced && !swiping_this {
        inner = inner.transitions(|tr| tr.rounded(spatial_fast()).bg(effects_fast()));
    }

    let mut row = apply_stateful_group_radii(
        div()
            .id(ElementId::Name(SharedString::from(format!("trow-{key_prefix}-{id}-{idx}"))))
            .relative()
            .w_full()
            .overflow_hidden()
            .bg(if swiping_this { t.ok_container } else { base_bg }),
        idx,
        total,
        M3Shape::LG_INC,
        M3Shape::XS,
    )
    .focus_visible(|s| focus_ring_style(s, t))
    .when(swiping_this, |el| {
        el.child(
            div()
                .absolute()
                .left(px(20.0))
                .top_0()
                .bottom_0()
                .flex()
                .items_center()
                .text_size(px(14.0))
                .font_weight(FontWeight::BOLD)
                .text_color(t.on_ok_container.with_alpha(if armed { 1.0 } else { 0.55 }))
                .child("Done"),
        )
    })
    .child(inner);

    if owner == "you" && !done && !id.is_empty() {
        row = attach_swipe_to_tick(row, id, cx);
    }

    attach_row_activation(row, nav_target, cx)
}

fn attach_swipe_to_tick(row: gpui::Stateful<Div>, tid: String, cx: &mut Context<SeimeiApp>) -> gpui::Stateful<Div> {
    let tid_down = tid.clone();
    let tid_move = tid.clone();
    let tid_up = tid;

    row.on_mouse_down(MouseButton::Left, move |ev, _, _| {
        let sx: f32 = ev.position.x.into();
        let sy: f32 = ev.position.y.into();
        SWIPE_DRAG.with(|cell| {
            *cell.borrow_mut() = Some(SwipeDrag { tid: tid_down.clone(), start_x: sx, start_y: sy, locked: false });
        });
    })
    .on_mouse_move(cx.listener(move |app, ev: &MouseMoveEvent, _, cx| {
        if ev.pressed_button != Some(MouseButton::Left) {
            if app.state.tasks_swipe_tid.as_deref() == Some(tid_move.as_str()) {
                SWIPE_DRAG.with(|cell| {
                    *cell.borrow_mut() = None;
                });
                app.state.tasks_swipe_tid = None;
                app.state.tasks_swipe_dx = 0.0;
                cx.notify();
            }
            return;
        }
        let px_x: f32 = ev.position.x.into();
        let px_y: f32 = ev.position.y.into();
        let mut next_dx: Option<f32> = None;
        SWIPE_DRAG.with(|cell| {
            let mut slot = cell.borrow_mut();
            let Some(drag) = slot.as_mut() else { return };
            if drag.tid != tid_move {
                return;
            }
            let mx = px_x - drag.start_x;
            let my = px_y - drag.start_y;
            if !drag.locked {
                if my.abs() > 8.0 && my.abs() >= mx.abs() {
                    *slot = None;
                    return;
                }
                if mx < SWIPE_LOCK_PX {
                    return;
                }
                drag.locked = true;
            }
            next_dx = Some(mx.clamp(0.0, SWIPE_MAX_PX));
        });
        if let Some(dx) = next_dx
            && (app.state.tasks_swipe_tid.as_deref() != Some(tid_move.as_str())
                || (dx - app.state.tasks_swipe_dx).abs() >= 1.5)
        {
            app.state.tasks_swipe_tid = Some(tid_move.clone());
            app.state.tasks_swipe_dx = dx;
            cx.notify();
        }
    }))
    .on_mouse_up(
        MouseButton::Left,
        cx.listener(move |app, _ev: &MouseUpEvent, _, cx| {
            let ended_locked = SWIPE_DRAG.with(|cell| {
                let mut slot = cell.borrow_mut();
                if slot.as_ref().is_some_and(|d| d.tid == tid_up) {
                    slot.take().is_some_and(|d| d.locked)
                } else {
                    false
                }
            });
            if ended_locked {
                let armed = app.state.tasks_swipe_tid.as_deref() == Some(tid_up.as_str())
                    && app.state.tasks_swipe_dx >= SWIPE_ARM_PX;
                app.state.tasks_swipe_tid = None;
                app.state.tasks_swipe_dx = 0.0;
                LAST_SWIPE_END_MS.with(|c| *c.borrow_mut() = seimei_client::format::now_ms());
                if armed {
                    app.tick_task_with_undo(tid_up.clone(), true, true, cx);
                } else {
                    cx.notify();
                }
            }
        }),
    )
}

fn attach_row_activation(
    mut row: gpui::Stateful<Div>,
    nav_target: Option<TaskNavTarget>,
    cx: &mut Context<SeimeiApp>,
) -> gpui::Stateful<Div> {
    if let Some(target) = nav_target {
        let target_key = target.clone();
        row = row
            .cursor_pointer()
            .on_click(cx.listener(move |app, _, _, cx| {
                let recent_swipe =
                    LAST_SWIPE_END_MS.with(|c| seimei_client::format::now_ms().saturating_sub(*c.borrow()) < 400);
                if recent_swipe {
                    return;
                }
                open_task_target(app, &target, cx);
            }))
            .on_key_down(cx.listener(move |app, ev: &KeyDownEvent, _, cx| {
                if is_activate_key(ev) {
                    cx.stop_propagation();
                    open_task_target(app, &target_key, cx);
                }
            }));
    }
    row
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn task_nav_target_links_worker() {
        let linked = json!({ "worker": "w1", "state": "running" });
        assert_eq!(task_nav_target(&linked), Some(TaskNavTarget::Worker("w1".into())));

        let done_worker = json!({ "worker": "w1", "state": "done" });
        assert_eq!(task_nav_target(&done_worker), Some(TaskNavTarget::Worker("w1".into())));

        let unlinked = json!({ "owner": "you", "state": "open" });
        assert_eq!(task_nav_target(&unlinked), None);
    }

    #[test]
    fn stale_detection_matches_web() {
        let paused = HashSet::from(["held"]);
        let now = 1_700_500_000.0;
        let stale_item = json!({ "project": "held", "state": "open", "updated": now - 4.0 * 86_400.0 });
        assert_eq!(stale_days(&stale_item, &paused, now), 4);
        let fresh_item = json!({ "project": "held", "state": "open", "updated": now - 2.0 * 86_400.0 });
        assert_eq!(stale_days(&fresh_item, &paused, now), 0);
    }

    #[test]
    fn project_partitioning_ranking_and_archive_merge_match_web() {
        let board = json!({
            "projects": [
                { "name": "quiet", "paused": false },
                { "name": "urgent", "paused": false },
                { "name": "held", "paused": true },
                { "name": "finished", "paused": false }
            ],
            "tasks": [
                { "id": "#1", "project": "quiet", "owner": "w1", "state": "open", "pos": 1 },
                { "id": "#2", "project": "urgent", "owner": "w2", "state": "asks", "pos": 1 },
                { "id": "#3", "project": "held", "owner": "w3", "state": "open", "pos": 1 },
                { "id": "#4", "project": "finished", "owner": "you", "state": "done", "done_at": 200.0 }
            ],
            "archived": 1
        });
        let (active, held, gone) = build_project_buckets(&board);
        assert_eq!(active.iter().map(|b| b.name.as_str()).collect::<Vec<_>>(), vec!["urgent", "quiet"]);
        assert_eq!(held.iter().map(|b| b.name.as_str()).collect::<Vec<_>>(), vec!["held"]);
        assert_eq!(gone, vec!["finished"]);

        let archive = json!({
            "tasks": [
                { "id": "#4", "project": "finished", "owner": "you", "state": "done", "done_at": 200.0 },
                { "id": "#5", "project": "old", "owner": "w1", "state": "done", "done_at": 100.0 }
            ]
        });
        let merged = merge_archive_tasks(Some(&board), Some(&archive));
        assert_eq!(merged.len(), 2);
        assert_eq!(merged[0]["id"], "#4");
        assert_eq!(merged[1]["id"], "#5");
        assert_eq!(match_highlight_ranges("Fix Cache Bug", "cache"), vec![4..9]);
    }
}
