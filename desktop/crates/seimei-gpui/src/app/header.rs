//! Top app bar (64px) and Chat/Trajectory/Tasks underline tab bar (48px) matching web/index.html & web/style.css.

use gpui::{
    Context, Div, FontWeight, InteractiveElement, ParentElement, Pixels, Size, StatefulInteractiveElement, Styled, div,
    px,
};
use seimei_client::format::clock_local;

use crate::app::SeimeiApp;
use crate::assets::Icon;
use crate::components::widgets::{count_badge, focus_ring_style, icon_btn_titled};
use crate::motion::{effects_fast, effects_standard, is_reduced_motion};
use crate::state::{ChatLane, Tab, UiState};
use crate::theme::{AlphaExt, M3Type, SeimeiTheme, state_layer_hover, state_layer_press, tabular_font};

/// Viewport width at which outer 24px content margins engage (`@media (min-width: 900px)`).
pub const WIDE_MARGINS_BREAKPOINT_PX: f32 = 900.0;

/// Viewport width at which the permanent 280px navigation rail engages (`@media (min-width: 1080px)`).
pub const RAIL_BREAKPOINT_PX: f32 = 1080.0;

/// Maximum viewport height for compact landscape header layout (`@media (orientation: landscape) and (max-height: 520px)`).
pub const SHORT_LANDSCAPE_MAX_H_PX: f32 = 520.0;

/// Returns true when outer 24px horizontal margins should apply (`width >= 900px`).
pub fn has_wide_margins(viewport_width: f32) -> bool {
    viewport_width >= WIDE_MARGINS_BREAKPOINT_PX
}

/// Returns true when compact short-landscape header geometry applies.
pub fn is_short_landscape(viewport: Size<Pixels>) -> bool {
    let w: f32 = viewport.width.into();
    let h: f32 = viewport.height.into();
    w > h && h <= SHORT_LANDSCAPE_MAX_H_PX
}

/// Computes `state.scrolled` (`body.lifted`) from the active screen scroll state
pub fn compute_scrolled(tab: Tab, lane: ChatLane, chat_near_bottom: bool, page_scroll_top_px: f32) -> bool {
    if tab == Tab::Chat && lane != ChatLane::Tasks { !chat_near_bottom } else { page_scroll_top_px > 1.0 }
}

/// Counts unsettled approval cards in main Chat (`web/app.js:216` `waitingApprovals().length`).
pub fn waiting_chat_approvals_count(state: &UiState) -> u32 {
    let now = seimei_client::format::now_secs();
    state
        .events
        .iter()
        .filter(|ev| {
            if ev.kind != "approval" || ev.is_trajectory() {
                return false;
            }
            let aid = ev.str_field("aid").unwrap_or("");
            if !aid.is_empty() && state.approval_outcomes.contains_key(aid) {
                return false;
            }
            if ev.str_field("status").is_some()
                || ev.str_field("decision").is_some()
                || ev.str_field("outcome").is_some()
            {
                return false;
            }
            let expires = ev.f64_field("expires").unwrap_or(0.0);
            !(expires > 0.0 && expires <= now)
        })
        .count() as u32
}

/// Counts Chat news (`unread + waitingApprovals`) when Chat is out of view (`web/app.js:216`).
pub fn seimei_news_count(state: &UiState) -> u32 {
    let chat_in_view = state.tab == Tab::Chat && state.detail.is_none();
    if chat_in_view { 0 } else { state.unread.saturating_add(waiting_chat_approvals_count(state)) }
}

/// Counts asking agents across workers and sessions ONLY (excluding side threads, matching `web/agents.js:158-167`).
pub fn asking_agents_count_strict(state: &UiState) -> u32 {
    let w = state.workers.iter().filter(|w| !w.archived && w.state == "asking").count();
    let s =
        state.sessions.iter().filter(|s| !s.archived && (s.state.starts_with("waiting") || s.ask.is_some())).count();
    (w + s) as u32
}

/// Computes the `#drawer-badge` count and amber attention flag matching `web/app.js:238-245`.
pub fn drawer_news_badge(state: &UiState) -> (u32, bool) {
    let asks = asking_agents_count_strict(state);
    let thread_unread: u32 = state.threads.iter().filter(|t| !t.archived).map(|t| t.unread).sum();
    let chat_news = if state.tab != Tab::Chat { seimei_news_count(state) } else { 0 };
    (asks.saturating_add(thread_unread).saturating_add(chat_news), asks > 0)
}

/// Renders the Chat news badge positioned on `#spage` Back button (`left: 28px; top: 6px`) when Chat has news
pub fn spage_back_badge(state: &UiState, theme: &SeimeiTheme) -> Option<Div> {
    let count = seimei_news_count(state);
    if count == 0 {
        return None;
    }
    Some(div().absolute().left(px(28.0)).top(px(6.0)).child(count_badge(count, false, theme)))
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum HeaderStatus {
    Hidden,
    Connecting,
    SessionStarting,
    OfflineSince(String),
}

/// Computes the exact main header status state machine matching `web/chat.js:2890-2895` and `web/app.js:222-235`.
pub fn resolve_header_status(state: &UiState) -> HeaderStatus {
    if state.tab == Tab::Chat {
        if !state.online {
            if state.away_since_ms.is_some() { HeaderStatus::Hidden } else { HeaderStatus::Connecting }
        } else if !state.session.connected {
            HeaderStatus::SessionStarting
        } else {
            HeaderStatus::Hidden
        }
    } else if !state.online
        && let Some(ms) = state.away_since_ms
    {
        HeaderStatus::OfflineSince(format!("Offline since {}", clock_local(ms as f64 / 1000.0)))
    } else {
        HeaderStatus::Hidden
    }
}

/// Responsive header supporting decoupled 900px margins, 1080px rail, and short-landscape compaction
pub fn render_header_responsive(app: &SeimeiApp, viewport: Size<Pixels>, cx: &mut Context<SeimeiApp>) -> Div {
    let width: f32 = viewport.width.into();
    let is_rail = width >= RAIL_BREAKPOINT_PX;
    let wide_margins = has_wide_margins(width);
    let compact_landscape = is_short_landscape(viewport);
    let t = &app.theme;
    let lifted = app.state.scrolled;
    let bg = if lifted { t.container } else { t.surface };
    let title = app.state.tab.title(&app.state.brand);
    let status = resolve_header_status(&app.state);
    let reduced = is_reduced_motion();
    let on_call = app.state.voice_call.as_ref().is_some_and(|v| v.active);

    let mut inner = div().w_full().max_w(px(752.0)).mx_auto().flex().items_center().gap(px(4.0));

    if !is_rail {
        let (news_count, news_attn) = drawer_news_badge(&app.state);
        let menu_tip = if news_count > 0 { format!("Open menu, {news_count} new") } else { "Open menu".to_string() };
        let mut menu =
            div().relative().child(icon_btn_titled("drawer-btn", Icon::Menu, 24.0, t.text, menu_tip, t).on_click(
                cx.listener(|app, _, _, cx| {
                    app.state.drawer_open = true;
                    crate::app::drawer::maybe_refresh_watches_throttled(app, cx);
                    cx.notify();
                }),
            ));
        if news_count > 0 {
            // 2px cutout border matching the header background (web/style.css `#drawer-badge`).
            menu = menu.child(
                div()
                    .absolute()
                    .top(px(2.0))
                    .right(px(0.0))
                    .rounded_full()
                    .border_2()
                    .border_color(bg)
                    .child(count_badge(news_count, news_attn, t)),
            );
        }
        inner = inner.child(menu);
    }

    let title_el = if compact_landscape {
        M3Type::TITLE_LG
            .apply(div().text_color(t.text).truncate())
            .text_size(px(18.0))
            .line_height(px(24.0))
            .child(title)
    } else {
        M3Type::TITLE_LG.apply(div().text_color(t.text).truncate()).child(title)
    };

    let mut titles = if compact_landscape {
        div().flex_1().min_w_0().pl(px(4.0)).flex().flex_row().items_baseline().gap(px(12.0)).child(title_el)
    } else {
        div().flex_1().min_w_0().pl(px(4.0)).flex().flex_col().child(title_el)
    };

    match status {
        HeaderStatus::Hidden => {}
        HeaderStatus::Connecting => {
            titles = titles.child(M3Type::LABEL_MD.apply(div().text_color(t.text_3)).child("Connecting\u{2026}"));
        }
        HeaderStatus::SessionStarting => {
            titles = titles.child(M3Type::LABEL_MD.apply(div().text_color(t.warn)).child("Session starting\u{2026}"));
        }
        HeaderStatus::OfflineSince(label) => {
            titles = titles.child(M3Type::LABEL_MD.apply(div().font(tabular_font()).text_color(t.text_3)).child(label));
        }
    }

    inner = inner.child(titles);

    if app.state.tab == Tab::Chat && app.state.voice_enabled && !on_call {
        inner = inner.child(icon_btn_titled("hdr-voice", Icon::Voice, 22.0, t.text, "Voice call", t).on_click(
            cx.listener(|app, _, _, cx| {
                if app.state.lane == ChatLane::Tasks {
                    app.state.lane = ChatLane::Chat;
                }
                app.open_voice_call_confirm(cx);
            }),
        ));
    }

    if matches!(app.state.tab, Tab::Chat | Tab::Threads) {
        inner =
            inner.child(icon_btn_titled("hdr-new-thread", Icon::Compose, 22.0, t.text, "New side thread", t).on_click(
                cx.listener(|app, _, _, cx| {
                    app.open_draft_thread(None, cx);
                }),
            ));
    }

    let h = if compact_landscape { 48.0 } else { 64.0 };
    let border_col =
        if lifted && app.state.tab != Tab::Chat { t.outline.with_alpha(0.28) } else { t.outline.with_alpha(0.0) };
    let mut bar = div()
        .flex_none()
        .min_h(px(h))
        .h(px(h))
        .bg(bg)
        .border_b_1()
        .border_color(border_col)
        .flex()
        .items_center()
        .child(inner);
    if wide_margins {
        bar = bar.px(px(28.0));
    } else {
        bar = bar.px(px(4.0));
    }
    if reduced { bar } else { bar.transitions(|tr| tr.bg(effects_standard()).border_color(effects_standard())) }
}

/// Responsive lane tab bar with decoupled 900px margins and short-landscape compaction
pub fn render_lane_tabs_responsive(app: &SeimeiApp, viewport: Size<Pixels>, cx: &mut Context<SeimeiApp>) -> Div {
    let width: f32 = viewport.width.into();
    let wide_margins = has_wide_margins(width);
    let compact_landscape = is_short_landscape(viewport);
    let t = &app.theme;
    let lifted = app.state.scrolled;
    let bg = if lifted { t.container } else { t.surface };
    let reduced = is_reduced_motion();
    let tab_h = if compact_landscape { 34.0 } else { 48.0 };

    let tabs = [
        ("lt-chat", "Chat", ChatLane::Chat),
        ("lt-traj", "Trajectory", ChatLane::Trajectory),
        ("lt-tasks", "Tasks", ChatLane::Tasks),
    ];

    let mut inner = div().w_full().max_w(px(752.0)).mx_auto().flex().items_center().gap(px(4.0));
    for (id, label, lane) in tabs {
        let on = app.state.lane == lane;
        let fg = if on { t.text } else { t.text_3 };
        let base_bg = fg.with_alpha(0.0);
        let hover = state_layer_hover(fg, gpui::transparent_black());
        let press = state_layer_press(fg, gpui::transparent_black());
        let mut btn = M3Type::LABEL_LG
            .apply(
                div()
                    .id(id)
                    .relative()
                    .h(px(tab_h))
                    .px(px(12.0))
                    .rounded(px(12.0))
                    .bg(base_bg)
                    .text_color(fg)
                    .flex()
                    .items_center()
                    .cursor_pointer()
                    .focus_visible(|s| focus_ring_style(s, t))
                    .hover(move |s| s.bg(hover))
                    .active(move |s| s.bg(press))
                    .on_click(cx.listener(move |app, _, _, cx| app.set_lane(lane, cx))),
            )
            .font_weight(FontWeight::MEDIUM)
            .child(label);
        if !reduced {
            btn = btn.transitions(|tr| tr.bg(effects_fast()).text_color(effects_standard()));
        }
        if on {
            btn = btn.child(
                div().absolute().left(px(12.0)).right(px(12.0)).bottom_0().h(px(3.0)).rounded_t(px(3.0)).bg(t.primary),
            );
        }
        inner = inner.child(btn);
    }

    let border_col = if lifted { t.outline.with_alpha(0.28) } else { t.outline.with_alpha(0.0) };
    let mut nav =
        div().flex_none().pb(px(4.0)).bg(bg).border_b_1().border_color(border_col).flex().items_center().child(inner);
    if wide_margins {
        nav = nav.px(px(40.0));
    } else {
        nav = nav.px(px(16.0));
    }
    if reduced { nav } else { nav.transitions(|tr| tr.bg(effects_standard()).border_color(effects_standard())) }
}

#[cfg(test)]
mod tests {
    use super::*;
    use seimei_client::models::{EventRecord, ThreadInfo, UserSessionInfo, WorkerInfo};
    use serde_json::json;

    #[test]
    fn header_status_state_machine_matches_web() {
        let mut s = UiState { tab: Tab::Chat, online: false, away_since_ms: None, ..Default::default() };
        assert_eq!(resolve_header_status(&s), HeaderStatus::Connecting);

        // Chat hides "away" in the header because Chat renders the Away card instead.
        s.away_since_ms = Some(1_700_000_000_000);
        assert_eq!(resolve_header_status(&s), HeaderStatus::Hidden);

        // Non-Chat tabs show "Offline since ..." when offline with away_since_ms.
        s.tab = Tab::Agents;
        assert!(
            matches!(resolve_header_status(&s), HeaderStatus::OfflineSince(ref t) if t.starts_with("Offline since "))
        );

        // Chat shows "Session starting..." when online but session not yet connected.
        s.tab = Tab::Chat;
        s.online = true;
        s.session.connected = false;
        assert_eq!(resolve_header_status(&s), HeaderStatus::SessionStarting);

        // Connected Chat hides status.
        s.session.connected = true;
        assert_eq!(resolve_header_status(&s), HeaderStatus::Hidden);
    }

    #[test]
    fn badges_count_chat_approvals_and_exclude_threads_from_asking_agents() {
        let mut s = UiState { tab: Tab::Agents, unread: 2, ..Default::default() };
        s.events.push(EventRecord::from_value(json!({"id": 1, "type": "approval", "aid": "a1"})).unwrap());
        s.events.push(EventRecord::from_value(json!({"id": 2, "type": "approval", "aid": "a2"})).unwrap());
        s.approval_outcomes.insert("a2".into(), json!({"decision": "allow"}));
        // Only a1 is unsettled -> seimei_news_count = 2 unread + 1 waiting approval = 3.
        assert_eq!(seimei_news_count(&s), 3);

        // A side thread with a card must NOT turn asking_agents_count amber.
        s.threads.push(ThreadInfo {
            id: "t1".into(),
            name: "Side".into(),
            unread: 4,
            card: Some("ask".into()),
            ..Default::default()
        });
        assert_eq!(asking_agents_count_strict(&s), 0);
        assert_eq!(drawer_news_badge(&s), (7, false));

        // An asking worker turns the menu badge amber.
        s.workers.push(WorkerInfo { id: "w1".into(), name: "W".into(), state: "asking".into(), ..Default::default() });
        assert_eq!(asking_agents_count_strict(&s), 1);
        assert_eq!(drawer_news_badge(&s), (8, true));

        // A waiting user session also counts toward asking_agents_count_strict.
        s.sessions.push(UserSessionInfo { pid: 42, name: "S".into(), state: "waiting".into(), ..Default::default() });
        assert_eq!(asking_agents_count_strict(&s), 2);
    }

    #[test]
    fn compute_scrolled_matches_chat_and_page_rules() {
        assert!(!compute_scrolled(Tab::Chat, ChatLane::Chat, true, 0.0));
        assert!(compute_scrolled(Tab::Chat, ChatLane::Chat, false, 0.0));
        assert!(!compute_scrolled(Tab::Chat, ChatLane::Tasks, false, 0.0));
        assert!(compute_scrolled(Tab::Chat, ChatLane::Tasks, true, 12.0));
        assert!(compute_scrolled(Tab::Agents, ChatLane::Chat, true, 5.0));
    }
}
