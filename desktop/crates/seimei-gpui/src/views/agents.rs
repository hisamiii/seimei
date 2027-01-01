//! Agents list (Needs you / Working / Idle / Finished / Archived) and `#spage` detail view.
//! Visual layout matches docs/screenshots/agents.png, agents-desktop-dark.png, and agent-detail-desktop-dark.png.

use std::collections::{HashMap, HashSet};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::sync::{Arc, Mutex, OnceLock};

use gpui::prelude::*;
use gpui::{
    AnimationExt, AnyElement, Context, Div, ElementId, ExternalPaths, FontWeight, KeyDownEvent, MouseButton,
    SharedString, Stateful, div, px,
};
use seimei_client::cache::UiPrefs;
use seimei_client::format::{
    ago, clock_local, day_key, day_label, doing_phrase, elapsed_compact, home_path, human_effort, human_model,
    now_secs, phase_ms, shape_of, short_elapsed, when_local, worker_state_text,
};
use seimei_client::models::{EventRecord, UserSessionInfo, WorkerInfo, doing_line, session_doing_line};
use serde_json::Value;

use crate::app::SeimeiApp;
use crate::app::header::spage_back_badge;
use crate::assets::{Icon, icon};
use crate::components::markdown::{render_markdown, render_selectable_text};
use crate::components::widgets::{
    StyledExt, apply_stateful_group_radii, composer_dock_shell, composer_field_shell, composer_send_button,
    composer_stop_button, connected_segmented_button, count_badge, empty_state, focus_ring_style, icon_btn,
    icon_btn_titled, tonal_action_btn, tonal_pill,
};
use crate::motion::{
    effects_fast, fade_in_fast_animation, is_reduced_motion, pulse_opacity, pulse_repeat_animation, spatial_fast,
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
    workspace_id: String,
    workspace_name: String,
    cohort: String,
    line: String,
    card: String,
    question: String,
    summary: String,
    doing: Option<Value>,
    cwd: String,
    role: String,
    parent_id: String,
    state: &'static str,
    end: String,
    bad: bool,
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
    let pick = |field: fn(&WorkerInfo) -> Option<&str>| -> String {
        let value = field(w).or_else(|| live.and_then(field)).unwrap_or("");
        value.to_string()
    };
    let card = pick(|x| x.card.as_deref()).trim().to_string();
    let st = match w.state.as_str() {
        "asking" => "ask",
        "running" | "starting" => "work",
        "blocked" => "blocked",
        "idle" => "idle",
        _ => "done",
    };
    let st = if !card.is_empty() { "ask" } else { st };
    let since = if w.updated > 0.0 { w.updated } else { w.created };
    // Strict state-based status lines (): never display stale `w.question` when not asking.
    let line = match st {
        "ask" => w
            .question
            .as_deref()
            .filter(|s| !s.is_empty())
            .or_else(|| live.and_then(|l| l.question.as_deref()).filter(|s| !s.is_empty()))
            .or_else(|| (!card.is_empty()).then_some(card.as_str()))
            .map(String::from)
            .unwrap_or_else(|| "Needs you".into()),
        "blocked" => w
            .question
            .as_deref()
            .filter(|s| !s.is_empty())
            .or_else(|| live.and_then(|l| l.question.as_deref()).filter(|s| !s.is_empty()))
            .or_else(|| (!card.is_empty()).then_some(card.as_str()))
            .or_else(|| w.summary.as_deref().filter(|s| !s.is_empty()))
            .map(String::from)
            .unwrap_or_else(|| "Blocked".into()),
        "work" => {
            doing_line(w.doing.as_ref()).or_else(|| live.and_then(|l| doing_line(l.doing.as_ref()))).unwrap_or_else(
                || if w.state == "starting" { "Starting".into() } else { worker_state_text(&w.state, since, now) },
            )
        }
        "idle" => w
            .summary
            .as_deref()
            .filter(|s| !s.is_empty())
            .or_else(|| live.and_then(|l| l.summary.as_deref()).filter(|s| !s.is_empty()))
            .map(String::from)
            .unwrap_or_else(|| "Idle".into()),
        _ => w
            .summary
            .as_deref()
            .filter(|s| !s.is_empty())
            .map(String::from)
            .unwrap_or_else(|| worker_state_text(&w.state, since, now)),
    };
    let raw_proj = w.project.clone().or_else(|| live.and_then(|l| l.project.clone())).unwrap_or_default();
    let project = if raw_proj == w.name { String::new() } else { raw_proj };
    let bad = w.state == "failed";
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
        workspace_id: pick(|x| x.workspace_id.as_deref()),
        workspace_name: pick(|x| x.workspace_name.as_deref()),
        cohort: pick(|x| x.cohort.as_deref()),
        line,
        card: card.clone(),
        question: pick(|x| x.question.as_deref()),
        summary: pick(|x| x.summary.as_deref()),
        doing: w.doing.clone().or_else(|| live.and_then(|l| l.doing.clone())),
        cwd: pick(|x| x.cwd.as_deref()),
        role: pick(|x| x.role.as_deref()),
        parent_id: pick(|x| x.parent_id.as_deref()),
        state: st,
        end: w.state.clone(),
        bad,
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
    let is_arch_worker = |w: &WorkerInfo| {
        w.archived && !matches!(w.state.as_str(), "released" | "starting" | "running" | "asking" | "blocked")
    };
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
            if matches!(w.state.as_str(), "asking" | "running" | "starting" | "blocked") {
                active_ids.insert(w.id.as_str());
                items.push(worker_to_row(w, &live_by_id, now));
            }
        }
        for w in hist_workers {
            if w.state == "released" || w.archived || active_ids.contains(w.id.as_str()) {
                continue;
            }
            if matches!(w.state.as_str(), "asking" | "running" | "starting" | "blocked") {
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
        let ask_text = s.waiting_text.clone().or_else(|| s.ask.clone()).unwrap_or_default();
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
            workspace_id: String::new(),
            workspace_name: String::new(),
            cohort: String::new(),
            line,
            card: String::new(),
            question: ask_text,
            summary: s.line.clone().unwrap_or_default(),
            doing: s.doing.clone(),
            cwd: s.cwd.clone().unwrap_or_default(),
            role: String::new(),
            parent_id: String::new(),
            state: st,
            end: s.state.clone(),
            bad: false,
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

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct AgentHealth {
    ask: usize,
    failed: usize,
    run: usize,
    idle: usize,
    done: usize,
}

fn agent_rank(item: &AgentRowData) -> u8 {
    if item.state == "ask" || item.state == "blocked" || !item.card.is_empty() {
        0
    } else if item.bad {
        1
    } else if item.state == "work" {
        2
    } else if item.state == "idle" {
        3
    } else {
        4
    }
}

fn agent_order(a: &AgentRowData, b: &AgentRowData) -> std::cmp::Ordering {
    let (ra, rb) = (agent_rank(a), agent_rank(b));
    match ra.cmp(&rb) {
        std::cmp::Ordering::Equal => {
            if ra == 0 {
                a.since.total_cmp(&b.since)
            } else {
                b.since.total_cmp(&a.since)
            }
        }
        other => other,
    }
}

fn agent_health<'a>(rows: impl IntoIterator<Item = &'a AgentRowData>) -> AgentHealth {
    let mut hc = AgentHealth::default();
    for item in rows {
        if item.state == "ask" || item.state == "blocked" || !item.card.is_empty() {
            hc.ask += 1;
        } else if item.bad {
            hc.failed += 1;
        } else if item.state == "work" {
            hc.run += 1;
        } else if item.state == "idle" {
            hc.idle += 1;
        } else {
            hc.done += 1;
        }
    }
    hc
}

fn agent_tree<'a>(rows: &[&'a AgentRowData]) -> (Vec<&'a AgentRowData>, HashMap<String, Vec<&'a AgentRowData>>) {
    let mut by_id: HashMap<&str, &AgentRowData> = HashMap::new();
    for item in rows {
        if let Some(id) = item.worker_id.as_deref().filter(|s| !s.is_empty()) {
            by_id.insert(id, item);
        }
    }
    let mut parent_of: HashMap<String, String> = HashMap::new();
    for item in rows {
        if item.parent_id.is_empty() {
            continue;
        }
        let mut parent = by_id.get(item.parent_id.as_str()).copied();
        let mut guard = 0;
        while let Some(candidate) = parent {
            if candidate.key == item.key || guard > 32 {
                parent = None;
                break;
            }
            if candidate.parent_id.is_empty() {
                break;
            }
            match by_id.get(candidate.parent_id.as_str()).copied() {
                Some(next) if next.key != candidate.key => {
                    parent = Some(next);
                    guard += 1;
                }
                _ => break,
            }
        }
        if let Some(parent) = parent {
            parent_of.insert(item.key.clone(), parent.key.clone());
        }
    }
    let mut children: HashMap<String, Vec<&'a AgentRowData>> = HashMap::new();
    for item in rows {
        if let Some(pid) = parent_of.get(&item.key) {
            children.entry(pid.clone()).or_default().push(item);
        }
    }
    let roots = rows.iter().copied().filter(|item| !parent_of.contains_key(&item.key)).collect();
    (roots, children)
}

fn view_normalized(view: &str) -> &'static str {
    match view {
        "swarm" => "swarm",
        "status" => "status",
        _ => "project",
    }
}

fn group_name_for(item: &AgentRowData, view: &str) -> String {
    let first = |values: [&str; 4]| -> Option<String> {
        values.into_iter().map(str::trim).find(|s| !s.is_empty()).map(String::from)
    };
    if view == "swarm" {
        first([item.cohort.as_str(), item.workspace_name.as_str(), item.workspace_id.as_str(), item.project.as_str()])
            .unwrap_or_else(|| "General".into())
    } else {
        first(["", item.workspace_name.as_str(), item.project.as_str(), ""]).unwrap_or_else(|| "General".into())
    }
}

fn group_title(view: &str, name: &str) -> String {
    if view == "swarm" && !name.starts_with('#') { format!("#{name}") } else { name.to_string() }
}

struct AgentGroupData<'a> {
    title: String,
    rows: Vec<&'a AgentRowData>,
}

fn group_rank(rows: &[&AgentRowData]) -> u8 {
    let hc = agent_health(rows.iter().copied());
    if hc.ask > 0 {
        0
    } else if hc.failed > 0 {
        1
    } else if hc.run > 0 {
        2
    } else if hc.idle > 0 {
        3
    } else {
        4
    }
}

fn group_oldest_ask(rows: &[&AgentRowData]) -> f64 {
    rows.iter()
        .filter(|r| r.state == "ask" || r.state == "blocked" || !r.card.is_empty())
        .map(|r| r.since)
        .fold(f64::INFINITY, f64::min)
}

fn group_latest(rows: &[&AgentRowData]) -> f64 {
    rows.iter().map(|r| r.since).fold(0.0_f64, f64::max)
}

fn build_agent_groups<'a>(all: &[&'a AgentRowData], view: &str) -> Vec<AgentGroupData<'a>> {
    let mut groups: Vec<(String, Vec<&'a AgentRowData>)> = Vec::new();
    for item in all {
        let name = group_name_for(item, view);
        if let Some((_, rows)) = groups.iter_mut().find(|(n, _)| n == &name) {
            rows.push(item);
        } else {
            groups.push((name, vec![item]));
        }
    }
    for (_, rows) in &mut groups {
        rows.sort_by(|a, b| agent_order(a, b));
    }
    groups.sort_by(|(na, ra), (nb, rb)| {
        let rank = group_rank(ra).cmp(&group_rank(rb));
        let general = (na == "General").cmp(&(nb == "General"));
        rank.then(general).then_with(|| {
            if group_rank(ra) == 0 {
                group_oldest_ask(ra).total_cmp(&group_oldest_ask(rb))
            } else {
                group_latest(rb).total_cmp(&group_latest(ra))
            }
        })
    });
    groups.into_iter().map(|(name, rows)| AgentGroupData { title: group_title(view, &name), rows }).collect()
}

fn group_is_open(app: &SeimeiApp, view: &str, title: &str, rows: &[&AgentRowData]) -> bool {
    let key = format!("{view}:{title}");
    if let Some(open) = app.state.agents_collapsed.get(&key) {
        return *open;
    }
    let hc = agent_health(rows.iter().copied());
    hc.ask > 0 || hc.failed > 0
}

#[derive(Clone, Debug)]
pub(crate) struct TriageRow {
    pub key: String,
    pub is_worker: bool,
    pub worker_id: Option<String>,
    pub session_pid: Option<u64>,
    pub parent_id: String,
    pub state: &'static str,
    pub bad: bool,
    pub quiet: bool,
    pub role: String,
}

impl TriageRow {
    fn from_row(item: &AgentRowData) -> Self {
        TriageRow {
            key: item.key.clone(),
            is_worker: item.is_worker,
            worker_id: item.worker_id.clone(),
            session_pid: item.session_pid,
            parent_id: item.parent_id.clone(),
            state: item.state,
            bad: item.bad,
            quiet: item.quiet,
            role: item.role.clone(),
        }
    }
}

/// Ordered visible rows for keyboard triage (`j`/`k`) in the current Agents view.
pub(crate) fn triage_rows(app: &SeimeiApp) -> Vec<TriageRow> {
    if app.state.agents_show_archived {
        return Vec::new();
    }
    let now = now_secs();
    let (rows, _) =
        collect_agent_rows(&app.state.workers, &app.state.workers_all, &app.state.sessions, &app.prefs, false, now);
    let mut all: Vec<&AgentRowData> = rows.iter().collect();
    all.sort_by(|a, b| agent_order(a, b));
    let view = view_normalized(&app.state.agents_view);
    if view == "status" {
        return all.iter().map(|r| TriageRow::from_row(r)).collect();
    }
    let mut out = Vec::new();
    for group in build_agent_groups(&all, view) {
        if !group_is_open(app, view, &group.title, &group.rows) {
            continue;
        }
        let (roots, children) = agent_tree(&group.rows);
        for root in roots {
            out.push(TriageRow::from_row(root));
            if let Some(kids) = children.get(&root.key) {
                for kid in kids {
                    out.push(TriageRow::from_row(kid));
                }
            }
        }
    }
    out
}

fn render_health_pills(rows: &[&AgentRowData], t: &SeimeiTheme) -> Div {
    let hc = agent_health(rows.iter().copied());
    let mut wrap = div().flex().flex_wrap().gap(px(4.0));
    let defs = [
        (hc.ask, "ask", t.warn_container, t.on_warn_container),
        (hc.failed, "fail", t.error_container, t.on_error_container),
        (hc.run, "run", t.primary_container, t.on_primary_container),
        (hc.idle, "idle", t.container_high, t.text_3),
        (hc.done, "ok", t.ok_container, t.on_ok_container),
    ];
    for (n, label, bg, fg) in defs {
        if n == 0 {
            continue;
        }
        wrap = wrap.child(
            div()
                .min_h(px(20.0))
                .px(px(8.0))
                .py(px(1.0))
                .rounded_full()
                .bg(bg)
                .font(tabular_font())
                .text_size(px(11.0))
                .line_height(px(14.0))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(fg)
                .child(format!("{n} {label}")),
        );
    }
    wrap
}

fn render_health_strip(rows: &[&AgentRowData], t: &SeimeiTheme) -> Div {
    let hc = agent_health(rows.iter().copied());
    let mut bar = div()
        .w_full()
        .max_w(px(720.0))
        .h(px(4.0))
        .rounded(px(2.0))
        .bg(t.container_high)
        .flex()
        .gap(px(2.0))
        .overflow_hidden();
    let segs = [
        (hc.ask as f32, t.warn),
        (hc.failed as f32, t.error),
        (hc.run as f32, t.primary),
        (hc.idle as f32, t.outline_variant),
        (hc.done as f32, t.ok),
    ];
    for (n, color) in segs {
        if n > 0.0 {
            bar = bar.child(div().h_full().min_w(px(2.0)).rounded(px(2.0)).bg(color).flex_grow(n));
        }
    }
    bar
}

fn agent_state_label(item: &AgentRowData) -> &'static str {
    if item.state == "ask" {
        return "Needs you";
    }
    if item.state == "blocked" {
        return "Blocked";
    }
    match item.end.as_str() {
        "asking" => "Needs you",
        "blocked" => "Blocked",
        "running" | "working" => "Running",
        "starting" => "Starting",
        "failed" => "Failed",
        "stopped" => "Stopped",
        "interrupted" => "Interrupted",
        "done" => "Done",
        "idle" => "Idle",
        "released" | "laptop" => "In terminal",
        "summoned" => "Summoned",
        _ => "Done",
    }
}

fn peek_action_btn(id: String, label: &str, t: &SeimeiTheme) -> Stateful<Div> {
    let bg = t.tonal;
    let fg = t.on_tonal;
    let hover = state_layer_hover(fg, bg);
    let press = state_layer_press(fg, bg);
    div()
        .id(ElementId::Name(SharedString::from(id)))
        .min_h(px(36.0))
        .px(px(14.0))
        .rounded(px(18.0))
        .bg(bg)
        .row(6.0)
        .cursor_pointer()
        .hover(move |s| s.bg(hover))
        .active(move |s| s.bg(press))
        .child(M3Type::LABEL_MD.apply(div().text_color(fg).font_weight(FontWeight::MEDIUM)).child(label.to_string()))
}

fn render_agent_peek(
    _app: &SeimeiApp,
    item: &AgentRowData,
    now: f64,
    t: &SeimeiTheme,
    cx: &mut Context<SeimeiApp>,
) -> Div {
    let state_bg = if item.bad {
        t.error_container
    } else if item.state == "ask" || item.state == "blocked" {
        t.warn_container
    } else if item.state == "work" {
        t.primary_container
    } else if item.state == "idle" {
        t.container_high
    } else {
        t.ok_container
    };
    let state_fg = if item.bad {
        t.on_error_container
    } else if item.state == "ask" || item.state == "blocked" {
        t.on_warn_container
    } else if item.state == "work" {
        t.on_primary_container
    } else if item.state == "idle" {
        t.text_3
    } else {
        t.on_ok_container
    };
    let mut panel = div()
        .mx(px(54.0))
        .mb(px(12.0))
        .p(px(10.0))
        .rounded(px(12.0))
        .bg(t.container_high)
        .flex()
        .flex_col()
        .gap(px(6.0))
        .child(
            div()
                .w_full()
                .row(8.0)
                .child(
                    div()
                        .flex_none()
                        .px(px(8.0))
                        .py(px(1.0))
                        .rounded_full()
                        .bg(state_bg)
                        .text_size(px(11.0))
                        .line_height(px(14.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(state_fg)
                        .child(agent_state_label(item)),
                )
                .child(div().flex_1())
                .when(item.since > 0.0, |el| {
                    el.child(
                        div()
                            .flex_none()
                            .font(tabular_font())
                            .text_size(px(11.0))
                            .line_height(px(14.0))
                            .text_color(t.text_3)
                            .child(format!("Seen {}", ago(item.since, now))),
                    )
                }),
        );

    let line_plain = crate::components::inline_plain(&item.line);
    let card_plain = crate::components::inline_plain(&item.card);
    let question_plain = crate::components::inline_plain(&item.question);
    let summary_plain = crate::components::inline_plain(&item.summary);
    let mut seen: Vec<String> = Vec::new();
    for text in [&card_plain, &question_plain] {
        let trimmed = text.trim();
        if trimmed.is_empty() || seen.iter().any(|s| s == trimmed) || trimmed == line_plain {
            continue;
        }
        seen.push(trimmed.to_string());
        panel = panel.child(
            div().w_full().text_size(px(13.0)).line_height(px(18.0)).text_color(t.text_2).child(trimmed.to_string()),
        );
    }
    if !line_plain.is_empty() && !seen.iter().any(|s| s == &line_plain) {
        panel = panel.child(
            div().w_full().text_size(px(13.0)).line_height(px(18.0)).text_color(t.text_2).child(line_plain.clone()),
        );
    }
    let summary_trimmed = summary_plain.trim();
    if !summary_trimmed.is_empty() && !seen.iter().any(|s| s == summary_trimmed) && summary_trimmed != line_plain {
        seen.push(summary_trimmed.to_string());
        panel = panel.child(
            div()
                .w_full()
                .text_size(px(13.0))
                .line_height(px(18.0))
                .text_color(t.text_2)
                .child(summary_trimmed.to_string()),
        );
    }
    if let Some(doing) = doing_line(item.doing.as_ref()) {
        let doing_plain = crate::components::inline_plain(&doing);
        if !doing_plain.is_empty() && !seen.iter().any(|s| s == &doing_plain) {
            panel = panel.child(
                div()
                    .w_full()
                    .font(mono_font())
                    .text_size(px(12.0))
                    .line_height(px(16.0))
                    .text_color(t.text_3)
                    .child(doing_plain),
            );
        }
    }
    if !item.cwd.trim().is_empty() {
        panel = panel.child(
            div()
                .w_full()
                .font(mono_font())
                .text_size(px(12.0))
                .line_height(px(16.0))
                .text_color(t.text_3)
                .truncate()
                .child(home_path(&item.cwd)),
        );
    }

    let mut actions = div().w_full().flex().flex_wrap().gap(px(8.0));
    if item.bad && item.is_worker {
        let wid = item.worker_id.clone();
        actions = actions.child(peek_action_btn(format!("ag-peek-retry-{}", item.key), "Retry", t).on_click(
            cx.listener(move |app, _, _, cx| {
                if let Some(id) = wid.clone() {
                    app.retry_worker_id(id, cx);
                }
            }),
        ));
    }
    let stoppable = item.state != "done" || !item.is_worker;
    if stoppable {
        let key = item.key.clone();
        let is_worker = item.is_worker;
        let wid = item.worker_id.clone();
        let pid = item.session_pid;
        actions = actions.child(peek_action_btn(format!("ag-peek-stop-{}", item.key), "Stop", t).on_click(
            cx.listener(move |app, _, _, cx| {
                if is_worker {
                    if let Some(id) = wid.clone() {
                        app.stop_worker_id(id, cx);
                    }
                } else if let Some(p) = pid {
                    app.stop_session_pid(p, cx);
                }
                let _ = &key;
            }),
        ));
    }
    if item.is_worker {
        let wid = item.worker_id.clone();
        let next = !item.quiet;
        let label = if item.quiet { "Wake" } else { "Quiet" };
        actions = actions.child(peek_action_btn(format!("ag-peek-quiet-{}", item.key), label, t).on_click(
            cx.listener(move |app, _, _, cx| {
                if let Some(id) = wid.clone() {
                    app.toggle_agent_quiet(id, next, cx);
                }
            }),
        ));
    }
    {
        let is_worker = item.is_worker;
        let wid = item.worker_id.clone();
        let pid = item.session_pid;
        actions = actions.child(peek_action_btn(format!("ag-peek-open-{}", item.key), "Open", t).on_click(
            cx.listener(move |app, _, _, cx| {
                if is_worker {
                    if let Some(id) = wid.clone() {
                        app.open_worker_detail(id, cx);
                    }
                } else if let Some(p) = pid {
                    app.open_session_detail(p, cx);
                }
            }),
        ));
    }
    panel.child(actions)
}

#[derive(Clone, Copy)]
struct GroupedRowOpts {
    child: bool,
    children_count: usize,
}

#[allow(clippy::too_many_arguments)]
fn render_grouped_row(
    app: &SeimeiApp,
    item: &AgentRowData,
    idx: usize,
    total: usize,
    now: f64,
    opts: GroupedRowOpts,
    cx: &mut Context<SeimeiApp>,
) -> Div {
    let t = &app.theme;
    let reduced = is_reduced_motion();
    let is_ask = item.state == "ask" || item.state == "blocked";
    let is_done = item.state == "done";
    let selected = app.state.agents_selected.contains(&item.key);
    let selecting = app.state.agents_selecting || !app.state.agents_selected.is_empty();
    let peek_open = app.state.agents_peek.contains(&item.key);
    let focused = app.state.agents_focus_key.as_deref() == Some(item.key.as_str());
    let base_bg = if is_ask { t.warn_container } else { t.container };
    let bg = if selected {
        mix_hsla(t.primary, base_bg, 0.16)
    } else if focused {
        mix_hsla(t.primary_container, base_bg, 0.45)
    } else {
        base_bg
    };
    let fg_sl = if is_ask { t.on_warn_container } else { t.text };
    let hover_bg = state_layer_hover(fg_sl, bg);
    let press_bg = state_layer_press(fg_sl, bg);
    let name_color = if is_ask {
        t.on_warn_container
    } else if is_done {
        t.text_2
    } else {
        t.text
    };
    let sub_color = if is_ask {
        t.on_warn_container.with_alpha(0.85)
    } else if item.bad {
        t.error
    } else if item.state == "work" {
        t.text
    } else {
        t.text_3
    };
    let lead = item.role == "lead" || opts.children_count > 0;
    let time_str = if is_done || item.archived { when_local(item.since, now) } else { short_elapsed(item.since, now) };

    let key_click = item.key.clone();
    let is_worker = item.is_worker;
    let wid = item.worker_id.clone();
    let pid = item.session_pid;
    let can_ctx = matches!(item.state, "done" | "idle") || item.archived;
    let ctx_kind = if is_worker { wid.clone().map(DetailKind::Worker) } else { pid.map(DetailKind::Session) };
    let ctx_title = item.name.clone();
    let ctx_archived = item.archived;

    let mut row = div()
        .id(ElementId::Name(SharedString::from(format!("ag-row-{}", item.key))))
        .w_full()
        .min_h(px(72.0))
        .pt(px(10.0))
        .pb(px(10.0))
        .pl(px(10.0))
        .pr(px(16.0))
        .bg(bg)
        .flex()
        .items_center()
        .gap(px(14.0))
        .cursor_pointer()
        .hover(move |s| {
            let s = s.bg(hover_bg);
            if reduced { s } else { s.rounded(px(M3Shape::MD)) }
        })
        .active(move |s| {
            let s = s.bg(press_bg);
            if reduced { s } else { s.rounded(px(M3Shape::LG)) }
        })
        .on_click(cx.listener(move |app, _, _, cx| {
            if selecting {
                app.toggle_agent_select(key_click.clone(), cx);
            } else if is_worker {
                if let Some(id) = wid.clone() {
                    app.open_worker_detail(id, cx);
                }
            } else if let Some(p) = pid {
                app.open_session_detail(p, cx);
            }
        }));
    if can_ctx && let Some(kind) = ctx_kind {
        row = row.on_mouse_down(
            MouseButton::Right,
            cx.listener(move |app, ev: &gpui::MouseDownEvent, _, cx| {
                cx.stop_propagation();
                let x: f32 = ev.position.x.into();
                let y: f32 = ev.position.y.into();
                app.state.agent_row_menu =
                    Some(RowContextMenu { kind: kind.clone(), title: ctx_title.clone(), archived: ctx_archived, x, y });
                cx.notify();
            }),
        );
    }
    row = apply_stateful_group_radii(row, idx, total, M3Shape::LG, M3Shape::XS);
    if selected {
        row = row.rounded(px(M3Shape::LG));
    }
    if !reduced {
        row = row.transitions(|tr| tr.rounded(spatial_fast()).bg(effects_fast()));
    }

    if selecting {
        let key_chk = item.key.clone();
        row = row.child(
            div()
                .id(ElementId::Name(SharedString::from(format!("ag-check-{}", item.key))))
                .size(px(24.0))
                .flex_none()
                .rounded(px(6.0))
                .bg(if selected { t.primary } else { t.container_high })
                .flex_center()
                .cursor_pointer()
                .on_click(cx.listener(move |app, _, _, cx| {
                    cx.stop_propagation();
                    app.toggle_agent_select(key_chk.clone(), cx);
                }))
                .when(selected, |el| el.child(icon(Icon::Check, 14.0, t.on_primary))),
        );
    }
    row = row.child(agent_tile(item, t, app.freeze_motion));

    let mut top = div().w_full().flex().items_center().gap(px(6.0)).child(
        div()
            .flex_1()
            .min_w_0()
            .text_size(px(16.0))
            .line_height(px(22.0))
            .font_weight(if is_ask { FontWeight::BOLD } else { FontWeight::MEDIUM })
            .text_color(name_color)
            .truncate()
            .child(item.name.clone()),
    );
    if lead {
        top = top.child(
            div()
                .flex_none()
                .px(px(6.0))
                .py(px(1.0))
                .rounded_full()
                .bg(t.primary_container)
                .text_size(px(10.0))
                .line_height(px(14.0))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(t.on_primary_container)
                .child("Lead"),
        );
    }
    if item.quiet {
        top = top.child(
            div()
                .flex_none()
                .px(px(6.0))
                .py(px(1.0))
                .rounded_full()
                .bg(t.container_high)
                .text_size(px(11.0))
                .line_height(px(14.0))
                .font_weight(FontWeight::MEDIUM)
                .text_color(t.text_3)
                .child("Quiet"),
        );
    }
    top = top.child(
        div()
            .flex_none()
            .font(tabular_font())
            .text_size(px(12.0))
            .line_height(px(16.0))
            .text_color(t.text_3)
            .child(time_str),
    );
    if item.fresh {
        top = top.child(count_badge(1, false, t));
    }

    let line_plain = crate::components::inline_plain(&item.line);
    let mut meta_parts: Vec<String> = Vec::new();
    if !item.cohort.trim().is_empty() {
        meta_parts.push(format!("Cohort {}", item.cohort));
    }
    if opts.children_count > 0 {
        let noun = if opts.children_count == 1 { "child" } else { "children" };
        meta_parts.push(format!("{} {noun}", opts.children_count));
    }
    let meta = meta_parts.join(", ");
    let mut sub_row = div().w_full().flex().items_baseline().gap(px(0.0)).text_size(px(14.0)).line_height(px(20.0));
    if !is_ask {
        sub_row = sub_row.overflow_hidden();
    }
    if !line_plain.is_empty() {
        let mut ldiv = div().flex_1().min_w_0().text_color(sub_color).child(line_plain.clone());
        if !is_ask {
            ldiv = ldiv.truncate();
        }
        sub_row = sub_row.child(ldiv);
    }
    if !meta.is_empty() {
        let sep = if line_plain.is_empty() { "" } else { " - " };
        sub_row = sub_row.child(
            div()
                .flex_none()
                .text_size(px(12.0))
                .line_height(px(16.0))
                .text_color(t.text_3)
                .child(format!("{sep}{meta}")),
        );
    }

    let mut tx = div().flex_1().min_w_0().flex().flex_col().gap(px(2.0)).child(top);
    if !line_plain.is_empty() || !meta.is_empty() {
        tx = tx.child(sub_row);
    }
    row = row.child(tx);

    let mut actions = div().flex_none().flex().items_center().gap(px(6.0));
    let key_peek = item.key.clone();
    let peek_bg = if peek_open { t.tonal } else { t.container_high };
    let peek_fg = if peek_open { t.on_tonal } else { t.text_2 };
    let peek_hover = state_layer_hover(peek_fg, peek_bg);
    let peek_press = state_layer_press(peek_fg, peek_bg);
    actions = actions.child(
        div()
            .id(ElementId::Name(SharedString::from(format!("ag-peek-btn-{}", item.key))))
            .min_h(px(36.0))
            .px(px(10.0))
            .rounded(px(999.0))
            .row(4.0)
            .bg(peek_bg)
            .text_color(peek_fg)
            .cursor_pointer()
            .hover(move |s| s.bg(peek_hover))
            .active(move |s| s.bg(peek_press))
            .on_click(cx.listener(move |app, _, _, cx| {
                cx.stop_propagation();
                app.toggle_agent_peek(key_peek.clone(), cx);
            }))
            .child(M3Type::LABEL_SM.apply(div().font_weight(FontWeight::MEDIUM)).child("Peek"))
            .child(icon(Icon::Eye, 15.0, peek_fg)),
    );
    if item.bad
        && item.is_worker
        && let Some(wid) = item.worker_id.clone()
    {
        let hover = state_layer_hover(t.on_error_container, t.error_container);
        let press = state_layer_press(t.on_error_container, t.error_container);
        actions = actions.child(
            div()
                .id(ElementId::Name(SharedString::from(format!("ag-retry-btn-{}", item.key))))
                .min_h(px(36.0))
                .px(px(12.0))
                .rounded(px(999.0))
                .bg(t.error_container)
                .text_color(t.on_error_container)
                .cursor_pointer()
                .hover(move |s| s.bg(hover))
                .active(move |s| s.bg(press))
                .on_click(cx.listener(move |app, _, _, cx| {
                    cx.stop_propagation();
                    app.retry_worker_id(wid.clone(), cx);
                }))
                .child(M3Type::LABEL_MD.apply(div().font_weight(FontWeight::SEMIBOLD)).child("Retry")),
        );
    }
    row = row.child(actions);

    let mut item_box = div().flex().flex_col().child(row);
    if peek_open {
        item_box = item_box.child(render_agent_peek(app, item, now, t, cx));
    }
    if opts.child {
        div()
            .relative()
            .ml(px(28.0))
            .child(
                div()
                    .absolute()
                    .left(px(-16.0))
                    .top(px(10.0))
                    .bottom(px(10.0))
                    .w(px(2.0))
                    .rounded(px(2.0))
                    .bg(t.outline_variant),
            )
            .child(item_box)
    } else {
        item_box
    }
}

fn render_agents_head(app: &SeimeiApp, view: &str, cx: &mut Context<SeimeiApp>) -> Div {
    let t = &app.theme;
    let mut seg = div().flex().flex_1().min_w_0().gap(px(2.0));
    let views = [("project", "Project"), ("swarm", "Swarm"), ("status", "Status")];
    for (idx, (id, label)) in views.iter().enumerate() {
        let id_s = (*id).to_string();
        seg = seg.child(
            connected_segmented_button(
                ElementId::Name(SharedString::from(format!("ag-view-{id}"))),
                *label,
                idx,
                views.len(),
                view == *id,
                true,
                t.container,
                t,
            )
            .on_click(cx.listener(move |app, _, _, cx| app.set_agents_view(id_s.clone(), cx))),
        );
    }
    let selecting = app.state.agents_selecting;
    let active = selecting || !app.state.agents_selected.is_empty();
    let sel_bg = if selecting { t.primary_container } else { t.text_3.with_alpha(0.0) };
    let sel_fg = if selecting { t.on_primary_container } else { t.text_3 };
    let hover = state_layer_hover(sel_fg, if selecting { t.primary_container } else { t.container });
    let sel_btn = div()
        .id("ag-select-toggle")
        .size(px(40.0))
        .flex_none()
        .rounded_full()
        .bg(sel_bg)
        .flex_center()
        .cursor_pointer()
        .hover(move |s| s.bg(hover))
        .on_click(cx.listener(|app, _, _, cx| {
            app.set_agents_selecting(!app.state.agents_selecting, cx);
        }))
        .child(icon(Icon::Select, 18.0, sel_fg));
    let _ = active;
    div().w_full().flex().items_center().gap(px(8.0)).pt(px(8.0)).pb(px(10.0)).child(seg).child(sel_btn)
}

fn render_agent_group(
    app: &SeimeiApp,
    view: &str,
    title: &str,
    rows: &[&AgentRowData],
    now: f64,
    cx: &mut Context<SeimeiApp>,
) -> Div {
    let t = &app.theme;
    let open = group_is_open(app, view, title, rows);
    let key = format!("{view}:{title}");
    let sub = if view == "swarm" {
        let n = rows.len();
        format!("{n} {}", if n == 1 { "agent" } else { "agents" })
    } else {
        String::new()
    };
    let mut head = div()
        .id(ElementId::Name(SharedString::from(format!("ag-head-{view}-{title}"))))
        .flex_1()
        .min_w_0()
        .min_h(px(44.0))
        .px(px(8.0))
        .py(px(4.0))
        .rounded(px(M3Shape::LG))
        .row(8.0)
        .cursor_pointer()
        .hover(move |s| s.bg(state_layer_hover(t.text, t.container)))
        .on_click(cx.listener(move |app, _, _, cx| {
            app.set_agents_group_open(key.clone(), !open, cx);
        }))
        .child(icon(if open { Icon::ChevronDown } else { Icon::ChevronRight }, 18.0, t.text_3))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .child(
                    M3Type::TITLE_SM
                        .apply(div().text_color(t.text_2).font_weight(FontWeight::SEMIBOLD).truncate())
                        .child(title.to_string()),
                )
                .when(!sub.is_empty(), |el| {
                    el.child(M3Type::LABEL_SM.apply(div().text_color(t.text_3)).child(sub.clone()))
                }),
        )
        .child(render_health_pills(rows, t));
    if is_reduced_motion() {
        // No motion transitions when reduced.
    } else {
        head = head.transitions(|tr| tr.bg(effects_fast()));
    }
    let group_keys: Vec<String> = rows.iter().map(|r| r.key.clone()).collect();
    let sel_btn = div()
        .id(ElementId::Name(SharedString::from(format!("ag-group-sel-{view}-{title}"))))
        .size(px(40.0))
        .flex_none()
        .rounded_full()
        .flex_center()
        .cursor_pointer()
        .hover(move |s| s.bg(state_layer_hover(t.text_3, t.container)))
        .on_click(cx.listener(move |app, _, _, cx| {
            app.select_agent_keys(group_keys.clone(), cx);
        }))
        .child(icon(Icon::Select, 18.0, t.text_3));
    let head_wrap = div().w_full().min_h(px(44.0)).row(4.0).child(head).child(sel_btn);
    let mut section = div().w_full().flex().flex_col().gap(px(4.0)).mb(px(10.0)).child(head_wrap);
    section = section.child(render_health_strip(rows, t));
    if open {
        let (roots, children) = agent_tree(rows);
        let total: usize = rows.len();
        let mut body = div().pt(px(4.0)).flex().flex_col().gap(px(2.0));
        let mut flat_idx = 0usize;
        for root in roots {
            let kids = children.get(&root.key).cloned().unwrap_or_default();
            body = body.child(render_grouped_row(
                app,
                root,
                flat_idx,
                total,
                now,
                GroupedRowOpts { child: false, children_count: kids.len() },
                cx,
            ));
            flat_idx += 1;
            for kid in kids {
                body = body.child(render_grouped_row(
                    app,
                    kid,
                    flat_idx,
                    total,
                    now,
                    GroupedRowOpts { child: true, children_count: 0 },
                    cx,
                ));
                flat_idx += 1;
            }
        }
        section = section.child(body);
    }
    section
}

fn toolbar_btn(
    id: String,
    label: Option<&str>,
    ic: Option<Icon>,
    bg: gpui::Hsla,
    fg: gpui::Hsla,
    t: &SeimeiTheme,
) -> Stateful<Div> {
    let hover = state_layer_hover(fg, bg);
    let press = state_layer_press(fg, bg);
    let mut el = div()
        .id(ElementId::Name(SharedString::from(id)))
        .h(px(48.0))
        .min_w(if label.is_some() { px(0.0) } else { px(48.0) })
        .px(px(if label.is_some() { 14.0 } else { 0.0 }))
        .rounded(px(999.0))
        .bg(bg)
        .text_color(fg)
        .flex()
        .items_center()
        .justify_center()
        .gap(px(6.0))
        .cursor_pointer()
        .focus_visible(|s| focus_ring_style(s, t))
        .hover(move |s| s.bg(hover))
        .active(move |s| s.bg(press));
    if let Some(ic) = ic {
        el = el.child(icon(ic, 18.0, fg));
    }
    if let Some(label) = label {
        el = el.child(M3Type::LABEL_LG.apply(div().font_weight(FontWeight::MEDIUM)).child(label.to_string()));
    }
    el
}

fn stop_menu_row(id: String, title: String, sub: String, danger: bool, t: &SeimeiTheme) -> Stateful<Div> {
    let fg = if danger { t.error } else { t.text };
    let bg = t.container_highest;
    let hover = state_layer_hover(fg, bg);
    div()
        .id(ElementId::Name(SharedString::from(id)))
        .w_full()
        .min_h(px(48.0))
        .px(px(12.0))
        .py(px(6.0))
        .rounded(px(12.0))
        .bg(bg)
        .flex()
        .flex_col()
        .justify_center()
        .cursor_pointer()
        .hover(move |s| s.bg(hover))
        .child(div().text_size(px(14.0)).line_height(px(18.0)).text_color(fg).child(title))
        .when(!sub.is_empty(), |el| {
            el.child(div().text_size(px(11.0)).line_height(px(15.0)).text_color(t.text_3).child(sub.clone()))
        })
}

fn stoppable_selection(selected: &[TriageRow]) -> Vec<TriageRow> {
    selected.iter().filter(|r| r.state != "done" || !r.is_worker).cloned().collect()
}

fn idle_selection(selected: &[TriageRow]) -> Vec<TriageRow> {
    selected.iter().filter(|r| r.state == "idle").cloned().collect()
}

fn find_selected_lead(selected: &[TriageRow], all: &[TriageRow]) -> Option<TriageRow> {
    selected
        .iter()
        .find(|row| {
            if row.role == "lead" {
                return true;
            }
            let Some(wid) = row.worker_id.as_deref().filter(|id| !id.is_empty()) else { return false };
            all.iter().any(|other| !other.parent_id.is_empty() && other.parent_id == wid)
        })
        .cloned()
}

fn agent_toolbar(app: &SeimeiApp, all: &[TriageRow], cx: &mut Context<SeimeiApp>) -> Option<Div> {
    let selected: Vec<TriageRow> = all.iter().filter(|r| app.state.agents_selected.contains(&r.key)).cloned().collect();
    if selected.is_empty() {
        return None;
    }
    let t = &app.theme;
    let workers: Vec<TriageRow> = selected.iter().filter(|r| r.is_worker).cloned().collect();
    let all_quiet = !workers.is_empty() && workers.iter().all(|r| r.quiet);
    let stoppable: Vec<TriageRow> = stoppable_selection(&selected);
    let idle: Vec<TriageRow> = idle_selection(&selected);
    let lead = find_selected_lead(&selected, all);
    let main_stop: Vec<TriageRow> = idle.clone();

    let mut inner = div().row(2.0).p(px(6.0)).rounded(px(999.0)).bg(t.container_highest).shadow_lg();

    let workers_q = workers.clone();
    let quiet_next = !all_quiet;
    let (q_bg, q_fg) = if all_quiet { (t.primary, t.on_primary) } else { (t.container_highest, t.text_2) };
    inner = inner.child(
        toolbar_btn("ag-tb-quiet".into(), Some(if all_quiet { "Quiet on" } else { "Quiet" }), None, q_bg, q_fg, t)
            .on_click(cx.listener(move |app, _, _, cx| {
                if workers_q.is_empty() {
                    app.show_snack("Select a worker to quiet".into(), None, cx);
                } else {
                    app.set_agent_rows_quiet(&workers_q, quiet_next, cx);
                }
            })),
    );
    let sel_keys: Vec<String> = selected.iter().map(|r| r.key.clone()).collect();
    inner = inner.child(
        toolbar_btn("ag-tb-peek-all".into(), Some("Peek all"), Some(Icon::Eye), t.container_highest, t.text_2, t)
            .on_click(cx.listener(move |app, _, _, cx| {
                app.peek_agent_keys(sel_keys.clone(), cx);
            })),
    );
    let main_clone = main_stop.clone();
    let stop_main = toolbar_btn(
        "ag-tb-stop".into(),
        Some("Stop idle"),
        Some(Icon::StopSquare),
        t.error_container,
        t.on_error_container,
        t,
    )
    .rounded_tl(px(999.0))
    .rounded_tr(px(4.0))
    .rounded_bl(px(999.0))
    .rounded_br(px(4.0))
    .on_click(cx.listener(move |app, _, _, cx| {
        if main_clone.is_empty() {
            app.show_snack("Nothing idle to stop".into(), None, cx);
        } else {
            app.stop_triage_rows(&main_clone, "Stopped", cx);
        }
    }));
    let stop_trail = toolbar_btn(
        "ag-tb-stop-more".into(),
        None,
        Some(Icon::ChevronDown),
        t.error_container,
        t.on_error_container,
        t,
    )
    .rounded_tl(px(4.0))
    .rounded_tr(px(999.0))
    .rounded_bl(px(4.0))
    .rounded_br(px(999.0))
    .on_click(cx.listener(|app, _, _, cx| {
        app.state.agents_stop_menu_open = !app.state.agents_stop_menu_open;
        cx.notify();
    }));
    let mut split = div().relative().row(2.0).child(stop_main).child(stop_trail);
    if app.state.agents_stop_menu_open {
        let mut menu = div()
            .absolute()
            .bottom(px(58.0))
            .right(px(0.0))
            .w(px(240.0))
            .p(px(6.0))
            .rounded(px(M3Shape::LG))
            .bg(t.container_highest)
            .shadow_lg()
            .flex()
            .flex_col()
            .gap(px(2.0));
        let idle_sub = idle.len();
        let idle_list = main_stop.clone();
        menu = menu.child(
            stop_menu_row("ag-stop-idle".into(), "Stop idle".into(), format!("{idle_sub} selected"), false, t)
                .on_click(cx.listener(move |app, _, _, cx| {
                    app.state.agents_stop_menu_open = false;
                    if idle_list.is_empty() {
                        app.show_snack("Nothing idle to stop".into(), None, cx);
                    } else {
                        app.stop_triage_rows(&idle_list, "Stopped", cx);
                    }
                })),
        );
        let all_list = stoppable.clone();
        let all_n = stoppable.len();
        menu = menu.child(
            stop_menu_row(
                "ag-stop-all".into(),
                format!("Stop all {all_n}"),
                "Stop every active agent in the selection".into(),
                true,
                t,
            )
            .on_click(cx.listener(move |app, _, _, cx| {
                app.state.agents_stop_menu_open = false;
                app.stop_triage_rows(&all_list, "Stopped", cx);
            })),
        );
        if let Some(lead_row) = lead {
            let wid = lead_row.worker_id.clone();
            menu = menu.child(
                stop_menu_row("ag-stop-open-lead".into(), "Open lead".into(), String::new(), false, t).on_click(
                    cx.listener(move |app, _, _, cx| {
                        app.state.agents_stop_menu_open = false;
                        if let Some(id) = wid.clone() {
                            app.open_worker_detail(id, cx);
                        }
                    }),
                ),
            );
        }
        split = split.child(menu);
    }
    inner = inner.child(split);
    inner = inner.child(
        toolbar_btn("ag-tb-clear".into(), None, Some(Icon::Close), t.container_highest, t.text_2, t)
            .on_click(cx.listener(|app, _, _, cx| app.clear_agent_selection(cx))),
    );
    Some(div().absolute().left_0().right_0().bottom(px(16.0)).flex().justify_center().child(inner))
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
    let mut toolbar: Option<Div> = None;

    if show_arch {
        let count_lbl = if !query_raw.is_empty() {
            format!("{} of {}", items.len(), all_items.len())
        } else {
            all_items.len().to_string()
        };
        content = content
            .child(
                div()
                    .row(4.0)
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
                    .row(8.0)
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
                content = content.child(agent_section_heading("Matches", 4.0, t.text_3));
            }
            content = content.child(agent_row_group(app, &items, now, &query_raw, pause_anim, cx));
        }
    } else {
        let view = view_normalized(&app.state.agents_view);
        let mut all: Vec<&AgentRowData> = items.to_vec();
        all.sort_by(|a, b| agent_order(a, b));
        let triage: Vec<TriageRow> = all.iter().map(|r| TriageRow::from_row(r)).collect();

        content = content.child(render_agents_head(app, view, cx)).child(if view == "status" {
            let head = div()
                .w_full()
                .px(px(4.0))
                .pt(px(2.0))
                .pb(px(8.0))
                .flex()
                .items_center()
                .gap(px(12.0))
                .child(render_health_pills(&all, t))
                .child(div().flex_1().child(render_health_strip(&all, t)));
            let mut col = div().w_full().flex().flex_col().child(head);
            if all.is_empty() {
                col = col.child(empty_state("No active agents", "Spawn an agent from a project to get started.", t));
            } else {
                let mut grp = div().flex().flex_col().gap(px(2.0));
                for (idx, item) in all.iter().enumerate() {
                    grp = grp.child(render_grouped_row(
                        app,
                        item,
                        idx,
                        all.len(),
                        now,
                        GroupedRowOpts { child: false, children_count: 0 },
                        cx,
                    ));
                }
                col = col.child(grp);
            }
            col
        } else {
            let mut col = div().w_full().flex().flex_col();
            for group in build_agent_groups(&all, view) {
                col = col.child(render_agent_group(app, view, &group.title, &group.rows, now, cx));
            }
            if all.is_empty() {
                col = col.child(empty_state(
                    "No agents or sessions yet",
                    "Spawn an agent from a project to get started.",
                    t,
                ));
            }
            col
        });

        if archived_count > 0 {
            let noun = if archived_count == 1 { "agent" } else { "agents" };
            content = content.child(
                div()
                    .id("agents-open-arch")
                    .w_full()
                    .min_h(px(64.0))
                    .mt(px(16.0))
                    .pad_xy(12.0, 10.0)
                    .surface(M3Shape::LG_INC, t.container)
                    .row(14.0)
                    .cursor_pointer()
                    .hover(move |s| s.bg(state_layer_hover(t.text, t.container)))
                    .on_click(cx.listener(|app, _, _, cx| {
                        app.state.agents_show_archived = true;
                        app.refresh_workers(cx);
                        cx.notify();
                    }))
                    .child(div().size(px(44.0)).rounded_full().bg(t.container_high).flex_center().child(icon(
                        Icon::Archive,
                        20.0,
                        t.text_2,
                    )))
                    .child(
                        div()
                            .flex_1()
                            .col(0.0)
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
        toolbar = agent_toolbar(app, &triage, cx);
    }

    let mut root = div().relative().flex_1().min_h_0().flex().flex_col().child(crate::smooth_scroll::bind(
        div()
            .id("agents-scroll")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .px(px(16.0))
            .pt(px(4.0))
            .pb(px(96.0))
            .child(content),
        crate::smooth_scroll::PAGE,
        &app.page_scroll,
    ));
    if let Some(tb) = toolbar {
        root = root.child(tb);
    }
    root
}

fn agent_section_heading(title: &'static str, mt: f32, color: gpui::Hsla) -> Div {
    M3Type::TITLE_SM
        .apply(div().mt(px(mt)).mb(px(8.0)).px(px(16.0)).text_color(color))
        .font_weight(FontWeight::SEMIBOLD)
        .child(title)
}

fn agent_row_group(
    app: &SeimeiApp,
    items: &[&AgentRowData],
    now: f64,
    query: &str,
    pause_anim: bool,
    cx: &mut Context<SeimeiApp>,
) -> Div {
    let n = items.len();
    let mut grp = div().flex().flex_col().gap(px(2.0));
    for (i, item) in items.iter().enumerate() {
        grp = grp.child(render_agent_row(app, item, i, n, now, query, pause_anim, cx));
    }
    grp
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
    let is_ask = item.state == "ask" || item.state == "blocked";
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
        if reduced { s } else { s.rounded(px(M3Shape::MD)) }
    })
    .active(move |s| {
        let s = s.bg(press_bg);
        if reduced { s } else { s.rounded(px(M3Shape::LG)) }
    })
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
            .col(2.0)
            .child(
                div()
                    .w_full()
                    .row(6.0)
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
                                .pad_xy(6.0, 1.0)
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
        "blocked" => Some((t.warn, t.on_warn, Icon::Alert, false)),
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
            .flex_center()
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
                .pad_xy(8.0, 2.0)
                .surface(M3Shape::SM, t.container_high)
                .font(mono_font())
                .text_tone(12.0, t.text)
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
                .pad_xy(7.0, 1.5)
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
        .surface(M3Shape::LG, t.container)
        .overflow_hidden()
        .col(0.0)
        .child(
            div()
                .id("spage-diff-toggle")
                .pad_xy(16.0, 10.0)
                .rounded_t(px(M3Shape::LG))
                .when(!diff_open, |el| el.rounded_b(px(M3Shape::LG)))
                .row(0.0)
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
                .pad_xy(14.0, 10.0)
                .bg(t.surface_lowest)
                .col(0.0)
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
                    .row(6.0)
                    .font(mono_font())
                    .text_size(px(11.5))
                    .child(div().text_color(t.ok).child(format!("+{adds}")))
                    .child(div().text_color(t.error).child(format!("-{dels}")))
            };

            list = list.child(
                div()
                    .w_full()
                    .row(8.0)
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .font(mono_font())
                            .text_tone(12.0, t.text_2)
                            .truncate()
                            .child(path.to_string()),
                    )
                    .when(is_ui, |el| {
                        el.child(
                            div()
                                .flex_none()
                                .pad_xy(6.0, 1.0)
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
                div().pt(px(4.0)).text_tone(12.0, t.text_3).child(format!("+{} more {suffix}", stats.truncated_files)),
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
        // identically (`ev.type === 'update' || ev.type === 'reasoning'`).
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
            .pad_xy(12.0, 8.0)
            .rounded_t(px(M3Shape::MD))
            .when(!expanded, |el| el.rounded_b(px(M3Shape::MD)))
            .row(8.0)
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
                        .pad_xy(10.0, 6.0)
                        .surface(M3Shape::SM, t.surface_lowest)
                        .text_size(px(12.5))
                        .line_height(px(18.0))
                        .text_color(t.text_3)
                        .child(s.summary.clone()),
                );
            } else {
                let mut item = div().flex().flex_col().gap(px(4.0));
                let title = if s.summary.is_empty() { s.name.clone() } else { format!("{}: {}", s.name, s.summary) };
                item = item.child(
                    div().font(mono_font()).text_tone(12.0, if s.failed { t.error } else { t.text_2 }).child(title),
                );
                if !s.command.is_empty() {
                    item = item.child(
                        div()
                            .pad_xy(8.0, 5.0)
                            .surface(M3Shape::SM, t.surface_lowest)
                            .font(mono_font())
                            .text_tone(11.5, t.text)
                            .child(format!("$ {}", s.command)),
                    );
                }
                if !s.output.is_empty() {
                    let snippet: String = s.output.chars().take(1200).collect();
                    item = item.child(
                        div()
                            .pad_xy(8.0, 5.0)
                            .surface(M3Shape::SM, t.surface_lowest)
                            .font(mono_font())
                            .text_tone(11.5, if s.failed { t.error } else { t.text_3 })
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

    let mut box_el = chat_view::ctx_menu_surface(left, top, menu_w, t);
    if can_reply {
        box_el =
            box_el.child(chat_view::ctx_menu_item("det-ctx-reply", Icon::Reply, 16.0, "Reply", false, t).on_click(
                cx.listener(move |app, _, _, cx| {
                    if let Some(d) = &mut app.state.detail {
                        d.detail_context_menu = None;
                        d.quote = Some(QuoteReply {
                            event_id: reply_id,
                            preview: reply_preview.clone(),
                            lane: String::new(),
                        });
                    }
                    cx.notify();
                }),
            ));
    }
    let box_el = box_el.child(chat_view::ctx_menu_item("det-ctx-copy", Icon::Copy, 16.0, "Copy", false, t).on_click(
        cx.listener(move |app, _, _, cx| {
            crate::app::chat_actions::write_clipboard_text(copy_text.clone(), cx);
            if let Some(d) = &mut app.state.detail {
                d.detail_context_menu = None;
            }
            app.show_snack("Copied".into(), None, cx);
        }),
    ));
    chat_view::ctx_menu_scrim(
        "det-msg-ctx-scrim",
        box_el,
        |app, cx| {
            if let Some(d) = &mut app.state.detail {
                d.detail_context_menu = None;
            }
            cx.notify();
        },
        cx,
    )
}

fn attach_detail_msg_handlers(
    el: gpui::Stateful<Div>,
    event_id: u64,
    ev_key: String,
    text: String,
    can_reply: bool,
    cx: &mut Context<SeimeiApp>,
) -> gpui::Stateful<Div> {
    el.on_click(cx.listener(move |app, _, _, cx| {
        if let Some(d) = &mut app.state.detail {
            if !d.expanded_timestamps.remove(&ev_key) {
                d.expanded_timestamps.insert(ev_key.clone());
            }
            cx.notify();
        }
    }))
    .on_mouse_down(
        MouseButton::Right,
        cx.listener(move |app, mev: &gpui::MouseDownEvent, _, cx| {
            cx.stop_propagation();
            if let Some(d) = &mut app.state.detail {
                d.detail_context_menu = Some(DetailContextMenu {
                    event_id,
                    text: text.clone(),
                    x: mev.position.x.into(),
                    y: mev.position.y.into(),
                    can_reply,
                });
                cx.notify();
            }
        }),
    )
}

fn detail_quote_bar(
    preview: String,
    cancel_id: Option<&'static str>,
    t: &SeimeiTheme,
    on_cancel: impl Fn(&gpui::ClickEvent, &mut gpui::Window, &mut gpui::App) + 'static,
) -> Div {
    div()
        .w_full()
        .max_w(px(720.0))
        .mx_auto()
        .pad_xy(12.0, 6.0)
        .surface(M3Shape::MD, t.container_high)
        .row(8.0)
        .child(icon(Icon::Reply, 15.0, t.text_3))
        .child(div().flex_1().min_w_0().text_size(px(12.5)).text_color(t.text_2).truncate().child(preview))
        .when_some(cancel_id, |el, id| el.child(icon_btn(id, Icon::Close, 16.0, t.text_3).on_click(on_cancel)))
}

fn detail_banner(
    icon_kind: Icon,
    msg: &str,
    action_id: &'static str,
    action_label: &'static str,
    margin_x: f32,
    t: &SeimeiTheme,
    on_click: impl Fn(&gpui::ClickEvent, &mut gpui::Window, &mut gpui::App) + 'static,
) -> Div {
    div()
        .flex_none()
        .mx(px(margin_x))
        .mb(px(6.0))
        .pad_xy(16.0, 8.0)
        .surface(M3Shape::LG, t.container)
        .row(10.0)
        .child(icon(icon_kind, 18.0, t.text_2))
        .child(div().flex_1().text_size(px(13.0)).text_color(t.text_2).child(msg.to_string()))
        .child(tonal_pill(action_id, action_label, t).h(px(32.0)).px(px(14.0)).on_click(on_click))
}

fn detail_pending_action(
    id: String,
    label: &'static str,
    color: gpui::Hsla,
    on_click: impl Fn(&gpui::ClickEvent, &mut gpui::Window, &mut gpui::App) + 'static,
) -> gpui::Stateful<Div> {
    div()
        .id(ElementId::Name(SharedString::from(id)))
        .text_color(color)
        .font_weight(FontWeight::MEDIUM)
        .cursor_pointer()
        .on_click(on_click)
        .child(label)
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
        .col(2.0)
        .child(M3Type::TITLE_LG.apply(div().text_color(t.text).truncate()).child(title.clone()))
        .child(
            div()
                .row(6.0)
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
        .row(6.0)
        .child(back_wrap)
        .child(title_btn);

    let reduced = is_reduced_motion();
    if let Some((lbl, dlg)) = action_btn {
        sbar = sbar.child(tonal_action_btn("spage-handoff", lbl, t).on_click(cx.listener(move |app, _, _, cx| {
            if let Some(d) = &dlg {
                app.state.confirm = Some(d.clone());
                cx.notify();
            }
        })));
    }

    if let Some(tid) = thread_send_id {
        let lbl = format!("Send to {}", app.state.brand);
        sbar = sbar.child(tonal_action_btn("spage-send-main", lbl, t).on_click(cx.listener(move |app, _, _, cx| {
            app.request_thread_summary(tid.clone(), cx);
        })));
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
                .flex_center()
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
        Some(detail_banner(
            Icon::Check,
            "Became a shikigami",
            "spage-open-shiki",
            "Open",
            margin_x,
            t,
            cx.listener(move |app, _, _, cx| {
                app.open_worker_detail(wid.clone(), cx);
            }),
        ))
    } else if is_archived {
        let msg = if matches!(detail.kind, DetailKind::Session(_)) {
            "Archived, still running."
        } else {
            "Archived. A message brings it back."
        };
        Some(detail_banner(
            Icon::Archive,
            msg,
            "spage-unarch",
            "Unarchive",
            margin_x,
            t,
            cx.listener(|app, _, _, cx| {
                app.archive_detail_target(false, cx);
            }),
        ))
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
                .surface(M3Shape::LG, t.container)
                .col(0.0)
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
                    .pad_xy(16.0, 6.0)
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
                            let (pic_items, _) = chat_view::event_pic_items(ev);
                            let files: Vec<String> = ev
                                .extra
                                .get("files")
                                .and_then(serde_json::Value::as_array)
                                .into_iter()
                                .flatten()
                                .filter_map(|f| f["name"].as_str().map(String::from))
                                .collect();

                            let mut bubble = chat_view::user_bubble_shell(0.88, 15.0, 22.0, t)
                                .id(ElementId::Name(SharedString::from(format!("det-ubub-{ev_key}"))));
                            if is_pending && failed_msg.is_none() {
                                bubble = bubble.opacity(0.65);
                            }
                            if is_flashed {
                                bubble = bubble.border_2().border_color(t.primary);
                            }
                            if !is_pending {
                                let can_reply = is_thread_view && !is_read_only;
                                bubble = attach_detail_msg_handlers(
                                    bubble,
                                    ev.id,
                                    ev_key.clone(),
                                    text.to_string(),
                                    can_reply,
                                    cx,
                                );
                            }
                            if !quote_preview.is_empty() {
                                bubble = bubble.child(
                                    div()
                                        .pad_xy(8.0, 3.0)
                                        .surface(M3Shape::SM, t.on_primary_container.with_alpha(0.12))
                                        .text_size(px(12.0))
                                        .row(5.0)
                                        .child(icon(Icon::Reply, 13.0, t.on_primary_container))
                                        .child(quote_preview.to_string()),
                                );
                            }
                            if !pic_items.is_empty() {
                                bubble = bubble.child(chat_view::render_thumb_grid(
                                    app,
                                    pic_items,
                                    &format!("det-uimg-{ev_key}"),
                                    Some(112.0),
                                    t,
                                    cx,
                                ));
                            }
                            if !files.is_empty() {
                                bubble = bubble.child(chat_view::file_names_row(&files, t));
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
                                        .row(8.0)
                                        .text_size(px(12.0))
                                        .child(div().text_color(t.error).child(format!("Not sent: {err_str}")))
                                        .child(detail_pending_action(
                                            format!("pend-retry-{ev_key}"),
                                            "Retry",
                                            t.primary,
                                            cx.listener(move |app, _, window, cx| {
                                                app.retry_pending_detail_send(cid_r.clone(), window, cx);
                                            }),
                                        ))
                                        .child(detail_pending_action(
                                            format!("pend-edit-{ev_key}"),
                                            "Edit",
                                            t.text_2,
                                            cx.listener(move |app, _, _, cx| {
                                                app.edit_pending_detail_send(cid_e.clone(), cx);
                                            }),
                                        ))
                                        .child(detail_pending_action(
                                            format!("pend-del-{ev_key}"),
                                            "Delete",
                                            t.error,
                                            cx.listener(move |app, _, _, cx| {
                                                app.delete_pending_detail_send(cid_d.clone(), cx);
                                            }),
                                        )),
                                );
                            } else if show_ts {
                                wrap = wrap.child(
                                    div().font(tabular_font()).text_tone(11.0, t.text_3).child(clock_local(ev.t)),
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
                            let can_reply = is_thread_view && !is_read_only;
                            let mut msg_wrap = attach_detail_msg_handlers(
                                div()
                                    .id(ElementId::Name(SharedString::from(format!("det-amsg-{ev_key}"))))
                                    .w_full()
                                    .rounded(px(M3Shape::MD))
                                    .col(4.0)
                                    .when(is_flashed, |el| el.p(px(6.0)).bg(t.primary_container.with_alpha(0.32))),
                                ev.id,
                                ev_key.clone(),
                                text.to_string(),
                                can_reply,
                                cx,
                            )
                            .child(render_markdown(
                                text,
                                false,
                                &format!("det-{ev_key}"),
                                t,
                                &app.media,
                                cx,
                            ));
                            if show_ts {
                                msg_wrap = msg_wrap.child(
                                    div().font(tabular_font()).text_tone(11.0, t.text_3).child(clock_local(ev.t)),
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
                                        .pad_xy(8.0, 2.0)
                                        .rounded_full()
                                        .text_tone(11.5, t.text_3)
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
            let mut live_box = div().w_full().p(px(12.0)).rounded(px(M3Shape::MD)).bg(t.container).col(6.0).child(
                div()
                    .row(8.0)
                    .child(morph_loader(20.0, t.primary_container, t.primary, app.freeze_motion))
                    .child(div().flex_1().min_w_0().text_size(px(13.0)).text_color(t.text_2).truncate().child(phrase))
                    .when(!age.is_empty(), |el| {
                        el.child(div().font(tabular_font()).text_size(px(12.0)).text_color(t.text_3).child(age))
                    }),
            );
            if !tail.is_empty() {
                live_box = live_box.child(
                    div()
                        .p(px(8.0))
                        .surface(M3Shape::SM, t.surface_lowest)
                        .font(mono_font())
                        .text_tone(11.5, t.text_3)
                        .child(render_selectable_text(tail.join("\n"), "det-live-tail", t.primary.with_alpha(0.30))),
                );
            }
            timeline = timeline.child(live_box);
        } else if is_busy && !is_ask {
            timeline = timeline.child(
                div()
                    .row(8.0)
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
                                .pad_xy(14.0, 10.0)
                                .bg(opt_bg)
                                .text_color(opt_fg),
                            oi,
                            n_opts,
                            M3Shape::MD,
                            M3Shape::XS,
                        )
                        .col(2.0)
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
                    .surface(M3Shape::XL, t.warn_container)
                    .col(12.0)
                    .child(
                        div()
                            .flex()
                            .items_start()
                            .gap(px(12.0))
                            .child(chat_view::question_badge(&title, 18.0, t, app.freeze_motion))
                            .child(
                                M3Type::TITLE_MD
                                    .apply(div().flex_1().min_w_0().text_color(t.on_warn_container))
                                    .child(qtxt.to_string()),
                            ),
                    )
                    .child(opts_col);
                if !can_tap {
                    qcard = qcard.child(
                        div().text_tone(12.5, t.on_warn_container.with_alpha(0.8)).child("Answer on the server"),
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
        .col(0.0)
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

    let mut sfoot = composer_dock_shell(t)
        .id("spage-foot")
        .mx(px(margin_x))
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
                .pad_xy(12.0, 6.0)
                .surface(M3Shape::MD, t.container_high)
                .text_tone(12.5, t.text_2)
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
            .surface(M3Shape::LG, t.container_high)
            .border_1()
            .border_color(t.outline_variant)
            .col(0.0)
            .gap(px(2.0));
        for (ci, cmd) in slash_matches.into_iter().enumerate() {
            let name = cmd.name.clone();
            let has_args = !cmd.args.is_empty();
            let is_active = ci == active_idx;
            menu = menu.child(
                chat_view::slash_command_row(format!("det-slash-{}", cmd.name), &cmd, is_active, true, t).on_click(
                    cx.listener(move |app, _, window, cx| {
                        let fill = if has_args { format!("/{name} ") } else { format!("/{name}") };
                        app.detail_composer_input.update(cx, |i, cx| i.set_value(fill, cx));
                        if !has_args {
                            app.send_detail_message(window, cx);
                        }
                        cx.notify();
                    }),
                ),
            );
        }
        sfoot = sfoot.child(menu);
    }

    // Quote bar above composer for both reply quotes and DraftThread quotes (without cancel X on draft quote).
    if let Some(q) = &detail.quote {
        sfoot = sfoot.child(detail_quote_bar(
            q.preview.clone(),
            Some("spage-quote-x"),
            t,
            cx.listener(|app, _, _, cx| {
                if let Some(d) = &mut app.state.detail {
                    d.quote = None;
                }
                cx.notify();
            }),
        ));
    } else if let DetailKind::DraftThread { quote: Some(q) } = &detail.kind {
        sfoot = sfoot.child(detail_quote_bar(
            q.preview.clone(),
            None,
            t,
            cx.listener(|app, _, _, cx| {
                if let Some(d) = &mut app.state.detail {
                    d.quote = None;
                }
                cx.notify();
            }),
        ));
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
                        .surface(M3Shape::MD, t.container_high)
                        .border_1()
                        .border_color(t.outline_variant)
                        .col(0.0)
                        .items_center()
                        .justify_center()
                        .gap(px(4.0))
                        .p(px(4.0))
                        .child(icon(Icon::FileImage, 22.0, t.primary))
                        .child(div().w_full().text_tone(10.0, t.text_2).truncate().text_center().child(a.name.clone()))
                        .child(
                            div()
                                .id(ElementId::Name(SharedString::from(format!("spage-att-rm-{idx}"))))
                                .absolute()
                                .top(px(2.0))
                                .right(px(2.0))
                                .size(px(20.0))
                                .rounded_full()
                                .bg(t.surface_lowest.with_alpha(0.85))
                                .flex_center()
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
                        .pad_xy(10.0, 5.0)
                        .rounded_full()
                        .bg(t.container_high)
                        .row(6.0)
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
                .surface(28.0, t.container_high)
                .opacity(0.6)
                .row(0.0)
                .child(div().text_size(px(14.0)).text_color(t.text_3).child("Now a shikigami")),
        );
    } else if blocked_note.is_none() {
        let mut field = composer_field_shell(t)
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
            row = row.child(composer_send_button(
                "spage-send",
                !empty_input,
                false,
                t,
                cx.listener(|app, _, window, cx| app.send_detail_message(window, cx)),
            ));
        }
        if can_stop {
            let stopping = detail.stop_pending;
            let sq: AnyElement = if stopping && !reduced && !app.freeze_motion {
                div()
                    .size(px(14.0))
                    .surface(3.0, t.on_primary_container)
                    .with_animation("spage-stopping-sq", pulse_repeat_animation(1000), |el, delta| {
                        el.opacity(pulse_opacity(delta))
                    })
                    .into_any_element()
            } else {
                div().size(px(14.0)).rounded(px(3.0)).bg(t.on_primary_container).into_any_element()
            };
            row = row.child(composer_stop_button(
                "spage-stop",
                "spage-stop-in",
                stopping,
                !reduced,
                sq,
                t,
                cx.listener(|app, _, _, cx| app.stop_detail(cx)),
            ));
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
        .surface(18.0, t.container_high)
        .border_1()
        .border_color(t.outline_variant)
        .shadow_md()
        .row(6.0)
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
        .col(0.0)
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
        .surface(M3Shape::XL, t.warn_container)
        .flex()
        .items_start()
        .gap(px(12.0))
        .child(chat_view::question_badge(name, 20.0, t, freeze_motion))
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

    fn ev(v: serde_json::Value) -> EventRecord {
        EventRecord::from_value(v).expect("valid event")
    }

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

    fn test_row(key: &str, name: &str, project: &str, state: &'static str, end: &str, since: f64) -> AgentRowData {
        AgentRowData {
            key: key.into(),
            is_worker: true,
            worker_id: Some(key.trim_start_matches("w-").to_string()),
            session_pid: None,
            name: name.into(),
            project: project.into(),
            workspace_id: String::new(),
            workspace_name: String::new(),
            cohort: String::new(),
            line: String::new(),
            card: String::new(),
            question: String::new(),
            summary: String::new(),
            doing: None,
            cwd: String::new(),
            role: String::new(),
            parent_id: String::new(),
            state,
            end: end.into(),
            bad: end == "failed",
            quiet: false,
            archived: false,
            fresh: false,
            since,
            search_haystack: String::new(),
        }
    }

    #[test]
    fn grouped_agents_rank_sort_health_and_group_order() {
        let rows = [
            test_row("w-done", "done", "alpha", "done", "done", 400.0),
            test_row("w-run2", "run2", "alpha", "work", "running", 150.0),
            test_row("w-run1", "run1", "alpha", "work", "running", 250.0),
            test_row("w-fail1", "fail1", "alpha", "done", "failed", 200.0),
            test_row("w-fail2", "fail2", "alpha", "done", "failed", 300.0),
            test_row("w-ask-new", "ask-new", "alpha", "ask", "asking", 120.0),
            test_row("w-ask-old", "ask-old", "alpha", "ask", "asking", 90.0),
            test_row("w-idle", "idle", "alpha", "idle", "idle", 50.0),
        ];
        let mut sorted: Vec<&AgentRowData> = rows.iter().collect();
        sorted.sort_by(|a, b| agent_order(a, b));
        let names: Vec<&str> = sorted.iter().map(|r| r.name.as_str()).collect();
        assert_eq!(names, vec!["ask-old", "ask-new", "fail2", "fail1", "run1", "run2", "idle", "done"]);
        assert_eq!((agent_rank(&rows[0]), agent_rank(&rows[7])), (4, 3));
        let hc = agent_health(rows.iter());
        assert_eq!((hc.ask, hc.failed, hc.run, hc.idle, hc.done), (2, 2, 2, 1, 1));

        let mut general_ask = test_row("w-ga", "ga", "General", "ask", "asking", 10.0);
        general_ask.parent_id.clear();
        let alpha_fail = test_row("w-af", "af", "alpha", "done", "failed", 500.0);
        let beta_run = test_row("w-br", "br", "beta", "work", "running", 600.0);
        let refs = vec![&general_ask, &alpha_fail, &beta_run];
        let groups = build_agent_groups(&refs, "project");
        let titles: Vec<&str> = groups.iter().map(|g| g.title.as_str()).collect();
        assert_eq!(titles, vec!["General", "alpha", "beta"]);
        let alpha_new = test_row("w-an", "an", "alpha", "work", "running", 900.0);
        let alpha_old = test_row("w-ao", "ao", "alpha", "work", "running", 100.0);
        let refs2 = vec![&alpha_fail, &alpha_old, &alpha_new];
        let groups2 = build_agent_groups(&refs2, "project");
        let alpha_rows: Vec<&str> = groups2[0].rows.iter().map(|r| r.name.as_str()).collect();
        assert_eq!(alpha_rows, vec!["af", "an", "ao"]);
    }

    #[test]
    fn grouped_agents_lead_nesting_rolls_deeper_descendants_to_one_level() {
        let mut lead = test_row("w-lead", "lead", "alpha", "work", "running", 100.0);
        lead.role = "lead".into();
        let mut child = test_row("w-child", "child", "alpha", "work", "running", 110.0);
        child.parent_id = "lead".into();
        let mut grand = test_row("w-grand", "grand", "alpha", "done", "done", 120.0);
        grand.parent_id = "child".into();
        let mut orphan = test_row("w-root", "root", "alpha", "done", "done", 130.0);
        orphan.parent_id = "missing".into();
        let rows = vec![&lead, &child, &grand, &orphan];
        let (roots, children) = agent_tree(&rows);
        let root_names: Vec<&str> = roots.iter().map(|r| r.name.as_str()).collect();
        assert_eq!(root_names, vec!["lead", "root"]);
        let lead_kids: Vec<&str> = children.get("w-lead").unwrap().iter().map(|r| r.name.as_str()).collect();
        assert_eq!(lead_kids, vec!["child", "grand"]);
        assert!(!children.contains_key("w-child"));
    }

    #[test]
    fn worker_to_row_maps_blocked_and_idle_and_finds_implicit_lead() {
        let live = HashMap::new();
        let blocked = WorkerInfo {
            id: "b1".into(),
            name: "blocked".into(),
            state: "blocked".into(),
            updated: 10.0,
            ..Default::default()
        };
        let row = worker_to_row(&blocked, &live, 100.0);
        assert_eq!(row.state, "blocked");
        assert_eq!(agent_rank(&row), 0);
        assert_eq!(agent_health(std::iter::once(&row)).ask, 1);
        let idle = WorkerInfo {
            id: "i1".into(),
            name: "idle".into(),
            state: "idle".into(),
            updated: 10.0,
            ..Default::default()
        };
        let row = worker_to_row(&idle, &live, 100.0);
        assert_eq!(row.state, "idle");
        assert_eq!(agent_rank(&row), 3);

        let mut lead = test_row("w-lead", "lead", "alpha", "work", "running", 100.0);
        lead.role.clear();
        let mut child = test_row("w-child", "child", "alpha", "work", "running", 110.0);
        child.parent_id = "lead".into();
        let mut explicit = test_row("w-exp", "exp", "alpha", "work", "running", 120.0);
        explicit.role = "lead".into();
        let all = vec![TriageRow::from_row(&lead), TriageRow::from_row(&child), TriageRow::from_row(&explicit)];
        assert_eq!(find_selected_lead(&[TriageRow::from_row(&lead)], &all).map(|r| r.key), Some("w-lead".into()));
        assert_eq!(find_selected_lead(&[TriageRow::from_row(&explicit)], &all).map(|r| r.key), Some("w-exp".into()));
        assert!(find_selected_lead(&[TriageRow::from_row(&child)], &all).is_none());
    }

    #[test]
    fn grouped_agents_stop_idle_never_selects_active_workers() {
        let mut lead = test_row("w-lead", "lead", "alpha", "work", "running", 100.0);
        lead.role = "lead".into();
        let selected = vec![
            TriageRow::from_row(&lead),
            TriageRow::from_row(&test_row("w-fail", "fail", "alpha", "done", "failed", 90.0)),
            TriageRow::from_row(&test_row("w-idle", "idle", "alpha", "idle", "idle", 80.0)),
        ];
        let idle = idle_selection(&selected);
        assert_eq!(idle.len(), 1);
        assert_eq!(idle[0].key, "w-idle");
        let stoppable = stoppable_selection(&selected);
        assert_eq!(stoppable.len(), 2);
        assert!(stoppable.iter().any(|r| r.key == "w-lead"));
        assert!(!stoppable.iter().any(|r| r.key == "w-fail"));
    }

    #[test]
    fn build_detail_timeline_pairs_tool_results_and_groups_activity() {
        let events = vec![
            ev(json!({"id": 1, "t": 100.0, "type": "user", "text": "run tests"})),
            ev(json!({"id": 2, "t": 101.0, "type": "reasoning", "text": "checking cargo"})),
            ev(json!({"id": 3, "t": 102.0, "type": "tool", "tool_id": "t1", "name": "Bash", "command": "cargo test"})),
            ev(json!({"id": 4, "t": 103.0, "type": "tool_result", "tool_id": "t1", "output": "ok 42 passed"})),
            ev(json!({"id": 5, "t": 104.0, "type": "assistant", "text": "All green."})),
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
        // Update events fold into the collapsible Activity group instead of rendering as messages.
        let events = vec![
            ev(json!({"id": 1, "t": 100.0, "type": "user", "text": "do the thing"})),
            ev(json!({"id": 2, "t": 101.0, "type": "update", "text": "reading files"})),
            ev(json!({"id": 3, "t": 102.0, "type": "update", "text": "planning changes"})),
            ev(json!({"id": 4, "t": 103.0, "type": "tool", "tool_id": "t1", "name": "Bash", "command": "ls"})),
            ev(json!({"id": 5, "t": 104.0, "type": "update", "text": "   "})),
            ev(json!({"id": 6, "t": 105.0, "type": "reasoning", "text": "almost done"})),
            ev(json!({"id": 7, "t": 106.0, "type": "assistant", "text": "Done."})),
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
            ev(json!({"id": 1, "t": 100.0, "type": "update", "text": "thinking..."})),
            ev(json!({"id": 2, "t": 101.0, "type": "update", "text": "still thinking"})),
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
        let ev = ev(json!({"id": "t3:0", "type": "assistant", "text": "ok"}));
        assert_eq!(ev.id, 0);
        assert_eq!(event_stable_key(&ev, 7), "t3:0");
    }

    #[test]
    fn detail_hop_events_classify_and_stay_event_items() {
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
