//! Server-driven slash commands: registry, `GET /api/commands`, and inline execution for `POST /api/send`.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use axum::extract::{Query, State};
use axum::response::Response;
use seimei_core::dispatcher::CommandEvent;
use seimei_core::permissions::MODES;
use seimei_core::tasks::{self, NewTask};
use seimei_core::util::{as_text, chars, now};
use seimei_core::workers::{ACTIVE, NewThread, first_line, stoppable};
use serde_json::{Value, json};

use crate::{ApiError, ApiResult, App, ok, skills};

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
    Spec { name: "fork", args: "[title]", summary: "Fork recent chat context into a new project" },
    Spec { name: "thread", args: "<topic>", summary: "Start a new project" },
    Spec { name: "usage", args: "", summary: "Show today's usage, quota, and cache hit rate" },
    Spec { name: "workers", args: "", summary: "List active and recent shikigami" },
    Spec { name: "watches", args: "", summary: "List active watch rules" },
    Spec { name: "help", args: "", summary: "List available slash commands" },
];

/// A parsed skill slash command: its name, canonical SKILL.md path, and trailing prompt.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SkillInvocation {
    pub name: String,
    pub path: PathBuf,
    pub args: String,
}

/// JSON array of registered built-in commands and discovered skills for GET /api/commands and bootstrap payloads.
pub fn list_json() -> Value {
    list_json_at(None)
}

/// JSON array for a workspace cwd: built-ins first, then skills sorted by name.
pub fn list_json_at(cwd: Option<&Path>) -> Value {
    let mut items: Vec<Value> = COMMANDS
        .iter()
        .map(|c| json!({"name": c.name, "args": c.args, "summary": c.summary, "kind": "builtin"}))
        .collect();
    for s in skills::discover(cwd) {
        items.push(json!({"name": s.name, "args": "[prompt]", "summary": s.summary, "kind": "skill"}));
    }
    Value::Array(items)
}

/// GET /api/commands: the server's registered slash commands and skills, optionally scoped by `?thread=<id>`.
pub async fn list(State(app): State<Arc<App>>, Query(q): Query<HashMap<String, String>>) -> Response {
    let thread_id = q.get("thread").or_else(|| q.get("workspace")).map(|id| id.trim()).filter(|id| !id.is_empty());
    let thread_cwd = thread_id.and_then(|id| app.pool.thread(id)).map(|w| PathBuf::from(w.with_rec(|r| r.cwd.clone())));
    let cwd = thread_cwd.unwrap_or_else(|| app.dispatcher.config().cwd.clone());
    ok(list_json_at(Some(&cwd)))
}

/// Whether a slash token is one of the built-in server commands.
pub(crate) fn is_builtin(name: &str) -> bool {
    COMMANDS.iter().any(|c| c.name.eq_ignore_ascii_case(name))
}

pub fn parse(text: &str) -> Option<(&'static str, &str)> {
    let rest = text.trim().strip_prefix('/')?;
    let (cmd, arg) = rest.find(char::is_whitespace).map_or((rest, ""), |i| (&rest[..i], rest[i..].trim()));
    (!cmd.is_empty()).then(|| COMMANDS.iter().find(|c| c.name.eq_ignore_ascii_case(cmd)).map(|s| (s.name, arg)))?
}

/// Parses `/<skill-name> [args]` against discovered skills for cwd; unmatched or path-like text returns None.
pub fn parse_skill(text: &str, cwd: Option<&Path>) -> Option<SkillInvocation> {
    let trimmed = text.trim();
    let rest = trimmed.strip_prefix('/')?;
    let (raw_name, raw_arg) = match rest.find(char::is_whitespace) {
        Some(i) => (&rest[..i], rest[i..].trim()),
        None => (rest, ""),
    };
    if raw_name.is_empty() {
        return None;
    }
    let skill = skills::discover(cwd).into_iter().find(|s| s.name.eq_ignore_ascii_case(raw_name))?;
    Some(SkillInvocation { name: skill.name, path: skill.path, args: raw_arg.to_string() })
}

/// The agent prompt for a skill invocation, instructing it to read and follow the resolved SKILL.md.
pub fn skill_prompt(inv: &SkillInvocation) -> String {
    let header = format!("[skill: /{} - read and follow {}]", inv.name, inv.path.display());
    if inv.args.is_empty() { header } else { format!("{header}\n\n{}", inv.args) }
}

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
        "stop" => cmd_stop(app, arg.trim()).await,
        "model" => cmd_model(app, arg.trim()).await,
        "task" => match arg.trim() {
            "" => "Usage: `/task <title>` - add an open task to the Tasks board.".into(),
            t => match app.board.lock().unwrap().add(NewTask::new(t, "general", tasks::YOU)) {
                Ok(t) => format!("Added task **{}**: {} (project: `{}`)", t.id, t.title, t.project),
                Err(e) => format!("Could not add task: {e}"),
            },
        },
        "fork" => {
            let title = (!arg.trim().is_empty()).then_some(arg.trim());
            match app.pool.fork_workspace(title, None, &app.events, None, false).await {
                Ok(w) => {
                    let n = w.with_rec(|r| r.thread.as_ref().and_then(|t| t.forked_count).unwrap_or(0));
                    format!(
                        "Forked project **{}** (`{}`) with {n} recent message(s).\nOpen in Projects or `#thread={}`.",
                        w.name(),
                        w.id,
                        w.id
                    )
                }
                Err(e) => format!("Could not fork project: {e}"),
            }
        }
        "thread" => match arg.trim() {
            "" => "Usage: `/thread <topic>` - start a new project.".into(),
            t => {
                let req = NewThread {
                    text: t.into(),
                    shown: Some(t.into()),
                    files: vec![],
                    quote: None,
                    by_seimei: false,
                    ..NewThread::default()
                };
                match app.pool.start_thread(req).await {
                    Ok(w) => format!(
                        "Started project **{}** (`{}`)\nOpen in Projects or `#thread={}`.",
                        w.name(),
                        w.id,
                        w.id
                    ),
                    Err(e) => format!("Could not start project: {e}"),
                }
            }
        },
        "usage" => cmd_usage(app),
        "workers" => cmd_workers(app),
        "watches" => cmd_watches(app),
        "help" => help_text(Some(&app.dispatcher.config().cwd)),
        _ => format!("Unknown command `/{name}`. Run `/help` to list available commands."),
    }
}

/// Full `/help` markdown for built-ins and skills discovered for cwd.
pub fn help_text(cwd: Option<&Path>) -> String {
    let mut lines = vec!["Available slash commands:".to_string()];
    for c in COMMANDS {
        let usage = if c.args.is_empty() { format!("/{}", c.name) } else { format!("/{} {}", c.name, c.args) };
        lines.push(format!("- `{usage}` - {}", c.summary));
    }
    append_skills(cwd, &mut lines);
    lines.join("\n")
}

/// `/help` markdown for project threads: only the commands they support, plus discovered skills.
pub fn thread_help_text(cwd: Option<&Path>) -> String {
    let mut lines = vec!["Available slash commands:".to_string()];
    if let Some(help) = COMMANDS.iter().find(|c| c.name == "help") {
        lines.push(format!("- `/help` - {}", help.summary));
    }
    append_skills(cwd, &mut lines);
    lines.join("\n")
}

fn append_skills(cwd: Option<&Path>, lines: &mut Vec<String>) {
    let found = skills::discover(cwd);
    if !found.is_empty() {
        lines.push("Skills:".into());
        for s in found {
            if s.summary.is_empty() {
                lines.push(format!("- `/{}`", s.name));
            } else {
                lines.push(format!("- `/{}` - {}", s.name, s.summary));
            }
        }
    }
}

fn codes<S: AsRef<str>>(items: &[S]) -> String {
    items.iter().map(|s| format!("`{}`", s.as_ref())).collect::<Vec<_>>().join(", ")
}

async fn cmd_stop(app: &Arc<App>, target: &str) -> String {
    if target.is_empty() {
        let busy = app.dispatcher.busy();
        app.dispatcher.interrupt();
        return if busy { "Stopping the active dispatcher turn." } else { "Dispatcher is already idle." }.into();
    }
    let Some(w) = app
        .pool
        .find(target)
        .or_else(|| app.pool.newest_first().into_iter().find(|w| w.name().eq_ignore_ascii_case(target)))
    else {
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
    let usage = || {
        let mut p = vec!["Usage: `/model [name] [effort] [mode=<mode>]`.".to_string()];
        if !models.is_empty() {
            p.push(format!("Models: {}", codes(&models)));
        }
        if !efforts.is_empty() {
            p.push(format!("Efforts: {}", codes(efforts)));
        }
        p.push(format!("Modes: {}", codes(&MODES)));
        p.join("\n")
    };
    if arg.is_empty() {
        let mut ls = vec![format!(
            "Dispatcher model: `{cur_m}` | effort: `{}` | mode: `{cur_mode}` (harness: `{harness}`)",
            cur_e.as_deref().unwrap_or("default")
        )];
        if !models.is_empty() {
            ls.push(format!("Models: {}", codes(&models)));
        }
        if !efforts.is_empty() {
            ls.push(format!("Efforts: {}", codes(efforts)));
            ls.push("Switch with `/model <name>`, `/model <effort>`, `/model mode=<mode>`, or combine them.".into());
        } else {
            ls.push("Switch with `/model <name>` or `/model mode=<mode>`.".into());
        }
        return ls.join("\n");
    }
    let tokens: Vec<&str> = arg.split_whitespace().collect();
    if tokens.len() > 3 {
        return usage();
    }
    let (mut cm, mut ce, mut cmd) = (None, None, None);
    let put = |slot: &mut Option<String>, val: String| slot.is_none().then(|| *slot = Some(val)).is_some();
    for raw in tokens {
        if let Some(e) = raw.strip_prefix("effort=") {
            let Some(&m) = efforts.iter().find(|x| x.eq_ignore_ascii_case(e)) else {
                return format!("Unknown effort `{e}`.\n{}", usage());
            };
            if !put(&mut ce, m.into()) {
                return usage();
            }
        } else if let Some(md) = raw.strip_prefix("mode=") {
            let Some(&m) = MODES.iter().find(|x| x.eq_ignore_ascii_case(md)) else {
                return format!("Unknown mode `{md}`.\n{}", usage());
            };
            if !put(&mut cmd, m.into()) {
                return usage();
            }
        } else if let Some(m) = models.iter().find(|x| x.eq_ignore_ascii_case(raw)) {
            if !put(&mut cm, m.clone()) {
                return usage();
            }
        } else if let Some(&e) = efforts.iter().find(|x| x.eq_ignore_ascii_case(raw)) {
            if !put(&mut ce, e.into()) {
                return usage();
            }
        } else if app.dispatcher.config().on_acp() && models.is_empty() && cm.is_none() {
            cm = Some(raw.into());
        } else {
            return format!("Unknown model or effort `{raw}`.\n{}", usage());
        }
    }
    app.dispatcher.tune(cm, ce, cmd).await.unwrap_or_else(|why| format!("Could not switch model: {why}."))
}

fn fmt_dur(secs: f64, omit_zero: bool) -> String {
    let t = if omit_zero { secs.round() } else { secs }.max(0.0) as u64;
    let (d, h, m) = (t / 86400, (t % 86400) / 3600, (t % 3600) / 60);
    match (d, h, m, omit_zero) {
        (d, 0, 0, true) if d > 0 => format!("{d}d"),
        (d, _, _, _) if d > 0 => format!("{d}d {h}h"),
        (0, h, 0, true) if h > 0 => format!("{h}h"),
        (0, h, _, _) if h > 0 => format!("{h}h {m}m"),
        _ => format!("{}m", m.max(1)),
    }
}

fn fmt_tokens(n: u64) -> String {
    if n >= 1_000_000 {
        format!("{:.1}M", n as f64 / 1e6)
    } else if n >= 1_000 {
        format!("{:.1}k", n as f64 / 1e3)
    } else {
        n.to_string()
    }
}

fn cmd_usage(app: &Arc<App>) -> String {
    let (snap, at, mut lines) = (app.usage.snapshot(), now(), vec![]);
    for (key, h) in snap["by_harness"].as_object().into_iter().flatten() {
        let Some(ws) = h["windows"].as_object().filter(|w| !w.is_empty()) else { continue };
        let title = h["title"].as_str().filter(|s| !s.is_empty()).unwrap_or(key);
        let bits: Vec<String> = ws
            .iter()
            .filter_map(|(wk, w)| {
                let pct = (w["utilization"].as_f64()? * 100.0).round() as i64;
                let lbl = w["label"].as_str().filter(|s| !s.is_empty()).map(String::from).unwrap_or_else(|| {
                    match wk.as_str() {
                        "five_hour" => "5h".into(),
                        "seven_day" => "7d".into(),
                        "seven_day_opus" => "7d opus".into(),
                        "seven_day_sonnet" => "7d sonnet".into(),
                        o => o.replace('_', " "),
                    }
                });
                let reset = w["resets_at"]
                    .as_f64()
                    .filter(|&r| r > at)
                    .map(|r| format!(" ({})", fmt_dur(r - at, false)))
                    .unwrap_or_default();
                Some(format!("{lbl}: **{pct}%**{reset}"))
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
        let ts = if turns > 0 { format!(" | {turns} turns across {sessions} session(s)") } else { String::new() };
        lines.push(format!(
            "Today: {} in ({} cached, {hit:.1}% cache hit) | {} out{ts}",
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
        let kind = every.map_or_else(|| group.clone(), |e| format!("{group}, every {e}"));
        let sub = chars(&as_text(&r["sub"]), 60);
        let detail = if sub.is_empty() || sub == title { String::new() } else { format!(" ({sub})") };
        lines.push(format!("- `{id}` ({kind}) - {title}{detail}"));
    }
    if rows.len() > 20 {
        lines.push(format!("... and {} more.", rows.len() - 20));
    }
    lines.join("\n")
}
