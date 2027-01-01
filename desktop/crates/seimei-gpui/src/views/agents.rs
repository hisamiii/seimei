//! Agents list (Needs you / Working / Idle / Finished / Archived) and `#spage` detail view.
//! Visual layout matches docs/screenshots/agents.png, agents-desktop-dark.png, and agent-detail-desktop-dark.png.

use std::collections::{HashMap, HashSet};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::sync::{Arc, Mutex, OnceLock};

use gpui::prelude::*;
use gpui::{
    AnimationExt, AnyElement, Context, Div, ElementId, ExternalPaths, FontWeight, KeyDownEvent, MouseButton,
    SharedString, div, px,
};
use seimei_client::cache::UiPrefs;
use seimei_client::format::{
    clock_local, day_key, day_label, doing_phrase, elapsed_compact, human_effort, human_model, now_secs, phase_ms,
    shape_of, short_elapsed, when_local, worker_state_text,
};
use seimei_client::models::{EventRecord, UserSessionInfo, WorkerInfo, doing_line, session_doing_line};
use serde_json::Value;

use crate::app::header::spage_back_badge;
use crate::app::{SeimeiApp, local_image_api_path, local_image_thumb_api_path};
use crate::assets::{Icon, icon};
use crate::components::markdown::{render_markdown, render_selectable_text};
use crate::components::widgets::{
    apply_stateful_group_radii, count_badge, empty_state, icon_btn, icon_btn_titled, tonal_pill,
};
use crate::motion::{
    effects_fast, fade_in_fast_animation, is_reduced_motion, pulse_opacity, pulse_repeat_animation, spatial_fast,
    stop_in_animation,
};
use crate::shapes::{circular_ring_animated, morph_loader, shaped_badge};
use crate::state::{
    ConfirmAction, ConfirmDialog, DetailContextMenu, DetailKind, DetailPageState, QuoteReply, RowContextMenu,
};
use crate::theme::{
    AlphaExt, M3Shape, M3Type, SeimeiTheme, mix_hsla, mono_font, state_layer_hover, state_layer_press, tabular_font,
};
use crate::views::chat as chat_view;
use crate::views::threads::highlight_query_text;

struct AgentRowData {
    key: String,
    is_worker: bool,
    worker_id: Option<String>,
    session_pid: Option<u64>,
    name: String,
    project: String,
    line: String,
    state: &'static str,
    end: String,
    quiet: bool,
    archived: bool,
    fresh: bool,
    since: f64,
    search_haystack: String,
}

fn event_stable_key(ev: &EventRecord, idx: usize) -> String {
    let k = ev.id_key();
    if k.is_empty() { format!("idx-{idx}") } else { k }
}

fn hash_activity_key(s: &str) -> u64 {
    let mut h = DefaultHasher::new();
    s.hash(&mut h);
    h.finish()
}

fn worker_to_row(w: &WorkerInfo, live_lookup: &HashMap<&str, &WorkerInfo>, now: f64) -> AgentRowData {
    let live = live_lookup.get(w.id.as_str()).copied();
    let st = match w.state.as_str() {
        "asking" => "ask",
        "running" | "starting" => "work",
        _ => "done",
    };
    let since = if w.updated > 0.0 { w.updated } else { w.created };
    // Strict state-based status lines (): never display stale `w.question` when not asking.
    let line = match st {
        "ask" => w
            .question
            .as_deref()
            .filter(|s| !s.is_empty())
            .or_else(|| live.and_then(|l| l.question.as_deref()).filter(|s| !s.is_empty()))
            .map(String::from)
            .unwrap_or_else(|| "Needs you".into()),
        "work" => {
            doing_line(w.doing.as_ref()).or_else(|| live.and_then(|l| doing_line(l.doing.as_ref()))).unwrap_or_else(
                || if w.state == "starting" { "Starting".into() } else { worker_state_text(&w.state, since, now) },
            )
        }
        _ => w
            .summary
            .as_deref()
            .filter(|s| !s.is_empty())
            .map(String::from)
            .unwrap_or_else(|| worker_state_text(&w.state, since, now)),
    };
    let raw_proj = w.project.clone().or_else(|| live.and_then(|l| l.project.clone())).unwrap_or_default();
    let project = if raw_proj == w.name { String::new() } else { raw_proj };
    let search_haystack = if w.archived {
        let task_s = w.task.as_deref().unwrap_or("");
        let summary_s = w.summary.as_deref().unwrap_or("");
        let now_s = w.extra.get("now").and_then(|n| n["title"].as_str().or_else(|| n["id"].as_str())).unwrap_or("");
        format!("{} {} {} {} {} {}", w.name, project, line, task_s, summary_s, now_s).to_ascii_lowercase()
    } else {
        String::new()
    };

    AgentRowData {
        key: format!("w-{}", w.id),
        is_worker: true,
        worker_id: Some(w.id.clone()),
        session_pid: None,
        name: w.name.clone(),
        project,
        line,
        state: st,
        end: w.state.clone(),
        quiet: w.quiet || live.is_some_and(|l| l.quiet),
        archived: w.archived,
        fresh: false,
        since,
        search_haystack,
    }
}

/// Combines SSE live workers (`workers`) and `/api/workers` historical workers (`workers_all`) without clobbering either.
fn collect_agent_rows(
    workers: &[WorkerInfo],
    workers_all: &[WorkerInfo],
    sessions: &[UserSessionInfo],
    prefs: &UiPrefs,
    show_arch: bool,
    now: f64,
) -> (Vec<AgentRowData>, usize) {
    let mut items = Vec::new();
    let live_by_id: HashMap<&str, &WorkerInfo> = workers.iter().map(|w| (w.id.as_str(), w)).collect();
    let hist_workers = if !workers_all.is_empty() { workers_all } else { workers };

    // Exclude active workers from archived count
    let is_arch_worker =
        |w: &WorkerInfo| w.archived && !matches!(w.state.as_str(), "released" | "starting" | "running" | "asking");
    let mut archived_count =
        hist_workers.iter().filter(|w| is_arch_worker(w)).count() + sessions.iter().filter(|s| s.archived).count();

    if show_arch {
        for w in hist_workers {
            if !is_arch_worker(w) {
                continue;
            }
            items.push(worker_to_row(w, &live_by_id, now));
        }
    } else {
        let mut active_ids = HashSet::new();
        for w in workers {
            if w.state == "released" || w.archived {
                continue;
            }
            if matches!(w.state.as_str(), "asking" | "running" | "starting") {
                active_ids.insert(w.id.as_str());
                items.push(worker_to_row(w, &live_by_id, now));
            }
        }
        for w in hist_workers {
            if w.state == "released" || w.archived || active_ids.contains(w.id.as_str()) {
                continue;
            }
            if matches!(w.state.as_str(), "asking" | "running" | "starting") {
                continue;
            }
            items.push(worker_to_row(w, &live_by_id, now));
        }
        if !workers_all.is_empty() {
            let hist_ids: HashSet<&str> = workers_all.iter().map(|w| w.id.as_str()).collect();
            archived_count += workers.iter().filter(|w| is_arch_worker(w) && !hist_ids.contains(w.id.as_str())).count();
        }
    }

    for s in sessions {
        if s.archived != show_arch {
            continue;
        }
        let st = if s.state.starts_with("waiting") || s.question || s.ask.is_some() {
            "ask"
        } else if s.state == "busy" || s.state == "running" {
            "work"
        } else {
            "idle"
        };
        let line = match st {
            "ask" => s
                .ask
                .as_deref()
                .filter(|x| !x.is_empty())
                .or_else(|| s.waiting_text.as_deref().filter(|x| !x.is_empty()))
                .map(String::from)
                .unwrap_or_else(|| "Waiting on the server".into()),
            "work" => session_doing_line(s.doing.as_ref(), now)
                .or_else(|| s.line.clone())
                .unwrap_or_else(|| "Working\u{2026}".into()),
            _ => s.line.clone().unwrap_or_default(),
        };
        let raw_proj = s.project.clone().unwrap_or_default();
        let project = if raw_proj == s.name { String::new() } else { raw_proj };
        let fresh = st == "idle"
            && !s.archived
            && s.session_id.as_deref().zip(s.active).is_some_and(|(sid, act)| prefs.is_session_fresh(sid, act));
        let since = if s.updated > 0.0 { s.updated } else { s.created };
        let search_haystack =
            if show_arch { format!("{} {} {}", s.name, project, line).to_ascii_lowercase() } else { String::new() };
        items.push(AgentRowData {
            key: format!("s-{}", s.pid),
            is_worker: false,
            worker_id: None,
            session_pid: Some(s.pid),
            name: s.name.clone(),
            project,
            line,
            state: st,
            end: s.state.clone(),
            quiet: false,
            archived: s.archived,
            fresh,
            since,
            search_haystack,
        });
    }

    // Sort all items newest-first by `since`
    items.sort_by(|a, b| b.since.total_cmp(&a.since));
    (items, archived_count)
}

pub fn render_agents_list(app: &SeimeiApp, cx: &mut Context<SeimeiApp>) -> impl IntoElement {
    let t = &app.theme;
    let now = now_secs();
    let show_arch = app.state.agents_show_archived;
    let pause_anim = app.freeze_motion || app.state.detail.is_some();

    let (all_items, archived_count) =
        collect_agent_rows(&app.state.workers, &app.state.workers_all, &app.state.sessions, &app.prefs, show_arch, now);

    let query_raw = app.state.agents_archive_query.trim().to_string();
    let query_lower = query_raw.to_ascii_lowercase();
    let items: Vec<&AgentRowData> = if show_arch && !query_lower.is_empty() {
        all_items.iter().filter(|it| it.search_haystack.contains(&query_lower)).collect()
    } else {
        all_items.iter().collect()
    };

    let mut content = div().w_full().max_w(px(720.0)).mx_auto().flex().flex_col();

    if show_arch {
        let count_lbl = if !query_raw.is_empty() {
            format!("{} of {}", items.len(), all_items.len())
        } else {
            all_items.len().to_string()
        };
        content = content
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(4.0))
                    .mb(px(8.0))
                    .child(icon_btn("arch-back", Icon::Back, 22.0, t.text).on_click(cx.listener(|app, _, _, cx| {
                        app.state.agents_show_archived = false;
                        app.state.agents_archive_query.clear();
                        app.agents_archive_input.update(cx, |i, cx| i.clear(cx));
                        cx.notify();
                    })))
                    .child(M3Type::TITLE_LG.apply(div().flex_1().text_color(t.text)).child("Archived"))
                    .child(M3Type::LABEL_MD.apply(div().font(tabular_font()).text_color(t.text_3)).child(count_lbl)),
            )
            .child(
                div()
                    .w_full()
                    .h(px(44.0))
                    .mb(px(12.0))
                    .px(px(14.0))
                    .rounded_full()
                    .bg(t.container)
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .child(icon(Icon::Search, 18.0, t.text_3))
                    .child(div().flex_1().min_w_0().child(app.agents_archive_input.clone()))
                    .when(!query_raw.is_empty(), |el| {
                        el.child(icon_btn("ag-arch-clear", Icon::Close, 16.0, t.text_3).size(px(32.0)).on_click(
                            cx.listener(|app, _, _, cx| {
                                app.state.agents_archive_query.clear();
                                app.agents_archive_input.update(cx, |i, cx| i.clear(cx));
                                cx.notify();
                            }),
                        ))
                    }),
            );
        if items.is_empty() {
            if !query_raw.is_empty() {
                content = content.child(empty_state("No matches", "", t));
            } else {
                content = content.child(empty_state("Nothing archived", "Idle ones move here after 12 hours.", t));
            }
        } else {
            if !query_raw.is_empty() {
                content = content.child(
                    M3Type::TITLE_SM
                        .apply(div().mt(px(4.0)).mb(px(8.0)).px(px(16.0)).text_color(t.text_3))
                        .font_weight(FontWeight::SEMIBOLD)
                        .child("Matches"),
                );
            }
            let n = items.len();
            let mut grp = div().flex().flex_col().gap(px(2.0));
            for (i, item) in items.iter().enumerate() {
                grp = grp.child(render_agent_row(app, item, i, n, now, &query_raw, pause_anim, cx));
            }
            content = content.child(grp);
        }
    } else if items.is_empty() && archived_count == 0 {
        content = content.child(empty_state("No shikigami or sessions yet", "", t));
    } else {
        let mut groups: Vec<(String, Vec<&AgentRowData>)> = Vec::new();
        for item in &items {
            let proj = item.project.trim();
            let key = if proj.is_empty() { "General".to_string() } else { proj.to_string() };
            if let Some((_, rows)) = groups.iter_mut().find(|(p, _)| p == &key) {
                rows.push(item);
            } else {
                groups.push((key, vec![item]));
            }
        }
        groups.sort_by(|(pa, ra), (pb, rb)| {
            let gen_a = pa == "General";
            let gen_b = pb == "General";
            let active_a = ra.iter().any(|r| r.state == "ask" || r.state == "work");
            let active_b = rb.iter().any(|r| r.state == "ask" || r.state == "work");
            gen_a
                .cmp(&gen_b)
                .then_with(|| active_b.cmp(&active_a))
                .then_with(|| pa.to_lowercase().cmp(&pb.to_lowercase()))
        });
        for (project, group_items) in groups {
            let active = group_items.iter().filter(|r| r.state == "ask" || r.state == "work").count();
            let count_lbl =
                if active > 0 { format!("{active} active") } else { format!("{} agents", group_items.len()) };
            content = content.child(
                div()
                    .w_full()
                    .mt(px(18.0))
                    .mb(px(8.0))
                    .px(px(16.0))
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(8.0))
                    .child(
                        M3Type::TITLE_SM
                            .apply(div().text_color(t.text_3))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(project),
                    )
                    .child(M3Type::LABEL_MD.apply(div().font(tabular_font()).text_color(t.text_3)).child(count_lbl)),
            );
            let mut grp = div().flex().flex_col().gap(px(2.0));
            let n = group_items.len();
            for (i, item) in group_items.iter().enumerate() {
                grp = grp.child(render_agent_row(app, item, i, n, now, "", pause_anim, cx));
            }
            content = content.child(grp);
        }

        if archived_count > 0 {
            let noun = if archived_count == 1 { "agent" } else { "agents" };
            content = content.child(
                div()
                    .id("agents-open-arch")
                    .w_full()
                    .min_h(px(64.0))
                    .mt(px(16.0))
                    .px(px(12.0))
                    .py(px(10.0))
                    .rounded(px(M3Shape::LG_INC))
                    .bg(t.container)
                    .flex()
                    .items_center()
                    .gap(px(14.0))
                    .cursor_pointer()
                    .hover(move |s| s.bg(state_layer_hover(t.text, t.container)))
                    .on_click(cx.listener(|app, _, _, cx| {
                        app.state.agents_show_archived = true;
                        app.refresh_workers(cx);
                        cx.notify();
                    }))
                    .child(
                        div()
                            .size(px(44.0))
                            .rounded_full()
                            .bg(t.container_high)
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(icon(Icon::Archive, 20.0, t.text_2)),
                    )
                    .child(
                        div()
                            .flex_1()
                            .flex()
                            .flex_col()
                            .child(M3Type::TITLE_MD.apply(div().text_color(t.text)).child("Archived"))
                            .child(
                                M3Type::BODY_MD
                                    .apply(div().text_color(t.text_3))
                                    .child(format!("{archived_count} archived {noun}")),
                            ),
                    )
                    .child(icon(Icon::ChevronRight, 20.0, t.text_3)),
            );
        }
    }

    div().relative().flex_1().min_h_0().flex().flex_col().child(crate::smooth_scroll::bind(
        div()
            .id("agents-scroll")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .px(px(16.0))
            .pt(px(4.0))
            .pb(px(40.0))
            .child(content),
        crate::smooth_scroll::PAGE,
        &app.page_scroll,
    ))
}

#[allow(clippy::too_many_arguments)]
fn render_agent_row(
    app: &SeimeiApp,
    item: &AgentRowData,
    idx: usize,
    total: usize,
    now: f64,
    query: &str,
    pause_anim: bool,
    cx: &mut Context<SeimeiApp>,
) -> gpui::Stateful<Div> {
    let t = &app.theme;
    let reduced = is_reduced_motion();
    let is_ask = item.state == "ask";
    let is_done = item.state == "done";

    let bg = if is_ask {
        t.warn_container
    } else if is_done || item.archived {
        mix_hsla(t.container, t.surface_low, 0.55)
    } else {
        t.container
    };
    let fg_for_sl = if is_ask { t.on_warn_container } else { t.text };
    let hover_bg = state_layer_hover(fg_for_sl, bg);
    let press_bg = state_layer_press(fg_for_sl, bg);

    let outer = if is_ask { M3Shape::XL } else { M3Shape::LG_INC };
    let inner = if is_ask { M3Shape::SM } else { M3Shape::XS };

    let tile = agent_tile(item, t, pause_anim);
    let time_str = if is_done || item.archived { when_local(item.since, now) } else { short_elapsed(item.since, now) };
    let name_color = if is_ask {
        t.on_warn_container
    } else if is_done || item.archived {
        t.text_2
    } else {
        t.text
    };
    let proj_color = if is_ask { t.on_warn_container } else { t.text_2 };
    let sub_color = if is_ask {
        t.on_warn_container.with_alpha(0.85)
    } else if item.end == "failed" {
        t.error
    } else if item.state == "work" {
        t.text
    } else {
        t.text_3
    };

    let wid = item.worker_id.clone();
    let pid = item.session_pid;
    let is_w = item.is_worker;
    let can_ctx = matches!(item.state, "done" | "idle") || item.archived;
    let ctx_kind = if is_w { wid.clone().map(DetailKind::Worker) } else { pid.map(DetailKind::Session) };
    let ctx_title = item.name.clone();
    let ctx_archived = item.archived;

    let sub_line = if !item.project.is_empty() || !item.line.is_empty() {
        let mut srow = div().w_full().flex().items_baseline().gap(px(0.0)).text_size(px(14.0)).line_height(px(20.0));
        if !is_ask {
            srow = srow.overflow_hidden();
        }
        if !item.project.is_empty() {
            srow = srow.child(
                div().flex_none().font_weight(FontWeight::MEDIUM).text_color(proj_color).child(highlight_query_text(
                    &item.project,
                    query,
                    t,
                )),
            );
            if !item.line.is_empty() {
                srow = srow.child(div().flex_none().text_color(sub_color).child(" - "));
            }
        }
        if !item.line.is_empty() {
            let mut ldiv =
                div().flex_1().min_w_0().text_color(sub_color).child(highlight_query_text(&item.line, query, t));
            if !is_ask {
                ldiv = ldiv.truncate();
            }
            srow = srow.child(ldiv);
        }
        Some(srow)
    } else {
        None
    };

    let mut row = apply_stateful_group_radii(
        div()
            .id(ElementId::Name(SharedString::from(format!("ag-row-{}", item.key))))
            .w_full()
            .min_h(px(64.0))
            .pt(px(10.0))
            .pb(px(10.0))
            .pl(px(10.0))
            .pr(px(16.0))
            .bg(bg),
        idx,
        total,
        outer,
        inner,
    )
    .flex()
    .gap(px(12.0))
    .cursor_pointer()
    .hover(move |s| {
        let s = s.bg(hover_bg);
        if reduced { s } else { s.rounded(px(M3Shape::LG)) }
    })
    .active(move |s| s.bg(press_bg))
    .on_click(cx.listener(move |app, _, _, cx| {
        if is_w {
            if let Some(id) = &wid {
                app.open_worker_detail(id.clone(), cx);
            }
        } else if let Some(p) = pid {
            app.open_session_detail(p, cx);
        }
    }));

    if is_ask {
        row = row.items_start();
    } else {
        row = row.items_center();
    }

    if can_ctx && let Some(ck) = ctx_kind {
        row = row.on_mouse_down(
            MouseButton::Right,
            cx.listener(move |app, ev: &gpui::MouseDownEvent, _, cx| {
                cx.stop_propagation();
                let x: f32 = ev.position.x.into();
                let y: f32 = ev.position.y.into();
                app.state.agent_row_menu =
                    Some(RowContextMenu { kind: ck.clone(), title: ctx_title.clone(), archived: ctx_archived, x, y });
                cx.notify();
            }),
        );
    }

    if !reduced {
        row = row.transitions(|tr| tr.rounded(spatial_fast()).bg(effects_fast()));
    }

    row.child(tile).child(
        div()
            .flex_1()
            .min_w_0()
            .flex()
            .flex_col()
            .gap(px(2.0))
            .child(
                div()
                    .w_full()
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_size(px(16.0))
                            .line_height(px(22.0))
                            .font_weight(if is_ask { FontWeight::BOLD } else { FontWeight::MEDIUM })
                            .text_color(name_color)
                            .truncate()
                            .child(highlight_query_text(&item.name, query, t)),
                    )
                    .when(item.quiet, |el| {
                        el.child(
                            div()
                                .flex_none()
                                .px(px(6.0))
                                .py(px(1.0))
                                .rounded_full()
                                .bg(t.container_high)
                                .text_size(px(11.0))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(t.text_3)
                                .child("Quiet"),
                        )
                    })
                    .child(
                        div().flex_none().font(tabular_font()).text_size(px(12.0)).text_color(t.text_3).child(time_str),
                    )
                    .when(item.fresh, |el| el.child(count_badge(1, false, t))),
            )
            .when_some(sub_line, |el, s| el.child(s)),
    )
}

fn agent_tile(item: &AgentRowData, t: &SeimeiTheme, freeze_motion: bool) -> AnyElement {
    let shape = shape_of(&item.name);
    let ph = phase_ms(&item.name);
    let wrap = |inner: AnyElement| -> AnyElement {
        if item.archived { div().flex_none().opacity(0.7).child(inner).into_any_element() } else { inner }
    };
    let badge_spec = match item.state {
        "ask" => Some((t.warn, t.on_warn, Icon::Question, false)),
        "work" => Some((t.primary, t.on_primary, Icon::Groups, true)),
        "idle" => Some((t.container_highest, t.text_2, Icon::Clock, false)),
        _ => None,
    };
    if let Some((bg, fg, ic, spinning)) = badge_spec {
        return wrap(
            shaped_badge(shape, 44.0, bg, fg, Some((ic, 20.0)), spinning, ph, freeze_motion).into_any_element(),
        );
    }
    let (bg, fg, ic) = match item.end.as_str() {
        "failed" => (t.error_container, t.on_error_container, Icon::Alert),
        "stopped" => (t.container_high, t.text_3, Icon::StopSquare),
        "interrupted" => (t.container_high, t.text_3, Icon::Interrupted),
        _ => (t.container_high, t.text_3, Icon::Check),
    };
    wrap(
        div()
            .flex_none()
            .size(px(44.0))
            .rounded_full()
            .bg(bg)
            .flex()
            .items_center()
            .justify_center()
            .child(icon(ic, 20.0, fg))
            .into_any_element(),
    )
}

struct DiffSummaryStats<'a> {
    branch: &'a str,
    total_files: u64,
    total_additions: u64,
    total_deletions: u64,
    ui_total: usize,
    ui_set: HashSet<&'a str>,
    truncated_files: u64,
}

fn parse_diff_summary(diff: &Value) -> Option<DiffSummaryStats<'_>> {
    let total_files = diff["total_files"].as_u64().unwrap_or(0);
    if total_files == 0 {
        return None;
    }
    let ui_set: HashSet<&str> =
        diff["ui_files_changed"].as_array().into_iter().flatten().filter_map(Value::as_str).collect();
    let ui_truncated = diff["ui_files_truncated"].as_u64().unwrap_or(0) as usize;
    Some(DiffSummaryStats {
        branch: diff["branch"].as_str().unwrap_or(""),
        total_files,
        total_additions: diff["total_additions"].as_u64().unwrap_or(0),
        total_deletions: diff["total_deletions"].as_u64().unwrap_or(0),
        ui_total: ui_set.len() + ui_truncated,
        ui_set,
        truncated_files: diff["truncated_files"].as_u64().unwrap_or(0),
    })
}

fn render_session_diff_bar(
    diff: &Value,
    diff_open: bool,
    wide_margins: bool,
    t: &SeimeiTheme,
    cx: &mut Context<SeimeiApp>,
) -> Option<Div> {
    let stats = parse_diff_summary(diff)?;
    let files_lbl = if stats.total_files == 1 { "1 file".to_string() } else { format!("{} files", stats.total_files) };

    let mut summary_row = div().flex().items_center().flex_wrap().gap(px(8.0));
    if !stats.branch.is_empty() {
        summary_row = summary_row.child(
            div()
                .px(px(8.0))
                .py(px(2.0))
                .rounded(px(M3Shape::SM))
                .bg(t.container_high)
                .font(mono_font())
                .text_size(px(12.0))
                .text_color(t.text)
                .child(stats.branch.to_string()),
        );
    }
    summary_row = summary_row
        .child(div().text_size(px(12.5)).font_weight(FontWeight::MEDIUM).text_color(t.text_2).child(files_lbl))
        .child(
            div()
                .font(mono_font())
                .text_size(px(12.0))
                .font_weight(FontWeight::MEDIUM)
                .text_color(t.ok)
                .child(format!("+{}", stats.total_additions)),
        )
        .child(
            div()
                .font(mono_font())
                .text_size(px(12.0))
                .font_weight(FontWeight::MEDIUM)
                .text_color(t.error)
                .child(format!("-{}", stats.total_deletions)),
        );
    if stats.ui_total > 0 {
        summary_row = summary_row.child(
            div()
                .px(px(7.0))
                .py(px(1.5))
                .rounded_full()
                .bg(t.primary_container)
                .text_size(px(11.0))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(t.on_primary_container)
                .child(format!("{} UI", stats.ui_total)),
        );
    }

    let mut box_el = div()
        .flex_none()
        .mx(px(if wide_margins { 24.0 } else { 0.0 }))
        .mb(px(6.0))
        .rounded(px(M3Shape::LG))
        .bg(t.container)
        .overflow_hidden()
        .flex()
        .flex_col()
        .child(
            div()
                .id("spage-diff-toggle")
                .px(px(16.0))
                .py(px(10.0))
                .rounded_t(px(M3Shape::LG))
                .when(!diff_open, |el| el.rounded_b(px(M3Shape::LG)))
                .flex()
                .items_center()
                .justify_between()
                .gap(px(8.0))
                .cursor_pointer()
                .on_click(cx.listener(|app, _, _, cx| {
                    if let Some(d) = &mut app.state.detail {
                        d.diff_open = !d.diff_open;
                    }
                    cx.notify();
                }))
                .child(summary_row)
                .child(icon(if diff_open { Icon::ChevronDown } else { Icon::ChevronRight }, 16.0, t.text_3)),
        );

    if diff_open {
        let diff_handle = crate::smooth_scroll::handle_for(crate::smooth_scroll::DIFF);
        let mut list = crate::smooth_scroll::bind(
            div()
                .id("spage-diff-body")
                .max_h(px(220.0))
                .overflow_y_scroll()
                .px(px(14.0))
                .py(px(10.0))
                .bg(t.surface_lowest)
                .flex()
                .flex_col()
                .gap(px(6.0)),
            crate::smooth_scroll::DIFF,
            &diff_handle,
        );

        for f in diff["files"].as_array().into_iter().flatten() {
            let path = f["path"].as_str().unwrap_or("");
            let is_ui = stats.ui_set.contains(path);
            let is_binary = f["binary"].as_bool().unwrap_or(false);
            let adds = f["additions"].as_u64().unwrap_or(0);
            let dels = f["deletions"].as_u64().unwrap_or(0);

            let stat = if is_binary {
                div().flex_none().font(mono_font()).text_size(px(11.5)).text_color(t.text_3).child("binary")
            } else {
                div()
                    .flex_none()
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .font(mono_font())
                    .text_size(px(11.5))
                    .child(div().text_color(t.ok).child(format!("+{adds}")))
                    .child(div().text_color(t.error).child(format!("-{dels}")))
            };

            list = list.child(
                div()
                    .w_full()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .font(mono_font())
                            .text_size(px(12.0))
                            .text_color(t.text_2)
                            .truncate()
                            .child(path.to_string()),
                    )
                    .when(is_ui, |el| {
                        el.child(
                            div()
                                .flex_none()
                                .px(px(6.0))
                                .py(px(1.0))
                                .rounded_full()
                                .bg(t.primary_container)
                                .text_size(px(10.5))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(t.on_primary_container)
                                .child("UI"),
                        )
                    })
                    .child(stat),
            );
        }

        if stats.truncated_files > 0 {
            let suffix = if stats.truncated_files == 1 { "file" } else { "files" };
            list = list.child(
                div()
                    .pt(px(4.0))
                    .text_size(px(12.0))
                    .text_color(t.text_3)
                    .child(format!("+{} more {suffix}", stats.truncated_files)),
            );
        }

        box_el = box_el.child(list);
    }

    Some(box_el)
}

/// Paired tool call & optional output for `#spage` collapsible Activity blocks
#[derive(Debug)]
struct DetailActivityStep {
    is_reasoning: bool,
    name: String,
    summary: String,
    command: String,
    output: String,
    failed: bool,
}

#[derive(Debug)]
enum DetailTimelineItem {
    Day(String),
    Event(usize),
    Activity { key: String, steps: Vec<DetailActivityStep> },
}

#[derive(PartialEq, Eq)]
struct DetailTimelineKey {
    len: usize,
    first_id: String,
    last_id: String,
    last_kind: String,
    last_text_len: usize,
    day: (i32, i32),
}

type DetailTimelineEntry = (DetailTimelineKey, Arc<Vec<DetailTimelineItem>>);

static DETAIL_TIMELINE_CACHE: OnceLock<Mutex<Option<DetailTimelineEntry>>> = OnceLock::new();

/// Clears cached worker/session detail timeline data when hiding the window.
pub(crate) fn clear_caches() {
    if let Some(slot) = DETAIL_TIMELINE_CACHE.get()
        && let Ok(mut guard) = slot.lock()
    {
        *guard = None;
    }
}

fn cached_build_detail_timeline(events: &[EventRecord], now: f64) -> Arc<Vec<DetailTimelineItem>> {
    let key = DetailTimelineKey {
        len: events.len(),
        first_id: events.first().map(EventRecord::id_key).unwrap_or_default(),
        last_id: events.last().map(EventRecord::id_key).unwrap_or_default(),
        last_kind: events.last().map(|e| e.kind.clone()).unwrap_or_default(),
        last_text_len: events.last().and_then(|e| e.text.as_deref()).map(str::len).unwrap_or(0),
        day: day_key(now),
    };
    let cache = DETAIL_TIMELINE_CACHE.get_or_init(|| Mutex::new(None));
    if let Ok(guard) = cache.lock()
        && let Some((cached_key, items)) = guard.as_ref()
        && *cached_key == key
    {
        return Arc::clone(items);
    }
    let built = Arc::new(build_detail_timeline(events, now));
    if let Ok(mut guard) = cache.lock() {
        *guard = Some((key, Arc::clone(&built)));
    }
    built
}

fn build_detail_timeline(events: &[EventRecord], now: f64) -> Vec<DetailTimelineItem> {
    // Index tool_result events by `tool_id` so each `tool` step pairs cleanly with its output.
    let mut results_by_id: HashMap<&str, (&str, bool)> = HashMap::new();
    for ev in events {
        if ev.kind == "tool_result"
            && let Some(tid) = ev.str_field("tool_id").filter(|s| !s.is_empty())
        {
            let out = ev.str_field("output").or(ev.text.as_deref()).unwrap_or("");
            let err = ev.bool_field("is_error") || ev.bool_field("error");
            results_by_id.insert(tid, (out, err));
        }
    }

    let mut out = Vec::new();
    let mut last_day = None;
    let mut pending_steps: Vec<DetailActivityStep> = Vec::new();
    let mut pending_key = String::new();

    let flush_activity = |steps: &mut Vec<DetailActivityStep>, key: &mut String, out: &mut Vec<DetailTimelineItem>| {
        if !steps.is_empty() {
            out.push(DetailTimelineItem::Activity { key: std::mem::take(key), steps: std::mem::take(steps) });
        }
    };

    for (idx, ev) in events.iter().enumerate() {
        if matches!(ev.kind.as_str(), "approval_done" | "tool_result") {
            continue;
        }
        if ev.t > 0.0 && !SeimeiApp::is_pending_detail_event(ev) {
            let dk = day_key(ev.t);
            if last_day != Some(dk) {
                flush_activity(&mut pending_steps, &mut pending_key, &mut out);
                last_day = Some(dk);
                out.push(DetailTimelineItem::Day(day_label(ev.t, now)));
            }
        }
        // `update` and `reasoning` both fold into the collapsible Activity block as
        // thought steps, matching web/chat.js Renderer.add() which treats them
        // identically (`ev.type === 'update' || ev.type === 'reasoning'`). Without
        // `update` here, acp:vibe worker JSONL `{"type":"update","text":...}` blocks
        // rendered as normal message rows instead of hiding in the dropdown.
        if matches!(ev.kind.as_str(), "tool" | "tool_use" | "reasoning" | "update") {
            if pending_key.is_empty() {
                pending_key = format!("act-{}", event_stable_key(ev, idx));
            }
            if ev.kind == "reasoning" || ev.kind == "update" {
                let txt = ev.text.as_deref().unwrap_or("").trim();
                if !txt.is_empty() {
                    pending_steps.push(DetailActivityStep {
                        is_reasoning: true,
                        name: "Thinking".into(),
                        summary: txt.to_string(),
                        command: String::new(),
                        output: String::new(),
                        failed: false,
                    });
                }
            } else {
                let name = ev.str_field("name").unwrap_or("Tool").to_string();
                let summary = ev.str_field("summary").unwrap_or("").to_string();
                let command = ev.str_field("command").or_else(|| ev.str_field("cmd")).unwrap_or("").to_string();
                let tid = ev.str_field("tool_id").unwrap_or("");
                let (mut output, mut failed) =
                    results_by_id.get(tid).map(|(o, e)| ((*o).to_string(), *e)).unwrap_or_default();
                if output.is_empty()
                    && let Some(inline_out) = ev.str_field("output")
                {
                    output = inline_out.to_string();
                }
                if ev.bool_field("is_error") || ev.bool_field("error") {
                    failed = true;
                }
                pending_steps.push(DetailActivityStep { is_reasoning: false, name, summary, command, output, failed });
            }
        } else {
            flush_activity(&mut pending_steps, &mut pending_key, &mut out);
            out.push(DetailTimelineItem::Event(idx));
        }
    }
    flush_activity(&mut pending_steps, &mut pending_key, &mut out);
    out
}

/// Peer and channel hop events render as expandable pills instead of plain message rows
/// (`hopCard` in web/chat.js, wired into the shared detail renderer in web/agents.js).
fn is_detail_hop_event(ev: &EventRecord) -> bool {
    matches!(ev.kind.as_str(), "peer_message" | "channel_message")
        || (matches!(ev.kind.as_str(), "user" | "task") && ev.str_field("from_worker").is_some())
}

fn render_detail_activity_group(
    app: &SeimeiApp,
    key: &str,
    steps: &[DetailActivityStep],
    cx: &mut Context<SeimeiApp>,
) -> Div {
    let t = &app.theme;
    let hash_id = hash_activity_key(key);
    let expanded = app.state.expanded_activities.contains(&hash_id);
    let any_failed = steps.iter().any(|s| s.failed);
    let tool_count = steps.iter().filter(|s| !s.is_reasoning).count();
    let thought_count = steps.iter().filter(|s| s.is_reasoning).count();

    let summary_label = if steps.len() == 1 {
        let s = &steps[0];
        if s.is_reasoning {
            "Thought".to_string()
        } else if s.summary.is_empty() {
            doing_phrase(&s.name)
        } else {
            format!("{}: {}", s.name, s.summary)
        }
    } else {
        let mut parts = Vec::new();
        if tool_count > 0 {
            parts.push(if tool_count == 1 { "1 step".into() } else { format!("{tool_count} steps") });
        }
        if thought_count > 0 {
            parts.push(if thought_count == 1 { "1 thought".into() } else { format!("{thought_count} thoughts") });
        }
        parts.join(", ")
    };

    let bg = if any_failed { mix_hsla(t.error, t.container, 0.12) } else { t.container };
    let fg = if any_failed { t.error } else { t.text_2 };

    let mut card = div().w_full().rounded(px(M3Shape::MD)).bg(bg).overflow_hidden().flex().flex_col().child(
        div()
            .id(ElementId::Name(SharedString::from(format!("det-act-{key}"))))
            .px(px(12.0))
            .py(px(8.0))
            .rounded_t(px(M3Shape::MD))
            .when(!expanded, |el| el.rounded_b(px(M3Shape::MD)))
            .flex()
            .items_center()
            .gap(px(8.0))
            .cursor_pointer()
            .hover(move |s| s.bg(state_layer_hover(fg, bg)))
            .on_click(cx.listener(move |app, _, _, cx| {
                if !app.state.expanded_activities.remove(&hash_id) {
                    app.state.expanded_activities.insert(hash_id);
                }
                cx.notify();
            }))
            .child(icon(if any_failed { Icon::Alert } else { Icon::Terminal }, 15.0, fg))
            .child(M3Type::BODY_SM.apply(div().flex_1().min_w_0().text_color(fg).truncate()).child(summary_label))
            .child(icon(if expanded { Icon::ChevronDown } else { Icon::ChevronRight }, 15.0, t.text_3)),
    );

    if expanded {
        let mut list = div().px(px(12.0)).pb(px(10.0)).flex().flex_col().gap(px(8.0));
        for s in steps {
            if s.is_reasoning {
                list = list.child(
                    div()
                        .px(px(10.0))
                        .py(px(6.0))
                        .rounded(px(M3Shape::SM))
                        .bg(t.surface_lowest)
                        .text_size(px(12.5))
                        .line_height(px(18.0))
                        .text_color(t.text_3)
                        .child(s.summary.clone()),
                );
            } else {
                let mut item = div().flex().flex_col().gap(px(4.0));
                let title = if s.summary.is_empty() { s.name.clone() } else { format!("{}: {}", s.name, s.summary) };
                item = item.child(
                    div()
                        .font(mono_font())
                        .text_size(px(12.0))
                        .text_color(if s.failed { t.error } else { t.text_2 })
                        .child(title),
                );
                if !s.command.is_empty() {
                    item = item.child(
                        div()
                            .px(px(8.0))
                            .py(px(5.0))
                            .rounded(px(M3Shape::SM))
                            .bg(t.surface_lowest)
                            .font(mono_font())
                            .text_size(px(11.5))
                            .text_color(t.text)
                            .child(format!("$ {}", s.command)),
                    );
                }
                if !s.output.is_empty() {
                    let snippet: String = s.output.chars().take(1200).collect();
                    item = item.child(
                        div()
                            .px(px(8.0))
                            .py(px(5.0))
                            .rounded(px(M3Shape::SM))
                            .bg(t.surface_lowest)
                            .font(mono_font())
                            .text_size(px(11.5))
                            .text_color(if s.failed { t.error } else { t.text_3 })
                            .child(snippet),
                    );
                }
                list = list.child(item);
            }
        }
        card = card.child(list);
    }
    card
}

pub(crate) fn render_detail_context_menu(
    app: &SeimeiApp,
    menu: &DetailContextMenu,
    viewport: gpui::Size<gpui::Pixels>,
    cx: &mut Context<SeimeiApp>,
) -> gpui::Stateful<Div> {
    let t = &app.theme;
    let copy_text = menu.text.clone();
    let reply_id = menu.event_id;
    let reply_preview: String = menu.text.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(100).collect();
    let can_reply = menu.can_reply && reply_id > 0;
    let hover = state_layer_hover(t.text, t.container_high);
    let menu_w = 184.0;
    let menu_h = if can_reply { 92.0 } else { 52.0 };
    let (left, top) = crate::components::widgets::clamp_context_menu_pos(
        menu.x,
        menu.y,
        menu_w,
        menu_h,
        viewport.width.into(),
        viewport.height.into(),
    );

    div()
        .id("det-msg-ctx-scrim")
        .absolute()
        .inset_0()
        .occlude()
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(|app, _, _, cx| {
                if let Some(d) = &mut app.state.detail {
                    d.detail_context_menu = None;
                }
                cx.notify();
            }),
        )
        .on_mouse_down(
            MouseButton::Right,
            cx.listener(|app, _, _, cx| {
                if let Some(d) = &mut app.state.detail {
                    d.detail_context_menu = None;
                }
                cx.notify();
            }),
        )
        .child(
            div()
                .absolute()
                .left(px(left))
                .top(px(top))
                .w(px(menu_w))
                .p(px(6.0))
                .rounded(px(M3Shape::MD))
                .bg(t.container_high)
                .border_1()
                .border_color(t.outline_variant)
                .shadow_lg()
                .flex()
                .flex_col()
                .gap(px(2.0))
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .when(can_reply, |el| {
                    el.child(
                        div()
                            .id("det-ctx-reply")
                            .w_full()
                            .px(px(12.0))
                            .py(px(8.0))
                            .rounded(px(M3Shape::SM))
                            .flex()
                            .items_center()
                            .gap(px(10.0))
                            .cursor_pointer()
                            .hover(move |s| s.bg(hover))
                            .on_click(cx.listener(move |app, _, _, cx| {
                                if let Some(d) = &mut app.state.detail {
                                    d.detail_context_menu = None;
                                    d.quote = Some(QuoteReply {
                                        event_id: reply_id,
                                        preview: reply_preview.clone(),
                                        lane: String::new(),
                                    });
                                }
                                cx.notify();
                            }))
                            .child(icon(Icon::Reply, 16.0, t.text_2))
                            .child(M3Type::BODY_MD.apply(div().text_color(t.text)).child("Reply")),
                    )
                })
                .child(
                    div()
                        .id("det-ctx-copy")
                        .w_full()
                        .px(px(12.0))
                        .py(px(8.0))
                        .rounded(px(M3Shape::SM))
                        .flex()
                        .items_center()
                        .gap(px(10.0))
                        .cursor_pointer()
                        .hover(move |s| s.bg(hover))
                        .on_click(cx.listener(move |app, _, _, cx| {
                            crate::app::chat_actions::write_clipboard_text(copy_text.clone(), cx);
                            if let Some(d) = &mut app.state.detail {
                                d.detail_context_menu = None;
                            }
                            app.show_snack("Copied".into(), None, cx);
                        }))
                        .child(icon(Icon::Copy, 16.0, t.text_2))
                        .child(M3Type::BODY_MD.apply(div().text_color(t.text)).child("Copy")),
                ),
        )
}

/// Renders `#spage` detail view (worker, session, side thread, or draft thread).
/// Responsive `#spage` detail view gating outer 24px margins on `wide_margins` (`width >= 900px`,).
pub fn render_detail_page_responsive(
    app: &SeimeiApp,
    detail: &DetailPageState,
    wide_margins: bool,
    cx: &mut Context<SeimeiApp>,
) -> Div {
    let t = &app.theme;
    let margin_x = if wide_margins { 24.0 } else { 0.0 };
    let now = now_secs();
    let brand = app.state.brand.clone();
    let is_draft = matches!(detail.kind, DetailKind::DraftThread { .. });

    let (
        title,
        sub_proj,
        sub_state,
        ctx_pct,
        is_ask,
        is_busy,
        can_stop,
        is_read_only,
        action_btn,
        thread_send_id,
        is_archived,
        promoted_shiki,
    ) = match &detail.kind {
        DetailKind::Worker(id) => {
            let w = app.state.workers.iter().chain(app.state.workers_all.iter()).find(|w| &w.id == id);
            let name = w
                .map(|w| w.name.clone())
                .or_else(|| detail.meta["name"].as_str().map(String::from))
                .unwrap_or_else(|| id.clone());
            let proj = w
                .and_then(|w| w.project.clone())
                .or_else(|| detail.meta["project"].as_str().map(String::from))
                .filter(|p| p != &name)
                .unwrap_or_default();
            let st = w.map(|w| w.state.as_str()).or_else(|| detail.meta["state"].as_str()).unwrap_or("done");
            let quiet = w.is_some_and(|w| w.quiet) || detail.meta["quiet"].as_bool().unwrap_or(false);
            let age =
                w.map(|w| short_elapsed(if w.updated > 0.0 { w.updated } else { w.created }, now)).unwrap_or_default();
            let mut st_txt = match st {
                "asking" => format!("Needs you {age}"),
                "running" | "starting" => format!("Working {age}"),
                "failed" => "Failed".into(),
                "stopped" => "Stopped".into(),
                "interrupted" => "Interrupted".into(),
                _ => "Finished".into(),
            };
            if quiet {
                st_txt.push_str(", quiet");
            }
            let pct = w
                .and_then(|w| w.context_pct)
                .or_else(|| detail.meta["context"].as_f64())
                .or_else(|| detail.meta["context_pct"].as_f64());
            let started = detail.meta["started"] != Value::Bool(false);
            let btn = if started && !matches!(st, "released" | "starting") {
                Some((
                    "Take over",
                    Some(ConfirmDialog {
                        headline: format!("Take over {name}?"),
                        body: format!(
                            "Moves {name} to your terminal. It stops reporting to {brand} until handed back."
                        ),
                        confirm_label: "Take over".into(),
                        danger: false,
                        action: ConfirmAction::ReleaseWorker(id.clone()),
                    }),
                ))
            } else {
                None
            };
            let arch = detail.meta["archived"].as_bool().or_else(|| w.map(|w| w.archived)).unwrap_or(false);
            let active_work = matches!(st, "starting" | "running");
            (name, proj, st_txt, pct, st == "asking", active_work, active_work, false, btn, None, arch, String::new())
        }
        DetailKind::Session(pid) => {
            let s = app.state.sessions.iter().find(|s| s.pid == *pid);
            let name = s
                .map(|s| s.name.clone())
                .or_else(|| detail.meta["name"].as_str().map(String::from))
                .unwrap_or_else(|| format!("session {pid}"));
            let proj = s
                .and_then(|s| s.project.clone())
                .or_else(|| detail.meta["project"].as_str().map(String::from))
                .filter(|p| p != &name)
                .unwrap_or_default();
            let st = detail.meta["status"]
                .as_str()
                .or_else(|| detail.meta["state"].as_str())
                .or_else(|| s.map(|s| s.state.as_str()))
                .unwrap_or("")
                .to_string();
            let kind_str = detail.meta["kind"].as_str().or_else(|| s.and_then(|s| s.kind.as_deref()));
            let adoptable = detail.meta["adoptable"]
                .as_bool()
                .or_else(|| s.filter(|s| s.adoptable).map(|s| s.adoptable))
                .unwrap_or(matches!(kind_str, Some("interactive" | "background")));
            let pct = s
                .and_then(|s| s.context_pct)
                .or_else(|| detail.meta["context"].as_f64())
                .or_else(|| detail.meta["context_pct"].as_f64());
            let btn = if adoptable && st != "ended" {
                Some((
                    "Hand off",
                    Some(ConfirmDialog {
                        headline: format!("Hand off {name}?"),
                        body: format!("Sends an approval card to Chat to adopt {name} as a shikigami."),
                        confirm_label: "Hand off".into(),
                        danger: false,
                        action: ConfirmAction::AdoptSession(*pid),
                    }),
                ))
            } else {
                None
            };
            let asking = detail.ask.is_some()
                || detail.meta["question"].as_bool().unwrap_or(false)
                || s.is_some_and(|s| s.question || s.ask.is_some() || s.state.starts_with("waiting"));
            let busy = matches!(st.as_str(), "busy" | "running") || !detail.meta["doing"].is_null();
            let stoppable = detail.meta["stoppable"]
                .as_bool()
                .or_else(|| s.map(|s| s.stoppable))
                .unwrap_or_else(|| detail.meta["reach"].as_str().unwrap_or("").is_empty() || kind_str == Some("dsh"));
            let can_stop = busy && stoppable;
            let arch = detail.meta["archived"].as_bool().or_else(|| s.map(|s| s.archived)).unwrap_or(false);
            let st_label = match st.as_str() {
                "busy" | "running" => "Working".into(),
                "ended" => "Ended".into(),
                "" => "Idle".into(),
                other if other.starts_with("waiting") => "Needs you".into(),
                _ => "Idle".into(),
            };
            (name, proj, st_label, pct, asking, busy, can_stop, false, btn, None, arch, String::new())
        }
        DetailKind::Thread(id) => {
            let th = app.state.threads.iter().chain(app.state.threads_all.iter()).find(|x| &x.id == id);
            let name = th
                .map(|x| x.name.clone())
                .or_else(|| detail.meta["name"].as_str().map(String::from))
                .unwrap_or_else(|| "Project".into());
            let model = th
                .and_then(|x| x.model.clone())
                .or_else(|| detail.meta["model"].as_str().map(String::from))
                .unwrap_or_default();
            let effort = th
                .and_then(|x| x.effort.clone())
                .or_else(|| detail.meta["effort"].as_str().map(String::from))
                .unwrap_or_default();
            let card = th
                .and_then(|x| x.card.clone())
                .or_else(|| detail.meta["card"].as_str().map(String::from))
                .unwrap_or_default();
            let st = th.map(|x| x.state.as_str()).or_else(|| detail.meta["state"].as_str()).unwrap_or("idle");
            let shiki = th
                .and_then(|x| x.worker_id.clone())
                .or_else(|| detail.meta["shikigami"].as_str().map(String::from))
                .or_else(|| detail.meta["worker_id"].as_str().map(String::from))
                .unwrap_or_default();
            let has_reply = detail.events.iter().any(|e| e.kind == "assistant");
            let busy = matches!(st, "running" | "starting");
            let ask = !card.is_empty() || st == "asking";
            let can_stop = matches!(st, "starting" | "running" | "asking");
            // Humanized `"Opus, High, Working"` subtitle
            let word = if ask {
                "Needs you"
            } else if busy {
                "Working"
            } else if !shiki.is_empty() {
                "Shikigami"
            } else {
                "Idle"
            };
            let mut parts = Vec::new();
            if !model.is_empty() {
                parts.push(human_model(&model));
            }
            if !effort.is_empty() {
                parts.push(human_effort(&effort));
            }
            parts.push(word.into());
            let pct = th
                .and_then(|x| x.context_pct)
                .or_else(|| detail.meta["context"].as_f64())
                .or_else(|| detail.meta["context_pct"].as_f64());
            let send_id = if shiki.is_empty() && has_reply { Some(id.clone()) } else { None };
            let arch = detail.meta["archived"].as_bool().or_else(|| th.map(|x| x.archived)).unwrap_or(false);
            (
                name,
                String::new(),
                parts.join(", "),
                pct,
                ask,
                busy,
                can_stop,
                !shiki.is_empty(),
                None,
                send_id,
                arch,
                shiki,
            )
        }
        DetailKind::DraftThread { .. } => (
            "New project".into(),
            String::new(),
            "New".into(),
            None,
            false,
            false,
            false,
            false,
            None,
            None,
            false,
            String::new(),
        ),
    };

    // Header bar (`min_h(64)`, `8px 8px 8px 4px` padding, Back news badge, status dot, 48x48 animated ring).
    let back_wrap = div()
        .relative()
        .flex_none()
        .child(icon_btn_titled("spage-back", Icon::Back, 22.0, t.text, "Back", t).on_click(cx.listener(
            |app, _, _, cx| {
                app.close_detail(cx);
            },
        )))
        .when_some(spage_back_badge(&app.state, t), |el, badge| el.child(badge));

    let state_col = if is_ask {
        t.warn
    } else if is_busy {
        t.primary
    } else {
        t.text_3
    };
    let mut title_btn = div()
        .id("spage-title-btn")
        .flex_1()
        .min_w_0()
        .flex()
        .flex_col()
        .gap(px(2.0))
        .child(M3Type::TITLE_LG.apply(div().text_color(t.text).truncate()).child(title.clone()))
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(6.0))
                .text_size(px(12.0))
                .when(!sub_proj.is_empty(), |el| {
                    el.child(div().text_color(t.text_2).font_weight(FontWeight::MEDIUM).child(format!("{sub_proj},")))
                })
                .when(!sub_state.is_empty(), |el| el.child(div().text_color(state_col).child(sub_state))),
        );
    // Disable click handler on DraftThread so it cannot open an empty DetailInfo
    if !is_draft {
        title_btn = title_btn
            .cursor_pointer()
            .on_click(cx.listener(|app, _, _, cx| app.open_sheet(crate::state::ActiveSheet::DetailInfo, cx)));
    }

    let mut sbar = div()
        .flex_none()
        .w_full()
        .max_w(px(760.0))
        .mx_auto()
        .min_h(px(64.0))
        .pt(px(8.0))
        .pb(px(8.0))
        .pl(px(4.0))
        .pr(px(8.0))
        .flex()
        .items_center()
        .gap(px(6.0))
        .child(back_wrap)
        .child(title_btn);

    let reduced = is_reduced_motion();
    if let Some((lbl, dlg)) = action_btn {
        let mut hb = div()
            .id("spage-handoff")
            .h(px(40.0))
            .px(px(16.0))
            .rounded(px(20.0))
            .bg(t.tonal)
            .text_color(t.on_tonal)
            .text_size(px(14.0))
            .font_weight(FontWeight::MEDIUM)
            .flex()
            .items_center()
            .cursor_pointer()
            .hover(move |s| s.bg(state_layer_hover(t.on_tonal, t.tonal)))
            .active(move |s| {
                let s = s.bg(state_layer_press(t.on_tonal, t.tonal));
                if reduced { s } else { s.rounded(px(M3Shape::MD)) }
            })
            .on_click(cx.listener(move |app, _, _, cx| {
                if let Some(d) = &dlg {
                    app.state.confirm = Some(d.clone());
                    cx.notify();
                }
            }))
            .child(lbl);
        if !reduced {
            hb = hb.transitions(|tr| tr.bg(effects_fast()).rounded(spatial_fast()));
        }
        sbar = sbar.child(hb);
    }

    if let Some(tid) = thread_send_id {
        let lbl = format!("Send to {}", app.state.brand);
        let mut sb = div()
            .id("spage-send-main")
            .h(px(40.0))
            .px(px(16.0))
            .rounded(px(20.0))
            .bg(t.tonal)
            .text_color(t.on_tonal)
            .text_size(px(14.0))
            .font_weight(FontWeight::MEDIUM)
            .flex()
            .items_center()
            .cursor_pointer()
            .hover(move |s| s.bg(state_layer_hover(t.on_tonal, t.tonal)))
            .active(move |s| {
                let s = s.bg(state_layer_press(t.on_tonal, t.tonal));
                if reduced { s } else { s.rounded(px(M3Shape::MD)) }
            })
            .on_click(cx.listener(move |app, _, _, cx| {
                app.request_thread_summary(tid.clone(), cx);
            }))
            .child(lbl);
        if !reduced {
            sb = sb.transitions(|tr| tr.bg(effects_fast()).rounded(spatial_fast()));
        }
        sbar = sbar.child(sb);
    }

    if !is_draft {
        let ring_btn = if let Some(pct) = ctx_pct {
            let frac = (pct / 100.0) as f32;
            let ring_color = if pct >= 80.0 { t.warn } else { t.text_3 };
            let ring_key = format!("spage-ring-{title}");
            let mut rb = div()
                .id("spage-details-ring")
                .relative()
                .size(px(48.0))
                .rounded_full()
                .bg(t.text.with_alpha(0.0))
                .flex()
                .items_center()
                .justify_center()
                .cursor_pointer()
                .hover(move |s| s.bg(t.text.with_alpha(0.08)))
                .active(move |s| s.bg(t.text.with_alpha(0.14)))
                .on_click(cx.listener(|app, _, _, cx| app.open_sheet(crate::state::ActiveSheet::DetailInfo, cx)))
                .child(circular_ring_animated(
                    ring_key,
                    36.0,
                    3.0,
                    frac,
                    t.container_highest,
                    ring_color,
                    app.freeze_motion,
                ))
                .child(
                    div()
                        .absolute()
                        .font(tabular_font())
                        .text_size(px(12.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(t.text_2)
                        .child(format!("{}", pct.round() as u32)),
                );
            if !reduced {
                rb = rb.transitions(|tr| tr.bg(effects_fast()));
            }
            rb
        } else {
            icon_btn_titled("spage-details-info", Icon::Info, 22.0, t.text_2, "Details", t)
                .on_click(cx.listener(|app, _, _, cx| app.open_sheet(crate::state::ActiveSheet::DetailInfo, cx)))
        };
        sbar = sbar.child(ring_btn);
    }

    // Banner for promoted threads ("Became a shikigami") or archived targets
    let arch_banner = if !promoted_shiki.is_empty() {
        let wid = promoted_shiki.clone();
        Some(
            div()
                .flex_none()
                .mx(px(margin_x))
                .mb(px(6.0))
                .px(px(16.0))
                .py(px(8.0))
                .rounded(px(M3Shape::LG))
                .bg(t.container)
                .flex()
                .items_center()
                .gap(px(10.0))
                .child(icon(Icon::Check, 18.0, t.text_2))
                .child(div().flex_1().text_size(px(13.0)).text_color(t.text_2).child("Became a shikigami"))
                .child(tonal_pill("spage-open-shiki", "Open", t).h(px(32.0)).px(px(14.0)).on_click(cx.listener(
                    move |app, _, _, cx| {
                        app.open_worker_detail(wid.clone(), cx);
                    },
                ))),
        )
    } else if is_archived {
        let msg = if matches!(detail.kind, DetailKind::Session(_)) {
            "Archived, still running."
        } else {
            "Archived. A message brings it back."
        };
        Some(
            div()
                .flex_none()
                .mx(px(margin_x))
                .mb(px(6.0))
                .px(px(16.0))
                .py(px(8.0))
                .rounded(px(M3Shape::LG))
                .bg(t.container)
                .flex()
                .items_center()
                .gap(px(10.0))
                .child(icon(Icon::Archive, 18.0, t.text_2))
                .child(div().flex_1().text_size(px(13.0)).text_color(t.text_2).child(msg))
                .child(tonal_pill("spage-unarch", "Unarchive", t).h(px(32.0)).px(px(14.0)).on_click(cx.listener(
                    |app, _, _, cx| {
                        app.archive_detail_target(false, cx);
                    },
                ))),
        )
    } else {
        None
    };

    // Timeline scroll area.
    let mut timeline =
        div().w_full().max_w(px(720.0)).flex_shrink_0().mx_auto().mt_auto().flex().flex_col().gap(px(12.0));

    if detail.loading {
        timeline = timeline.child(div().py(px(80.0)).flex().justify_center().child(morph_loader(
            40.0,
            t.primary_container,
            t.primary,
            app.freeze_motion,
        )));
    } else if let Some(err) = &detail.error
        && detail.events.is_empty()
    {
        timeline = timeline.child(
            div()
                .w_full()
                .py(px(48.0))
                .px(px(20.0))
                .rounded(px(M3Shape::LG))
                .bg(t.container)
                .flex()
                .flex_col()
                .items_center()
                .gap(px(12.0))
                .child(div().text_size(px(14.0)).text_color(t.error).child(err.clone()))
                .child(tonal_pill("spage-retry", "Retry", t).h(px(38.0)).on_click(cx.listener(|app, _, _, cx| {
                    app.retry_detail_load(cx);
                }))),
        );
    } else {
        let is_thread_view = matches!(detail.kind, DetailKind::Thread(_));
        let first_id = detail
            .events
            .iter()
            .filter(|e| !SeimeiApp::is_pending_detail_event(e) && e.id > 0)
            .map(|e| e.id)
            .min()
            .unwrap_or(0);
        if matches!(detail.kind, DetailKind::Worker(_) | DetailKind::Thread(_)) && detail.has_more && first_id > 1 {
            let lbl = if detail.loading_earlier { "Loading\u{2026}" } else { "Load earlier" };
            timeline = timeline.child(
                div()
                    .id("spage-load-earlier")
                    .self_center()
                    .px(px(16.0))
                    .py(px(6.0))
                    .rounded_full()
                    .bg(t.container)
                    .text_size(px(12.5))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(t.primary)
                    .cursor_pointer()
                    .hover(move |s| s.bg(state_layer_hover(t.primary, t.container)))
                    .on_click(cx.listener(|app, _, _, cx| app.load_earlier_detail(cx)))
                    .child(lbl),
            );
        }

        let items = cached_build_detail_timeline(&detail.events, now);
        if items.is_empty() && !is_draft && detail.live.is_empty() && !is_busy {
            timeline = timeline.child(empty_state("Nothing yet", "", t));
        }

        for item in items.iter() {
            match item {
                DetailTimelineItem::Day(label) => {
                    timeline = timeline.child(
                        div()
                            .self_center()
                            .text_size(px(12.0))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(t.text_3)
                            .child(label.clone()),
                    );
                }
                DetailTimelineItem::Activity { key, steps } => {
                    timeline = timeline.child(render_detail_activity_group(app, key, steps, cx));
                }
                DetailTimelineItem::Event(idx) => {
                    let idx = *idx;
                    let ev = &detail.events[idx];
                    let ev_key = event_stable_key(ev, idx);
                    let is_flashed = detail.flash_key.as_deref() == Some(ev_key.as_str());
                    let show_ts = detail.expanded_timestamps.contains(&ev_key) && ev.t > 0.0;
                    let text = ev.text.as_deref().unwrap_or("");

                    match ev.kind.as_str() {
                        _ if is_detail_hop_event(ev) => {
                            timeline = timeline.child(chat_view::render_hop_card(app, ev, cx));
                        }
                        "user" | "task" => {
                            let is_pending = SeimeiApp::is_pending_detail_event(ev);
                            let failed_msg = ev.extra.get("__failed").and_then(Value::as_str).map(String::from);
                            let quote_preview = ev.str_field("quote").unwrap_or("");
                            let from_sender = if is_thread_view {
                                ev.str_field("from")
                                    .filter(|s| !s.is_empty())
                                    .map(|s| if s == "seimei" { app.state.brand.clone() } else { s.to_string() })
                            } else {
                                None
                            };
                            let mut pic_items: Vec<(String, Option<String>)> = ev
                                .extra
                                .get("images")
                                .and_then(serde_json::Value::as_array)
                                .into_iter()
                                .flatten()
                                .filter_map(|v| {
                                    v.as_str()
                                        .map(|f| (format!("api/files/{f}"), Some(format!("api/files/{f}?w=thumb"))))
                                })
                                .collect();
                            if let Some(atts) = ev.extra.get("attachments").and_then(serde_json::Value::as_array) {
                                for a in atts {
                                    if a["kind"].as_str() == Some("image")
                                        && let Some(p) = a["path"].as_str()
                                        && !p.is_empty()
                                    {
                                        pic_items.push((local_image_api_path(p), Some(local_image_thumb_api_path(p))));
                                    }
                                }
                            }
                            let files: Vec<String> = ev
                                .extra
                                .get("files")
                                .and_then(serde_json::Value::as_array)
                                .into_iter()
                                .flatten()
                                .filter_map(|f| f["name"].as_str().map(String::from))
                                .collect();

                            let mut bubble = div()
                                .id(ElementId::Name(SharedString::from(format!("det-ubub-{ev_key}"))))
                                .self_end()
                                .max_w(gpui::relative(0.88))
                                .px(px(16.0))
                                .py(px(11.0))
                                .rounded_tl(px(M3Shape::LG_INC))
                                .rounded_tr(px(M3Shape::LG_INC))
                                .rounded_bl(px(M3Shape::LG_INC))
                                .rounded_br(px(M3Shape::XS))
                                .bg(t.primary_container)
                                .text_color(t.on_primary_container)
                                .text_size(px(15.0))
                                .line_height(px(22.0))
                                .flex()
                                .flex_col()
                                .gap(px(6.0));
                            if is_pending && failed_msg.is_none() {
                                bubble = bubble.opacity(0.65);
                            }
                            if is_flashed {
                                bubble = bubble.border_2().border_color(t.primary);
                            }
                            if !is_pending {
                                let k_ts = ev_key.clone();
                                let eid_ctx = ev.id;
                                let txt_ctx = text.to_string();
                                let can_reply = is_thread_view && !is_read_only;
                                bubble = bubble
                                    .on_click(cx.listener(move |app, _, _, cx| {
                                        if let Some(d) = &mut app.state.detail {
                                            if !d.expanded_timestamps.remove(&k_ts) {
                                                d.expanded_timestamps.insert(k_ts.clone());
                                            }
                                            cx.notify();
                                        }
                                    }))
                                    .on_mouse_down(
                                        MouseButton::Right,
                                        cx.listener(move |app, mev: &gpui::MouseDownEvent, _, cx| {
                                            cx.stop_propagation();
                                            let x: f32 = mev.position.x.into();
                                            let y: f32 = mev.position.y.into();
                                            if let Some(d) = &mut app.state.detail {
                                                d.detail_context_menu = Some(DetailContextMenu {
                                                    event_id: eid_ctx,
                                                    text: txt_ctx.clone(),
                                                    x,
                                                    y,
                                                    can_reply,
                                                });
                                                cx.notify();
                                            }
                                        }),
                                    );
                            }
                            if !quote_preview.is_empty() {
                                bubble = bubble.child(
                                    div()
                                        .px(px(8.0))
                                        .py(px(3.0))
                                        .rounded(px(M3Shape::SM))
                                        .bg(t.on_primary_container.with_alpha(0.12))
                                        .text_size(px(12.0))
                                        .flex()
                                        .items_center()
                                        .gap(px(5.0))
                                        .child(icon(Icon::Reply, 13.0, t.on_primary_container))
                                        .child(quote_preview.to_string()),
                                );
                            }
                            if !pic_items.is_empty() {
                                let mut row = div().flex().flex_wrap().gap(px(6.0));
                                for (ii, (full_path, thumb_path)) in pic_items.into_iter().enumerate() {
                                    let cached = thumb_path
                                        .as_deref()
                                        .and_then(|p| app.media.get(p))
                                        .or_else(|| app.media.get(&full_path));
                                    let mut thumb = div()
                                        .id(ElementId::Name(SharedString::from(format!("det-uimg-{ev_key}-{ii}"))))
                                        .size(px(112.0))
                                        .rounded(px(M3Shape::MD))
                                        .bg(t.surface_lowest)
                                        .overflow_hidden()
                                        .cursor_pointer()
                                        .on_click(cx.listener(move |app, _, _, cx| {
                                            cx.stop_propagation();
                                            app.open_lightbox(full_path.clone(), thumb_path.clone(), cx);
                                        }));
                                    if let Some(p) = cached {
                                        thumb = thumb.child(
                                            gpui::img(p)
                                                .size_full()
                                                .rounded(px(M3Shape::MD))
                                                .object_fit(gpui::ObjectFit::Cover),
                                        );
                                    } else {
                                        thumb = thumb.flex().items_center().justify_center().child(icon(
                                            Icon::Files,
                                            20.0,
                                            t.text_3,
                                        ));
                                    }
                                    row = row.child(thumb);
                                }
                                bubble = bubble.child(row);
                            }
                            if !files.is_empty() {
                                let mut frow = div().flex().flex_wrap().gap(px(4.0));
                                for name in files {
                                    frow = frow.child(
                                        div()
                                            .px(px(8.0))
                                            .py(px(2.0))
                                            .rounded_full()
                                            .bg(t.on_primary_container.with_alpha(0.14))
                                            .text_size(px(12.0))
                                            .child(name),
                                    );
                                }
                                bubble = bubble.child(frow);
                            }
                            if !text.is_empty() {
                                bubble = bubble.child(render_selectable_text(
                                    text.to_string(),
                                    format!("det-ubub-txt-{ev_key}"),
                                    t.on_primary_container.with_alpha(0.24),
                                ));
                            }

                            let mut wrap = div().w_full().flex().flex_col().items_end().gap(px(3.0));
                            // Right-aligned `trig sender` label above Side Thread user bubbles carrying `ev.from`
                            if let Some(sender) = from_sender {
                                wrap = wrap.child(
                                    M3Type::LABEL_SM.apply(div().pr(px(4.0)).text_color(t.text_3)).child(sender),
                                );
                            }
                            wrap = wrap.child(bubble);
                            if let Some(err_str) = failed_msg {
                                let cid = ev.cid.clone().unwrap_or_default();
                                let cid_r = cid.clone();
                                let cid_e = cid.clone();
                                let cid_d = cid;
                                wrap = wrap.child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(px(8.0))
                                        .text_size(px(12.0))
                                        .child(div().text_color(t.error).child(format!("Not sent: {err_str}")))
                                        .child(
                                            div()
                                                .id(ElementId::Name(SharedString::from(format!("pend-retry-{ev_key}"))))
                                                .text_color(t.primary)
                                                .font_weight(FontWeight::MEDIUM)
                                                .cursor_pointer()
                                                .on_click(cx.listener(move |app, _, window, cx| {
                                                    app.retry_pending_detail_send(cid_r.clone(), window, cx);
                                                }))
                                                .child("Retry"),
                                        )
                                        .child(
                                            div()
                                                .id(ElementId::Name(SharedString::from(format!("pend-edit-{ev_key}"))))
                                                .text_color(t.text_2)
                                                .font_weight(FontWeight::MEDIUM)
                                                .cursor_pointer()
                                                .on_click(cx.listener(move |app, _, _, cx| {
                                                    app.edit_pending_detail_send(cid_e.clone(), cx);
                                                }))
                                                .child("Edit"),
                                        )
                                        .child(
                                            div()
                                                .id(ElementId::Name(SharedString::from(format!("pend-del-{ev_key}"))))
                                                .text_color(t.error)
                                                .font_weight(FontWeight::MEDIUM)
                                                .cursor_pointer()
                                                .on_click(cx.listener(move |app, _, _, cx| {
                                                    app.delete_pending_detail_send(cid_d.clone(), cx);
                                                }))
                                                .child("Delete"),
                                        ),
                                );
                            } else if show_ts {
                                wrap = wrap.child(
                                    div()
                                        .font(tabular_font())
                                        .text_size(px(11.0))
                                        .text_color(t.text_3)
                                        .child(clock_local(ev.t)),
                                );
                            }
                            timeline = timeline.child(wrap);
                        }
                        "approval" => {
                            timeline = timeline.child(chat_view::render_approval_card_with_prefix(app, ev, "det", cx));
                        }
                        "image" => {
                            timeline = timeline.child(chat_view::render_image_event(app, ev, cx));
                        }
                        "file" => {
                            timeline = timeline.child(chat_view::render_file_event(ev, t));
                        }
                        "artifact" => {
                            timeline = timeline.child(chat_view::render_artifact_card(ev, t, cx));
                        }
                        "system" | "note" => {
                            let trimmed = text.trim();
                            if !trimmed.is_empty() {
                                let col = if ev.str_field("level") == Some("error")
                                    || ev.str_field("tone") == Some("error")
                                {
                                    t.error
                                } else {
                                    t.text_3
                                };
                                timeline = timeline.child(
                                    div()
                                        .self_center()
                                        .text_size(px(12.0))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(col)
                                        .child(trimmed.to_string()),
                                );
                            }
                        }
                        "question" | "asking" => {
                            timeline = timeline.child(render_question_card(
                                &title,
                                text,
                                &format!("det-q-{ev_key}"),
                                t,
                                app.freeze_motion,
                            ));
                        }
                        "assistant" if !text.is_empty() => {
                            let k_ts = ev_key.clone();
                            let eid_ctx = ev.id;
                            let txt_ctx = text.to_string();
                            let can_reply = is_thread_view && !is_read_only;

                            let mut msg_wrap = div()
                                .id(ElementId::Name(SharedString::from(format!("det-amsg-{ev_key}"))))
                                .w_full()
                                .rounded(px(M3Shape::MD))
                                .flex()
                                .flex_col()
                                .gap(px(4.0))
                                .when(is_flashed, |el| el.p(px(6.0)).bg(t.primary_container.with_alpha(0.32)))
                                .on_click(cx.listener(move |app, _, _, cx| {
                                    if let Some(d) = &mut app.state.detail {
                                        if !d.expanded_timestamps.remove(&k_ts) {
                                            d.expanded_timestamps.insert(k_ts.clone());
                                        }
                                        cx.notify();
                                    }
                                }))
                                .on_mouse_down(
                                    MouseButton::Right,
                                    cx.listener(move |app, mev: &gpui::MouseDownEvent, _, cx| {
                                        cx.stop_propagation();
                                        let x: f32 = mev.position.x.into();
                                        let y: f32 = mev.position.y.into();
                                        if let Some(d) = &mut app.state.detail {
                                            d.detail_context_menu = Some(DetailContextMenu {
                                                event_id: eid_ctx,
                                                text: txt_ctx.clone(),
                                                x,
                                                y,
                                                can_reply,
                                            });
                                            cx.notify();
                                        }
                                    }),
                                )
                                .child(render_markdown(text, false, &format!("det-{ev_key}"), t, &app.media, cx));
                            if show_ts {
                                msg_wrap = msg_wrap.child(
                                    div()
                                        .font(tabular_font())
                                        .text_size(px(11.0))
                                        .text_color(t.text_3)
                                        .child(clock_local(ev.t)),
                                );
                            }
                            if can_reply && ev.id > 0 {
                                let eid = ev.id;
                                let preview: String =
                                    text.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(100).collect();
                                msg_wrap = msg_wrap.child(
                                    div()
                                        .id(ElementId::Name(SharedString::from(format!("det-reply-{ev_key}"))))
                                        .self_start()
                                        .px(px(8.0))
                                        .py(px(2.0))
                                        .rounded_full()
                                        .text_size(px(11.5))
                                        .text_color(t.text_3)
                                        .cursor_pointer()
                                        .hover(|s| s.bg(t.container).text_color(t.text))
                                        .on_click(cx.listener(move |app, _, _, cx| {
                                            cx.stop_propagation();
                                            if let Some(d) = &mut app.state.detail {
                                                d.quote = Some(QuoteReply {
                                                    event_id: eid,
                                                    preview: preview.clone(),
                                                    lane: String::new(),
                                                });
                                            }
                                            cx.notify();
                                        }))
                                        .child("Reply"),
                                );
                            }
                            timeline = timeline.child(msg_wrap);
                        }
                        _ if !text.is_empty() => {
                            timeline = timeline.child(render_markdown(
                                text,
                                false,
                                &format!("det-{ev_key}"),
                                t,
                                &app.media,
                                cx,
                            ));
                        }
                        _ => {}
                    }
                }
            }
        }

        if !detail.live.is_empty() {
            timeline = timeline.child(render_markdown(&detail.live, true, "det-live", t, &app.media, cx));
        } else if matches!(detail.kind, DetailKind::Session(_)) && !detail.meta["doing"].is_null() && !is_ask {
            let doing = &detail.meta["doing"];
            let tool = doing["tool"].as_str().unwrap_or("");
            let what = doing["what"].as_str().unwrap_or("");
            let phrase = if !what.is_empty() {
                what.to_string()
            } else if !tool.is_empty() {
                doing_phrase(tool)
            } else {
                "Working\u{2026}".into()
            };
            let since = doing["since"].as_f64().unwrap_or(0.0);
            let age = if since > 0.0 { elapsed_compact(since, now) } else { String::new() };
            let tail: Vec<String> = detail.meta["live"]["output"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .map(String::from)
                .collect();
            let mut live_box = div()
                .w_full()
                .p(px(12.0))
                .rounded(px(M3Shape::MD))
                .bg(t.container)
                .flex()
                .flex_col()
                .gap(px(6.0))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.0))
                        .child(morph_loader(20.0, t.primary_container, t.primary, app.freeze_motion))
                        .child(
                            div().flex_1().min_w_0().text_size(px(13.0)).text_color(t.text_2).truncate().child(phrase),
                        )
                        .when(!age.is_empty(), |el| {
                            el.child(div().font(tabular_font()).text_size(px(12.0)).text_color(t.text_3).child(age))
                        }),
                );
            if !tail.is_empty() {
                live_box = live_box.child(
                    div()
                        .p(px(8.0))
                        .rounded(px(M3Shape::SM))
                        .bg(t.surface_lowest)
                        .font(mono_font())
                        .text_size(px(11.5))
                        .text_color(t.text_3)
                        .child(render_selectable_text(tail.join("\n"), "det-live-tail", t.primary.with_alpha(0.30))),
                );
            }
            timeline = timeline.child(live_box);
        } else if is_busy && !is_ask {
            timeline = timeline.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .py(px(4.0))
                    .child(morph_loader(22.0, t.primary_container, t.primary, app.freeze_motion))
                    .child(div().text_size(px(13.0)).text_color(t.text_3).child("Working\u{2026}")),
            );
        }

        // Guard Worker bottom question card strictly with `&& w.state == "asking"`
        if let DetailKind::Worker(id) = &detail.kind
            && let Some(w) = app.state.workers.iter().find(|w| &w.id == id)
            && w.state == "asking"
            && let Some(q) = &w.question
            && !q.is_empty()
        {
            timeline = timeline.child(render_question_card(&w.name, q, &format!("det-wq-{id}"), t, app.freeze_motion));
        }

        // Interactive session AskUserQuestion `.qcard`
        if let DetailKind::Session(pid) = detail.kind
            && let Some(ask) = &detail.ask
            && let Some(qs) = ask["questions"].as_array()
        {
            let tool_id = ask["tool_id"].as_str().unwrap_or("").to_string();
            let answerable = ask["answerable"].as_bool().unwrap_or(false);
            let reach_note = detail.meta["reach"].as_str().filter(|s| !s.is_empty());
            let can_tap = answerable && reach_note.is_none() && !tool_id.is_empty();

            for (qi, qobj) in qs.iter().enumerate() {
                let qtxt = qobj["question"].as_str().or_else(|| ask["text"].as_str()).unwrap_or("");
                let mut opts_col = div().w_full().flex().flex_col().gap(px(2.0));
                if reach_note.is_none()
                    && let Some(opts) = qobj["options"].as_array()
                {
                    let n_opts = opts.len();
                    for (oi, opt) in opts.iter().enumerate() {
                        let lbl = opt["label"].as_str().unwrap_or("Option").to_string();
                        let desc = opt["description"].as_str().unwrap_or("").to_string();
                        let option_1based = (oi as i64) + 1;
                        let tid = tool_id.clone();

                        let opt_bg = if can_tap { t.surface_low } else { t.on_warn_container.with_alpha(0.10) };
                        let opt_fg = if can_tap { t.text } else { t.on_warn_container.with_alpha(0.55) };
                        let hover_bg = state_layer_hover(opt_fg, opt_bg);

                        let mut btn = apply_stateful_group_radii(
                            div()
                                .id(ElementId::Name(SharedString::from(format!("sopt-{qi}-{oi}"))))
                                .w_full()
                                .px(px(14.0))
                                .py(px(10.0))
                                .bg(opt_bg)
                                .text_color(opt_fg),
                            oi,
                            n_opts,
                            M3Shape::MD,
                            M3Shape::XS,
                        )
                        .flex()
                        .flex_col()
                        .gap(px(2.0))
                        .child(M3Type::BODY_MD.apply(div().font_weight(FontWeight::MEDIUM)).child(lbl))
                        .when(!desc.is_empty(), |el| {
                            el.child(M3Type::BODY_SM.apply(div().text_color(t.text_3)).child(desc))
                        });
                        if can_tap {
                            btn = btn.cursor_pointer().hover(move |s| s.bg(hover_bg)).on_click(cx.listener(
                                move |app, _, _, cx| {
                                    app.answer_session_option(pid, tid.clone(), option_1based, cx);
                                },
                            ));
                        }
                        opts_col = opts_col.child(btn);
                    }
                }
                let mut qcard = div()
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
                            .items_start()
                            .gap(px(12.0))
                            .child(shaped_badge(
                                shape_of(&title),
                                40.0,
                                t.warn,
                                t.on_warn,
                                Some((Icon::Question, 18.0)),
                                false,
                                phase_ms(&title),
                                app.freeze_motion,
                            ))
                            .child(
                                M3Type::TITLE_MD
                                    .apply(div().flex_1().min_w_0().text_color(t.on_warn_container))
                                    .child(qtxt.to_string()),
                            ),
                    )
                    .child(opts_col);
                if !can_tap {
                    qcard = qcard.child(
                        div()
                            .text_size(px(12.5))
                            .text_color(t.on_warn_container.with_alpha(0.8))
                            .child("Answer on the server"),
                    );
                }
                timeline = timeline.child(qcard);
            }
        }
    }

    let diff_bar = if matches!(detail.kind, DetailKind::Session(_)) {
        detail.diff.as_ref().and_then(|d| render_session_diff_bar(d, detail.diff_open, wide_margins, t, cx))
    } else {
        None
    };

    crate::smooth_scroll::track(crate::smooth_scroll::DETAIL, &app.detail_scroll);
    let detail_wheel_handle = app.detail_scroll.clone();
    let stl = div()
        .id("spage-scroll")
        .track_scroll(&app.detail_scroll)
        .on_scroll_wheel(cx.listener(move |app, ev, window, cx| {
            crate::smooth_scroll::on_wheel(crate::smooth_scroll::DETAIL, &detail_wheel_handle, ev, window, cx);
            app.sync_detail_scroll_pin(cx);
        }))
        .flex_1()
        .min_h_0()
        .mx(px(margin_x))
        .rounded_t(px(M3Shape::XL))
        .bg(t.surface_low)
        .overflow_y_scroll()
        .px(px(16.0))
        .pt(px(12.0))
        .pb(px(40.0))
        .flex()
        .flex_col()
        .child(timeline);

    // Floating `"Latest [N]"` `.sjump` pill when unpinned / scrolled up
    let show_jump = !detail.loading && (!app.is_detail_near_bottom() || detail.missed > 0);

    let typed_raw = app.detail_composer_input.read(cx).value().to_string();
    let empty_input = typed_raw.trim().is_empty() && detail.attachments.is_empty();
    let is_thread_open = matches!(detail.kind, DetailKind::Thread(_));
    let is_thread_or_draft = matches!(detail.kind, DetailKind::Thread(_) | DetailKind::DraftThread { .. });
    let slash_matches: Vec<_> = if is_thread_open
        && !detail.detail_slash_dismissed
        && let Some(prefix) = typed_raw.strip_prefix('/')
        && !prefix.chars().any(char::is_whitespace)
    {
        let p = prefix.to_ascii_lowercase();
        app.state.commands.iter().filter(|c| c.name.to_ascii_lowercase().starts_with(&p)).cloned().collect()
    } else {
        Vec::new()
    };

    let live_sess = match detail.kind {
        DetailKind::Session(pid) => app.state.sessions.iter().find(|s| s.pid == pid),
        _ => None,
    };
    let blocked_note = SeimeiApp::detail_blocked(detail, live_sess);

    let mut sfoot = div()
        .id("spage-foot")
        .occlude()
        .flex_none()
        .mx(px(margin_x))
        .mt(px(-28.0))
        .px(px(12.0))
        .pt(px(10.0))
        .pb(px(12.0))
        .rounded_t(px(M3Shape::XL))
        .bg(t.container)
        .flex()
        .flex_col()
        .gap(px(8.0))
        .capture_key_down(cx.listener(|app, ev: &KeyDownEvent, window, cx| {
            if app.handle_detail_slash_key(ev, window, cx) {
                cx.stop_propagation();
                return;
            }
            let m = ev.keystroke.modifiers;
            let cmd = m.control || m.platform;
            if cmd && !m.alt && ev.keystroke.key.eq_ignore_ascii_case("v") && app.paste_detail_clipboard_image(cx) {
                cx.stop_propagation();
            }
        }))
        .on_drop(cx.listener(|app, paths: &ExternalPaths, _, cx| {
            app.attach_detail_paths(paths.paths().to_vec(), cx);
        }));

    if let Some(note) = &blocked_note {
        sfoot = sfoot.child(
            div()
                .w_full()
                .max_w(px(720.0))
                .mx_auto()
                .px(px(12.0))
                .py(px(6.0))
                .rounded(px(M3Shape::MD))
                .bg(t.container_high)
                .text_size(px(12.5))
                .text_color(t.text_2)
                .child(note.clone()),
        );
    }

    if !slash_matches.is_empty() {
        let active_idx = detail.detail_slash_active.min(slash_matches.len().saturating_sub(1));
        let mut menu = div()
            .w_full()
            .max_w(px(720.0))
            .mx_auto()
            .p(px(6.0))
            .rounded(px(M3Shape::LG))
            .bg(t.container_high)
            .border_1()
            .border_color(t.outline_variant)
            .flex()
            .flex_col()
            .gap(px(2.0));
        for (ci, cmd) in slash_matches.into_iter().enumerate() {
            let name = cmd.name.clone();
            let args = cmd.args.clone();
            let has_args = !args.is_empty();
            let is_active = ci == active_idx;
            menu = menu.child(
                div()
                    .id(ElementId::Name(SharedString::from(format!("det-slash-{}", cmd.name))))
                    .w_full()
                    .px(px(12.0))
                    .py(px(8.0))
                    .rounded(px(M3Shape::MD))
                    .when(is_active, |el| el.bg(t.container_highest))
                    .flex()
                    .items_center()
                    .gap(px(10.0))
                    .cursor_pointer()
                    .hover(|s| s.bg(t.container_highest))
                    .on_click(cx.listener(move |app, _, window, cx| {
                        let fill = if has_args { format!("/{name} ") } else { format!("/{name}") };
                        app.detail_composer_input.update(cx, |i, cx| i.set_value(fill, cx));
                        if !has_args {
                            app.send_detail_message(window, cx);
                        }
                        cx.notify();
                    }))
                    .child(
                        div()
                            .font(mono_font())
                            .text_size(px(13.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(t.primary)
                            .child(format!("/{}", cmd.name)),
                    )
                    .when(!cmd.args.is_empty(), |el| {
                        el.child(div().font(mono_font()).text_size(px(12.0)).text_color(t.text_3).child(cmd.args))
                    })
                    .child(div().flex_1().text_size(px(12.5)).text_color(t.text_2).truncate().child(cmd.summary)),
            );
        }
        sfoot = sfoot.child(menu);
    }

    // Quote bar above composer for both reply quotes and DraftThread quotes (without cancel X on draft quote).
    if let Some(q) = &detail.quote {
        sfoot = sfoot.child(
            div()
                .w_full()
                .max_w(px(720.0))
                .mx_auto()
                .px(px(12.0))
                .py(px(6.0))
                .rounded(px(M3Shape::MD))
                .bg(t.container_high)
                .flex()
                .items_center()
                .gap(px(8.0))
                .child(icon(Icon::Reply, 15.0, t.text_3))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .text_size(px(12.5))
                        .text_color(t.text_2)
                        .truncate()
                        .child(q.preview.clone()),
                )
                .child(icon_btn("spage-quote-x", Icon::Close, 16.0, t.text_3).on_click(cx.listener(
                    |app, _, _, cx| {
                        if let Some(d) = &mut app.state.detail {
                            d.quote = None;
                        }
                        cx.notify();
                    },
                ))),
        );
    } else if let DetailKind::DraftThread { quote: Some(q) } = &detail.kind {
        sfoot = sfoot.child(
            div()
                .w_full()
                .max_w(px(720.0))
                .mx_auto()
                .px(px(12.0))
                .py(px(6.0))
                .rounded(px(M3Shape::MD))
                .bg(t.container_high)
                .flex()
                .items_center()
                .gap(px(8.0))
                .child(icon(Icon::Reply, 15.0, t.text_3))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .text_size(px(12.5))
                        .text_color(t.text_2)
                        .truncate()
                        .child(q.preview.clone()),
                ),
        );
    }

    // Attachment tray with 72x72 thumbnail tiles for images and pill chips for files
    if !detail.attachments.is_empty() {
        let mut tray = div().w_full().max_w(px(720.0)).mx_auto().flex().flex_wrap().items_end().gap(px(8.0));
        for (idx, a) in detail.attachments.iter().enumerate() {
            if a.image_b64.is_some() {
                tray = tray.child(
                    div()
                        .relative()
                        .size(px(72.0))
                        .rounded(px(M3Shape::MD))
                        .bg(t.container_high)
                        .border_1()
                        .border_color(t.outline_variant)
                        .flex()
                        .flex_col()
                        .items_center()
                        .justify_center()
                        .gap(px(4.0))
                        .p(px(4.0))
                        .child(icon(Icon::FileImage, 22.0, t.primary))
                        .child(
                            div()
                                .w_full()
                                .text_size(px(10.0))
                                .text_color(t.text_2)
                                .truncate()
                                .text_center()
                                .child(a.name.clone()),
                        )
                        .child(
                            div()
                                .id(ElementId::Name(SharedString::from(format!("spage-att-rm-{idx}"))))
                                .absolute()
                                .top(px(2.0))
                                .right(px(2.0))
                                .size(px(20.0))
                                .rounded_full()
                                .bg(t.surface_lowest.with_alpha(0.85))
                                .flex()
                                .items_center()
                                .justify_center()
                                .cursor_pointer()
                                .on_click(cx.listener(move |app, _, _, cx| {
                                    cx.stop_propagation();
                                    if let Some(d) = &mut app.state.detail
                                        && idx < d.attachments.len()
                                    {
                                        d.attachments.remove(idx);
                                    }
                                    cx.notify();
                                }))
                                .child(icon(Icon::Close, 12.0, t.text)),
                        ),
                );
            } else {
                tray = tray.child(
                    div()
                        .px(px(10.0))
                        .py(px(5.0))
                        .rounded_full()
                        .bg(t.container_high)
                        .flex()
                        .items_center()
                        .gap(px(6.0))
                        .child(icon(Icon::FileDoc, 14.0, t.text_3))
                        .child(div().text_size(px(12.5)).text_color(t.text).child(a.name.clone()))
                        .child(
                            div()
                                .id(ElementId::Name(SharedString::from(format!("spage-att-rm-{idx}"))))
                                .cursor_pointer()
                                .on_click(cx.listener(move |app, _, _, cx| {
                                    if let Some(d) = &mut app.state.detail
                                        && idx < d.attachments.len()
                                    {
                                        d.attachments.remove(idx);
                                    }
                                    cx.notify();
                                }))
                                .child(icon(Icon::Close, 14.0, t.text_3)),
                        ),
                );
            }
        }
        sfoot = sfoot.child(tray);
    }

    if is_read_only {
        // Promoted thread disabled composer row
        sfoot = sfoot.child(
            div()
                .w_full()
                .max_w(px(720.0))
                .mx_auto()
                .h(px(52.0))
                .px(px(18.0))
                .rounded(px(28.0))
                .bg(t.container_high)
                .opacity(0.6)
                .flex()
                .items_center()
                .child(div().text_size(px(14.0)).text_color(t.text_3).child("Now a shikigami")),
        );
    } else if blocked_note.is_none() {
        let mut field = div()
            .flex_1()
            .min_w_0()
            .min_h(px(52.0))
            .rounded(px(28.0))
            .bg(t.container_high)
            .flex()
            .items_end()
            .pl(px(4.0))
            .pr(px(8.0))
            .child(
                icon_btn_titled("spage-attach", Icon::Attach, 22.0, t.text_3, "Attach files", t)
                    .on_click(cx.listener(|app, _, _, cx| app.pick_detail_attachments(cx))),
            )
            .child(div().flex_1().min_w_0().py(px(14.0)).child(app.detail_composer_input.clone()));
        // Restrict `#spage` dictation mic to Side Threads and Drafts
        if app.state.asr_enabled && is_thread_or_draft {
            let mic_color = if app.state.dictating { t.error } else { t.text_3 };
            field = field.child(
                icon_btn_titled("spage-mic", Icon::Mic, 20.0, mic_color, "Dictate", t)
                    .on_click(cx.listener(|app, _, _, cx| app.toggle_dictation(cx))),
            );
        }

        // Keep Stop visible whenever `can_stop`, alongside Send whenever typing
        let mut row = div().w_full().max_w(px(720.0)).mx_auto().flex().items_end().gap(px(8.0)).child(field);
        if !can_stop || !empty_input {
            row = row.child(
                div()
                    .id("spage-send")
                    .size(px(52.0))
                    .flex_none()
                    .rounded_full()
                    .bg(if empty_input { t.text.with_alpha(0.12) } else { t.primary })
                    .flex()
                    .items_center()
                    .justify_center()
                    .when(!empty_input, |el| {
                        el.cursor_pointer()
                            .on_click(cx.listener(|app, _, window, cx| app.send_detail_message(window, cx)))
                    })
                    .child(icon(Icon::Send, 20.0, if empty_input { t.text.with_alpha(0.38) } else { t.on_primary })),
            );
        }
        if can_stop {
            let stopping = detail.stop_pending;
            let sq: AnyElement = if stopping && !reduced && !app.freeze_motion {
                div()
                    .size(px(14.0))
                    .rounded(px(3.0))
                    .bg(t.on_primary_container)
                    .with_animation("spage-stopping-sq", pulse_repeat_animation(1000), |el, delta| {
                        el.opacity(pulse_opacity(delta))
                    })
                    .into_any_element()
            } else {
                div().size(px(14.0)).rounded(px(3.0)).bg(t.on_primary_container).into_any_element()
            };
            let stop_hover = state_layer_hover(t.on_primary_container, t.primary_container);
            let mut stop_btn = div()
                .id("spage-stop")
                .size(px(52.0))
                .flex_none()
                .rounded(px(M3Shape::LG))
                .bg(t.primary_container)
                .flex()
                .items_center()
                .justify_center()
                .when(stopping, |el| el.opacity(0.55))
                .child(sq);
            if !stopping {
                stop_btn = stop_btn
                    .cursor_pointer()
                    .hover(move |s| s.bg(stop_hover))
                    .active(move |s| if reduced { s } else { s.rounded(px(M3Shape::MD)) })
                    .on_click(cx.listener(|app, _, _, cx| app.stop_detail(cx)));
            }
            if !reduced {
                stop_btn = stop_btn.transitions(|tr| tr.rounded(spatial_fast()).bg(effects_fast()));
            }
            let stop_el = stop_btn.with_animation("spage-stop-in", stop_in_animation(reduced), move |el, delta| {
                if reduced {
                    el
                } else {
                    let r = 26.0 + (M3Shape::LG - 26.0) * delta.clamp(0.0, 1.0);
                    el.rounded(px(r))
                }
            });
            row = row.child(stop_el);
        }
        sfoot = sfoot.child(row);
    }

    let detail_enter_key = match &detail.kind {
        DetailKind::Worker(id) => format!("spage-enter-w-{id}"),
        DetailKind::Thread(id) => format!("spage-enter-t-{id}"),
        DetailKind::Session(pid) => format!("spage-enter-s-{pid}"),
        DetailKind::DraftThread { .. } => "spage-enter-draft".into(),
    };
    let mut jump_btn = div()
        .id("spage-jump-latest")
        .h(px(36.0))
        .px(px(14.0))
        .rounded(px(18.0))
        .bg(t.container_high)
        .border_1()
        .border_color(t.outline_variant)
        .shadow_md()
        .flex()
        .items_center()
        .gap(px(6.0))
        .cursor_pointer()
        .hover(move |s| s.bg(state_layer_hover(t.text, t.container_high)))
        .active(move |s| {
            let s = s.bg(state_layer_press(t.text, t.container_high));
            if reduced { s } else { s.rounded(px(M3Shape::MD)) }
        })
        .on_click(cx.listener(|app, _, _, cx| app.jump_detail_to_latest(cx)))
        .child(icon(Icon::ChevronDown, 16.0, t.text))
        .child(M3Type::LABEL_LG.apply(div().text_color(t.text)).child("Latest"))
        .when(detail.missed > 0, |b| b.child(count_badge(detail.missed as u32, false, t)));
    if !reduced {
        jump_btn = jump_btn.transitions(|tr| tr.bg(effects_fast()).rounded(spatial_fast()));
    }

    let page = div()
        .relative()
        .size_full()
        .bg(t.surface)
        .flex()
        .flex_col()
        .child(sbar)
        .when_some(arch_banner, |el, b| el.child(b))
        .when_some(diff_bar, |el, db| el.child(db))
        .child(stl)
        .when(show_jump, |el| {
            el.child(div().absolute().bottom(px(96.0)).right(px(36.0)).child(jump_btn).with_animation(
                "spage-jump-in",
                fade_in_fast_animation(reduced),
                move |d, delta| {
                    if reduced {
                        d
                    } else {
                        let v = delta.clamp(0.0, 1.0);
                        d.opacity(v).mb(px(-6.0 * (1.0 - v)))
                    }
                },
            ))
        })
        .child(sfoot)
        .with_animation(
            ElementId::Name(SharedString::from(detail_enter_key)),
            fade_in_fast_animation(reduced),
            move |el, delta| {
                if reduced {
                    el
                } else {
                    let v = delta.clamp(0.0, 1.0);
                    el.opacity(v).mt(px((1.0 - v) * 10.0))
                }
            },
        );

    div().absolute().inset_0().occlude().child(page)
}

fn render_question_card(name: &str, question: &str, key: &str, t: &SeimeiTheme, freeze_motion: bool) -> Div {
    div()
        .w_full()
        .p(px(16.0))
        .rounded(px(M3Shape::XL))
        .bg(t.warn_container)
        .flex()
        .items_start()
        .gap(px(12.0))
        .child(shaped_badge(
            shape_of(name),
            40.0,
            t.warn,
            t.on_warn,
            Some((Icon::Question, 20.0)),
            false,
            phase_ms(name),
            freeze_motion,
        ))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .text_size(px(16.0))
                .line_height(px(24.0))
                .font_weight(FontWeight::MEDIUM)
                .text_color(t.on_warn_container)
                .child(render_selectable_text(
                    question.to_string(),
                    key.to_string(),
                    t.on_warn_container.with_alpha(0.24),
                )),
        )
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn collect_agent_rows_splits_live_and_historical_workers_and_sorts_newest_first() {
        let live = vec![WorkerInfo {
            id: "w1".into(),
            name: "alpha".into(),
            state: "running".into(),
            project: Some("seimei".into()),
            context_pct: Some(55.0),
            updated: 500.0,
            ..Default::default()
        }];
        let all = vec![
            WorkerInfo {
                id: "w1".into(),
                name: "alpha".into(),
                state: "running".into(),
                project: None,
                updated: 500.0,
                ..Default::default()
            },
            WorkerInfo {
                id: "w2".into(),
                name: "beta".into(),
                state: "done".into(),
                summary: Some("All done".into()),
                updated: 200.0,
                ..Default::default()
            },
            WorkerInfo {
                id: "w4".into(),
                name: "delta".into(),
                state: "done".into(),
                summary: Some("Newer done".into()),
                updated: 400.0,
                ..Default::default()
            },
            WorkerInfo {
                id: "w3".into(),
                name: "gamma".into(),
                state: "done".into(),
                archived: true,
                updated: 100.0,
                ..Default::default()
            },
            // Active archived worker must not be counted in archived_count
            WorkerInfo {
                id: "w5".into(),
                name: "active-arch".into(),
                state: "running".into(),
                archived: true,
                updated: 600.0,
                ..Default::default()
            },
        ];

        let prefs = UiPrefs::default();
        let (rows, arch_count) = collect_agent_rows(&live, &all, &[], &prefs, false, 1000.0);
        assert_eq!(arch_count, 1);
        assert_eq!(rows.len(), 3);
        assert_eq!(rows[0].name, "alpha");
        assert_eq!(rows[0].project, "seimei");
        assert_eq!(rows[1].name, "delta");
        assert_eq!(rows[2].name, "beta");

        let (arch_rows, _) = collect_agent_rows(&live, &all, &[], &prefs, true, 1000.0);
        assert_eq!(arch_rows.len(), 1);
        assert_eq!(arch_rows[0].name, "gamma");
    }

    #[test]
    fn build_detail_timeline_pairs_tool_results_and_groups_activity() {
        let events = vec![
            EventRecord::from_value(json!({"id": 1, "t": 100.0, "type": "user", "text": "run tests"})).unwrap(),
            EventRecord::from_value(json!({"id": 2, "t": 101.0, "type": "reasoning", "text": "checking cargo"}))
                .unwrap(),
            EventRecord::from_value(
                json!({"id": 3, "t": 102.0, "type": "tool", "tool_id": "t1", "name": "Bash", "command": "cargo test"}),
            )
            .unwrap(),
            EventRecord::from_value(
                json!({"id": 4, "t": 103.0, "type": "tool_result", "tool_id": "t1", "output": "ok 42 passed"}),
            )
            .unwrap(),
            EventRecord::from_value(json!({"id": 5, "t": 104.0, "type": "assistant", "text": "All green."})).unwrap(),
        ];
        let items = build_detail_timeline(&events, 105.0);
        // Day + User + Activity(2 steps) + Assistant = 4 items
        assert_eq!(items.len(), 4);
        match &items[2] {
            DetailTimelineItem::Activity { steps, .. } => {
                assert_eq!(steps.len(), 2);
                assert!(steps[0].is_reasoning);
                assert_eq!(steps[1].command, "cargo test");
                assert_eq!(steps[1].output, "ok 42 passed");
            }
            _ => panic!("expected Activity group"),
        }
    }

    #[test]
    fn build_detail_timeline_folds_update_events_into_activity_thoughts() {
        // acp:vibe worker JSONL emits {"type":"update","text":...} thinking blocks.
        // These must fold into the collapsible Activity group, not render as messages.
        let events = vec![
            EventRecord::from_value(json!({"id": 1, "t": 100.0, "type": "user", "text": "do the thing"})).unwrap(),
            EventRecord::from_value(json!({"id": 2, "t": 101.0, "type": "update", "text": "reading files"})).unwrap(),
            EventRecord::from_value(json!({"id": 3, "t": 102.0, "type": "update", "text": "planning changes"}))
                .unwrap(),
            EventRecord::from_value(
                json!({"id": 4, "t": 103.0, "type": "tool", "tool_id": "t1", "name": "Bash", "command": "ls"}),
            )
            .unwrap(),
            EventRecord::from_value(json!({"id": 5, "t": 104.0, "type": "update", "text": "   "})).unwrap(),
            EventRecord::from_value(json!({"id": 6, "t": 105.0, "type": "reasoning", "text": "almost done"})).unwrap(),
            EventRecord::from_value(json!({"id": 7, "t": 106.0, "type": "assistant", "text": "Done."})).unwrap(),
        ];
        let items = build_detail_timeline(&events, 107.0);
        // Day + User + Activity(4 thought/tool steps) + Assistant = 4 items.
        // The empty update (id 5) is skipped; update+reasoning+tool all fold together.
        assert_eq!(items.len(), 4, "items: {items:?}");
        match &items[2] {
            DetailTimelineItem::Activity { steps, .. } => {
                assert_eq!(steps.len(), 4);
                assert!(steps[0].is_reasoning);
                assert_eq!(steps[0].summary, "reading files");
                assert!(steps[1].is_reasoning);
                assert_eq!(steps[1].summary, "planning changes");
                assert!(!steps[2].is_reasoning);
                assert_eq!(steps[2].command, "ls");
                assert!(steps[3].is_reasoning);
                assert_eq!(steps[3].summary, "almost done");
            }
            other => panic!("expected Activity group, got {other:?}"),
        }
    }

    #[test]
    fn build_detail_timeline_update_only_events_form_own_activity() {
        // A turn with only update events (no tools) still gets a collapsible group.
        let events = vec![
            EventRecord::from_value(json!({"id": 1, "t": 100.0, "type": "update", "text": "thinking..."})).unwrap(),
            EventRecord::from_value(json!({"id": 2, "t": 101.0, "type": "update", "text": "still thinking"})).unwrap(),
        ];
        let items = build_detail_timeline(&events, 102.0);
        assert_eq!(items.len(), 2); // Day + Activity
        match &items[1] {
            DetailTimelineItem::Activity { steps, .. } => {
                assert_eq!(steps.len(), 2);
                assert!(steps.iter().all(|s| s.is_reasoning));
            }
            other => panic!("expected Activity group, got {other:?}"),
        }
    }

    #[test]
    fn parse_diff_summary_counts_ui_files_and_truncation() {
        let diff = json!({
            "branch": "main",
            "total_files": 4,
            "total_additions": 30,
            "total_deletions": 12,
            "ui_files_changed": ["web/app.js"],
            "ui_files_truncated": 1,
            "truncated_files": 2,
            "files": [
                {"path": "web/app.js", "additions": 20, "deletions": 5, "binary": false},
                {"path": "logo.png", "additions": 0, "deletions": 0, "binary": true}
            ]
        });
        let stats = parse_diff_summary(&diff).unwrap();
        assert_eq!(stats.branch, "main");
        assert_eq!(stats.total_files, 4);
        assert_eq!(stats.total_additions, 30);
        assert_eq!(stats.total_deletions, 12);
        assert_eq!(stats.ui_total, 2);
        assert_eq!(stats.truncated_files, 2);
        assert!(stats.ui_set.contains("web/app.js"));
        assert!(parse_diff_summary(&json!({"total_files": 0})).is_none());
    }

    #[test]
    fn event_stable_key_preserves_string_session_ids() {
        let ev = EventRecord::from_value(json!({"id": "t3:0", "type": "assistant", "text": "ok"})).unwrap();
        assert_eq!(ev.id, 0);
        assert_eq!(event_stable_key(&ev, 7), "t3:0");
    }

    #[test]
    fn detail_hop_events_classify_and_stay_event_items() {
        let ev = |v: serde_json::Value| EventRecord::from_value(v).expect("valid event");
        let peer = ev(json!({
            "id": 2, "type": "peer_message", "t": 101.0, "from_worker": "w1", "from_name": "alice",
            "to_worker": "w2", "to_name": "bob", "hop": 1, "cap": 6, "text": "ping",
        }));
        let chan = ev(json!({
            "id": 3, "type": "channel_message", "t": 102.0, "channel": "general",
            "from_worker": "w1", "from_name": "alice", "recipients": ["bob"], "hop": 1, "cap": 20, "text": "notes",
        }));
        let delivered = ev(json!({
            "id": 4, "type": "user", "t": 103.0, "from_worker": "w1", "from_name": "alice",
            "peer_hop": 1, "peer_cap": 6, "text": "[from peer alice]\nhello back",
        }));
        let plain_user = ev(json!({"id": 1, "type": "user", "t": 100.0, "text": "hi"}));
        let assistant = ev(json!({"id": 5, "type": "assistant", "t": 104.0, "text": "answer"}));

        assert!(is_detail_hop_event(&peer));
        assert!(is_detail_hop_event(&chan));
        assert!(is_detail_hop_event(&delivered));
        assert!(!is_detail_hop_event(&plain_user));
        assert!(!is_detail_hop_event(&assistant));

        // The detail timeline keeps hop events as Event items so the render arm sees them,
        // and hop_parts derives the pill fields the renderer shows.
        let parts = chat_view::timeline::hop_parts(&peer);
        assert_eq!((parts.from.as_str(), parts.to.as_str()), ("alice", "bob"));
        assert_eq!((parts.hop, parts.cap), (1, 6));
        let delivered_parts = chat_view::timeline::hop_parts(&delivered);
        assert_eq!(delivered_parts.text, "hello back");

        let events = vec![plain_user, peer, chan, delivered, assistant];
        let items = build_detail_timeline(&events, 200.0);
        let event_indices: Vec<usize> = items
            .iter()
            .filter_map(|it| match it {
                DetailTimelineItem::Event(i) => Some(*i),
                _ => None,
            })
            .collect();
        assert_eq!(event_indices, vec![0, 1, 2, 3, 4]);
    }
}
