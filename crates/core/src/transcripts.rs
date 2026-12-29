//! Session transcript reader and incremental brief cache.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{LazyLock, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use regex::Regex;
use serde_json::{Value, json};

use crate::paths::{expand, home};
use crate::util::{chars, now, read_from};

const TAIL: u64 = 512 << 10;
const CONTEXT: f64 = 1_000_000.0;
const LOOKBACK: u64 = 1 << 20;
const UNLOGGED: f64 = 30.0;
const BRIEFS_IDLE: Duration = Duration::from_secs(120);
pub const COMMAND_CHARS: usize = 8000;

static PATHS: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?:~|\$HOME|/home/[a-z_][\w-]*)/[\w.@+-]+(?:/[\w.@+-]+)*").unwrap());
static BRIEFS: LazyLock<Mutex<HashMap<PathBuf, BriefState>>> = LazyLock::new(Default::default);

pub fn project_of(path: &str) -> Option<String> {
    let path = expand(path);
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
    Some(top.strip_suffix("-scratch").or_else(|| top.strip_suffix("-wt")).unwrap_or(top).into())
}

fn votes(inp: &Value) -> Vec<String> {
    let mut paths: Vec<&str> = ["file_path", "notebook_path", "path"].iter().filter_map(|k| inp[k].as_str()).collect();
    if let Some(cmd) = inp["command"].as_str() {
        paths.extend(PATHS.find_iter(cmd).map(|m| m.as_str()));
    }
    paths.into_iter().filter_map(project_of).collect()
}

fn interesting_line(line: &[u8], want_api: bool) -> bool {
    memchr::memmem::find(line, b"\"user\"").is_some()
        || memchr::memmem::find(line, b"\"assistant\"").is_some()
        || memchr::memmem::find(line, b"\"queued_command\"").is_some()
        || (want_api && memchr::memmem::find(line, b"\"api-request").is_some())
}

fn parse_lines(data: &[u8], start: u64, want_api: bool) -> (Vec<(u64, Value)>, u64) {
    let end = memchr::memrchr(b'\n', data).map_or(0, |i| i + 1);
    let (mut out, mut at) = (vec![], start);
    for (i, line) in data[..end].split(|&b| b == b'\n').enumerate() {
        let here = at;
        at += line.len() as u64 + 1;
        if (i == 0 && start > 0 && !data.starts_with(b"{")) || line.is_empty() || !interesting_line(line, want_api) {
            continue;
        }
        if let Ok(r) = serde_json::from_slice::<Value>(line) {
            out.push((here, r));
        }
    }
    (out, start + end as u64)
}

fn kept(r: &Value) -> bool {
    (matches!(r["type"].as_str(), Some("user" | "assistant")) || r["attachment"]["type"] == "queued_command")
        && r["isSidechain"] != true
        && r["isCompactSummary"] != true
}

pub(crate) fn rows_from(path: &Path, start: u64) -> (Vec<Value>, u64) {
    let Ok(data) = read_from(path, start) else { return (vec![], start) };
    let (lines, end) = parse_lines(&data, start, false);
    (lines.into_iter().map(|(_, r)| r).filter(kept).collect(), end)
}

pub(crate) fn rows_since(path: &Path, start: u64, now: f64) -> (Vec<Value>, u64) {
    let Ok(inc) = read_from(path, start) else { return (vec![], start) };
    if !inc.is_empty() && memchr::memmem::find(&inc, b"\"api-request\"").is_none() {
        let (lines, end) = parse_lines(&inc, start, false);
        let rows: Vec<Value> = lines.into_iter().map(|(_, r)| r).filter(kept).collect();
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
    let mut out = vec![];
    for req in lines[last..].iter().filter(|r| r["type"] == "api-request" && r["querySource"] == "repl_main_thread") {
        if req["keep"].as_i64().unwrap_or(0) == 0 || now - time_of(req) < UNLOGGED {
            continue;
        }
        for hash in req["tail"].as_array().into_iter().flatten().filter_map(Value::as_str) {
            let Some(msg) = blobs.get(hash) else { continue };
            let (role, content) = (msg["role"].as_str().unwrap_or(""), &msg["content"]);
            let ids: Vec<&str> = content
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|b| b["id"].as_str().or(b["tool_use_id"].as_str()))
                .collect();
            if !matches!(role, "user" | "assistant") || ids.iter().any(|i| seen.contains(*i)) {
                continue;
            }
            let text = text_of(content);
            let t = text.trim_start();
            if role == "user"
                && ids.is_empty()
                && (t.is_empty() || (t.starts_with('<') && !t.starts_with("<task-notification>")))
            {
                continue;
            }
            out.push(json!({"type": role, "message": msg, "uuid": format!("blob-{}", chars(hash, 16)), "timestamp": req["timestamp"], "unlogged": true}));
        }
    }
    out
}

pub(crate) fn time_of(row: &Value) -> f64 {
    let s = row["timestamp"].as_str().unwrap_or("");
    chrono::NaiveDateTime::parse_from_str(s.get(..19).unwrap_or(""), "%Y-%m-%dT%H:%M:%S")
        .map_or(0.0, |t| t.and_utc().timestamp() as f64)
}

pub(crate) fn prompt_text(row: &Value, results: bool) -> Option<String> {
    let text = text_of(&row["message"]["content"]).trim().to_string();
    (!text.is_empty()
        && !results
        && row["isMeta"] != true
        && !text.starts_with("<command-")
        && !text.starts_with("<local-command"))
    .then_some(text)
}

pub(crate) fn tool_results(content: &Value) -> Vec<&Value> {
    content.as_array().into_iter().flatten().filter(|b| b["type"] == "tool_result").collect()
}

pub(crate) fn input_of(block: &Value) -> Value {
    if block["input"].is_object() { block["input"].clone() } else { json!({}) }
}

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
    mtime: SystemTime,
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
            if let Some(u) = msg["usage"].as_object().filter(|u| !u.is_empty() && msg["model"] != "<synthetic>") {
                self.used_tokens =
                    ["input_tokens", "cache_read_input_tokens", "cache_creation_input_tokens", "output_tokens"]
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
                    self.last =
                        t.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or("").chars().take(200).collect();
                } else if b["type"] == "tool_use" {
                    let inp = input_of(b);
                    self.votes.extend(votes(&inp));
                    if self.votes.len() > 240 {
                        let drop_n = self.votes.len() - 60;
                        self.votes.drain(..drop_n);
                    }
                    let (id, name) =
                        (b["id"].as_str().unwrap_or("").to_string(), b["name"].as_str().unwrap_or("").to_string());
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
        let tail = &self.votes[self.votes.len().saturating_sub(60)..];
        let mut counts: HashMap<&String, usize> = HashMap::new();
        for i in tail {
            *counts.entry(i).or_default() += 1;
        }
        let mut out = json!({
            "project": tail.iter().max_by_key(|i| counts[i]),
            "line": self.last.trim_start_matches(['#', '*', ' ']),
            "context": (self.used_tokens > 0).then(|| (100.0 * self.used_tokens as f64 / CONTEXT).round()),
            "tokens": self.used_tokens, "model": self.model, "effort": self.effort, "ask": null, "doing": null,
        });
        for (id, t, name, tool) in &self.pending {
            match tool {
                PendingTool::Ask(q) => {
                    let mut ask = q.clone();
                    (ask["tool_id"], ask["since"]) = (json!(id), json!(t));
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

pub fn evict_idle() {
    let mut cache = BRIEFS.lock().unwrap();
    cache.retain(|_, s| s.used.elapsed() < BRIEFS_IDLE);
    cache.shrink_to_fit();
}

pub fn brief(path: &Path) -> std::io::Result<Value> {
    let meta = std::fs::metadata(path)?;
    let (mtime, len) = (meta.modified()?, meta.len());
    let changed = mtime.duration_since(UNIX_EPOCH).map_or(0.0, |d| d.as_secs_f64());
    let prev = {
        let mut cache = BRIEFS.lock().unwrap();
        if let Some(s) = cache.get_mut(path) {
            s.used = Instant::now();
            if s.mtime == mtime && s.len == len && (s.at >= changed + UNLOGGED || now() < changed + UNLOGGED) {
                return Ok(s.out.clone());
            }
            (len > s.len && len.saturating_sub(s.end) < TAIL).then(|| s.clone())
        } else {
            None
        }
    };
    let (mut state, start) = match prev {
        Some(s) => {
            let start = s.end;
            (s, start)
        }
        None => (
            BriefState {
                mtime,
                len,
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
            },
            len.saturating_sub(TAIL),
        ),
    };
    let (rows, end) = rows_since(path, start, now());
    state.apply(rows);
    (state.mtime, state.len, state.end, state.at, state.used) = (mtime, len, end, now(), Instant::now());
    state.out = state.build();
    let out = state.out.clone();
    let mut cache = BRIEFS.lock().unwrap();
    if cache.len() >= 64 {
        cache.clear();
    }
    cache.insert(path.to_path_buf(), state);
    Ok(out)
}
