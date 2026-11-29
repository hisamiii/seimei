//! The user's sessions in Antigravity CLI (`agy`): found by the presence locks its processes hold, read from its transcript on disk.
//! seimei never writes there: a message goes into the session's terminal window instead.

use std::collections::{BTreeMap, HashMap, VecDeque};
use std::io::{BufRead, BufReader, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use serde_json::{Map, Value, json};

use crate::cost::Spend;
use crate::sessions::{self, Live, Own, Pending};
use crate::transcripts::{self, summary};
use crate::util::{as_text, chars, mtime, now};
use crate::workers::Agent;

/// The kind its rows carry in the session list.
pub const KIND: &str = "agy";
/// The name the Usage tab shows for its quota and tokens.
pub const TITLE: &str = "Antigravity";
/// Antigravity's question tool: an open call is a question waiting for the user.
const ASK: &str = "ask_question";
/// A tool result on the page, at most.
const RESULT: usize = 16000;
/// Maximum characters kept per user prompt, thought, and assistant reply on the page.
const USER_CHARS: usize = 16000;
const THOUGHT_CHARS: usize = 30000;
const ASSISTANT_CHARS: usize = 40000;
/// Tail read from a transcript for list rows, peeks and pages.
const TAIL: u64 = 16 << 20;
/// Subcommands of `agy` that are not interactive TUI sessions.
const SUBCOMMANDS: [&str; 14] = [
    "acp",
    "agent",
    "agents",
    "changelog",
    "conversations",
    "help",
    "install",
    "mcp",
    "mic-serve",
    "models",
    "plugin",
    "plugins",
    "remote-control",
    "update",
];

/// A session a running `agy` TUI process holds open.
pub struct Held {
    pub pid: i64,
    /// Antigravity's app data dir (default `~/.gemini/antigravity-cli`).
    pub root: PathBuf,
    pub sid: String,
}

/// An interactive `agy` command line: the `agy` binary without a non-interactive subcommand like `acp`.
fn is_agy(args: &[String]) -> bool {
    let first = args.first().and_then(|a| Path::new(a.trim()).file_name()).and_then(|n| n.to_str()).unwrap_or("");
    if first != "agy" {
        return false;
    }
    !args.get(1).is_some_and(|a| SUBCOMMANDS.contains(&a.as_str()))
}

/// The app data dir and conversation id of an open file, when it is a presence lock: `<root>/presence/<id>.lock`.
fn presence_session(path: &Path) -> Option<(PathBuf, String)> {
    let sid = path.file_name()?.to_str()?.strip_suffix(".lock")?;
    let presence = path.parent()?;
    if presence.file_name()? != "presence"
        || sid.is_empty()
        || !sid.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
    {
        return None;
    }
    Some((presence.parent()?.to_path_buf(), sid.to_string()))
}

/// Every interactive session a running `agy` process holds the presence lock of.
pub fn held() -> Vec<Held> {
    let Ok(dir) = std::fs::read_dir("/proc") else { return vec![] };
    let mut out = vec![];
    for pid in dir.flatten().filter_map(|e| e.file_name().to_str()?.parse::<i64>().ok()) {
        let Ok(raw) = std::fs::read(format!("/proc/{pid}/cmdline")) else { continue };
        let args: Vec<String> = raw.split(|b| *b == 0).map(|a| String::from_utf8_lossy(a).into_owned()).collect();
        if !is_agy(&args) {
            continue;
        }
        let Ok(fds) = std::fs::read_dir(format!("/proc/{pid}/fd")) else { continue };
        for link in fds.flatten().filter_map(|f| std::fs::read_link(f.path()).ok()) {
            if let Some((root, sid)) = presence_session(&link) {
                out.push(Held { pid, root, sid });
            }
        }
    }
    out
}

/// Whether a session list key is an `agy` session's.
pub fn is_key(pid: i64) -> bool {
    (3 << 32..4 << 32).contains(&pid)
}

/// The key an `agy` session's row has in the session list: above real pids, dsh keys and Vibe keys, stable across scans.
pub fn key(sid: &str) -> i64 {
    let h = openssl::sha::sha256(sid.as_bytes());
    (3 << 32) + i64::from(u32::from_be_bytes([h[0], h[1], h[2], h[3]]))
}

/// Path to the conversation's compact transcript JSONL.
fn transcript_path(root: &Path, sid: &str) -> PathBuf {
    root.join("brain").join(sid).join(".system_generated/logs/transcript.jsonl")
}

/// Path to the conversation's full (untruncated) transcript JSONL.
fn full_transcript_path(root: &Path, sid: &str) -> PathBuf {
    root.join("brain").join(sid).join(".system_generated/logs/transcript_full.jsonl")
}

/// Prefer `transcript_full.jsonl` for viewing, falling back to `transcript.jsonl`.
fn view_transcript_path(root: &Path, sid: &str) -> PathBuf {
    let full = full_transcript_path(root, sid);
    if full.exists() { full } else { transcript_path(root, sid) }
}

/// Conversation title from `<root>/annotations/<sid>.pbtxt` (`title:"..."`).
pub fn annotation_title(root: &Path, sid: &str) -> Option<String> {
    let raw = std::fs::read_to_string(root.join("annotations").join(format!("{sid}.pbtxt"))).ok()?;
    parse_pbtxt_title(&raw)
}

fn parse_pbtxt_title(raw: &str) -> Option<String> {
    let at = raw.find("title:")?;
    let rest = raw[at + "title:".len()..].trim_start();
    let rest = rest.strip_prefix('"')?;
    let mut out = String::new();
    let mut esc = false;
    for c in rest.chars() {
        if esc {
            out.push(match c {
                'n' => '\n',
                't' => '\t',
                other => other,
            });
            esc = false;
        } else if c == '\\' {
            esc = true;
        } else if c == '"' {
            break;
        } else {
            out.push(c);
        }
    }
    let trimmed = out.trim().to_string();
    (!trimmed.is_empty()).then_some(trimmed)
}

/// Steps from the tail of `transcript.jsonl`; skips a split first line or an incomplete trailing line.
fn read_steps(path: &Path) -> Result<Vec<Value>, String> {
    let mut file = std::fs::File::open(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let len = file.metadata().map_err(|e| format!("{}: {e}", path.display()))?.len();
    let partial = len > TAIL;
    if partial {
        file.seek(SeekFrom::Start(len - TAIL)).map_err(|e| format!("{}: {e}", path.display()))?;
    }
    let mut reader = BufReader::new(file);
    let mut buf = Vec::new();
    if partial {
        let _ = reader.read_until(b'\n', &mut buf);
    }
    let mut out = vec![];
    loop {
        buf.clear();
        let n = reader.read_until(b'\n', &mut buf).map_err(|e| format!("{}: {e}", path.display()))?;
        if n == 0 {
            break;
        }
        let line = String::from_utf8_lossy(&buf);
        let t = line.trim();
        if t.is_empty() {
            continue;
        }
        if let Ok(v) = serde_json::from_str::<Value>(t) {
            out.push(v);
        }
    }
    Ok(out)
}

/// Extract the user's words from a `USER_INPUT` step's `<USER_REQUEST>...</USER_REQUEST>` wrapper.
fn user_text(raw: &str) -> String {
    if let Some(a) = raw.find("<USER_REQUEST>") {
        let after = &raw[a + "<USER_REQUEST>".len()..];
        let body = match after.find("</USER_REQUEST>") {
            Some(b) => &after[..b],
            None => after,
        };
        return body.trim().to_string();
    }
    let body = match raw.find("<ADDITIONAL_METADATA>") {
        Some(a) => &raw[..a],
        None => raw,
    };
    body.trim().to_string()
}

/// Extract a meaningful system notice from a `SYSTEM_MESSAGE` step, dropping boilerplate reminders.
fn system_text(raw: &str) -> Option<String> {
    let body = match raw.find("</SYSTEM_MESSAGE>") {
        Some(end) => {
            let head = &raw[..end];
            match head.rfind("<SYSTEM_MESSAGE>") {
                Some(start) => &head[start + "<SYSTEM_MESSAGE>".len()..],
                None => head,
            }
        }
        None => match raw.rfind("<SYSTEM_MESSAGE>") {
            Some(start) => &raw[start + "<SYSTEM_MESSAGE>".len()..],
            None => raw,
        },
    };
    let trimmed = body.trim();
    if trimmed.is_empty() || trimmed.starts_with("Reminder: work efficiently.") {
        return None;
    }
    Some(chars(trimmed, 4000))
}

/// Decode JSON-encoded string values in a transcript tool call's `args` map so summaries and questions read cleanly.
fn decode_args(args: &Value) -> Value {
    let Some(obj) = args.as_object() else {
        return args.clone();
    };
    let mut out = Map::new();
    for (k, v) in obj {
        let decoded = match v.as_str() {
            Some(s) if s.starts_with('"') || s.starts_with('{') || s.starts_with('[') => {
                serde_json::from_str::<Value>(s).unwrap_or_else(|_| v.clone())
            }
            _ => v.clone(),
        };
        out.insert(k.clone(), decoded);
    }
    Value::Object(out)
}

/// Tool call summary, also recognizing Antigravity's PascalCase parameter keys (`CommandLine`, `Path`).
fn call_summary(args: &Value) -> String {
    for k in [
        "CommandLine",
        "Path",
        "TargetFile",
        "AbsolutePath",
        "Url",
        "Query",
        "DirectoryPath",
        "SearchPath",
        "Prompt",
        "Role",
        "Description",
        "Message",
        "Recipient",
        "toolSummary",
    ] {
        if let Some(v) = args[k].as_str().map(str::trim).filter(|s| !s.is_empty()) {
            return chars(v.lines().next().unwrap_or(""), 160);
        }
    }
    summary(args)
}

/// Parse an RFC 3339 timestamp (`2026-11-28T12:16:43Z`) to Unix seconds.
fn secs(v: &Value) -> f64 {
    v.as_str()
        .and_then(|s| chrono::DateTime::parse_from_rfc3339(s).ok())
        .map_or(0.0, |dt| dt.timestamp_millis() as f64 / 1000.0)
}

/// Open tool call tracked across transcript steps.
struct OpenCall {
    id: String,
    at: f64,
    ts: String,
    name: String,
    args: Value,
}

/// Tool calls still awaiting a matching result step at the end of `steps`.
fn open_calls(steps: &[Value]) -> Vec<OpenCall> {
    let mut open: VecDeque<OpenCall> = VecDeque::new();
    for step in steps {
        let idx = step["step_index"].as_u64().unwrap_or(0);
        let ts = as_text(&step["created_at"]);
        let at = secs(&step["created_at"]);
        match step["type"].as_str().unwrap_or("") {
            "USER_INPUT" => open.clear(),
            "PLANNER_RESPONSE" => {
                open.clear();
                for (i, tc) in step["tool_calls"].as_array().into_iter().flatten().enumerate() {
                    open.push_back(OpenCall {
                        id: format!("c{idx}:{i}"),
                        at,
                        ts: ts.clone(),
                        name: as_text(&tc["name"]),
                        args: decode_args(&tc["args"]),
                    });
                }
            }
            "GENERIC" => {
                let _ = open.pop_front();
            }
            _ => {}
        }
    }
    open.into_iter().collect()
}

/// Session status from its transcript steps: waiting on the user, busy, failed or idle.
fn status(steps: &[Value]) -> String {
    let open = open_calls(steps);
    if open.iter().any(|c| c.name == ASK) {
        return "waiting: question".into();
    }
    let Some(last) = steps.last() else {
        return "idle".into();
    };
    let st = last["status"].as_str().unwrap_or("");
    if st.contains("WAIT") {
        return "waiting: approval".into();
    }
    if st == "ERROR" || st == "FAILED" || last["type"] == "ERROR" {
        let msg = chars(&as_text(&last["content"]), 160);
        return if msg.is_empty() { "failed".into() } else { format!("failed: {msg}") };
    }
    if !open.is_empty() || (!st.is_empty() && st != "DONE") || last["type"] == "USER_INPUT" || last["type"] == "GENERIC"
    {
        return "busy".into();
    }
    "idle".into()
}

fn assistant_text(step: &Value) -> Option<String> {
    if step["type"] != "PLANNER_RESPONSE" {
        return None;
    }
    let t = step["content"].as_str().unwrap_or("").trim();
    (!t.is_empty()).then(|| t.to_string())
}

/// What the lists show of a session's history, in the shape of a transcript's brief: last line, running call and open question.
fn brief(steps: &[Value]) -> Value {
    let last = steps.iter().rev().find_map(assistant_text).unwrap_or_default();
    let line: String = last.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or("").chars().take(200).collect();
    let (mut ask, mut doing) = (Value::Null, Value::Null);
    for c in open_calls(steps) {
        if c.name == ASK {
            ask = transcripts::question(&c.args);
            ask["answerable"] = json!(false);
            ask["tool_id"] = json!(c.id);
            ask["since"] = json!(c.at);
        } else if doing.is_null() {
            doing = json!({"tool_id": c.id, "since": c.at, "tool": c.name, "what": call_summary(&c.args)});
        }
    }
    json!({"line": line.trim_start_matches(['#', '*', ' ']), "ask": ask, "doing": doing})
}

/// The process whose terminal window shows the session: walk up the tree to the process running in the terminal.
fn screen(pid: i64) -> i64 {
    let mut at = pid;
    for _ in 0..8 {
        let env = std::fs::read(format!("/proc/{at}/environ")).unwrap_or_default();
        if env.split(|b| *b == 0).any(|v| v.starts_with(b"KITTY_WINDOW_ID=")) {
            return at;
        }
        match crate::util::stat_field(at, 1).and_then(|p| p.parse::<i64>().ok()) {
            Some(up) if up > 1 => at = up,
            _ => break,
        }
    }
    pid
}

fn row(h: &Held) -> Option<Live> {
    let path = view_transcript_path(&h.root, &h.sid);
    let (steps, fault) = match read_steps(&path) {
        Ok(s) => (s, None),
        Err(_) if !path.exists() => (vec![], None),
        Err(e) => (vec![], Some(e)),
    };
    let made = Some(mtime(&path)).filter(|t| *t > 0.0).unwrap_or_else(now);
    let last_t = steps.last().map(|s| secs(&s["created_at"])).filter(|t| *t > 0.0);
    let active = last_t.map_or(made, |t| t.max(made));
    let st = fault.as_ref().map_or_else(|| status(&steps), |e| format!("unreadable: {e}"));
    let title = annotation_title(&h.root, &h.sid);
    let mut rec = brief(&steps);
    let scr = screen(h.pid);
    rec["agy"] = json!({"transcript": path, "holder": h.pid, "screen": scr, "inbox": crate::vibe::inbox(KIND, &h.sid)});
    rec["reach"] = json!(crate::terminal::reachable(scr));
    let model = steps.iter().rev().find_map(|s| s["model"].as_str().filter(|m| !m.is_empty()).map(String::from));
    if let Some(m) = model {
        rec["model"] = json!(m);
    }
    Some(Live {
        name: title.unwrap_or_else(|| format!("agy {}", chars(&h.sid, 8))),
        pid: key(&h.sid),
        session_id: h.sid.clone(),
        status: st,
        since: last_t.unwrap_or(active),
        active,
        cwd: std::fs::read_link(format!("/proc/{}/cwd", h.pid)).map(|p| p.display().to_string()).unwrap_or_default(),
        kind: KIND.into(),
        rec,
        origin: String::new(),
        origin_pid: 0,
        view_pid: 0,
    })
}

/// The user's sessions open in Antigravity CLI, newest activity first; seimei's own are left out.
pub fn live(own: &Own) -> Vec<Live> {
    let mut out: Vec<Live> = held().iter().filter(|h| !own.contains_key(&h.sid)).filter_map(row).collect();
    out.sort_by(|a, b| b.active.total_cmp(&a.active));
    out
}

fn transcript_of(row: &Live) -> Result<PathBuf, String> {
    let path = row.rec["agy"]["transcript"].as_str().map(PathBuf::from).ok_or("not an agy session")?;
    if path.file_name().and_then(|n| n.to_str()) == Some("transcript.jsonl") {
        let full = path.with_file_name("transcript_full.jsonl");
        if full.exists() {
            return Ok(full);
        }
    }
    Ok(path)
}

/// Type the user's message into the session's terminal window and send it.
pub async fn send(row: &Live, text: &str) -> Result<(), String> {
    let pid = row.rec["agy"]["screen"].as_i64().ok_or("not an agy session")?;
    crate::terminal::type_plain(pid, text, &[]).await
}

/// Last prompts and assistant texts, open questions and tool calls still running, in the shape of `sessions::peek`.
pub fn peek(row: &Live, count: usize) -> Result<Value, String> {
    let path = transcript_of(row)?;
    let steps = if path.exists() { read_steps(&path)? } else { vec![] };
    Ok(read(&steps, count))
}

fn read(steps: &[Value], count: usize) -> Value {
    let (mut users, mut texts) = (vec![], vec![]);
    for step in steps {
        let t = as_text(&step["created_at"]);
        if step["type"] == "USER_INPUT" {
            let txt = user_text(&as_text(&step["content"]));
            if !txt.is_empty() && !txt.starts_with("Reminder: work efficiently.") {
                users.push((t, txt));
            }
        } else if let Some(x) = assistant_text(step) {
            texts.push((t, x));
        }
    }
    let pending: Vec<Pending> = open_calls(steps).into_iter().map(|c| (c.id, c.ts, c.name, c.args)).collect();
    sessions::peek_value(&users, &texts, pending, ASK, count)
}

/// The transcript as the page draws one: prompts, reasoning, texts, tool calls and their results.
fn page_events(steps: &[Value], from: Option<u64>) -> Vec<Value> {
    let mut out = vec![];
    let mut open: VecDeque<String> = VecDeque::new();
    for step in steps {
        let idx = step["step_index"].as_u64().unwrap_or(0);
        let t = secs(&step["created_at"]);
        let emit = from.is_none_or(|f| idx >= f);
        match step["type"].as_str().unwrap_or("") {
            "USER_INPUT" => {
                open.clear();
                let txt = user_text(&as_text(&step["content"]));
                if emit && !txt.is_empty() && !txt.starts_with("Reminder: work efficiently.") {
                    out.push(json!({"id": format!("u{idx}"), "type": "user", "text": chars(&txt, USER_CHARS), "t": t}));
                }
            }
            "PLANNER_RESPONSE" => {
                open.clear();
                let thought = step["thinking"].as_str().unwrap_or("").trim();
                if emit && !thought.is_empty() {
                    out.push(
                        json!({"id": format!("t{idx}"), "type": "reasoning", "text": chars(thought, THOUGHT_CHARS), "t": t}),
                    );
                }
                if let Some(x) = assistant_text(step)
                    && emit
                {
                    out.push(json!({"id": format!("a{idx}"), "type": "assistant", "text": chars(&x, ASSISTANT_CHARS), "t": t}));
                }
                for (i, tc) in step["tool_calls"].as_array().into_iter().flatten().enumerate() {
                    let tid = format!("c{idx}:{i}");
                    open.push_back(tid.clone());
                    if emit {
                        let args = decode_args(&tc["args"]);
                        out.push(json!({"id": tid, "type": "tool", "name": tc["name"], "tool_id": tid,
                            "summary": call_summary(&args), "t": t}));
                    }
                }
            }
            "GENERIC" => {
                let paired = open.pop_front();
                if emit {
                    let text = as_text(&step["content"]);
                    let text =
                        if text.chars().count() <= RESULT { text } else { format!("{}\n[...]", chars(&text, RESULT)) };
                    let error = step["status"] == "ERROR"
                        || text.contains("Command exited with code ") && !text.contains("Command exited with code 0.");
                    let tid = match paired {
                        Some(id) => id,
                        None => {
                            let id = format!("g{idx}");
                            let sum = text.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or("");
                            out.push(json!({"id": id, "type": "tool", "name": "output", "tool_id": id,
                                "summary": chars(sum, 160), "t": t}));
                            id
                        }
                    };
                    out.push(json!({"id": format!("r:{tid}"), "type": "tool_result", "tool_id": tid,
                        "error": error, "text": text, "t": t}));
                }
            }
            "CHECKPOINT" if emit => {
                out.push(json!({"id": format!("k{idx}"), "type": "system", "text": "Context compacted", "t": t}));
            }
            "SYSTEM_MESSAGE" if emit => {
                if let Some(txt) = system_text(&as_text(&step["content"])) {
                    out.push(json!({"id": format!("s{idx}"), "type": "system", "text": txt, "t": t}));
                }
            }
            "ERROR" if emit => {
                let why = format!("Failed: {}", chars(&as_text(&step["content"]), 300));
                out.push(json!({"id": format!("e{idx}"), "type": "system", "text": why, "t": t}));
            }
            _ => {}
        }
    }
    out
}

/// The session's page from step `from` on, else its tail: {events, next, reset}.
pub fn timeline(row: &Live, from: Option<u64>) -> Result<Value, String> {
    let path = transcript_of(row)?;
    let steps = if path.exists() { read_steps(&path)? } else { vec![] };
    let next = steps.iter().filter_map(|s| s["step_index"].as_u64()).max().map_or(0, |n| n + 1).max(from.unwrap_or(0));
    Ok(json!({"events": page_events(&steps, from), "next": next, "reset": false}))
}

/// The open question and running call, read now: what the session's page shows under its events.
pub fn now_open(row: &Live) -> Result<Value, String> {
    let path = transcript_of(row)?;
    let steps = if path.exists() { read_steps(&path)? } else { vec![] };
    Ok(brief(&steps))
}

/// Timeout for one `agy -p /usage --output-format json` quota query.
const QUOTA_TIMEOUT: Duration = Duration::from_secs(20);

/// How to query Antigravity's quota windows via its CLI.
#[derive(Clone, Debug)]
pub struct QuotaPoll {
    pub command: PathBuf,
    pub env: Vec<(String, String)>,
    pub primary_model: String,
}

/// Whether a command path runs the `agy` binary.
pub fn is_binary(program: &Path) -> bool {
    program.file_name().and_then(|n| n.to_str()) == Some("agy")
}

/// Default Antigravity app data directory (`~/.gemini/antigravity-cli`).
pub fn default_root() -> PathBuf {
    if let Ok(dir) = std::env::var("ANTIGRAVITY_APP_DATA_DIR")
        && !dir.is_empty()
    {
        return PathBuf::from(crate::paths::expand(&dir));
    }
    PathBuf::from(crate::paths::expand("~/.gemini/antigravity-cli"))
}

/// Resolve Antigravity quota polling when the configured dispatcher or default worker harness uses `agy`.
pub fn quota_config(
    disp_harness: &str,
    disp_model: &str,
    worker_harness: Option<&str>,
    agents: &BTreeMap<String, Agent>,
) -> Option<QuotaPoll> {
    for h in [Some(disp_harness), worker_harness].into_iter().flatten() {
        let Some(name) = h.strip_prefix("acp:") else { continue };
        let Some(agent) = agents.get(name) else { continue };
        let command = PathBuf::from(&agent.command);
        if is_binary(&command) {
            let primary_model =
                if !disp_model.is_empty() { disp_model.to_string() } else { agent.model.clone().unwrap_or_default() };
            return Some(QuotaPoll { command, env: agent.env.clone(), primary_model });
        }
    }
    None
}

/// Short group label from Antigravity's group name, e.g. "Gemini Models" -> "Gemini".
fn short_group(name: &str) -> String {
    let t = name.trim();
    let stripped = t.strip_suffix(" Models").or_else(|| t.strip_suffix(" models")).unwrap_or(t);
    stripped.replace(" and ", " & ")
}

fn window_order(win: &str) -> u8 {
    match win {
        "5h" => 0,
        "weekly" => 1,
        _ => 2,
    }
}

fn window_title(win: &str, fallback: &str) -> String {
    match win {
        "5h" => "5-hour".into(),
        "weekly" => "Weekly".into(),
        _ if !fallback.is_empty() => fallback.into(),
        _ => win.into(),
    }
}

/// Whether a quota group matches the configured primary model (Gemini by default, third-party otherwise).
fn is_primary_group(group: &Value, primary_model: &str) -> bool {
    let want_gemini = primary_model.is_empty() || primary_model.to_ascii_lowercase().starts_with("gemini");
    let has_gemini = group["buckets"]
        .as_array()
        .into_iter()
        .flatten()
        .any(|b| b["id"].as_str().is_some_and(|id| id.starts_with("gemini-")))
        || group["name"].as_str().is_some_and(|n| n.to_ascii_lowercase().contains("gemini"));
    has_gemini == want_gemini
}

/// Parse `agy -p /usage --output-format json` into seimei's `windows` map and overall status.
/// Primary group buckets map to `five_hour` and `seven_day` so the drawer ring and clients keep working.
pub fn parse_quota(raw: &Value, primary_model: &str) -> Option<(Map<String, Value>, String)> {
    let groups = raw["command"]["data"]["groups"].as_array()?;
    if groups.is_empty() {
        return None;
    }
    let primary_idx = groups.iter().position(|g| is_primary_group(g, primary_model)).unwrap_or(0);
    let mut order: Vec<usize> = Vec::with_capacity(groups.len());
    order.push(primary_idx);
    for i in 0..groups.len() {
        if i != primary_idx {
            order.push(i);
        }
    }
    let mut windows = Map::new();
    let mut rejected = false;
    for idx in order {
        let g = &groups[idx];
        let gname = g["name"].as_str().unwrap_or("").trim();
        let short = short_group(gname);
        let is_primary = idx == primary_idx;
        let mut buckets: Vec<&Value> = g["buckets"].as_array().into_iter().flatten().collect();
        buckets.sort_by_key(|b| window_order(b["window"].as_str().unwrap_or("")));
        for b in buckets {
            let Some(rem) = b["remaining_fraction"].as_f64() else { continue };
            let remaining = rem.clamp(0.0, 1.0);
            let utilization = (1.0 - remaining).clamp(0.0, 1.0);
            let win = b["window"].as_str().unwrap_or("");
            let id = b["id"].as_str().unwrap_or("");
            let key = if is_primary {
                match win {
                    "5h" => "five_hour".to_string(),
                    "weekly" => "seven_day".to_string(),
                    _ if !id.is_empty() => id.to_string(),
                    _ => format!("{short}-{win}"),
                }
            } else if !id.is_empty() {
                id.to_string()
            } else {
                format!("{short}-{win}")
            };
            let wtitle = window_title(win, b["name"].as_str().unwrap_or(""));
            let label = if short.is_empty() { wtitle } else { format!("{short} {wtitle}") };
            let resets_at = b["reset_time"]
                .as_str()
                .and_then(|s| chrono::DateTime::parse_from_rfc3339(s).ok())
                .map(|dt| dt.timestamp_millis() as f64 / 1000.0)
                .filter(|&t| t > 0.0);
            if is_primary && remaining <= 0.0 {
                rejected = true;
            }
            windows.insert(
                key,
                json!({
                    "label": label,
                    "group": gname,
                    "window": win,
                    "utilization": utilization,
                    "remaining": remaining,
                    "resets_at": resets_at,
                }),
            );
        }
    }
    if windows.is_empty() {
        return None;
    }
    Some((windows, if rejected { "rejected".into() } else { "allowed".into() }))
}

/// Query Antigravity's live quota via `agy -p /usage --output-format json`.
pub async fn fetch_quota(cfg: &QuotaPoll) -> Result<(Map<String, Value>, String), String> {
    let mut cmd = tokio::process::Command::new(&cfg.command);
    cmd.args(["-p", "/usage", "--output-format", "json"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    for (k, v) in &cfg.env {
        cmd.env(k, v);
    }
    let out = tokio::time::timeout(QUOTA_TIMEOUT, cmd.output())
        .await
        .map_err(|_| "agy /usage timed out".to_string())?
        .map_err(|e| format!("could not run {}: {e}", cfg.command.display()))?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr);
        let msg = err.trim().lines().last().unwrap_or("non-zero exit");
        return Err(format!("agy /usage failed: {msg}"));
    }
    let stdout = String::from_utf8_lossy(&out.stdout);
    let parsed = serde_json::from_str::<Value>(stdout.trim()).or_else(|_| {
        stdout
            .lines()
            .rev()
            .find_map(|l| serde_json::from_str::<Value>(l.trim()).ok())
            .ok_or_else(|| "agy /usage returned no JSON".to_string())
    })?;
    parse_quota(&parsed, &cfg.primary_model).ok_or_else(|| "agy /usage returned no quota groups".into())
}

/// Cumulative token totals per model from an Antigravity transcript, in the shape `Usage::turn` takes.
pub fn session_usage(root: Option<&Path>, sid: &str) -> Option<Value> {
    if sid.is_empty() {
        return None;
    }
    let base = root.map(Path::to_path_buf).unwrap_or_else(default_root);
    let path = transcript_path(&base, sid);
    let file = std::fs::File::open(&path).ok()?;
    let mut totals: BTreeMap<String, [i64; 3]> = BTreeMap::new();
    for line in BufReader::new(file).lines().map_while(Result::ok) {
        if !line.contains("\"PLANNER_RESPONSE\"") {
            continue;
        }
        let Ok(v) = serde_json::from_str::<Value>(&line) else { continue };
        if v["type"] != "PLANNER_RESPONSE" {
            continue;
        }
        let inp = v["input_tokens"].as_i64().unwrap_or(0);
        let out = v["output_tokens"].as_i64().unwrap_or(0);
        let cache = v["cache_read_tokens"].as_i64().unwrap_or(0);
        if inp == 0 && out == 0 && cache == 0 {
            continue;
        }
        let model = v["model"].as_str().filter(|m| !m.is_empty()).unwrap_or("agy").to_string();
        let e = totals.entry(model).or_insert([0; 3]);
        e[0] += inp;
        e[1] += out;
        e[2] += cache;
    }
    if totals.is_empty() {
        return None;
    }
    let mut out = Map::new();
    for (model, [inp, output, cache]) in totals {
        out.insert(
            model,
            json!({
                "inputTokens": inp,
                "outputTokens": output,
                "cacheReadInputTokens": cache,
                "cacheCreationInputTokens": 0,
            }),
        );
    }
    Some(Value::Object(out))
}

/// One `PLANNER_RESPONSE` step's token and model snapshot for prompt cache tracking.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct StepUsage {
    pub step_index: u64,
    pub input_tokens: u64,
    pub cache_read_tokens: u64,
    #[serde(default)]
    pub model: String,
    #[serde(default)]
    pub created_at: String,
}

/// Read `PLANNER_RESPONSE` token snapshots from an Antigravity transcript, optionally after `after_step`.
pub fn read_step_usage(root: Option<&Path>, sid: &str, after_step: Option<u64>) -> Vec<StepUsage> {
    if sid.is_empty() {
        return vec![];
    }
    let base = root.map(Path::to_path_buf).unwrap_or_else(default_root);
    let path = transcript_path(&base, sid);
    let Ok(file) = std::fs::File::open(&path) else { return vec![] };
    let mut out: Vec<StepUsage> = vec![];
    for line in BufReader::new(file).lines().map_while(Result::ok) {
        if !line.contains("\"PLANNER_RESPONSE\"") {
            continue;
        }
        let Ok(v) = serde_json::from_str::<Value>(&line) else { continue };
        if v["type"] != "PLANNER_RESPONSE" {
            continue;
        }
        let Some(step_index) = v["step_index"].as_u64() else { continue };
        if after_step.is_some_and(|last| step_index <= last) {
            continue;
        }
        let input_tokens = v["input_tokens"].as_u64().unwrap_or(0);
        let cache_read_tokens = v["cache_read_tokens"].as_u64().unwrap_or(0);
        let output_tokens = v["output_tokens"].as_u64().unwrap_or(0);
        if input_tokens == 0 && cache_read_tokens == 0 && output_tokens == 0 {
            continue;
        }
        let step = StepUsage {
            step_index,
            input_tokens,
            cache_read_tokens,
            model: as_text(&v["model"]),
            created_at: as_text(&v["created_at"]),
        };
        if out.last().is_some_and(|prev| prev.step_index == step_index) {
            *out.last_mut().unwrap() = step;
        } else {
            out.push(step);
        }
    }
    out
}

/// Per session, the tokens its transcript's steps used since a start time, for the Usage tab's sessions today.
/// A transcript whose size and time did not change since the last read is not read again.
#[derive(Default)]
pub struct Tally {
    files: HashMap<PathBuf, (u64, f64, f64, Spend)>,
}

impl Tally {
    /// Every session under `root` with steps since `start`, by session id. Blocking: it reads files.
    pub fn since(&mut self, root: &Path, start: f64) -> Vec<(String, Spend)> {
        let mut out = vec![];
        let mut seen = HashMap::new();
        for e in std::fs::read_dir(root.join("brain")).into_iter().flatten().flatten() {
            let sid = e.file_name().to_string_lossy().into_owned();
            let path = transcript_path(root, &sid);
            let Ok(meta) = std::fs::metadata(&path) else { continue };
            let changed = mtime(&path);
            if changed < start {
                continue;
            }
            let spend = match self.files.remove(&path) {
                Some(c) if (c.0, c.1, c.2) == (meta.len(), changed, start) => c.3,
                _ => steps_since(&path, start),
            };
            if spend.calls > 0 {
                out.push((sid, spend.clone()));
            }
            seen.insert(path, (meta.len(), changed, start, spend));
        }
        self.files = seen;
        out
    }
}

/// The tokens of a transcript's `PLANNER_RESPONSE` steps made at or after `start`, each step counted once.
fn steps_since(path: &Path, start: f64) -> Spend {
    let Ok(file) = std::fs::File::open(path) else { return Spend::default() };
    let mut steps: BTreeMap<u64, [u64; 3]> = BTreeMap::new();
    for (i, line) in BufReader::new(file).lines().map_while(Result::ok).enumerate() {
        if !line.contains("\"PLANNER_RESPONSE\"") {
            continue;
        }
        let Ok(v) = serde_json::from_str::<Value>(&line) else { continue };
        if v["type"] != "PLANNER_RESPONSE" {
            continue;
        }
        let t = v["created_at"].as_str().and_then(|s| chrono::DateTime::parse_from_rfc3339(s).ok());
        if t.is_none_or(|t| (t.timestamp_millis() as f64 / 1000.0) < start) {
            continue;
        }
        let n = |k: &str| v[k].as_u64().unwrap_or(0);
        let tokens = [n("input_tokens"), n("output_tokens"), n("cache_read_tokens")];
        if tokens == [0; 3] {
            continue;
        }
        // A step written twice keeps its last line; a step without an index counts on its own.
        steps.insert(v["step_index"].as_u64().unwrap_or(u64::MAX - i as u64), tokens);
    }
    let mut s = Spend::default();
    for [input, output, cache_read] in steps.into_values() {
        s.calls += 1;
        s.input += input;
        s.output += output;
        s.cache_read += cache_read;
        s.context += input + cache_read;
    }
    s
}

fn format_gap(sec: f64) -> String {
    let sec = sec.round().max(0.0) as i64;
    if sec >= 3600 {
        format!("{} h {:02} min", sec / 3600, (sec % 3600) / 60)
    } else if sec >= 60 {
        format!("{} min", sec / 60)
    } else {
        format!("{sec} s")
    }
}

/// Detect a prompt cache invalidation between consecutive `PLANNER_RESPONSE` steps, ignoring compactions and block rounding.
pub fn cache_invalidation_notice(prev: &StepUsage, cur: &StepUsage) -> Option<String> {
    let prev_total = prev.input_tokens + prev.cache_read_tokens;
    let cur_total = cur.input_tokens + cur.cache_read_tokens;
    // Compactions drop total context by >50%; do not report them as cache invalidations.
    if cur_total * 2 < prev_total {
        return None;
    }
    if prev_total <= 15_000
        || prev_total.saturating_sub(cur.cache_read_tokens) <= 2049
        || cur.cache_read_tokens >= (prev_total as f64 * 0.75) as u64
        || cur.input_tokens <= 10_000
    {
        return None;
    }
    let was = if prev.cache_read_tokens > 0 { prev.cache_read_tokens } else { prev_total };
    let mut details = vec![format!("{} uncached", crate::usage::k(cur.input_tokens as f64))];
    let t_prev = secs(&Value::String(prev.created_at.clone()));
    let t_cur = secs(&Value::String(cur.created_at.clone()));
    if t_prev > 0.0 && t_cur >= t_prev {
        details.push(format!("{} gap", format_gap(t_cur - t_prev)));
    }
    if !prev.model.is_empty() && !cur.model.is_empty() && prev.model != cur.model {
        details.push(format!("model {} -> {}", prev.model, cur.model));
    }
    Some(format!(
        "cache invalidated: {} -> {} cached ({})",
        crate::usage::k(was as f64),
        crate::usage::k(cur.cache_read_tokens as f64),
        details.join(", ")
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_agy_process_is_the_cli_without_a_subcommand() {
        let args = |a: &[&str]| a.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert!(is_agy(&args(&["agy"])));
        assert!(is_agy(&args(&["/home/u/.local/bin/agy", "--continue"])));
        assert!(is_agy(&args(&["/home/u/.local/bin/agy", "-r", "abc"])));
        assert!(!is_agy(&args(&["/home/u/.local/bin/agy", "acp"])));
        assert!(!is_agy(&args(&["agy", "models"])));
        assert!(!is_agy(&args(&["vim", "agy"])));
    }

    #[test]
    fn a_presence_lock_names_the_root_and_the_session() {
        let lock = Path::new("/h/.gemini/antigravity-cli/presence/b09262f6-c555.lock");
        assert_eq!(presence_session(lock), Some((PathBuf::from("/h/.gemini/antigravity-cli"), "b09262f6-c555".into())));
        assert_eq!(presence_session(Path::new("/h/.gemini/antigravity-cli/other/b09262f6.lock")), None);
        assert_eq!(presence_session(Path::new("/h/.gemini/antigravity-cli/presence/b09262f6.db")), None);
    }

    #[test]
    fn a_key_is_above_every_pid_dsh_and_vibe_key() {
        let k = key("b09262f6-c555-4097-9504-82052424fd98");
        assert!(is_key(k) && !crate::dsh_web::is_key(k) && !crate::vibe::is_key(k));
        assert!(!is_key(crate::vibe::key("b09262f6-c555-4097-9504-82052424fd98")));
        assert_eq!(k, key("b09262f6-c555-4097-9504-82052424fd98"));
    }

    #[test]
    fn title_and_user_request_unwrap_cleanly() {
        assert_eq!(parse_pbtxt_title("title:\"Casual Greeting\""), Some("Casual Greeting".into()));
        assert_eq!(parse_pbtxt_title("title:\"Say \\\"hi\\\"\""), Some("Say \"hi\"".into()));
        assert_eq!(
            user_text(
                "<USER_REQUEST>\nhello world\n</USER_REQUEST>\n<ADDITIONAL_METADATA>\nnow\n</ADDITIONAL_METADATA>"
            ),
            "hello world"
        );
    }

    #[test]
    fn peek_brief_and_page_read_transcript_steps() {
        let steps = vec![
            json!({"step_index": 0, "source": "USER_EXPLICIT", "type": "USER_INPUT", "status": "DONE",
                "created_at": "2026-11-28T12:00:00Z", "content": "<USER_REQUEST>\nhi\n</USER_REQUEST>"}),
            json!({"step_index": 1, "source": "MODEL", "type": "PLANNER_RESPONSE", "status": "DONE",
                "created_at": "2026-11-28T12:00:01Z", "thinking": "checking files",
                "tool_calls": [{"name": "run_command", "args": {"CommandLine": "\"echo ok\""}}]}),
            json!({"step_index": 2, "source": "MODEL", "type": "GENERIC", "status": "DONE",
                "created_at": "2026-11-28T12:00:02Z", "content": "Command exited with code 0.\n\nCommand output:\nok"}),
            json!({"step_index": 3, "source": "MODEL", "type": "PLANNER_RESPONSE", "status": "DONE",
                "created_at": "2026-11-28T12:00:03Z", "content": "## All set\nDone."}),
        ];
        assert_eq!(status(&steps), "idle");
        let p = read(&steps, 3);
        assert_eq!(p["user"], json!([["2026-11-28T12:00:00Z", "hi"]]));
        assert_eq!(p["assistant"], json!([["2026-11-28T12:00:03Z", "## All set\nDone."]]));
        assert_eq!(brief(&steps)["line"], "All set");
        let kinds: Vec<String> = page_events(&steps, None).iter().map(|e| as_text(&e["type"])).collect();
        assert_eq!(kinds, ["user", "reasoning", "tool", "tool_result", "assistant"]);
        // Incremental poll from step 2 still pairs tool_result with step 1's call id.
        let tail = page_events(&steps, Some(2));
        assert_eq!(tail[0]["type"], "tool_result");
        assert_eq!(tail[0]["tool_id"], "c1:0");
        assert_eq!(tail[1]["type"], "assistant");
    }

    #[test]
    fn open_ask_question_marks_session_waiting_for_question() {
        let steps = vec![json!({
            "step_index": 0, "source": "MODEL", "type": "PLANNER_RESPONSE", "status": "DONE",
            "created_at": "2026-11-28T12:00:00Z",
            "tool_calls": [{"name": "ask_question", "args": {"questions": "[{\"question\":\"Tea?\",\"options\":[\"Green\"]}]"}}]
        })];
        assert_eq!(status(&steps), "waiting: question");
        let b = brief(&steps);
        assert_eq!(b["ask"]["answerable"], false);
        assert_eq!(b["ask"]["questions"][0]["question"], "Tea?");
    }

    #[test]
    fn quota_json_maps_primary_group_to_five_hour_and_weekly_with_full_precision() {
        let raw = json!({
            "status": "SUCCESS",
            "command": {
                "name": "usage",
                "data": {
                    "groups": [
                        {
                            "name": "Gemini Models",
                            "buckets": [
                                {"id": "gemini-weekly", "name": "Weekly Limit Remaining", "window": "weekly",
                                 "remaining_fraction": 0.9844682812690735, "reset_time": "2026-12-05T12:16:44Z"},
                                {"id": "gemini-5h", "name": "Five Hour Limit Remaining", "window": "5h",
                                 "remaining_fraction": 0.943609893321991, "reset_time": "2026-11-28T17:16:44Z"}
                            ]
                        },
                        {
                            "name": "Third-party and GPT models",
                            "buckets": [
                                {"id": "3p-weekly", "name": "Weekly Limit Remaining", "window": "weekly",
                                 "remaining_fraction": 1, "reset_time": "1970-01-01T00:00:00Z"},
                                {"id": "3p-5h", "name": "Five Hour Limit Remaining", "window": "5h",
                                 "remaining_fraction": 1, "reset_time": "1970-01-01T00:00:00Z"}
                            ]
                        }
                    ]
                }
            }
        });
        let (windows, status) = parse_quota(&raw, "gemini-4-neon-high").unwrap();
        assert_eq!(status, "allowed");
        let keys: Vec<&String> = windows.keys().collect();
        assert_eq!(keys, ["five_hour", "seven_day", "3p-5h", "3p-weekly"]);
        assert_eq!(windows["five_hour"]["label"], "Gemini 5-hour");
        assert!((windows["five_hour"]["utilization"].as_f64().unwrap() - 0.056390106678009).abs() < 1e-12);
        assert!(windows["five_hour"]["resets_at"].as_f64().unwrap() > 1.7e9);
        assert_eq!(windows["seven_day"]["label"], "Gemini Weekly");
        assert!((windows["seven_day"]["utilization"].as_f64().unwrap() - 0.0155317187309265).abs() < 1e-12);
        assert_eq!(windows["3p-5h"]["label"], "Third-party & GPT 5-hour");
        assert_eq!(windows["3p-5h"]["utilization"], 0.0);
        assert!(windows["3p-5h"]["resets_at"].is_null());

        // Switching primary model to a non-Gemini model promotes the secondary group to five_hour/seven_day.
        let (other, _) = parse_quota(&raw, "gpt-oss-120b-medium").unwrap();
        let okeys: Vec<&String> = other.keys().collect();
        assert_eq!(okeys, ["five_hour", "seven_day", "gemini-5h", "gemini-weekly"]);
        assert_eq!(other["five_hour"]["label"], "Third-party & GPT 5-hour");
    }

    #[test]
    fn session_usage_sums_planner_response_tokens() {
        let dir = std::env::temp_dir().join(format!("seimei-agy-usage-{}", std::process::id()));
        let sid = "test-session-1";
        let path = transcript_path(&dir, sid);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let lines = [
            json!({"step_index": 0, "type": "USER_INPUT", "content": "hi"}).to_string(),
            json!({"step_index": 1, "type": "PLANNER_RESPONSE", "model": "gemini-4-neon-high",
                "input_tokens": 1000, "cache_read_tokens": 500, "output_tokens": 120})
            .to_string(),
            json!({"step_index": 2, "type": "GENERIC", "content": "ok"}).to_string(),
            json!({"step_index": 3, "type": "PLANNER_RESPONSE", "model": "gemini-4-neon-high",
                "input_tokens": 250, "cache_read_tokens": 1500, "output_tokens": 80})
            .to_string(),
        ];
        std::fs::write(&path, lines.join("\n") + "\n").unwrap();
        let u = session_usage(Some(&dir), sid).unwrap();
        assert_eq!(u["gemini-4-neon-high"]["inputTokens"], 1250);
        assert_eq!(u["gemini-4-neon-high"]["outputTokens"], 200);
        assert_eq!(u["gemini-4-neon-high"]["cacheReadInputTokens"], 2000);
        assert_eq!(u["gemini-4-neon-high"]["cacheCreationInputTokens"], 0);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    #[ignore = "runs the local agy binary for a read-only quota check"]
    async fn live_quota_fetch_and_report() {
        let bin = PathBuf::from(crate::paths::expand("~/.local/bin/agy"));
        let cfg = QuotaPoll { command: bin, env: vec![], primary_model: "gemini-4-neon-high".into() };
        let (windows, status) = fetch_quota(&cfg).await.expect("live agy /usage succeeded");
        assert!(windows.contains_key("five_hour"), "missing five_hour: {windows:?}");
        let dir = std::env::temp_dir().join(format!("seimei-agy-live-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let u = crate::usage::Usage::new(&dir, None);
        u.set_windows("agy", windows, &status, "agy");
        let report = u.report(None, &std::collections::HashMap::new());
        println!(
            "STATUS: {status}\nREPORT:\n{report}\nSNAPSHOT:\n{}",
            serde_json::to_string_pretty(&u.snapshot()).unwrap()
        );
        assert!(report.contains("% used"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn cache_invalidation_detects_busts_and_ignores_normal_growth_rounding_and_compaction() {
        let step = |idx, inp, cache, model: &str, ts: &str| StepUsage {
            step_index: idx,
            input_tokens: inp,
            cache_read_tokens: cache,
            model: model.into(),
            created_at: ts.into(),
        };
        // Normal growth: no notice.
        let p = step(1, 10_000, 90_000, "gemini-4-neon-high", "2026-11-28T12:00:00Z");
        let c = step(2, 1_000, 100_000, "gemini-4-neon-high", "2026-11-28T12:00:10Z");
        assert_eq!(cache_invalidation_notice(&p, &c), None);

        // 2049-token block rounding: no notice.
        let p = step(2, 2_000, 98_000, "gemini-4-neon-high", "2026-11-28T12:00:10Z");
        let c = step(3, 4_500, 95_951, "gemini-4-neon-high", "2026-11-28T12:00:20Z");
        assert_eq!(cache_invalidation_notice(&p, &c), None);

        // Compaction (>50% drop in total context): no notice.
        let p = step(3, 1_000, 109_000, "gemini-4-neon-high", "2026-11-28T12:00:20Z");
        let c = step(4, 20_000, 0, "gemini-4-neon-high", "2026-11-28T12:00:30Z");
        assert_eq!(cache_invalidation_notice(&p, &c), None);

        // Full bust (109k -> 0, 7 min gap).
        let p = step(4, 1_000, 109_000, "gemini-4-neon-high", "2026-11-28T12:00:00Z");
        let c = step(5, 110_000, 0, "gemini-4-neon-high", "2026-11-28T12:07:00Z");
        assert_eq!(
            cache_invalidation_notice(&p, &c).as_deref(),
            Some("cache invalidated: 109k -> 0 cached (110k uncached, 7 min gap)")
        );

        // Partial bust (76k -> 54k, 45 s gap).
        let p = step(5, 2_000, 76_000, "gemini-4-neon-high", "2026-11-28T12:07:00Z");
        let c = step(6, 25_000, 54_000, "gemini-4-neon-high", "2026-11-28T12:07:45Z");
        assert_eq!(
            cache_invalidation_notice(&p, &c).as_deref(),
            Some("cache invalidated: 76k -> 54k cached (25k uncached, 45 s gap)")
        );

        // Model switch (80k -> 0, 12 s gap).
        let p = step(6, 1_000, 80_000, "gemini-4-neon-high", "2026-11-28T12:07:45Z");
        let c = step(7, 82_000, 0, "gemini-4-hydrogen-medium", "2026-11-28T12:07:57Z");
        assert_eq!(
            cache_invalidation_notice(&p, &c).as_deref(),
            Some(
                "cache invalidated: 80k -> 0 cached (82k uncached, 12 s gap, model gemini-4-neon-high -> \
                 gemini-4-hydrogen-medium)"
            )
        );
    }

    #[test]
    fn view_transcript_prefers_full_and_falls_back_to_compact() {
        let dir = std::env::temp_dir().join(format!("seimei-agy-full-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let sid = "s-full-1";
        let compact = transcript_path(&dir, sid);
        let full = full_transcript_path(&dir, sid);
        std::fs::create_dir_all(compact.parent().unwrap()).unwrap();
        std::fs::write(&compact, "{}\n").unwrap();
        assert_eq!(view_transcript_path(&dir, sid), compact);
        std::fs::write(&full, "{}\n").unwrap();
        assert_eq!(view_transcript_path(&dir, sid), full);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn page_events_keeps_long_text_and_surfaces_checkpoint_system_and_unpaired_results() {
        let long_reply = "r".repeat(25_000);
        let long_result = "x".repeat(10_000);
        let steps = vec![
            json!({"step_index": 0, "source": "USER_AUTO", "type": "USER_INPUT", "status": "DONE",
                "created_at": "2026-11-28T12:00:00Z", "content": "<USER_REQUEST>\nqueued note\n</USER_REQUEST>"}),
            json!({"step_index": 1, "source": "SYSTEM", "type": "SYSTEM_MESSAGE", "status": "DONE",
                "created_at": "2026-11-28T12:00:01Z",
                "content": "The following is a <SYSTEM_MESSAGE> not actually sent by the user.\n\n<SYSTEM_MESSAGE>\nReminder: work efficiently. In this turn, issue in parallel...\n</SYSTEM_MESSAGE>"}),
            json!({"step_index": 2, "source": "SYSTEM", "type": "SYSTEM_MESSAGE", "status": "DONE",
                "created_at": "2026-11-28T12:00:02Z",
                "content": "The following is a <SYSTEM_MESSAGE> not actually sent by the user.\n\n<SYSTEM_MESSAGE>\n[Message] sender=system content=[Notice] Server restarted.\n</SYSTEM_MESSAGE>"}),
            json!({"step_index": 3, "type": "CHECKPOINT", "created_at": "2026-11-28T12:00:03Z"}),
            json!({"step_index": 4, "source": "MODEL", "type": "GENERIC", "status": "DONE",
                "created_at": "2026-11-28T12:00:04Z", "content": long_result}),
            json!({"step_index": 5, "source": "MODEL", "type": "PLANNER_RESPONSE", "status": "DONE",
                "created_at": "2026-11-28T12:00:05Z", "content": long_reply,
                "tool_calls": [{"name": "grep_search", "args": {"Query": "foo", "SearchPath": "src/"}}]}),
        ];
        let evs = page_events(&steps, None);
        assert_eq!(evs[0]["type"], "user");
        assert_eq!(evs[0]["text"], "queued note");
        // Step 1 boilerplate reminder is filtered; step 2 keeps the unwrapped message.
        assert_eq!(evs[1]["type"], "system");
        assert_eq!(evs[1]["text"], "[Message] sender=system content=[Notice] Server restarted.");
        assert_eq!(evs[2]["type"], "system");
        assert_eq!(evs[2]["text"], "Context compacted");
        // Unpaired GENERIC emits a synthetic tool + tool_result pair with >4k chars intact.
        assert_eq!(evs[3]["type"], "tool");
        assert_eq!(evs[3]["tool_id"], "g4");
        assert_eq!(evs[4]["type"], "tool_result");
        assert_eq!(evs[4]["tool_id"], "g4");
        assert_eq!(evs[4]["text"].as_str().unwrap().len(), 10_000);
        // Long reply (>20k) is not truncated and tool summary reads PascalCase Query.
        assert_eq!(evs[5]["type"], "assistant");
        assert_eq!(evs[5]["text"].as_str().unwrap().len(), 25_000);
        assert_eq!(evs[6]["type"], "tool");
        assert_eq!(evs[6]["summary"], "foo");
    }
}
