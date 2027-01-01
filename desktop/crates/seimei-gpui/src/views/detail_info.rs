//! Detail page sheets: DetailInfo, ThreadTune ("Change <name>"), MakeShikigami, RenameThread, and SendThreadSummary.

use gpui::prelude::*;
use gpui::{Context, Div, ElementId, FontWeight, SharedString, div, px};
use seimei_client::format::{
    at_local, capitalize_first, clock_local, duration, fmt_tokens, fmt_usd, home_path, human_effort, human_model,
    now_secs,
};
use serde_json::Value;

use super::{
    ActionBtnTone, action_stack_btn, clean_card_label, disabled_pill, field_label, form_field, form_field_block,
    kv_row, mode_label, mode_note, sheet_footer,
};
use crate::app::SeimeiApp;
use crate::assets::{Icon, icon};
use crate::components::widgets::{
    apply_stateful_group_radii, connected_segmented_button, filled_pill, m3_switch, modal_sheet, tonal_pill,
};
use crate::shapes::morph_loader;
use crate::state::{ActiveSheet, ConfirmAction, ConfirmDialog, DetailKind, DetailPageState};
use crate::theme::{AlphaExt, M3Shape, M3Type, state_layer_hover};

/// Resolves a thread's promoted shikigami ID across both wire (`shikigami`) and Rust alias (`worker_id`) keys.
fn promoted_worker_id(app: &SeimeiApp, detail: &DetailPageState) -> String {
    if let DetailKind::Thread(id) = &detail.kind
        && let Some(wid) = app
            .state
            .threads
            .iter()
            .chain(app.state.threads_all.iter())
            .find(|t| &t.id == id)
            .and_then(|t| t.worker_id.as_deref())
            .filter(|s| !s.is_empty())
    {
        return wid.to_string();
    }
    detail.meta["shikigami"].as_str().or_else(|| detail.meta["worker_id"].as_str()).unwrap_or("").to_string()
}

/// Returns true when a worker is in a non-active state and can be archived or unarchived.
fn worker_can_archive(state: &str) -> bool {
    !matches!(state, "starting" | "running" | "asking" | "released")
}

/// Returns true when a user session can be interrupted via `/stop`.
fn session_stoppable(meta: &Value) -> bool {
    let st = meta["status"].as_str().or_else(|| meta["state"].as_str()).unwrap_or("");
    if !matches!(st, "busy" | "running") {
        return false;
    }
    if let Some(flag) = meta["stoppable"].as_bool() {
        return flag;
    }
    let reach = meta["reach"].as_str().unwrap_or("");
    let kind = meta["kind"].as_str().unwrap_or("");
    reach.is_empty() || kind == "dsh"
}

/// Resolves model and effort lists from the normalized v1.0 harness registry (canonical IDs, no `acp:` prefixes).
/// Prefers `harnesses.items` with capabilities and falls back to `harnesses.list`.
fn harness_options(
    harnesses: Option<&Value>,
    row: &Value,
    is_thread: bool,
    session_harness: Option<&str>,
) -> (Vec<String>, Vec<String>) {
    let default_models = || vec!["opus".into(), "sonnet".into(), "haiku".into()];
    let default_efforts = || vec!["low".into(), "medium".into(), "high".into(), "xhigh".into(), "max".into()];
    let cur_model = row["model"].as_str().filter(|s| !s.is_empty());
    let entries = harnesses.map(seimei_client::models::harness_entries).unwrap_or_default();
    let canonical = |raw: &str| seimei_client::models::canonical_harness_id(raw);

    let explicit = row["harness"].as_str().map(canonical).filter(|s| !s.is_empty());
    let mut entry = explicit.as_ref().and_then(|id| entries.iter().find(|e| e["id"].as_str() == Some(id.as_str())));
    if entry.is_none()
        && let Some(id) = session_harness.map(canonical).filter(|s| !s.is_empty())
    {
        entry = entries.iter().find(|e| e["id"].as_str() == Some(id.as_str()));
    }
    if entry.is_none()
        && let Some(model) = cur_model
    {
        entry = entries
            .iter()
            .find(|e| e["models"].as_array().is_some_and(|arr| arr.iter().any(|x| x.as_str() == Some(model))));
    }
    if entry.is_none() {
        let fallback = (if is_thread { harnesses.and_then(|h| h.get("thread")).and_then(Value::as_str) } else { None })
            .or_else(|| harnesses.and_then(|h| h.get("default")).and_then(Value::as_str))
            .map(canonical)
            .filter(|s| !s.is_empty());
        entry = fallback
            .as_ref()
            .and_then(|id| entries.iter().find(|e| e["id"].as_str() == Some(id.as_str())))
            .or_else(|| entries.first());
    }

    let models = if let Some(arr) = row["models"].as_array().filter(|a| !a.is_empty()) {
        arr.iter().filter_map(|v| v.as_str().map(String::from)).collect()
    } else if let Some(e) = entry {
        let base: Vec<String> = e["models"]
            .as_array()
            .map(|a| a.iter().filter_map(|v| v.as_str().map(String::from)).collect())
            .unwrap_or_default();
        if base.is_empty() {
            Vec::new()
        } else {
            let mut out = base;
            if let Some(m) = cur_model
                && !out.iter().any(|x| x == m)
            {
                out.insert(0, m.to_string());
            }
            out
        }
    } else {
        let mut out = default_models();
        if let Some(m) = cur_model
            && !out.iter().any(|x| x == m)
        {
            out.insert(0, m.to_string());
        }
        out
    };

    let row_effort_off =
        row["effort_supported"].as_bool() == Some(false) || row["supports_effort"].as_bool() == Some(false);
    let efforts = if row_effort_off {
        Vec::new()
    } else if let Some(arr) = row["efforts"].as_array() {
        arr.iter().filter_map(|v| v.as_str().map(String::from)).collect()
    } else if let Some(e) = entry {
        let supported = e["capabilities"]["effort"].as_bool().unwrap_or(true);
        if !supported {
            Vec::new()
        } else if let Some(arr) = e["efforts"].as_array().filter(|a| !a.is_empty()) {
            arr.iter().filter_map(|v| v.as_str().map(String::from)).collect()
        } else {
            default_efforts()
        }
    } else {
        default_efforts()
    };

    (models, efforts)
}

/// Formats the 5-row worker/thread metrics list matching `workerMetrics()` in `web/agents.js:1569-1583`.
fn format_worker_metrics(m: &Value, brand: &str) -> Vec<(&'static str, String)> {
    let mut rows = Vec::with_capacity(5);
    let usd = m["usd"].as_f64().unwrap_or(0.0);
    let adopted = m["adopted"].as_bool().unwrap_or(false);
    let cost_val = if adopted { format!("{}, with its time as your session", fmt_usd(usd)) } else { fmt_usd(usd) };
    rows.push(("Cost", cost_val));

    let tok = &m["tokens"];
    let tin = tok["input"].as_u64().unwrap_or(0);
    let cr = tok["cache_read"].as_u64().unwrap_or(0);
    let cw = tok["cache_write"].as_u64().unwrap_or(0);
    let tout = tok["output"].as_u64().unwrap_or(0);
    rows.push((
        "Tokens",
        format!("{} in, {} read, {} write, {} out", fmt_tokens(tin), fmt_tokens(cr), fmt_tokens(cw), fmt_tokens(tout)),
    ));

    let wall = m["wall"].as_f64().unwrap_or(0.0);
    let busy = m["busy"].as_f64().unwrap_or(0.0);
    rows.push(("Time", format!("{}, busy {}", duration(wall), duration(busy))));

    let followups = m["followups"].as_u64().unwrap_or(0);
    let by_seimei = m["followups_by"]["seimei"].as_u64().unwrap_or(0);
    let by_user = m["followups_by"]["user"].as_u64().unwrap_or(0);
    let asks = m["asks"].as_u64().unwrap_or(0);
    let mut by_parts = Vec::new();
    if by_seimei > 0 {
        by_parts.push(format!("{by_seimei} from {brand}"));
    }
    if by_user > 0 {
        by_parts.push(format!("{by_user} from you"));
    }
    let mut round_parts = Vec::new();
    if followups > 0 {
        let times = if followups == 1 { "Once".into() } else { format!("{followups} times") };
        if by_parts.is_empty() {
            round_parts.push(times);
        } else {
            round_parts.push(format!("{times} ({})", by_parts.join(", ")));
        }
    } else {
        round_parts.push("Never".into());
    }
    if asks > 0 {
        round_parts.push(if asks == 1 { "1 question".into() } else { format!("{asks} questions") });
    }
    rows.push(("Reopened", round_parts.join(", ")));

    if let Some(tunes) = m["tunes"].as_array().filter(|a| !a.is_empty()) {
        let joined: Vec<String> = tunes
            .iter()
            .filter_map(|x| {
                let what = x["what"].as_str()?;
                let ts = x["t"].as_f64().unwrap_or(0.0);
                Some(format!("{what} at {}", clock_local(ts)))
            })
            .collect();
        if !joined.is_empty() {
            rows.push(("Changes", joined.join(", ")));
        }
    }
    rows
}

pub fn render_detail_info_sheet(app: &SeimeiApp, cx: &mut Context<SeimeiApp>) -> Div {
    let t = &app.theme;
    let now = now_secs();
    let mut box_el = div().flex().flex_col().gap(px(12.0));

    if let Some(detail) = &app.state.detail {
        let default_name = match &detail.kind {
            DetailKind::Worker(_) => "Shikigami",
            DetailKind::Session(_) => "Session",
            DetailKind::Thread(_) | DetailKind::DraftThread { .. } => "Project",
        };
        let name = detail.meta["name"].as_str().filter(|s| !s.is_empty()).unwrap_or(default_name).to_string();
        let role_sub = match &detail.kind {
            DetailKind::Worker(_) => "Shikigami".to_string(),
            DetailKind::Session(_) => {
                let k = detail.meta["kind"].as_str().unwrap_or("");
                if k.is_empty() { "Session".into() } else { format!("Session {k}") }
            }
            DetailKind::Thread(_) | DetailKind::DraftThread { .. } => "Project".to_string(),
        };

        // Header (`dhead`: name + role subtitle).
        box_el = box_el.child(
            div()
                .flex()
                .flex_col()
                .gap(px(2.0))
                .child(M3Type::TITLE_LG.apply(div().text_color(t.text)).child(name.clone()))
                .child(M3Type::BODY_SM.apply(div().text_color(t.text_3)).child(role_sub)),
        );

        let model = detail.meta["model"].as_str().unwrap_or("");
        let effort = detail.meta["effort"].as_str().or_else(|| detail.meta["effort_now"].as_str()).unwrap_or("");
        let effort_next = detail.meta["effort_next"].as_str().unwrap_or("");
        let mode = detail.meta["mode"].as_str().unwrap_or("default");
        let cwd = detail.meta["cwd"].as_str().unwrap_or("");
        let card = detail.meta["card"].as_str().unwrap_or("");
        let shiki = promoted_worker_id(app, detail);
        let state = detail.meta["state"].as_str().or_else(|| detail.meta["status"].as_str()).unwrap_or("idle");
        let archived = detail.meta["archived"].as_bool().unwrap_or(false);
        let quiet = detail.meta["quiet"].as_bool().unwrap_or(false);
        let ctx_pct = detail.meta["context"].as_f64().or_else(|| detail.meta["context_pct"].as_f64());

        // Permission card wait notice (`dwait`) with Lock icon.
        if !card.is_empty() {
            box_el = box_el.child(
                div()
                    .px(px(12.0))
                    .py(px(10.0))
                    .rounded(px(M3Shape::MD))
                    .bg(t.warn_container)
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .child(icon(Icon::Lock, 16.0, t.on_warn_container))
                    .child(
                        M3Type::BODY_MD
                            .apply(div().flex_1().min_w_0().text_color(t.on_warn_container))
                            .child(format!("Needs you: {}", clean_card_label(card))),
                    ),
            );
        }

        if matches!(detail.kind, DetailKind::Thread(_)) && !shiki.is_empty() {
            let wid_open = shiki.clone();
            box_el = box_el.child(
                div()
                    .px(px(12.0))
                    .py(px(8.0))
                    .rounded(px(M3Shape::MD))
                    .bg(t.container_high)
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(8.0))
                    .child(div().text_size(px(13.0)).text_color(t.text_2).child("Became a shikigami (read-only)"))
                    .child(tonal_pill("det-open-shiki", "Open", t).h(px(32.0)).px(px(14.0)).on_click(cx.listener(
                        move |app, _, _, cx| {
                            app.state.sheet = None;
                            app.open_worker_detail(wid_open.clone(), cx);
                        },
                    ))),
            );
        }

        let is_thread = matches!(detail.kind, DetailKind::Thread(_));
        let is_worker = matches!(detail.kind, DetailKind::Worker(_));
        let tunable = (is_worker && !matches!(state, "released" | "laptop")) || (is_thread && shiki.is_empty());
        let (models, efforts) = if tunable {
            harness_options(app.state.harnesses.as_ref(), &detail.meta, is_thread, app.state.session.harness.as_deref())
        } else {
            (Vec::new(), Vec::new())
        };

        let effort_display = if !effort_next.is_empty() {
            format!("{} -> {} (next turn)", human_effort(effort), human_effort(effort_next))
        } else if !effort.is_empty() {
            if is_worker && detail.meta["effort"].as_str().is_none() {
                format!("{} (default)", human_effort(effort))
            } else {
                human_effort(effort)
            }
        } else {
            "Default".into()
        };

        // Tunable 48px M3E segmented action rows opening `Change <name>`
        if tunable {
            let mut tune_rows: Vec<(&'static str, String)> = Vec::with_capacity(3);
            if !models.is_empty() {
                tune_rows.push(("Model", human_model(model)));
            }
            if !efforts.is_empty() {
                tune_rows.push(("Effort", effort_display.clone()));
            }
            tune_rows.push(("Permissions", mode_label(mode).to_string()));
            let total_rows = tune_rows.len() + usize::from(is_worker);

            let mut grp = div().w_full().flex().flex_col().gap(px(2.0));
            for (idx, (k, v)) in tune_rows.into_iter().enumerate() {
                let bg = t.surface_low;
                let hover = state_layer_hover(t.text, bg);
                let row = apply_stateful_group_radii(
                    div()
                        .id(ElementId::Name(SharedString::from(format!("det-tune-row-{idx}"))))
                        .w_full()
                        .h(px(48.0))
                        .px(px(16.0))
                        .bg(bg),
                    idx,
                    total_rows,
                    M3Shape::LG,
                    M3Shape::XS,
                )
                .flex()
                .items_center()
                .gap(px(10.0))
                .cursor_pointer()
                .hover(move |s| s.bg(hover))
                .on_click(cx.listener(|app, _, _, cx| app.open_tune_sheet(cx)))
                .child(M3Type::BODY_MD.apply(div().text_color(t.text_2)).child(k))
                .child(
                    M3Type::BODY_MD.apply(div().flex_1().min_w_0().text_color(t.text).text_right().truncate()).child(v),
                )
                .child(icon(Icon::ChevronRight, 18.0, t.text_3));
                grp = grp.child(row);
            }
            if let DetailKind::Worker(id) = &detail.kind {
                let wid = id.clone();
                let bg = t.surface_low;
                let idx = total_rows - 1;
                let quiet_row = apply_stateful_group_radii(
                    div().id("det-tune-quiet").w_full().h(px(48.0)).px(px(16.0)).bg(bg),
                    idx,
                    total_rows,
                    M3Shape::LG,
                    M3Shape::XS,
                )
                .flex()
                .items_center()
                .gap(px(10.0))
                .child(M3Type::BODY_MD.apply(div().flex_1().text_color(t.text_2)).child("Wakeups"))
                .child(M3Type::BODY_SM.apply(div().text_color(t.text_3)).child(if quiet { "Muted" } else { "On" }))
                .child(m3_switch("det-quiet-sw", !quiet, t).on_click(cx.listener(
                    move |app, _, _, cx| {
                        app.toggle_worker_quiet(wid.clone(), !quiet, cx);
                    },
                )));
                grp = grp.child(quiet_row);
            }
            box_el = box_el.child(grp);
        }

        // Two-column `dl.kv` facts table
        let mut fact_rows: Vec<(&'static str, String, bool)> = Vec::new();
        let mut push_fact = |k: &'static str, v: String, mono: bool| {
            if !v.is_empty() {
                fact_rows.push((k, v, mono));
            }
        };

        if !cwd.is_empty() {
            push_fact("Folder", home_path(cwd), true);
        }
        let has_wt = detail.meta["worktree"].is_object();
        if let Some(wt) = detail.meta["worktree"].as_object() {
            let br = wt.get("branch").and_then(Value::as_str).unwrap_or("");
            let repo = wt.get("repo").and_then(Value::as_str).map(home_path).unwrap_or_default();
            let rem = if wt.get("removed").and_then(Value::as_bool).unwrap_or(false) { " (removed)" } else { "" };
            if !br.is_empty() {
                push_fact("Worktree", format!("{br} of {repo}{rem}"), true);
            }
        }
        if matches!(detail.kind, DetailKind::Session(_))
            && let Some(d) = &detail.diff
        {
            if !has_wt && let Some(br) = d["branch"].as_str().filter(|s| !s.is_empty()) {
                push_fact("Branch", br.to_string(), true);
            }
            let total_files = d["total_files"].as_u64().unwrap_or(0);
            if total_files > 0 {
                let adds = d["total_additions"].as_u64().unwrap_or(0);
                let dels = d["total_deletions"].as_u64().unwrap_or(0);
                let ui_n = d["ui_files_changed"].as_array().map(Vec::len).unwrap_or(0)
                    + d["ui_files_truncated"].as_u64().unwrap_or(0) as usize;
                let ui_part = if ui_n > 0 { format!(", {ui_n} UI") } else { String::new() };
                let noun = if total_files == 1 { "file" } else { "files" };
                push_fact("Changes", format!("{total_files} {noun} (+{adds}/-{dels}{ui_part})"), false);
            }
        }
        if (!tunable || models.is_empty()) && !model.is_empty() {
            push_fact("Model", human_model(model), false);
        }
        if !tunable {
            if !effort.is_empty() {
                push_fact("Effort", effort_display, false);
            }
            if is_worker || is_thread {
                push_fact("Permissions", mode_label(mode).to_string(), false);
            }
            if is_worker {
                push_fact("Wakeups", if quiet { "Muted".into() } else { "On".into() }, false);
            }
        }
        if let Some(cap) = detail.meta["context_cap"].as_str().filter(|s| !s.is_empty()) {
            push_fact("Compacts at", cap.to_string(), false);
        } else if let Some(cap) = detail.meta["context_cap"].as_u64() {
            push_fact("Compacts at", format!("{cap}%"), false);
        }
        if let Some(subs) = detail.meta["subagents"].as_u64().filter(|&n| n > 0) {
            push_fact("Subagents", subs.to_string(), false);
        } else if let Some(subs) = detail.meta["subagents"].as_str().filter(|s| !s.is_empty()) {
            push_fact("Subagents", subs.to_string(), false);
        }
        let channels: Vec<&str> = detail.meta["channels"]
            .as_array()
            .map(|a| a.iter().filter_map(|c| c.as_str()).collect())
            .unwrap_or_default();
        if !channels.is_empty() {
            let listed = channels.iter().map(|c| format!("#{c}")).collect::<Vec<_>>().join(", ");
            push_fact("Channels", listed, true);
        }
        if let Some(peers) = detail.meta["can_message"].as_array().filter(|a| !a.is_empty()) {
            push_fact("Linked peers", format!("{} linked", peers.len()), false);
        }
        if let Some(pct) = ctx_pct {
            push_fact("Context", format!("{}% used", pct.round() as u32), false);
        }
        let ts_field = if matches!(detail.kind, DetailKind::Session(_)) {
            detail.meta["active"].as_f64().or_else(|| detail.meta["updated"].as_f64()).unwrap_or(0.0)
        } else {
            detail.meta["created"].as_f64().unwrap_or(0.0)
        };
        if ts_field > 0.0 {
            let lbl = if matches!(detail.kind, DetailKind::Session(_)) { "Last active" } else { "Started" };
            let raw_at = at_local(ts_field, now);
            let formatted = if let Some(rest) = raw_at.strip_prefix("at ") {
                format!("Today at {rest}")
            } else {
                capitalize_first(&raw_at)
            };
            push_fact(lbl, formatted, false);
        }
        if let Some(m) = &detail.metrics {
            for (k, v) in format_worker_metrics(m, &app.state.brand) {
                push_fact(k, v, false);
            }
        }
        if !fact_rows.is_empty() {
            let mut facts = div().w_full().flex().flex_col().gap(px(2.0));
            for (k, v, mono) in fact_rows {
                facts = facts.child(kv_row(k, v, mono, t));
            }
            box_el = box_el.child(facts);
        }

        // Full-width 48px stacked icon action buttons
        let mut acts = div().w_full().flex().flex_col().gap(px(8.0)).mt(px(4.0));
        let mut has_acts = false;
        if let DetailKind::Worker(id) = &detail.kind {
            let is_active = matches!(state, "starting" | "running" | "asking");
            let can_laptop = !matches!(state, "laptop" | "released") && detail.meta["started"] != Value::Bool(false);
            if can_laptop {
                has_acts = true;
                let wid_term = id.clone();
                let armed = detail.laptop_confirm_pending && is_active;
                let lbl = if armed { "Stop and open in terminal".into() } else { "Open in terminal".into() };
                let tone = if armed { ActionBtnTone::Danger } else { ActionBtnTone::Tonal };
                acts = acts.child(action_stack_btn("det-term", Icon::Laptop, lbl, tone, false, t).on_click(
                    cx.listener(move |app, _, _, cx| {
                        if is_active && !armed {
                            if let Some(d) = &mut app.state.detail {
                                d.laptop_confirm_pending = true;
                            }
                            cx.notify();
                        } else {
                            app.open_worker_in_terminal(wid_term.clone(), cx);
                        }
                    }),
                ));
            }
            if is_active {
                has_acts = true;
                let wid_stop = id.clone();
                acts = acts.child(
                    action_stack_btn(
                        "det-stop",
                        Icon::StopSquare,
                        format!("Stop {name}"),
                        ActionBtnTone::Danger,
                        false,
                        t,
                    )
                    .on_click(cx.listener(move |app, _, _, cx| {
                        app.state.confirm = Some(ConfirmDialog {
                            headline: "Stop agent?".into(),
                            body: "Interrupts the running shikigami immediately.".into(),
                            confirm_label: "Stop".into(),
                            danger: true,
                            action: ConfirmAction::StopWorker(wid_stop.clone()),
                        });
                        cx.notify();
                    })),
                );
            }
            if worker_can_archive(state) {
                has_acts = true;
                acts = acts.child(
                    action_stack_btn(
                        "det-arch",
                        Icon::Archive,
                        if archived { "Unarchive".into() } else { "Archive".into() },
                        ActionBtnTone::Tonal,
                        false,
                        t,
                    )
                    .on_click(cx.listener(move |app, _, _, cx| app.archive_detail_target(!archived, cx))),
                );
            }
        } else if let DetailKind::Thread(id) = &detail.kind {
            has_acts = true;
            let tid_cmp = id.clone();
            let tid_ren = id.clone();
            let tid_shiki = id.clone();
            let tid_del = id.clone();
            let del_name = name.clone();
            if shiki.is_empty() {
                let compact_disabled = matches!(state, "running" | "starting");
                let mut cmp_btn = action_stack_btn(
                    "det-compact",
                    Icon::Expand,
                    "Compact context".into(),
                    ActionBtnTone::Tonal,
                    compact_disabled,
                    t,
                );
                if !compact_disabled {
                    cmp_btn = cmp_btn.on_click(cx.listener(move |app, _, _, cx| {
                        app.compact_thread(tid_cmp.clone(), cx);
                    }));
                }
                acts = acts
                    .child(cmp_btn)
                    .child(
                        action_stack_btn("det-rename", Icon::Compose, "Rename".into(), ActionBtnTone::Tonal, false, t)
                            .on_click(cx.listener(move |app, _, _, cx| {
                                app.state.summary_error = None;
                                app.open_sheet(ActiveSheet::RenameThread { thread_id: tid_ren.clone() }, cx);
                            })),
                    )
                    .child(
                        action_stack_btn(
                            "det-make-shiki",
                            Icon::Groups,
                            "Make this a shikigami".into(),
                            ActionBtnTone::Neutral,
                            false,
                            t,
                        )
                        .on_click(cx.listener(move |app, _, _, cx| {
                            app.open_make_shikigami_sheet(tid_shiki.clone(), cx);
                        })),
                    );
            }
            acts = acts
                .child(
                    action_stack_btn(
                        "det-arch",
                        Icon::Archive,
                        if archived { "Unarchive".into() } else { "Archive".into() },
                        ActionBtnTone::Tonal,
                        false,
                        t,
                    )
                    .on_click(cx.listener(move |app, _, _, cx| app.archive_detail_target(!archived, cx))),
                )
                .child(
                    action_stack_btn(
                        "det-del-thread",
                        Icon::Close,
                        "Delete thread".into(),
                        ActionBtnTone::Danger,
                        false,
                        t,
                    )
                    .on_click(cx.listener(move |app, _, _, cx| {
                        app.state.confirm = Some(ConfirmDialog {
                            headline: format!("Delete {del_name}?"),
                            body: "Removes this project and its log permanently.".into(),
                            confirm_label: "Delete".into(),
                            danger: true,
                            action: ConfirmAction::DeleteThread(tid_del.clone()),
                        });
                        cx.notify();
                    })),
                );
        } else if let DetailKind::Session(pid) = detail.kind {
            if session_stoppable(&detail.meta) {
                has_acts = true;
                acts = acts.child(
                    action_stack_btn(
                        "det-stop-sess",
                        Icon::StopSquare,
                        format!("Stop {name}"),
                        ActionBtnTone::Danger,
                        false,
                        t,
                    )
                    .on_click(cx.listener(move |app, _, _, cx| app.stop_detail_session(pid, cx))),
                );
            }
            let can_archive_session = archived || !matches!(state, "busy" | "running" | "waiting");
            if can_archive_session {
                has_acts = true;
                acts = acts.child(
                    action_stack_btn(
                        "det-arch",
                        Icon::Archive,
                        if archived { "Unarchive".into() } else { "Archive".into() },
                        ActionBtnTone::Tonal,
                        false,
                        t,
                    )
                    .on_click(cx.listener(move |app, _, _, cx| app.archive_detail_target(!archived, cx))),
                );
            }
        }
        if has_acts {
            box_el = box_el.child(acts);
        }

        // Collapsible Task / "Now on <id>" card for workers
        if is_worker && let Some(task_text) = detail.meta["task"].as_str().filter(|s| !s.is_empty()) {
            let now_title = detail.meta["now"]["id"]
                .as_str()
                .filter(|s| !s.is_empty())
                .map(|id| format!("Now on {id}"))
                .unwrap_or_else(|| "Task".into());
            let task_open = detail.diff_open;
            let mut task_card =
                div().w_full().rounded(px(M3Shape::MD)).bg(t.surface_low).overflow_hidden().flex().flex_col().child(
                    div()
                        .id("det-task-toggle")
                        .px(px(14.0))
                        .py(px(10.0))
                        .flex()
                        .items_center()
                        .justify_between()
                        .cursor_pointer()
                        .on_click(cx.listener(|app, _, _, cx| {
                            if let Some(d) = &mut app.state.detail {
                                d.diff_open = !d.diff_open;
                            }
                            cx.notify();
                        }))
                        .child(M3Type::LABEL_LG.apply(div().text_color(t.text_2)).child(now_title))
                        .child(icon(if task_open { Icon::ChevronDown } else { Icon::ChevronRight }, 16.0, t.text_3)),
                );
            if task_open {
                task_card = task_card.child(
                    div()
                        .px(px(14.0))
                        .pb(px(12.0))
                        .text_size(px(13.0))
                        .line_height(px(19.0))
                        .text_color(t.text_2)
                        .child(task_text.to_string()),
                );
            }
            box_el = box_el.child(task_card);
        }

        if matches!(detail.kind, DetailKind::Session(_)) {
            let via = detail.meta["via"].as_str();
            let reach = detail.meta["reach"].as_str().filter(|s| !s.is_empty());
            let note = match via {
                Some("seimei") => format!("Relayed via {} (terminal is read-only).", app.state.brand),
                Some("job") => "Messages go to its background job as your replies, as in the agent view.".into(),
                _ => reach.unwrap_or("Typed into its terminal on the server.").to_string(),
            };
            box_el = box_el.child(M3Type::BODY_SM.apply(div().text_color(t.text_3)).child(note));
        }
    }

    modal_sheet(
        "sec-sheet-scrim",
        720.0,
        t,
        cx.listener(|app, _, _, cx| {
            if let Some(d) = &mut app.state.detail {
                d.laptop_confirm_pending = false;
            }
            app.state.sheet = None;
            cx.notify();
        }),
        box_el.into_any_element(),
    )
}

/// Transactional `Change <name>` sheet for Worker and Thread model/effort/permissions
pub fn render_tune_sheet(app: &SeimeiApp, kind: &DetailKind, cx: &mut Context<SeimeiApp>) -> Div {
    let t = &app.theme;
    let is_thread = matches!(kind, DetailKind::Thread(_));
    let mut body = div().flex().flex_col().gap(px(12.0));

    if let Some(detail) = &app.state.detail {
        let name = detail.meta["name"].as_str().filter(|s| !s.is_empty()).unwrap_or(if is_thread {
            "project"
        } else {
            "shikigami"
        });
        let (models, efforts) = harness_options(
            app.state.harnesses.as_ref(),
            &detail.meta,
            is_thread,
            app.state.session.harness.as_deref(),
        );

        body = body.child(M3Type::TITLE_LG.apply(div().text_color(t.text)).child(format!("Change {name}")));

        if !efforts.is_empty() {
            let n = efforts.len();
            let mut row = div().w_full().flex().gap(px(2.0));
            for (i, ef) in efforts.into_iter().enumerate() {
                let selected = detail.tune_effort == ef;
                let pick = ef.clone();
                row = row.child(
                    connected_segmented_button(
                        ElementId::Name(SharedString::from(format!("tune-ef-{i}"))),
                        human_effort(&ef),
                        i,
                        n,
                        selected,
                        false,
                        t.surface_low,
                        t,
                    )
                    .on_click(cx.listener(move |app, _, _, cx| {
                        if let Some(d) = &mut app.state.detail {
                            d.tune_effort = pick.clone();
                        }
                        cx.notify();
                    })),
                );
            }
            body = body.child(field_label("Effort", t)).child(row);
        }

        if !models.is_empty() {
            let n = models.len();
            let mut row = div().w_full().flex().gap(px(2.0));
            for (i, m) in models.into_iter().enumerate() {
                let selected = detail.tune_model == m;
                let pick = m.clone();
                row = row.child(
                    connected_segmented_button(
                        ElementId::Name(SharedString::from(format!("tune-mod-{i}"))),
                        human_model(&m),
                        i,
                        n,
                        selected,
                        false,
                        t.surface_low,
                        t,
                    )
                    .on_click(cx.listener(move |app, _, _, cx| {
                        if let Some(d) = &mut app.state.detail {
                            d.tune_model = pick.clone();
                        }
                        cx.notify();
                    })),
                );
            }
            body = body.child(field_label("Model", t)).child(row);
        }

        let hint = if is_thread {
            "From its next message. A new model rebuilds the cache once."
        } else {
            "From its next turn. A new model rebuilds the cache once."
        };
        body = body.child(M3Type::BODY_SM.apply(div().text_color(t.text_3)).child(hint));

        // Permissions radio list preserving extra/unknown modes (`auto`, `dontAsk`).
        let mut shown_modes: Vec<String> =
            vec!["plan".into(), "default".into(), "acceptEdits".into(), "bypassPermissions".into()];
        let cur_mode = detail.meta["mode"].as_str().unwrap_or("default");
        if !cur_mode.is_empty() && !shown_modes.iter().any(|m| m == cur_mode) {
            shown_modes.insert(3, cur_mode.to_string());
        }
        let n_modes = shown_modes.len();
        let mut mlist = div().w_full().flex().flex_col().gap(px(2.0));
        for (i, m) in shown_modes.into_iter().enumerate() {
            let selected = detail.tune_mode == m;
            let pick = m.clone();
            let bg = if selected { t.primary_container } else { t.surface_low };
            let fg = if selected { t.on_primary_container } else { t.text };
            let sub = if selected { t.on_primary_container.with_alpha(0.8) } else { t.text_3 };
            let note = mode_note(&m);
            let dot = div()
                .size(px(18.0))
                .flex_none()
                .flex()
                .items_center()
                .justify_center()
                .when(selected, |el| el.child(icon(Icon::Check, 16.0, t.primary)));
            let row = apply_stateful_group_radii(
                div()
                    .id(ElementId::Name(SharedString::from(format!("tune-mode-{i}"))))
                    .w_full()
                    .min_h(px(52.0))
                    .px(px(14.0))
                    .py(px(8.0))
                    .bg(bg),
                i,
                n_modes,
                M3Shape::LG,
                M3Shape::XS,
            )
            .flex()
            .items_center()
            .gap(px(12.0))
            .cursor_pointer()
            .on_click(cx.listener(move |app, _, _, cx| {
                if let Some(d) = &mut app.state.detail {
                    d.tune_mode = pick.clone();
                }
                cx.notify();
            }))
            .child(dot)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .child(
                        M3Type::BODY_MD
                            .apply(div().font_weight(FontWeight::MEDIUM).text_color(fg))
                            .child(mode_label(&m).to_string()),
                    )
                    .when(!note.is_empty(), |el| {
                        el.child(M3Type::BODY_SM.apply(div().text_color(sub)).child(note.to_string()))
                    }),
            );
            mlist = mlist.child(row);
        }
        body = body.child(field_label("Permissions", t)).child(mlist);

        if let Some(err) = &app.state.summary_error {
            body = body.child(M3Type::BODY_SM.apply(div().text_color(t.error)).child(err.clone()));
        }

        let saving = detail.tune_saving;
        let apply_btn = if saving {
            disabled_pill("tune-apply-busy", "Saving\u{2026}", t)
        } else {
            filled_pill("tune-apply", "Apply", t)
                .h(px(40.0))
                .on_click(cx.listener(|app, _, _, cx| app.apply_tune_sheet(cx)))
        };
        body = body.child(sheet_footer(
            "tune-cancel",
            |app, _, _, cx| {
                app.state.summary_error = None;
                app.state.sheet = Some(ActiveSheet::DetailInfo);
                cx.notify();
            },
            apply_btn,
            t,
            cx,
        ));
    }

    modal_sheet(
        "sec-sheet-scrim",
        720.0,
        t,
        cx.listener(|app, _, _, cx| {
            app.state.summary_error = None;
            app.state.sheet = Some(ActiveSheet::DetailInfo);
            cx.notify();
        }),
        body.into_any_element(),
    )
}

/// `"Make this a shikigami"` sheet promoting a side thread to a full worker
pub fn render_make_shikigami_sheet(app: &SeimeiApp, thread_id: &str, cx: &mut Context<SeimeiApp>) -> Div {
    let t = &app.theme;
    let tid = thread_id.to_string();
    let task_non_empty = !app.shikigami_task_input.read(cx).value().trim().is_empty();
    let (models, efforts, cur_model, cur_effort, submitting) = match &app.state.detail {
        Some(d) => {
            let (m, e) =
                harness_options(app.state.harnesses.as_ref(), &d.meta, false, app.state.session.harness.as_deref());
            (m, e, d.shikigami_model.clone(), d.shikigami_effort.clone(), d.shikigami_submitting)
        }
        None => (vec!["opus".into(), "sonnet".into(), "haiku".into()], Vec::new(), "opus".into(), "high".into(), false),
    };
    let can_submit = task_non_empty && !submitting;

    let mut body = div()
        .flex()
        .flex_col()
        .gap(px(10.0))
        .child(M3Type::TITLE_LG.apply(div().text_color(t.text)).child("Make this a shikigami"))
        .child(field_label("Name", t))
        .child(form_field(app.shikigami_name_input.clone(), 44.0, t))
        .child(field_label("Folder", t))
        .child(form_field(app.shikigami_cwd_input.clone(), 44.0, t));

    if !models.is_empty() {
        let n = models.len();
        let mut row = div().w_full().flex().gap(px(2.0));
        for (i, m) in models.into_iter().enumerate() {
            let sel = cur_model == m;
            let pick = m.clone();
            row = row.child(
                connected_segmented_button(
                    ElementId::Name(SharedString::from(format!("shiki-mod-{i}"))),
                    human_model(&m),
                    i,
                    n,
                    sel,
                    false,
                    t.surface_low,
                    t,
                )
                .on_click(cx.listener(move |app, _, _, cx| {
                    if let Some(d) = &mut app.state.detail {
                        d.shikigami_model = pick.clone();
                    }
                    cx.notify();
                })),
            );
        }
        body = body.child(field_label("Model", t)).child(row);
    }

    if !efforts.is_empty() {
        let n = efforts.len();
        let mut row = div().w_full().flex().gap(px(2.0));
        for (i, ef) in efforts.into_iter().enumerate() {
            let sel = cur_effort == ef;
            let pick = ef.clone();
            row = row.child(
                connected_segmented_button(
                    ElementId::Name(SharedString::from(format!("shiki-ef-{i}"))),
                    human_effort(&ef),
                    i,
                    n,
                    sel,
                    false,
                    t.surface_low,
                    t,
                )
                .on_click(cx.listener(move |app, _, _, cx| {
                    if let Some(d) = &mut app.state.detail {
                        d.shikigami_effort = pick.clone();
                    }
                    cx.notify();
                })),
            );
        }
        body = body.child(field_label("Effort", t)).child(row);
    }

    body = body.child(field_label("Task", t)).child(form_field_block(app.shikigami_task_input.clone(), 88.0, t));

    if let Some(err) = &app.state.summary_error {
        body = body.child(M3Type::BODY_SM.apply(div().text_color(t.error)).child(err.clone()));
    }

    let submit_btn = if can_submit {
        filled_pill("shiki-summon", "Summon", t)
            .h(px(40.0))
            .on_click(cx.listener(move |app, _, _, cx| app.submit_make_shikigami(tid.clone(), cx)))
    } else {
        disabled_pill("shiki-summon-disabled", if submitting { "Summoning\u{2026}" } else { "Summon" }, t)
    };

    body = body.child(sheet_footer(
        "shiki-cancel",
        |app, _, _, cx| {
            app.state.summary_error = None;
            app.state.sheet = Some(ActiveSheet::DetailInfo);
            cx.notify();
        },
        submit_btn,
        t,
        cx,
    ));

    modal_sheet(
        "sec-sheet-scrim",
        720.0,
        t,
        cx.listener(|app, _, _, cx| {
            app.state.summary_error = None;
            app.state.sheet = Some(ActiveSheet::DetailInfo);
            cx.notify();
        }),
        body.into_any_element(),
    )
}

pub fn render_rename_thread_sheet(app: &SeimeiApp, thread_id: &str, cx: &mut Context<SeimeiApp>) -> Div {
    let t = &app.theme;
    let tid = thread_id.to_string();
    let can_save = !app.thread_rename_input.read(cx).value().trim().is_empty();

    let save_btn = if can_save {
        filled_pill("ren-save", "Save", t).h(px(40.0)).on_click(cx.listener(move |app, _, _, cx| {
            let name = app.thread_rename_input.read(cx).value().trim().to_string();
            app.rename_thread(tid.clone(), name, cx);
        }))
    } else {
        disabled_pill("ren-save-disabled", "Save", t)
    };

    let mut body = div()
        .flex()
        .flex_col()
        .gap(px(10.0))
        .child(M3Type::TITLE_LG.apply(div().text_color(t.text)).child("Rename project"))
        .child(field_label("Name", t))
        .child(form_field(app.thread_rename_input.clone(), 44.0, t));

    if let Some(err) = &app.state.summary_error {
        body = body.child(M3Type::BODY_SM.apply(div().text_color(t.error)).child(err.clone()));
    }

    body = body.child(sheet_footer(
        "ren-back",
        |app, _, _, cx| {
            app.state.summary_error = None;
            app.state.sheet = Some(ActiveSheet::DetailInfo);
            cx.notify();
        },
        save_btn,
        t,
        cx,
    ));

    modal_sheet(
        "sec-sheet-scrim",
        720.0,
        t,
        cx.listener(|app, _, _, cx| {
            app.state.summary_error = None;
            app.state.sheet = None;
            cx.notify();
        }),
        body.into_any_element(),
    )
}

pub fn render_send_thread_summary_sheet(
    app: &SeimeiApp,
    thread_id: &str,
    _summary: &str,
    cx: &mut Context<SeimeiApp>,
) -> Div {
    let t = &app.theme;
    let tid = thread_id.to_string();
    let loading = app.state.summary_loading;
    let err = app.state.summary_error.clone();
    let can_send = !loading && !app.summary_input.read(cx).value().trim().is_empty();

    let editor = if loading {
        div()
            .w_full()
            .min_h(px(112.0))
            .p(px(14.0))
            .rounded(px(M3Shape::MD))
            .bg(t.surface_lowest)
            .border_1()
            .border_color(t.outline_variant)
            .opacity(0.7)
            .flex()
            .items_center()
            .gap(px(10.0))
            .child(morph_loader(22.0, t.primary_container, t.primary, app.freeze_motion))
            .child(div().text_size(px(14.0)).text_color(t.text_3).child("Writing a summary\u{2026}"))
    } else {
        form_field_block(app.summary_input.clone(), 112.0, t)
    };

    let send_btn = if can_send {
        filled_pill("send-sum-go", "Send", t).h(px(40.0)).on_click(cx.listener(move |app, _, _, cx| {
            let text = app.summary_input.read(cx).value().trim().to_string();
            app.post_thread_summary(tid.clone(), text, cx);
        }))
    } else {
        disabled_pill("send-sum-go-disabled", "Send", t)
    };

    let mut body = div()
        .flex()
        .flex_col()
        .gap(px(12.0))
        .child(M3Type::TITLE_LG.apply(div().text_color(t.text)).child(format!("Send to {}", app.state.brand)))
        .child(editor);

    if let Some(msg) = err {
        body = body.child(div().text_size(px(13.0)).text_color(t.error).child(msg));
    }

    body = body.child(sheet_footer(
        "send-sum-cancel",
        |app, _, _, cx| {
            app.state.summary_loading = false;
            app.state.summary_error = None;
            app.state.sheet = None;
            cx.notify();
        },
        send_btn,
        t,
        cx,
    ));

    modal_sheet(
        "sec-sheet-scrim",
        720.0,
        t,
        cx.listener(|app, _, _, cx| {
            app.state.summary_loading = false;
            app.state.summary_error = None;
            app.state.sheet = None;
            cx.notify();
        }),
        body.into_any_element(),
    )
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn worker_can_archive_excludes_active_and_released_states() {
        assert!(!worker_can_archive("starting"));
        assert!(!worker_can_archive("running"));
        assert!(!worker_can_archive("asking"));
        assert!(!worker_can_archive("released"));
        assert!(worker_can_archive("done"));
        assert!(worker_can_archive("stopped"));
        assert!(worker_can_archive("failed"));
        assert!(worker_can_archive("interrupted"));
        assert!(worker_can_archive("laptop"));
    }

    #[test]
    fn harness_options_uses_v1_canonical_items_and_capabilities() {
        let h = json!({
            "default": "claude",
            "items": [
                {"id": "claude", "label": "Claude", "models": ["opus", "sonnet"], "efforts": ["low", "medium", "high", "xhigh", "max"],
                 "capabilities": {"effort": true, "steer": true, "compact": true, "usage": true, "account": false, "resume": true}},
                {"id": "acp:codex", "label": "Codex", "models": ["gpt-5"], "efforts": [],
                 "capabilities": {"effort": false, "steer": true, "compact": false, "usage": true, "account": false, "resume": true}}
            ]
        });
        let row_codex = json!({ "harness": "codex", "model": "gpt-5" });
        let (m, e) = harness_options(Some(&h), &row_codex, false, None);
        assert_eq!(m, vec!["gpt-5"]);
        assert!(e.is_empty());

        let row_custom = json!({ "harness": "claude", "model": "haiku" });
        let (m2, e2) = harness_options(Some(&h), &row_custom, true, None);
        assert_eq!(m2, vec!["haiku", "opus", "sonnet"]);
        assert_eq!(e2.len(), 5);

        let list_fallback =
            json!({"default": "claude", "list": [{"id": "claude", "models": ["opus"], "efforts": ["low"]}]});
        let (m3, e3) = harness_options(Some(&list_fallback), &json!({"harness": "acp:claude"}), false, None);
        assert_eq!(m3, vec!["opus"]);
        assert_eq!(e3, vec!["low"]);
    }

    #[test]
    fn format_worker_metrics_includes_cache_write_time_reopened_and_tunes() {
        let m = json!({
            "usd": 1.25,
            "adopted": true,
            "tokens": { "input": 1200, "cache_read": 50000, "cache_write": 3000, "output": 900 },
            "wall": 120.0,
            "busy": 45.0,
            "followups": 2,
            "followups_by": { "seimei": 1, "user": 1 },
            "asks": 1,
            "tunes": [{ "what": "opus", "t": 1700000000.0 }]
        });
        let rows = format_worker_metrics(&m, "seimei");
        assert_eq!(rows.len(), 5);
        assert!(rows[0].1.contains("with its time as your session"));
        assert!(rows[1].1.contains("write"));
        assert_eq!(rows[2].1, "2m, busy 45s");
        assert!(rows[3].1.contains("2 times"));
        assert!(rows[3].1.contains("1 question"));
        assert!(rows[4].1.starts_with("opus at "));
    }
}
