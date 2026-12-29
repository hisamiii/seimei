//! Server-driven slash commands: registry, GET /api/commands, and inline execution for POST /api/send.

use std::sync::Arc;

use axum::response::Response;
use seimei_core::dispatcher::CommandEvent;
use seimei_core::permissions::MODES;
use seimei_core::tasks::{self, NewTask};
use seimei_core::util::{as_text, chars, now};
use seimei_core::workers::{ACTIVE, NewThread, first_line, stoppable};
use serde_json::{Value, json};

use crate::{ApiError, ApiResult, App, ok};

#[derive(Clone, Copy, Debug)]
pub struct Spec {
    pub name: &'static str,
    pub args: &'static str,
    pub summary: &'static str,
}

pub const COMMANDS: &[Spec] = &[
    Spec { name: "compact", args: "", summary: "Compact dispatcher context now" },
    Spec { name: "stop", args: "[worker]", summary: "Stop the active turn, or a named shikigami" },
    Spec { name: "model", args: "[name]", summary: "Show or switch the dispatcher model, effort, or mode" },
    Spec { name: "task", args: "<title>", summary: "Add an open task to the Tasks board" },
    Spec { name: "thread", args: "<topic>", summary: "Start a read-only side thread" },
    Spec { name: "usage", args: "", summary: "Show today's usage, quota, and cache hit rate" },
    Spec { name: "workers", args: "", summary: "List active and recent shikigami" },
    Spec { name: "watches", args: "", summary: "List active watch rules" },
    Spec { name: "help", args: "", summary: "List available slash commands" },
];

pub fn list_json() -> Value {
    Value::Array(COMMANDS.iter().map(|c| json!({"name": c.name, "args": c.args, "summary": c.summary})).collect())
}

pub async fn list() -> Response {
    ok(list_json())
}

pub fn parse(text: &str) -> Option<(&'static str, &str)> {
    let rest = text.trim().strip_prefix('/')?;
    let (raw_cmd, raw_arg) = rest.find(char::is_whitespace).map_or((rest, ""), |i| (&rest[..i], rest[i..].trim()));
    if raw_cmd.is_empty() {
        return None;
    }
    COMMANDS.iter().find(|c| c.name.eq_ignore_ascii_case(raw_cmd)).map(|s| (s.name, raw_arg))
}

/// Records, deduplicates by `cid`, executes a slash command, and appends its inline reply atomically.
pub(crate) async fn execute(app: &Arc<App>, said: &str, cid: Option<&str>, name: &'static str, arg: &str) -> ApiResult {
    let mut uev = json!({"type": "user", "text": said, "lane": "c"});
    if let Some(c) = cid {
        uev["cid"] = json!(c);
    }
    let user_ev = match app.dispatcher.record_command_event(uev, cid).map_err(|e| {
        eprintln!("seimei: events: {e}");
        ApiError::internal("could not record command")
    })? {
        CommandEvent::Duplicate { id, event, reply } => {
            let mut body = json!({"ok": true, "mode": "command", "command": name, "id": id, "duplicate": true});
            if let Some(ev) = event {
                body["event"] = app.sized(&ev).into_owned();
            }
            if let Some(rep) = reply {
                body["reply"] = app.sized(&rep).into_owned();
            }
            return Ok(ok(body));
        }
        CommandEvent::Fresh(ev) => ev,
    };
    let user_id = user_ev["id"].as_i64().unwrap_or(0);
    let reply_text = run(app, name, arg).await;
    let reply_ev = app
        .events
        .add(json!({"type": "assistant", "text": reply_text, "lane": "c", "re": user_id, "command": name}))
        .map_err(|e| {
            eprintln!("seimei: events: {e}");
            ApiError::internal("could not record command reply")
        })?;
    Ok(ok(
        json!({"ok": true, "mode": "command", "command": name, "id": user_id, "event": app.sized(&user_ev), "reply": app.sized(&reply_ev)}),
    ))
}

pub async fn run(app: &Arc<App>, name: &'static str, arg: &str) -> String {
    match name {
        "compact" => app.dispatcher.compact().await.unwrap_or_else(|why| format!("Could not compact: {why}.")),
        "stop" => cmd_stop(app, arg).await,
        "model" => cmd_model(app, arg).await,
        "task" => cmd_task(app, arg),
        "thread" => cmd_thread(app, arg).await,
        "usage" => cmd_usage(app),
        "workers" => cmd_workers(app),
        "watches" => cmd_watches(app),
        "help" => cmd_help(),
        _ => format!("Unknown command `/{name}`. Run `/help` to list available commands."),
    }
}

fn codes<S: AsRef<str>>(items: &[S]) -> String {
    items.iter().map(|s| format!("`{}`", s.as_ref())).collect::<Vec<_>>().join(", ")
}

async fn cmd_stop(app: &Arc<App>, arg: &str) -> String {
    let target = arg.trim();
    if target.is_empty() {
        let busy = app.dispatcher.busy();
        app.dispatcher.interrupt();
        return if busy { "Stopping the active dispatcher turn." } else { "Dispatcher is already idle." }.into();
    }
    let worker = app
        .pool
        .find(target)
        .or_else(|| app.pool.newest_first().into_iter().find(|w| w.name().eq_ignore_ascii_case(target)));
    let Some(w) = worker else {
        return format!("No shikigami named `{target}`. Run `/workers` to see active and recent shikigami.");
    };
    let state = w.state();
    if !stoppable(&state) {
        return format!("Shikigami `{}` (`{}`) is already **{state}**.", w.name(), w.id);
    }
    w.stop().await;
    format!("Stopped shikigami `{}` (`{}`).", w.name(), w.id)
}

async fn cmd_model(app: &Arc<App>, arg: &str) -> String {
    let ((cur_m, cur_e), cur_mode) = (app.dispatcher.current_model(), app.dispatcher.current_mode());
    let (models, efforts, harness) =
        (app.dispatcher.available_models(), app.dispatcher.available_efforts(), &app.dispatcher.config().harness);
    let arg = arg.trim();
    if arg.is_empty() {
        let mut lines = vec![format!(
            "Dispatcher model: `{cur_m}` | effort: `{}` | mode: `{cur_mode}` (harness: `{harness}`)",
            cur_e.as_deref().unwrap_or("default")
        )];
        if !models.is_empty() {
            lines.push(format!("Models: {}", codes(&models)));
        }
        if !efforts.is_empty() {
            lines.push(format!("Efforts: {}", codes(efforts)));
            lines.push("Switch with `/model <name>`, `/model <effort>`, `/model mode=<mode>`, or combine them.".into());
        } else {
            lines.push("Switch with `/model <name>` or `/model mode=<mode>`.".into());
        }
        return lines.join("\n");
    }
    let tokens: Vec<&str> = arg.split_whitespace().collect();
    if tokens.len() > 3 {
        return model_usage(&models, efforts);
    }
    let (mut chosen_m, mut chosen_e, mut chosen_mode) = (None, None, None);
    let set_once = |slot: &mut Option<String>, val: String| {
        if slot.is_some() {
            false
        } else {
            *slot = Some(val);
            true
        }
    };
    for raw in tokens {
        if let Some(e) = raw.strip_prefix("effort=") {
            let Some(&m) = efforts.iter().find(|x| x.eq_ignore_ascii_case(e)) else {
                return format!("Unknown effort `{e}`.\n{}", model_usage(&models, efforts));
            };
            if !set_once(&mut chosen_e, m.into()) {
                return model_usage(&models, efforts);
            }
        } else if let Some(md) = raw.strip_prefix("mode=") {
            let Some(&m) = MODES.iter().find(|x| x.eq_ignore_ascii_case(md)) else {
                return format!("Unknown mode `{md}`.\n{}", model_usage(&models, efforts));
            };
            if !set_once(&mut chosen_mode, m.into()) {
                return model_usage(&models, efforts);
            }
        } else if let Some(m) = models.iter().find(|x| x.eq_ignore_ascii_case(raw)) {
            if !set_once(&mut chosen_m, m.clone()) {
                return model_usage(&models, efforts);
            }
        } else if let Some(&e) = efforts.iter().find(|x| x.eq_ignore_ascii_case(raw)) {
            if !set_once(&mut chosen_e, e.into()) {
                return model_usage(&models, efforts);
            }
        } else if app.dispatcher.config().on_acp() && models.is_empty() && chosen_m.is_none() {
            chosen_m = Some(raw.into());
        } else {
            return format!("Unknown model or effort `{raw}`.\n{}", model_usage(&models, efforts));
        }
    }
    app.dispatcher
        .tune(chosen_m, chosen_e, chosen_mode)
        .await
        .unwrap_or_else(|why| format!("Could not switch model: {why}."))
}

fn model_usage(models: &[String], efforts: &[&str]) -> String {
    let mut parts = vec!["Usage: `/model [name] [effort] [mode=<mode>]`.".to_string()];
    if !models.is_empty() {
        parts.push(format!("Models: {}", codes(models)));
    }
    if !efforts.is_empty() {
        parts.push(format!("Efforts: {}", codes(efforts)));
    }
    parts.push(format!("Modes: {}", codes(&MODES)));
    parts.join("\n")
}

fn cmd_task(app: &Arc<App>, arg: &str) -> String {
    let title = arg.trim();
    if title.is_empty() {
        return "Usage: `/task <title>` - add an open task to the Tasks board.".into();
    }
    match app.board.lock().unwrap().add(NewTask::new(title, "general", tasks::YOU)) {
        Ok(t) => format!("Added task **{}**: {} (project: `{}`)", t.id, t.title, t.project),
        Err(e) => format!("Could not add task: {e}"),
    }
}

async fn cmd_thread(app: &Arc<App>, arg: &str) -> String {
    let topic = arg.trim();
    if topic.is_empty() {
        return "Usage: `/thread <topic>` - start a read-only side thread.".into();
    }
    let req = NewThread { text: topic.into(), shown: Some(topic.into()), files: vec![], quote: None, by_seimei: false };
    match app.pool.start_thread(req).await {
        Ok(w) => {
            format!("Started side thread **{}** (`{}`)\nOpen in Side threads or `#thread={}`.", w.name(), w.id, w.id)
        }
        Err(e) => format!("Could not start side thread: {e}"),
    }
}

fn fmt_dur(secs: f64, omit_zero: bool) -> String {
    let total = if omit_zero { secs.round() } else { secs }.max(0.0) as u64;
    let (d, h, m) = (total / 86400, (total % 86400) / 3600, (total % 3600) / 60);
    if d > 0 && omit_zero && h == 0 && m == 0 {
        format!("{d}d")
    } else if d > 0 {
        format!("{d}d {h}h")
    } else if h > 0 && omit_zero && m == 0 {
        format!("{h}h")
    } else if h > 0 {
        format!("{h}h {m}m")
    } else {
        format!("{}m", m.max(1))
    }
}

fn fmt_tokens(n: u64) -> String {
    if n >= 1_000_000 {
        format!("{:.1}M", n as f64 / 1_000_000.0)
    } else if n >= 1_000 {
        format!("{:.1}k", n as f64 / 1_000.0)
    } else {
        n.to_string()
    }
}

fn cmd_usage(app: &Arc<App>) -> String {
    let (snap, at, mut lines) = (app.usage.snapshot(), now(), vec![]);
    for (key, h) in snap["by_harness"].as_object().into_iter().flatten() {
        let Some(windows) = h["windows"].as_object().filter(|w| !w.is_empty()) else { continue };
        let title = h["title"].as_str().filter(|s| !s.is_empty()).unwrap_or(key);
        let bits: Vec<String> = windows
            .iter()
            .filter_map(|(wk, w)| {
                let pct = (w["utilization"].as_f64()? * 100.0).round() as i64;
                let label = w["label"].as_str().filter(|s| !s.is_empty()).map(String::from).unwrap_or_else(|| match wk
                    .as_str()
                {
                    "five_hour" => "5h".into(),
                    "seven_day" => "7d".into(),
                    "seven_day_opus" => "7d opus".into(),
                    "seven_day_sonnet" => "7d sonnet".into(),
                    other => other.replace('_', " "),
                });
                let reset = w["resets_at"]
                    .as_f64()
                    .filter(|&r| r > at)
                    .map(|r| format!(" ({})", fmt_dur(r - at, false)))
                    .unwrap_or_default();
                Some(format!("{label}: **{pct}%**{reset}"))
            })
            .collect();
        if !bits.is_empty() {
            lines.push(format!("Quota ({title}): {}", bits.join(" | ")));
        }
    }
    let (mut inp, mut out, mut cr, mut cw, mut turns, mut sessions) = (0u64, 0u64, 0u64, 0u64, 0u64, 0usize);
    for s in snap["today"]["sessions"].as_object().into_iter().flatten().map(|(_, v)| v) {
        let (a, b, c, d, t) = (
            s["input"].as_u64().unwrap_or(0),
            s["output"].as_u64().unwrap_or(0),
            s["cache_read"].as_u64().unwrap_or(0),
            s["cache_write"].as_u64().unwrap_or(0),
            s["turns"].as_u64().unwrap_or(0),
        );
        if a + b + c + d + t > 0 {
            sessions += 1;
        }
        (inp, out, cr, cw, turns) = (inp + a, out + b, cr + c, cw + d, turns + t);
    }
    let total_in = inp + cr + cw;
    if total_in + out > 0 || turns > 0 {
        let hit = if total_in > 0 { (cr as f64 / total_in as f64) * 100.0 } else { 0.0 };
        let t_s = if turns > 0 { format!(" | {turns} turns across {sessions} session(s)") } else { String::new() };
        lines.push(format!(
            "Today: {} in ({} cached, {hit:.1}% cache hit) | {} out{t_s}",
            fmt_tokens(total_in),
            fmt_tokens(cr),
            fmt_tokens(out)
        ));
    }
    if lines.is_empty() { "No usage recorded today yet.".into() } else { lines.join("\n") }
}

fn cmd_workers(app: &Arc<App>) -> String {
    let (mut active, mut recent) = (vec![], vec![]);
    for w in app.pool.newest_first() {
        let rec = w.rec();
        if app.pool.archive.worker(&rec) {
            continue;
        }
        if ACTIVE.contains(&rec.state.as_str()) || matches!(rec.state.as_str(), "starting" | "queued") {
            active.push((w, rec));
        } else {
            recent.push((w, rec));
        }
    }
    if active.is_empty() && recent.is_empty() {
        return "No active or recent shikigami.".into();
    }
    let rem = 12usize.saturating_sub(active.len());
    active.extend(recent.into_iter().take(rem));
    let mut lines = vec![format!("Shikigami ({}):", active.len())];
    for (w, rec) in active {
        let model = match (rec.model.as_str(), rec.effort.as_deref().filter(|s| !s.is_empty())) {
            ("", _) => String::new(),
            (m, Some(e)) => format!(" ({m}/{e})"),
            (m, None) => format!(" ({m})"),
        };
        let task = first_line(&rec.task, 80);
        let suf = if task.is_empty() { String::new() } else { format!(" - {task}") };
        lines.push(format!("- `{}` (`{}`) - **{}**{model}{suf}", w.name(), w.id, rec.state));
    }
    lines.join("\n")
}

fn cmd_watches(app: &Arc<App>) -> String {
    let rows = app.watches.rows();
    if rows.is_empty() {
        return "No active watch rules.".into();
    }
    let mut lines = vec![format!("Active watches ({}):", rows.len())];
    for r in rows.iter().take(20) {
        let (id, group, title) = (as_text(&r["id"]), as_text(&r["group"]), chars(&as_text(&r["title"]), 100));
        let every = r["every"]
            .as_str()
            .filter(|s| !s.is_empty())
            .map(String::from)
            .or_else(|| r["every"].as_f64().filter(|&s| s > 0.0).map(|s| fmt_dur(s, true)));
        let kind = every.map_or(group.clone(), |e| format!("{group}, every {e}"));
        let sub = chars(&as_text(&r["sub"]), 60);
        let detail = if sub.is_empty() || sub == title { String::new() } else { format!(" ({sub})") };
        lines.push(format!("- `{id}` ({kind}) - {title}{detail}"));
    }
    if rows.len() > 20 {
        lines.push(format!("... and {} more.", rows.len() - 20));
    }
    lines.join("\n")
}

fn cmd_help() -> String {
    let mut lines = vec!["Available slash commands:".into()];
    for c in COMMANDS {
        let u = if c.args.is_empty() { format!("/{}", c.name) } else { format!("/{} {}", c.name, c.args) };
        lines.push(format!("- `{u}` - {}", c.summary));
    }
    lines.join("\n")
}
