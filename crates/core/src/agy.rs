//! Antigravity CLI (`agy`) sessions: presence discovery, unified transcript cache, quota, and usage.

use std::collections::{BTreeMap, HashMap, VecDeque};
use std::io::{BufRead, BufReader, Seek, SeekFrom};
use std::num::NonZeroUsize;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, LazyLock, Mutex};
use std::time::{Duration, Instant};

use lru::LruCache;
use seimei_proto::BoxFuture;
use serde::Deserialize;
use serde_json::{Map, Value, json};

use crate::sessions::{self, Live, OpenCall, Own, SendOutcome, SessionSource, Timeline};
use crate::transcripts::summary;
use crate::util::{as_text, chars, dev_ino, has_bytes, mtime, now, parse_rfc3339};
use crate::workers::Agent;

pub const KIND: &str = "agy";
pub const TITLE: &str = "Antigravity";
const BAND: i64 = 3;
const ASK: &str = "ask_question";
const RESULT: usize = 16000;
const USER_CHARS: usize = 16000;
const THOUGHT_CHARS: usize = 30000;
const ASSISTANT_CHARS: usize = 40000;
const TAIL: u64 = 16 << 20;
const BRIEF_TAIL: u64 = 512 << 10;
const PAGE_EVENTS: usize = 400;
const STEPS_KEEP: usize = 600;
const STEPS_CACHE_CAP: usize = 2;
const CACHE_CAP: usize = 64;
const CURSOR_STEPS_CAP: usize = 32;
const STEPS_CACHE_IDLE: Duration = Duration::from_secs(120);
const QUOTA_TIMEOUT: Duration = Duration::from_secs(20);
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

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
struct AgyToolCall {
    name: String,
    args: Value,
}
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
struct AgyMedia {
    mime_type: String,
    uri: String,
}
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
struct AgyStep {
    step_index: Option<u64>,
    #[serde(rename = "type")]
    kind: String,
    status: String,
    created_at: String,
    content: String,
    thinking: String,
    model: String,
    tool_calls: Vec<AgyToolCall>,
    media: Vec<AgyMedia>,
}

#[derive(Deserialize)]
struct QuotaResponse {
    command: QuotaCommand,
}
#[derive(Deserialize)]
struct QuotaCommand {
    data: QuotaData,
}
#[derive(Deserialize)]
struct QuotaData {
    #[serde(default)]
    groups: Vec<QuotaGroup>,
}
#[derive(Deserialize)]
struct QuotaGroup {
    #[serde(default)]
    name: String,
    #[serde(default)]
    buckets: Vec<QuotaBucket>,
}
#[derive(Deserialize)]
struct QuotaBucket {
    #[serde(default)]
    id: String,
    #[serde(default)]
    name: String,
    #[serde(default)]
    window: String,
    remaining_fraction: Option<f64>,
    #[serde(default)]
    reset_time: String,
}

#[derive(Clone, Default)]
struct CachedBrief {
    stamp: u64,
    len: u64,
    last_t: Option<f64>,
    status: String,
    brief: Value,
    model: Option<String>,
    settled_planner: Option<(u64, String)>,
}
impl CachedBrief {
    fn empty() -> Self {
        Self { status: "idle".into(), brief: brief(&[]), ..Self::default() }
    }
}

#[derive(Clone, Default)]
struct TranscriptCursor {
    dev: u64,
    ino: u64,
    byte_offset: u64,
    checkpoints: usize,
    context_used: i64,
    totals: BTreeMap<String, [u64; 3]>,
    step_totals: HashMap<u64, (String, [u64; 3])>,
    last_step_index: Option<u64>,
    recent_steps: VecDeque<StepUsage>,
    recent_truncated: bool,
}

impl TranscriptCursor {
    fn new(dev: u64, ino: u64) -> Self {
        Self { dev, ino, ..Self::default() }
    }

    fn ingest_line(&mut self, line: &[u8]) {
        match parse_planner_line(line) {
            Some(PlannerEvent::Checkpoint { .. }) => {
                self.checkpoints += 1;
                self.context_used = 0;
            }
            Some(PlannerEvent::Response { step_index, model, created_at, input, output, cache_read }) => {
                let mkey = if model.is_empty() { "agy".into() } else { model.clone() };
                if let Some(idx) = step_index
                    && let Some((prev_m, prev)) =
                        self.step_totals.insert(idx, (mkey.clone(), [input, output, cache_read]))
                    && let Some(pe) = self.totals.get_mut(&prev_m)
                {
                    for i in 0..3 {
                        pe[i] = pe[i].saturating_sub(prev[i]);
                    }
                }
                let e = self.totals.entry(mkey).or_insert([0; 3]);
                e[0] += input;
                e[1] += output;
                e[2] += cache_read;
                if input + cache_read > 0 {
                    self.context_used = (input + cache_read) as i64;
                }
                if let Some(step_index) = step_index {
                    self.last_step_index = Some(self.last_step_index.map_or(step_index, |p| p.max(step_index)));
                    let step =
                        StepUsage { step_index, input_tokens: input, cache_read_tokens: cache_read, model, created_at };
                    if self.recent_steps.back().is_some_and(|p| p.step_index == step_index) {
                        *self.recent_steps.back_mut().unwrap() = step;
                    } else {
                        if self.recent_steps.len() >= CURSOR_STEPS_CAP {
                            self.recent_steps.pop_front();
                            self.recent_truncated = true;
                        }
                        self.recent_steps.push_back(step);
                    }
                }
            }
            None => {}
        }
    }
}

#[derive(Default)]
struct CacheEntry {
    brief: Option<(Instant, CachedBrief)>,
    steps: Option<(Instant, u64, Arc<Vec<AgyStep>>)>,
    cursor: Option<(Instant, TranscriptCursor)>,
}

static SESSION_CACHE: LazyLock<Mutex<LruCache<PathBuf, CacheEntry>>> =
    LazyLock::new(|| Mutex::new(LruCache::new(NonZeroUsize::new(CACHE_CAP).unwrap())));

#[cfg(test)]
static BRIEF_READS: LazyLock<Mutex<HashMap<PathBuf, usize>>> = LazyLock::new(Default::default);
#[cfg(test)]
static STEPS_READS: LazyLock<Mutex<HashMap<PathBuf, usize>>> = LazyLock::new(Default::default);
#[cfg(test)]
static CURSOR_BYTES_READ: LazyLock<Mutex<HashMap<PathBuf, u64>>> = LazyLock::new(Default::default);

fn cache_entry<'a>(cache: &'a mut LruCache<PathBuf, CacheEntry>, path: &Path) -> &'a mut CacheEntry {
    if !cache.contains(path) {
        cache.put(path.to_path_buf(), CacheEntry::default());
    }
    cache.get_mut(path).unwrap()
}

pub fn evict_idle() {
    let mut cache = SESSION_CACHE.lock().unwrap();
    let mut empty = Vec::new();
    for (k, e) in cache.iter_mut() {
        if e.steps.as_ref().is_some_and(|(t, _, _)| t.elapsed() >= STEPS_CACHE_IDLE) {
            e.steps = None;
        }
        if e.brief.as_ref().is_some_and(|(t, _)| t.elapsed() >= STEPS_CACHE_IDLE) {
            e.brief = None;
        }
        if let Some((t, c)) = e.cursor.as_mut()
            && t.elapsed() >= STEPS_CACHE_IDLE
            && c.recent_steps.len() > 1
        {
            let keep = c.recent_steps.pop_back();
            c.recent_steps.clear();
            c.recent_steps.shrink_to_fit();
            if let Some(last) = keep {
                c.recent_steps.push_back(last);
            }
            c.recent_truncated = true;
        }
        if e.brief.is_none() && e.steps.is_none() && e.cursor.is_none() {
            empty.push(k.clone());
        }
    }
    for k in empty {
        cache.pop(&k);
    }
}

pub struct Source;
pub static SOURCE: Source = Source;
pub struct Held {
    pub pid: i64,
    pub root: PathBuf,
    pub sid: String,
}

fn is_agy(args: &[String]) -> bool {
    let first = args.first().and_then(|a| Path::new(a.trim()).file_name()).and_then(|n| n.to_str()).unwrap_or("");
    first == "agy" && !args.get(1).is_some_and(|a| SUBCOMMANDS.contains(&a.as_str()))
}

fn presence_session(path: &Path) -> Option<(PathBuf, String)> {
    let sid = path.file_name()?.to_str()?.strip_suffix(".lock")?;
    let presence = path.parent()?;
    if presence.file_name()? != "presence"
        || sid.is_empty()
        || !sid.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
    {
        return None;
    }
    Some((presence.parent()?.to_path_buf(), sid.into()))
}

pub fn held() -> Vec<Held> {
    sessions::scan_proc_fds(is_agy, |pid, links, out| {
        for link in links {
            if let Some((root, sid)) = presence_session(&link) {
                out.push(Held { pid, root, sid });
            }
        }
    })
}

pub fn key(sid: &str) -> i64 {
    sessions::synthetic_key(BAND, sid)
}
fn transcript_path(root: &Path, sid: &str) -> PathBuf {
    root.join("brain").join(sid).join(".system_generated/logs/transcript.jsonl")
}
fn view_transcript_path(root: &Path, sid: &str) -> PathBuf {
    let full = root.join("brain").join(sid).join(".system_generated/logs/transcript_full.jsonl");
    if full.exists() { full } else { transcript_path(root, sid) }
}

pub fn annotation_title(root: &Path, sid: &str) -> Option<String> {
    parse_pbtxt_title(&std::fs::read_to_string(root.join("annotations").join(format!("{sid}.pbtxt"))).ok()?)
}

fn parse_pbtxt_title(raw: &str) -> Option<String> {
    let rest = raw[raw.find("title:")? + 6..].trim_start().strip_prefix('"')?;
    let (mut out, mut esc) = (String::new(), false);
    for c in rest.chars() {
        if esc {
            out.push(match c {
                'n' => '\n',
                't' => '\t',
                o => o,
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

fn scan_file_lines(
    path: &Path,
    start: u64,
    skip_partial: bool,
    require_nl: bool,
    mut on_line: impl FnMut(&[u8], u64),
) -> Result<u64, String> {
    let mut file = std::fs::File::open(path).map_err(|e| format!("{}: {e}", path.display()))?;
    if start > 0 {
        file.seek(SeekFrom::Start(start)).map_err(|e| format!("{}: {e}", path.display()))?;
    }
    let (mut reader, mut buf, mut bytes) = (BufReader::new(file), Vec::new(), 0u64);
    if skip_partial {
        let _ = reader.read_until(b'\n', &mut buf);
    }
    loop {
        buf.clear();
        let n = reader.read_until(b'\n', &mut buf).map_err(|e| format!("{}: {e}", path.display()))?;
        if n == 0 {
            break;
        }
        bytes += n as u64;
        if require_nl && !buf.ends_with(b"\n") {
            break;
        }
        on_line(&buf, n as u64);
    }
    Ok(bytes)
}

fn read_steps_tail(path: &Path, tail: u64) -> Result<Vec<AgyStep>, String> {
    let len = std::fs::metadata(path).map_err(|e| format!("{}: {e}", path.display()))?.len();
    let (mut out, mut by_index): (Vec<AgyStep>, HashMap<u64, usize>) = (Vec::new(), HashMap::new());
    scan_file_lines(path, len.saturating_sub(tail), len > tail, false, |buf, _| {
        let Ok(step) = serde_json::from_slice::<AgyStep>(buf.trim_ascii()) else { return };
        if let Some(idx) = step.step_index {
            if let Some(&pos) = by_index.get(&idx) {
                out[pos] = step;
            } else {
                by_index.insert(idx, out.len());
                out.push(step);
            }
        } else {
            out.push(step);
        }
    })?;
    if out.len() > STEPS_KEEP {
        out.drain(..out.len() - STEPS_KEEP);
    }
    Ok(out)
}

fn read_steps_cached(path: &Path) -> Result<Arc<Vec<AgyStep>>, String> {
    let stamp = sessions::file_stamp(path);
    if stamp == 0 {
        if let Some(e) = SESSION_CACHE.lock().unwrap().get_mut(path) {
            e.steps = None;
        }
        return Ok(Arc::new(vec![]));
    }
    if let Some((t, s, steps)) = SESSION_CACHE.lock().unwrap().get_mut(path).and_then(|e| e.steps.as_mut())
        && *s == stamp
    {
        *t = Instant::now();
        return Ok(steps.clone());
    }
    #[cfg(test)]
    {
        *STEPS_READS.lock().unwrap().entry(path.to_path_buf()).or_default() += 1;
    }
    let steps = match read_steps_tail(path, TAIL) {
        Ok(s) => Arc::new(s),
        Err(_) if !path.exists() => return Ok(Arc::new(vec![])),
        Err(e) => return Err(e),
    };
    let mut cache = SESSION_CACHE.lock().unwrap();
    let active: Vec<_> = cache
        .iter()
        .filter_map(|(k, e)| (k != path).then(|| e.steps.as_ref().map(|(t, _, _)| (k.clone(), *t))).flatten())
        .collect();
    if active.len() >= STEPS_CACHE_CAP
        && let Some((old, _)) = active.into_iter().min_by_key(|(_, t)| *t)
        && let Some(e) = cache.get_mut(&old)
    {
        e.steps = None;
    }
    cache_entry(&mut cache, path).steps = Some((Instant::now(), stamp, steps.clone()));
    Ok(steps)
}

fn read_brief(path: &Path) -> Result<CachedBrief, String> {
    let stamp = sessions::file_stamp(path);
    if stamp == 0 {
        if let Some(e) = SESSION_CACHE.lock().unwrap().get_mut(path) {
            e.brief = None;
        }
        return Ok(CachedBrief::empty());
    }
    let prev = {
        let mut cache = SESSION_CACHE.lock().unwrap();
        if let Some((t, hit)) = cache.get_mut(path).and_then(|e| e.brief.as_mut()) {
            *t = Instant::now();
            if hit.stamp == stamp {
                return Ok(hit.clone());
            }
            Some(hit.clone())
        } else {
            None
        }
    };
    #[cfg(test)]
    {
        *BRIEF_READS.lock().unwrap().entry(path.to_path_buf()).or_default() += 1;
    }
    let len = std::fs::metadata(path).map(|m| m.len()).unwrap_or(0);
    let mut steps = read_steps_tail(path, BRIEF_TAIL)?;
    if len > BRIEF_TAIL && (steps.is_empty() || !steps.iter().any(|s| s.kind == "PLANNER_RESPONSE")) {
        steps = read_steps_tail(path, TAIL)?;
    }
    let last_t = steps.last().and_then(|s| parse_rfc3339(&s.created_at)).filter(|t| *t > 0.0);
    let (mut b, mut model) = (brief(&steps), steps.iter().rev().find(|s| !s.model.is_empty()).map(|s| s.model.clone()));
    if let Some(p) = prev.as_ref()
        && len >= p.len
    {
        if b["line"].as_str().unwrap_or("").is_empty() && !p.brief["line"].as_str().unwrap_or("").is_empty() {
            b["line"] = p.brief["line"].clone();
        }
        if model.is_none() {
            model = p.model.clone();
        }
    }
    let entry = CachedBrief {
        stamp,
        len,
        last_t,
        status: status(&steps),
        brief: b,
        model,
        settled_planner: settled_planner_of(&steps),
    };
    cache_entry(&mut SESSION_CACHE.lock().unwrap(), path).brief = Some((Instant::now(), entry.clone()));
    Ok(entry)
}

fn is_terminal(step: &AgyStep) -> bool {
    matches!(step.status.as_str(), "" | "DONE" | "ERROR" | "FAILED" | "CANCELLED" | "CANCELED" | "SKIPPED" | "INVALID")
}

fn first_open_step(steps: &[AgyStep]) -> Option<u64> {
    let last_turn = steps
        .iter()
        .rev()
        .find(|s| matches!(s.kind.as_str(), "PLANNER_RESPONSE" | "USER_INPUT"))
        .and_then(|s| s.step_index)
        .unwrap_or(0);
    steps.iter().filter(|s| !is_terminal(s)).filter_map(|s| s.step_index).filter(|&i| i >= last_turn).min()
}

fn user_text(raw: &str) -> String {
    if let Some(a) = raw.find("<USER_REQUEST>") {
        let after = &raw[a + "<USER_REQUEST>".len()..];
        return after.split("</USER_REQUEST>").next().unwrap_or(after).trim().into();
    }
    raw.split("<ADDITIONAL_METADATA>").next().unwrap_or(raw).trim().into()
}

fn media_attachments(step: &AgyStep) -> Vec<Value> {
    step.media
        .iter()
        .filter_map(|m| {
            let path = if m.uri.starts_with("file://") {
                url::Url::parse(&m.uri)
                    .ok()
                    .and_then(|u| u.to_file_path().ok())
                    .map(|p| p.to_string_lossy().into_owned())
                    .unwrap_or_else(|| m.uri.clone())
            } else {
                m.uri.clone()
            };
            if !path.starts_with('/') {
                return None;
            }
            let name = Path::new(&path).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            let ext = name.rsplit_once('.').map(|(_, e)| e.to_ascii_lowercase()).unwrap_or_default();
            let drawn = match m.mime_type.as_str() {
                "" => matches!(ext.as_str(), "png" | "jpg" | "jpeg" | "webp" | "gif"),
                mime => matches!(mime, "image/png" | "image/jpeg" | "image/webp" | "image/gif"),
            };
            let kind = match crate::uploads::kind(&name) {
                _ if drawn => "image",
                "image" => "file",
                "file" if m.mime_type.starts_with("audio/") => "audio",
                "file" if m.mime_type.starts_with("video/") => "video",
                "file" if m.mime_type == "application/pdf" => "pdf",
                k => k,
            };
            let mut a = json!({"path": path, "name": name, "kind": kind, "mime": m.mime_type});
            if let Ok(meta) = std::fs::metadata(&path) {
                a["size"] = json!(meta.len());
            }
            Some(a)
        })
        .collect()
}

fn unwrap_system(raw: &str) -> &str {
    let head = raw.find("</SYSTEM_MESSAGE>").map_or(raw, |e| &raw[..e]);
    head.rfind("<SYSTEM_MESSAGE>").map_or(head, |s| &head[s + "<SYSTEM_MESSAGE>".len()..]).trim()
}

fn task_message(raw: &str) -> Option<(String, String, bool)> {
    let body = unwrap_system(raw);
    if !body.starts_with("[Message]") {
        return None;
    }
    let task = body
        .split_whitespace()
        .find_map(|tok| tok.strip_prefix("sender="))?
        .rsplit('/')
        .next()
        .filter(|s| s.starts_with("task-"))?;
    let content = body.split_once("content=").map(|(_, c)| c.trim()).filter(|c| !c.is_empty())?;
    let error = content.contains("Command exited with code ") && !content.contains("Command exited with code 0.");
    let summary = match content.split("Command exited with code ").nth(1).and_then(|s| s.split('.').next()) {
        Some(code) => format!("{task} exited {code}"),
        None => format!("{task} finished"),
    };
    let text =
        if content.chars().count() <= RESULT { content.into() } else { format!("{}\n[...]", chars(content, RESULT)) };
    Some((summary, text, error))
}

fn decode_args(args: &Value) -> Value {
    let Some(obj) = args.as_object() else { return args.clone() };
    Value::Object(
        obj.iter()
            .map(|(k, v)| {
                let d = v
                    .as_str()
                    .filter(|s| s.starts_with('"') || s.starts_with('{') || s.starts_with('['))
                    .and_then(|s| serde_json::from_str(s).ok())
                    .unwrap_or_else(|| v.clone());
                (k.clone(), d)
            })
            .collect(),
    )
}

fn call_summary(args: &Value) -> String {
    [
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
    ]
    .iter()
    .find_map(|k| {
        args[k].as_str().map(str::trim).filter(|s| !s.is_empty()).map(|v| chars(v.lines().next().unwrap_or(""), 160))
    })
    .unwrap_or_else(|| summary(args))
}

fn step_secs(s: &AgyStep) -> f64 {
    parse_rfc3339(&s.created_at).unwrap_or(0.0)
}

fn open_calls(steps: &[AgyStep]) -> Vec<OpenCall> {
    let start =
        steps.iter().rposition(|s| matches!(s.kind.as_str(), "USER_INPUT" | "PLANNER_RESPONSE")).unwrap_or(steps.len());
    let mut open = VecDeque::new();
    for step in &steps[start..] {
        match step.kind.as_str() {
            "USER_INPUT" => open.clear(),
            "PLANNER_RESPONSE" => {
                open.clear();
                let (idx, since) = (step.step_index.unwrap_or(0), step_secs(step));
                for (i, tc) in step.tool_calls.iter().enumerate() {
                    let input = decode_args(&tc.args);
                    let what = call_summary(&input);
                    open.push_back(OpenCall {
                        id: format!("c{idx}:{i}"),
                        since,
                        ts: step.created_at.clone(),
                        is_ask: tc.name == ASK,
                        name: tc.name.clone(),
                        input,
                        what,
                    });
                }
            }
            "GENERIC" if is_terminal(step) => {
                open.pop_front();
            }
            _ => {}
        }
    }
    open.into_iter().collect()
}

fn status(steps: &[AgyStep]) -> String {
    let open = open_calls(steps);
    if open.iter().any(|c| c.is_ask) {
        return "waiting: question".into();
    }
    let Some(last) = steps.last() else { return "idle".into() };
    if last.status.contains("WAIT") {
        return "waiting: approval".into();
    }
    if matches!(last.status.as_str(), "ERROR" | "FAILED") || matches!(last.kind.as_str(), "ERROR" | "ERROR_MESSAGE") {
        let msg = chars(last.content.trim(), 160);
        return if msg.is_empty() { "failed".into() } else { format!("failed: {msg}") };
    }
    if matches!(last.status.as_str(), "CANCELLED" | "CANCELED") {
        return "idle".into();
    }
    if !open.is_empty() || !is_terminal(last) || matches!(last.kind.as_str(), "USER_INPUT" | "GENERIC") {
        "busy".into()
    } else {
        "idle".into()
    }
}

fn assistant_text(step: &AgyStep) -> Option<String> {
    (step.kind == "PLANNER_RESPONSE").then(|| step.content.trim()).filter(|t| !t.is_empty()).map(String::from)
}
fn brief(steps: &[AgyStep]) -> Value {
    sessions::outside_brief(&steps.iter().rev().find_map(assistant_text).unwrap_or_default(), &open_calls(steps))
}

fn live_row(sid: &str, name: String, status: String, since: f64, active: f64, cwd: String, rec: Value) -> Live {
    Live {
        name,
        pid: key(sid),
        session_id: sid.into(),
        status,
        since,
        active,
        cwd,
        kind: KIND.into(),
        rec,
        origin: String::new(),
        origin_pid: 0,
        view_pid: 0,
    }
}

fn row(h: &Held) -> Option<Live> {
    let path = view_transcript_path(&h.root, &h.sid);
    let (cached, fault) = match read_brief(&path) {
        Ok(c) => (c, None),
        Err(_) if !path.exists() => (CachedBrief::empty(), None),
        Err(e) => (CachedBrief::empty(), Some(e)),
    };
    let made = match mtime(&path) {
        m if m > 0.0 => m,
        _ => now(),
    };
    let active = cached.last_t.map_or(made, |t| t.max(made));
    let name = annotation_title(&h.root, &h.sid).unwrap_or_else(|| format!("agy {}", chars(&h.sid, 8)));
    let (mut rec, scr) = (cached.brief, crate::terminal::screen_of(h.pid));
    rec["agy"] =
        json!({"transcript": path, "holder": h.pid, "screen": scr, "inbox": sessions::inbox_path(KIND, &h.sid)});
    rec["reach"] = json!(crate::terminal::reachable(scr));
    if let Some(m) = cached.model {
        rec["model"] = json!(m);
    }
    let cwd = std::fs::read_link(format!("/proc/{}/cwd", h.pid)).map(|p| p.display().to_string()).unwrap_or_default();
    Some(live_row(
        &h.sid,
        name,
        fault.map_or(cached.status, |_| "Unavailable".into()),
        cached.last_t.unwrap_or(active),
        active,
        cwd,
        rec,
    ))
}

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

pub async fn send(row: &Live, text: &str) -> Result<(), String> {
    crate::terminal::type_plain(row.rec["agy"]["screen"].as_i64().ok_or("not an agy session")?, text, &[]).await
}
pub async fn stop(row: &Live) -> Result<(), String> {
    crate::terminal::interrupt(row.rec["agy"]["screen"].as_i64().ok_or("not an agy session")?, None).await
}
pub fn peek(row: &Live, count: usize) -> Result<Value, String> {
    Ok(read(&read_steps_cached(&transcript_of(row)?)?, count))
}

fn read(steps: &[AgyStep], count: usize) -> Value {
    let (mut users, mut texts) = (vec![], vec![]);
    for step in steps {
        if step.kind == "USER_INPUT" {
            let txt = user_text(&step.content);
            if !txt.is_empty() && !txt.starts_with("Reminder: work efficiently.") {
                users.push((step.created_at.clone(), txt));
            }
        } else if let Some(x) = assistant_text(step) {
            texts.push((step.created_at.clone(), x));
        }
    }
    sessions::peek_value(
        &users,
        &texts,
        open_calls(steps).into_iter().map(|c| (c.id, c.ts, c.name, c.input)).collect(),
        ASK,
        count,
    )
}

fn page_events(steps: &[AgyStep], from: Option<u64>) -> Vec<Value> {
    let (mut tl, mut open) = (Timeline::new(), VecDeque::new());
    for step in steps {
        let (idx, t, emit) =
            (step.step_index.unwrap_or(0), step_secs(step), from.is_none_or(|f| step.step_index.unwrap_or(0) >= f));
        match step.kind.as_str() {
            "USER_INPUT" => {
                open.clear();
                let (txt, files) = (user_text(&step.content), if emit { media_attachments(step) } else { vec![] });
                if emit && (!txt.is_empty() || !files.is_empty()) && !txt.starts_with("Reminder: work efficiently.") {
                    tl.user(format!("u{idx}"), chars(&txt, USER_CHARS), t, Some(files));
                }
            }
            "PLANNER_RESPONSE" => {
                open.clear();
                if emit && !step.thinking.trim().is_empty() {
                    tl.msg(format!("t{idx}"), "reasoning", chars(step.thinking.trim(), THOUGHT_CHARS), t);
                }
                if let Some(x) = assistant_text(step)
                    && emit
                {
                    tl.msg(format!("a{idx}"), "assistant", chars(&x, ASSISTANT_CHARS), t);
                }
                for (i, tc) in step.tool_calls.iter().enumerate() {
                    let tid = format!("c{idx}:{i}");
                    open.push_back(tid.clone());
                    if emit {
                        let args = decode_args(&tc.args);
                        tl.tool(tid.clone(), tid, &tc.name, &args, call_summary(&args), t);
                    }
                }
            }
            "GENERIC" if is_terminal(step) => {
                let paired = open.pop_front();
                if emit {
                    let text = if step.content.chars().count() <= RESULT {
                        step.content.clone()
                    } else {
                        format!("{}\n[...]", chars(&step.content, RESULT))
                    };
                    let error = matches!(step.status.as_str(), "ERROR" | "INVALID")
                        || text.contains("Command exited with code ") && !text.contains("Command exited with code 0.");
                    let tid = paired.unwrap_or_else(|| {
                        let id = format!("g{idx}");
                        tl.tool(
                            id.clone(),
                            id.clone(),
                            "output",
                            &Value::Null,
                            chars(text.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or(""), 160),
                            t,
                        );
                        id
                    });
                    tl.result(format!("r:{tid}"), tid, text, error, t);
                }
            }
            "CHECKPOINT" if emit => tl.msg(format!("k{idx}"), "system", "Context compacted".into(), t),
            "SYSTEM_MESSAGE" if emit => {
                if let Some((sum, text, error)) = task_message(&step.content) {
                    let id = format!("m{idx}");
                    tl.tool(id.clone(), id.clone(), "output", &Value::Null, sum, t);
                    tl.result(format!("r:{id}"), id, text, error, t);
                } else {
                    let s = unwrap_system(&step.content);
                    if !s.is_empty() && !s.starts_with("Reminder: work efficiently.") && !s.starts_with("[Message]") {
                        tl.msg(format!("s{idx}"), "system", chars(s, 4000), t);
                    }
                }
            }
            "ERROR" | "ERROR_MESSAGE" if emit => {
                tl.msg(format!("e{idx}"), "system", format!("Failed: {}", chars(&step.content, 300)), t)
            }
            _ => {}
        }
    }
    tl.events
}

pub fn timeline(row: &Live, from: Option<u64>) -> Result<Value, String> {
    Ok(timeline_from_steps(&read_steps_cached(&transcript_of(row)?)?, from))
}

fn timeline_from_steps(steps: &[AgyStep], from: Option<u64>) -> Value {
    let end = steps.iter().filter_map(|s| s.step_index).max().map_or(0, |n| n + 1);
    let next = first_open_step(steps).unwrap_or(end).max(from.unwrap_or(0));
    let reset = from.is_some_and(|f| steps.first().and_then(|s| s.step_index).is_some_and(|first| first > f));
    Timeline { events: page_events(steps, if reset { None } else { from }) }.finish(next, reset, PAGE_EVENTS)
}

impl SessionSource for Source {
    fn kind(&self) -> &'static str {
        KIND
    }
    fn app(&self) -> &'static str {
        TITLE
    }
    fn key_band(&self) -> i64 {
        BAND
    }
    fn scan(&self, own: &Own) -> Vec<Live> {
        live(own)
    }
    fn inbox_rows(&self, own: &Own) -> Vec<Live> {
        held().into_iter().filter(|h| !own.contains_key(&h.sid)).map(|h| {
            let rec = json!({"agy": {"holder": h.pid, "screen": crate::terminal::screen_of(h.pid), "inbox": sessions::inbox_path(KIND, &h.sid)}});
            live_row(&h.sid, h.sid.clone(), String::new(), 0.0, 0.0, String::new(), rec)
        }).collect()
    }
    fn holder_pid(&self, row: &Live) -> Option<i64> {
        row.rec["agy"]["holder"].as_i64()
    }
    fn pid_text(&self, row: &Live) -> String {
        format!("agy pid {}", as_text(&row.rec["agy"]["holder"]))
    }
    fn peek(&self, row: &Live, count: usize) -> Result<Value, String> {
        peek(row, count)
    }
    fn page(&self, row: &Live, from: Option<u64>) -> Result<(Value, Value), String> {
        let steps = read_steps_cached(&transcript_of(row)?)?;
        Ok((timeline_from_steps(&steps, from), brief(&steps)))
    }
    fn send(&self, row: &Live, text: &str) -> BoxFuture<Result<SendOutcome, String>> {
        let (row, text) = (row.clone(), text.to_string());
        Box::pin(async move {
            send(&row, &text).await?;
            Ok(SendOutcome { via: None, note: None })
        })
    }
    fn stop(&self, row: &Live) -> BoxFuture<Result<(), String>> {
        let row = row.clone();
        Box::pin(async move { stop(&row).await })
    }
    fn fingerprint(&self, row: &Live, _tick: u64) -> Option<u64> {
        let base = row.rec["agy"]["transcript"].as_str().map(Path::new)?;
        Some(sessions::mix_stamps(&[
            sessions::file_stamp(&base.with_file_name("transcript.jsonl")),
            sessions::file_stamp(&base.with_file_name("transcript_full.jsonl")),
        ]))
    }
    fn agent(&self, agents: &BTreeMap<String, Agent>) -> Result<String, String> {
        agents
            .iter()
            .find(|(_, a)| a.protocol == "acp" && is_binary(Path::new(&a.command)))
            .map(|(n, _)| n.clone())
            .ok_or_else(|| "Antigravity is not configured in server settings".into())
    }
}

pub fn resume_argv(agent: &Agent, sid: &str) -> Option<Vec<String>> {
    is_binary(Path::new(&agent.command)).then(|| vec![agent.command.clone(), "--conversation".into(), sid.into()])
}

#[derive(Clone, Debug)]
pub struct QuotaPoll {
    pub command: PathBuf,
    pub env: Vec<(String, String)>,
    pub primary_model: String,
}

pub fn is_binary(program: &Path) -> bool {
    program.file_name().and_then(|n| n.to_str()) == Some("agy")
}

pub fn default_root() -> PathBuf {
    match std::env::var("ANTIGRAVITY_APP_DATA_DIR") {
        Ok(dir) if !dir.is_empty() => PathBuf::from(crate::paths::expand(&dir)),
        _ => PathBuf::from(crate::paths::expand("~/.gemini/antigravity-cli")),
    }
}

pub fn quota_config(
    disp_harness: &str,
    disp_model: &str,
    worker_harness: Option<&str>,
    agents: &BTreeMap<String, Agent>,
) -> Option<QuotaPoll> {
    for h in [Some(disp_harness), worker_harness].into_iter().flatten() {
        let Some(agent) = agents.get(crate::harness::canonical_id(h)) else { continue };
        let command = PathBuf::from(&agent.command);
        if is_binary(&command) {
            let primary_model =
                if !disp_model.is_empty() { disp_model.into() } else { agent.model.clone().unwrap_or_default() };
            return Some(QuotaPoll { command, env: agent.env.clone(), primary_model });
        }
    }
    None
}

pub fn parse_quota(raw: &Value, primary_model: &str) -> Option<(Map<String, Value>, String)> {
    let groups = serde_json::from_value::<QuotaResponse>(raw.clone()).ok()?.command.data.groups;
    if groups.is_empty() {
        return None;
    }
    let want_gem = primary_model.is_empty() || primary_model.to_ascii_lowercase().starts_with("gemini");
    let primary_idx = groups
        .iter()
        .position(|g| {
            (g.buckets.iter().any(|b| b.id.starts_with("gemini-")) || g.name.to_ascii_lowercase().contains("gemini"))
                == want_gem
        })
        .unwrap_or(0);
    let (mut windows, mut rejected) = (Map::new(), false);
    for idx in std::iter::once(primary_idx).chain((0..groups.len()).filter(|&i| i != primary_idx)) {
        let (g, is_primary) = (&groups[idx], idx == primary_idx);
        let gname = g.name.trim();
        let short = gname
            .strip_suffix(" Models")
            .or_else(|| gname.strip_suffix(" models"))
            .unwrap_or(gname)
            .replace(" and ", " & ");
        let mut buckets: Vec<&QuotaBucket> = g.buckets.iter().collect();
        buckets.sort_by_key(|b| match b.window.as_str() {
            "5h" => 0u8,
            "weekly" => 1,
            _ => 2,
        });
        for b in buckets {
            let Some(rem) = b.remaining_fraction.map(|r| r.clamp(0.0, 1.0)) else { continue };
            let key = match (is_primary, b.window.as_str()) {
                (true, "5h") => "five_hour".into(),
                (true, "weekly") => "seven_day".into(),
                _ if !b.id.is_empty() => b.id.clone(),
                _ => format!("{short}-{}", b.window),
            };
            let wt = match b.window.as_str() {
                "5h" => "5-hour",
                "weekly" => {
                    if short.is_empty() {
                        "Weekly"
                    } else {
                        "weekly"
                    }
                }
                _ if !b.name.is_empty() => &b.name,
                o => o,
            };
            let label = if short.is_empty() { wt.into() } else { format!("{short} {wt}") };
            rejected |= is_primary && rem <= 0.0;
            windows.insert(key, json!({"label": label, "group": gname, "window": b.window, "utilization": (1.0 - rem).clamp(0.0, 1.0), "remaining": rem, "resets_at": parse_rfc3339(&b.reset_time).filter(|&t| t > 0.0)}));
        }
    }
    (!windows.is_empty()).then(|| (windows, if rejected { "rejected".into() } else { "allowed".into() }))
}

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
        return Err(format!(
            "agy /usage failed: {}",
            String::from_utf8_lossy(&out.stderr).trim().lines().last().unwrap_or("non-zero exit")
        ));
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

#[derive(Deserialize)]
struct PlannerLine<'a> {
    #[serde(rename = "type", default)]
    kind: Option<&'a str>,
    #[serde(default)]
    step_index: Option<u64>,
    #[serde(default)]
    model: Option<String>,
    #[serde(default)]
    created_at: Option<String>,
    #[serde(default)]
    input_tokens: Option<i64>,
    #[serde(default)]
    output_tokens: Option<i64>,
    #[serde(default)]
    cache_read_tokens: Option<i64>,
}

pub(crate) enum PlannerEvent {
    Checkpoint { step_index: Option<u64> },
    Response { step_index: Option<u64>, model: String, created_at: String, input: u64, output: u64, cache_read: u64 },
}

pub(crate) fn parse_planner_line(line: &[u8]) -> Option<PlannerEvent> {
    if !has_bytes(line, b"\"PLANNER_RESPONSE\"") && !has_bytes(line, b"\"CHECKPOINT\"") {
        return None;
    }
    let v = serde_json::from_slice::<PlannerLine>(line.trim_ascii()).ok()?;
    match v.kind {
        Some("CHECKPOINT") => Some(PlannerEvent::Checkpoint { step_index: v.step_index }),
        Some("PLANNER_RESPONSE") => {
            let (input, output, cache_read) = (
                v.input_tokens.unwrap_or(0).max(0) as u64,
                v.output_tokens.unwrap_or(0).max(0) as u64,
                v.cache_read_tokens.unwrap_or(0).max(0) as u64,
            );
            (input + output + cache_read > 0).then(|| PlannerEvent::Response {
                step_index: v.step_index,
                model: v.model.unwrap_or_default(),
                created_at: v.created_at.unwrap_or_default(),
                input,
                output,
                cache_read,
            })
        }
        _ => None,
    }
}

fn cursor_update(path: &Path) -> Option<TranscriptCursor> {
    let meta = std::fs::metadata(path).ok()?;
    let ((dev, ino), len) = (dev_ino(&meta), meta.len());
    let (mut cursor, mut reset) = {
        let mut cache = SESSION_CACHE.lock().unwrap();
        if let Some((t, hit)) = cache.get_mut(path).and_then(|e| e.cursor.as_mut())
            && hit.dev == dev
            && hit.ino == ino
        {
            *t = Instant::now();
            if len == hit.byte_offset {
                return Some(hit.clone());
            }
            if len > hit.byte_offset { (hit.clone(), false) } else { (TranscriptCursor::new(dev, ino), true) }
        } else {
            (TranscriptCursor::new(dev, ino), true)
        }
    };
    if let Ok(fm) = std::fs::metadata(path)
        && dev_ino(&fm) != (cursor.dev, cursor.ino)
    {
        let (d, i) = dev_ino(&fm);
        cursor = TranscriptCursor::new(d, i);
        reset = true;
    }
    let bytes = scan_file_lines(path, cursor.byte_offset, false, true, |buf, n| {
        cursor.byte_offset += n;
        cursor.ingest_line(buf);
    })
    .ok()?;
    #[cfg(test)]
    {
        *CURSOR_BYTES_READ.lock().unwrap().entry(path.to_path_buf()).or_default() += bytes;
    }
    let _ = bytes;
    let mut cache = SESSION_CACHE.lock().unwrap();
    if !reset
        && let Some((_, ex)) = cache.peek(path).and_then(|e| e.cursor.as_ref())
        && ex.dev == cursor.dev
        && ex.ino == cursor.ino
        && ex.byte_offset > cursor.byte_offset
    {
        return Some(ex.clone());
    }
    cache_entry(&mut cache, path).cursor = Some((Instant::now(), cursor.clone()));
    Some(cursor)
}

fn cursor_for(root: Option<&Path>, sid: &str) -> Option<TranscriptCursor> {
    (!sid.is_empty())
        .then(|| cursor_update(&transcript_path(&root.map(Path::to_path_buf).unwrap_or_else(default_root), sid)))
        .flatten()
}

fn settled_planner_of(steps: &[AgyStep]) -> Option<(u64, String)> {
    let last = steps.last()?;
    if last.kind != "PLANNER_RESPONSE"
        || last.status != "DONE"
        || !last.tool_calls.is_empty()
        || !open_calls(steps).is_empty()
    {
        return None;
    }
    let head: String = last.content.trim().chars().take(200).collect();
    (!head.is_empty()).then_some((last.step_index?, head))
}

fn brief_settled(root: Option<&Path>, sid: &str) -> Option<(u64, String)> {
    (!sid.is_empty())
        .then(|| {
            read_brief(&view_transcript_path(&root.map(Path::to_path_buf).unwrap_or_else(default_root), sid))
                .ok()?
                .settled_planner
        })
        .flatten()
}

pub fn settled_planner_step(root: Option<&Path>, sid: &str, reply: &str) -> Option<u64> {
    let want: String = reply.trim().chars().take(200).collect();
    if want.is_empty() {
        return None;
    }
    let (idx, got) = brief_settled(root, sid)?;
    (got == want).then_some(idx)
}

pub fn last_settled_planner_step(root: Option<&Path>, sid: &str) -> Option<u64> {
    brief_settled(root, sid).map(|(i, _)| i)
}

pub fn checkpoint_count(root: Option<&Path>, sid: &str) -> usize {
    cursor_for(root, sid).map_or(0, |c| c.checkpoints)
}
pub fn context_used(root: Option<&Path>, sid: &str) -> i64 {
    cursor_for(root, sid).map_or(0, |c| c.context_used)
}

pub fn session_usage(root: Option<&Path>, sid: &str) -> Option<Value> {
    let c = cursor_for(root, sid)?;
    (!c.totals.is_empty()).then(|| Value::Object(
        c.totals.into_iter().map(|(m, [i, o, cr])| (m, json!({"inputTokens": i, "outputTokens": o, "cacheReadInputTokens": cr, "cacheCreationInputTokens": 0}))).collect()
    ))
}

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

pub fn read_step_usage(root: Option<&Path>, sid: &str, after_step: Option<u64>) -> Vec<StepUsage> {
    let Some(c) = cursor_for(root, sid) else { return vec![] };
    if c.recent_steps.is_empty() {
        return vec![];
    }
    if let Some(after) = after_step {
        if c.last_step_index.is_none_or(|last| last <= after) {
            return vec![];
        }
        if !c.recent_truncated || c.recent_steps.front().is_some_and(|f| f.step_index <= after) {
            return c.recent_steps.into_iter().filter(|s| s.step_index > after).collect();
        }
    } else if !c.recent_truncated {
        return c.recent_steps.into_iter().collect();
    }
    let path = transcript_path(&root.map(Path::to_path_buf).unwrap_or_else(default_root), sid);
    let mut out: Vec<StepUsage> = vec![];
    let _ = scan_file_lines(&path, 0, false, true, |buf, _| {
        let Some(PlannerEvent::Response {
            step_index: Some(step_index),
            model,
            created_at,
            input: input_tokens,
            cache_read: cache_read_tokens,
            ..
        }) = parse_planner_line(buf)
        else {
            return;
        };
        if after_step.is_some_and(|last| step_index <= last) {
            return;
        }
        let step = StepUsage { step_index, input_tokens, cache_read_tokens, model, created_at };
        if out.last().is_some_and(|p| p.step_index == step_index) {
            *out.last_mut().unwrap() = step;
        } else {
            out.push(step);
        }
    });
    out
}

pub fn cache_invalidation_notice(
    prev: &StepUsage,
    cur: &StepUsage,
    next: Option<&StepUsage>,
    prior_totals: &[u64],
) -> Option<String> {
    let (prev_total, cur_total) =
        (prev.input_tokens + prev.cache_read_tokens, cur.input_tokens + cur.cache_read_tokens);
    if cur_total * 2 < prev_total
        || prev_total <= 15_000
        || prev_total.saturating_sub(cur.cache_read_tokens) <= 2049
        || cur.cache_read_tokens >= (prev_total as f64 * 0.75) as u64
        || cur.input_tokens <= 10_000
    {
        return None;
    }
    let mut details = vec![format!("{} uncached", crate::usage::k(cur.input_tokens as f64))];
    let (tp, tc) = (parse_rfc3339(&prev.created_at).unwrap_or(0.0), parse_rfc3339(&cur.created_at).unwrap_or(0.0));
    let gap = (tp > 0.0 && tc >= tp).then_some(tc - tp);
    if let Some(g) = gap {
        let s = g.round().max(0.0) as i64;
        let fmt = if s >= 3600 {
            format!("{} h {:02} min", s / 3600, (s % 3600) / 60)
        } else if s >= 60 {
            format!("{} min", s / 60)
        } else {
            format!("{s} s")
        };
        details.push(format!("{fmt} gap"));
    }
    let model_changed = !prev.model.is_empty() && !cur.model.is_empty() && prev.model != cur.model;
    if model_changed {
        details.push(format!("model {} -> {}", prev.model, cur.model));
    }
    let prefix_shrank = !model_changed && cur_total.saturating_add(2049) < prev_total;
    if prefix_shrank {
        details.push("prefix shrank".into());
    } else if !model_changed && gap.is_some_and(|g| g >= 300.0) {
        details.push("idle expiry".into());
    }
    let rebounds = next.is_some_and(|n| {
        (cur.model.is_empty() || n.model.is_empty() || cur.model == n.model)
            && n.cache_read_tokens >= prev_total.saturating_sub(2049)
    });
    let low_tol = if rebounds { 2049 } else { 4 };
    let stale_replica = !model_changed
        && !prefix_shrank
        && gap.is_none_or(|g| g < 300.0)
        && cur.cache_read_tokens >= 1_024
        && prior_totals.iter().any(|&pt| {
            cur.cache_read_tokens >= pt.saturating_sub(low_tol) && cur.cache_read_tokens <= pt.saturating_add(3)
        });
    if stale_replica {
        details.push("stale replica".into());
    } else if !model_changed && !prefix_shrank && gap.is_some_and(|g| g < 300.0) && rebounds {
        details.push("temporary upstream miss".into());
    }
    Some(format!(
        "Prompt cache reset: {} to {} cached ({}).",
        crate::usage::k(prev_total as f64),
        crate::usage::k(cur.cache_read_tokens as f64),
        details.join(", ")
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mk_steps(raw: &[Value]) -> Vec<AgyStep> {
        raw.iter().map(|v| serde_json::from_value(v.clone()).unwrap()).collect()
    }

    fn test_row(sid: &str, path: &Path) -> Live {
        live_row(sid, "agy".into(), "busy".into(), 0.0, 0.0, "/tmp".into(), json!({"agy": {"transcript": path}}))
    }

    #[test]
    fn process_agent_presence_key_and_title_helpers() {
        let args = |a: &[&str]| a.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert!(is_agy(&args(&["agy"])) && is_agy(&args(&["/home/u/.local/bin/agy", "--continue"])));
        assert!(!is_agy(&args(&["/home/u/.local/bin/agy", "acp"])) && !is_agy(&args(&["vim", "agy"])));

        let agent = |c: &str, p: &str| Agent { command: c.into(), protocol: p.into(), ..Agent::default() };
        let mut agents = BTreeMap::from([("codex".to_string(), agent("codex", "codex"))]);
        assert!(SOURCE.agent(&agents).is_err());
        agents.insert("gem".into(), agent("/home/u/.local/bin/agy", "acp"));
        assert_eq!(SOURCE.agent(&agents), Ok("gem".into()));
        assert_eq!(
            resume_argv(&agents["gem"], "c0ffee").unwrap(),
            ["/home/u/.local/bin/agy", "--conversation", "c0ffee"]
        );
        assert!(resume_argv(&agents["codex"], "c0ffee").is_none());

        assert_eq!(
            presence_session(Path::new("/h/presence/b09262f6-c555.lock")),
            Some((PathBuf::from("/h"), "b09262f6-c555".into()))
        );
        assert_eq!(presence_session(Path::new("/h/other/b09262f6.lock")), None);

        let k = key("b09262f6-c555-4097-9504-82052424fd98");
        assert!(sessions::in_key_band(BAND, k) && !crate::dsh_web::is_key(k) && !crate::vibe::is_key(k));
        assert_eq!(parse_pbtxt_title("title:\"Say \\\"hi\\\"\""), Some("Say \"hi\"".into()));
        assert_eq!(
            user_text("<USER_REQUEST>\nhello world\n</USER_REQUEST>\n<ADDITIONAL_METADATA>\nnow"),
            "hello world"
        );
    }

    #[test]
    fn peek_brief_page_and_ask_question() {
        let steps = mk_steps(&[
            json!({"step_index": 0, "type": "USER_INPUT", "status": "DONE", "created_at": "2026-11-28T12:00:00Z", "content": "<USER_REQUEST>\nhi\n</USER_REQUEST>"}),
            json!({"step_index": 1, "type": "PLANNER_RESPONSE", "status": "DONE", "created_at": "2026-11-28T12:00:01Z", "thinking": "checking", "tool_calls": [{"name": "run_command", "args": {"CommandLine": "\"echo ok\""}}]}),
            json!({"step_index": 2, "type": "GENERIC", "status": "DONE", "created_at": "2026-11-28T12:00:02Z", "content": "Command exited with code 0.\nok"}),
            json!({"step_index": 3, "type": "PLANNER_RESPONSE", "status": "DONE", "created_at": "2026-11-28T12:00:03Z", "content": "## All set\nDone."}),
        ]);
        assert_eq!(status(&steps), "idle");
        assert_eq!(read(&steps, 3)["user"], json!([["2026-11-28T12:00:00Z", "hi"]]));
        assert_eq!(brief(&steps)["line"], "All set");
        let kinds: Vec<String> = page_events(&steps, None).iter().map(|e| as_text(&e["type"])).collect();
        assert_eq!(kinds, ["user", "reasoning", "tool", "tool_result", "assistant"]);
        let tail = page_events(&steps, Some(2));
        assert_eq!((tail[0]["type"].as_str(), tail[0]["tool_id"].as_str()), (Some("tool_result"), Some("c1:0")));

        let ask = mk_steps(&[
            json!({"step_index": 0, "type": "PLANNER_RESPONSE", "status": "DONE", "tool_calls": [{"name": "ask_question", "args": {"questions": "[{\"question\":\"Tea?\",\"options\":[\"Green\"]}]"}}]}),
        ]);
        assert_eq!(status(&ask), "waiting: question");
        assert_eq!(brief(&ask)["ask"]["questions"][0]["question"], "Tea?");
    }

    #[test]
    fn quota_json_maps_primary_group_to_five_hour_and_weekly() {
        let raw = json!({
            "command": {"data": {"groups": [
                {"name": "Gemini Models", "buckets": [
                    {"id": "gemini-weekly", "window": "weekly", "remaining_fraction": 0.9844682812690735, "reset_time": "2026-12-05T12:16:44Z"},
                    {"id": "gemini-5h", "window": "5h", "remaining_fraction": 0.943609893321991, "reset_time": "2026-11-28T17:16:44Z"}
                ]},
                {"name": "Third-party and GPT models", "buckets": [
                    {"id": "3p-weekly", "window": "weekly", "remaining_fraction": 1, "reset_time": "1970-01-01T00:00:00Z"},
                    {"id": "3p-5h", "window": "5h", "remaining_fraction": 1, "reset_time": "1970-01-01T00:00:00Z"}
                ]}
            ]}}
        });
        let (w, st) = parse_quota(&raw, "gemini-4-neon-high").unwrap();
        assert_eq!(st, "allowed");
        assert_eq!(w.keys().collect::<Vec<_>>(), ["five_hour", "seven_day", "3p-5h", "3p-weekly"]);
        assert_eq!(w["five_hour"]["label"], "Gemini 5-hour");
        assert!((w["five_hour"]["utilization"].as_f64().unwrap() - 0.056390106678009).abs() < 1e-12);
        let (other, _) = parse_quota(&raw, "gpt-oss-120b-medium").unwrap();
        assert_eq!(other["five_hour"]["label"], "Third-party & GPT 5-hour");
    }

    #[test]
    fn cache_invalidation_classifies_busts_expiry_shrink_and_replicas() {
        let st = |idx, inp, cache, model: &str, ts: &str| StepUsage {
            step_index: idx,
            input_tokens: inp,
            cache_read_tokens: cache,
            model: model.into(),
            created_at: ts.into(),
        };
        assert_eq!(
            cache_invalidation_notice(
                &st(1, 10_000, 90_000, "g", "2026-11-28T12:00:00Z"),
                &st(2, 1_000, 100_000, "g", "2026-11-28T12:00:10Z"),
                None,
                &[]
            ),
            None
        );
        assert_eq!(
            cache_invalidation_notice(
                &st(3, 1_000, 109_000, "g", "2026-11-28T12:00:20Z"),
                &st(4, 20_000, 0, "g", "2026-11-28T12:00:30Z"),
                None,
                &[]
            ),
            None
        );
        assert_eq!(
            cache_invalidation_notice(
                &st(4, 1_000, 109_000, "g", "2026-11-28T12:00:00Z"),
                &st(5, 110_000, 0, "g", "2026-11-28T12:07:00Z"),
                None,
                &[]
            )
            .as_deref(),
            Some("Prompt cache reset: 110k to 0 cached (110k uncached, 7 min gap, idle expiry).")
        );
        let p = st(10, 2_000, 108_000, "g", "2026-11-28T12:00:00Z");
        let c = st(11, 101_000, 49_000, "g", "2026-11-28T12:04:59Z");
        let n = st(12, 1_000, 150_000, "g", "2026-11-28T12:05:10Z");
        assert!(cache_invalidation_notice(&p, &c, Some(&n), &[]).unwrap().contains("temporary upstream miss"));
        assert!(cache_invalidation_notice(&p, &c, None, &[49_004, 110_000]).unwrap().contains("stale replica"));
        let p_sh = st(20, 1_273, 48_000, "g", "2026-11-28T07:52:20Z");
        let c_sh = st(21, 33_136, 0, "g", "2026-11-28T08:02:20Z");
        assert!(cache_invalidation_notice(&p_sh, &c_sh, None, &[]).unwrap().contains("prefix shrank"));
    }

    #[test]
    fn page_events_system_checkpoint_media_and_timeline_bounds() {
        let dir = std::env::temp_dir().join(format!("seimei-agy-ev-{}", crate::util::uuid4()));
        std::fs::create_dir_all(&dir).unwrap();
        let pic = dir.join("uploaded_media_1.jpg");
        std::fs::write(&pic, b"jpeg").unwrap();
        let steps = mk_steps(&[
            json!({"step_index": 0, "type": "USER_INPUT", "status": "DONE", "content": "<USER_REQUEST>\nlook\n</USER_REQUEST>", "media": [{"mime_type": "image/jpeg", "uri": pic}]}),
            json!({"step_index": 1, "type": "SYSTEM_MESSAGE", "status": "DONE", "content": "<SYSTEM_MESSAGE>\nReminder: work efficiently.\n</SYSTEM_MESSAGE>"}),
            json!({"step_index": 2, "type": "SYSTEM_MESSAGE", "status": "DONE", "content": "<SYSTEM_MESSAGE>\n[Message] sender=sid/task-42 content=Command exited with code 0.\nok\n</SYSTEM_MESSAGE>"}),
            json!({"step_index": 3, "type": "CHECKPOINT"}),
            json!({"step_index": 4, "type": "GENERIC", "status": "DONE", "content": "x".repeat(10_000)}),
            json!({"step_index": 5, "type": "PLANNER_RESPONSE", "status": "DONE", "content": "r".repeat(25_000), "tool_calls": [{"name": "run_command", "args": {"CommandLine": "\"echo one\\necho two\""}}]}),
        ]);
        let evs = page_events(&steps, None);
        assert_eq!(evs[0]["attachments"][0]["kind"], "image");
        assert_eq!(evs[1]["summary"], "task-42 exited 0");
        assert_eq!(evs[3]["text"], "Context compacted");
        assert_eq!(evs[5]["text"].as_str().unwrap().len(), 10_000);
        assert_eq!(evs[6]["text"].as_str().unwrap().len(), 25_000);
        assert_eq!(evs[7]["command"], "echo one\necho two");

        let many = mk_steps(&(0..(PAGE_EVENTS as u64 + 20)).map(|i| json!({"step_index": i, "type": "PLANNER_RESPONSE", "status": "DONE", "content": format!("m{i}")})).collect::<Vec<_>>());
        let capped = timeline_from_steps(&many, Some(0));
        assert_eq!((capped["events"].as_array().unwrap().len(), capped["reset"].as_bool()), (PAGE_EVENTS, Some(true)));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn caches_timeline_and_incremental_cursor_work_end_to_end() {
        use std::io::Write;
        let dir = std::env::temp_dir().join(format!("seimei-agy-e2e-{}", crate::util::uuid4()));
        let sid = "s-e2e";
        let path = transcript_path(&dir, sid);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let row = test_row(sid, &path);

        let l1 = json!({"step_index": 0, "type": "USER_INPUT", "status": "DONE", "created_at": "2026-11-28T12:00:00Z", "content": "hi"}).to_string() + "\n";
        let l2 = json!({"step_index": 1, "type": "PLANNER_RESPONSE", "status": "RUNNING", "model": "gemini-4-neon-high", "created_at": "2026-11-28T12:00:01Z", "thinking": "draft", "content": "part", "input_tokens": 1000, "cache_read_tokens": 500, "output_tokens": 50}).to_string() + "\n";
        std::fs::write(&path, format!("{l1}{l2}")).unwrap();

        let (tl1, _) = SOURCE.page(&row, None).unwrap();
        assert_eq!(tl1["next"], json!(1));
        let r1 = *STEPS_READS.lock().unwrap().get(&path).unwrap_or(&0);
        let _ = SOURCE.page(&row, tl1["next"].as_u64()).unwrap();
        assert_eq!(*STEPS_READS.lock().unwrap().get(&path).unwrap_or(&0), r1);

        let b1 = read_brief(&path).unwrap();
        let br1 = *BRIEF_READS.lock().unwrap().get(&path).unwrap_or(&0);
        let _ = read_brief(&path).unwrap();
        assert_eq!(*BRIEF_READS.lock().unwrap().get(&path).unwrap_or(&0), br1);
        assert_eq!(b1.model.as_deref(), Some("gemini-4-neon-high"));

        assert_eq!(context_used(Some(&dir), sid), 1500);
        assert_eq!(checkpoint_count(Some(&dir), sid), 0);
        let bytes1 = *CURSOR_BYTES_READ.lock().unwrap().get(&path).unwrap_or(&0);
        assert_eq!(session_usage(Some(&dir), sid).unwrap()["gemini-4-neon-high"]["inputTokens"], 1000);
        assert_eq!(*CURSOR_BYTES_READ.lock().unwrap().get(&path).unwrap_or(&0), bytes1);

        // Re-emitting step_index 1 must replace rather than double-count its tokens.
        let l2_done = json!({"step_index": 1, "type": "PLANNER_RESPONSE", "status": "DONE", "model": "gemini-4-neon-high", "input_tokens": 1000, "cache_read_tokens": 500, "output_tokens": 60, "content": "part"}).to_string() + "\n";
        std::fs::OpenOptions::new().append(true).open(&path).unwrap().write_all(l2_done.as_bytes()).unwrap();
        assert_eq!(session_usage(Some(&dir), sid).unwrap()["gemini-4-neon-high"]["inputTokens"], 1000);
        assert_eq!(session_usage(Some(&dir), sid).unwrap()["gemini-4-neon-high"]["outputTokens"], 60);

        let l3 = json!({"step_index": 2, "type": "CHECKPOINT"}).to_string() + "\n";
        let l4 = json!({"step_index": 3, "type": "PLANNER_RESPONSE", "status": "DONE", "model": "gemini-4-neon-high", "input_tokens": 200, "cache_read_tokens": 1000, "output_tokens": 20, "content": "done"}).to_string() + "\n";
        std::fs::OpenOptions::new()
            .append(true)
            .open(&path)
            .unwrap()
            .write_all(format!("{l3}{l4}").as_bytes())
            .unwrap();
        assert_eq!((checkpoint_count(Some(&dir), sid), context_used(Some(&dir), sid)), (1, 1200));
        assert_eq!(read_step_usage(Some(&dir), sid, Some(1)).len(), 1);
        assert_eq!(settled_planner_step(Some(&dir), sid, "done"), Some(3));
        assert_eq!(last_settled_planner_step(Some(&dir), sid), Some(3));

        let big_path = dir.join("big.jsonl");
        let mut big = String::new();
        for i in 0..(STEPS_KEEP + 50) {
            big.push_str(&json!({"step_index": i, "type": "PLANNER_RESPONSE", "content": format!("m{i}")}).to_string());
            big.push('\n');
        }
        std::fs::write(&big_path, big).unwrap();
        assert_eq!(read_steps_tail(&big_path, TAIL).unwrap().len(), STEPS_KEEP);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
