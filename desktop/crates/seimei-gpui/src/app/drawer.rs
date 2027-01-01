//! Permanent 280px desktop navigation rail (>=1080px) and modal drawer (<1080px) matching web/drawer.js.

use std::sync::atomic::{AtomicU64, Ordering};

use gpui::prelude::*;
use gpui::{
    AnimationExt, AnyElement, Context, Div, ElementId, FocusHandle, FontWeight, KeyDownEvent, SharedString, Stateful,
    div, linear_color_stop, linear_gradient, px,
};
use seimei_client::format::{now_ms, now_secs, phase_ms, reset_clock_local, shape_of, short_elapsed, when_local};

use crate::app::SeimeiApp;
use crate::app::header::seimei_news_count;
use crate::assets::{Icon, icon};
use crate::components::widgets::{count_badge, focus_ring_style};
use crate::motion::{drawer_enter_animation, effects_fast, is_reduced_motion, scrim_fade_animation};
use crate::shapes::{circular_ring_animated, shaped_badge};
use crate::state::{ChatLane, DetailKind, Tab};
use crate::theme::{AlphaExt, M3Shape, M3Type, SeimeiTheme, state_layer_hover, state_layer_press, tabular_font};

const RECENT_THREADS: usize = 3;
const RECENT_AGENTS: usize = 4;
const RECENT_WATCHES: usize = 3;
const WATCH_REFRESH_THROTTLE_MS: u64 = 3000;

static LAST_WATCH_REFRESH_MS: AtomicU64 = AtomicU64::new(0);

/// Refreshes watches at most once every 3s when opening the drawer or entering desktop rail mode
pub fn maybe_refresh_watches_throttled(app: &mut SeimeiApp, cx: &mut Context<SeimeiApp>) {
    let now = now_ms();
    let prev = LAST_WATCH_REFRESH_MS.load(Ordering::Relaxed);
    if now.saturating_sub(prev) < WATCH_REFRESH_THROTTLE_MS {
        return;
    }
    LAST_WATCH_REFRESH_MS.store(now, Ordering::Relaxed);
    app.refresh_watches(cx);
}

/// Scrolls the currently active tab back to its rest position on re-click (, `web/app.js:90-95`).
/// Scrolls Chat/Trajectory to the bottom and non-Chat pages back to the top; resets `state.scrolled`.
pub fn scroll_active_tab_to_rest(app: &mut SeimeiApp, cx: &mut Context<SeimeiApp>) {
    if app.state.tab == Tab::Chat {
        match app.state.lane {
            ChatLane::Chat => crate::smooth_scroll::animate_to_bottom(crate::smooth_scroll::CHAT, &app.chat_scroll),
            ChatLane::Trajectory => {
                crate::smooth_scroll::animate_to_bottom(crate::smooth_scroll::TRAJ, &app.traj_scroll)
            }
            ChatLane::Tasks => crate::smooth_scroll::animate_to_top(crate::smooth_scroll::PAGE, &app.page_scroll),
        }
    } else {
        crate::smooth_scroll::animate_to_top(crate::smooth_scroll::PAGE, &app.page_scroll);
    }
    app.state.scrolled = false;
    cx.notify();
}

fn handle_nav_tab_click(app: &mut SeimeiApp, tab: Tab, cx: &mut Context<SeimeiApp>) {
    if app.state.tab == tab && app.state.detail.is_none() {
        app.state.drawer_open = false;
        scroll_active_tab_to_rest(app, cx);
    } else {
        app.navigate_tab(tab, cx);
    }
}

pub fn render_rail(app: &SeimeiApp, cx: &mut Context<SeimeiApp>) -> Div {
    let t = &app.theme;
    div()
        .w(px(280.0))
        .flex_none()
        .h_full()
        .bg(t.surface)
        .border_r_1()
        .border_color(t.container_high)
        .flex()
        .flex_col()
        .child(drawer_scroll_with_fade(app, t.surface, cx))
        .child(drawer_footer(app, cx))
}

/// Renders the compact modal drawer (<1080px) with FocusHandle keyboard trapping, exact width, and spring entrance.
pub fn render_modal_drawer_focused(
    app: &SeimeiApp,
    focus_handle: &FocusHandle,
    viewport_width: f32,
    cx: &mut Context<SeimeiApp>,
) -> Div {
    let t = &app.theme;
    let reduced = is_reduced_motion();
    let panel_w = 340.0_f32.min((viewport_width - 56.0).max(240.0));

    let panel = div()
        .relative()
        .w(px(panel_w))
        .h_full()
        .bg(t.container)
        .rounded_r(px(M3Shape::LG))
        .shadow_lg()
        .flex()
        .flex_col()
        .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .child(drawer_scroll_with_fade(app, t.container, cx))
        .child(drawer_footer(app, cx));

    let animated_panel =
        panel.with_animation("modal-drawer-enter", drawer_enter_animation(reduced), move |el, delta| {
            if reduced { el } else { el.ml(px((delta - 1.0) * panel_w)) }
        });

    let overlay = div().absolute().inset_0().occlude().track_focus(focus_handle).on_key_down(cx.listener(
        |app, ev: &KeyDownEvent, _, cx| {
            if ev.keystroke.key.as_str() == "escape" {
                cx.stop_propagation();
                app.state.drawer_open = false;
                cx.notify();
                return;
            }
            cx.stop_propagation();
        },
    ));

    let scrim = div()
        .id("drawer-scrim")
        .absolute()
        .inset_0()
        .bg(gpui::black().with_alpha(0.5))
        .on_click(cx.listener(|app, _, _, cx| {
            app.state.drawer_open = false;
            cx.notify();
        }))
        .with_animation("drawer-scrim-fade", scrim_fade_animation(reduced), move |el, delta| {
            if reduced { el } else { el.opacity(delta.clamp(0.0, 1.0)) }
        });

    overlay.child(scrim).child(animated_panel)
}

/// Wraps the scrollable drawer body with a 28px bottom fade gradient matching `.dscroll.has-more`
fn drawer_scroll_with_fade(app: &SeimeiApp, panel_bg: gpui::Hsla, cx: &mut Context<SeimeiApp>) -> Div {
    let fade =
        linear_gradient(180.0, linear_color_stop(panel_bg.with_alpha(0.0), 0.0), linear_color_stop(panel_bg, 1.0));
    div()
        .relative()
        .flex_1()
        .min_h_0()
        .flex()
        .flex_col()
        .child(drawer_scroll_body(app, cx))
        .child(div().absolute().left_0().right_0().bottom_0().h(px(28.0)).bg(fade))
}

fn drawer_item(id: impl Into<ElementId>, active: bool, t: &SeimeiTheme) -> Stateful<Div> {
    let fg = if active { t.on_primary_container } else { t.text_2 };
    let bg = if active { t.primary_container } else { fg.with_alpha(0.0) };
    let hover = state_layer_hover(fg, bg);
    let press = state_layer_press(fg, bg);
    let reduced = is_reduced_motion();
    let el = M3Type::LABEL_LG.apply(
        div()
            .id(id)
            .w_full()
            .min_h(px(52.0))
            .px(px(16.0))
            .rounded(px(26.0))
            .bg(bg)
            .text_color(fg)
            .flex()
            .items_center()
            .gap(px(12.0))
            .cursor_pointer()
            .focus_visible(|s| focus_ring_style(s, t))
            .hover(move |s| s.bg(hover))
            .active(move |s| s.bg(press)),
    );
    if reduced { el } else { el.transitions(|tr| tr.bg(effects_fast())) }
}

fn section_head(id: impl Into<ElementId>, label: &'static str, active: bool, t: &SeimeiTheme) -> Stateful<Div> {
    let fg = if active { t.on_primary_container } else { t.text_3 };
    let sl_fg = if active { fg } else { t.text };
    let bg = if active { t.primary_container } else { sl_fg.with_alpha(0.0) };
    let hover = state_layer_hover(sl_fg, bg);
    let press = state_layer_press(sl_fg, bg);
    let chev_color = if active { fg } else { fg.with_alpha(0.7) };
    let reduced = is_reduced_motion();
    let el = M3Type::LABEL_MD
        .apply(
            div()
                .id(id)
                .w_full()
                .min_h(px(48.0))
                .px(px(16.0))
                .rounded(px(24.0))
                .bg(bg)
                .text_color(fg)
                .flex()
                .items_center()
                .gap(px(4.0))
                .cursor_pointer()
                .focus_visible(|s| focus_ring_style(s, t))
                .hover(move |s| s.bg(hover))
                .active(move |s| s.bg(press)),
        )
        .font_weight(if active { FontWeight::SEMIBOLD } else { FontWeight::MEDIUM })
        .child(label)
        .child(icon(Icon::ChevronRight, 18.0, chev_color));
    if reduced { el } else { el.transitions(|tr| tr.bg(effects_fast())) }
}

fn divider(t: &SeimeiTheme) -> Div {
    div().mx(px(16.0)).my(px(6.0)).h(px(1.0)).bg(t.container_high)
}

fn trailing_meta(text: String, color: gpui::Hsla) -> Div {
    div().flex_none().font(tabular_font()).text_size(px(12.0)).line_height(px(16.0)).text_color(color).child(text)
}

fn drawer_scroll_body(app: &SeimeiApp, cx: &mut Context<SeimeiApp>) -> Stateful<Div> {
    let t = &app.theme;
    let tab = app.state.tab;
    let open = app.state.detail.as_ref().map(|d| &d.kind);
    let has_open_page = open.is_some();
    let now = now_secs();

    let drawer_handle = crate::smooth_scroll::handle_for(crate::smooth_scroll::DRAWER);
    let mut list = crate::smooth_scroll::bind(
        div()
            .id("drawer-scroll")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .px(px(12.0))
            .pt(px(12.0))
            .pb(px(24.0))
            .flex()
            .flex_col(),
        crate::smooth_scroll::DRAWER,
        &drawer_handle,
    );

    // Brand / Chat item.
    let chat_on = tab == Tab::Chat && !has_open_page;
    let chat_news = seimei_news_count(&app.state);
    let mut seimei_btn = drawer_item("nav-chat", chat_on, t)
        .child(icon(Icon::Mark, 22.0, if chat_on { t.on_primary_container } else { t.text_2 }))
        .child(div().flex_1().truncate().child(app.state.brand.clone()))
        .on_click(cx.listener(|app, _, _, cx| handle_nav_tab_click(app, Tab::Chat, cx)));
    if chat_news > 0 {
        seimei_btn = seimei_btn.child(count_badge(chat_news, false, t));
    }
    list = list.child(seimei_btn);

    // Search item.
    let search_on = tab == Tab::Search && !has_open_page;
    list = list.child(
        drawer_item("nav-search", search_on, t)
            .child(icon(Icon::Search, 22.0, if search_on { t.on_primary_container } else { t.text_3 }))
            .child(div().flex_1().truncate().child("Search"))
            .on_click(cx.listener(|app, _, _, cx| handle_nav_tab_click(app, Tab::Search, cx))),
    );

    // Side threads section (uniform neutral Icon::Thread + primary count_badge matching web/drawer.js:146-158).
    list = list.child(divider(t)).child(
        section_head("nav-threads", "Side threads", tab == Tab::Threads && !has_open_page, t).on_click(cx.listener(
            |app, _, _, cx| {
                app.state.threads_show_archived = false;
                handle_nav_tab_click(app, Tab::Threads, cx);
            },
        )),
    );
    for th in app.state.threads.iter().filter(|x| !x.archived).take(RECENT_THREADS) {
        let tid = th.id.clone();
        let active = matches!(open, Some(DetailKind::Thread(id)) if id == &th.id);
        let ic_col = if active { t.on_primary_container } else { t.text_3 };
        let mut row = drawer_item(ElementId::Name(SharedString::from(format!("nav-thread-{}", th.id))), active, t)
            .child(icon(Icon::Thread, 22.0, ic_col))
            .child(div().flex_1().min_w_0().truncate().child(th.name.clone()))
            .on_click(cx.listener(move |app, _, _, cx| app.open_thread_detail(tid.clone(), cx)));
        if th.unread > 0 {
            row = row.child(count_badge(th.unread, false, t));
        }
        list = list.child(row);
    }
    if app.state.threads_archived_count > 0 {
        list = list.child(
            drawer_item("nav-threads-arch", false, t)
                .child(icon(Icon::Archive, 22.0, t.text_3))
                .child(div().flex_1().text_color(t.text_3).child("Archived"))
                .on_click(cx.listener(|app, _, _, cx| {
                    app.state.threads_show_archived = true;
                    app.navigate_tab(Tab::Threads, cx);
                })),
        );
    }

    // Agents section (top 4 prioritized: ask -> work -> newest).
    list = list.child(divider(t)).child(
        section_head("nav-agents", "Agents", tab == Tab::Agents && !has_open_page, t)
            .on_click(cx.listener(|app, _, _, cx| handle_nav_tab_click(app, Tab::Agents, cx))),
    );
    for ag in recent_drawer_agents(app) {
        let active = match (&ag.kind, open) {
            (AgentRef::Worker(id), Some(DetailKind::Worker(oid))) => id == oid,
            (AgentRef::Session(pid), Some(DetailKind::Session(opid))) => pid == opid,
            _ => false,
        };
        let time_txt = if ag.state == "done" { when_local(ag.since, now) } else { short_elapsed(ag.since, now) };
        let badge = mini_agent_tile(&ag, t, app.freeze_motion);
        let name_color = if ag.state == "ask" { t.warn } else { t.text };
        let kind_click = ag.kind.clone();
        let row = drawer_item(ElementId::Name(SharedString::from(format!("nav-ag-{}", ag.key))), active, t)
            .child(badge)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .items_baseline()
                    .gap(px(6.0))
                    .child(div().text_color(name_color).font_weight(FontWeight::MEDIUM).truncate().child(ag.name))
                    .when(!ag.project.is_empty(), |el| {
                        el.child(
                            div()
                                .flex_1()
                                .min_w(px(40.0))
                                .text_size(px(12.0))
                                .line_height(px(16.0))
                                .text_color(t.text_2)
                                .truncate()
                                .child(ag.project),
                        )
                    }),
            )
            .child(trailing_meta(time_txt, t.text_3))
            .on_click(cx.listener(move |app, _, _, cx| match &kind_click {
                AgentRef::Worker(id) => app.open_worker_detail(id.clone(), cx),
                AgentRef::Session(pid) => app.open_session_detail(*pid, cx),
            }));
        list = list.child(row);
    }

    // Watches section (22px icons + trailing due(w.at) on timers matching web/drawer.js:195-206).
    list = list.child(divider(t)).child(
        section_head("nav-watches", "Watches", tab == Tab::Watches && !has_open_page, t)
            .on_click(cx.listener(|app, _, _, cx| handle_nav_tab_click(app, Tab::Watches, cx))),
    );
    for w in app.state.watches.iter().take(RECENT_WATCHES) {
        let ic = match w.group.as_str() {
            "time" => Icon::Timer,
            "exits" => Icon::Terminal,
            "hook" => Icon::Webhook,
            "reboot" => Icon::Reboot,
            _ => Icon::Bell,
        };
        let due_txt = if w.group == "time" { w.at.map(|ts| reset_clock_local(ts, now)) } else { None };
        let mut row = drawer_item(ElementId::Name(SharedString::from(format!("nav-watch-{}", w.id))), false, t)
            .child(icon(ic, 22.0, t.text_3))
            .child(div().flex_1().min_w_0().truncate().child(w.title.clone()))
            .on_click(cx.listener(|app, _, _, cx| handle_nav_tab_click(app, Tab::Watches, cx)));
        if let Some(due) = due_txt {
            row = row.child(trailing_meta(due, t.text_3));
        }
        list = list.child(row);
    }

    // Files item.
    let files_on = tab == Tab::Files && !has_open_page;
    list = list.child(divider(t)).child(
        drawer_item("nav-files", files_on, t)
            .child(icon(Icon::Files, 22.0, if files_on { t.on_primary_container } else { t.text_3 }))
            .child(div().flex_1().child("Files"))
            .on_click(cx.listener(|app, _, _, cx| handle_nav_tab_click(app, Tab::Files, cx))),
    );

    list
}

fn drawer_footer(app: &SeimeiApp, cx: &mut Context<SeimeiApp>) -> Div {
    let t = &app.theme;
    let tab = app.state.tab;
    let open = app.state.detail.is_some();

    let usage_on = tab == Tab::Usage && !open;
    let ring_info = app.state.drawer_usage_ring();
    let (frac, pct_text, ring_color, text_color) = match ring_info {
        Some((f, pct, "bad")) => (f, Some(pct), t.error, t.error),
        Some((f, pct, "warn")) => (f, Some(pct), t.warn, t.warn),
        Some((f, pct, _)) => (f, Some(pct), t.text_2, t.text_3),
        None => (0.0, None, gpui::transparent_black(), t.text_3),
    };

    let mut usage_btn = drawer_item("nav-usage", usage_on, t)
        .child(circular_ring_animated(
            "drawer-usage-ring",
            24.0,
            2.4,
            frac,
            t.outline_variant,
            ring_color,
            app.freeze_motion,
        ))
        .child(div().flex_1().child("Usage"))
        .on_click(cx.listener(|app, _, _, cx| handle_nav_tab_click(app, Tab::Usage, cx)));
    if let Some(pct) = pct_text {
        usage_btn = usage_btn.child(trailing_meta(pct, text_color));
    }

    let settings_on = tab == Tab::Settings && !open;
    let settings_btn = drawer_item("nav-settings", settings_on, t)
        .child(icon(Icon::Settings, 22.0, if settings_on { t.on_primary_container } else { t.text_3 }))
        .child(div().flex_1().child("Settings"))
        .on_click(cx.listener(|app, _, _, cx| handle_nav_tab_click(app, Tab::Settings, cx)));

    div()
        .flex_none()
        .px(px(12.0))
        .pt(px(4.0))
        .pb(px(12.0))
        .border_t_1()
        .border_color(t.container_high)
        .flex()
        .flex_col()
        .child(usage_btn)
        .child(settings_btn)
}

#[derive(Clone)]
enum AgentRef {
    Worker(String),
    Session(u64),
}

struct DrawerAgent {
    key: String,
    kind: AgentRef,
    name: String,
    project: String,
    state: &'static str,
    end: String,
    bad: bool,
    since: f64,
}

#[derive(Clone, Copy)]
enum DrawerEntryKind {
    Worker,
    Session,
}

fn recent_drawer_agents(app: &SeimeiApp) -> Vec<DrawerAgent> {
    // Select top RECENT_AGENTS by (rank, since) before allocating owned DrawerAgent strings.
    let mut ranked: Vec<(u8, f64, DrawerEntryKind, usize, &'static str)> =
        Vec::with_capacity(app.state.workers.len() + app.state.sessions.len());
    for (idx, w) in app.state.workers.iter().enumerate() {
        if w.archived || w.state == "released" {
            continue;
        }
        let (rank, st) = match w.state.as_str() {
            "asking" => (0, "ask"),
            "running" | "starting" => (1, "work"),
            _ => (2, "done"),
        };
        let since = if w.updated > 0.0 { w.updated } else { w.created };
        ranked.push((rank, since, DrawerEntryKind::Worker, idx, st));
    }
    for (idx, s) in app.state.sessions.iter().enumerate() {
        if s.archived {
            continue;
        }
        let (rank, st) = if s.state.starts_with("waiting") || s.ask.is_some() {
            (0, "ask")
        } else if s.state == "busy" || s.state == "running" {
            (1, "work")
        } else {
            (2, "idle")
        };
        let since = if s.updated > 0.0 { s.updated } else { s.created };
        ranked.push((rank, since, DrawerEntryKind::Session, idx, st));
    }
    ranked.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal)));
    ranked.truncate(RECENT_AGENTS);

    ranked
        .into_iter()
        .map(|(_, since, kind, idx, state)| match kind {
            DrawerEntryKind::Worker => {
                let w = &app.state.workers[idx];
                let proj = w.project.as_deref().unwrap_or("");
                DrawerAgent {
                    key: format!("w:{}", w.id),
                    kind: AgentRef::Worker(w.id.clone()),
                    name: w.name.clone(),
                    project: if proj == w.name { String::new() } else { proj.to_string() },
                    state,
                    end: w.state.clone(),
                    bad: w.state == "failed",
                    since,
                }
            }
            DrawerEntryKind::Session => {
                let s = &app.state.sessions[idx];
                let proj = s.project.as_deref().unwrap_or("");
                DrawerAgent {
                    key: format!("s:{}", s.pid),
                    kind: AgentRef::Session(s.pid),
                    name: s.name.clone(),
                    project: if proj == s.name { String::new() } else { proj.to_string() },
                    state,
                    end: s.state.clone(),
                    bad: s.state == "failed",
                    since,
                }
            }
        })
        .collect()
}

fn finished_agent_icon(bad: bool, end: &str) -> Icon {
    if bad {
        Icon::Alert
    } else {
        match end {
            "stopped" => Icon::StopSquare,
            "interrupted" => Icon::Interrupted,
            _ => Icon::Check,
        }
    }
}

fn mini_agent_tile(ag: &DrawerAgent, t: &SeimeiTheme, freeze_motion: bool) -> AnyElement {
    let shape = shape_of(&ag.name);
    let ph = phase_ms(&ag.name);
    let badge_spec = match ag.state {
        "ask" => Some((t.warn, t.on_warn, Icon::Question, false)),
        "work" => Some((t.primary, t.on_primary, Icon::Spark, true)),
        "idle" => Some((t.container_highest, t.text_2, Icon::Clock, false)),
        _ => None,
    };
    if let Some((bg, fg, ic, spinning)) = badge_spec {
        return shaped_badge(shape, 28.0, bg, fg, Some((ic, 16.0)), spinning, ph, freeze_motion).into_any_element();
    }
    let ic = finished_agent_icon(ag.bad, &ag.end);
    let (bg, fg) = if ag.bad { (t.error_container, t.on_error_container) } else { (t.container_high, t.text_3) };
    div()
        .flex_none()
        .size(px(28.0))
        .rounded_full()
        .bg(bg)
        .flex()
        .items_center()
        .justify_center()
        .child(icon(ic, 16.0, fg))
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finished_agent_icons_distinguish_end_states() {
        assert_eq!(finished_agent_icon(true, "failed"), Icon::Alert);
        assert_eq!(finished_agent_icon(false, "stopped"), Icon::StopSquare);
        assert_eq!(finished_agent_icon(false, "interrupted"), Icon::Interrupted);
        assert_eq!(finished_agent_icon(false, "done"), Icon::Check);
    }
}
