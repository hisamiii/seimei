//! Session transcripts, read for the lists: a brief of one (project, last line, context, the call or question open right now).

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{LazyLock, Mutex};
use std::time::{Duration, Instant};

use regex::Regex;
use serde_json::{Value, json};

use crate::paths::home;
use crate::util::{chars, now, read_from};

/// What a brief reads from the end of a transcript.
const TAIL: u64 = 512 << 10;
/// The context window the ring of a user's session fills toward.
const CONTEXT: f64 = 1_000_000.0;
static PATHS: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?:~|\$HOME|/home/[a-z_][\w-]*)/[\w.@+-]+(?:/[\w.@+-]+)*").unwrap());

/// The project a path belongs to: its folder under ~/Development/Projects, ~/Development/Scratch or ~/.config, else its top folder under home.
pub fn project_of(path: &str) -> Option<String> {
    let path = crate::paths::expand(path);
    let rest = path.strip_prefix(&format!("{}/", home().display()))?;
    let parts: Vec<&str> = rest.split('/').collect();
    if parts.len() < 2 {
        return None;
    }
    let top = match parts.as_slice() {
        ["Development", "Projects" | "Scratch", p, ..] => p,
        [".config", p, ..] => p,
        [p, ..] if p.starts_with('.') => return None,
        [p, ..] => p,
        [] => return None,
    };
    Some(top.strip_suffix("-scratch").or_else(|| top.strip_suffix("-wt")).unwrap_or(top).to_string())
}

fn votes(inp: &Value) -> Vec<String> {
    let mut paths: Vec<&str> = ["file_path", "notebook_path", "path"].iter().filter_map(|k| inp[k].as_str()).collect();
    if let Some(cmd) = inp["command"].as_str() {
        paths.extend(PATHS.find_iter(cmd).map(|m| m.as_str()));
    }
    paths.into_iter().filter_map(project_of).collect()
}

/// Whole transcript rows (user, assistant and prompts queued while the agent worked; no sidechains or compaction summaries) from byte start on (a start mid-line skips to the next line), and where they end.
pub(crate) fn rows_from(path: &Path, start: u64) -> (Vec<Value>, u64) {
    let (lines, end) = lines_from(path, start);
    (lines.into_iter().map(|(_, r)| r).filter(kept).collect(), end)
}

/// Fast raw-byte check for rows that `kept()` or `unlogged()` can ever use.
fn interesting_line(line: &[u8], want_api: bool) -> bool {
    if memchr::memmem::find(line, b"\"user\"").is_some()
        || memchr::memmem::find(line, b"\"assistant\"").is_some()
        || memchr::memmem::find(line, b"\"queued_command\"").is_some()
    {
        return true;
    }
    want_api && memchr::memmem::find(line, b"\"api-request").is_some()
}

/// Every parsed line from `data` starting at `start`, with its byte offset, and where complete lines end.
fn parse_lines(data: &[u8], start: u64, want_api: bool) -> (Vec<(u64, Value)>, u64) {
    let end = memchr::memrchr(b'\n', data).map_or(0, |i| i + 1);
    let mut out = vec![];
    let mut at = start;
    for (i, line) in data[..end].split(|&b| b == b'\n').enumerate() {
        let here = at;
        at += line.len() as u64 + 1;
        // A start mid-line: the rest of that line is no row.
        if i == 0 && start > 0 && !data.starts_with(b"{") {
            continue;
        }
        if line.is_empty() || !interesting_line(line, want_api) {
            continue;
        }
        if let Ok(r) = serde_json::from_slice::<Value>(line) {
            out.push((here, r));
        }
    }
    (out, start + end as u64)
}

/// Every parsed line from byte start on, with its offset, and where they end.
fn lines_from(path: &Path, start: u64) -> (Vec<(u64, Value)>, u64) {
    let Ok(data) = read_from(path, start) else { return (vec![], start) };
    parse_lines(&data, start, false)
}

fn kept(r: &Value) -> bool {
    (matches!(r["type"].as_str(), Some("user" | "assistant")) || r["attachment"]["type"] == "queued_command")
        && r["isSidechain"] != true
        && r["isCompactSummary"] != true
}

/// How far before a read the API requests' messages are looked up: the harness writes them just before the request.
const LOOKBACK: u64 = 1 << 20;
/// A request with no rows after it is taken as the only record of its messages once this old.
/// The harness writes a request's rows within seconds after it, sometimes after the next request too.
const UNLOGGED: f64 = 30.0;

/// rows_from, plus the turns the harness logged only in its API requests.
/// The harness also keeps each main-thread request in the transcript: an `api-request` row naming the messages it added (`tail`, the hashes of `api-request-blob` rows).
/// After some compactions it writes no more user and assistant rows, and those requests are all that tells the session went on.
/// Their messages come back as rows with stable ids ("blob-<hash>"), so a page that already holds one skips it; requests before start are looked at too.
pub(crate) fn rows_since(path: &Path, start: u64, now: f64) -> (Vec<Value>, u64) {
    let Ok(inc) = read_from(path, start) else { return (vec![], start) };
    let has_api_inc = memchr::memmem::find(&inc, b"\"api-request\"").is_some();
    if !inc.is_empty() && !has_api_inc {
        let (lines, end) = parse_lines(&inc, start, false);
        let rows: Vec<Value> = lines.into_iter().map(|(_, r)| r).filter(kept).collect();
        // Normal active turns write user/assistant rows directly, so skip the 1 MiB lookback read.
        if !rows.is_empty() {
            return (rows, end);
        }
    }
    let back = start.saturating_sub(LOOKBACK);
    let data = if back == start { inc } else { read_from(path, back).unwrap_or(inc) };
    let want_api = memchr::memmem::find(&data, b"\"api-request\"").is_some();
    let (lines, end) = parse_lines(&data, back, want_api);
    let extra = if want_api { unlogged(lines.iter().map(|(_, r)| r), now) } else { vec![] };
    let mut rows: Vec<Value> = lines.into_iter().filter(|(at, r)| *at >= start && kept(r)).map(|(_, r)| r).collect();
    rows.extend(extra);
    (rows, end)
}

/// The messages of main-thread requests after the last user or assistant row, as rows.
fn unlogged<'a>(lines: impl Iterator<Item = &'a Value>, now: f64) -> Vec<Value> {
    let lines: Vec<&Value> = lines.collect();
    let last = lines.iter().rposition(|r| kept(r)).map_or(0, |i| i + 1);
    let blobs: HashMap<&str, &Value> = lines
        .iter()
        .filter(|r| r["type"] == "api-request-blob")
        .filter_map(|r| Some((r["hash"].as_str()?, &r["message"])))
        .collect();
    let mut seen: HashSet<String> = HashSet::new();
    for r in lines.iter().filter(|r| kept(r)) {
        for b in r["message"]["content"].as_array().into_iter().flatten() {
            seen.extend(b["id"].as_str().or(b["tool_use_id"].as_str()).map(String::from));
        }
    }
    let requests: Vec<&Value> = lines[last..]
        .iter()
        .filter(|r| r["type"] == "api-request" && r["querySource"] == "repl_main_thread")
        .copied()
        .collect();
    let mut out = vec![];
    for req in requests {
        // keep 0 starts a fresh context (a compaction's): its messages are the old ones, restated.
        if req["keep"].as_i64().unwrap_or(0) == 0 || now - time_of(req) < UNLOGGED {
            continue;
        }
        for hash in req["tail"].as_array().into_iter().flatten().filter_map(|h| h.as_str()) {
            let Some(msg) = blobs.get(hash) else { continue };
            let role = msg["role"].as_str().unwrap_or("");
            let content = &msg["content"];
            let ids: Vec<&str> = (content.as_array().into_iter().flatten())
                .filter_map(|b| b["id"].as_str().or(b["tool_use_id"].as_str()))
                .collect();
            if !matches!(role, "user" | "assistant") || ids.iter().any(|i| seen.contains(*i)) {
                continue;
            }
            // A user message of its own, not a tool's result: the harness's reminders and notes ride along as tags.
            let text = text_of(content);
            let tagged = text.trim_start().starts_with('<') && !text.trim_start().starts_with("<task-notification>");
            if role == "user" && ids.is_empty() && (text.trim().is_empty() || tagged) {
                continue;
            }
            out.push(json!({"type": role, "message": msg, "uuid": format!("blob-{}", chars(hash, 16)),
                "timestamp": req["timestamp"], "unlogged": true}));
        }
    }
    out
}

pub(crate) fn time_of(row: &Value) -> f64 {
    let s = row["timestamp"].as_str().unwrap_or("");
    chrono::NaiveDateTime::parse_from_str(s.get(..19).unwrap_or(""), "%Y-%m-%dT%H:%M:%S")
        .map_or(0.0, |t| t.and_utc().timestamp() as f64)
}

/// A typed prompt, not a tool result, a meta row or a slash command's echo.
pub(crate) fn prompt_text(row: &Value, results: bool) -> Option<String> {
    let text = text_of(&row["message"]["content"]).trim().to_string();
    let typed = !text.is_empty() && !results && row["isMeta"] != true;
    (typed && !text.starts_with("<command-") && !text.starts_with("<local-command")).then_some(text)
}

pub(crate) fn tool_results(content: &Value) -> Vec<&Value> {
    content.as_array().into_iter().flatten().filter(|b| b["type"] == "tool_result").collect()
}

/// A tool_use block's input; {} when it has none.
pub(crate) fn input_of(block: &Value) -> Value {
    if block["input"].is_object() { block["input"].clone() } else { json!({}) }
}

/// The text blocks of a message's content.
pub fn text_of(content: &Value) -> String {
    match content {
        Value::String(s) => s.clone(),
        Value::Array(blocks) => blocks
            .iter()
            .filter(|b| b["type"] == "text")
            .map(|b| b["text"].as_str().unwrap_or(""))
            .collect::<Vec<_>>()
            .join("\n"),
        _ => String::new(),
    }
}

/// What a tool call's full command shows at most.
pub const COMMAND_CHARS: usize = 8000;

/// One line saying what a tool call does.
pub(crate) fn summary(inp: &Value) -> String {
    let first = |s: &str| s.trim().lines().next().unwrap_or("").chars().take(200).collect::<String>();
    if let Some(q) = inp["questions"][0]["question"].as_str().filter(|q| !q.is_empty()) {
        return first(q);
    }
    for k in ["command", "file_path", "pattern", "url", "query", "description", "prompt"] {
        if let Some(v) = inp[k].as_str().filter(|v| !v.trim().is_empty()) {
            return first(v);
        }
    }
    chars(&inp.to_string(), 200)
}

/// Full shell command from a tool input when it differs from the one-line summary, capped at COMMAND_CHARS.
pub fn full_command(inp: &Value, summary: &str) -> Option<String> {
    let raw = ["command", "CommandLine", "cmd"]
        .iter()
        .find_map(|k| inp[k].as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())?;
    let trimmed = if raw.chars().count() <= COMMAND_CHARS {
        raw.to_string()
    } else {
        format!("{}\n[...]", chars(raw, COMMAND_CHARS - 6))
    };
    (trimmed != summary).then_some(trimmed)
}

pub(crate) fn question(inp: &Value) -> Value {
    let qs: Vec<&Value> = inp["questions"].as_array().into_iter().flatten().filter(|q| q.is_object()).collect();
    json!({"questions": qs, "answerable": qs.len() == 1 && qs[0]["multiSelect"] != true})
}

#[derive(Clone)]
enum PendingTool {
    Ask(Value),
    Call(String),
}

#[derive(Clone)]
struct BriefState {
    mtime: std::time::SystemTime,
    len: u64,
    end: u64,
    at: f64,
    used: Instant,
    votes: Vec<String>,
    last: String,
    used_tokens: u64,
    model: Value,
    effort: Value,
    pending: Vec<(String, f64, String, PendingTool)>,
    seen_blobs: HashSet<String>,
    out: Value,
}

impl BriefState {
    fn apply(&mut self, rows: Vec<Value>) {
        for row in rows {
            if let Some(uuid) = row["uuid"].as_str().filter(|u| u.starts_with("blob-"))
                && !self.seen_blobs.insert(uuid.to_string())
            {
                continue;
            }
            if !row["effort"].is_null() && row["effort"] != "" {
                self.effort = row["effort"].clone();
            }
            let content = &row["message"]["content"];
            if row["type"] == "user" {
                let results = tool_results(content);
                for b in &results {
                    self.pending.retain(|p| b["tool_use_id"] != p.0.as_str());
                }
                if prompt_text(&row, !results.is_empty()).is_some() {
                    self.pending.clear();
                }
                continue;
            }
            let msg = &row["message"];
            // The agent CLI's own notes (an API error, an interrupt) carry the model "<synthetic>" and no real usage.
            let synthetic = msg["model"] == "<synthetic>";
            if let Some(u) = msg["usage"].as_object().filter(|u| !u.is_empty() && !synthetic) {
                self.used_tokens = ["input_tokens", "cache_read_input_tokens", "cache_creation_input_tokens", "output_tokens"]
                    .iter()
                    .map(|k| u.get(*k).and_then(Value::as_u64).unwrap_or(0))
                    .sum();
                if let Some(m) = msg.get("model") {
                    self.model = m.clone();
                }
            }
            for b in content.as_array().into_iter().flatten() {
                if b["type"] == "text"
                    && let Some(t) = b["text"].as_str().filter(|t| !t.trim().is_empty())
                {
                    self.last = t
                        .lines()
                        .map(str::trim)
                        .find(|l| !l.is_empty())
                        .unwrap_or("")
                        .chars()
                        .take(200)
                        .collect();
                } else if b["type"] == "tool_use" {
                    let inp = input_of(b);
                    self.votes.extend(votes(&inp));
                    if self.votes.len() > 240 {
                        let drop_n = self.votes.len() - 60;
                        self.votes.drain(..drop_n);
                    }
                    let id = b["id"].as_str().unwrap_or("").to_string();
                    let name = b["name"].as_str().unwrap_or("").to_string();
                    let tool = if name == "AskUserQuestion" {
                        PendingTool::Ask(question(&inp))
                    } else {
                        PendingTool::Call(summary(&inp))
                    };
                    self.pending.retain(|p| p.0 != id);
                    self.pending.push((id, time_of(&row), name, tool));
                }
            }
        }
    }

    fn build(&self) -> Value {
        let mut out = json!({
            "project": most_common(&self.votes[self.votes.len().saturating_sub(60)..]),
            "line": self.last.trim_start_matches(['#', '*', ' ']),
            "context": (self.used_tokens > 0).then(|| (100.0 * self.used_tokens as f64 / CONTEXT).round()),
            "tokens": self.used_tokens, "model": self.model, "effort": self.effort, "ask": null, "doing": null,
        });
        for (id, t, name, tool) in &self.pending {
            match tool {
                PendingTool::Ask(q) => {
                    let mut ask = q.clone();
                    ask["tool_id"] = json!(id);
                    ask["since"] = json!(t);
                    out["ask"] = ask;
                }
                PendingTool::Call(what) if out["doing"].is_null() => {
                    out["doing"] = json!({"tool_id": id, "since": t, "tool": name, "what": what});
                }
                _ => {}
            }
        }
        out
    }
}

/// By path: incremental transcript brief state, cached by mtime and byte length.
type Briefs = HashMap<PathBuf, BriefState>;
static BRIEFS: LazyLock<Mutex<Briefs>> = LazyLock::new(Default::default);
const BRIEFS_IDLE: Duration = Duration::from_secs(120);

/// Drop idle cached transcript briefs so inactive sessions return heap memory.
pub fn evict_idle() {
    let mut cache = BRIEFS.lock().unwrap();
    cache.retain(|_, s| s.used.elapsed() < BRIEFS_IDLE);
    cache.shrink_to_fit();
}

/// What the lists show for a session: project, the open call or question, last line, context; cached by mtime.
pub fn brief(path: &Path) -> std::io::Result<Value> {
    let meta = std::fs::metadata(path)?;
    let mtime = meta.modified()?;
    let len = meta.len();
    let changed = mtime.duration_since(std::time::UNIX_EPOCH).map_or(0.0, |d| d.as_secs_f64());
    let prev = {
        let mut cache = BRIEFS.lock().unwrap();
        if let Some(s) = cache.get_mut(path) {
            s.used = Instant::now();
            // A brief made before the last requests were old enough to count (see rows_since) is made again once.
            if s.mtime == mtime && s.len == len && (s.at >= changed + UNLOGGED || now() < changed + UNLOGGED) {
                return Ok(s.out.clone());
            }
            (len > s.len && len.saturating_sub(s.end) < TAIL).then(|| s.clone())
        } else {
            None
        }
    };
    let mut state = if let Some(mut s) = prev {
        let (rows, end) = rows_since(path, s.end, now());
        s.apply(rows);
        s.mtime = mtime;
        s.len = len;
        s.end = end;
        s.at = now();
        s.used = Instant::now();
        s.out = s.build();
        s
    } else {
        let mut s = BriefState {
            mtime,
            len,
            end: 0,
            at: now(),
            used: Instant::now(),
            votes: vec![],
            last: String::new(),
            used_tokens: 0,
            model: Value::from(""),
            effort: Value::Null,
            pending: vec![],
            seen_blobs: HashSet::new(),
            out: Value::Null,
        };
        let (rows, end) = rows_since(path, len.saturating_sub(TAIL), now());
        s.end = end;
        s.apply(rows);
        s.out = s.build();
        s
    };
    let out = state.out.clone();
    state.at = now();
    state.used = Instant::now();
    let mut cache = BRIEFS.lock().unwrap();
    if cache.len() >= 64 {
        cache.clear();
    }
    cache.insert(path.to_path_buf(), state);
    Ok(out)
}

/// The most frequent item; on a tie, the latest of them.
fn most_common(items: &[String]) -> Option<&String> {
    let mut counts: HashMap<&String, usize> = HashMap::new();
    for i in items {
        *counts.entry(i).or_default() += 1;
    }
    items.iter().max_by_key(|i| counts[i])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn projects() {
        let h = home().display().to_string();
        assert_eq!(project_of(&format!("{h}/src/seimei/x.rs")).as_deref(), Some("src"));
        assert_eq!(project_of("~/yah-scratch/t/a").as_deref(), Some("yah"));
        assert_eq!(project_of(&format!("{h}/Development/Projects/seimei/x.rs")).as_deref(), Some("seimei"));
        assert_eq!(project_of("~/Development/Scratch/hrxab/a").as_deref(), Some("hrxab"));
        assert_eq!(project_of("~/Development/x").as_deref(), Some("Development"));
        assert_eq!(project_of(&format!("{h}/.local/x")), None);
        assert_eq!(project_of("/tmp/x/y"), None);
        let v = |s: &str| s.to_string();
        assert_eq!(most_common(&[v("a"), v("b"), v("b"), v("a")]).map(String::as_str), Some("a"));
    }

    /// After some compactions the harness logs a session's turns only in its API requests: they come back as rows.
    #[test]
    fn turns_logged_only_in_api_requests_come_back() {
        let dir = std::env::temp_dir().join(format!("seimei-unlogged-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("t.jsonl");
        let t0 = 1_800_000_000.0;
        let at = |s: f64| {
            chrono::DateTime::from_timestamp(s as i64, 0).unwrap().format("%Y-%m-%dT%H:%M:%S.000Z").to_string()
        };
        let call = |id: &str, text: &str| {
            json!({"role": "assistant", "content": [{"type": "text", "text": text},
            {"type": "tool_use", "id": id, "name": "Bash", "input": {"command": "ls"}}]})
        };
        let result = |id: &str| json!({"role": "user", "content": [{"type": "tool_result", "tool_use_id": id, "content": "ok"}]});
        let blob = |h: &str, m: Value| json!({"type": "api-request-blob", "hash": h, "message": m});
        let req = |keep: i64, tail: &[&str], s: f64| json!({"type": "api-request", "querySource": "repl_main_thread", "keep": keep, "tail": tail, "timestamp": at(s)});
        let row =
            |m: Value, s: f64| json!({"type": m["role"], "message": m, "uuid": format!("u{s}"), "timestamp": at(s)});
        let lines = [
            // As it should be: a request, then the rows of what it carried.
            blob("h1", call("t1", "first")),
            req(3, &["h1"], t0),
            row(call("t1", "first"), t0 + 1.0),
            row(result("t1"), t0 + 2.0),
            // A compaction: the next context restates the old messages (keep 0), and no rows follow any more.
            json!({"type": "system", "subtype": "compact_boundary", "timestamp": at(t0 + 3.0)}),
            blob(
                "h2",
                json!({"role": "user", "content": [{"type": "text", "text": "This session is being continued"}]}),
            ),
            req(0, &["h2", "h1"], t0 + 4.0),
            blob("h3", call("t2", "second")),
            blob("h4", result("t2")),
            blob("h5", json!({"role": "system", "content": [{"type": "text", "text": "# Environment update"}]})),
            blob(
                "h6",
                json!({"role": "user", "content": [{"type": "text", "text": "<system-reminder>x</system-reminder>"}]}),
            ),
            req(5, &["h3", "h4", "h5", "h6"], t0 + 10.0),
            blob("h7", call("t3", "third")),
            req(9, &["h7"], t0 + 40.0),
        ];
        let text: String = lines.iter().map(|l| l.to_string() + "\n").collect();
        std::fs::write(&path, &text).unwrap();
        let ids =
            |rows: &[Value]| rows.iter().map(|r| r["uuid"].as_str().unwrap_or("").to_string()).collect::<Vec<_>>();
        // The request 30 s old counts, the one still fresh (its rows may yet come) not yet.
        let (rows, end) = rows_since(&path, 0, t0 + 45.0);
        assert_eq!(ids(&rows), ["u1800000001", "u1800000002", "blob-h3", "blob-h4"]);
        assert_eq!(end, text.len() as u64);
        assert_eq!((rows[2]["type"].as_str(), time_of(&rows[2])), (Some("assistant"), t0 + 10.0));
        assert_eq!(ids(&rows_since(&path, 0, t0 + 80.0).0)[4..], ["blob-h7"]);
        // A read from where the last one ended still looks back for them: a page holding them skips the same ids.
        assert_eq!(ids(&rows_since(&path, end, t0 + 80.0).0), ["blob-h3", "blob-h4", "blob-h7"]);
        // rows_from, which the dispatcher's lines read, stays with the rows themselves.
        assert_eq!(rows_from(&path, 0).0.len(), 2);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A transcript that ends on a synthetic message keeps the last real model and its usage.
    #[test]
    fn synthetic_messages_keep_the_model() {
        let dir = std::env::temp_dir().join(format!("seimei-brief-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("t.jsonl");
        let row = |model: &str, tokens: u64, text: &str| {
            json!({"type": "assistant", "message": {"model": model, "usage": {"input_tokens": tokens, "output_tokens": 0},
                "content": [{"type": "text", "text": text}]}})
        };
        let rows = [row("claude-opus-4-1", 5000, "done"), row("<synthetic>", 0, "API Error: overloaded")];
        std::fs::write(&path, rows.iter().map(|r| r.to_string() + "\n").collect::<String>()).unwrap();
        let b = brief(&path).unwrap();
        assert_eq!((b["model"].as_str(), b["tokens"].as_u64()), (Some("claude-opus-4-1"), Some(5000)));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn full_command_extracts_multiline_truncated_and_caps_at_8k() {
        // Short single-line command matches summary: omitted.
        let short = json!({"command": "git status"});
        assert_eq!(full_command(&short, &summary(&short)), None);

        // Leading/trailing whitespace still matches the trimmed summary: omitted.
        let padded = json!({"command": "  ls -la  "});
        assert_eq!(full_command(&padded, &summary(&padded)), None);

        // Multi-line command differs from the one-line summary: included whole.
        let multi = json!({"command": "cd /tmp\nls -la\necho done"});
        assert_eq!(summary(&multi), "cd /tmp");
        assert_eq!(full_command(&multi, &summary(&multi)).as_deref(), Some("cd /tmp\nls -la\necho done"));

        // Long single-line command exceeds the 200-char summary: included whole.
        let long = "echo ".to_string() + &"a".repeat(250);
        let long_in = json!({"command": long});
        let long_sum = summary(&long_in);
        assert_eq!(long_sum.chars().count(), 200);
        assert_eq!(full_command(&long_in, &long_sum).as_deref(), Some(long.as_str()));

        // PascalCase CommandLine and cmd keys work when different from summary.
        let pascal = json!({"CommandLine": "echo a\necho b"});
        assert_eq!(full_command(&pascal, "echo a").as_deref(), Some("echo a\necho b"));
        let alt = json!({"cmd": "make all"});
        assert_eq!(full_command(&alt, "Build").as_deref(), Some("make all"));

        // Commands above COMMAND_CHARS are capped to exactly COMMAND_CHARS with a trailing marker.
        let huge = "x".repeat(COMMAND_CHARS + 500);
        let huge_in = json!({"command": huge});
        let capped = full_command(&huge_in, &summary(&huge_in)).unwrap();
        assert_eq!(capped.chars().count(), COMMAND_CHARS);
        assert!(capped.ends_with("\n[...]"));

        // Non-command and blank inputs return None.
        assert_eq!(full_command(&json!({"file_path": "/tmp/a.rs"}), "/tmp/a.rs"), None);
        assert_eq!(full_command(&json!({"command": "   \n  "}), ""), None);
    }

    #[test]
    fn brief_state_skips_duplicate_blob_rows() {
        let mut s = BriefState {
            mtime: std::time::UNIX_EPOCH,
            len: 0,
            end: 0,
            at: 0.0,
            used: Instant::now(),
            votes: vec![],
            last: String::new(),
            used_tokens: 0,
            model: Value::from(""),
            effort: Value::Null,
            pending: vec![],
            seen_blobs: HashSet::new(),
            out: Value::Null,
        };
        let blob_row = json!({
            "type": "assistant",
            "uuid": "blob-abc",
            "message": {
                "content": [{
                    "type": "tool_use",
                    "id": "t1",
                    "name": "Read",
                    "input": {"file_path": "~/Development/Projects/seimei/a.rs"}
                }]
            }
        });
        s.apply(vec![blob_row.clone()]);
        s.apply(vec![blob_row]);
        assert_eq!(s.votes.len(), 1);
        assert_eq!(s.pending.len(), 1);
    }
}
