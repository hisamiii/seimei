//! The dispatcher's own tools, served in-process as the `seimei` MCP server: the harness sends each JSON-RPC message as an `mcp_message` control request.
//! data/tools.json is the server the harness sees (initialize and tools/list, the descriptions being prompt text).

use std::future::Future;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, LazyLock, Mutex};

use seimei_proto::Permission;
use serde_json::{Value, json};

use crate::adopt::{Adopter, Wish};
use crate::archive::ENDED;
use crate::artifacts::Artifacts;
use crate::cost::Cost;
use crate::events::EventLog;
use crate::files::{Files, MAX_BYTES};
use crate::metrics::WorkerEvents;
use crate::paths::home;
use crate::push::Push;
use crate::sessions;
use crate::tasks::Board;
use crate::transcripts::project_of;
use crate::uploads::Uploads;
use crate::usage::Usage;
use crate::util::{as_text, chars, flag, now, truthy};
use crate::watches::{DEFAULT_HOURS, NewRule, TRIGGERS, WAKES, Watches, mins};
use crate::workers::harness::transcript;
use crate::workers::{ACTIVE, EFFORTS, MODELS, NewThread, Pool, Quote, Summon, Worker};

/// data/tools.json: the dispatcher's server, "shikigami" (ask, board, show_image, send_file, show_artifact, after_reboot, message_peer, broadcast_channel), and "session" (`seimei mcp`).
pub(crate) static SERVER: LazyLock<Value> =
    LazyLock::new(|| serde_json::from_str(include_str!("../data/tools.json")).expect("tools.json"));

/// More running shikigami than this need the user's OK.
pub(crate) const MAX_RUNNING: usize = 5;
/// A peek's text, at most: it lands in the dispatcher's context and stays there until a compaction.
const PEEK_MAX: usize = 4000;
/// A full peek's last message, at most: 128 KiB of characters so long reports fit in one call.
pub const PEEK_FULL_MAX: usize = 128 * 1024;
/// Soft warning threshold for `summon` task briefs; longer briefs raise resume rate and turn count.
const BRIEF_SOFT_MAX: usize = 4_500;
/// Context size above which switching a worker to a new board task emits a freshness rotation notice.
const FRESHNESS_CTX_THRESHOLD: i64 = 200_000;
/// Maximum characters kept for a handoff_from worker's final summary.
pub const HANDOFF_SUMMARY_MAX: usize = 1500;
/// Maximum unique edited/written file paths included in a handoff_from block.
pub const HANDOFF_FILES_MAX: usize = 20;
/// Required summon fields: sizing choices live in the tool schema.
const SUMMON_PICKS: [&str; 4] = ["cwd", "model", "effort", "context"];

fn is_upstream_not_found(text: &str) -> bool {
    let trimmed = text.trim();
    if trimmed.is_empty() || trimmed.chars().count() > 400 {
        return false;
    }
    let upper = trimmed.to_ascii_uppercase();
    upper.contains("NOT_FOUND") && upper.contains("404")
}

pub(crate) fn safe_worker_log(state: &Path, key: &str) -> Option<std::path::PathBuf> {
    let id = key.trim();
    if id.is_empty()
        || id.len() > 64
        || !id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
    {
        return None;
    }
    let path = state.join("workers").join(format!("{id}.jsonl"));
    path.is_file().then_some(path)
}

fn is_edit_tool(name: &str) -> bool {
    matches!(
        name.trim().to_ascii_lowercase().as_str(),
        "edit"
            | "write"
            | "write_file"
            | "edit_file"
            | "multiedit"
            | "notebookedit"
            | "replace_file_content"
            | "multi_replace_file_content"
            | "write_to_file"
            | "create_file"
            | "apply_patch"
            | "patch"
    )
}

/// Parses a worker `.jsonl` log for deduplicated file paths touched by edit/write tools, capped at `limit`.
/// Returns `(kept_paths, overflow_count)`.
pub fn edited_files_from_log(path: &Path, limit: usize) -> (Vec<String>, usize) {
    use std::io::{BufRead, BufReader};
    let Ok(file) = std::fs::File::open(path) else { return (vec![], 0) };
    let mut reader = BufReader::with_capacity(32 * 1024, file);
    let mut line = Vec::new();
    let mut seen = std::collections::HashSet::new();
    let mut kept = vec![];
    let mut overflow = 0usize;
    loop {
        line.clear();
        let Ok(n) = reader.read_until(b'\n', &mut line) else { break };
        if n == 0 {
            break;
        }
        let trimmed = line.trim_ascii();
        if trimmed.is_empty() || !crate::util::has_bytes(trimmed, b"\"tool\"") {
            continue;
        }
        let Ok(ev) = serde_json::from_slice::<Value>(trimmed) else { continue };
        if ev["type"] != "tool" {
            continue;
        }
        let name = ev["name"].as_str().unwrap_or("");
        if !is_edit_tool(name) {
            continue;
        }
        let summary = ev["summary"].as_str().unwrap_or("").trim();
        if summary.is_empty() || !seen.insert(summary.to_string()) {
            continue;
        }
        if kept.len() < limit {
            kept.push(summary.to_string());
        } else {
            overflow += 1;
        }
    }
    (kept, overflow)
}

/// Builds a compact `## Handoff from <name> (<id>)` prefix from a prior worker's summary and edited file list.
pub fn format_handoff(name: &str, id: &str, summary: Option<&str>, files: &[String], extra_files: usize) -> String {
    let mut out = format!("## Handoff from {name} ({id})\nFinal summary:\n");
    match summary.map(str::trim).filter(|s| !s.is_empty()) {
        Some(s) if s.chars().count() > HANDOFF_SUMMARY_MAX => {
            out.push_str(&format!("{}...", chars(s, HANDOFF_SUMMARY_MAX).trim_end()));
        }
        Some(s) => out.push_str(s),
        None => out.push_str("(no summary recorded)"),
    }
    if !files.is_empty() {
        out.push_str("\n\nFiles edited/written:\n");
        for f in files {
            out.push_str(&format!("- {f}\n"));
        }
        if extra_files > 0 {
            out.push_str(&format!("- (+{extra_files} more)\n"));
        }
    }
    out.trim_end().to_string()
}

fn format_peek_event(ev: &Value) -> Option<String> {
    let t = |k: &str, n| chars(ev[k].as_str().unwrap_or(""), n);
    match ev["type"].as_str().unwrap_or("") {
        kind @ ("user" | "assistant") => Some(format!("[{kind}] {}", t("text", 1500))),
        "tool" => Some(format!(
            "[tool] {}: {}",
            ev["name"].as_str().unwrap_or(""),
            ev["summary"].as_str().unwrap_or("")
        )),
        "tool_result" if ev["error"] == true => Some(format!("[tool error] {}", t("text", 300))),
        _ => None,
    }
}

/// Scans a worker `.jsonl` log backwards from EOF for the last full assistant message.
/// Skips short upstream `NOT_FOUND` 404 stubs when an earlier assistant message exists in the local log.
pub fn peek_log_last_assistant(path: &Path) -> Option<String> {
    let mut file = std::fs::File::open(path).ok()?;
    let len = file.metadata().ok()?.len();
    if len == 0 {
        return None;
    }
    let mut fallback_err: Option<String> = None;
    let mut found: Option<String> = None;
    let _ = crate::events::visit_lines_rev(&mut file, 0, len, |line| {
        if !crate::util::has_bytes(line, b"\"assistant\"") {
            return true;
        }
        let Ok(ev) = serde_json::from_slice::<Value>(line) else { return true };
        if ev["type"] != "assistant" {
            return true;
        }
        let text = as_text(&ev["text"]);
        if text.trim().is_empty() {
            return true;
        }
        if is_upstream_not_found(&text) {
            if fallback_err.is_none() {
                fallback_err = Some(text);
            }
            return true;
        }
        found = Some(text);
        false
    });
    found.or(fallback_err)
}

/// Reads up to `count` recent events directly from a worker `.jsonl` log, formatted oldest first.
pub fn peek_log_recent(path: &Path, count: usize) -> Vec<String> {
    if count == 0 {
        return vec![];
    }
    let Ok(mut file) = std::fs::File::open(path) else { return vec![] };
    let Ok(len) = file.metadata().map(|m| m.len()) else { return vec![] };
    if len == 0 {
        return vec![];
    }
    let mut raw = vec![];
    let _ = crate::events::visit_lines_rev(&mut file, 0, len, |line| {
        if let Ok(ev) = serde_json::from_slice::<Value>(line) {
            raw.push(ev);
            if raw.len() >= count {
                return false;
            }
        }
        true
    });
    raw.reverse();
    raw.iter().filter_map(format_peek_event).collect()
}

fn effort_guide(quick: Option<&str>) -> String {
    let lookups = match quick {
        Some(q) if !q.is_empty() => format!("low (or the {q} model) for lookups"),
        _ => "low for lookups".into(),
    };
    format!(
        "reasoning effort, picked per task: {lookups}; medium for mockups, CSS and config; high for research, kernels \
         and risky or delicate work; xhigh or max only for escalations or tasks seimei judges very important, never \
         for long iterative work"
    )
}

pub struct Tools {
    pub events: Arc<EventLog>,
    pub files: Arc<Files>,
    pub uploads: Arc<Uploads>,
    pub artifacts: Arc<Artifacts>,
    pub board: Arc<Mutex<Board>>,
    pub usage: Arc<Usage>,
    pub cost: Arc<Cost>,
    pub push: Arc<Push>,
    pub pool: Arc<Pool>,
    pub worker_events: Arc<WorkerEvents>,
    pub adopter: Arc<Adopter>,
    pub watches: Arc<Watches>,
    /// The dispatcher's harness has no question cards of its own: the ask tool stands in.
    pub ask: bool,
    /// A side-thread offer waits for the end of the turn, to go under its reply.
    pub offer: AtomicBool,
    /// The direct voice calls that are on, for end_call.
    pub line: Arc<crate::voice::Line>,
    /// The secrets the user gave on a card, for the secret tool.
    pub secrets: Arc<crate::secrets::Secrets>,
}

pub fn text(t: &str, error: bool) -> Value {
    json!({"content": [{"type": "text", "text": t}], "isError": error})
}

/// One JSON-RPC message to an in-process MCP server (`spec`: its initialize and tools); None for a notification.
pub async fn serve<F, Fut>(spec: &Value, message: Value, call: F) -> Option<Value>
where
    F: FnOnce(String, Value) -> Fut,
    Fut: Future<Output = Value>,
{
    let id = message.get("id").cloned()?;
    let result = match message["method"].as_str().unwrap_or("") {
        "initialize" => {
            let mut r = spec["initialize"].clone();
            if let Some(v) = message["params"]["protocolVersion"].as_str() {
                r["protocolVersion"] = json!(v);
            }
            r
        }
        "ping" => json!({}),
        "tools/list" => json!({"tools": spec["tools"]}),
        "tools/call" => {
            let name = message["params"]["name"].as_str().unwrap_or("").to_string();
            call(name, message["params"]["arguments"].clone()).await
        }
        _ => {
            let error = json!({"code": -32601, "message": "Method not found"});
            return Some(json!({"jsonrpc": "2.0", "id": id, "error": error}));
        }
    };
    Some(json!({"jsonrpc": "2.0", "id": id, "result": result}))
}

/// An argument as text: strings as they are, other values as JSON, missing as "".
fn arg(a: &Value, k: &str) -> String {
    as_text(&a[k])
}

/// Why a summon call cannot go ahead (a pick missing or not one of the choices), or "".
pub fn summon_problem(a: &Value) -> String {
    summon_problem_for(a, None)
}

/// Why a summon call cannot go ahead, with `agent_models` when the target ACP agent defines its own model choices.
fn summon_problem_for(a: &Value, agent_models: Option<&[String]>) -> String {
    let plan = crate::plan::get();
    let given = |k: &str| match &a[k] {
        Value::Null | Value::Bool(false) => false,
        Value::Number(n) => n.as_f64() != Some(0.0),
        Value::String(s) => !s.trim().is_empty(),
        _ => true,
    };
    let picks: &[&str] = if agent_models.is_some() { &["cwd", "model"] } else { &SUMMON_PICKS };
    let missing: Vec<&str> = picks.iter().copied().filter(|k| !given(k)).collect();
    if !missing.is_empty() {
        let each = if missing.len() == 1 { "it" } else { "each" };
        let models = match agent_models {
            Some(ms) => ms.join(", "),
            None => plan.model_guide(),
        };
        let effort = effort_guide(agent_models.is_none().then_some(plan.quick.as_str()));
        return format!(
            "summon needs {}: pick {each} for this task, there are no defaults. cwd: the project folder (~ only for \
             home tasks). model: {models}. effort: {effort}. context: {}.",
            missing.join(", "),
            plan.context_guide()
        );
    }
    let contexts = plan.contexts();
    if let Some(ms) = agent_models {
        if !a["model"].as_str().is_some_and(|v| ms.iter().any(|m| m == v)) {
            let shown = match &a["model"] {
                Value::String(s) => format!("'{s}'"),
                v => v.to_string(),
            };
            return format!("summon: model must be one of {}, not {shown}.", ms.join(", "));
        }
        if given("effort") && !a["effort"].as_str().is_some_and(|v| EFFORTS.contains(&v)) {
            return format!("summon: effort must be one of {}.", EFFORTS.join(", "));
        }
        if given("context") && !a["context"].as_str().is_some_and(|v| contexts.contains(&v)) {
            return format!("summon: context must be one of {}.", contexts.join(", "));
        }
        return String::new();
    }
    for (k, choices) in [("model", &MODELS[..]), ("effort", &EFFORTS[..]), ("context", &contexts[..])] {
        if !a[k].as_str().is_some_and(|v| choices.contains(&v)) {
            let shown = match &a[k] {
                Value::String(s) => format!("'{s}'"),
                v => v.to_string(),
            };
            return format!("summon: {k} must be one of {}, not {shown}.", choices.join(", "));
        }
    }
    String::new()
}

/// show_image and send_file for whoever calls them: the result for the caller, or an error result.
/// `from` goes into the event: a shikigami's or session's picture names it and stays in the chat lane, so it never moves the dispatcher's turn.
pub fn share(
    events: &EventLog,
    files: &Files,
    uploads: &Uploads,
    denied: &[String],
    tool: &str,
    a: &Value,
    from: Value,
) -> Value {
    let caption = chars(&arg(a, "caption"), 300);
    let expanded = std::path::PathBuf::from(crate::paths::expand(&arg(a, "path")));
    if crate::permissions::path_denied(&expanded, denied) {
        return text("Refused: that path is denied.", true);
    }
    let canon = std::fs::canonicalize(&expanded).unwrap_or(expanded);
    if crate::permissions::path_denied(&canon, denied) {
        return text("Refused: that path is denied.", true);
    }
    let path = canon.as_path();
    let mut ev = match tool {
        "show_image" => {
            if std::fs::metadata(path).is_ok_and(|m| m.len() > MAX_BYTES as u64) {
                return text("That image is larger than 20 MB.", true);
            }
            match std::fs::read(path).map_err(|e| e.to_string()).and_then(|data| files.save(&data)) {
                Ok((file, _)) => json!({"type": "image", "file": file, "caption": caption}),
                Err(e) => return text(&format!("Could not show it: {e}"), true),
            }
        }
        _ => match uploads.add(path, None) {
            // "file", not "id": the event log numbers every event with its own id.
            Ok(info) => json!({"type": "file", "file": info["id"], "name": info["name"], "size": info["size"],
                "kind": info["kind"], "caption": caption}),
            Err(e) => return text(&format!("Could not send it: {e}"), true),
        },
    };
    for (k, v) in from.as_object().into_iter().flatten() {
        ev[k] = v.clone();
    }
    let said = if tool == "show_image" {
        "Shown to the user.".into()
    } else {
        format!("Sent {} to the user.", as_text(&ev["name"]))
    };
    // The user saw it only if the event persisted and fanned out: a failed append says so instead of claiming success.
    match events.add(ev) {
        Ok(_) => text(&said, false),
        Err(e) => text(&format!("Could not show it: the event log is not writable ({e})"), true),
    }
}

/// show_artifact for whoever calls it: validates kind, size, UTF-8, and denied paths, stores mode 0600, and emits an artifact event.
pub fn share_artifact(
    events: &EventLog,
    artifacts: &Artifacts,
    denied: &[String],
    a: &Value,
    from: Value,
) -> Value {
    let title = chars(arg(a, "title").trim(), 200);
    if title.is_empty() {
        return text("show_artifact needs a title.", true);
    }
    let kind_raw = arg(a, "kind");
    let Some(kind) = Artifacts::valid_kind(&kind_raw) else {
        return text("show_artifact: kind must be 'html' or 'svg'.", true);
    };
    let content = a.get("content").and_then(Value::as_str);
    let raw_path = arg(a, "path");
    let has_content = content.is_some_and(|s| !s.is_empty());
    let has_path = !raw_path.trim().is_empty();
    if has_content && has_path {
        return text("show_artifact: pass either content or path, not both.", true);
    }
    if !has_content && !has_path {
        return text("show_artifact: pass either content or path.", true);
    }
    let saved = if let Some(body) = content.filter(|s| !s.is_empty()) {
        artifacts.save(kind, body.as_bytes())
    } else {
        let expanded = std::path::PathBuf::from(crate::paths::expand(raw_path.trim()));
        if !expanded.is_absolute() {
            return text("Refused: path must be absolute.", true);
        }
        if crate::permissions::path_denied(&expanded, denied) {
            return text("Refused: that path is denied.", true);
        }
        let canon = std::fs::canonicalize(&expanded).unwrap_or(expanded);
        if crate::permissions::path_denied(&canon, denied) {
            return text("Refused: that path is denied.", true);
        }
        artifacts.save_file(kind, &canon)
    };
    let (aid, kind, size) = match saved {
        Ok(res) => res,
        Err(e) => return text(&format!("Could not show artifact: {e}"), true),
    };
    // "artifact", not "id": the event log numbers every event with its own id.
    let mut ev = json!({
        "type": "artifact",
        "artifact": aid,
        "title": title,
        "kind": kind,
        "size": size,
        "url": format!("/api/artifacts/{aid}"),
    });
    for (k, v) in from.as_object().into_iter().flatten() {
        ev[k] = v.clone();
    }
    match events.add(ev) {
        Ok(_) => text(&format!("Shown artifact \"{title}\" to the user."), false),
        Err(e) => text(&format!("Could not show the artifact: the event log is not writable ({e})"), true),
    }
}

/// head, then as many of the newest lines as fit in PEEK_MAX, saying where the rest is when some are left out.
pub fn capped(head: &str, lines: &[String], full: &str) -> String {
    let len = |s: &str| s.chars().count();
    let (mut out, mut size, mut cut) = (vec![], len(head), false);
    for ln in lines.iter().rev() {
        if size + len(ln) + 1 > PEEK_MAX {
            cut = true;
            let room = PEEK_MAX as i64 - size as i64 - 5;
            if out.is_empty() && room > 200 {
                let tail: String = ln.chars().skip(len(ln).saturating_sub(room as usize)).collect();
                out.push(format!("... {tail}"));
            }
            break;
        }
        out.push(ln.clone());
        size += len(ln) + 1;
    }
    let mut all = vec![head.to_string()];
    if cut {
        all.push(format!("[... older lines left out; all of it is in {full}]"));
    }
    all.extend(out.into_iter().rev());
    all.join("\n")
}

/// head, then a shikigami's last message whole up to PEEK_FULL_MAX, saying where the rest is when it is longer.
pub fn whole(head: &str, last: Option<&str>, full: &str) -> String {
    whole_window(head, last, full, None, None)
}

/// head, then a slice of a shikigami's last message up to PEEK_FULL_MAX, supporting optional `offset` or `tail_chars`.
pub fn whole_window(
    head: &str,
    last: Option<&str>,
    full: &str,
    offset: Option<usize>,
    tail_chars: Option<usize>,
) -> String {
    let Some(last) = last else { return format!("{head}\nIt has sent no message yet.") };
    let total = last.chars().count();
    if let Some(tail) = tail_chars.filter(|&n| n > 0) {
        let take = tail.min(PEEK_FULL_MAX);
        let start = total.saturating_sub(take);
        let slice: String = last.chars().skip(start).collect();
        if start == 0 {
            return format!("{head}\nIts last message, in full:\n{slice}");
        }
        return format!(
            "{head}\nIts last message (tail {take} of {total} chars):\n\
             [... {start} earlier characters omitted; pass offset=0 or read {full}]\n{slice}"
        );
    }
    let start = offset.unwrap_or(0);
    if start > 0 && start >= total {
        return format!(
            "{head}\nIts last message has {total} characters (offset {start} is past the end; all of it is in {full})."
        );
    }
    let end = start.saturating_add(PEEK_FULL_MAX).min(total);
    let slice: String = last.chars().skip(start).take(end - start).collect();
    let mut out = if start == 0 {
        format!("{head}\nIts last message, in full:\n{slice}")
    } else {
        format!("{head}\nIts last message (chars {start}..{end} of {total}):\n{slice}")
    };
    if end < total {
        if start == 0 {
            out += &format!("\n[... {} more characters left out; all of it is in {full}]", total - end);
        } else {
            out += &format!("\n[... {} more characters left out; pass offset={end} or read {full}]", total - end);
        }
    }
    out
}

/// "12 min ago", "3 h ago", "2 d ago".
fn since(t: f64) -> String {
    let s = (now() - t) as i64;
    if s < 3600 {
        format!("{} min ago", s.div_euclid(60))
    } else if s < 86400 {
        format!("{} h ago", s / 3600)
    } else {
        format!("{} d ago", s / 86400)
    }
}

/// The checkout a folder belongs to (a git worktree counts as its own), else the folder itself.
fn repo_of(path: &str) -> String {
    let out = std::process::Command::new("git").args(["-C", path, "rev-parse", "--show-toplevel"]).output();
    match out {
        Ok(o) if o.status.success() && !String::from_utf8_lossy(&o.stdout).trim().is_empty() => {
            String::from_utf8_lossy(&o.stdout).trim().to_string()
        }
        _ => path.into(),
    }
}

/// A heads-up when someone else already works in the new worker's checkout: an active shikigami there, or a busy session of the user's in that project.
/// Home is no checkout, so a worker in ~ gets none.
fn writers(pool: &Pool, w: &Worker) -> Option<String> {
    let home = home().display().to_string();
    let cwd = w.rec().cwd;
    if cwd == home {
        return None;
    }
    let root = repo_of(&cwd);
    let mut busy: Vec<String> = (pool.all().iter())
        .filter(|x| x.id != w.id)
        .map(|x| x.rec())
        .filter(|x| {
            let xc = x.cwd.as_str();
            ACTIVE.contains(&x.state.as_str()) && xc != home && (xc == cwd || repo_of(xc) == root)
        })
        .map(|x| format!("{} (shikigami, {})", x.name, x.state))
        .collect();
    let project = project_of(&format!("{root}/x"));
    busy.extend(
        pool.user_sessions()
            .iter()
            .filter(|s| {
                let sc = s["cwd"].as_str().unwrap_or("");
                let same = project.is_some() && s["project"].as_str() == project.as_deref();
                s["status"] == "busy" && (sc == root || sc.starts_with(&format!("{root}/")) || same)
            })
            .map(|s| format!("{} (the user's session, busy)", s["name"].as_str().unwrap_or(""))),
    );
    if busy.is_empty() {
        return None;
    }
    let short = root.replacen(&home, "~", 1);
    let base = Path::new(&root).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    Some(format!(
        "Heads-up: {} also {} in {short}. Two writers in one checkout can overwrite each other's changes. If both edit \
         files there, stop this one and summon it again with a worktree (a branch name, like {base}-{}): it then \
         works in a checkout of its own.",
        busy.join(", "),
        if busy.len() == 1 { "works" } else { "work" },
        w.name()
    ))
}

/// Freshness notice emitted on `message` when switching tasks on a stale worker or past 3 compactions.
fn freshness_notice(name: &str, id: &str, switching_task: bool, ctx_used: i64, compactions: u64) -> Option<String> {
    let ctx_k = ctx_used / 1000;
    if switching_task && (ctx_used > FRESHNESS_CTX_THRESHOLD || compactions >= 1) {
        Some(format!(
            "Freshness notice: {name} ({id}) is switching tasks at {ctx_k}k context ({compactions} compaction(s)); \
             rotate to a fresh shikigami via message(..., rotate=true) or summon(..., handoff_from=\"{id}\")."
        ))
    } else if compactions >= 3 {
        Some(format!(
            "Freshness notice: {name} ({id}) has {compactions} compactions ({ctx_k}k context); quality degrades past \
             3 compactions - rotate via message(..., rotate=true) or summon(..., handoff_from=\"{id}\")."
        ))
    } else {
        None
    }
}

/// The first letter upper case, the rest as it is.
fn upper_first(s: &str) -> String {
    let mut it = s.chars();
    it.next().map(|c| c.to_uppercase().chain(it).collect()).unwrap_or_default()
}

/// The shikigami MCP server spec for one worker: `message_peer` is listed when it has peers or channels, and `broadcast_channel` only when it has channels.
pub fn shikigami_spec(has_peers: bool, has_channels: bool) -> Value {
    let mut spec = SERVER["shikigami"].clone();
    if let Some(tools) = spec["tools"].as_array_mut() {
        if !has_peers && !has_channels {
            tools.retain(|t| t["name"] != "message_peer");
        }
        if !has_channels {
            tools.retain(|t| t["name"] != "broadcast_channel");
        }
    }
    spec
}

/// Parses single `worker` and/or batch `workers` arguments, returning `(targets, is_batch)`.
fn parse_worker_targets(a: &Value) -> Result<(Vec<String>, bool), String> {
    let mut out: Vec<String> = vec![];
    let single = arg(a, "worker");
    if !single.trim().is_empty() {
        out.push(single.trim().to_string());
    }
    let has_list = match a.get("workers") {
        None | Some(Value::Null) => false,
        Some(Value::Array(items)) => {
            for item in items {
                let s = as_text(item);
                let trimmed = s.trim();
                if !trimmed.is_empty() && !out.iter().any(|x| x == trimmed) {
                    out.push(trimmed.to_string());
                }
            }
            true
        }
        Some(_) => return Err("workers must be a list of shikigami ids or names.".into()),
    };
    if out.is_empty() {
        return Err("pass worker or workers.".into());
    }
    let is_batch = has_list || out.len() > 1;
    Ok((out, is_batch))
}

/// Parses optional `channels` (array) and/or `channel` (single string shorthand) tool arguments.
fn parse_channels_arg(a: &Value) -> Result<Option<Vec<String>>, String> {
    let mut provided = false;
    let mut out = vec![];
    match a.get("channels") {
        None | Some(Value::Null) => {}
        Some(Value::Array(items)) => {
            provided = true;
            for item in items {
                let s = as_text(item);
                if !s.trim().is_empty() {
                    out.push(s);
                }
            }
        }
        Some(_) => return Err("channels must be a list of channel names.".into()),
    }
    match a.get("channel") {
        None | Some(Value::Null) => {}
        Some(Value::String(s)) => {
            provided = true;
            if !s.trim().is_empty() {
                out.push(s.clone());
            }
        }
        Some(_) => return Err("channel must be a channel name string.".into()),
    }
    Ok(provided.then_some(out))
}

/// Parses optional `max_channel_messages` within `[1, HARD_MAX_CHANNEL_MESSAGES]`.
fn parse_max_channel_messages(a: &Value) -> Result<Option<u32>, String> {
    match a.get("max_channel_messages") {
        None | Some(Value::Null) => Ok(None),
        Some(v) => {
            let parsed = v.as_u64().or_else(|| v.as_str().and_then(|s| s.trim().parse::<u64>().ok()));
            let cap = crate::workers::HARD_MAX_CHANNEL_MESSAGES;
            parsed
                .and_then(|n| u32::try_from(n).ok())
                .filter(|&n| (1..=cap).contains(&n))
                .map(Some)
                .ok_or_else(|| format!("max_channel_messages must be an integer between 1 and {cap}."))
        }
    }
}

/// The summon tool as listed: tools.json's with the plan's models and contexts, plus a tools option when plugins can be granted and a harness option when config has ACP agents.
pub fn summon_spec(groups: &[String], agents: &[String]) -> Value {
    let map: std::collections::BTreeMap<String, crate::workers::Agent> =
        agents.iter().map(|a| (a.clone(), crate::workers::Agent::default())).collect();
    summon_spec_with(groups, &map, None)
}

fn summon_spec_with(
    groups: &[String],
    agents: &std::collections::BTreeMap<String, crate::workers::Agent>,
    default_harness: Option<&str>,
) -> Value {
    let mut t = (SERVER["tools"].as_array().into_iter().flatten()).find(|t| t["name"] == "summon").cloned().unwrap();
    let props = &mut t["inputSchema"]["properties"];
    let plan = crate::plan::get();
    let mut model_choices: Vec<String> = MODELS.iter().map(|m| m.to_string()).collect();
    let mut model_notes: Vec<String> = vec![];
    for (name, a) in agents {
        if !a.models.is_empty() {
            for m in &a.models {
                if !model_choices.contains(m) {
                    model_choices.push(m.clone());
                }
            }
            model_notes.push(format!("acp:{name}: {}", a.models.join(", ")));
        }
    }
    let default_agent = default_harness.and_then(|h| h.strip_prefix("acp:")).and_then(|n| agents.get(n));
    let drop_effort_context = default_agent.is_some_and(|a| !a.models.is_empty());
    let is_agy_default = default_agent.is_some_and(|a| crate::agy::is_binary(Path::new(&a.command)));
    if drop_effort_context {
        props["model"]["enum"] = json!(model_choices);
        let guide = if is_agy_default {
            "model for this task: high for ML/kernel/forensics/adversarial gates, medium for routine \
             fixes/docs/config/scouts, low for quick lookups; never xhigh on visual or iterative work"
        } else {
            "model for this task"
        };
        props["model"]["description"] = json!(format!("{guide} ({})", model_notes.join("; ")));
    } else if !model_notes.is_empty() {
        props["model"]["enum"] = json!(model_choices);
        props["model"]["description"] = json!(format!("{}; {}", plan.model_guide(), model_notes.join("; ")));
    } else {
        props["model"]["description"] = json!(plan.model_guide());
    }
    props["effort"]["description"] = json!(effort_guide((!drop_effort_context).then_some(plan.quick.as_str())));
    props["context"]["enum"] = json!(plan.contexts());
    props["context"]["description"] = json!(plan.context_guide());
    if drop_effort_context {
        if let Some(sub) = props["subagent_model"].as_object_mut() {
            sub.remove("default");
            sub.remove("enum");
            sub.insert(
                "description".into(),
                json!("optional subagent model override; omit on ACP agents so subagents inherit the harness model"),
            );
        }
    } else {
        props["subagent_model"]["default"] = json!(plan.quick);
    }
    if !groups.is_empty() {
        props["tools"] = json!({"type": "array", "items": {"type": "string", "enum": groups},
                "description": "plugin tool groups to grant it, with the same cards and rules as yours (their \
                                prompt sections come along); default none. Grant only what the task needs."});
    }
    if !agents.is_empty() {
        let def_kind = crate::workers::harness::KIND;
        let def_name = crate::workers::harness::NAME;
        let harness: Vec<String> =
            std::iter::once(def_kind.into()).chain(agents.keys().map(|a| format!("acp:{a}"))).collect();
        let desc = match default_harness {
            Some(def) => format!(
                "what it runs on: {def} (the default) or another configured harness ({}). An agent with models in \
                 config uses the model you pick; one without picks its own.",
                harness.join(", ")
            ),
            None => format!(
                "what it runs on: {def_kind} ({def_name}, the default) or another configured harness. An agent with \
                 models in config uses the model you pick; otherwise it keeps its own model, and effort and context \
                 are ignored. Terminal resume and hand-off work only on harnesses that support them ({def_name} and \
                 Antigravity CLI). Only when the user asks for that agent."
            ),
        };
        props["harness"] = json!({"type": "string", "enum": harness, "description": desc});
    }
    if agents.values().any(|a| a.account_command.is_some()) {
        props["account"] = json!({"type": "string",
            "description": "login account for an agent whose config sets account_command: auto (the least-used \
                           pool account) or an enrolled account name; default auto"});
    }
    if drop_effort_context && let Some(req) = t["inputSchema"]["required"].as_array_mut() {
        req.retain(|v| v != "effort" && v != "context");
    }
    t
}

impl Tools {
    /// One JSON-RPC message; None for a notification.
    pub async fn handle(self: Arc<Self>, message: Value) -> Option<Value> {
        let spec = self.spec();
        serve(&spec, message, |name, args| async move { self.call(&name, &args).await }).await
    }

    /// The server as the harness sees it: summon offers the plugins' tool groups and config `[agents]`, and the watch tool lists the plugins' triggers too.
    fn spec(&self) -> Value {
        let mut spec = SERVER.clone();
        if !self.ask
            && let Some(tools) = spec["tools"].as_array_mut()
        {
            tools.retain(|t| t["name"] != "ask");
        }
        let empty = std::collections::BTreeMap::new();
        let agents = self.pool.agents.get().unwrap_or(&empty);
        let default_harness = self.pool.default_harness();
        let mut tune_models: Vec<String> = MODELS.iter().map(|m| m.to_string()).collect();
        for a in agents.values() {
            for m in &a.models {
                if !tune_models.contains(m) {
                    tune_models.push(m.clone());
                }
            }
        }
        for t in spec["tools"].as_array_mut().into_iter().flatten() {
            match t["name"].as_str() {
                Some("summon") => *t = summon_spec_with(&self.pool.plugins.names(), agents, default_harness),
                Some("tune") if tune_models.len() > MODELS.len() => {
                    t["inputSchema"]["properties"]["model"]["enum"] = json!(tune_models);
                }
                Some("adopt") => {
                    t["inputSchema"]["properties"]["context"]["enum"] = json!(crate::plan::get().contexts())
                }
                _ => {}
            }
        }
        let extra = self.watches.triggers().split_off(TRIGGERS.len());
        if extra.is_empty() {
            return spec;
        }
        let all = self.watches.triggers();
        for t in spec["tools"].as_array_mut().into_iter().flatten().filter(|t| t["name"] == "watch") {
            let listed: Vec<String> = TRIGGERS.iter().map(|(k, v)| format!("{k}: {v}")).collect();
            let more: Vec<String> = all.iter().map(|(k, v)| format!("{k}: {v}")).collect();
            let desc = t["description"].as_str().unwrap_or("").replace(&listed.join("; "), &more.join("; "));
            t["description"] = json!(desc);
            t["inputSchema"]["properties"]["trigger"]["enum"] = json!(all.iter().map(|(k, _)| *k).collect::<Vec<_>>());
            if extra.iter().any(|(k, _)| *k == "queue_wait") {
                let target = &mut t["inputSchema"]["properties"]["target"]["description"];
                *target = json!(format!("{}; minutes for queue_wait", target.as_str().unwrap_or("")));
            }
        }
        spec
    }

    async fn call(self: Arc<Self>, name: &str, a: &Value) -> Value {
        match name {
            "summon" => self.summon(a).await,
            "ask" => self.ask(a).await,
            "secret" => self.secrets.tool(a).await,
            "threads" => self.threads(a).await,
            "message" => {
                let (targets, is_batch) = match parse_worker_targets(a) {
                    Ok(v) => v,
                    Err(e) => return text(&e, true),
                };
                let tid = arg(a, "task_id");
                let msg_text = arg(a, "text");
                if is_batch && targets.len() > 1 && (flag(&a["rotate"]) || !tid.is_empty()) {
                    return text("Batch message (multiple workers) does not support task_id or rotate.", true);
                }
                if !is_batch || (targets.len() == 1 && (flag(&a["rotate"]) || !tid.is_empty())) {
                    let Some(w) = self.pool.find(&targets[0]) else { return text("No such shikigami.", true) };
                    if flag(&a["rotate"]) {
                        let prev_name = w.name();
                        let prev_id = w.id.clone();
                        return match self
                            .pool
                            .rotate(&w, msg_text, (!tid.is_empty()).then_some(tid), MAX_RUNNING, flag(&a["confirmed"]))
                            .await
                        {
                            Ok(fresh) => {
                                let r = fresh.rec();
                                text(
                                    &format!(
                                        "Rotated {} ({}) -> fresh {} ({}) in {} with handoff.",
                                        prev_name, prev_id, r.name, fresh.id, r.cwd
                                    ),
                                    false,
                                )
                            }
                            Err(e) => text(&format!("Could not rotate {prev_name}: {e}"), true),
                        };
                    }
                    let prev_task = self.pool.current(&w.id).map(|(id, _)| id);
                    let switching_task = !tid.is_empty() && prev_task.as_deref() != Some(tid.as_str());
                    // The board moves before the message goes, so the turn it starts follows the new item.
                    let mut on = String::new();
                    if !tid.is_empty() {
                        match self.board.lock().unwrap().give(&w.id, &w.name(), &tid) {
                            Ok(t) => on = format!(" {} {} runs on it.", t.id, t.title),
                            Err(e) => return text(&format!("Not sent: {e}"), true),
                        }
                    }
                    let w_stats = w.clone();
                    let (ctx_used, compactions) =
                        tokio::task::spawn_blocking(move || w_stats.freshness_stats()).await.unwrap_or((0, 0));
                    let asked = w.state() == "asking";
                    return match w.send(&msg_text, None, vec![]).await {
                        Ok(()) => {
                            // A message to a shikigami that asks answers it: its open card in the chat settles.
                            if asked {
                                let _ = self.events.add(json!({"type": "worker", "event": "settled", "worker": w.id, "name": w.name(), "by": "seimei"}));
                            }
                            let mut said = format!("Sent to {}.{on}", w.name());
                            if let Some(notice) =
                                freshness_notice(&w.name(), &w.id, switching_task, ctx_used, compactions)
                            {
                                said += &format!("\n\n{notice}");
                            }
                            text(&said, false)
                        }
                        Err(e) => text(&e, true),
                    };
                }
                let mut seen = std::collections::HashSet::new();
                let mut lines = vec![];
                let (mut sent, mut had_err) = (0usize, false);
                for key in targets {
                    let Some(w) = self.pool.find(&key) else {
                        lines.push(format!("{key}: no such shikigami"));
                        had_err = true;
                        continue;
                    };
                    if !seen.insert(w.id.clone()) {
                        continue;
                    }
                    let w_stats = w.clone();
                    let (ctx_used, compactions) =
                        tokio::task::spawn_blocking(move || w_stats.freshness_stats()).await.unwrap_or((0, 0));
                    let asked = w.state() == "asking";
                    match w.send(&msg_text, None, vec![]).await {
                        Ok(()) => {
                            if asked {
                                let _ = self.events.add(json!({"type": "worker", "event": "settled", "worker": w.id, "name": w.name(), "by": "seimei"}));
                            }
                            let mut line = format!("{}: sent", w.name());
                            if let Some(notice) = freshness_notice(&w.name(), &w.id, false, ctx_used, compactions) {
                                line.push_str(&format!(" ({notice})"));
                            }
                            lines.push(line);
                            sent += 1;
                        }
                        Err(e) => {
                            lines.push(format!("{}: {e}", w.name()));
                            had_err = true;
                        }
                    }
                }
                text(&lines.join("\n"), sent == 0 && had_err)
            }
            "stop" => {
                let (targets, is_batch) = match parse_worker_targets(a) {
                    Ok(v) => v,
                    Err(e) => return text(&e, true),
                };
                if !is_batch {
                    let Some(w) = self.pool.find(&targets[0]) else { return text("No such shikigami.", true) };
                    let state = w.state();
                    if !crate::workers::stoppable(&state) {
                        return text(&format!("{} is not running ({state}).", w.name()), false);
                    }
                    w.stop().await;
                    return text(&format!("Stopping {}.", w.name()), false);
                }
                let mut seen = std::collections::HashSet::new();
                let mut lines = vec![];
                let (mut ok_count, mut had_err) = (0usize, false);
                for key in targets {
                    let Some(w) = self.pool.find(&key) else {
                        lines.push(format!("{key}: no such shikigami"));
                        had_err = true;
                        continue;
                    };
                    if !seen.insert(w.id.clone()) {
                        continue;
                    }
                    let state = w.state();
                    if !crate::workers::stoppable(&state) {
                        lines.push(format!("{}: not running ({state})", w.name()));
                        ok_count += 1;
                        continue;
                    }
                    w.stop().await;
                    lines.push(format!("{}: stopping", w.name()));
                    ok_count += 1;
                }
                text(&lines.join("\n"), ok_count == 0 && had_err)
            }
            "adopt" => {
                let contexts = crate::plan::get().contexts();
                if !arg(a, "context").is_empty() && !contexts.contains(&arg(a, "context").as_str()) {
                    return text(&format!("Adopting failed: context is one of {}", contexts.join(", ")), true);
                }
                let when = Some(arg(a, "when")).filter(|w| !w.is_empty()).unwrap_or_else(|| "idle".into());
                let wish = Wish {
                    name: arg(a, "name"),
                    model: arg(a, "model"),
                    effort: arg(a, "effort"),
                    context: arg(a, "context"),
                    close_window: flag(&a["close_window"]),
                    project: arg(a, "project"),
                    task_id: arg(a, "task_id"),
                };
                match self.adopter.request(&arg(a, "session"), &when, wish).await {
                    Ok(said) => text(&upper_first(&said), false),
                    Err(e) => text(&format!("Adopting failed: {e}"), true),
                }
            }
            "archive" => {
                let Some(w) = self.pool.find(&arg(a, "worker")) else { return text("No such shikigami.", true) };
                let state = w.state();
                if !ENDED.contains(&state.as_str()) {
                    return text(&format!("Not archived: {} has not ended ({state}); stop it first.", w.name()), true);
                }
                let mut said = format!("Archived {}.", w.name());
                if flag(&a["remove_worktree"]) {
                    match self.pool.remove_worktree(&w, flag(&a["force"])).await {
                        Ok(done) => said += &format!(" {}.", upper_first(&done)),
                        Err(e) => return text(&format!("Not archived: {e}"), true),
                    }
                } else if let Some(t) = w.rec().worktree.filter(|t| !t.removed) {
                    said += &format!(" Its worktree {} stays; remove_worktree removes it.", t.path);
                }
                match self.pool.set_archived(&w, true) {
                    Ok(()) => text(&said, false),
                    Err(e) => text(&format!("Not archived: {e}"), true),
                }
            }
            "release" => {
                let Some(w) = self.pool.find(&arg(a, "worker")) else {
                    return text(&format!("No shikigami \"{}\".", arg(a, "worker")), true);
                };
                match self.adopter.release(&w, true).await {
                    Ok(said) => text(&upper_first(&said), false),
                    Err(e) => text(&format!("Releasing failed: {e}"), true),
                }
            }
            "tune" => {
                let Some(w) = self.pool.find(&arg(a, "worker")) else { return text("No such shikigami.", true) };
                let (effort, model) = (arg(a, "effort"), arg(a, "model"));
                let quiet = a.get("quiet").and_then(Value::as_bool);
                let channels = match parse_channels_arg(a) {
                    Ok(c) => c,
                    Err(e) => return text(&format!("Could not tune: {e}"), true),
                };
                let max_channel_messages = match parse_max_channel_messages(a) {
                    Ok(m) => m,
                    Err(e) => return text(&format!("Could not tune: {e}"), true),
                };
                let pick = |s: &str| Some(s.to_string()).filter(|s| !s.is_empty());
                match w
                    .tune(
                        pick(&effort).as_deref(),
                        pick(&model).as_deref(),
                        quiet,
                        channels,
                        max_channel_messages,
                        "seimei",
                    )
                    .await
                {
                    Err(e) => text(&e, true),
                    Ok(changed) if changed.is_empty() => text(&format!("{} already runs like that.", w.name()), false),
                    Ok(changed) => {
                        let later = if w.effort_pending() { " (the effort from its next turn)" } else { "" };
                        text(&format!("{}: {}{later}.", w.name(), changed.join(", ")), false)
                    }
                }
            }
            "recall" => self.recall(a).await,
            "restart" => self.restart(a),
            "worktrees" => self.worktrees(a).await,
            "usage" => {
                let _ = self.usage.refresh_agy(60.0).await;
                let me = self.clone();
                tokio::task::spawn_blocking(move || {
                    text(&me.usage.report(Some(&me.cost), &me.pool.own_sessions()), false)
                })
                .await
                .unwrap_or_else(|e| text(&format!("The tool failed: {e}"), true))
            }
            _ => {
                let (me, name, a) = (self.clone(), name.to_string(), a.clone());
                tokio::task::spawn_blocking(move || me.blocking(&name, &a))
                    .await
                    .unwrap_or_else(|e| text(&format!("The tool failed: {e}"), true))
            }
        }
    }

    /// The question card AskUserQuestion raises, for a harness without one: the user's pick, or why there is none.
    async fn ask(&self, a: &Value) -> Value {
        let input = json!({"questions": [{"question": a["question"], "header": a["header"], "options": a["options"]}]});
        match crate::permissions::ask(&self.pool.approvals, "seimei", &input).await.permission {
            Permission::Allow { updated_input, .. } => {
                let answers = updated_input.map(|u| u["answers"].clone()).unwrap_or_default();
                let picked = answers.as_object().into_iter().flatten().map(|(_, v)| as_text(v)).next();
                text(&format!("The user picked: {}", picked.unwrap_or_default()), false)
            }
            Permission::Deny { message, .. } => text(&message, false),
        }
    }

    async fn summon(&self, a: &Value) -> Value {
        let opt = |k: &str| Some(arg(a, k)).filter(|s| !s.is_empty());
        let harness = opt("harness").or_else(|| self.pool.default_harness().map(String::from));
        let agent_models = harness.as_deref().and_then(|h| self.pool.agent(h)).filter(|a| !a.models.is_empty());
        let bad = summon_problem_for(a, agent_models.as_ref().map(|a| a.models.as_slice()));
        if !bad.is_empty() {
            return text(&bad, true);
        }
        let lock = opt("lock");
        let after: Vec<String> = match a.get("after") {
            None | Some(Value::Null) => vec![],
            Some(Value::Array(items)) => items.iter().map(as_text).filter(|s| !s.trim().is_empty()).collect(),
            Some(Value::String(s)) if !s.trim().is_empty() => vec![s.trim().to_string()],
            Some(_) => return text("Could not summon: after must be a list of worker names or ids.", true),
        };
        let after_handoff = a.get("after_handoff").and_then(Value::as_bool);
        let running = self.pool.running();
        let will_queue = self.pool.will_queue(lock.as_deref(), &after);
        if !will_queue && running >= MAX_RUNNING && a["confirmed"] != true {
            return text(
                &format!(
                    "{running} shikigami are already running. Ask the user before starting more, then call again with \
                     confirmed=true."
                ),
                true,
            );
        }
        let timeout_mins = match a.get("timeout_mins") {
            None | Some(Value::Null) => None,
            Some(v) => {
                let parsed = v.as_u64().or_else(|| v.as_str().and_then(|s| s.trim().parse::<u64>().ok()));
                match parsed.and_then(|n| u32::try_from(n).ok()).filter(|&n| n >= 1) {
                    Some(n) => Some(n),
                    None => return text("Could not summon: timeout_mins must be a positive integer (minutes).", true),
                }
            }
        };
        let tools = (a["tools"].as_array().into_iter().flatten()).map(as_text).collect();
        let can_message: Vec<String> = match a.get("can_message") {
            None | Some(Value::Null) => vec![],
            Some(Value::Array(items)) => items.iter().map(as_text).filter(|s| !s.trim().is_empty()).collect(),
            Some(_) => return text("Could not summon: can_message must be a list of worker names or ids.", true),
        };
        let max_peer_turns = match a.get("max_peer_turns") {
            None | Some(Value::Null) => None,
            Some(v) => {
                let parsed = v.as_u64().or_else(|| v.as_str().and_then(|s| s.trim().parse::<u64>().ok()));
                let cap = crate::workers::HARD_MAX_PEER_TURNS;
                match parsed.and_then(|n| u32::try_from(n).ok()).filter(|&n| (1..=cap).contains(&n)) {
                    Some(n) => Some(n),
                    None => {
                        return text(
                            &format!("Could not summon: max_peer_turns must be an integer between 1 and {cap}."),
                            true,
                        );
                    }
                }
            }
        };
        let channels = match parse_channels_arg(a) {
            Ok(c) => c.unwrap_or_default(),
            Err(e) => return text(&format!("Could not summon: {e}"), true),
        };
        let max_channel_messages = match parse_max_channel_messages(a) {
            Ok(m) => m,
            Err(e) => return text(&format!("Could not summon: {e}"), true),
        };
        let context =
            opt("context").unwrap_or_else(|| crate::plan::get().contexts().last().copied().unwrap_or("256k").into());
        let task_brief = arg(a, "task");
        let brief_len = task_brief.chars().count();
        let s = Summon {
            name: arg(a, "name"),
            task: task_brief,
            cwd: arg(a, "cwd"),
            model: arg(a, "model"),
            effort: opt("effort"),
            context,
            subagents: opt("subagent_model").unwrap_or_default(),
            project: opt("project"),
            link: opt("task_id"),
            tools,
            mode: opt("mode"),
            harness: opt("harness"),
            account: opt("account"),
            worktree: opt("worktree"),
            base_ref: opt("base_ref"),
            quiet: flag(&a["quiet"]),
            ephemeral: flag(&a["ephemeral"]),
            timeout_mins,
            handoff_from: opt("handoff_from"),
            role: opt("role"),
            can_message,
            max_peer_turns,
            channels,
            max_channel_messages,
            lock,
            after,
            after_handoff,
        };
        let w = match self.pool.summon(s).await {
            Ok(w) => w,
            Err(e) => return text(&format!("Could not summon: {e}"), true),
        };
        let r = w.rec();
        let effort = r.effort.as_deref().filter(|e| !e.is_empty()).unwrap_or("default");
        let sub_note = if r.subagents.is_empty() { String::new() } else { format!(", subagents on {}", r.subagents) };
        let verb = if r.state == "queued" { "Queued" } else { "Summoned" };
        let mut said = format!(
            "{verb} {} ({}) in {} on {}, effort {effort}, mode {}, context {}{sub_note}.",
            r.name,
            w.id,
            r.cwd,
            r.model,
            w.mode(),
            r.context_cap,
        );
        if let Some(l) = r.lock.as_deref() {
            if r.lock_held {
                said += &format!(" Holds lock \"{l}\".");
            } else {
                said += &format!(" Waiting on lock \"{l}\".");
            }
        }
        if !r.after.is_empty() {
            let deps: Vec<String> = r
                .after
                .iter()
                .map(|id| match self.pool.get(id) {
                    Some(u) => format!("{} ({id})", u.name()),
                    None => id.clone(),
                })
                .collect();
            let handoff_note = if r.after_handoff { " with auto-handoff" } else { "" };
            said += &format!(" After: {}{handoff_note}.", deps.join(", "));
        }
        if let Some(role) = r.role.as_deref() {
            said += &format!(" Role: {role}.");
        }
        if r.quiet {
            said += " Wakeups muted.";
        }
        if r.ephemeral {
            said += " Ephemeral (not on the board).";
        }
        if let Some(mins) = r.timeout_mins {
            said += &format!(" Timeout {mins} min.");
        }
        if !r.can_message.is_empty() {
            let peers: Vec<String> = r
                .can_message
                .iter()
                .map(|id| match self.pool.get(id) {
                    Some(p) => format!("{} ({id}, max {} hops)", p.name(), crate::workers::peer_cap(&r, &p.rec())),
                    None => id.clone(),
                })
                .collect();
            said += &format!(" Linked peers: {}.", peers.join(", "));
        }
        if !r.channels.is_empty() {
            let chs: Vec<String> = r.channels.iter().map(|c| format!("#{c}")).collect();
            let cap = r.max_channel_messages.unwrap_or(crate::workers::DEFAULT_MAX_CHANNEL_MESSAGES);
            said += &format!(" Channels: {} (max {cap} msgs).", chs.join(", "));
        }
        if let Some(t) = &r.worktree {
            let from_ref = opt("base_ref").map(|b| format!(" (base {b})")).unwrap_or_default();
            said += &format!(" It works in its own worktree on branch {}{from_ref}, made from {}.", t.branch, t.repo);
        }
        if let Some((t, _)) = self.pool.current(&w.id) {
            said += &format!(" On the board as {t}.");
        }
        if brief_len > BRIEF_SOFT_MAX {
            said += &format!(
                "\n\nHeads-up: task brief is {brief_len} chars (over {BRIEF_SOFT_MAX}); long briefs raise resume \
                 rates and turn counts - keep briefs concise and reference repo docs or AGENTS.md."
            );
        }
        let (pool, w2) = (self.pool.clone(), w.clone());
        if let Ok(Some(crowd)) = tokio::task::spawn_blocking(move || writers(&pool, &w2)).await {
            said += &format!("\n\n{crowd}");
        }
        let hkey = self.pool.harness_key(r.harness.as_deref());
        if let Some(quota) = self.usage.quota_heads_up(&hkey, &r.model) {
            said += &format!("\n\n{quota}");
        }
        text(&said, false)
    }

    /// The voice partner's lookups, by their names in voice::lookups. Only the read-only actions named here run; anything else is refused.
    /// Blocking: run it off the async threads.
    pub fn lookup(&self, name: &str, a: &Value) -> Value {
        let heard = arg(a, "name");
        // The voice partner's deeper read: a count over 0 replaces the default, up to a cap.
        let count = |default: i64, max: i64| {
            let c = a["count"].as_i64().or_else(|| arg(a, "count").trim().parse().ok()).unwrap_or(0);
            if c > 0 { c.min(max) } else { default }
        };
        match name {
            "board" => {
                let all = self.board.lock().unwrap().text(false);
                text(&crate::voice::lookups::board(&all, &arg(a, "query")), false)
            }
            "shikigami" if heard.trim().is_empty() => self.workers(&json!({})),
            "shikigami" => {
                let listing = self.pool.listing();
                let rows = listing["list"].as_array().cloned().unwrap_or_default();
                let names: Vec<String> = rows.iter().filter_map(|w| w["name"].as_str().map(String::from)).collect();
                let Some(found) = crate::voice::lookups::closest(&heard, &names) else {
                    return text(&format!("No shikigami is called \"{heard}\". Running: {}", names.join(", ")), true);
                };
                self.blocking("peek", &json!({"worker": found, "count": count(12, 40)}))
            }
            "sessions" if heard.trim().is_empty() => self.blocking("sessions", &json!({})),
            "sessions" => {
                let live = sessions::all(&self.pool.own_sessions());
                let mut names: Vec<String> = live.iter().map(|s| s.name.clone()).collect();
                names.extend(live.iter().filter_map(|s| self.pool.aliases.of(s)));
                let Some(found) = crate::voice::lookups::closest(&heard, &names) else {
                    return text(&format!("No session is called \"{heard}\". Running: {}", names.join(", ")), true);
                };
                self.session_peek(&json!({"session": found, "count": count(4, 20)}))
            }
            _ => text(&format!("{name} is not a lookup"), true),
        }
    }

    /// A tool call that reads or writes files (pricing, images, the board): run off the async threads.
    fn blocking(&self, name: &str, a: &Value) -> Value {
        let s = |k: &str| arg(a, k);
        match name {
            "workers" => self.workers(a),
            "peek" => {
                let key = s("worker");
                let count = a["count"].as_i64().or_else(|| s("count").parse().ok()).unwrap_or(30).max(0) as usize;
                let parse_usize = |k: &str| {
                    a.get(k)
                        .and_then(|v| v.as_u64().or_else(|| v.as_str().and_then(|t| t.trim().parse::<u64>().ok())))
                        .map(|n| n as usize)
                };
                let offset = parse_usize("offset");
                let tail_chars = parse_usize("tail_chars").filter(|&n| n > 0);
                let Some(w) = self.pool.find(&key) else {
                    let Some(log_path) = safe_worker_log(self.pool.state(), &key) else {
                        return text("No such shikigami.", true);
                    };
                    let full = format!("its log: {}", log_path.display());
                    let head = format!("{} (from local log).", key.trim());
                    if flag(&a["full"]) {
                        let last = peek_log_last_assistant(&log_path);
                        return text(&whole_window(&head, last.as_deref(), &full, offset, tail_chars), false);
                    }
                    let lines = peek_log_recent(&log_path, count);
                    return text(&capped(&head, &lines, &full), false);
                };
                let r = w.rec();
                let log_path = w.log.path();
                let path = r.started.then(|| transcript(&r.session_id, &r.cwd)).flatten();
                let full = match path {
                    Some(p) => format!("its transcript: {}", p.display()),
                    None => format!("its log: {}", log_path.display()),
                };
                let task = chars(&r.task, 500);
                let head = match self.pool.current(&w.id) {
                    Some((id, title)) => {
                        format!("{} ({}) is {}. Now on {id} {title}. First task: {task}", w.name(), w.id, w.state())
                    }
                    None => format!("{} ({}) is {}. Task: {task}", w.name(), w.id, w.state()),
                };
                if flag(&a["full"]) {
                    let recent_last = w
                        .log
                        .before(None, 500)
                        .into_iter()
                        .rev()
                        .find(|e| e["type"] == "assistant" && !as_text(&e["text"]).trim().is_empty())
                        .map(|e| as_text(&e["text"]));
                    let last = match recent_last {
                        Some(msg) if !is_upstream_not_found(&msg) => Some(msg),
                        fallback => peek_log_last_assistant(log_path)
                            .or(fallback)
                            .or_else(|| (!r.result.trim().is_empty()).then_some(r.result)),
                    };
                    return text(&whole_window(&head, last.as_deref(), &full, offset, tail_chars), false);
                }
                let mut lines: Vec<String> = w.log.before(None, count).iter().filter_map(|ev| format_peek_event(ev)).collect();
                if lines.is_empty() && count > 0 && log_path.is_file() {
                    lines = peek_log_recent(log_path, count);
                }
                text(&capped(&head, &lines, &full), false)
            }
            "show_image" | "send_file" => {
                share(&self.events, &self.files, &self.uploads, &self.pool.denied(), name, a, json!({}))
            }
            "show_artifact" => share_artifact(&self.events, &self.artifacts, &self.pool.denied(), a, json!({})),
            "tasks" => {
                let (t, error) = self.board.lock().unwrap().tool(a);
                text(&t, error)
            }
            "notify" => {
                let level = Some(s("level")).filter(|l| !l.is_empty()).unwrap_or("normal".into());
                let key = Some(s("key")).filter(|k| !k.is_empty());
                let n = self.push.ping(&s("title"), &s("body"), &level, key.as_deref(), a["reply"] == true);
                let said = if n > 0 {
                    format!("Sent to {n} phone(s).")
                } else {
                    "Not sent: no paired phone with notifications, or the app is in front of the user.".into()
                };
                text(&said, false)
            }
            "voice_summary" => {
                let call = a["call"].as_i64().unwrap_or(0);
                if !self.events.get(call).is_some_and(|e| e["type"] == "voice_end") {
                    return text("No such call.", true);
                }
                let summary = s("text").trim().to_string();
                if summary.is_empty() {
                    return text("Not written: the text is empty.", true);
                }
                let _ = self.events.add(json!({"type": "voice_summary", "call": call, "summary": summary}));
                text("Written onto the call's card.", false)
            }
            "end_call" | "mute_call" | "unmute_call" => {
                if !self.line.on() {
                    return text("No direct voice call is on.", true);
                }
                // In the event stream right after the reply text so far: the call acts once that text has played.
                let what = match name {
                    "end_call" => "hang up",
                    "mute_call" => "mute",
                    _ => "unmute",
                };
                let seconds = a["seconds"].as_f64().filter(|s| s.is_finite() && *s >= 1.0).map(|s| s.min(3600.0));
                self.events.flash(json!({"type": "call", "do": what, "seconds": seconds}));
                text(
                    match name {
                        "end_call" => {
                            "The call hangs up once your words before this call are spoken; words after it are not."
                        }
                        "mute_call" if seconds.is_some() => {
                            "The user's mic and your voice pause once your words before this call are spoken, with a short falling tone, and come back after the seconds with a rising tone. Their button or a typed message unmutes sooner. Your replies meanwhile go to the chat as text."
                        }
                        "mute_call" => {
                            "The user's mic and your voice pause once your words before this call are spoken, with a short falling tone. Their button, a typed message or unmute_call brings both back. Your replies meanwhile go to the chat as text."
                        }
                        _ => "The user's mic and your voice are back: they hear a short rising tone.",
                    },
                    false,
                )
            }
            "presence" => {
                let rows = self.push.presence();
                if rows.is_empty() {
                    return text("No paired phone with notifications.", false);
                }
                let lines: Vec<String> = rows
                    .iter()
                    .map(|r| {
                        let phone = r["phone"].as_str().unwrap_or("");
                        if r["open"] == true {
                            format!("{phone}: open on {}", r["view"].as_str().unwrap_or(""))
                        } else if let Some(left) = r["left"].as_f64() {
                            format!("{phone}: closed (left {})", ago(now() - left))
                        } else {
                            format!("{phone}: closed")
                        }
                    })
                    .collect();
                text(&lines.join("\n"), false)
            }
            "sessions" => {
                let rows = sessions::all(&self.pool.own_sessions());
                if rows.is_empty() {
                    return text("No running sessions.", false);
                }
                let home = home().display().to_string();
                let lines: Vec<String> = (rows.iter())
                    .map(|s| {
                        let head = match self.pool.aliases.of(s) {
                            Some(a) if s.app().is_some() => format!("{a} = \"{}\" [{}]", s.name, s.pid_text()),
                            Some(a) => format!("{a} = \"{}\" [pid {}, to {}]", s.name, s.pid, s.address()),
                            None => format!("{} [{}]", s.name, s.pid_text()),
                        };
                        let mode = s.app().is_none().then(|| sessions::transcript_of(&s.rec)).flatten();
                        let mode = mode.and_then(|p| sessions::mode_of(&p));
                        let mode = mode.map(|m| format!(", mode {m}")).unwrap_or_default();
                        let moved = if s.moved() {
                            format!(", moved here from its terminal (pid {})", s.origin_pid)
                        } else if !s.origin.is_empty() {
                            format!(", continues session {}", s.origin.chars().take(8).collect::<String>())
                        } else {
                            String::new()
                        };
                        format!(
                            "{head}: {} since {}, last activity {}, {}{mode}{moved}, in {}",
                            s.status,
                            sessions::ago(s.since),
                            sessions::ago(s.active),
                            s.kind,
                            s.cwd.replacen(&home, "~", 1)
                        )
                    })
                    .collect();
                text(&lines.join("\n"), false)
            }
            "alias" => self.alias(a),
            "watch" => self.watch(a),
            "session_peek" => self.session_peek(a),
            "session_message" => self.session_message(a),
            "session_spawn" => self.session_spawn(a),
            "session_close" => self.session_close(a),
            _ => text(&format!("Tool '{name}' not found"), true),
        }
    }

    /// Lists or safely prunes seimei-created git worktrees, refusing active, dirty, or unmerged worktrees unless forced.
    async fn worktrees(&self, a: &Value) -> Value {
        let action = arg(a, "action");
        let action = if action.trim().is_empty() { "list" } else { action.trim() };
        let target = Some(arg(a, "target")).filter(|s| !s.trim().is_empty());
        let into = Some(arg(a, "into")).filter(|s| !s.trim().is_empty());
        match action {
            "list" => {
                let items = self.pool.list_worktrees(into.as_deref(), target.as_deref()).await;
                text(&crate::workers::worktree::format_list(&items), false)
            }
            "prune" => {
                let force = flag(&a["force"]);
                let dry_run = flag(&a["dry_run"]);
                let delete_branch = flag(&a["delete_branch"]);
                let (pruned, skipped, errors) = self
                    .pool
                    .prune_worktrees(into.as_deref(), target.as_deref(), force, dry_run, delete_branch)
                    .await;
                if pruned.is_empty() && skipped.is_empty() && errors.is_empty() {
                    return text("No matching seimei worktrees found.", false);
                }
                let mut lines = Vec::new();
                for p in &pruned {
                    lines.push(format!("pruned: {p}"));
                }
                for (label, why) in &skipped {
                    lines.push(format!("skipped {label}: {why}"));
                }
                for (label, err) in &errors {
                    lines.push(format!("error {label}: {err}"));
                }
                let is_err = !errors.is_empty() || (pruned.is_empty() && target.is_some() && !skipped.is_empty());
                text(&lines.join("\n"), is_err)
            }
            other => text(&format!("Unknown worktrees action \"{other}\" (expected list or prune)."), true),
        }
    }

    /// Schedules a clean server restart once the current dispatcher turn finishes, refusing active workers unless forced.
    fn restart(&self, a: &Value) -> Value {
        let force = flag(&a["force"]);
        let note = arg(a, "note");
        let active: Vec<String> = self
            .pool
            .all()
            .iter()
            .filter(|w| !w.is_thread() && crate::workers::stoppable(&w.state()))
            .map(|w| format!("{} ({})", w.name(), w.state()))
            .collect();
        if !active.is_empty() && !force {
            return text(
                &format!(
                    "Refused: {} shikigami active ({}). Stop them or wait for them to finish, or call restart with \
                     force=true.",
                    active.len(),
                    active.join(", ")
                ),
                true,
            );
        }
        if self.pool.restart_pending.swap(true, Ordering::SeqCst) {
            return text("Restart is already scheduled once this turn ends.", false);
        }
        if !note.trim().is_empty()
            && let Err(e) = crate::watches::save_after_restart_note(self.pool.state(), &note)
        {
            self.pool.restart_pending.store(false, Ordering::SeqCst);
            return text(&format!("Could not save after_restart note: {e}"), true);
        }
        if let Some(trigger) = self.pool.on_restart.get() {
            trigger();
        }
        let mut msg = "Restart scheduled: seimei will restart once this turn finishes.".to_string();
        if !note.trim().is_empty() {
            msg.push_str(" Saved after_restart note.");
        }
        if !active.is_empty() {
            msg.push_str(&format!(" Active shikigami ({}) will be resumed after restart.", active.join(", ")));
        }
        text(&msg, false)
    }

    /// Ranked BM25 search over local memory files, tasks, and conversational events.
    async fn recall(&self, a: &Value) -> Value {
        let q = arg(a, "q");
        if q.trim().is_empty() {
            return text("recall needs a non-empty query `q`.", true);
        }
        let scope = a["scope"].as_str().map(String::from);
        let limit = a["limit"].as_u64().map(|n| n as usize).unwrap_or(crate::memory::DEFAULT_LIMIT);
        let state = self.pool.state().to_path_buf();
        let res = tokio::task::spawn_blocking(move || crate::memory::search(&state, &q, scope.as_deref(), limit))
            .await
            .unwrap_or_else(|e| Err(format!("recall task failed: {e}")));
        match res {
            Ok(hits) => text(&crate::memory::format_hits(&hits), false),
            Err(e) => text(&e, true),
        }
    }

    /// Side threads: list, read, send, start, offer.
    async fn threads(&self, a: &Value) -> Value {
        let found = self.pool.thread(&arg(a, "thread"));
        let said = arg(a, "text").trim().to_string();
        match (a["action"].as_str(), found) {
            (Some("list"), _) => text(&self.thread_lines(), false),
            (Some("read" | "send"), None) => text("No such side thread.", true),
            (Some("read"), Some(w)) => {
                let r = w.rec();
                let head = format!("side thread \"{}\" ({}), {}, started {}:", r.name, w.id, r.state, since(r.created));
                text(&format!("{head}\n{}", self.pool.thread_transcript(&w)), false)
            }
            (Some("send"), Some(w)) if !said.is_empty() => {
                match self.pool.thread_say(&w, &said, None, vec![], true, Default::default()).await {
                    Ok(()) => text(&format!("Sent to \"{}\"; its answer comes back to you.", w.name()), false),
                    Err(e) => text(&e, true),
                }
            }
            (Some("start"), _) if !said.is_empty() => {
                let q = arg(a, "quote");
                let quote = match self.chat_message(&q, false) {
                    Some(ev) => Some(Quote { id: ev["id"].as_i64().unwrap_or(0), text: as_text(&ev["text"]) }),
                    None if q.trim().is_empty() => None,
                    None => return text("No message in the chat holds those words.", true),
                };
                let t = NewThread { text: said, quote, by_seimei: true, ..NewThread::default() };
                match self.pool.start_thread(t).await {
                    Ok(w) => text(
                        &format!("Started the side thread \"{}\" ({}); its answer comes back to you.", w.name(), w.id),
                        false,
                    ),
                    Err(e) => text(&e, true),
                }
            }
            (Some("send" | "start"), _) => text("text is the message.", true),
            (Some("offer"), _) => {
                let q = arg(a, "quote");
                if q.trim().is_empty() {
                    self.offer.store(true, Ordering::SeqCst);
                    return text("The chip goes under your reply when this turn ends.", false);
                }
                match self.offer_on(Some(&q)) {
                    Ok(()) => text("Offered under that reply.", false),
                    Err(e) => text(&e, true),
                }
            }
            _ => text("action is list, read, send, start or offer.", true),
        }
    }

    /// The threads for the dispatcher, newest first: open ones, then the newest archived.
    fn thread_lines(&self) -> String {
        let mut lines = vec![];
        let mut archived = 0;
        for w in self.pool.threads() {
            let row = self.pool.thread_row(&w);
            if row["archived"] == true {
                archived += 1;
                if archived > 20 {
                    continue;
                }
            }
            let mut line = format!("{} \"{}\": {}", w.id, as_text(&row["name"]), as_text(&row["state"]));
            let n = row["unread"].as_u64().unwrap_or(0);
            if n > 0 {
                line += &format!(", {n} unread");
            }
            if row["archived"] == true {
                line += ", archived";
            }
            if row["sent"].as_u64().unwrap_or(0) > 0 {
                line += &format!(", sent to you {}x", row["sent"]);
            }
            if let Some(s) = row["shikigami"].as_str() {
                line += &format!(", became shikigami {s}");
            }
            if row["by"] == "seimei" {
                line += ", started by you";
            }
            line += &format!(", last activity {}", since(row["updated"].as_f64().unwrap_or(0.0)));
            let last = as_text(&row["last"]);
            if !last.is_empty() {
                line += &format!(": {last}");
            }
            lines.push(line);
        }
        if lines.is_empty() { "No side threads.".into() } else { lines.join("\n") }
    }

    /// The newest chat message (only seimei's, or the user's too) holding these words.
    fn chat_message(&self, quote: &str, only_seimei: bool) -> Option<crate::events::Event> {
        let flat = |t: &str| t.to_lowercase().split_whitespace().collect::<Vec<_>>().join(" ");
        let q = flat(quote.trim_matches(['"', '\'', ' ']).trim_end_matches(['…', '.']));
        if q.chars().count() < 3 {
            return None;
        }
        let kinds: &[&str] = if only_seimei { &["assistant"] } else { &["assistant", "user"] };
        let recent = self.events.before(None, 3000);
        recent.into_iter().rev().find(|e| {
            kinds.contains(&e["type"].as_str().unwrap_or(""))
                && e["lane"] != "t"
                && flat(&as_text(&e["text"])).contains(&q)
        })
    }

    /// An "Ask on the side" chip under one of the dispatcher's chat replies: the one holding the quote, else its newest.
    pub fn offer_on(&self, quote: Option<&str>) -> Result<(), String> {
        let ev = match quote {
            Some(q) => self.chat_message(q, true).ok_or("No reply of yours in the chat holds those words.")?,
            None => (self.events.before(None, 200).into_iter().rev())
                .find(|e| e["type"] == "assistant" && e["lane"] != "t")
                .ok_or("No reply of yours in the chat yet.")?,
        };
        let _ = self.events.add(json!({"type": "offer", "re": ev["id"], "lane": "c"}));
        Ok(())
    }

    /// Watch rules: add, list, remove.
    fn watch(&self, a: &Value) -> Value {
        match a["action"].as_str() {
            Some("list") => text(&self.watches.listing(), false),
            Some("remove") => {
                let id = arg(a, "id");
                let said = if self.watches.remove(&id) { format!("Removed {id}.") } else { "No such rule.".into() };
                text(&said, false)
            }
            Some("after_restart") => match crate::watches::save_after_restart_note(self.pool.state(), &arg(a, "note")) {
                Ok(true) => text("Saved one-shot after_restart note.", false),
                Ok(false) => text("Cleared after_restart note.", false),
                Err(e) => text(&format!("Could not save after_restart note: {e}"), true),
            },
            Some("add") => {
                let or =
                    |k: &str, d: &str| Some(arg(a, k)).filter(|v| truthy(&a[k]) && !v.is_empty()).unwrap_or(d.into());
                let hours = match &a["hours"] {
                    Value::Number(n) => n.as_f64().unwrap_or(0.0),
                    Value::String(h) if !h.trim().is_empty() => match h.trim().parse::<f64>() {
                        Ok(h) => h,
                        Err(_) => {
                            return text(&format!("Could not add: hours must be a number, not \"{h}\""), true);
                        }
                    },
                    _ => DEFAULT_HOURS,
                };
                let mut rule = NewRule {
                    trigger: arg(a, "trigger"),
                    target: or("target", "*"),
                    title: or("title", ""),
                    body: or("body", ""),
                    level: or("level", "normal"),
                    key: if truthy(&a["key"]) { a["key"].clone() } else { Value::Null },
                    reply: flag(&a["reply"]),
                    hours,
                    repeat: flag(&a["repeat"]),
                    note: arg(a, "note"),
                    every: arg(a, "every"),
                    session: Value::Null,
                    by: String::new(),
                    shikigami: vec![],
                    bundle: flag(&a["bundle"]),
                };
                let wakes = WAKES.contains(&rule.trigger.as_str());
                // An unknown trigger is the first thing to hear about, then a missing title.
                if !wakes && rule.title.is_empty() && self.watches.triggers().iter().any(|(t, _)| *t == rule.trigger) {
                    return text("A rule needs a title for its ping.", true);
                }
                let session = arg(a, "session");
                if rule.trigger == "after_reboot" && !session.trim().is_empty() {
                    let own = self.pool.own_sessions();
                    let Some(s) = sessions::find(&session, &own, Some(&self.pool.aliases)) else {
                        return text(&format!("Could not add: no single running session matches \"{session}\"."), true);
                    };
                    rule.session =
                        json!({"id": s.session_id, "name": s.name, "cwd": s.cwd, "message": arg(a, "message")});
                }
                if rule.trigger == "shikigami_all_done" && rule.target != "*" {
                    for key in rule.target.split(',').map(str::trim).filter(|k| !k.is_empty()) {
                        let Some(w) = self.pool.find(key) else {
                            return text(&format!("Could not add: no shikigami \"{key}\"."), true);
                        };
                        if !rule.shikigami.iter().any(|(id, _, _)| *id == w.id) {
                            rule.shikigami.push((w.id.clone(), w.name(), w.state()));
                        }
                    }
                }
                let r = match self.watches.add(rule) {
                    Ok(r) => r,
                    Err(e) => return text(&format!("Could not add: {e}"), true),
                };
                let id = r["id"].as_str().unwrap_or("");
                if r["fired"] == true {
                    return text(&format!("Added {id}: they have all ended already, so it fired now."), false);
                }
                if wakes {
                    return text(&format!("Added {}.", Watches::wake_line(&r, now())), false);
                }
                text(
                    &format!(
                        "Added {id}: {} {}, expires in {}.",
                        r["trigger"].as_str().unwrap_or(""),
                        r["target"].as_str().unwrap_or(""),
                        mins(r["expires"].as_f64().unwrap_or(0.0) - now())
                    ),
                    false,
                )
            }
            _ => text("action is add, list or remove.", true),
        }
    }

    /// Name a session, drop a name, or list the names.
    fn alias(&self, a: &Value) -> Value {
        static NAME: LazyLock<regex::Regex> = LazyLock::new(|| regex::Regex::new(r"^[\w.-]{1,32}$").unwrap());
        let (name, key) = (arg(a, "alias").trim().to_string(), arg(a, "session").trim().to_string());
        let aliases = &self.pool.aliases;
        let own = self.pool.own_sessions();
        let rows = sessions::all(&own);
        if key.is_empty() && name.is_empty() {
            let all = aliases.all();
            if all.is_empty() {
                return text("No aliases yet.", false);
            }
            let lines: Vec<String> = (all.iter())
                .map(|al| match aliases.resolve(al, &rows) {
                    Some(s) => format!("{al} = \"{}\" [{}], {}", s.name, s.pid_text(), s.send_hint(!self.ask)),
                    None => format!("{al} = (not running)"),
                })
                .collect();
            return text(&lines.join("\n"), false);
        }
        if key.is_empty() {
            let said = if aliases.remove(&name) { format!("Removed {name}.") } else { format!("No alias {name}.") };
            return text(&said, false);
        }
        let Some(s) = sessions::find_any(&key, &own, Some(aliases)) else {
            return text(&format!("No single running session matches \"{key}\"."), true);
        };
        if name.is_empty() {
            return match aliases.of(&s) {
                Some(al) if aliases.remove(&al) => text(&format!("Removed {al}."), false),
                _ => text(&format!("{} has no alias.", s.name), false),
            };
        }
        if !NAME.is_match(&name) {
            return text("An alias is up to 32 letters, digits, dots, dashes or underscores.", true);
        }
        aliases.set(&name, &s);
        text(&format!("{name} = \"{}\" [{}], {}.", s.name, s.pid_text(), s.send_hint(!self.ask)), false)
    }

    /// A message to one of the user's external sessions, as their own prompt.
    fn session_message(&self, a: &Value) -> Value {
        let said = arg(a, "text").trim().to_string();
        if said.is_empty() {
            return text("text is the message", true);
        }
        let own = self.pool.own_sessions();
        let Some(s) = sessions::find_any(&arg(a, "session"), &own, Some(&self.pool.aliases)) else {
            return text("No single running session matches.", true);
        };
        let Some(src) = sessions::source_for(&s) else {
            return text(&format!("{} is not in an external app: {}.", s.name, s.send_hint(!self.ask)), true);
        };
        // Tools run on a blocking thread, which may wait on the runtime.
        match tokio::runtime::Handle::current().block_on(src.send(&s, &said)) {
            Ok(outcome) => match outcome.note {
                Some(how) => text(&format!("Sent to {}, {how}.", s.name), false),
                None => text(&format!("Typed into {}'s window and sent.", s.name), false),
            },
            Err(e) => text(&format!("Not sent to {}: {e}", s.name), true),
        }
    }

    /// Spawns a new interactive session in its own terminal, detached outside seimei's cgroup when permitted.
    fn session_spawn(&self, a: &Value) -> Value {
        let opt = |k: &str| Some(arg(a, k)).map(|v| v.trim().to_string()).filter(|v| !v.is_empty());
        let raw_cwd = arg(a, "cwd");
        if raw_cwd.trim().is_empty() {
            return text("session_spawn needs cwd.", true);
        }
        let expanded = std::path::PathBuf::from(crate::paths::expand(raw_cwd.trim()));
        let denied = self.pool.denied();
        if crate::permissions::path_denied(&expanded, &denied) {
            return text("Refused: that folder is denied.", true);
        }
        let canon = std::fs::canonicalize(&expanded).unwrap_or(expanded);
        if crate::permissions::path_denied(&canon, &denied) {
            return text("Refused: that folder is denied.", true);
        }
        if !canon.is_dir() {
            return text(&format!("No such folder: {}", canon.display()), true);
        }
        let cwd = canon.display().to_string();
        let title = opt("title").unwrap_or_else(|| {
            canon.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "session".into())
        });
        let spec = sessions::SpawnSpec {
            cwd: cwd.clone(),
            harness: opt("harness"),
            model: opt("model"),
            effort: opt("effort"),
            title: Some(title.clone()),
            prompt: opt("prompt"),
        };
        let empty = std::collections::BTreeMap::new();
        let agents = self.pool.agents.get().unwrap_or(&empty);
        let default_cli = seimei_proto::Options::default().cli_path().display().to_string();
        let inner = match sessions::build_spawn_argv(&spec, &default_cli, agents) {
            Ok(v) => v,
            Err(e) => return text(&format!("Could not spawn session: {e}"), true),
        };
        let detach = crate::util::detach_argv("seimei-sessions");
        let full = match sessions::build_terminal_cmd(self.pool.terminal(), &cwd, &title, &inner, &detach) {
            Ok(v) => v,
            Err(e) => return text(&format!("Could not spawn session: {e}"), true),
        };
        match sessions::spawn_detached_argv(&full, &cwd) {
            Ok(pid) => {
                let escaped = if detach.is_empty() { "" } else { ", outside seimei's cgroup" };
                text(&format!("Spawned session \"{title}\" in {cwd} (pid {pid}{escaped})."), false)
            }
            Err(e) => text(&format!("Could not spawn session: {e}"), true),
        }
    }

    /// Cleanly terminates a targeted interactive session by id, pid, name or alias without hanging on terminal close prompts.
    fn session_close(&self, a: &Value) -> Value {
        let key = arg(a, "session");
        if key.trim().is_empty() {
            return text("session_close needs session (id, pid, name or alias).", true);
        }
        let own = self.pool.own_sessions();
        let Some(s) = sessions::find_any(&key, &own, Some(&self.pool.aliases)) else {
            return text(&format!("No single running session matches \"{key}\"."), true);
        };
        if own.contains_key(&s.session_id) {
            return text("Refused: cannot close seimei's own session with session_close.", true);
        }
        let pid = match sessions::close_target_pid(&s) {
            Ok(p) => p,
            Err(e) => return text(&format!("Could not close {}: {e}", s.name), true),
        };
        match sessions::terminate_session_pid(pid, flag(&a["force"])) {
            Ok(how) => text(&format!("Closed session \"{}\" (pid {pid}): {how}.", s.name), false),
            Err(e) => text(&format!("Could not close \"{}\" (pid {pid}): {e}", s.name), true),
        }
    }

    /// A running session's last messages, open question and running calls.
    fn session_peek(&self, a: &Value) -> Value {
        let own = self.pool.own_sessions();
        let Some(s) = sessions::find_any(&arg(a, "session"), &own, Some(&self.pool.aliases)) else {
            let names: Vec<String> = sessions::all(&own).into_iter().map(|x| x.name).collect();
            return text(&format!("No single running session matches. Running: {}", names.join(", ")), true);
        };
        let count = a.get("count").map_or(Some(3), |c| c.as_i64().or_else(|| arg(a, "count").trim().parse().ok()));
        let Some(count) = count else { return text("count is a number", true) };
        let count = count.clamp(1, 20) as usize;
        let (p, mode, full) = if let Some(src) = sessions::source_for(&s) {
            match src.peek(&s, count) {
                Ok(p) => (p, String::new(), format!("its page in {}", src.app())),
                Err(e) => return text(&format!("Could not read {}: {e}", s.name), true),
            }
        } else {
            let Some(path) = sessions::transcript_of(&s.rec) else {
                return text(&format!("{} has no transcript yet.", s.name), false);
            };
            let mode = sessions::mode_of(&path).map(|m| format!(", mode {m}")).unwrap_or_default();
            (sessions::peek(&path, count), mode, format!("the transcript: {}", path.display()))
        };
        let py = |v: &Value| match v {
            Value::String(x) => x.clone(),
            Value::Null => "None".into(),
            v => v.to_string(),
        };
        let ts = |v: &Value| chars(v.as_str().unwrap_or(""), 19);
        let mut lines = vec![format!(
            "{} [{}, {}{mode}]: {} since {}, last activity {}, in {}; {}",
            s.name,
            s.pid_text(),
            s.kind,
            s.status,
            sessions::ago(s.since),
            sessions::ago(s.active),
            s.cwd,
            s.send_hint(!self.ask)
        )];
        for q in p["questions"].as_array().into_iter().flatten() {
            lines.push(format!(
                "\nOPEN {} (asked {}Z), waiting for an answer in {}:",
                if s.app().is_some() { "question" } else { "AskUserQuestion" },
                ts(&q["asked"]),
                s.app().unwrap_or("the terminal")
            ));
            for item in q["questions"].as_array().into_iter().flatten() {
                let multi = if item["multiSelect"].as_bool().unwrap_or(false) { " (multi-select)" } else { "" };
                lines.push(format!("- {}{multi}", py(&item["question"])));
                for (i, o) in item["options"].as_array().into_iter().flatten().enumerate() {
                    let d = if o.get("description").is_some() { py(&o["description"]) } else { String::new() };
                    lines.push(format!("    {}. {}: {d}", i + 1, py(&o["label"])));
                }
            }
        }
        for c in p["open_calls"].as_array().into_iter().flatten() {
            lines.push(format!("\nStill running: {} since {}Z: {}", py(&c["tool"]), ts(&c["since"]), py(&c["what"])));
        }
        let mut merged: Vec<(String, &str, String)> = vec![];
        for who in ["user", "assistant"] {
            for m in p[who].as_array().into_iter().flatten() {
                merged.push((py(&m[0]), who, py(&m[1])));
            }
        }
        merged.sort();
        let mut recent: Vec<String> = (merged.iter())
            .map(|(t, who, x)| format!("[{who} {}] {x}", t.chars().skip(11).take(8).collect::<String>()))
            .collect();
        if let Some(first) = recent.first_mut() {
            *first = format!("\nRecent messages, oldest first:\n{first}");
        }
        text(&capped(&lines.join("\n"), &recent, &full), false)
    }

    /// Shikigami from the last day, the archived ones, or every one's task metrics.
    fn workers(&self, a: &Value) -> Value {
        if a["metrics"] == true {
            let mut only = None;
            if a["worker"].as_str().is_some_and(|w| !w.is_empty()) {
                let Some(w) = self.pool.find(&arg(a, "worker")) else { return text("No such shikigami.", true) };
                only = Some(w.id.clone());
            }
            let rows = self.pool.metrics(&self.cost, &self.worker_events, only.as_deref());
            return text(&crate::metrics::text(&rows), false);
        }
        let archived = a["archived"] == true;
        let rows: Vec<Value> = if archived {
            let mut old: Vec<_> =
                self.pool.all().iter().map(|w| w.rec()).filter(|r| self.pool.archive.worker(r)).collect();
            old.sort_by(|x, y| y.updated.total_cmp(&x.updated));
            old.iter().take(50).map(|r| self.pool.info(r)).collect()
        } else {
            let listing = self.pool.listing();
            (listing["list"].as_array().into_iter().flatten()).filter(|w| w["archived"] != true).cloned().collect()
        };
        if rows.is_empty() {
            return text(if archived { "No archived shikigami." } else { "No shikigami in the last day." }, false);
        }
        let lines: Vec<String> = rows
            .iter()
            .map(|w| {
                let s = |k: &str| w[k].as_str().unwrap_or("").to_string();
                let mut line = format!(
                    "{} ({}): {}, {}, in {}",
                    s("name"),
                    s("id"),
                    s("state"),
                    since(w["updated"].as_f64().unwrap_or(0.0)),
                    s("cwd")
                );
                if let Some(t) = w["worktree"].as_object().filter(|t| t["removed"] != true) {
                    line += &format!(" (worktree on {} of {})", as_text(&t["branch"]), as_text(&t["repo"]));
                }
                if let Some(l) = w["lock"].as_str().filter(|s| !s.is_empty()) {
                    let held = if w["lock_held"] == true { "holding" } else { "waiting" };
                    line += &format!(", lock {l} ({held})");
                }
                if let Some(after) = w["after"].as_array().filter(|a| !a.is_empty()) {
                    let ids: Vec<String> = after.iter().filter_map(|v| v.as_str().map(String::from)).collect();
                    line += &format!(", after [{}]", ids.join(", "));
                }
                if w["quiet"] == true {
                    line += ", quiet";
                }
                if w["ephemeral"] == true {
                    line += ", ephemeral";
                }
                if !s("blocked_reason").is_empty() {
                    line += &format!(": blocked ({})", s("blocked_reason"));
                } else if !s("summary").is_empty() {
                    line += &format!(": {}", s("summary"));
                }
                line
            })
            .collect();
        text(&lines.join("\n"), false)
    }
}

fn ago(s: f64) -> String {
    let s = s.max(0.0) as u64;
    if s < 60 {
        format!("{s}s ago")
    } else if s < 3600 {
        format!("{} min ago", s / 60)
    } else {
        format!("{} h ago", s / 3600)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    #[test]
    fn share_refuses_denied_paths_and_symlinks() {
        let base = std::env::temp_dir().join(format!("seimei-share-deny-{}", crate::util::uuid4()));
        let secrets = base.join("secrets");
        std::fs::create_dir_all(&secrets).unwrap();
        let secret = secrets.join("api_key");
        std::fs::write(&secret, "super-secret").unwrap();
        let link = base.join("escape.txt");
        std::os::unix::fs::symlink(&secret, &link).unwrap();

        let events = EventLog::open(&base.join("events.jsonl")).unwrap();
        let files = Files::new(&base);
        let uploads = Uploads::new(&base);
        let denied = vec![format!("{}/", secrets.display())];

        for (tool, path) in [
            ("send_file", &secret),
            ("show_image", &secret),
            ("send_file", &link),
            ("show_image", &link),
        ] {
            let res = share(&events, &files, &uploads, &denied, tool, &json!({"path": path}), json!({}));
            assert_eq!(res["isError"], true, "{tool} on {}: {res}", path.display());
            assert!(res["content"][0]["text"].as_str().unwrap().contains("denied"), "{res}");
        }
        assert!(events.after(0).is_empty(), "refused share must not emit chat events");

        let _ = std::fs::remove_dir_all(&base);
    }

    #[cfg(unix)]
    #[test]
    fn share_artifact_validates_and_round_trips_events() {
        let base = std::env::temp_dir().join(format!("seimei-artifact-tool-{}", crate::util::uuid4()));
        let secrets = base.join("secrets");
        std::fs::create_dir_all(&secrets).unwrap();
        let secret_html = secrets.join("leak.html");
        std::fs::write(&secret_html, "<p>secret</p>").unwrap();
        let link_html = base.join("link.html");
        std::os::unix::fs::symlink(&secret_html, &link_html).unwrap();

        let log_path = base.join("events.jsonl");
        let events = EventLog::open(&log_path).unwrap();
        let artifacts = Artifacts::new(&base);
        let denied = vec![format!("{}/", secrets.display())];

        // Validation failures must not emit events.
        let bad_svg = base.join("bad.svg");
        std::fs::write(&bad_svg, [0xffu8, 0xfe, 0xfd]).unwrap();
        let big_html = base.join("big.html");
        std::fs::write(&big_html, vec![b'x'; crate::artifacts::MAX_BYTES + 1]).unwrap();
        let bad_cases = [
            json!({"title": "", "kind": "html", "content": "<p>x</p>"}),
            json!({"title": "Bad kind", "kind": "js", "content": "alert(1)"}),
            json!({"title": "Missing body", "kind": "html"}),
            json!({"title": "Both", "kind": "html", "content": "<p>x</p>", "path": "/tmp/a.html"}),
            json!({"title": "Relative", "kind": "html", "path": "relative.html"}),
            json!({"title": "Denied", "kind": "html", "path": secret_html}),
            json!({"title": "Symlink denied", "kind": "html", "path": link_html}),
            json!({"title": "Bad utf8", "kind": "svg", "path": bad_svg}),
            json!({"title": "Too big inline", "kind": "html", "content": "a".repeat(crate::artifacts::MAX_BYTES + 1)}),
            json!({"title": "Too big file", "kind": "html", "path": big_html}),
        ];
        for args in bad_cases {
            let res = share_artifact(&events, &artifacts, &denied, &args, json!({}));
            assert_eq!(res["isError"], true, "expected error for {args}: {res}");
        }
        assert!(events.after(0).is_empty(), "invalid show_artifact calls must not emit events");

        // An event-lane turn moves to chat when an artifact is shown.
        events.set_turn(serde_json::Map::from_iter([
            ("lane".into(), json!("t")),
            ("turn".into(), json!(7)),
            ("why".into(), json!("worker done")),
        ]));
        let html = "<!doctype html><h1>Demo</h1><script>console.log(1)</script>";
        let res = share_artifact(
            &events,
            &artifacts,
            &denied,
            &json!({"title": "Demo Card", "kind": "html", "content": html}),
            json!({}),
        );
        assert_eq!(res["isError"], false, "{res}");

        let svg_path = base.join("chart.svg");
        let svg = "<svg xmlns=\"http://www.w3.org/2000/svg\"><circle r=\"5\"/></svg>";
        std::fs::write(&svg_path, svg).unwrap();
        let res2 = share_artifact(
            &events,
            &artifacts,
            &denied,
            &json!({"title": "Chart", "kind": "svg", "path": svg_path}),
            json!({"from": "worker-1", "worker": "w1", "lane": "c"}),
        );
        assert_eq!(res2["isError"], false, "{res2}");

        // Re-open the log from disk to verify JSONL persistence round-trip.
        drop(events);
        let reopened = EventLog::open(&log_path).unwrap();
        let all = reopened.after(0);
        assert_eq!(all.len(), 2);
        let e1 = &all[0];
        let aid1 = e1["artifact"].as_str().unwrap();
        assert_eq!(e1["type"], "artifact");
        assert_eq!(e1["title"], "Demo Card");
        assert_eq!(e1["kind"], "html");
        assert_eq!(e1["size"], html.len());
        assert_eq!(e1["url"], format!("/api/artifacts/{aid1}"));
        assert_eq!(e1["lane"], "c");
        assert!(e1["id"].as_i64().unwrap() > 0);
        let (p1, k1) = artifacts.load(aid1).unwrap();
        assert_eq!(k1, "html");
        assert_eq!(std::fs::read_to_string(p1).unwrap(), html);

        let e2 = &all[1];
        let aid2 = e2["artifact"].as_str().unwrap();
        assert_eq!((&e2["type"], &e2["kind"], &e2["from"]), (&json!("artifact"), &json!("svg"), &json!("worker-1")));
        assert_eq!(e2["url"], format!("/api/artifacts/{aid2}"));

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn peek_log_helpers_recover_reports_past_404_and_deep_tool_tails() {
        let dir = std::env::temp_dir().join(format!("seimei-peek-log-{}", crate::util::uuid4()));
        let workers = dir.join("workers");
        std::fs::create_dir_all(&workers).unwrap();
        let log = workers.join("deadbeef.jsonl");

        // Write an early full report, >550 tool lines, then an upstream 404 stub at the end.
        let mut lines = vec![
            json!({"id": 1, "type": "user", "text": "audit the repo"}).to_string(),
            json!({"id": 2, "type": "assistant", "text": "Full audit report: all checks passed."}).to_string(),
        ];
        for i in 3..560 {
            lines.push(json!({"id": i, "type": "tool", "name": "Read", "summary": format!("file-{i}.rs")}).to_string());
        }
        lines.push(json!({"id": 560, "type": "tool_result", "error": true, "text": "exit 1"}).to_string());
        lines.push(json!({"id": 561, "type": "assistant", "text": "⚠ NOT_FOUND (code 404)"}).to_string());
        std::fs::write(&log, lines.join("\n") + "\n").unwrap();

        assert_eq!(peek_log_last_assistant(&log).as_deref(), Some("Full audit report: all checks passed."));
        let recent = peek_log_recent(&log, 3);
        assert_eq!(recent.len(), 3, "{recent:?}");
        assert!(recent[0].starts_with("[tool] Read: file-559.rs"), "{recent:?}");
        assert_eq!(recent[1], "[tool error] exit 1");
        assert_eq!(recent[2], "[assistant] ⚠ NOT_FOUND (code 404)");

        // Path traversal is refused; valid worker id resolves to workers/<id>.jsonl.
        assert_eq!(safe_worker_log(&dir, "deadbeef"), Some(log));
        assert_eq!(safe_worker_log(&dir, "../deadbeef"), None);
        assert_eq!(safe_worker_log(&dir, "a/b"), None);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn handoff_extracts_deduped_edited_files_and_compact_summary() {
        let dir = std::env::temp_dir().join(format!("seimei-handoff-{}", crate::util::uuid4()));
        std::fs::create_dir_all(&dir).unwrap();
        let log = dir.join("w1.jsonl");
        let mut rows = vec![
            json!({"id": 1, "type": "tool", "name": "Read", "summary": "src/ignored.rs"}).to_string(),
            json!({"id": 2, "type": "tool", "name": "Edit", "summary": "src/a.rs"}).to_string(),
            json!({"id": 3, "type": "tool", "name": "Write", "summary": "src/b.rs"}).to_string(),
            json!({"id": 4, "type": "tool", "name": "edit_file", "summary": "src/a.rs"}).to_string(),
        ];
        for i in 0..25 {
            rows.push(json!({"id": 10 + i, "type": "tool", "name": "Write", "summary": format!("src/f{i}.rs")}).to_string());
        }
        std::fs::write(&log, rows.join("\n") + "\n").unwrap();

        let (files, overflow) = edited_files_from_log(&log, HANDOFF_FILES_MAX);
        assert_eq!(files.len(), HANDOFF_FILES_MAX);
        assert_eq!(files[0], "src/a.rs");
        assert_eq!(files[1], "src/b.rs");
        assert!(!files.iter().any(|f| f.contains("ignored")), "{files:?}");
        assert_eq!(overflow, 7);

        let block = format_handoff("scout", "w1", Some(&"R".repeat(HANDOFF_SUMMARY_MAX + 50)), &files, overflow);
        assert!(block.starts_with("## Handoff from scout (w1)\nFinal summary:\n"), "{block}");
        assert!(block.contains("..."), "{block}");
        assert!(block.contains("- src/a.rs\n- src/b.rs"), "{block}");
        assert!(block.contains("- (+7 more)"), "{block}");

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn agy_summon_schema_uses_neon_guidance_and_drops_haiku_subagent_default() {
        let mut agents = std::collections::BTreeMap::new();
        agents.insert(
            "agy".into(),
            crate::workers::Agent {
                command: "/home/u/.local/bin/agy".into(),
                models: vec![
                    "gemini-4-neon-low".into(),
                    "gemini-4-neon-medium".into(),
                    "gemini-4-neon-high".into(),
                    "gemini-4-neon-xhigh".into(),
                ],
                ..Default::default()
            },
        );
        let spec = summon_spec_with(&[], &agents, Some("acp:agy"));
        let props = &spec["inputSchema"]["properties"];
        let desc = props["model"]["description"].as_str().unwrap_or("");
        assert!(desc.contains("high for ML/kernel/forensics/adversarial gates"), "{desc}");
        assert!(desc.contains("never xhigh on visual or iterative work"), "{desc}");
        assert!(props["subagent_model"].get("default").is_none(), "stale haiku default must be removed");
        assert!(props["subagent_model"].get("enum").is_none(), "stale model enum must be removed on ACP");
        assert_eq!(props["role"]["enum"], json!(["build", "gate"]));
    }

    #[test]
    fn freshness_notice_triggers_on_stale_task_switch_and_three_compactions() {
        assert_eq!(freshness_notice("w", "id1", false, 250_000, 1), None);
        assert_eq!(freshness_notice("w", "id1", true, 150_000, 0), None);
        assert!(
            freshness_notice("w", "id1", true, 210_000, 0)
                .is_some_and(|m| m.contains("switching tasks") && m.contains("rotate=true"))
        );
        assert!(
            freshness_notice("w", "id1", true, 90_000, 1)
                .is_some_and(|m| m.contains("switching tasks") && m.contains("handoff_from=\"id1\""))
        );
        assert!(
            freshness_notice("w", "id1", false, 100_000, 3)
                .is_some_and(|m| m.contains("3 compactions") && m.contains("rotate=true"))
        );
    }

    #[test]
    fn shikigami_spec_gates_message_peer_and_summon_lists_peer_fields() {
        let without = shikigami_spec(false, false);
        let names_without: Vec<&str> = without["tools"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|t| t["name"].as_str())
            .collect();
        assert!(!names_without.contains(&"message_peer"), "{names_without:?}");
        assert!(!names_without.contains(&"broadcast_channel"), "{names_without:?}");
        assert!(names_without.contains(&"ask"), "{names_without:?}");

        let peers_only = shikigami_spec(true, false);
        let names_peers: Vec<&str> = peers_only["tools"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|t| t["name"].as_str())
            .collect();
        assert!(names_peers.contains(&"message_peer"), "{names_peers:?}");
        assert!(!names_peers.contains(&"broadcast_channel"), "{names_peers:?}");
        let mp = peers_only["tools"].as_array().unwrap().iter().find(|t| t["name"] == "message_peer").unwrap();
        assert_eq!(mp["inputSchema"]["required"], json!(["worker", "text"]));
        assert_eq!(mp["inputSchema"]["properties"]["rotate"]["type"], "boolean");

        let with_chan = shikigami_spec(false, true);
        let names_chan: Vec<&str> = with_chan["tools"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|t| t["name"].as_str())
            .collect();
        assert!(names_chan.contains(&"message_peer"), "{names_chan:?}");
        assert!(names_chan.contains(&"broadcast_channel"), "{names_chan:?}");
        let bc = with_chan["tools"].as_array().unwrap().iter().find(|t| t["name"] == "broadcast_channel").unwrap();
        assert_eq!(bc["inputSchema"]["required"], json!(["channel", "text"]));

        let spec = summon_spec(&[], &[]);
        let props = &spec["inputSchema"]["properties"];
        assert_eq!(props["can_message"]["type"], "array");
        assert_eq!(props["max_peer_turns"]["minimum"], 1);
        assert_eq!(props["max_peer_turns"]["maximum"], crate::workers::HARD_MAX_PEER_TURNS);
        assert_eq!(props["channel"]["type"], "string");
        assert_eq!(props["channels"]["type"], "array");
        assert_eq!(props["max_channel_messages"]["minimum"], 1);
        assert_eq!(props["max_channel_messages"]["maximum"], crate::workers::HARD_MAX_CHANNEL_MESSAGES);
    }

    #[test]
    fn whole_window_supports_128k_untruncated_offset_and_tail() {
        // A 30k-char forensic report fits untruncated in one peek(full=true) call.
        let report_30k = format!("HEADER\n{}\nFOOTER", "x".repeat(30_000));
        let got = whole("w1 is done.", Some(&report_30k), "its log: w1.jsonl");
        assert!(got.contains("HEADER\n") && got.ends_with("\nFOOTER"), "30k report must not be truncated");
        assert!(!got.contains("more characters left out"), "{got}");

        // Reports larger than PEEK_FULL_MAX paginate cleanly via offset and tail_chars.
        let huge = format!("{}END_MARKER", "a".repeat(PEEK_FULL_MAX + 50));
        let page1 = whole_window("w1", Some(&huge), "w1.jsonl", None, None);
        assert!(page1.contains("60 more characters left out; all of it is in w1.jsonl"), "{page1}");
        let page2 = whole_window("w1", Some(&huge), "w1.jsonl", Some(PEEK_FULL_MAX), None);
        assert!(page2.contains("END_MARKER") && !page2.contains("more characters left out"), "{page2}");
        let tail = whole_window("w1", Some(&huge), "w1.jsonl", None, Some(25));
        assert!(tail.contains("tail 25 of") && tail.ends_with("END_MARKER"), "{tail}");
        let past = whole_window("w1", Some(&huge), "w1.jsonl", Some(PEEK_FULL_MAX + 500), None);
        assert!(past.contains("past the end"), "{past}");
    }

    fn make_test_tools(dir: &Path) -> Arc<Tools> {
        let events = Arc::new(EventLog::open(&dir.join("events.jsonl")).unwrap());
        let board = Arc::new(Mutex::new(Board::open(&dir.join("tasks.json"), Some(events.clone()))));
        let usage = Arc::new(Usage::new(dir, Some(events.clone())));
        let approvals = Arc::new(crate::approvals::Approvals::new(events.clone()));
        let audit = Arc::new(crate::audit::Audit::new(dir));
        let plugins = Arc::new(crate::plugins::Plugins::load(&toml::Table::new(), dir, &[]));
        let parts = crate::workers::Parts {
            events: events.clone(),
            board: board.clone(),
            usage: usage.clone(),
            approvals: approvals.clone(),
            audit,
            terminal: String::new(),
            plugins,
        };
        let pool = Pool::new(dir, "default", "test", parts).unwrap();
        let push = Push::new(
            events.clone(),
            None,
            crate::push::Fcm::new(dir.join("fcm.json")),
            crate::push::WebPush::new(dir.join("vapid.pem"), "http://localhost"),
        );
        Arc::new(Tools {
            line: Default::default(),
            adopter: Adopter::new(pool.clone(), approvals.clone(), dir),
            watches: Arc::new(Watches::new(&dir.join("watches.json"), push.clone(), Box::new(|_| {}))),
            files: pool.files.clone(),
            uploads: pool.uploads.clone(),
            artifacts: pool.artifacts.clone(),
            pool,
            worker_events: Arc::new(WorkerEvents::new(events.clone())),
            events: events.clone(),
            board,
            usage,
            cost: Arc::new(Cost::new(dir)),
            secrets: Arc::new(crate::secrets::Secrets::new(dir, events, approvals)),
            push,
            ask: false,
            offer: Default::default(),
        })
    }

    #[tokio::test]
    async fn restart_refuses_active_workers_unless_forced_and_saves_note() {
        let dir = std::env::temp_dir().join(format!("seimei-restart-tool-{}", crate::util::uuid4()));
        std::fs::create_dir_all(&dir).unwrap();
        // Seed one running worker record before loading Pool.
        let workers_json = json!([{
            "id": "wrun",
            "name": "builder",
            "task": "compile",
            "cwd": dir.display().to_string(),
            "model": "opus",
            "context_cap": "256k",
            "session_id": "s1",
            "state": "running",
            "created": 1.0,
            "updated": 1.0
        }]);
        std::fs::write(dir.join("workers.json"), workers_json.to_string()).unwrap();

        let tools = make_test_tools(&dir);
        let triggered = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let t2 = triggered.clone();
        let _ = tools.pool.on_restart.set(Arc::new(move || {
            t2.fetch_add(1, Ordering::SeqCst);
        }));

        // Refused without force: no note saved and restart hook not triggered.
        let refused = tools.clone().call("restart", &json!({"note": "check logs"})).await;
        assert_eq!(refused["isError"], true, "{refused}");
        assert!(refused["content"][0]["text"].as_str().unwrap().contains("Refused: 1 shikigami active"), "{refused}");
        assert_eq!(triggered.load(Ordering::SeqCst), 0);
        assert_eq!(crate::watches::take_after_restart_note(&dir), None);

        // Allowed with force=true: saves after_restart note and fires hook once.
        let forced = tools.clone().call("restart", &json!({"force": true, "note": "resume check"})).await;
        assert_eq!(forced["isError"], false, "{forced}");
        assert!(forced["content"][0]["text"].as_str().unwrap().contains("Restart scheduled"), "{forced}");
        assert_eq!(triggered.load(Ordering::SeqCst), 1);
        assert_eq!(crate::watches::take_after_restart_note(&dir).as_deref(), Some("resume check"));

        // Duplicate call while restart is already scheduled does not re-trigger the hook.
        let dup = tools.clone().call("restart", &json!({"force": true})).await;
        assert_eq!(dup["isError"], false, "{dup}");
        assert!(dup["content"][0]["text"].as_str().unwrap().contains("already scheduled"), "{dup}");
        assert_eq!(triggered.load(Ordering::SeqCst), 1);

        // With no active workers (after stopping wrun), restart succeeds without force.
        tools.pool.restart_pending.store(false, Ordering::SeqCst);
        tools.pool.find("wrun").unwrap().stop().await;
        let clean = tools.clone().call("restart", &json!({"note": "all quiet"})).await;
        assert_eq!(clean["isError"], false, "{clean}");
        assert_eq!(triggered.load(Ordering::SeqCst), 2);
        assert_eq!(crate::watches::take_after_restart_note(&dir).as_deref(), Some("all quiet"));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn batch_stop_and_message_handle_multiple_workers_dedup_and_validation() {
        let dir = std::env::temp_dir().join(format!("seimei-batch-tools-{}", crate::util::uuid4()));
        std::fs::create_dir_all(&dir).unwrap();
        let workers_json = json!([
            {"id": "w1", "name": "alpha", "task": "a", "cwd": dir.display().to_string(), "model": "opus", "context_cap": "256k", "session_id": "s1", "state": "running", "created": 1.0, "updated": 1.0},
            {"id": "w2", "name": "beta", "task": "b", "cwd": dir.display().to_string(), "model": "opus", "context_cap": "256k", "session_id": "s2", "state": "running", "created": 1.0, "updated": 1.0},
            {"id": "w3", "name": "gamma", "task": "c", "cwd": dir.display().to_string(), "model": "opus", "context_cap": "256k", "session_id": "s3", "state": "done", "created": 1.0, "updated": 1.0}
        ]);
        std::fs::write(dir.join("workers.json"), workers_json.to_string()).unwrap();
        let tools = make_test_tools(&dir);

        // Empty targets fail cleanly.
        let empty_stop = tools.clone().call("stop", &json!({})).await;
        assert_eq!(empty_stop["isError"], true, "{empty_stop}");

        // Batch stop stops multiple running workers in one call, dedups name/id aliases, and reports done/missing cleanly.
        let res = tools
            .clone()
            .call("stop", &json!({"workers": ["alpha", "w1", "beta", "gamma", "ghost"]}))
            .await;
        assert_eq!(res["isError"], false, "{res}");
        let body = res["content"][0]["text"].as_str().unwrap();
        assert_eq!(body.matches("alpha: stopping").count(), 1, "duplicate alias must be deduped: {body}");
        assert!(body.contains("beta: stopping"), "{body}");
        assert!(body.contains("gamma: not running (done)"), "{body}");
        assert!(body.contains("ghost: no such shikigami"), "{body}");
        assert_eq!(tools.pool.find("w1").unwrap().state(), "stopped");
        assert_eq!(tools.pool.find("w2").unwrap().state(), "stopped");

        // Batch stop with only missing workers returns isError: true.
        let miss = tools.clone().call("stop", &json!({"workers": ["nope1", "nope2"]})).await;
        assert_eq!(miss["isError"], true, "{miss}");

        // Batch message rejects rotate or task_id when targeting multiple workers.
        let bad_rot = tools
            .clone()
            .call("message", &json!({"workers": ["alpha", "beta"], "text": "go", "rotate": true}))
            .await;
        assert_eq!(bad_rot["isError"], true, "{bad_rot}");
        assert!(bad_rot["content"][0]["text"].as_str().unwrap().contains("does not support task_id or rotate"));

        let bad_tid = tools
            .clone()
            .call("message", &json!({"workers": ["alpha", "beta"], "text": "go", "task_id": "#1"}))
            .await;
        assert_eq!(bad_tid["isError"], true, "{bad_tid}");

        // Batch message with only missing targets returns per-target errors and isError: true.
        let miss_msg = tools
            .clone()
            .call("message", &json!({"workers": ["ghost1", "ghost2"], "text": "ping"}))
            .await;
        assert_eq!(miss_msg["isError"], true, "{miss_msg}");
        let mbody = miss_msg["content"][0]["text"].as_str().unwrap();
        assert!(mbody.contains("ghost1: no such shikigami") && mbody.contains("ghost2: no such shikigami"), "{mbody}");

        let _ = std::fs::remove_dir_all(&dir);
    }
}
