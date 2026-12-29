//! The dispatcher's own tools, served in-process as the `seimei` MCP server.

use std::borrow::Cow;
use std::collections::{BTreeMap, HashSet};
use std::fmt::Write;
use std::future::Future;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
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
use crate::util::{as_text, chars, flag, has_bytes, now, truthy};
use crate::watches::{DEFAULT_HOURS, NewRule, TRIGGERS, WAKES, Watches, mins};
use crate::workers::harness::transcript;
use crate::workers::{ACTIVE, EFFORTS, MODELS, NewThread, Pool, Quote, Summon, Worker};

/// data/tools.json with shared media tool schemas expanded into `shikigami` and `session`.
pub(crate) static SERVER: LazyLock<Value> = LazyLock::new(|| {
    let mut v: Value = serde_json::from_str(include_str!("../data/tools.json")).expect("tools.json");
    let media: Vec<Value> = v["tools"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|t| matches!(t["name"].as_str(), Some("show_image" | "send_file" | "show_artifact")))
        .cloned()
        .collect();
    for key in ["shikigami", "session"] {
        let Some(tag) =
            v[key].as_object_mut().and_then(|o| o.remove("inherit_media")).and_then(|s| s.as_str().map(String::from))
        else {
            continue;
        };
        let extra: Vec<Value> = media
            .iter()
            .map(|m| {
                let mut item = m.clone();
                if let Some(o) = item.as_object_mut() {
                    o.remove("_meta");
                    if let Some(d) = o.get("description").and_then(Value::as_str) {
                        o.insert("description".into(), json!(format!("{d} ({tag})")));
                    }
                }
                item
            })
            .collect();
        if let Some(arr) = v[key]["tools"].as_array_mut() {
            let pos = arr.len().min(2);
            arr.splice(pos..pos, extra);
        }
    }
    v
});

pub(crate) const MAX_RUNNING: usize = 5;
const PEEK_MAX: usize = 4000;
pub const PEEK_FULL_MAX: usize = 128 * 1024;
const BRIEF_SOFT_MAX: usize = 4_500;
const FRESHNESS_CTX_THRESHOLD: i64 = 200_000;
pub const HANDOFF_SUMMARY_MAX: usize = 1500;
pub const HANDOFF_FILES_MAX: usize = 20;
const SUMMON_PICKS: [&str; 4] = ["cwd", "model", "effort", "context"];
const EDIT_TOOLS: [&str; 12] = [
    "edit",
    "write",
    "write_file",
    "edit_file",
    "multiedit",
    "notebookedit",
    "replace_file_content",
    "multi_replace_file_content",
    "write_to_file",
    "create_file",
    "apply_patch",
    "patch",
];
type ToolOut = Result<String, String>;

fn is_upstream_not_found(text: &str) -> bool {
    let t = text.trim();
    !t.is_empty() && t.chars().count() <= 400 && {
        let u = t.to_ascii_uppercase();
        u.contains("NOT_FOUND") && u.contains("404")
    }
}

pub(crate) fn safe_worker_log(state: &Path, key: &str) -> Option<PathBuf> {
    let id = key.trim();
    (!id.is_empty() && id.len() <= 64 && id.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_')))
        .then(|| state.join("workers").join(format!("{id}.jsonl")))
        .filter(|p| p.is_file())
}

pub fn edited_files_from_log(path: &Path, limit: usize) -> (Vec<String>, usize) {
    let Ok(file) = std::fs::File::open(path) else { return (vec![], 0) };
    let (mut reader, mut line, mut seen, mut kept, mut overflow) =
        (BufReader::with_capacity(32 * 1024, file), Vec::new(), HashSet::new(), vec![], 0);
    while reader.read_until(b'\n', &mut line).unwrap_or(0) > 0 {
        let tr = line.trim_ascii();
        if has_bytes(tr, b"\"tool\"")
            && let Ok(ev) = serde_json::from_slice::<Value>(tr)
            && ev["type"] == "tool"
            && EDIT_TOOLS.contains(&ev["name"].as_str().unwrap_or("").trim().to_ascii_lowercase().as_str())
            && let Some(sum) = ev["summary"].as_str().map(str::trim).filter(|s| !s.is_empty())
            && seen.insert(sum.to_string())
        {
            if kept.len() < limit {
                kept.push(sum.to_string());
            } else {
                overflow += 1;
            }
        }
        line.clear();
    }
    (kept, overflow)
}

pub fn format_handoff(name: &str, id: &str, summary: Option<&str>, files: &[String], extra_files: usize) -> String {
    let mut out = format!("## Handoff from {name} ({id})\nFinal summary:\n");
    match summary.map(str::trim).filter(|s| !s.is_empty()) {
        Some(s) if s.chars().count() > HANDOFF_SUMMARY_MAX => {
            let _ = write!(out, "{}...", chars(s, HANDOFF_SUMMARY_MAX).trim_end());
        }
        Some(s) => out.push_str(s),
        None => out.push_str("(no summary recorded)"),
    }
    if !files.is_empty() {
        out.push_str("\n\nFiles edited/written:\n");
        for f in files {
            let _ = writeln!(out, "- {f}");
        }
        if extra_files > 0 {
            let _ = writeln!(out, "- (+{extra_files} more)");
        }
    }
    out.trim_end().into()
}

fn format_peek_event(ev: &Value) -> Option<String> {
    let t = |k: &str, n| chars(ev[k].as_str().unwrap_or(""), n);
    match ev["type"].as_str().unwrap_or("") {
        kind @ ("user" | "assistant") => Some(format!("[{kind}] {}", t("text", 1500))),
        "tool" => {
            Some(format!("[tool] {}: {}", ev["name"].as_str().unwrap_or(""), ev["summary"].as_str().unwrap_or("")))
        }
        "tool_result" if ev["error"] == true => Some(format!("[tool error] {}", t("text", 300))),
        _ => None,
    }
}

pub fn peek_log_last_assistant(path: &Path) -> Option<String> {
    let mut file = std::fs::File::open(path).ok()?;
    let len = file.metadata().ok()?.len();
    if len == 0 {
        return None;
    }
    let (mut fallback_err, mut found) = (None, None);
    let _ = crate::events::visit_lines_rev(&mut file, 0, len, |line| {
        if !has_bytes(line, b"\"assistant\"") {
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
            fallback_err.get_or_insert(text);
            return true;
        }
        found = Some(text);
        false
    });
    found.or(fallback_err)
}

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
            return raw.len() < count;
        }
        true
    });
    raw.reverse();
    raw.iter().filter_map(format_peek_event).collect()
}

fn effort_guide(quick: Option<&str>) -> String {
    let lookups = quick
        .filter(|q| !q.is_empty())
        .map_or_else(|| "low for lookups".into(), |q| format!("low (or the {q} model) for lookups"));
    format!(
        "reasoning effort, picked per task: {lookups}; medium for mockups, CSS and config; high for research, kernels and risky or delicate work; xhigh or max only for escalations or tasks seimei judges very important, never for long iterative work"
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
    pub ask: bool,
    pub offer: AtomicBool,
    pub line: Arc<crate::voice::Line>,
    pub secrets: Arc<crate::secrets::Secrets>,
}

pub fn text(t: &str, error: bool) -> Value {
    json!({"content": [{"type": "text", "text": t}], "isError": error})
}
fn to_value(res: ToolOut) -> Value {
    match res {
        Ok(s) => text(&s, false),
        Err(e) => text(&e, true),
    }
}
pub async fn serve<F, Fut>(spec: &Value, message: Value, call: F) -> Option<Value>
where
    F: FnOnce(String, Value) -> Fut,
    Fut: Future<Output = Value>,
{
    serve_lazy(|| Cow::Borrowed(spec), message, call).await
}

async fn serve_lazy<'a, S, F, Fut>(spec: S, message: Value, call: F) -> Option<Value>
where
    S: FnOnce() -> Cow<'a, Value>,
    F: FnOnce(String, Value) -> Fut,
    Fut: Future<Output = Value>,
{
    let id = message.get("id").cloned()?;
    let result = match message["method"].as_str().unwrap_or("") {
        "initialize" => {
            let mut r = spec()["initialize"].clone();
            if let Some(v) = message["params"]["protocolVersion"].as_str() {
                r["protocolVersion"] = json!(v);
            }
            r
        }
        "ping" => json!({}),
        "tools/list" => json!({"tools": spec()["tools"]}),
        "tools/call" => {
            call(message["params"]["name"].as_str().unwrap_or("").into(), message["params"]["arguments"].clone()).await
        }
        _ => {
            return Some(json!({"jsonrpc": "2.0", "id": id, "error": {"code": -32601, "message": "Method not found"}}));
        }
    };
    Some(json!({"jsonrpc": "2.0", "id": id, "result": result}))
}

fn arg(a: &Value, k: &str) -> String {
    as_text(&a[k])
}
fn opt(a: &Value, k: &str) -> Option<String> {
    Some(arg(a, k)).filter(|s| !s.is_empty())
}
fn opt_trim(a: &Value, k: &str) -> Option<String> {
    Some(arg(a, k).trim().into()).filter(|s: &String| !s.is_empty())
}
pub fn summon_problem(a: &Value) -> String {
    summon_problem_for(a, None)
}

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
        let models = agent_models.map_or_else(|| plan.model_guide(), |ms| ms.join(", "));
        return format!(
            "summon needs {}: pick {} for this task, there are no defaults. cwd: the project folder (~ only for home tasks). model: {models}. effort: {}. context: {}.",
            missing.join(", "),
            if missing.len() == 1 { "it" } else { "each" },
            effort_guide(agent_models.is_none().then_some(plan.quick.as_str())),
            plan.context_guide()
        );
    }
    let (contexts, show) = (plan.contexts(), |v: &Value| match v {
        Value::String(s) => format!("'{s}'"),
        v => v.to_string(),
    });
    if let Some(ms) = agent_models {
        if !a["model"].as_str().is_some_and(|v| ms.iter().any(|m| m == v)) {
            return format!("summon: model must be one of {}, not {}.", ms.join(", "), show(&a["model"]));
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
            return format!("summon: {k} must be one of {}, not {}.", choices.join(", "), show(&a[k]));
        }
    }
    String::new()
}

pub fn check_allowed_path(raw: &str, denied: &[String], require_abs: bool) -> Result<PathBuf, String> {
    let expanded = PathBuf::from(crate::paths::expand(raw));
    if require_abs && !expanded.is_absolute() {
        return Err("Refused: path must be absolute.".into());
    }
    if crate::permissions::path_denied(&expanded, denied) {
        return Err("Refused: that path is denied.".into());
    }
    let canon = std::fs::canonicalize(&expanded).unwrap_or(expanded);
    if crate::permissions::path_denied(&canon, denied) {
        return Err("Refused: that path is denied.".into());
    }
    Ok(canon)
}

fn emit_shared(events: &EventLog, mut ev: Value, from: Value, ok_msg: &str, err_prefix: &str) -> Value {
    for (k, v) in from.as_object().into_iter().flatten() {
        ev[k] = v.clone();
    }
    match events.add(ev) {
        Ok(_) => text(ok_msg, false),
        Err(e) => text(&format!("{err_prefix}: the event log is not writable ({e})"), true),
    }
}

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
    let canon = match check_allowed_path(&arg(a, "path"), denied, false) {
        Ok(p) => p,
        Err(e) => return text(&e, true),
    };
    let ev = match tool {
        "show_image" => {
            if std::fs::metadata(&canon).is_ok_and(|m| m.len() > MAX_BYTES as u64) {
                return text("That image is larger than 20 MB.", true);
            }
            match std::fs::read(&canon).map_err(|e| e.to_string()).and_then(|d| files.save(&d)) {
                Ok((file, _)) => json!({"type": "image", "file": file, "caption": caption}),
                Err(e) => return text(&format!("Could not show it: {e}"), true),
            }
        }
        _ => match uploads.add(&canon, None) {
            Ok(i) => {
                json!({"type": "file", "file": i["id"], "name": i["name"], "size": i["size"], "kind": i["kind"], "caption": caption})
            }
            Err(e) => return text(&format!("Could not send it: {e}"), true),
        },
    };
    let said = if tool == "show_image" {
        "Shown to the user.".into()
    } else {
        format!("Sent {} to the user.", as_text(&ev["name"]))
    };
    emit_shared(events, ev, from, &said, "Could not show it")
}

pub fn share_artifact(events: &EventLog, artifacts: &Artifacts, denied: &[String], a: &Value, from: Value) -> Value {
    let title = chars(arg(a, "title").trim(), 200);
    if title.is_empty() {
        return text("show_artifact needs a title.", true);
    }
    let Some(kind) = Artifacts::valid_kind(&arg(a, "kind")) else {
        return text("show_artifact: kind must be 'html' or 'svg'.", true);
    };
    let saved = match (a.get("content").and_then(Value::as_str).filter(|s| !s.is_empty()), opt_trim(a, "path")) {
        (Some(_), Some(_)) => return text("show_artifact: pass either content or path, not both.", true),
        (None, None) => return text("show_artifact: pass either content or path.", true),
        (Some(body), None) => artifacts.save(kind, body.as_bytes()),
        (None, Some(p)) => match check_allowed_path(&p, denied, true) {
            Ok(c) => artifacts.save_file(kind, &c),
            Err(e) => return text(&e, true),
        },
    };
    let (aid, kind, size) = match saved {
        Ok(r) => r,
        Err(e) => return text(&format!("Could not show artifact: {e}"), true),
    };
    let ev = json!({"type": "artifact", "artifact": aid, "title": title, "kind": kind, "size": size, "url": format!("/api/artifacts/{aid}")});
    emit_shared(events, ev, from, &format!("Shown artifact \"{title}\" to the user."), "Could not show the artifact")
}

pub fn capped(head: &str, lines: &[String], full: &str) -> String {
    let len = |s: &str| s.chars().count();
    let (mut out, mut size, mut cut) = (vec![], len(head), false);
    for ln in lines.iter().rev() {
        if size + len(ln) + 1 > PEEK_MAX {
            cut = true;
            let room = PEEK_MAX as i64 - size as i64 - 5;
            if out.is_empty() && room > 200 {
                out.push(format!("... {}", ln.chars().skip(len(ln).saturating_sub(room as usize)).collect::<String>()));
            }
            break;
        }
        out.push(ln.clone());
        size += len(ln) + 1;
    }
    let mut all = vec![head.into()];
    if cut {
        all.push(format!("[... older lines left out; all of it is in {full}]"));
    }
    all.extend(out.into_iter().rev());
    all.join("\n")
}

pub fn whole(head: &str, last: Option<&str>, full: &str) -> String {
    whole_window(head, last, full, None, None)
}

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
        return if start == 0 {
            format!("{head}\nIts last message, in full:\n{slice}")
        } else {
            format!(
                "{head}\nIts last message (tail {take} of {total} chars):\n[... {start} earlier characters omitted; pass offset=0 or read {full}]\n{slice}"
            )
        };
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
        let _ = write!(
            out,
            "\n[... {} more characters left out; {}]",
            total - end,
            if start == 0 { format!("all of it is in {full}") } else { format!("pass offset={end} or read {full}") }
        );
    }
    out
}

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
fn upper_first(s: &str) -> String {
    let mut it = s.chars();
    it.next().map(|c| c.to_uppercase().chain(it).collect()).unwrap_or_default()
}
fn repo_of(path: &str) -> String {
    std::process::Command::new("git")
        .args(["-C", path, "rev-parse", "--show-toplevel"])
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().into())
        .filter(|s: &String| !s.is_empty())
        .unwrap_or_else(|| path.into())
}

fn writers(pool: &Pool, w: &Worker) -> Option<String> {
    let (home_s, cwd) = (home().display().to_string(), w.rec().cwd);
    if cwd == home_s {
        return None;
    }
    let (root, project) = (repo_of(&cwd), project_of(&format!("{}/x", repo_of(&cwd))));
    let mut busy: Vec<String> = pool
        .all()
        .iter()
        .filter(|x| x.id != w.id)
        .map(|x| x.rec())
        .filter(|x| ACTIVE.contains(&x.state.as_str()) && x.cwd != home_s && (x.cwd == cwd || repo_of(&x.cwd) == root))
        .map(|x| format!("{} (shikigami, {})", x.name, x.state))
        .collect();
    busy.extend(
        pool.user_sessions()
            .iter()
            .filter(|s| {
                let sc = s["cwd"].as_str().unwrap_or("");
                s["status"] == "busy"
                    && (sc == root
                        || sc.starts_with(&format!("{root}/"))
                        || (project.is_some() && s["project"].as_str() == project.as_deref()))
            })
            .map(|s| format!("{} (the user's session, busy)", s["name"].as_str().unwrap_or(""))),
    );
    if busy.is_empty() {
        return None;
    }
    let base = Path::new(&root).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    Some(format!(
        "Heads-up: {} also {} in {}. Two writers in one checkout can overwrite each other's changes. If both edit files there, stop this one and summon it again with a worktree (a branch name, like {base}-{}): it then works in a checkout of its own.",
        busy.join(", "),
        if busy.len() == 1 { "works" } else { "work" },
        root.replacen(&home_s, "~", 1),
        w.name()
    ))
}

fn freshness_notice(name: &str, id: &str, switching_task: bool, ctx_used: i64, compactions: u64) -> Option<String> {
    let ctx_k = ctx_used / 1000;
    if switching_task && (ctx_used > FRESHNESS_CTX_THRESHOLD || compactions >= 1) {
        Some(format!(
            "Freshness notice: {name} ({id}) is switching tasks at {ctx_k}k context ({compactions} compaction(s)); rotate to a fresh shikigami via message(..., rotate=true) or summon(..., handoff_from=\"{id}\")."
        ))
    } else if compactions >= 3 {
        Some(format!(
            "Freshness notice: {name} ({id}) has {compactions} compactions ({ctx_k}k context); quality degrades past 3 compactions - rotate via message(..., rotate=true) or summon(..., handoff_from=\"{id}\")."
        ))
    } else {
        None
    }
}

pub fn shikigami_spec(has_peers: bool) -> Value {
    let mut spec = SERVER["shikigami"].clone();
    if !has_peers && let Some(tools) = spec["tools"].as_array_mut() {
        tools.retain(|t| t["name"] != "message_peer");
    }
    spec
}

fn parse_worker_targets(a: &Value) -> Result<(Vec<String>, bool), String> {
    let mut out: Vec<String> = opt_trim(a, "worker").into_iter().collect();
    let has_list = match a.get("workers") {
        None | Some(Value::Null) => false,
        Some(Value::Array(items)) => {
            for item in items {
                let s = as_text(item);
                let t = s.trim();
                if !t.is_empty() && !out.iter().any(|x| x == t) {
                    out.push(t.into());
                }
            }
            true
        }
        Some(_) => return Err("workers must be a list of shikigami ids or names.".into()),
    };
    if out.is_empty() {
        return Err("pass worker or workers.".into());
    }
    let batch = has_list || out.len() > 1;
    Ok((out, batch))
}

fn parse_str_list(a: &Value, key: &str, allow_str: bool, err: &str) -> Result<Vec<String>, String> {
    match a.get(key) {
        None | Some(Value::Null) => Ok(vec![]),
        Some(Value::Array(items)) => Ok(items.iter().map(as_text).filter(|s| !s.trim().is_empty()).collect()),
        Some(Value::String(s)) if allow_str && !s.trim().is_empty() => Ok(vec![s.trim().into()]),
        Some(_) => Err(err.into()),
    }
}

fn parse_u64_val(v: &Value) -> Option<u64> {
    v.as_u64().or_else(|| v.as_str().and_then(|s| s.trim().parse().ok()))
}
fn parse_u32_range(a: &Value, key: &str, max: Option<u32>, err: &str) -> Result<Option<u32>, String> {
    match a.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(v) => parse_u64_val(v)
            .and_then(|n| u32::try_from(n).ok())
            .filter(|&n| n >= 1 && max.is_none_or(|c| n <= c))
            .map(Some)
            .ok_or_else(|| err.into()),
    }
}

pub fn summon_spec(groups: &[String], agents: &[String]) -> Value {
    summon_spec_with(groups, &agents.iter().map(|a| (a.clone(), Default::default())).collect(), None)
}

fn summon_spec_with(
    groups: &[String],
    agents: &BTreeMap<String, crate::workers::Agent>,
    default_harness: Option<&str>,
) -> Value {
    let mut t = SERVER["tools"].as_array().into_iter().flatten().find(|t| t["name"] == "summon").cloned().unwrap();
    let props = &mut t["inputSchema"]["properties"];
    let plan = crate::plan::get();
    let (mut model_choices, mut model_notes) = (MODELS.iter().map(|m| m.to_string()).collect::<Vec<_>>(), vec![]);
    for (name, a) in agents.iter().filter(|(_, a)| !a.models.is_empty()) {
        for m in &a.models {
            if !model_choices.contains(m) {
                model_choices.push(m.clone());
            }
        }
        model_notes.push(format!("{name}: {}", a.models.join(", ")));
    }
    let reg = crate::harness::HarnessRegistry::build(Some(agents), default_harness, None);
    let default_entry = default_harness.and_then(|h| reg.get(h)).filter(|e| !e.is_builtin());
    let drop_ec = default_entry.is_some_and(|e| !e.models.is_empty());
    if drop_ec {
        let guide = if default_entry.is_some_and(|e| e.is_agy()) {
            "model for this task: high for ML/kernel/forensics/adversarial gates, medium for routine fixes/docs/config/scouts, low for quick lookups; never xhigh on visual or iterative work"
        } else {
            "model for this task"
        };
        props["model"]["enum"] = json!(model_choices);
        props["model"]["description"] = json!(format!("{guide} ({})", model_notes.join("; ")));
        if let Some(sub) = props["subagent_model"].as_object_mut() {
            sub.remove("default");
            sub.remove("enum");
            sub.insert(
                "description".into(),
                json!("optional subagent model override; omit on ACP agents so subagents inherit the harness model"),
            );
        }
    } else {
        if !model_notes.is_empty() {
            props["model"]["enum"] = json!(model_choices);
            props["model"]["description"] = json!(format!("{}; {}", plan.model_guide(), model_notes.join("; ")));
        } else {
            props["model"]["description"] = json!(plan.model_guide());
        }
        props["subagent_model"]["default"] = json!(plan.quick);
    }
    props["effort"]["description"] = json!(effort_guide((!drop_ec).then_some(plan.quick.as_str())));
    props["context"]["enum"] = json!(plan.contexts());
    props["context"]["description"] = json!(plan.context_guide());
    if !groups.is_empty() {
        props["tools"] = json!({"type": "array", "items": {"type": "string", "enum": groups}, "description": "plugin tool groups to grant it, with the same cards and rules as yours (their prompt sections come along); default none. Grant only what the task needs."});
    }
    if !agents.is_empty() {
        let (def_kind, def_name, harness) = (crate::workers::harness::KIND, crate::workers::harness::NAME, reg.ids());
        let desc = match default_entry {
            Some(def) => format!(
                "what it runs on: {} (the default) or another configured harness ({}). An agent with models in config uses the model you pick; one without picks its own.",
                def.id,
                harness.join(", ")
            ),
            None => format!(
                "what it runs on: {def_kind} ({def_name}, the default) or another configured harness. An agent with models in config uses the model you pick; otherwise it keeps its own model, and effort and context are ignored. Terminal resume and hand-off work only on harnesses that support them ({def_name} and Antigravity CLI). Only when the user asks for that agent."
            ),
        };
        props["harness"] = json!({"type": "string", "enum": harness, "description": desc});
    }
    if agents.values().any(|a| a.account_command.is_some()) {
        props["account"] = json!({"type": "string", "description": "login account for an agent whose config sets account_command: auto (the least-used pool account) or an enrolled account name; default auto"});
    }
    if drop_ec && let Some(req) = t["inputSchema"]["required"].as_array_mut() {
        req.retain(|v| v != "effort" && v != "context");
    }
    t
}

impl Tools {
    pub async fn handle(self: Arc<Self>, message: Value) -> Option<Value> {
        let me = self.clone();
        serve_lazy(|| Cow::Owned(self.spec()), message, move |name, args| async move { me.call(&name, &args).await })
            .await
    }

    fn spec(&self) -> Value {
        let mut spec = SERVER.clone();
        if !self.ask
            && let Some(tools) = spec["tools"].as_array_mut()
        {
            tools.retain(|t| t["name"] != "ask");
        }
        let empty = BTreeMap::new();
        let agents = self.pool.agents.get().unwrap_or(&empty);
        let mut tune_models: Vec<String> = MODELS.iter().map(|m| m.to_string()).collect();
        for m in agents.values().flat_map(|a| &a.models) {
            if !tune_models.contains(m) {
                tune_models.push(m.clone());
            }
        }
        let all_triggers = self.watches.triggers();
        let extra = &all_triggers[TRIGGERS.len()..];
        for t in spec["tools"].as_array_mut().into_iter().flatten() {
            match t["name"].as_str() {
                Some("summon") => {
                    *t = summon_spec_with(&self.pool.plugins.names(), agents, self.pool.default_harness())
                }
                Some("tune") if tune_models.len() > MODELS.len() => {
                    t["inputSchema"]["properties"]["model"]["enum"] = json!(tune_models);
                }
                Some("adopt") => {
                    t["inputSchema"]["properties"]["context"]["enum"] = json!(crate::plan::get().contexts());
                }
                Some("watch") if !extra.is_empty() => {
                    let fmt = |ts: &[(&str, &str)]| {
                        ts.iter().map(|(k, v)| format!("{k}: {v}")).collect::<Vec<_>>().join("; ")
                    };
                    t["description"] =
                        json!(t["description"].as_str().unwrap_or("").replace(&fmt(&TRIGGERS), &fmt(&all_triggers)));
                    t["inputSchema"]["properties"]["trigger"]["enum"] =
                        json!(all_triggers.iter().map(|(k, _)| *k).collect::<Vec<_>>());
                    if extra.iter().any(|(k, _)| *k == "queue_wait") {
                        let target = &mut t["inputSchema"]["properties"]["target"]["description"];
                        *target = json!(format!("{}; minutes for queue_wait", target.as_str().unwrap_or("")));
                    }
                }
                _ => {}
            }
        }
        spec
    }

    fn worker(&self, key: &str) -> Result<Arc<Worker>, String> {
        self.pool.find(key).ok_or_else(|| "No such shikigami.".into())
    }

    async fn call(self: Arc<Self>, name: &str, a: &Value) -> Value {
        match name {
            "summon" => to_value(self.summon(a).await),
            "ask" => self.ask(a).await,
            "secret" => self.secrets.tool(a).await,
            "threads" => to_value(self.threads(a).await),
            "message" => self.message_workers(a).await,
            "stop" => self.stop_workers(a).await,
            "adopt" => to_value(self.adopt(a).await),
            "archive" => to_value(self.archive(a).await),
            "release" => to_value(self.release(a).await),
            "tune" => to_value(self.tune(a).await),
            "recall" => to_value(self.recall(a).await),
            "restart" => to_value(self.restart(a)),
            "worktrees" => self.worktrees(a).await,
            "session_message" => to_value(self.session_message(a).await),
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

    async fn adopt(&self, a: &Value) -> ToolOut {
        let contexts = crate::plan::get().contexts();
        if let Some(c) = opt(a, "context")
            && !contexts.contains(&c.as_str())
        {
            return Err(format!("Adopting failed: context is one of {}", contexts.join(", ")));
        }
        let wish = Wish {
            name: arg(a, "name"),
            model: arg(a, "model"),
            effort: arg(a, "effort"),
            context: arg(a, "context"),
            close_window: flag(&a["close_window"]),
            project: arg(a, "project"),
            task_id: arg(a, "task_id"),
        };
        self.adopter
            .request(&arg(a, "session"), &opt(a, "when").unwrap_or_else(|| "idle".into()), wish)
            .await
            .map(|s| upper_first(&s))
            .map_err(|e| format!("Adopting failed: {e}"))
    }

    async fn archive(&self, a: &Value) -> ToolOut {
        let w = self.worker(&arg(a, "worker"))?;
        let state = w.state();
        if !ENDED.contains(&state.as_str()) {
            return Err(format!("Not archived: {} has not ended ({state}); stop it first.", w.name()));
        }
        let mut said = format!("Archived {}.", w.name());
        if flag(&a["remove_worktree"]) {
            let _ = write!(
                said,
                " {}.",
                upper_first(
                    &self
                        .pool
                        .remove_worktree(&w, flag(&a["force"]))
                        .await
                        .map_err(|e| format!("Not archived: {e}"))?
                )
            );
        } else if let Some(t) = w.rec().worktree.filter(|t| !t.removed) {
            let _ = write!(said, " Its worktree {} stays; remove_worktree removes it.", t.path);
        }
        self.pool.set_archived(&w, true).map_err(|e| format!("Not archived: {e}"))?;
        Ok(said)
    }

    async fn release(&self, a: &Value) -> ToolOut {
        let key = arg(a, "worker");
        let w = self.pool.find(&key).ok_or_else(|| format!("No shikigami \"{key}\"."))?;
        self.adopter.release(&w, true).await.map(|s| upper_first(&s)).map_err(|e| format!("Releasing failed: {e}"))
    }

    async fn tune(&self, a: &Value) -> ToolOut {
        let w = self.worker(&arg(a, "worker"))?;
        let changed = w
            .tune(
                opt(a, "effort").as_deref(),
                opt(a, "model").as_deref(),
                a.get("quiet").and_then(Value::as_bool),
                "seimei",
            )
            .await?;
        if changed.is_empty() {
            Ok(format!("{} already runs like that.", w.name()))
        } else {
            Ok(format!(
                "{}: {}{}.",
                w.name(),
                changed.join(", "),
                if w.effort_pending() { " (the effort from its next turn)" } else { "" }
            ))
        }
    }

    async fn send_one(&self, w: &Arc<Worker>, msg: &str, switching_task: bool) -> Result<Option<String>, String> {
        let w2 = w.clone();
        let (ctx_used, compactions) = tokio::task::spawn_blocking(move || w2.freshness_stats()).await.unwrap_or((0, 0));
        let asked = w.state() == "asking";
        w.send(msg, None, vec![]).await?;
        if asked {
            let _ = self
                .events
                .add(json!({"type": "worker", "event": "settled", "worker": w.id, "name": w.name(), "by": "seimei"}));
        }
        Ok(freshness_notice(&w.name(), &w.id, switching_task, ctx_used, compactions))
    }

    async fn for_workers<F, Fut>(&self, targets: Vec<String>, mut op: F) -> Value
    where
        F: FnMut(Arc<Worker>) -> Fut,
        Fut: Future<Output = Result<String, String>>,
    {
        let (mut seen, mut lines, mut ok, mut had_err) = (HashSet::new(), vec![], 0usize, false);
        for key in targets {
            let Some(w) = self.pool.find(&key) else {
                lines.push(format!("{key}: no such shikigami"));
                had_err = true;
                continue;
            };
            if !seen.insert(w.id.clone()) {
                continue;
            }
            match op(w.clone()).await {
                Ok(s) => {
                    lines.push(format!("{}: {s}", w.name()));
                    ok += 1;
                }
                Err(e) => {
                    lines.push(format!("{}: {e}", w.name()));
                    had_err = true;
                }
            }
        }
        text(&lines.join("\n"), ok == 0 && had_err)
    }

    async fn message_workers(&self, a: &Value) -> Value {
        let (targets, is_batch) = match parse_worker_targets(a) {
            Ok(v) => v,
            Err(e) => return text(&e, true),
        };
        let (tid, msg, rotate) = (arg(a, "task_id"), arg(a, "text"), flag(&a["rotate"]));
        if is_batch && targets.len() > 1 && (rotate || !tid.is_empty()) {
            return text("Batch message (multiple workers) does not support task_id or rotate.", true);
        }
        if !is_batch || (targets.len() == 1 && (rotate || !tid.is_empty())) {
            let w = match self.worker(&targets[0]) {
                Ok(w) => w,
                Err(e) => return text(&e, true),
            };
            if rotate {
                let (pn, pid) = (w.name(), w.id.clone());
                return to_value(
                    self.pool
                        .rotate(&w, msg, (!tid.is_empty()).then_some(tid), MAX_RUNNING, flag(&a["confirmed"]))
                        .await
                        .map(|f| {
                            format!(
                                "Rotated {pn} ({pid}) -> fresh {} ({}) in {} with handoff.",
                                f.name(),
                                f.id,
                                f.rec().cwd
                            )
                        })
                        .map_err(|e| format!("Could not rotate {pn}: {e}")),
                );
            }
            let switching =
                !tid.is_empty() && self.pool.current(&w.id).map(|(id, _)| id).as_deref() != Some(tid.as_str());
            let on = if tid.is_empty() {
                String::new()
            } else {
                match self.board.lock().unwrap().give(&w.id, &w.name(), &tid) {
                    Ok(t) => format!(" {} {} runs on it.", t.id, t.title),
                    Err(e) => return text(&format!("Not sent: {e}"), true),
                }
            };
            return to_value(self.send_one(&w, &msg, switching).await.map(|n| match n {
                Some(n) => format!("Sent to {}.{on}\n\n{n}", w.name()),
                None => format!("Sent to {}.{on}", w.name()),
            }));
        }
        self.for_workers(targets, |w| { let msg = msg.clone(); async move { Ok(self.send_one(&w, &msg, false).await?.map_or_else(|| "sent".into(), |n| format!("sent ({n})"))) } }).await
    }

    async fn stop_workers(&self, a: &Value) -> Value {
        let (targets, is_batch) = match parse_worker_targets(a) {
            Ok(v) => v,
            Err(e) => return text(&e, true),
        };
        if !is_batch {
            let w = match self.worker(&targets[0]) {
                Ok(w) => w,
                Err(e) => return text(&e, true),
            };
            let st = w.state();
            if !crate::workers::stoppable(&st) {
                return text(&format!("{} is not running ({st}).", w.name()), false);
            }
            w.stop().await;
            return text(&format!("Stopping {}.", w.name()), false);
        }
        self.for_workers(targets, |w| async move {
            let st = w.state();
            if crate::workers::stoppable(&st) {
                w.stop().await;
                Ok("stopping".into())
            } else {
                Ok(format!("not running ({st})"))
            }
        })
        .await
    }

    async fn ask(&self, a: &Value) -> Value {
        match crate::permissions::ask(
            &self.pool.approvals,
            "seimei",
            &json!({"questions": [{"question": a["question"], "header": a["header"], "options": a["options"]}]}),
        )
        .await
        .permission
        {
            Permission::Allow { updated_input, .. } => {
                let picked = updated_input
                    .and_then(|u| u["answers"].as_object().and_then(|m| m.values().next()).map(as_text))
                    .unwrap_or_default();
                text(&format!("The user picked: {picked}"), false)
            }
            Permission::Deny { message, .. } => text(&message, false),
        }
    }

    async fn summon(&self, a: &Value) -> ToolOut {
        let harness = opt(a, "harness").or_else(|| self.pool.default_harness().map(String::from));
        let agent_models = harness.as_deref().and_then(|h| self.pool.agent(h)).filter(|a| !a.models.is_empty());
        let bad = summon_problem_for(a, agent_models.as_ref().map(|a| a.models.as_slice()));
        if !bad.is_empty() {
            return Err(bad);
        }
        let lock = opt(a, "lock");
        let after = parse_str_list(a, "after", true, "Could not summon: after must be a list of worker names or ids.")?;
        let running = self.pool.running();
        if !self.pool.will_queue(lock.as_deref(), &after) && running >= MAX_RUNNING && a["confirmed"] != true {
            return Err(format!(
                "{running} shikigami are already running. Ask the user before starting more, then call again with confirmed=true."
            ));
        }
        let timeout_mins = parse_u32_range(
            a,
            "timeout_mins",
            None,
            "Could not summon: timeout_mins must be a positive integer (minutes).",
        )?;
        let can_message = parse_str_list(
            a,
            "can_message",
            false,
            "Could not summon: can_message must be a list of worker names or ids.",
        )?;
        let cap = crate::workers::HARD_MAX_PEER_TURNS;
        let max_peer_turns = parse_u32_range(
            a,
            "max_peer_turns",
            Some(cap),
            &format!("Could not summon: max_peer_turns must be an integer between 1 and {cap}."),
        )?;
        let (task_brief, brief_len) = {
            let t = arg(a, "task");
            let n = t.chars().count();
            (t, n)
        };
        let w = self
            .pool
            .summon(Summon {
                name: arg(a, "name"),
                task: task_brief,
                cwd: arg(a, "cwd"),
                model: arg(a, "model"),
                effort: opt(a, "effort"),
                context: opt(a, "context")
                    .unwrap_or_else(|| crate::plan::get().contexts().last().copied().unwrap_or("256k").into()),
                subagents: opt(a, "subagent_model").unwrap_or_default(),
                project: opt(a, "project"),
                link: opt(a, "task_id"),
                tools: a["tools"].as_array().into_iter().flatten().map(as_text).collect(),
                mode: opt(a, "mode"),
                harness: opt(a, "harness"),
                account: opt(a, "account"),
                worktree: opt(a, "worktree"),
                base_ref: opt(a, "base_ref"),
                quiet: flag(&a["quiet"]),
                ephemeral: flag(&a["ephemeral"]),
                timeout_mins,
                handoff_from: opt(a, "handoff_from"),
                role: opt(a, "role"),
                can_message,
                max_peer_turns,
                lock,
                after,
                after_handoff: a.get("after_handoff").and_then(Value::as_bool),
            })
            .await
            .map_err(|e| format!("Could not summon: {e}"))?;
        let r = w.rec();
        let effort = r.effort.as_deref().filter(|e| !e.is_empty()).unwrap_or("default");
        let sub_note = if r.subagents.is_empty() { String::new() } else { format!(", subagents on {}", r.subagents) };
        let mut said = format!(
            "{} {} ({}) in {} on {}, effort {effort}, mode {}, context {}{sub_note}.",
            if r.state == "queued" { "Queued" } else { "Summoned" },
            r.name,
            w.id,
            r.cwd,
            r.model,
            w.mode(),
            r.context_cap
        );
        if let Some(l) = r.lock.as_deref() {
            let _ = write!(said, " {} lock \"{l}\".", if r.lock_held { "Holds" } else { "Waiting on" });
        }
        if !r.after.is_empty() {
            let deps: Vec<_> = r
                .after
                .iter()
                .map(|id| self.pool.get(id).map_or_else(|| id.clone(), |u| format!("{} ({id})", u.name())))
                .collect();
            let _ =
                write!(said, " After: {}{}.", deps.join(", "), if r.after_handoff { " with auto-handoff" } else { "" });
        }
        if let Some(role) = r.role.as_deref() {
            let _ = write!(said, " Role: {role}.");
        }
        if r.quiet {
            said += " Wakeups muted.";
        }
        if r.ephemeral {
            said += " Ephemeral (not on the board).";
        }
        if let Some(m) = r.timeout_mins {
            let _ = write!(said, " Timeout {m} min.");
        }
        if !r.can_message.is_empty() {
            let peers: Vec<_> = r
                .can_message
                .iter()
                .map(|id| {
                    self.pool.get(id).map_or_else(
                        || id.clone(),
                        |p| format!("{} ({id}, max {} hops)", p.name(), crate::workers::peer_cap(&r, &p.rec())),
                    )
                })
                .collect();
            let _ = write!(said, " Linked peers: {}.", peers.join(", "));
        }
        if let Some(t) = &r.worktree {
            let _ = write!(
                said,
                " It works in its own worktree on branch {}{}, made from {}.",
                t.branch,
                opt(a, "base_ref").map(|b| format!(" (base {b})")).unwrap_or_default(),
                t.repo
            );
        }
        if let Some((t, _)) = self.pool.current(&w.id) {
            let _ = write!(said, " On the board as {t}.");
        }
        if brief_len > BRIEF_SOFT_MAX {
            let _ = write!(
                said,
                "\n\nHeads-up: task brief is {brief_len} chars (over {BRIEF_SOFT_MAX}); long briefs raise resume rates and turn counts - keep briefs concise and reference repo docs or AGENTS.md."
            );
        }
        let (pool, w2) = (self.pool.clone(), w.clone());
        if let Ok(Some(crowd)) = tokio::task::spawn_blocking(move || writers(&pool, &w2)).await {
            let _ = write!(said, "\n\n{crowd}");
        }
        if let Some(quota) = self.usage.quota_heads_up(&self.pool.harness_key(r.harness.as_deref()), &r.model) {
            let _ = write!(said, "\n\n{quota}");
        }
        Ok(said)
    }

    pub fn lookup(&self, name: &str, _a: &Value) -> Value {
        match name {
            "board" => text(&self.board.lock().unwrap().text(false), false),
            "shikigami" => to_value(self.workers(&json!({}))),
            "sessions" => self.blocking("sessions", &json!({})),
            _ => text(&format!("{name} is not a lookup"), true),
        }
    }

    fn blocking(&self, name: &str, a: &Value) -> Value {
        match name {
            "workers" => to_value(self.workers(a)),
            "peek" => to_value(self.peek(a)),
            "show_image" | "send_file" => {
                share(&self.events, &self.files, &self.uploads, &self.pool.denied(), name, a, json!({}))
            }
            "show_artifact" => share_artifact(&self.events, &self.artifacts, &self.pool.denied(), a, json!({})),
            "tasks" => {
                let (t, err) = self.board.lock().unwrap().tool(a);
                text(&t, err)
            }
            "notify" => {
                let n = self.push.ping(
                    &arg(a, "title"),
                    &arg(a, "body"),
                    &opt(a, "level").unwrap_or_else(|| "normal".into()),
                    opt(a, "key").as_deref(),
                    a["reply"] == true,
                );
                text(
                    &if n > 0 {
                        format!("Sent to {n} phone(s).")
                    } else {
                        "Not sent: no paired phone with notifications, or the app is in front of the user.".into()
                    },
                    false,
                )
            }
            "end_call" | "mute_call" | "unmute_call" => to_value(self.call_ctl(name, a)),
            "presence" => to_value(self.presence()),
            "sessions" => to_value(self.sessions_list()),
            "alias" => to_value(self.alias(a)),
            "watch" => to_value(self.watch(a)),
            "session_peek" => to_value(self.session_peek(a)),
            "session_spawn" => to_value(self.session_spawn(a)),
            "session_close" => to_value(self.session_close(a)),
            _ => text(&format!("Tool '{name}' not found"), true),
        }
    }

    fn call_ctl(&self, name: &str, a: &Value) -> ToolOut {
        if !self.line.on() {
            return Err("No direct voice call is on.".into());
        }
        let seconds = a["seconds"].as_f64().filter(|s| s.is_finite() && *s >= 1.0).map(|s| s.min(3600.0));
        self.events.flash(json!({"type": "call", "do": match name { "end_call" => "hang up", "mute_call" => "mute", _ => "unmute" }, "seconds": seconds}));
        Ok(match name {
            "end_call" => "The call hangs up once your words before this call are spoken; words after it are not.",
            "mute_call" if seconds.is_some() => "The user's mic and your voice pause once your words before this call are spoken, with a short falling tone, and come back after the seconds with a rising tone. Their button or a typed message unmutes sooner. Your replies meanwhile go to the chat as text.",
            "mute_call" => "The user's mic and your voice pause once your words before this call are spoken, with a short falling tone. Their button, a typed message or unmute_call brings both back. Your replies meanwhile go to the chat as text.",
            _ => "The user's mic and your voice are back: they hear a short rising tone.",
        }.into())
    }

    fn presence(&self) -> ToolOut {
        let rows = self.push.presence();
        if rows.is_empty() {
            return Ok("No paired phone with notifications.".into());
        }
        Ok(rows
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
            .collect::<Vec<_>>()
            .join("\n"))
    }

    fn sessions_list(&self) -> ToolOut {
        let rows = sessions::all(&self.pool.own_sessions());
        if rows.is_empty() {
            return Ok("No running sessions.".into());
        }
        let home_s = home().display().to_string();
        Ok(rows
            .iter()
            .map(|s| {
                let head = match self.pool.aliases.of(s) {
                    Some(a) if s.app().is_some() => format!("{a} = \"{}\" [{}]", s.name, s.pid_text()),
                    Some(a) => format!("{a} = \"{}\" [pid {}, to {}]", s.name, s.pid, s.address()),
                    None => format!("{} [{}]", s.name, s.pid_text()),
                };
                let mode = s
                    .app()
                    .is_none()
                    .then(|| sessions::transcript_of(&s.rec))
                    .flatten()
                    .and_then(|p| sessions::mode_of(&p))
                    .map(|m| format!(", mode {m}"))
                    .unwrap_or_default();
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
                    s.cwd.replacen(&home_s, "~", 1)
                )
            })
            .collect::<Vec<_>>()
            .join("\n"))
    }

    fn peek(&self, a: &Value) -> ToolOut {
        let key = arg(a, "worker");
        let count = a["count"].as_i64().or_else(|| arg(a, "count").parse().ok()).unwrap_or(30).max(0) as usize;
        let offset = a.get("offset").and_then(parse_u64_val).map(|n| n as usize);
        let tail_chars = a.get("tail_chars").and_then(parse_u64_val).map(|n| n as usize).filter(|&n| n > 0);
        let full_flag = flag(&a["full"]);
        let Some(w) = self.pool.find(&key) else {
            let lp = safe_worker_log(self.pool.state(), &key).ok_or_else(|| "No such shikigami.".to_string())?;
            let (full, head) = (format!("its log: {}", lp.display()), format!("{} (from local log).", key.trim()));
            return Ok(if full_flag {
                whole_window(&head, peek_log_last_assistant(&lp).as_deref(), &full, offset, tail_chars)
            } else {
                capped(&head, &peek_log_recent(&lp, count), &full)
            });
        };
        let (r, lp) = (w.rec(), w.log.path());
        let full = r
            .started
            .then(|| transcript(&r.session_id, &r.cwd))
            .flatten()
            .map_or_else(|| format!("its log: {}", lp.display()), |p| format!("its transcript: {}", p.display()));
        let task = chars(&r.task, 500);
        let head = match self.pool.current(&w.id) {
            Some((id, title)) => {
                format!("{} ({}) is {}. Now on {id} {title}. First task: {task}", w.name(), w.id, w.state())
            }
            None => format!("{} ({}) is {}. Task: {task}", w.name(), w.id, w.state()),
        };
        if full_flag {
            let recent = w
                .log
                .before(None, 500)
                .into_iter()
                .rev()
                .find(|e| e["type"] == "assistant" && !as_text(&e["text"]).trim().is_empty())
                .map(|e| as_text(&e["text"]));
            let last = match recent {
                Some(m) if !is_upstream_not_found(&m) => Some(m),
                fb => peek_log_last_assistant(lp).or(fb).or_else(|| (!r.result.trim().is_empty()).then_some(r.result)),
            };
            return Ok(whole_window(&head, last.as_deref(), &full, offset, tail_chars));
        }
        let mut lines: Vec<String> = w.log.before(None, count).iter().filter_map(|ev| format_peek_event(ev)).collect();
        if lines.is_empty() && count > 0 && lp.is_file() {
            lines = peek_log_recent(lp, count);
        }
        Ok(capped(&head, &lines, &full))
    }

    async fn worktrees(&self, a: &Value) -> Value {
        let (action, target, into) =
            (opt_trim(a, "action").unwrap_or_else(|| "list".into()), opt_trim(a, "target"), opt_trim(a, "into"));
        match action.as_str() {
            "list" => text(
                &crate::workers::worktree::format_list(
                    &self.pool.list_worktrees(into.as_deref(), target.as_deref()).await,
                ),
                false,
            ),
            "prune" => {
                let (pruned, skipped, errors) = self
                    .pool
                    .prune_worktrees(
                        into.as_deref(),
                        target.as_deref(),
                        flag(&a["force"]),
                        flag(&a["dry_run"]),
                        flag(&a["delete_branch"]),
                    )
                    .await;
                if pruned.is_empty() && skipped.is_empty() && errors.is_empty() {
                    return text("No matching seimei worktrees found.", false);
                }
                let mut lines: Vec<String> = pruned.iter().map(|p| format!("pruned: {p}")).collect();
                lines.extend(skipped.iter().map(|(l, w)| format!("skipped {l}: {w}")));
                lines.extend(errors.iter().map(|(l, e)| format!("error {l}: {e}")));
                text(
                    &lines.join("\n"),
                    !errors.is_empty() || (pruned.is_empty() && target.is_some() && !skipped.is_empty()),
                )
            }
            other => text(&format!("Unknown worktrees action \"{other}\" (expected list or prune)."), true),
        }
    }

    fn restart(&self, a: &Value) -> ToolOut {
        let (force, note) = (flag(&a["force"]), arg(a, "note"));
        let active: Vec<String> = self
            .pool
            .all()
            .iter()
            .filter(|w| !w.is_thread() && crate::workers::stoppable(&w.state()))
            .map(|w| format!("{} ({})", w.name(), w.state()))
            .collect();
        if !active.is_empty() && !force {
            return Err(format!(
                "Refused: {} shikigami active ({}). Stop them or wait for them to finish, or call restart with force=true.",
                active.len(),
                active.join(", ")
            ));
        }
        if self.pool.restart_pending.swap(true, Ordering::SeqCst) {
            return Ok("Restart is already scheduled once this turn ends.".into());
        }
        if !note.trim().is_empty()
            && let Err(e) = crate::watches::save_after_restart_note(self.pool.state(), &note)
        {
            self.pool.restart_pending.store(false, Ordering::SeqCst);
            return Err(format!("Could not save after_restart note: {e}"));
        }
        if let Some(trigger) = self.pool.on_restart.get() {
            trigger();
        }
        let mut msg = "Restart scheduled: seimei will restart once this turn finishes.".to_string();
        if !note.trim().is_empty() {
            msg += " Saved after_restart note.";
        }
        if !active.is_empty() {
            let _ = write!(msg, " Active shikigami ({}) will be resumed after restart.", active.join(", "));
        }
        Ok(msg)
    }

    async fn recall(&self, a: &Value) -> ToolOut {
        let q = arg(a, "q");
        if q.trim().is_empty() {
            return Err("recall needs a non-empty query `q`.".into());
        }
        let (scope, limit, state) = (
            a["scope"].as_str().map(String::from),
            a["limit"].as_u64().map_or(crate::memory::DEFAULT_LIMIT, |n| n as usize),
            self.pool.state().to_path_buf(),
        );
        Ok(crate::memory::format_hits(
            &tokio::task::spawn_blocking(move || crate::memory::search(&state, &q, scope.as_deref(), limit))
                .await
                .map_err(|e| format!("recall task failed: {e}"))??,
        ))
    }

    async fn threads(&self, a: &Value) -> ToolOut {
        let (found, said) = (self.pool.thread(&arg(a, "thread")), arg(a, "text").trim().to_string());
        match (a["action"].as_str(), found) {
            (Some("list"), _) => Ok(self.thread_lines()),
            (Some("read" | "send"), None) => Err("No such side thread.".into()),
            (Some("read"), Some(w)) => {
                let r = w.rec();
                Ok(format!(
                    "side thread \"{}\" ({}), {}, started {}:\n{}",
                    r.name,
                    w.id,
                    r.state,
                    since(r.created),
                    self.pool.thread_transcript(&w)
                ))
            }
            (Some("send"), Some(w)) if !said.is_empty() => {
                self.pool.thread_say(&w, &said, None, vec![], true, Default::default()).await?;
                Ok(format!("Sent to \"{}\"; its answer comes back to you.", w.name()))
            }
            (Some("start"), _) if !said.is_empty() => {
                let q = arg(a, "quote");
                let quote = match self.chat_message(&q, false) {
                    Some(ev) => Some(Quote { id: ev["id"].as_i64().unwrap_or(0), text: as_text(&ev["text"]) }),
                    None if q.trim().is_empty() => None,
                    None => return Err("No message in the chat holds those words.".into()),
                };
                let w = self
                    .pool
                    .start_thread(NewThread { text: said, quote, by_seimei: true, ..Default::default() })
                    .await?;
                Ok(format!("Started the side thread \"{}\" ({}); its answer comes back to you.", w.name(), w.id))
            }
            (Some("send" | "start"), _) => Err("text is the message.".into()),
            (Some("offer"), _) => {
                let q = arg(a, "quote");
                if q.trim().is_empty() {
                    self.offer.store(true, Ordering::SeqCst);
                    Ok("The chip goes under your reply when this turn ends.".into())
                } else {
                    self.offer_on(Some(&q))?;
                    Ok("Offered under that reply.".into())
                }
            }
            _ => Err("action is list, read, send, start or offer.".into()),
        }
    }

    fn thread_lines(&self) -> String {
        let (mut lines, mut archived) = (vec![], 0);
        for w in self.pool.threads() {
            let row = self.pool.thread_row(&w);
            if row["archived"] == true {
                archived += 1;
                if archived > 20 {
                    continue;
                }
            }
            let mut l = format!("{} \"{}\": {}", w.id, as_text(&row["name"]), as_text(&row["state"]));
            if let Some(n) = row["unread"].as_u64().filter(|&n| n > 0) {
                let _ = write!(l, ", {n} unread");
            }
            if row["archived"] == true {
                l += ", archived";
            }
            if let Some(n) = row["sent"].as_u64().filter(|&n| n > 0) {
                let _ = write!(l, ", sent to you {n}x");
            }
            if let Some(s) = row["shikigami"].as_str() {
                let _ = write!(l, ", became shikigami {s}");
            }
            if row["by"] == "seimei" {
                l += ", started by you";
            }
            let _ = write!(l, ", last activity {}", since(row["updated"].as_f64().unwrap_or(0.0)));
            let last = as_text(&row["last"]);
            if !last.is_empty() {
                let _ = write!(l, ": {last}");
            }
            lines.push(l);
        }
        if lines.is_empty() { "No side threads.".into() } else { lines.join("\n") }
    }

    fn chat_message(&self, quote: &str, only_seimei: bool) -> Option<crate::events::Event> {
        let flat = |t: &str| t.to_lowercase().split_whitespace().collect::<Vec<_>>().join(" ");
        let q = flat(quote.trim_matches(['"', '\'', ' ']).trim_end_matches(['…', '.']));
        if q.chars().count() < 3 {
            return None;
        }
        let kinds: &[&str] = if only_seimei { &["assistant"] } else { &["assistant", "user"] };
        self.events.before(None, 3000).into_iter().rev().find(|e| {
            kinds.contains(&e["type"].as_str().unwrap_or(""))
                && e["lane"] != "t"
                && flat(&as_text(&e["text"])).contains(&q)
        })
    }

    pub fn offer_on(&self, quote: Option<&str>) -> Result<(), String> {
        let ev = match quote {
            Some(q) => self.chat_message(q, true).ok_or("No reply of yours in the chat holds those words.")?,
            None => self
                .events
                .before(None, 200)
                .into_iter()
                .rev()
                .find(|e| e["type"] == "assistant" && e["lane"] != "t")
                .ok_or("No reply of yours in the chat yet.")?,
        };
        let _ = self.events.add(json!({"type": "offer", "re": ev["id"], "lane": "c"}));
        Ok(())
    }

    fn watch(&self, a: &Value) -> ToolOut {
        match a["action"].as_str() {
            Some("list") => Ok(self.watches.listing()),
            Some("remove") => {
                let id = arg(a, "id");
                Ok(if self.watches.remove(&id) { format!("Removed {id}.") } else { "No such rule.".into() })
            }
            Some("after_restart") => {
                crate::watches::save_after_restart_note(self.pool.state(), &arg(a, "note"))
                    .map(|s| {
                        if s {
                            "Saved one-shot after_restart note.".into()
                        } else {
                            "Cleared after_restart note.".into()
                        }
                    })
                    .map_err(|e| format!("Could not save after_restart note: {e}"))
            }
            Some("add") => {
                let or = |k: &str, d: &str| opt(a, k).filter(|_| truthy(&a[k])).unwrap_or_else(|| d.into());
                let hours = match &a["hours"] {
                    Value::Number(n) => n.as_f64().unwrap_or(0.0),
                    Value::String(h) if !h.trim().is_empty() => {
                        h.trim().parse().map_err(|_| format!("Could not add: hours must be a number, not \"{h}\""))?
                    }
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
                if !wakes && rule.title.is_empty() && self.watches.triggers().iter().any(|(t, _)| *t == rule.trigger) {
                    return Err("A rule needs a title for its ping.".into());
                }
                if rule.trigger == "after_reboot"
                    && let Some(session) = opt_trim(a, "session")
                {
                    let s = sessions::find(&session, &self.pool.own_sessions(), Some(&self.pool.aliases))
                        .ok_or_else(|| format!("Could not add: no single running session matches \"{session}\"."))?;
                    rule.session =
                        json!({"id": s.session_id, "name": s.name, "cwd": s.cwd, "message": arg(a, "message")});
                }
                if rule.trigger == "shikigami_all_done" && rule.target != "*" {
                    for key in rule.target.split(',').map(str::trim).filter(|k| !k.is_empty()) {
                        let w = self.pool.find(key).ok_or_else(|| format!("Could not add: no shikigami \"{key}\"."))?;
                        if !rule.shikigami.iter().any(|(id, _, _)| *id == w.id) {
                            rule.shikigami.push((w.id.clone(), w.name(), w.state()));
                        }
                    }
                }
                let r = self.watches.add(rule).map_err(|e| format!("Could not add: {e}"))?;
                let id = r["id"].as_str().unwrap_or("");
                if r["fired"] == true {
                    Ok(format!("Added {id}: they have all ended already, so it fired now."))
                } else if wakes {
                    Ok(format!("Added {}.", Watches::wake_line(&r, now())))
                } else {
                    Ok(format!(
                        "Added {id}: {} {}, expires in {}.",
                        r["trigger"].as_str().unwrap_or(""),
                        r["target"].as_str().unwrap_or(""),
                        mins(r["expires"].as_f64().unwrap_or(0.0) - now())
                    ))
                }
            }
            _ => Err("action is add, list or remove.".into()),
        }
    }

    fn alias(&self, a: &Value) -> ToolOut {
        let (name, key, aliases, own) = (
            arg(a, "alias").trim().to_string(),
            arg(a, "session").trim().to_string(),
            &self.pool.aliases,
            self.pool.own_sessions(),
        );
        let rows = sessions::all(&own);
        if key.is_empty() && name.is_empty() {
            let all = aliases.all();
            if all.is_empty() {
                return Ok("No aliases yet.".into());
            }
            return Ok(all
                .iter()
                .map(|al| match aliases.resolve(al, &rows) {
                    Some(s) => format!("{al} = \"{}\" [{}], {}", s.name, s.pid_text(), s.send_hint(!self.ask)),
                    None => format!("{al} = (not running)"),
                })
                .collect::<Vec<_>>()
                .join("\n"));
        }
        if key.is_empty() {
            return Ok(if aliases.remove(&name) { format!("Removed {name}.") } else { format!("No alias {name}.") });
        }
        let s = sessions::find_any(&key, &own, Some(aliases))
            .ok_or_else(|| format!("No single running session matches \"{key}\"."))?;
        if name.is_empty() {
            return Ok(match aliases.of(&s) {
                Some(al) if aliases.remove(&al) => format!("Removed {al}."),
                _ => format!("{} has no alias.", s.name),
            });
        }
        if name.len() > 32 || !name.chars().all(|c| c.is_alphanumeric() || matches!(c, '_' | '.' | '-')) {
            return Err("An alias is up to 32 letters, digits, dots, dashes or underscores.".into());
        }
        aliases.set(&name, &s);
        Ok(format!("{name} = \"{}\" [{}], {}.", s.name, s.pid_text(), s.send_hint(!self.ask)))
    }

    async fn session_message(&self, a: &Value) -> ToolOut {
        let (said, key, pool, ask) =
            (opt_trim(a, "text").ok_or("text is the message")?, arg(a, "session"), self.pool.clone(), self.ask);
        let s =
            tokio::task::spawn_blocking(move || sessions::find_any(&key, &pool.own_sessions(), Some(&pool.aliases)))
                .await
                .map_err(|e| format!("The tool failed: {e}"))?
                .ok_or("No single running session matches.")?;
        let src = sessions::source_for(&s)
            .ok_or_else(|| format!("{} is not in an external app: {}.", s.name, s.send_hint(!ask)))?;
        let out = src.send(&s, &said).await.map_err(|e| format!("Not sent to {}: {e}", s.name))?;
        Ok(out.note.map_or_else(
            || format!("Typed into {}'s window and sent.", s.name),
            |how| format!("Sent to {}, {how}.", s.name),
        ))
    }

    fn session_spawn(&self, a: &Value) -> ToolOut {
        let canon =
            check_allowed_path(&opt_trim(a, "cwd").ok_or("session_spawn needs cwd.")?, &self.pool.denied(), false)
                .map_err(|_| "Refused: that folder is denied.".to_string())?;
        if !canon.is_dir() {
            return Err(format!("No such folder: {}", canon.display()));
        }
        let (cwd, title) = (
            canon.display().to_string(),
            opt_trim(a, "title").unwrap_or_else(|| {
                canon.file_name().map_or_else(|| "session".into(), |n| n.to_string_lossy().into_owned())
            }),
        );
        let spec = sessions::SpawnSpec {
            cwd: cwd.clone(),
            harness: opt_trim(a, "harness"),
            model: opt_trim(a, "model"),
            effort: opt_trim(a, "effort"),
            title: Some(title.clone()),
            prompt: opt_trim(a, "prompt"),
        };
        let empty = BTreeMap::new();
        let inner = sessions::build_spawn_argv(
            &spec,
            &seimei_proto::default_cli().display().to_string(),
            self.pool.agents.get().unwrap_or(&empty),
        )
        .map_err(|e| format!("Could not spawn session: {e}"))?;
        let detach = crate::util::detach_argv("seimei-sessions");
        let full = sessions::build_terminal_cmd(self.pool.terminal(), &cwd, &title, &inner, &detach)
            .map_err(|e| format!("Could not spawn session: {e}"))?;
        let pid = sessions::spawn_detached_argv(&full, &cwd).map_err(|e| format!("Could not spawn session: {e}"))?;
        Ok(format!(
            "Spawned session \"{title}\" in {cwd} (pid {pid}{}).",
            if detach.is_empty() { "" } else { ", outside seimei's cgroup" }
        ))
    }

    fn session_close(&self, a: &Value) -> ToolOut {
        let (key, own) = (
            opt_trim(a, "session").ok_or("session_close needs session (id, pid, name or alias).")?,
            self.pool.own_sessions(),
        );
        let s = sessions::find_any(&key, &own, Some(&self.pool.aliases))
            .ok_or_else(|| format!("No single running session matches \"{key}\"."))?;
        if own.contains_key(&s.session_id) {
            return Err("Refused: cannot close seimei's own session with session_close.".into());
        }
        let pid = sessions::close_target_pid(&s).map_err(|e| format!("Could not close {}: {e}", s.name))?;
        let how = sessions::terminate_session_pid(pid, flag(&a["force"]))
            .map_err(|e| format!("Could not close \"{}\" (pid {pid}): {e}", s.name))?;
        Ok(format!("Closed session \"{}\" (pid {pid}): {how}.", s.name))
    }

    fn session_peek(&self, a: &Value) -> ToolOut {
        let own = self.pool.own_sessions();
        let Some(s) = sessions::find_any(&arg(a, "session"), &own, Some(&self.pool.aliases)) else {
            return Err(format!(
                "No single running session matches. Running: {}",
                sessions::all(&own).into_iter().map(|x| x.name).collect::<Vec<_>>().join(", ")
            ));
        };
        let count = a
            .get("count")
            .map_or(Some(3), |c| c.as_i64().or_else(|| arg(a, "count").trim().parse().ok()))
            .ok_or("count is a number")?
            .clamp(1, 20) as usize;
        let (p, mode, full) = if let Some(src) = sessions::source_for(&s) {
            (
                src.peek(&s, count).map_err(|e| format!("Could not read {}: {e}", s.name))?,
                String::new(),
                format!("its page in {}", src.app()),
            )
        } else {
            let Some(path) = sessions::transcript_of(&s.rec) else {
                return Ok(format!("{} has no transcript yet.", s.name));
            };
            (
                sessions::peek(&path, count),
                sessions::mode_of(&path).map(|m| format!(", mode {m}")).unwrap_or_default(),
                format!("the transcript: {}", path.display()),
            )
        };
        let (py, ts) = (
            |v: &Value| match v {
                Value::String(x) => x.clone(),
                Value::Null => "None".into(),
                v => v.to_string(),
            },
            |v: &Value| chars(v.as_str().unwrap_or(""), 19),
        );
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
                lines.push(format!(
                    "- {}{}",
                    py(&item["question"]),
                    if item["multiSelect"].as_bool().unwrap_or(false) { " (multi-select)" } else { "" }
                ));
                for (i, o) in item["options"].as_array().into_iter().flatten().enumerate() {
                    lines.push(format!(
                        "    {}. {}: {}",
                        i + 1,
                        py(&o["label"]),
                        o.get("description").map_or_else(String::new, py)
                    ));
                }
            }
        }
        for c in p["open_calls"].as_array().into_iter().flatten() {
            lines.push(format!("\nStill running: {} since {}Z: {}", py(&c["tool"]), ts(&c["since"]), py(&c["what"])));
        }
        let mut merged: Vec<_> = ["user", "assistant"]
            .into_iter()
            .flat_map(|who| p[who].as_array().into_iter().flatten().map(move |m| (py(&m[0]), who, py(&m[1]))))
            .collect();
        merged.sort();
        let mut recent: Vec<String> = merged
            .iter()
            .map(|(t, who, x)| format!("[{who} {}] {x}", t.chars().skip(11).take(8).collect::<String>()))
            .collect();
        if let Some(first) = recent.first_mut() {
            *first = format!("\nRecent messages, oldest first:\n{first}");
        }
        Ok(capped(&lines.join("\n"), &recent, &full))
    }

    fn workers(&self, a: &Value) -> ToolOut {
        if a["metrics"] == true {
            let only = opt(a, "worker").map(|k| self.worker(&k).map(|w| w.id.clone())).transpose()?;
            return Ok(crate::metrics::text(&self.pool.metrics(&self.cost, &self.worker_events, only.as_deref())));
        }
        let archived = a["archived"] == true;
        let rows: Vec<Value> = if archived {
            let board_now = self.pool.board.lock().unwrap().current_map();
            self.pool
                .archived_list(50)
                .into_iter()
                .map(|r| {
                    let t = board_now.get(&r.id).cloned();
                    self.pool.info_with_now(&r, t)
                })
                .collect()
        } else {
            self.pool.listing()["list"]
                .as_array()
                .into_iter()
                .flatten()
                .filter(|w| w["archived"] != true)
                .cloned()
                .collect()
        };
        if rows.is_empty() {
            return Ok(if archived { "No archived shikigami." } else { "No shikigami in the last day." }.into());
        }
        Ok(rows
            .iter()
            .map(|w| {
                let s = |k: &str| w[k].as_str().unwrap_or("");
                let mut l = format!(
                    "{} ({}): {}, {}, in {}",
                    s("name"),
                    s("id"),
                    s("state"),
                    since(w["updated"].as_f64().unwrap_or(0.0)),
                    s("cwd")
                );
                if let Some(t) = w["worktree"].as_object().filter(|t| t["removed"] != true) {
                    let _ = write!(l, " (worktree on {} of {})", as_text(&t["branch"]), as_text(&t["repo"]));
                }
                if let Some(lk) = w["lock"].as_str().filter(|s| !s.is_empty()) {
                    let _ = write!(l, ", lock {lk} ({})", if w["lock_held"] == true { "holding" } else { "waiting" });
                }
                if let Some(after) = w["after"].as_array().filter(|a| !a.is_empty()) {
                    let _ = write!(
                        l,
                        ", after [{}]",
                        after.iter().filter_map(Value::as_str).collect::<Vec<_>>().join(", ")
                    );
                }
                if w["quiet"] == true {
                    l += ", quiet";
                }
                if w["ephemeral"] == true {
                    l += ", ephemeral";
                }
                if !s("blocked_reason").is_empty() {
                    let _ = write!(l, ": blocked ({})", s("blocked_reason"));
                } else if !s("summary").is_empty() {
                    let _ = write!(l, ": {}", s("summary"));
                }
                l
            })
            .collect::<Vec<_>>()
            .join("\n"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct TmpDir(PathBuf);
    impl TmpDir {
        fn new(tag: &str) -> Self {
            let p = std::env::temp_dir().join(format!("seimei-{tag}-{}", crate::util::uuid4()));
            std::fs::create_dir_all(&p).unwrap();
            Self(p)
        }
    }
    impl std::ops::Deref for TmpDir {
        type Target = Path;
        fn deref(&self) -> &Path {
            &self.0
        }
    }
    impl Drop for TmpDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn seed_workers(dir: &Path, rows: &[(&str, &str, &str)]) {
        let list: Vec<Value> = rows
            .iter()
            .map(|(id, name, state)| {
                json!({
                    "id": id, "name": name, "task": "t", "cwd": dir.display().to_string(),
                    "model": "opus", "context_cap": "256k", "session_id": format!("s-{id}"),
                    "state": state, "created": 1.0, "updated": 1.0
                })
            })
            .collect();
        std::fs::write(dir.join("workers.json"), Value::Array(list).to_string()).unwrap();
    }

    fn make_test_tools(dir: &Path) -> Arc<Tools> {
        let events = Arc::new(EventLog::open(&dir.join("events.jsonl")).unwrap());
        let board = Arc::new(Mutex::new(Board::open(&dir.join("tasks.json"), Some(events.clone()))));
        let usage = Arc::new(Usage::new(dir, Some(events.clone())));
        let approvals = Arc::new(crate::approvals::Approvals::new(events.clone()));
        let parts = crate::workers::Parts {
            events: events.clone(),
            board: board.clone(),
            usage: usage.clone(),
            approvals: approvals.clone(),
            audit: Arc::new(crate::audit::Audit::new(dir)),
            terminal: String::new(),
            plugins: Arc::new(crate::plugins::Plugins::load(&toml::Table::new(), dir, &[])),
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

    #[cfg(unix)]
    #[test]
    fn share_refuses_denied_paths_and_symlinks() {
        let base = TmpDir::new("share-deny");
        let secrets = base.join("secrets");
        std::fs::create_dir_all(&secrets).unwrap();
        let (secret, link) = (secrets.join("api_key"), base.join("escape.txt"));
        std::fs::write(&secret, "super-secret").unwrap();
        std::os::unix::fs::symlink(&secret, &link).unwrap();
        let (events, files, uploads) =
            (EventLog::open(&base.join("events.jsonl")).unwrap(), Files::new(&base), Uploads::new(&base));
        let denied = vec![format!("{}/", secrets.display())];
        for (tool, path) in
            [("send_file", &secret), ("show_image", &secret), ("send_file", &link), ("show_image", &link)]
        {
            let res = share(&events, &files, &uploads, &denied, tool, &json!({"path": path}), json!({}));
            assert!(res["isError"] == true && res["content"][0]["text"].as_str().unwrap().contains("denied"), "{res}");
        }
        assert!(events.after(0).is_empty());
    }

    #[cfg(unix)]
    #[test]
    fn share_artifact_validates_and_round_trips_events() {
        let base = TmpDir::new("artifact-tool");
        let secrets = base.join("secrets");
        std::fs::create_dir_all(&secrets).unwrap();
        let (secret_html, link_html) = (secrets.join("leak.html"), base.join("link.html"));
        std::fs::write(&secret_html, "<p>secret</p>").unwrap();
        std::os::unix::fs::symlink(&secret_html, &link_html).unwrap();
        let log_path = base.join("events.jsonl");
        let (events, artifacts) = (EventLog::open(&log_path).unwrap(), Artifacts::new(&base));
        let denied = vec![format!("{}/", secrets.display())];
        let (bad_svg, big_html) = (base.join("bad.svg"), base.join("big.html"));
        std::fs::write(&bad_svg, [0xffu8, 0xfe, 0xfd]).unwrap();
        std::fs::write(&big_html, vec![b'x'; crate::artifacts::MAX_BYTES + 1]).unwrap();
        for args in [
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
        ] {
            assert_eq!(share_artifact(&events, &artifacts, &denied, &args, json!({}))["isError"], true, "{args}");
        }
        assert!(events.after(0).is_empty());

        events.set_turn(serde_json::Map::from_iter([
            ("lane".into(), json!("t")),
            ("turn".into(), json!(7)),
            ("why".into(), json!("worker done")),
        ]));
        let html = "<!doctype html><h1>Demo</h1><script>console.log(1)</script>";
        assert_eq!(
            share_artifact(
                &events,
                &artifacts,
                &denied,
                &json!({"title": "Demo Card", "kind": "html", "content": html}),
                json!({})
            )["isError"],
            false
        );
        let svg_path = base.join("chart.svg");
        let svg = "<svg xmlns=\"http://www.w3.org/2000/svg\"><circle r=\"5\"/></svg>";
        std::fs::write(&svg_path, svg).unwrap();
        assert_eq!(
            share_artifact(
                &events,
                &artifacts,
                &denied,
                &json!({"title": "Chart", "kind": "svg", "path": svg_path}),
                json!({"from": "worker-1", "worker": "w1", "lane": "c"})
            )["isError"],
            false
        );

        drop(events);
        let all = EventLog::open(&log_path).unwrap().after(0);
        assert_eq!(all.len(), 2);
        let aid1 = all[0]["artifact"].as_str().unwrap();
        assert_eq!(
            (&all[0]["type"], &all[0]["title"], &all[0]["kind"], &all[0]["size"], &all[0]["url"], &all[0]["lane"]),
            (
                &json!("artifact"),
                &json!("Demo Card"),
                &json!("html"),
                &json!(html.len()),
                &json!(format!("/api/artifacts/{aid1}")),
                &json!("c")
            )
        );
        assert!(all[0]["id"].as_i64().unwrap() > 0);
        let (p1, k1) = artifacts.load(aid1).unwrap();
        assert_eq!((k1, std::fs::read_to_string(p1).unwrap().as_str()), ("html", html));
        let aid2 = all[1]["artifact"].as_str().unwrap();
        assert_eq!(
            (&all[1]["type"], &all[1]["kind"], &all[1]["from"], &all[1]["url"]),
            (&json!("artifact"), &json!("svg"), &json!("worker-1"), &json!(format!("/api/artifacts/{aid2}")))
        );
    }

    #[test]
    fn peek_log_helpers_recover_reports_past_404_and_deep_tool_tails() {
        let dir = TmpDir::new("peek-log");
        let workers = dir.join("workers");
        std::fs::create_dir_all(&workers).unwrap();
        let log = workers.join("deadbeef.jsonl");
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
        assert!(
            recent.len() == 3
                && recent[0].starts_with("[tool] Read: file-559.rs")
                && recent[1] == "[tool error] exit 1"
                && recent[2] == "[assistant] ⚠ NOT_FOUND (code 404)"
        );
        assert_eq!(
            (safe_worker_log(&dir, "deadbeef"), safe_worker_log(&dir, "../deadbeef"), safe_worker_log(&dir, "a/b")),
            (Some(log), None, None)
        );
    }

    #[test]
    fn handoff_extracts_deduped_edited_files_and_compact_summary() {
        let dir = TmpDir::new("handoff");
        let log = dir.join("w1.jsonl");
        let mut rows = vec![
            json!({"id": 1, "type": "tool", "name": "Read", "summary": "src/ignored.rs"}).to_string(),
            json!({"id": 2, "type": "tool", "name": "Edit", "summary": "src/a.rs"}).to_string(),
            json!({"id": 3, "type": "tool", "name": "Write", "summary": "src/b.rs"}).to_string(),
            json!({"id": 4, "type": "tool", "name": "edit_file", "summary": "src/a.rs"}).to_string(),
        ];
        for i in 0..25 {
            rows.push(
                json!({"id": 10 + i, "type": "tool", "name": "Write", "summary": format!("src/f{i}.rs")}).to_string(),
            );
        }
        std::fs::write(&log, rows.join("\n") + "\n").unwrap();
        let (files, overflow) = edited_files_from_log(&log, HANDOFF_FILES_MAX);
        assert!(
            files.len() == HANDOFF_FILES_MAX
                && files[0] == "src/a.rs"
                && files[1] == "src/b.rs"
                && !files.iter().any(|f| f.contains("ignored"))
                && overflow == 7
        );
        let block = format_handoff("scout", "w1", Some(&"R".repeat(HANDOFF_SUMMARY_MAX + 50)), &files, overflow);
        assert!(
            block.starts_with("## Handoff from scout (w1)\nFinal summary:\n")
                && block.contains("...")
                && block.contains("- src/a.rs\n- src/b.rs")
                && block.contains("- (+7 more)")
        );
    }

    #[test]
    fn agy_summon_schema_uses_neon_guidance_and_drops_haiku_subagent_default() {
        let agents = BTreeMap::from([(
            "agy".into(),
            crate::workers::Agent {
                command: "/home/u/.local/bin/agy".into(),
                models: ["low", "medium", "high", "xhigh"].map(|s| format!("gemini-4-neon-{s}")).to_vec(),
                ..Default::default()
            },
        )]);
        let props = &summon_spec_with(&[], &agents, Some("acp:agy"))["inputSchema"]["properties"];
        let desc = props["model"]["description"].as_str().unwrap_or("");
        assert!(
            desc.contains("high for ML/kernel/forensics/adversarial gates")
                && desc.contains("never xhigh on visual or iterative work")
        );
        assert!(
            props["subagent_model"].get("default").is_none()
                && props["subagent_model"].get("enum").is_none()
                && props["role"]["enum"] == json!(["build", "gate"])
        );
    }

    #[test]
    fn freshness_notice_triggers_on_stale_task_switch_and_three_compactions() {
        assert_eq!(
            (freshness_notice("w", "id1", false, 250_000, 1), freshness_notice("w", "id1", true, 150_000, 0)),
            (None, None)
        );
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
        let names = |spec: &Value| {
            spec["tools"]
                .as_array()
                .unwrap()
                .iter()
                .filter_map(|t| t["name"].as_str().map(String::from))
                .collect::<Vec<_>>()
        };
        let without = names(&shikigami_spec(false));
        assert!(
            !without.contains(&"message_peer".into())
                && without.contains(&"ask".into())
                && without.contains(&"show_image".into())
        );
        let peers_only = shikigami_spec(true);
        assert!(names(&peers_only).contains(&"message_peer".into()));
        let mp = peers_only["tools"].as_array().unwrap().iter().find(|t| t["name"] == "message_peer").unwrap();
        assert_eq!(
            (&mp["inputSchema"]["required"], &mp["inputSchema"]["properties"]["rotate"]["type"]),
            (&json!(["worker", "text"]), &json!("boolean"))
        );
        let props = &summon_spec(&[], &[])["inputSchema"]["properties"];
        assert_eq!(
            (&props["can_message"]["type"], &props["max_peer_turns"]["minimum"], &props["max_peer_turns"]["maximum"]),
            (&json!("array"), &json!(1), &json!(crate::workers::HARD_MAX_PEER_TURNS))
        );
    }

    #[test]
    fn whole_window_supports_128k_untruncated_offset_and_tail() {
        let report_30k = format!("HEADER\n{}\nFOOTER", "x".repeat(30_000));
        let got = whole("w1 is done.", Some(&report_30k), "its log: w1.jsonl");
        assert!(got.contains("HEADER\n") && got.ends_with("\nFOOTER") && !got.contains("more characters left out"));
        let huge = format!("{}END_MARKER", "a".repeat(PEEK_FULL_MAX + 50));
        assert!(
            whole_window("w1", Some(&huge), "w1.jsonl", None, None)
                .contains("60 more characters left out; all of it is in w1.jsonl")
        );
        let page2 = whole_window("w1", Some(&huge), "w1.jsonl", Some(PEEK_FULL_MAX), None);
        assert!(page2.contains("END_MARKER") && !page2.contains("more characters left out"));
        let tail = whole_window("w1", Some(&huge), "w1.jsonl", None, Some(25));
        assert!(tail.contains("tail 25 of") && tail.ends_with("END_MARKER"));
        assert!(whole_window("w1", Some(&huge), "w1.jsonl", Some(PEEK_FULL_MAX + 500), None).contains("past the end"));
    }

    #[tokio::test]
    async fn restart_refuses_active_workers_unless_forced_and_saves_note() {
        let dir = TmpDir::new("restart-tool");
        seed_workers(&dir, &[("wrun", "builder", "running")]);
        let tools = make_test_tools(&dir);
        let triggered = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let t2 = triggered.clone();
        let _ = tools.pool.on_restart.set(Arc::new(move || {
            t2.fetch_add(1, Ordering::SeqCst);
        }));

        let refused = tools.clone().call("restart", &json!({"note": "check logs"})).await;
        assert!(
            refused["isError"] == true
                && refused["content"][0]["text"].as_str().unwrap().contains("Refused: 1 shikigami active")
        );
        assert_eq!((triggered.load(Ordering::SeqCst), crate::watches::take_after_restart_note(&dir)), (0, None));

        let forced = tools.clone().call("restart", &json!({"force": true, "note": "resume check"})).await;
        assert!(
            forced["isError"] == false && forced["content"][0]["text"].as_str().unwrap().contains("Restart scheduled")
        );
        assert_eq!(
            (triggered.load(Ordering::SeqCst), crate::watches::take_after_restart_note(&dir).as_deref()),
            (1, Some("resume check"))
        );

        let dup = tools.clone().call("restart", &json!({"force": true})).await;
        assert!(
            dup["isError"] == false
                && dup["content"][0]["text"].as_str().unwrap().contains("already scheduled")
                && triggered.load(Ordering::SeqCst) == 1
        );

        tools.pool.restart_pending.store(false, Ordering::SeqCst);
        tools.pool.find("wrun").unwrap().stop().await;
        assert_eq!(tools.clone().call("restart", &json!({"note": "all quiet"})).await["isError"], false);
        assert_eq!(
            (triggered.load(Ordering::SeqCst), crate::watches::take_after_restart_note(&dir).as_deref()),
            (2, Some("all quiet"))
        );
    }

    #[tokio::test]
    async fn batch_stop_and_message_handle_multiple_workers_dedup_and_validation() {
        let dir = TmpDir::new("batch-tools");
        seed_workers(&dir, &[("w1", "alpha", "running"), ("w2", "beta", "running"), ("w3", "gamma", "done")]);
        let tools = make_test_tools(&dir);
        assert_eq!(tools.clone().call("stop", &json!({})).await["isError"], true);
        let res = tools.clone().call("stop", &json!({"workers": ["alpha", "w1", "beta", "gamma", "ghost"]})).await;
        let body = res["content"][0]["text"].as_str().unwrap();
        assert!(
            res["isError"] == false
                && body.matches("alpha: stopping").count() == 1
                && body.contains("beta: stopping")
                && body.contains("gamma: not running (done)")
                && body.contains("ghost: no such shikigami")
        );
        assert_eq!(
            (tools.pool.find("w1").unwrap().state().as_str(), tools.pool.find("w2").unwrap().state().as_str()),
            ("stopped", "stopped")
        );
        assert_eq!(tools.clone().call("stop", &json!({"workers": ["nope1", "nope2"]})).await["isError"], true);

        let bad_rot =
            tools.clone().call("message", &json!({"workers": ["alpha", "beta"], "text": "go", "rotate": true})).await;
        assert!(
            bad_rot["isError"] == true
                && bad_rot["content"][0]["text"].as_str().unwrap().contains("does not support task_id or rotate")
        );
        assert_eq!(
            tools.clone().call("message", &json!({"workers": ["alpha", "beta"], "text": "go", "task_id": "#1"})).await
                ["isError"],
            true
        );
        let miss = tools.clone().call("message", &json!({"workers": ["ghost1", "ghost2"], "text": "ping"})).await;
        let mb = miss["content"][0]["text"].as_str().unwrap();
        assert!(
            miss["isError"] == true
                && mb.contains("ghost1: no such shikigami")
                && mb.contains("ghost2: no such shikigami")
        );
    }
}
