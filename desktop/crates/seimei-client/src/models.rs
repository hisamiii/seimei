//! Wire data models matching seimei's HTTP and SSE JSON protocol.

use serde::{Deserialize, Deserializer, Serialize};
use serde_json::Value;

pub(crate) fn null_default<'de, D, T>(d: D) -> Result<T, D::Error>
where
    D: Deserializer<'de>,
    T: Default + Deserialize<'de>,
{
    Ok(Option::deserialize(d)?.unwrap_or_default())
}

fn opt_u64_lenient<'de, D>(d: D) -> Result<Option<u64>, D::Error>
where
    D: Deserializer<'de>,
{
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Lenient {
        U(u64),
        I(i64),
        S(String),
        Other(serde::de::IgnoredAny),
    }
    Ok(match Option::<Lenient>::deserialize(d)? {
        Some(Lenient::U(u)) => Some(u),
        Some(Lenient::I(i)) => u64::try_from(i).ok(),
        Some(Lenient::S(s)) => s.trim().parse::<u64>().ok(),
        _ => None,
    })
}

/// Buffered streaming text for the active SSE delta stream.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct LiveStream {
    pub text: String,
    #[serde(default)]
    pub lane: Option<String>,
    #[serde(default)]
    pub re: Option<u64>,
}

impl LiveStream {
    pub fn is_trajectory(&self) -> bool {
        self.lane.as_deref() == Some("t")
    }
}

/// Formats a worker or thread `doing` payload (string, `{text}`, or `{name, summary}`) into one status line.
/// Matches `workerLine()` in web/agents.js with humanized verbs from `doing()` in web/chat.js.
pub fn doing_line(doing: Option<&Value>) -> Option<String> {
    let d = doing?;
    if let Some(s) = d.as_str() {
        return (!s.is_empty()).then(|| s.to_string());
    }
    let obj = d.as_object()?;
    if let Some(text) = obj.get("text").and_then(Value::as_str).filter(|s| !s.is_empty()) {
        return Some(text.to_string());
    }
    let name = obj.get("name").and_then(Value::as_str).unwrap_or("");
    let summary = obj.get("summary").and_then(Value::as_str).unwrap_or("");
    if name == "Bash" && !summary.is_empty() {
        return Some(summary.to_string());
    }
    let verb = || crate::format::capitalize_first(&crate::format::doing_phrase(name));
    match (name.is_empty(), summary.is_empty()) {
        (false, false) => Some(format!("{}: {summary}", verb())),
        (true, false) => Some(summary.to_string()),
        (false, true) => Some(verb()),
        (true, true) => None,
    }
}

/// Formats a user session `doing` payload (`{tool, what, since}`) into one status line matching `sessionLine()` in web/agents.js.
pub fn session_doing_line(doing: Option<&Value>, now_secs: f64) -> Option<String> {
    let d = doing?;
    if let Some(s) = d.as_str() {
        return (!s.is_empty()).then(|| s.to_string());
    }
    let obj = d.as_object()?;
    let tool = obj.get("tool").and_then(Value::as_str).unwrap_or("");
    let what = obj.get("what").and_then(Value::as_str).unwrap_or("");
    let phrase = || crate::format::capitalize_first(&crate::format::doing_phrase(tool));
    let base = if tool == "Bash" {
        if what.is_empty() { phrase() } else { what.into() }
    } else if !tool.is_empty() {
        if what.is_empty() { phrase() } else { format!("{}: {what}", phrase()) }
    } else if !what.is_empty() {
        what.to_string()
    } else {
        return doing_line(Some(d));
    };
    let since = obj.get("since").and_then(Value::as_f64).filter(|&s| s > 0.0);
    match since {
        Some(s) => Some(format!("{base}, {}", crate::format::elapsed_compact(s, now_secs))),
        None => Some(base),
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct ThemeDefaults {
    pub preset: Option<String>,
    pub mode: Option<String>,
    pub accent: Option<String>,
    pub seed: Option<String>,
    pub custom: Option<Value>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct SlashCommand {
    pub name: String,
    #[serde(default, deserialize_with = "null_default")]
    pub args: String,
    #[serde(default, deserialize_with = "null_default")]
    pub summary: String,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct AuthMe {
    #[serde(default, deserialize_with = "null_default")]
    pub auth: bool,
    pub name: Option<String>,
    pub build_commit: Option<String>,
    pub client_protocol: Option<u32>,
    pub theme: Option<ThemeDefaults>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct DispatcherState {
    #[serde(default, deserialize_with = "null_default")]
    pub connected: bool,
    #[serde(default, deserialize_with = "null_default")]
    pub busy: bool,
    #[serde(default, deserialize_with = "null_default")]
    pub starting: bool,
    #[serde(default, deserialize_with = "null_default")]
    pub queued: u32,
    pub harness: Option<String>,
    pub model: Option<String>,
    pub effort: Option<String>,
    pub context_pct: Option<f64>,
    #[serde(default, deserialize_with = "opt_u64_lenient")]
    pub turn_id: Option<u64>,
    pub turn_started: Option<f64>,
    pub turn_steps: Option<u32>,
    pub turn_doing: Option<String>,
    #[serde(flatten)]
    pub extra: serde_json::Map<String, Value>,
}

/// Wire helper so `EventRecord` accepts integer, string, or null `id` values without failing deserialization.
#[derive(Default, Deserialize)]
#[serde(default)]
struct EventRecordWire {
    id: Option<Value>,
    raw_id: Option<String>,
    #[serde(rename = "type", default, deserialize_with = "null_default")]
    kind: String,
    #[serde(default, deserialize_with = "null_default")]
    t: f64,
    lane: Option<String>,
    text: Option<String>,
    #[serde(default, deserialize_with = "opt_u64_lenient")]
    re: Option<u64>,
    #[serde(default, deserialize_with = "opt_u64_lenient")]
    replaces: Option<u64>,
    cid: Option<String>,
    mode: Option<String>,
    who: Option<String>,
    voice: Option<bool>,
    thread: Option<String>,
    thread_name: Option<String>,
    from: Option<Value>,
    #[serde(default, deserialize_with = "null_default")]
    queued: bool,
    #[serde(default, deserialize_with = "null_default")]
    steered: bool,
    quote: Option<String>,
    #[serde(default, deserialize_with = "opt_u64_lenient")]
    quote_id: Option<u64>,
    quote_lane: Option<String>,
    watch_id: Option<String>,
    #[serde(default, deserialize_with = "opt_u64_lenient")]
    turn_id: Option<u64>,
    #[serde(default, deserialize_with = "null_default")]
    merged_turn_ids: Vec<u64>,
    #[serde(flatten)]
    extra: serde_json::Map<String, Value>,
}

/// One event from `events.jsonl`, a worker log, a side thread log, or a user session.
/// Keeps extra JSON fields in `extra` so specialized renderers can read every payload.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(from = "EventRecordWire")]
pub struct EventRecord {
    pub id: u64,
    pub raw_id: String,
    #[serde(rename = "type")]
    pub kind: String,
    pub t: f64,
    pub lane: Option<String>,
    pub text: Option<String>,
    pub re: Option<u64>,
    pub replaces: Option<u64>,
    pub cid: Option<String>,
    pub mode: Option<String>,
    pub who: Option<String>,
    pub voice: Option<bool>,
    pub thread: Option<String>,
    pub thread_name: Option<String>,
    pub from: Option<Value>,
    pub queued: bool,
    pub steered: bool,
    pub quote: Option<String>,
    pub quote_id: Option<u64>,
    pub quote_lane: Option<String>,
    pub watch_id: Option<String>,
    pub turn_id: Option<u64>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub merged_turn_ids: Vec<u64>,
    #[serde(flatten)]
    pub extra: serde_json::Map<String, Value>,
}

impl From<EventRecordWire> for EventRecord {
    fn from(w: EventRecordWire) -> Self {
        let (id, raw_id) = match w.id {
            Some(Value::Number(n)) => {
                let num = n.as_u64().or_else(|| n.as_i64().and_then(|i| u64::try_from(i).ok())).unwrap_or(0);
                // Preserve an explicit cached `raw_id` when round-tripping serialized events.
                let raw = match w.raw_id {
                    Some(r) if !r.is_empty() => r,
                    Some(_) if num == 0 => String::new(),
                    _ => n.to_string(),
                };
                (num, raw)
            }
            Some(Value::String(s)) => {
                let num = s.trim().parse::<u64>().unwrap_or(0);
                (num, s)
            }
            _ => {
                let raw = w.raw_id.unwrap_or_default();
                let num = raw.trim().parse::<u64>().unwrap_or(0);
                (num, raw)
            }
        };
        EventRecord {
            id,
            raw_id,
            kind: w.kind,
            t: w.t,
            lane: w.lane,
            text: w.text,
            re: w.re,
            replaces: w.replaces,
            cid: w.cid,
            mode: w.mode,
            who: w.who,
            voice: w.voice,
            thread: w.thread,
            thread_name: w.thread_name,
            from: w.from,
            queued: w.queued,
            steered: w.steered,
            quote: w.quote,
            quote_id: w.quote_id,
            quote_lane: w.quote_lane,
            watch_id: w.watch_id,
            turn_id: w.turn_id,
            merged_turn_ids: w.merged_turn_ids,
            extra: w.extra,
        }
    }
}

impl EventRecord {
    pub fn from_value(v: Value) -> Option<Self> {
        serde_json::from_value(v).ok()
    }

    /// Stable string key for deduplication and UI element IDs across numeric and string-ID logs.
    pub fn id_key(&self) -> String {
        if !self.raw_id.is_empty() {
            self.raw_id.clone()
        } else if self.id > 0 {
            self.id.to_string()
        } else {
            String::new()
        }
    }

    pub fn from_str(&self) -> Option<&str> {
        self.from.as_ref().and_then(Value::as_str)
    }

    pub fn from_u64(&self) -> Option<u64> {
        self.from.as_ref().and_then(Value::as_u64)
    }

    pub fn is_trajectory(&self) -> bool {
        self.lane.as_deref() == Some("t")
    }

    pub fn str_field(&self, key: &str) -> Option<&str> {
        match key {
            "lane" => self.lane.as_deref(),
            "text" => self.text.as_deref(),
            "cid" => self.cid.as_deref(),
            "mode" => self.mode.as_deref(),
            "who" => self.who.as_deref(),
            "thread" => self.thread.as_deref(),
            "thread_name" => self.thread_name.as_deref(),
            "from" => self.from_str(),
            "quote" => self.quote.as_deref(),
            "quote_lane" => self.quote_lane.as_deref(),
            "watch_id" => self.watch_id.as_deref(),
            _ => self.extra.get(key).and_then(Value::as_str),
        }
    }

    pub fn bool_field(&self, key: &str) -> bool {
        match key {
            "queued" => self.queued,
            "steered" => self.steered,
            "voice" => self.voice.unwrap_or(false),
            _ => self.extra.get(key).and_then(Value::as_bool).unwrap_or(false),
        }
    }

    pub fn u64_field(&self, key: &str) -> Option<u64> {
        match key {
            "re" => self.re,
            "replaces" => self.replaces,
            "quote_id" => self.quote_id,
            "turn_id" => self.turn_id,
            "from" => self.from_u64(),
            _ => self.extra.get(key).and_then(Value::as_u64),
        }
    }

    pub fn f64_field(&self, key: &str) -> Option<f64> {
        self.extra.get(key).and_then(Value::as_f64)
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct WorkerInfo {
    pub id: String,
    #[serde(default, deserialize_with = "null_default")]
    pub name: String,
    #[serde(default, deserialize_with = "null_default")]
    pub state: String,
    #[serde(default)]
    pub cwd: Option<String>,
    #[serde(default)]
    pub project: Option<String>,
    #[serde(default)]
    pub role: Option<String>,
    #[serde(default)]
    pub parent_id: Option<String>,
    #[serde(default)]
    pub thread_id: Option<String>,
    #[serde(default)]
    pub workspace_id: Option<String>,
    #[serde(default)]
    pub workspace_name: Option<String>,
    #[serde(default)]
    pub cohort: Option<String>,
    #[serde(default)]
    pub model: Option<String>,
    #[serde(default)]
    pub effort: Option<String>,
    #[serde(default)]
    pub mode: Option<String>,
    #[serde(default)]
    pub harness: Option<String>,
    #[serde(default)]
    pub account: Option<String>,
    #[serde(default)]
    pub task: Option<String>,
    #[serde(default)]
    pub summary: Option<String>,
    #[serde(default)]
    pub question: Option<String>,
    #[serde(default)]
    pub card: Option<String>,
    #[serde(default)]
    pub doing: Option<Value>,
    #[serde(default, deserialize_with = "null_default")]
    pub created: f64,
    #[serde(default)]
    pub started: Value,
    #[serde(default, deserialize_with = "null_default")]
    pub updated: f64,
    #[serde(default, deserialize_with = "null_default")]
    pub archived: bool,
    #[serde(default, deserialize_with = "null_default")]
    pub quiet: bool,
    #[serde(default, rename = "context", alias = "context_pct")]
    pub context_pct: Option<f64>,
    #[serde(flatten)]
    pub extra: serde_json::Map<String, Value>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct UserSessionInfo {
    pub pid: u64,
    #[serde(default, deserialize_with = "null_default")]
    pub name: String,
    #[serde(default)]
    pub session_id: Option<String>,
    #[serde(default)]
    pub kind: Option<String>,
    #[serde(default, alias = "status", deserialize_with = "null_default")]
    pub state: String,
    #[serde(default)]
    pub cwd: Option<String>,
    #[serde(default)]
    pub project: Option<String>,
    #[serde(default)]
    pub line: Option<String>,
    #[serde(default, deserialize_with = "null_default")]
    pub question: bool,
    #[serde(default)]
    pub ask: Option<String>,
    #[serde(default)]
    pub waiting_for: Option<String>,
    #[serde(default)]
    pub waiting_text: Option<String>,
    #[serde(default)]
    pub doing: Option<Value>,
    #[serde(default, alias = "since", deserialize_with = "null_default")]
    pub updated: f64,
    #[serde(default)]
    pub active: Option<f64>,
    #[serde(default, deserialize_with = "null_default")]
    pub created: f64,
    #[serde(default)]
    pub started: Value,
    #[serde(default, deserialize_with = "null_default")]
    pub archived: bool,
    #[serde(default, deserialize_with = "null_default")]
    pub adoptable: bool,
    #[serde(default, deserialize_with = "null_default")]
    pub turns: u64,
    #[serde(default, rename = "context", alias = "context_pct")]
    pub context_pct: Option<f64>,
    #[serde(default)]
    pub model: Option<String>,
    #[serde(default)]
    pub effort: Option<String>,
    #[serde(default)]
    pub reach: Option<String>,
    #[serde(default)]
    pub via: Option<String>,
    #[serde(default, deserialize_with = "null_default")]
    pub stoppable: bool,
    #[serde(default)]
    pub diff: Option<Value>,
    #[serde(flatten)]
    pub extra: serde_json::Map<String, Value>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct ThreadInfo {
    pub id: String,
    #[serde(default, deserialize_with = "null_default")]
    pub name: String,
    #[serde(default, deserialize_with = "null_default")]
    pub state: String,
    #[serde(default)]
    pub model: Option<String>,
    #[serde(default)]
    pub effort: Option<String>,
    #[serde(default)]
    pub mode: Option<String>,
    #[serde(default)]
    pub cwd: Option<String>,
    #[serde(default)]
    pub card: Option<String>,
    #[serde(default)]
    pub last: Option<String>,
    #[serde(default)]
    pub doing: Option<Value>,
    #[serde(default)]
    pub harness: Option<String>,
    #[serde(default, deserialize_with = "null_default")]
    pub unread: u32,
    #[serde(default, deserialize_with = "null_default")]
    pub sent: u32,
    #[serde(default, deserialize_with = "null_default")]
    pub created: f64,
    #[serde(default)]
    pub started: Value,
    #[serde(default, deserialize_with = "null_default")]
    pub updated: f64,
    #[serde(default, deserialize_with = "null_default")]
    pub archived: bool,
    #[serde(default, rename = "shikigami", alias = "worker_id")]
    pub worker_id: Option<String>,
    #[serde(default, rename = "context", alias = "context_pct")]
    pub context_pct: Option<f64>,
    #[serde(flatten)]
    pub extra: serde_json::Map<String, Value>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct HistoryResponse {
    #[serde(default, deserialize_with = "null_default")]
    pub events: Vec<EventRecord>,
    #[serde(default, deserialize_with = "null_default")]
    pub last: u64,
    pub state: DispatcherState,
    #[serde(default, deserialize_with = "null_default")]
    pub workers: Vec<WorkerInfo>,
    #[serde(default, deserialize_with = "null_default")]
    pub sessions: Vec<UserSessionInfo>,
    pub threads: Option<Value>,
    pub name: Option<String>,
    #[serde(default, deserialize_with = "null_default")]
    pub commands: Vec<SlashCommand>,
    pub harnesses: Option<Value>,
    pub theme: Option<ThemeDefaults>,
    pub build_commit: Option<String>,
    pub client_protocol: Option<u32>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SendImage {
    pub data: String,
}

/// Spawn payload accepted by `POST /api/threads/{id}/shikigami`.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct SpawnRequest {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cwd: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub task: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub harness: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub effort: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub account: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub parent_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub thread_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub project: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub role: Option<String>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct SendRequest {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub images: Option<Vec<SendImage>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub files: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cid: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reply: Option<u64>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct UploadResponse {
    pub id: String,
    pub name: String,
    #[serde(default, deserialize_with = "null_default")]
    pub size: u64,
    #[serde(default, deserialize_with = "null_default")]
    pub kind: String,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct WatchItem {
    pub id: String,
    #[serde(default, deserialize_with = "null_default")]
    pub group: String,
    #[serde(default, deserialize_with = "null_default")]
    pub title: String,
    #[serde(default)]
    pub sub: Option<String>,
    #[serde(default)]
    pub at: Option<f64>,
    #[serde(default)]
    pub every: Option<String>,
    #[serde(default, deserialize_with = "null_default")]
    pub running: bool,
    #[serde(default)]
    pub timeout: Option<f64>,
    #[serde(default)]
    pub last_checked: Option<f64>,
    #[serde(default)]
    pub state: Option<String>,
    #[serde(flatten)]
    pub extra: serde_json::Map<String, Value>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct AuditCall {
    #[serde(default, deserialize_with = "null_default")]
    pub event: String,
    #[serde(default, deserialize_with = "null_default")]
    pub t: f64,
    pub who: Option<String>,
    pub worker: Option<String>,
    pub session: Option<String>,
    pub agent: Option<String>,
    pub id: Option<String>,
    #[serde(default, deserialize_with = "null_default")]
    pub tool: String,
    pub input: Value,
    #[serde(default, deserialize_with = "null_default")]
    pub failed: bool,
    #[serde(flatten)]
    pub extra: serde_json::Map<String, Value>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct AuditResponse {
    #[serde(default, deserialize_with = "null_default")]
    pub calls: Vec<AuditCall>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct LocalFileResponse {
    #[serde(default, deserialize_with = "null_default")]
    pub kind: String,
    #[serde(default, deserialize_with = "null_default")]
    pub name: String,
    #[serde(default, deserialize_with = "null_default")]
    pub path: String,
    #[serde(default, deserialize_with = "null_default")]
    pub size: u64,
    #[serde(default, deserialize_with = "null_default")]
    pub lines: Vec<String>,
    #[serde(default, deserialize_with = "null_default")]
    pub truncated: bool,
    #[serde(flatten)]
    pub extra: serde_json::Map<String, Value>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct ConfigResponse {
    #[serde(default, deserialize_with = "null_default")]
    pub toml: String,
    pub config: Value,
    pub meta: Value,
    #[serde(flatten)]
    pub extra: serde_json::Map<String, Value>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct SearchHit {
    #[serde(rename = "in", default, deserialize_with = "null_default")]
    pub where_in: String,
    #[serde(default, deserialize_with = "null_default")]
    pub log: String,
    #[serde(default, deserialize_with = "null_default")]
    pub name: String,
    #[serde(default, deserialize_with = "null_default")]
    pub id: u64,
    #[serde(default, deserialize_with = "null_default")]
    pub t: f64,
    #[serde(rename = "type", default, deserialize_with = "null_default")]
    pub kind: String,
    pub lane: Option<String>,
    pub who: Option<String>,
    #[serde(default, deserialize_with = "null_default")]
    pub parts: Vec<String>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct SearchResponse {
    #[serde(default, deserialize_with = "null_default")]
    pub hits: Vec<SearchHit>,
    #[serde(default, deserialize_with = "null_default")]
    pub more: bool,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct DeviceInfo {
    pub id: String,
    #[serde(default, deserialize_with = "null_default")]
    pub name: String,
    #[serde(default, deserialize_with = "null_default")]
    pub created: f64,
    #[serde(default, deserialize_with = "null_default")]
    pub used: f64,
    #[serde(default)]
    pub push: Value,
    #[serde(default, deserialize_with = "null_default")]
    pub this: bool,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct SecretInfo {
    pub name: String,
    #[serde(default)]
    pub label: Option<String>,
    #[serde(default, alias = "t", deserialize_with = "null_default")]
    pub at: f64,
    #[serde(default, alias = "by")]
    pub device: Option<String>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct ThemeSeedRecord {
    pub seed: Option<String>,
    pub from: Option<String>,
    pub at: Option<f64>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct AsrStatus {
    #[serde(default, deserialize_with = "null_default")]
    pub enabled: bool,
    #[serde(default, deserialize_with = "null_default")]
    pub streaming: bool,
    pub mode: Option<String>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct VoiceStatus {
    #[serde(default, deserialize_with = "null_default")]
    pub enabled: bool,
}

/// Live event emitted by the SSE stream `/api/stream`.
#[allow(clippy::large_enum_variant)]
#[derive(Clone, Debug)]
pub enum StreamEvent {
    /// Stored chat/trajectory event with a dense monotonic `id`.
    Stored(EventRecord),
    /// Dispatcher busy/connected state update.
    State(DispatcherState),
    /// Streaming text delta for main or quick reply.
    Delta { text: String, lane: Option<String>, stream: String, re: Option<u64> },
    /// Full workers list snapshot.
    Workers { list: Vec<WorkerInfo>, total: usize },
    /// Live worker or thread sub-event (`type == "w"`).
    WorkerEvent(Value),
    /// Streaming text delta for a worker or side thread (`type == "w_delta"`).
    WorkerDelta { worker: String, text: String },
    /// User session activity wakeup (`type == "s"`).
    SessionEvent(Value),
    /// User sessions list snapshot.
    Sessions(Vec<UserSessionInfo>),
    /// Side threads list snapshot.
    Threads(Value),
    /// Tasks board snapshot.
    Tasks(Value),
    /// Declarative plugin panels snapshot (`GET /api/panels` and SSE `panels`).
    Panels(Vec<Panel>),
    /// Rate-limit usage snapshot.
    Usage(Value),
    /// Phone Material You seed update.
    Theme(ThemeSeedRecord),
    /// In-app toast notification.
    Notify { title: String, body: String },
    /// Connection lifecycle update.
    Status(StreamStatus),
    /// Server gap reset: the event log was truncated, client must reload from id 0.
    Reset,
}

#[derive(Clone, Debug, PartialEq)]
pub enum StreamStatus {
    Connecting,
    Online,
    Away { since_ms: u64 },
    Unauthorized,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct PanelAction {
    pub id: String,
    pub label: String,
    pub confirm: Option<String>,
    pub style: Option<String>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct PanelItem {
    pub id: String,
    pub title: String,
    pub subtitle: Option<String>,
    pub badge: Option<String>,
    pub active: Option<bool>,
    pub meta: Option<Value>,
    pub actions: Vec<PanelAction>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct PanelSection {
    pub id: String,
    pub title: String,
    pub items: Vec<PanelItem>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Panel {
    pub id: String,
    pub title: String,
    pub icon: String,
    pub badge: Option<String>,
    pub empty: Option<String>,
    pub sections: Vec<PanelSection>,
    pub items: Vec<PanelItem>,
    pub actions: Vec<PanelAction>,
}

/// Canonical harness ID: strips legacy `acp:` prefixes.
pub fn canonical_harness_id(raw: &str) -> String {
    let trimmed = raw.trim();
    trimmed.strip_prefix("acp:").unwrap_or(trimmed).to_string()
}

/// One account row returned by `GET /api/harnesses/{id}/accounts`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct HarnessAccount {
    #[serde(default, deserialize_with = "null_default")]
    pub id: String,
    #[serde(default, deserialize_with = "null_default")]
    pub label: String,
}

impl HarnessAccount {
    /// Human label for display, falling back to the account ID.
    pub fn display_label(&self) -> &str {
        if self.label.trim().is_empty() { &self.id } else { &self.label }
    }
}

/// Returns a boolean capability from a normalized harness entry.
pub fn harness_capability(entry: &Value, key: &str) -> bool {
    if key == "account" {
        let caps = entry.get("capabilities");
        return caps
            .and_then(|c| c.get("account").or_else(|| c.get("accounts")))
            .and_then(Value::as_bool)
            .unwrap_or(false)
            || entry.get("accounts").and_then(Value::as_array).is_some_and(|a| !a.is_empty());
    }
    entry.get("capabilities").and_then(|c| c.get(key)).and_then(Value::as_bool).unwrap_or(false)
}

/// Returns the display label for a harness entry, stripping legacy `acp:` prefixes.
pub fn harness_display_label(entry: &Value) -> String {
    let id = canonical_harness_id(entry.get("id").and_then(Value::as_str).unwrap_or(""));
    let raw = entry.get("label").and_then(Value::as_str).unwrap_or("");
    let label = canonical_harness_id(raw);
    if label.is_empty() { crate::format::capitalize_first(&id) } else { label }
}

/// Builds a 1-2 character uppercase monogram from a harness label.
pub fn harness_monogram(label: &str) -> String {
    let clean = canonical_harness_id(label);
    let words: Vec<&str> = clean
        .split(|c: char| c.is_whitespace() || matches!(c, '.' | '_' | '-'))
        .filter(|w| !w.is_empty() && w.chars().any(|c| c.is_ascii_alphanumeric()))
        .collect();
    let out = if words.len() > 1 {
        words.iter().take(2).filter_map(|w| w.chars().find(|c| c.is_ascii_alphanumeric())).collect::<String>()
    } else {
        clean.chars().filter(|c| c.is_ascii_alphanumeric()).take(2).collect::<String>()
    };
    let upper = out.to_ascii_uppercase();
    if upper.is_empty() { "?".into() } else { upper }
}

/// Returns the default harness ID from `harnesses.default` or the first item, with legacy prefixes stripped.
pub fn harness_default_id(harnesses: &Value) -> Option<String> {
    harnesses.get("default").and_then(Value::as_str).map(canonical_harness_id).filter(|s| !s.is_empty()).or_else(|| {
        harness_entries(harnesses).first().and_then(|e| e.get("id").and_then(Value::as_str).map(String::from))
    })
}

/// Returns the thread harness ID from `harnesses.thread` or `harnesses.default`.
pub fn harness_thread_id(harnesses: &Value) -> Option<String> {
    harnesses
        .get("thread")
        .and_then(Value::as_str)
        .map(canonical_harness_id)
        .filter(|s| !s.is_empty())
        .or_else(|| harness_default_id(harnesses))
}

fn normalize_harness(entry: &Value) -> Option<Value> {
    let mut obj = entry.as_object()?.clone();
    let id = canonical_harness_id(obj.get("id").and_then(Value::as_str).unwrap_or(""));
    if id.is_empty() {
        return None;
    }
    obj.insert("id".into(), Value::String(id.clone()));
    let string_list = |key: &str| -> Vec<String> {
        obj.get(key)
            .and_then(Value::as_array)
            .map(|a| a.iter().filter_map(Value::as_str).map(String::from).collect())
            .unwrap_or_default()
    };
    let models = string_list("models");
    let efforts = string_list("efforts");
    let label = obj
        .get("label")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .map(String::from)
        .unwrap_or_else(|| crate::format::capitalize_first(&id));
    obj.entry("label").or_insert(Value::String(label));
    obj.insert("models".into(), serde_json::json!(models));
    obj.insert("efforts".into(), serde_json::json!(efforts));
    if !obj.get("default_model").is_some_and(Value::is_string) {
        obj.insert("default_model".into(), Value::String(models.first().cloned().unwrap_or_default()));
    }
    if !obj.get("default_effort").is_some_and(Value::is_string) {
        obj.insert("default_effort".into(), Value::String(String::new()));
    }
    let caps = obj.get("capabilities").and_then(Value::as_object);
    let cap_bool =
        |key: &str, fallback: bool| caps.and_then(|c| c.get(key)).and_then(Value::as_bool).unwrap_or(fallback);
    let capabilities = serde_json::json!({
        "effort": cap_bool("effort", obj.get("effort").and_then(Value::as_bool).unwrap_or(!efforts.is_empty())),
        "steer": cap_bool("steer", true),
        "compact": cap_bool("compact", false),
        "usage": cap_bool("usage", true),
        "account": cap_bool("account", false),
        "resume": cap_bool("resume", true),
    });
    obj.insert("capabilities".into(), capabilities);
    Some(Value::Object(obj))
}

/// Normalizes the server harness registry, preferring `harnesses.items` with capabilities and falling back to
/// `harnesses.list` (array on v1.0 HTTP, or object keyed by ID).
pub fn harness_entries(harnesses: &Value) -> Vec<Value> {
    let mut raw: Vec<Value> = Vec::new();
    let with_id = |key: &String, val: &Value| {
        let mut val = val.clone();
        if let Some(map) = val.as_object_mut()
            && map.get("id").and_then(Value::as_str).is_none_or(|s| s.trim().is_empty())
        {
            map.insert("id".into(), Value::String(key.clone()));
        }
        val
    };
    match harnesses.get("items").and_then(Value::as_array).filter(|a| !a.is_empty()) {
        Some(items) => raw.extend(items.iter().cloned()),
        None => {
            let list = harnesses.get("list").or_else(|| harnesses.is_object().then_some(harnesses));
            if let Some(list) = list {
                if let Some(arr) = list.as_array() {
                    raw.extend(arr.iter().cloned());
                } else if let Some(obj) = list.as_object() {
                    raw.extend(obj.iter().map(|(key, val)| with_id(key, val)));
                }
            }
        }
    }
    raw.iter().filter_map(normalize_harness).collect()
}

fn watch_from_panel_item(item: &PanelItem, section_id: &str) -> WatchItem {
    let meta = item.meta.as_ref();
    let field = |key: &str| meta.and_then(|m| m.get(key));
    let at = field("at").and_then(Value::as_f64);
    let every = field("every").and_then(|v| match v {
        Value::String(s) if !s.is_empty() => Some(s.clone()),
        Value::Number(n) => Some(n.to_string()),
        _ => None,
    });
    let group = field("group").and_then(Value::as_str).filter(|s| !s.is_empty()).unwrap_or(section_id).to_string();
    let running = item.active.or_else(|| field("running").and_then(Value::as_bool)).unwrap_or(false);
    WatchItem {
        id: item.id.clone(),
        group,
        title: item.title.clone(),
        sub: item.subtitle.clone(),
        at,
        every,
        running,
        ..Default::default()
    }
}

/// Extracts watch rows from the declarative `watches` plugin panel.
pub fn watches_from_panels(panels: &[Panel]) -> Vec<WatchItem> {
    let mut out = Vec::new();
    for panel in panels.iter().filter(|p| p.id == "watches") {
        for section in &panel.sections {
            for item in &section.items {
                out.push(watch_from_panel_item(item, &section.id));
            }
        }
        for item in &panel.items {
            out.push(watch_from_panel_item(item, &panel.id));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    fn decode<T: serde::de::DeserializeOwned>(s: &str) -> T {
        serde_json::from_str(s).expect("decodes")
    }
    #[test]
    fn decodes_server_wire_shapes() {
        let hist: HistoryResponse = decode(
            r#"{"events":[{"id":1,"type":"assistant","text":"ok","t":1.0}],"last":1,"workers":[{"id":"w1","name":"alpha","state":"running","doing":{"name":"Bash","summary":"cargo test"}},{"id":"w2","name":"beta","state":"running","doing":{"text":"Checking logs"}},{"id":"w3","name":"gamma","state":"done","doing":null}],"build_commit":"abc123","client_protocol":2}"#,
        );
        assert_eq!(doing_line(hist.workers[0].doing.as_ref()).as_deref(), Some("cargo test"));
        assert_eq!(doing_line(hist.workers[1].doing.as_ref()).as_deref(), Some("Checking logs"));
        assert_eq!(doing_line(hist.workers[2].doing.as_ref()), None);
        assert_eq!(hist.build_commit.as_deref(), Some("abc123"));
        assert_eq!(hist.client_protocol, Some(2));
        let dev: DeviceInfo = decode(r#"{"id":"d1","name":"phone","created":1.0,"used":2.0,"push":true,"this":false}"#);
        assert_eq!((dev.push.as_bool(), dev.this), (Some(true), false));
        let sec: SecretInfo = decode(r#"{"name":"api_key","label":"API","t":12.5,"by":"phone"}"#);
        assert_eq!((sec.at, sec.device.as_deref()), (12.5, Some("phone")));
        let hit: SearchHit = decode(r#"{"in":"chat","id":null,"t":5.0,"type":"user","who":"user","parts":["hi"]}"#);
        assert_eq!((hit.id, hit.who.as_deref()), (0, Some("user")));
    }
    #[test]
    fn event_record_accepts_string_numeric_and_null_ids() {
        let uuid_ev: EventRecord =
            decode(r#"{"id":"550e8400-e29b-41d4-a716-446655440000","type":"assistant","text":"hello","t":null}"#);
        assert_eq!((uuid_ev.id, uuid_ev.raw_id.as_str(), uuid_ev.t), (0, "550e8400-e29b-41d4-a716-446655440000", 0.0));
        assert_eq!(uuid_ev.id_key(), "550e8400-e29b-41d4-a716-446655440000");
        // Round-trip through JSON serialization (chat-cache.json) preserves raw_id.
        let rt: EventRecord = serde_json::from_str(&serde_json::to_string(&uuid_ev).unwrap()).unwrap();
        assert_eq!((rt.id, rt.raw_id.as_str()), (0, "550e8400-e29b-41d4-a716-446655440000"));
        let t3_ev: EventRecord = decode(r#"{"id":"t3:0","type":"user","text":"hi","t":12.5}"#);
        assert_eq!((t3_ev.id, t3_ev.raw_id.as_str()), (0, "t3:0"));
        assert_eq!(t3_ev.id_key(), "t3:0");
        let str_num: EventRecord = decode(r#"{"id":"42","type":"user","text":"hi"}"#);
        assert_eq!((str_num.id, str_num.raw_id.as_str()), (42, "42"));
        assert_eq!(str_num.id_key(), "42");
        let int_ev: EventRecord = decode(
            r#"{"id":99,"type":"assistant","t":100.0,"thread":"th1","from":17,"voice":true,"queued":false,"steered":true,"quote":"earlier text","quote_id":12,"watch_id":"w1","replaces":98,"turn_id":17,"merged_turn_ids":[15,16]}"#,
        );
        assert_eq!((int_ev.id, int_ev.raw_id.as_str()), (99, "99"));
        assert_eq!(
            (int_ev.thread.as_deref(), int_ev.quote.as_deref(), int_ev.watch_id.as_deref(), int_ev.from_str()),
            (Some("th1"), Some("earlier text"), Some("w1"), None)
        );
        assert_eq!(
            (int_ev.from_u64(), int_ev.quote_id, int_ev.replaces, int_ev.turn_id),
            (Some(17), Some(12), Some(98), Some(17))
        );
        assert_eq!(
            (int_ev.voice, int_ev.steered, int_ev.merged_turn_ids.as_slice()),
            (Some(true), true, &[15, 16][..])
        );
        assert_eq!(int_ev.str_field("quote"), Some("earlier text"));
        let str_from: EventRecord = decode(r#"{"id":100,"type":"user","from":"seimei"}"#);
        assert_eq!((str_from.from_str(), str_from.str_field("from")), (Some("seimei"), Some("seimei")));
    }
    #[test]
    fn device_info_accepts_null_used() {
        let dev: DeviceInfo =
            decode(r#"{"id":"d2","name":"fresh-laptop","created":1700000000.0,"used":null,"push":false,"this":true}"#);
        assert_eq!((dev.id.as_str(), dev.used, dev.this), ("d2", 0.0, true));
    }
    #[test]
    fn thread_info_serializes_shikigami_and_context_keys() {
        let th: ThreadInfo =
            decode(r#"{"id":"t1","name":"side","state":"done","shikigami":"w9","context":0.42,"archived":false}"#);
        assert_eq!((th.worker_id.as_deref(), th.context_pct), (Some("w9"), Some(0.42)));
        let v = serde_json::to_value(&th).expect("thread serializes");
        assert_eq!(v["shikigami"], serde_json::json!("w9"));
        assert_eq!(v["context"], serde_json::json!(0.42));
        assert!(v.get("worker_id").is_none());
        assert!(v.get("context_pct").is_none());
        // Legacy aliases still deserialize cleanly.
        let legacy: ThreadInfo = decode(r#"{"id":"t2","worker_id":"w8","context_pct":0.5}"#);
        assert_eq!((legacy.worker_id.as_deref(), legacy.context_pct), (Some("w8"), Some(0.5)));
    }
    #[test]
    fn serde_json_preserves_object_key_order() {
        let v: Value = decode(r#"{"claude": 1, "agy": 2, "codex": 3}"#);
        let keys: Vec<&str> = v.as_object().unwrap().keys().map(String::as_str).collect();
        assert_eq!(keys, vec!["claude", "agy", "codex"]);
    }
    #[test]
    fn decodes_audit_local_config_watch_and_session_fields() {
        let audit: AuditResponse = decode(
            r#"{"calls":[{"event":"call","t":10.0,"who":"dispatcher","tool":"Bash","input":{"cmd":"ls"},"failed":true}]}"#,
        );
        assert_eq!((audit.calls.len(), audit.calls[0].tool.as_str(), audit.calls[0].failed), (1, "Bash", true));
        let watch: WatchItem = decode(
            r#"{"id":"w1","group":"time","title":"check build","sub":"seimei","running":false,"hook":{"path":"/hooks/w1","secret":"legacy","auth":"token"}}"#,
        );
        assert_eq!((watch.id.as_str(), watch.group.as_str(), watch.title.as_str()), ("w1", "time", "check build"));
        let local: LocalFileResponse = decode(
            r#"{"kind":"text","name":"a.rs","path":"/tmp/a.rs","size":12,"lines":["fn main() {}"],"truncated":false}"#,
        );
        assert_eq!((local.kind.as_str(), local.truncated), ("text", false));
        assert_eq!(local.lines, vec!["fn main() {}"]);
        let cfg: ConfigResponse =
            decode(r#"{"toml":"[server]\nport = 8431\n","config":{"server":{"port":8431}},"meta":{"exists":true}}"#);
        assert!(cfg.toml.contains("port = 8431"));
        assert_eq!(cfg.meta["exists"], serde_json::json!(true));
        let sess: UserSessionInfo = decode(
            r#"{"pid":1234,"name":"cli","session_id":"s-1","status":"asking","question":true,"waiting_for":"AskUserQuestion","waiting_text":"Waiting","active":55.0,"context":0.35,"model":"opus","effort":"high","reach":"tty","via":"seimei","stoppable":true,"diff":{"files":[]}}"#,
        );
        assert_eq!(
            (sess.session_id.as_deref(), sess.waiting_for.as_deref(), sess.waiting_text.as_deref(), sess.question),
            (Some("s-1"), Some("AskUserQuestion"), Some("Waiting"), true)
        );
        assert_eq!(
            (sess.active, sess.context_pct, sess.model.as_deref(), sess.effort.as_deref()),
            (Some(55.0), Some(0.35), Some("opus"), Some("high"))
        );
        assert_eq!(
            (sess.reach.as_deref(), sess.via.as_deref(), sess.stoppable, sess.diff.is_some()),
            (Some("tty"), Some("seimei"), true, true)
        );
        let state: DispatcherState = decode(
            r#"{"connected":true,"busy":true,"quick_busy":1,"queued":2,"harness":"claude","model":"sonnet","effort":"high","turn_id":77,"turn_started":123.5,"turn_steps":4,"turn_doing":"Reading"}"#,
        );
        assert_eq!((state.queued, state.effort.as_deref(), state.turn_id), (2, Some("high"), Some(77)));
        let st = &state;
        assert_eq!((st.turn_started, st.turn_steps, st.turn_doing.as_deref()), (Some(123.5), Some(4), Some("Reading")));
    }
    #[test]
    fn doing_line_humanizes_tool_verbs_and_session_elapsed() {
        let d = |v: Value| doing_line(Some(&v));
        let s = |v: Value, now: f64| session_doing_line(Some(&v), now);
        let check = |got: Option<String>, want: &str| assert_eq!(got.as_deref(), Some(want));
        check(d(json!({"name": "Read", "summary": "src/main.rs"})), "Reading a file: src/main.rs");
        check(d(json!({"name": "Grep", "summary": "needle"})), "Searching the files: needle");
        check(d(json!({"name": "Edit"})), "Editing a file");
        check(d(json!({"name": "Bash", "summary": "cargo test"})), "cargo test");
        check(d(json!({"name": "Bash"})), "Running a command");
        check(d(json!({"name": "mcp__seimei__browser_open", "summary": "docs"})), "Using browser open: docs");
        let want_read = "Reading a file: Cargo.toml, 42s";
        check(s(json!({"tool": "Read", "what": "Cargo.toml", "since": 100.0}), 142.0), want_read);
        check(s(json!({"tool": "Bash", "what": "cargo clippy", "since": 100.0}), 352.0), "cargo clippy, 4m");
    }
    #[test]
    fn harness_entries_prefers_items_and_capabilities_with_list_fallback() {
        let items = serde_json::json!({
            "default": "claude",
            "items": [{
                "id": "acp:codex",
                "label": "Codex",
                "models": ["gpt-5"],
                "default_model": "gpt-5",
                "efforts": ["high"],
                "capabilities": {"effort": true, "steer": false, "compact": true, "usage": false, "account": true, "resume": true}
            }],
            "list": {"old": {"id": "acp:old"}}
        });
        let entries = harness_entries(&items);
        let c = |k: &str| entries[0]["capabilities"][k].as_bool();
        assert_eq!((entries.len(), entries[0]["id"].as_str()), (1, Some("codex")));
        assert_eq!((c("effort"), c("steer"), c("account")), (Some(true), Some(false), Some(true)));
        let actual_v1 = serde_json::json!({
            "default": "claude",
            "list": [{"id": "claude", "label": "Claude", "builtin": true, "models": ["opus"], "efforts": ["low", "high"], "default_model": "opus"}]
        });
        let entries = harness_entries(&actual_v1);
        let c = |k: &str| entries[0]["capabilities"][k].as_bool();
        assert_eq!(entries[0]["id"], "claude");
        assert_eq!((c("effort"), c("steer"), c("resume")), (Some(true), Some(true), Some(true)));
        let old_map = serde_json::json!({"list": {"acp:agy": {"models": ["gemini"], "efforts": ["high"]}}});
        let entries = harness_entries(&old_map);
        let c = |k: &str| entries[0]["capabilities"][k].as_bool();
        assert_eq!(entries[0]["id"], "agy");
        assert_eq!((c("effort"), c("account")), (Some(true), Some(false)));
    }

    #[test]
    fn harness_item_fields_defaults_capabilities_and_accounts_parse() {
        let reg = json!({
            "default": "acp:codex",
            "thread": "claude",
            "items": [
                {
                    "id": "claude",
                    "label": "Claude",
                    "models": ["opus", "sonnet"],
                    "default_model": "sonnet",
                    "efforts": ["low", "high"],
                    "default_effort": "high",
                    "capabilities": {"effort": true, "steer": true, "compact": true, "usage": true, "account": false, "resume": true}
                },
                {
                    "id": "acp:codex",
                    "label": "acp:Codex",
                    "models": ["gpt-5"],
                    "efforts": [],
                    "capabilities": {"effort": false, "account": true}
                }
            ]
        });
        let entries = harness_entries(&reg);
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0]["id"], "claude");
        assert_eq!(entries[0]["default_model"], "sonnet");
        assert_eq!(entries[0]["default_effort"], "high");
        assert_eq!(entries[1]["id"], "codex");
        assert_eq!(harness_display_label(&entries[1]), "Codex");
        assert_eq!(harness_monogram("Claude Code"), "CC");
        assert_eq!(harness_monogram("codex"), "CO");
        assert_eq!(harness_monogram("acp:antigravity"), "AN");
        assert!(!harness_capability(&entries[0], "account"));
        assert!(harness_capability(&entries[1], "account"));
        assert_eq!(harness_default_id(&reg).as_deref(), Some("codex"));
        assert_eq!(harness_thread_id(&reg).as_deref(), Some("claude"));
        let accts: Vec<HarnessAccount> = decode(r#"[{"id":"work","label":"Work"},{"id":" personal "}]"#);
        assert_eq!(accts[0].display_label(), "Work");
        assert_eq!(accts[1].id, " personal ");
        assert_eq!(accts[1].display_label(), " personal ");
    }

    #[test]
    fn worker_decodes_grouped_agent_hierarchy_fields() {
        let w: WorkerInfo = decode(
            r#"{"id":"w1","name":"lead","state":"running","role":"lead","parent_id":"","thread_id":"t1","project":"seimei","workspace_id":"ws1","workspace_name":"seimei","cohort":"alpha","harness":"codex","model":"gpt-5","effort":"high","account":"work","quiet":true,"card":"","doing":{"name":"Bash","summary":"cargo test"},"summary":"done","question":"q","cwd":"/tmp/repo"}"#,
        );
        assert_eq!(w.role.as_deref(), Some("lead"));
        assert_eq!(w.thread_id.as_deref(), Some("t1"));
        assert_eq!(w.workspace_id.as_deref(), Some("ws1"));
        assert_eq!(w.workspace_name.as_deref(), Some("seimei"));
        assert_eq!(w.cohort.as_deref(), Some("alpha"));
        assert_eq!(w.account.as_deref(), Some("work"));
        assert_eq!(w.card.as_deref(), Some(""));
        assert_eq!(w.parent_id.as_deref(), Some(""));
    }
    #[test]
    fn panels_decode_and_watches_are_extracted() {
        let panel: Panel = decode(
            r#"{"id":"watches","title":"Watches","icon":"watch","empty":"Timers and active triggers appear here.","badge":"1","sections":[{"id":"time","title":"Timers","items":[{"id":"w1","title":"check build","subtitle":"seimei","badge":"Every 1h","active":true,"meta":{"group":"time","at":1700000000.0,"every":"1h","running":true},"actions":[{"id":"remove","label":"Remove","confirm":"seimei will be notified.","style":"danger"}]}]}]}"#,
        );
        assert_eq!(panel.sections[0].id, "time");
        let watches = watches_from_panels(&[panel]);
        assert_eq!(watches.len(), 1);
        let w = &watches[0];
        assert_eq!((w.id.as_str(), w.group.as_str(), w.title.as_str()), ("w1", "time", "check build"));
        assert_eq!((w.every.as_deref(), w.running), (Some("1h"), true));
    }
}
