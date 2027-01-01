//! Shikigami worker pool, session actors, scheduler (locks + DAG), peer messaging, rotation, and adoption.
//! Lock order: board -> sched_lock -> worktree_lock -> peer_lock -> pool/worker locks.

pub mod claude; // lint: allow scoped-name
mod cohort;
mod thread;
pub mod worktree;

pub use crate::harness::acp::{Mode, acp_mode, shaped};
pub use claude as harness; // lint: allow scoped-name
pub use cohort::{ARRIVAL_COHORT, ARRIVAL_EACH, Cohort, normalize_arrival};
pub use thread::{NewThread, Quote, THREAD_AUTO, THREAD_TOOLS, Thread, split_title, thread_name};
pub use worktree::Worktree;

use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, LazyLock, Mutex, OnceLock, Weak};
use std::time::{Duration, UNIX_EPOCH};

use regex::Regex;
use seimei_proto::{BoxFuture, Permission, PermissionRequest};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use tokio::sync::{mpsc, oneshot};

use crate::aliases::Aliases;
use crate::approvals::Approvals;
use crate::archive::{self, Archive};
use crate::artifacts::Artifacts;
use crate::audit::{Audit, Call};
use crate::cost::Cost;
use crate::events::{CACHE as EV_CACHE, EventLog};
use crate::files::Files;
use crate::harness::{self as hmod, Ev, Harness, Role, acp};
use crate::metrics::WorkerEvents;
use crate::paths::{expand, home};
use crate::permissions;
use crate::plugins::Plugins;
use crate::runtime::{self, CompactGuard, RoleHooks, SessionCallbacks, SpecInput};
use crate::sessions::{self, Own};
use crate::tasks::{Board, NewTask};
use crate::tools;
use crate::uploads::Uploads;
use crate::usage::{SessionMeta, Usage};
use crate::util::{as_text, chars, far, hex, now, random_bytes, read_json, save_json_compact, uuid4};
use harness::transcript;

pub const HOT_ARCHIVE_AGE: f64 = 14.0 * 24.0 * 3600.0;
pub const HOT_FINISHED_CAP: usize = 200;
pub const EFFORTS: [&str; 5] = ["low", "medium", "high", "xhigh", "max"];
pub const MODELS: [&str; 4] = ["opus", "sonnet", "haiku", "fable"];
pub const CONTEXTS: [(&str, f64); 4] =
    [("200k", 200_000.0), ("256k", 256_000.0), ("400k", 400_000.0), ("1m", 1_000_000.0)];
pub const PROJECT_WORKER_RULES_MAX: usize = 4096;
pub const ACTIVE: [&str; 2] = ["running", "asking"];
pub const DEFAULT_MAX_PEER_TURNS: u32 = 6;
pub const HARD_MAX_PEER_TURNS: u32 = 20;

const SAVE_DEBOUNCE: Duration = Duration::from_millis(250);
const USER_EV_CACHE_CAP: usize = 512;
const DEFAULT_LOCK_CHECK_TIMEOUT: Duration = Duration::from_secs(30);
const START_SETTLE: Duration = Duration::from_secs(1);
const IDLE_DISCONNECT: Duration = Duration::from_secs(5);
const WARM_IDLE_DISCONNECT: Duration = Duration::from_secs(300);
const WARM_IDLE_CAP: usize = 3;
const AGY_WORKER_CONTEXT_CAP: i64 = 280_000;
const END_WAKEUP_CHARS: usize = 1500;
const END_WAKEUP_FILES: usize = 8;
const TRIVIAL_GRACE: Duration = Duration::from_secs(30);
const TRIVIAL: [&str; 2] = ["", "No response requested."];
const SHELL_GRACE: Duration = Duration::from_secs(20);
const CHUNK_PAUSE: Duration = Duration::from_millis(500);
const RESUME: &str = "continue: seimei restarted, check your state first";
const RESUME_CAP: usize = 3;
const RESUME_WINDOW: f64 = 3600.0;
const RECENT: f64 = 24.0 * 3600.0;
const NUDGE_AFTER: u64 = 25;

const PROMPT: &str = include_str!("worker.txt");
const COMPACT_CONTRACT: &str = "[seimei] Your context was compacted. Keep your report concise, factual, and verified against primary sources; call mcp__shikigami__ask if blocked on a user decision.\n\n";
const GATE_ROLE_NOTE: &str = "\n\nRole: gate reviewer. Verify changes thoroughly against tests and requirements; report concrete findings, never hand-wave.";
const POLL_STEER: &str = "[seimei] You are polling a background task in a loop. Stop polling and end your turn or wait for completion instead of burning turns.";
const SHELLS_DONE: &str =
    "[seimei] Your background commands have finished. Review their results and wrap up your report.";
const TIMEOUT_NUDGE: &str =
    "[seimei] Your time budget is up. Wrap up now and write your final report; you will be stopped shortly.";

static STEP: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"Task #(\w+)").unwrap());
static NON_SLUG: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[^a-z0-9-]+").unwrap());

fn env_secs(name: &str, default: f64, min: f64) -> f64 {
    std::env::var(name)
        .ok()
        .and_then(|v| v.parse::<f64>().ok())
        .filter(|v| v.is_finite())
        .map_or(default, |v| v.max(min))
}
fn timeout_grace() -> Duration {
    Duration::from_secs_f64(env_secs("SEIMEI_TIMEOUT_GRACE", 60.0, 0.05))
}
fn timeout_unit() -> f64 {
    env_secs("SEIMEI_TIMEOUT_UNIT", 60.0, 0.05)
}
fn batch_wait() -> Duration {
    Duration::from_secs_f64(env_secs("SEIMEI_BATCH", 3.0, 0.0))
}

fn is_false(b: &bool) -> bool {
    !*b
}
fn is_zero_u64(n: &u64) -> bool {
    *n == 0
}

pub fn stoppable(state: &str) -> bool {
    ACTIVE.contains(&state) || matches!(state, "starting" | "queued")
}

fn git_root_of(dir: &Path) -> Option<PathBuf> {
    let out =
        std::process::Command::new("git").args(["-C"]).arg(dir).args(["rev-parse", "--show-toplevel"]).output().ok()?;
    out.status
        .success()
        .then(|| PathBuf::from(String::from_utf8_lossy(&out.stdout).trim()))
        .filter(|p| !p.as_os_str().is_empty())
}

pub fn load_project_worker_rules(
    cwd: &Path,
    fallback_repo: Option<&Path>,
    denied: &[String],
    brief_prefix: Option<&str>,
) -> Option<String> {
    let mut roots = vec![cwd.to_path_buf()];
    if let Some(g) = git_root_of(cwd)
        && !roots.contains(&g)
    {
        roots.push(g);
    }
    if let Some(f) = fallback_repo.map(Path::to_path_buf)
        && !roots.contains(&f)
    {
        roots.push(f);
    }
    let mut file_rules = None;
    'outer: for root in roots {
        for rel in [".seimei/workers.md", "WORKERS.md"] {
            let p = root.join(rel);
            if !p.is_file() || permissions::path_denied(&p, denied) {
                continue;
            }
            if let Ok(c) = std::fs::canonicalize(&p)
                && permissions::path_denied(&c, denied)
            {
                continue;
            }
            if let Ok(txt) = std::fs::read_to_string(&p)
                && !txt.trim().is_empty()
            {
                file_rules = Some(txt.trim().to_string());
                break 'outer;
            }
        }
    }
    let parts: Vec<&str> =
        [brief_prefix.map(str::trim).filter(|s| !s.is_empty()), file_rules.as_deref()].into_iter().flatten().collect();
    if parts.is_empty() {
        return None;
    }
    let combined = parts.join("\n\n");
    if combined.chars().count() > PROJECT_WORKER_RULES_MAX {
        Some(format!(
            "{}\n[... truncated at {PROJECT_WORKER_RULES_MAX} chars]",
            chars(&combined, PROJECT_WORKER_RULES_MAX).trim_end()
        ))
    } else {
        Some(combined)
    }
}

#[derive(Clone, Debug)]
pub struct LockSpec {
    pub check_command: Option<Vec<String>>,
    pub timeout: Duration,
}

pub fn locks_from(cfg: Option<&toml::Table>) -> BTreeMap<String, LockSpec> {
    let mut out = BTreeMap::new();
    let Some(tbl) = cfg else { return out };
    for (k, v) in tbl {
        let Some(t) = v.as_table() else { continue };
        let check_command = t.get("check_command").and_then(|v| crate::config::parse_command_argv(v).ok());
        let timeout = t
            .get("timeout_secs")
            .and_then(|x| x.as_integer())
            .filter(|&n| n > 0)
            .map_or(DEFAULT_LOCK_CHECK_TIMEOUT, |n| Duration::from_secs(n as u64));
        out.insert(k.clone(), LockSpec { check_command, timeout });
    }
    out
}

#[derive(Clone, Debug, Default)]
pub struct Agent {
    pub label: Option<String>,
    pub command: String,
    pub args: Vec<String>,
    pub env: Vec<(String, String)>,
    pub protocol: String,
    pub model: Option<String>,
    pub models: Vec<String>,
    pub efforts: Vec<String>,
    pub default_effort: Option<String>,
    pub account_command: Option<String>,
    pub usage: bool,
    pub usage_command: Option<Vec<String>>,
    pub usage_timeout_secs: Option<u64>,
    pub usage_ttl_secs: Option<u64>,
}

pub fn agents_from(cfg: Option<&toml::Table>) -> BTreeMap<String, Agent> {
    let mut out = BTreeMap::new();
    let Some(tbl) = cfg else { return out };
    for (name, v) in tbl {
        let Some(t) = v.as_table() else { continue };
        let cmd = t.get("command").and_then(|x| x.as_str()).map(str::trim).unwrap_or("");
        if cmd.is_empty() {
            continue;
        }
        let strs = |k: &str| {
            t.get(k)
                .and_then(|x| x.as_array())
                .into_iter()
                .flatten()
                .filter_map(|x| x.as_str().map(String::from))
                .collect::<Vec<_>>()
        };
        let env = t
            .get("env")
            .and_then(|x| x.as_table())
            .into_iter()
            .flatten()
            .filter_map(|(k, v)| v.as_str().map(|s| (k.clone(), s.into())))
            .collect();
        let opt_s =
            |k: &str| t.get(k).and_then(|x| x.as_str()).map(str::trim).filter(|s| !s.is_empty()).map(String::from);
        let pos_u64 = |k: &str| t.get(k).and_then(|x| x.as_integer()).filter(|&n| n > 0).map(|n| n as u64);
        out.insert(
            name.clone(),
            Agent {
                label: opt_s("label"),
                command: expand(cmd),
                args: strs("args"),
                env,
                protocol: opt_s("protocol").unwrap_or_else(|| "acp".into()),
                model: opt_s("model"),
                models: strs("models"),
                efforts: strs("efforts"),
                default_effort: opt_s("default_effort"),
                account_command: opt_s("account_command").map(|s| expand(&s)),
                usage: t.get("usage").and_then(|x| x.as_bool()).unwrap_or(true),
                usage_command: t.get("usage_command").and_then(|v| crate::config::parse_command_argv(v).ok()),
                usage_timeout_secs: pos_u64("usage_timeout_secs"),
                usage_ttl_secs: pos_u64("usage_ttl_secs"),
            },
        );
    }
    out
}

pub fn slug(name: &str) -> String {
    let low = name.to_lowercase();
    let s = NON_SLUG.replace_all(&low, "-");
    let s = s.trim_matches('-');
    let s = chars(s, 32).trim_end_matches('-').to_string();
    if s.is_empty() { "worker".into() } else { s }
}

pub fn title_of(task: &str, name: &str) -> String {
    static LEAD: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^\s*(#\d+\b|\([^)]*\))[\s:,.;-]*").unwrap());
    static ASIDE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^\s*\([^)]*\)[\s:,.;-]*").unwrap());
    let line = ASIDE.replace(&LEAD.replace(&first_line(task, 400), ""), "").into_owned();
    let (mut end, mut prev) = (line.len(), None);
    for (i, c) in line.char_indices() {
        if c.is_whitespace() && matches!(prev, Some('.' | '!' | '?')) {
            end = i;
            break;
        }
        prev = Some(c);
    }
    let line = line[..end].trim_end_matches(['.', ':']);
    let mut it = line.chars();
    let mut line: String = it.next().map(|c| c.to_uppercase().chain(it).collect()).unwrap_or_default();
    if line.chars().count() > 60 {
        let head = chars(&line, 60);
        let cut = head.rsplit_once(' ').map_or(head.as_str(), |(a, _)| a);
        line = format!("{}…", cut.trim_end_matches([',', ';', ':', '-']));
    }
    if line.is_empty() { name.into() } else { line }
}

pub fn first_line(text: &str, n: usize) -> String {
    let line = text.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or("");
    if line.chars().count() <= n { line.into() } else { format!("{}…", chars(line, n.saturating_sub(1))) }
}

pub fn write_long_report(workers_dir: &Path, id: &str, text: &str) -> Option<PathBuf> {
    let path = workers_dir.join(format!("{id}.report.md"));
    if text.trim().chars().count() > END_WAKEUP_CHARS {
        let _ = crate::util::write_file(&path, text.as_bytes());
        Some(path)
    } else {
        let _ = std::fs::remove_file(&path);
        None
    }
}

pub type Batch = Vec<(String, String, bool, u32)>;

#[derive(Debug, PartialEq)]
pub enum Out {
    Wake(String),
    Note(String, String),
}

pub fn queue(batch: &mut Batch, line: &str, urgent: bool, key: Option<&str>) {
    let k = key.unwrap_or(line).to_string();
    let mut prev = None;
    if let Some(pos) = batch.iter().position(|(ek, _, _, _)| ek == &k) {
        prev = Some(batch.remove(pos));
    }
    if line.is_empty() {
        batch.push((k, String::new(), false, 0));
        return;
    }
    let (was_u, was_n) = prev.map_or((false, 0), |(_, _, u, n)| (u, n));
    let n = if key.is_none() { was_n + 1 } else { 1 };
    batch.push((k, line.into(), urgent || was_u, n));
}

pub fn flushed(batch: &Batch) -> Vec<Out> {
    let (mut out, mut items) = (vec![], vec![]);
    for (k, line, urgent, n) in batch {
        if line.is_empty() {
            out.push(Out::Note(String::new(), format!("w:{k}")));
        } else {
            let shown = if *n > 1 { format!("{line} (×{n})") } else { line.clone() };
            items.push((k, shown, *urgent));
        }
    }
    if items.is_empty() {
        return out;
    }
    if items.iter().any(|(_, _, u)| *u) {
        let body = if items.len() == 1 {
            items[0].1.clone()
        } else {
            format!("Events:\n- {}", items.iter().map(|(_, s, _)| s.as_str()).collect::<Vec<_>>().join("\n- "))
        };
        out.push(Out::Wake(body));
    } else {
        for (k, shown, _) in items {
            out.push(Out::Note(shown, format!("w:{k}")));
        }
    }
    out
}

pub fn peer_cap(a: &Record, b: &Record) -> u32 {
    let cap = match (a.max_peer_turns, b.max_peer_turns) {
        (Some(x), Some(y)) => x.min(y),
        (Some(x), None) | (None, Some(x)) => x,
        (None, None) => DEFAULT_MAX_PEER_TURNS,
    };
    cap.clamp(1, HARD_MAX_PEER_TURNS)
}

pub(crate) fn retitle(path: &Path, session_id: &str, title: &str) -> std::io::Result<()> {
    let mut f = std::fs::OpenOptions::new().read(true).append(true).open(path)?;
    let needs_nl = f.metadata()?.len() > 0 && {
        use std::io::{Read, Seek, SeekFrom};
        f.seek(SeekFrom::End(-1))?;
        let mut b = [0u8; 1];
        f.read_exact(&mut b).is_ok() && b[0] != b'\n'
    };
    if needs_nl {
        f.write_all(b"\n")?;
    }
    writeln!(f, "{}", json!({"type": "custom-title", "customTitle": title, "sessionId": session_id}))
}

#[derive(Default)]
pub struct Summon {
    pub name: String,
    pub task: String,
    pub cwd: String,
    pub model: String,
    pub effort: Option<String>,
    pub context: String,
    pub subagents: String,
    pub project: Option<String>,
    pub link: Option<String>,
    pub tools: Vec<String>,
    pub mode: Option<String>,
    pub harness: Option<String>,
    pub account: Option<String>,
    pub parent_id: Option<String>,
    pub thread_id: Option<String>,
    pub worktree: Option<String>,
    pub base_ref: Option<String>,
    pub quiet: bool,
    pub ephemeral: bool,
    pub timeout_mins: Option<u32>,
    pub handoff_from: Option<String>,
    pub role: Option<String>,
    pub can_message: Vec<String>,
    pub max_peer_turns: Option<u32>,
    pub lock: Option<String>,
    pub after: Vec<String>,
    pub after_handoff: Option<bool>,
    pub workspace_id: Option<String>,
    pub cohort: Option<String>,
    pub arrival: Option<String>,
    pub cohort_timeout_secs: Option<f64>,
    pub cohort_fail_fast: bool,
}

pub struct Parts {
    pub events: Arc<EventLog>,
    pub board: Arc<Mutex<Board>>,
    pub usage: Arc<Usage>,
    pub approvals: Arc<Approvals>,
    pub audit: Arc<Audit>,
    pub terminal: String,
    pub plugins: Arc<Plugins>,
}

pub struct Adoption {
    pub name: String,
    pub session_id: String,
    pub cwd: String,
    pub harness: Option<String>,
    pub model: String,
    pub effort: Option<String>,
    pub context: String,
    pub origin: String,
    pub project: Option<String>,
    pub link: Option<String>,
}

pub trait Listener: Send + Sync {
    fn wake(&self, text: &str);
    fn note(&self, text: &str, key: Option<&str>);
    fn session_id(&self) -> Option<String>;
    fn rate_limit(&self, info: &Value, harness: &str, from: &str, session: &str);
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Tune {
    pub t: f64,
    pub by: String,
    pub what: String,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Nudge {
    pub task: String,
    pub calls: u64,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Released {
    pub at: f64,
    pub path: Option<String>,
    pub offset: u64,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Record {
    pub id: String,
    pub name: String,
    pub task: String,
    pub cwd: String,
    pub model: String,
    pub effort: Option<String>,
    pub effort_next: Option<String>,
    pub context_cap: String,
    pub subagents: String,
    pub session_id: String,
    pub started: bool,
    pub state: String,
    pub created: f64,
    pub updated: f64,
    pub summary: String,
    pub result: String,
    pub question: Option<String>,
    pub doing: Value,
    pub card: Option<String>,
    pub mode: Option<String>,
    pub quiet: bool,
    #[serde(skip_serializing_if = "is_false")]
    pub ephemeral: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub timeout_mins: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub timeout_at: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub role: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub parent_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub thread_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub project: Option<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub can_message: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max_peer_turns: Option<u32>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub peer_turns: BTreeMap<String, u32>,
    #[serde(skip_serializing_if = "is_zero_u64")]
    pub compactions: u64,
    pub harness: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub account: Option<String>,
    pub tools: Vec<String>,
    pub tunes: Vec<Tune>,
    pub turns: u64,
    pub resumes: Vec<f64>,
    pub nudge: Nudge,
    #[serde(rename = "laptop_window")]
    pub server_window: Value,
    pub released: Option<Released>,
    pub adopted: Option<String>,
    pub worktree: Option<Worktree>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub lock: Option<String>,
    #[serde(skip_serializing_if = "is_false")]
    pub lock_held: bool,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub after: Vec<String>,
    #[serde(skip_serializing_if = "is_false")]
    pub after_handoff: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub blocked_reason: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub queued_task: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub queued_worktree: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub queued_base_ref: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub workspace_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cohort: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub arrival: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub thread: Option<Thread>,
    #[serde(flatten)]
    pub other: Map<String, Value>,
}

impl Record {
    pub fn project_dir(&self) -> &str {
        self.worktree.as_ref().map_or(&self.cwd, |t| &t.repo)
    }
    pub fn parse(mut v: Value) -> serde_json::Result<Record> {
        if let Some(o) = v.as_object_mut() {
            o.retain(|_, x| !x.is_null());
        }
        serde_json::from_value(v)
    }
}

pub(super) struct Brief {
    pub project: Value,
    pub context: Value,
    pub effort_now: Value,
}

pub(super) fn brief_of(r: &Record) -> Brief {
    let b = transcript(&r.session_id, &r.cwd).and_then(|p| crate::transcripts::brief(&p).ok()).unwrap_or(Value::Null);
    let cap = CONTEXTS.iter().find(|(k, _)| *k == r.context_cap).map_or(1_000_000.0, |(_, v)| *v);
    let tokens = b["tokens"].as_u64().unwrap_or(0);
    let context =
        if tokens > 0 { json!((100.0 * tokens as f64 / cap).round().min(100.0)) } else { b["context"].clone() };
    let project = if b["project"].as_str().is_some_and(|p| !p.is_empty()) {
        b["project"].clone()
    } else {
        json!(crate::transcripts::project_of(&format!("{}/x", r.project_dir())))
    };
    Brief { project, context, effort_now: b["effort"].clone() }
}

pub(super) enum Cmd {
    Start(oneshot::Sender<Result<(), String>>),
    Up(oneshot::Sender<bool>),
    Send {
        text: String,
        shown: Option<String>,
        files: Vec<Value>,
        extra: Map<String, Value>,
        done: oneshot::Sender<Result<(), String>>,
    },
    Quiet {
        text: String,
        done: oneshot::Sender<Result<String, String>>,
    },
    Stop,
    Tune {
        effort: Option<String>,
        model: Option<String>,
        quiet: Option<bool>,
        by: String,
        done: oneshot::Sender<Result<Vec<String>, String>>,
    },
    SetMode {
        mode: String,
        done: oneshot::Sender<Result<(), String>>,
    },
    EvictIdle,
    Close(oneshot::Sender<()>),
}

pub struct Worker {
    pub id: String,
    pub log: EventLog,
    rec: Mutex<Record>,
    pool: Weak<Pool>,
    tx: Mutex<Option<mpsc::UnboundedSender<Cmd>>>,
    asked: AtomicU64,
    cards: Mutex<BTreeMap<u64, String>>,
    calls: Arc<AtomicU64>,
    send_gen: AtomicU64,
    handoff_gen: AtomicU64,
    tools_stale: AtomicBool,
    worktree_lock: tokio::sync::RwLock<()>,
    flash_lock: Mutex<()>,
}

impl Worker {
    pub(super) fn new(rec: Record, log: EventLog, pool: Weak<Pool>) -> Arc<Worker> {
        Arc::new(Worker {
            id: rec.id.clone(),
            log,
            rec: Mutex::new(rec),
            pool,
            tx: Mutex::default(),
            asked: AtomicU64::new(0),
            cards: Mutex::default(),
            calls: Arc::new(AtomicU64::new(0)),
            send_gen: AtomicU64::new(1),
            handoff_gen: AtomicU64::new(0),
            tools_stale: AtomicBool::new(false),
            worktree_lock: tokio::sync::RwLock::new(()),
            flash_lock: Mutex::default(),
        })
    }

    pub(super) fn pool(&self) -> Arc<Pool> {
        self.pool.upgrade().expect("pool outlives workers")
    }
    pub fn rec(&self) -> Record {
        self.rec.lock().unwrap().clone()
    }
    pub fn with_rec<R>(&self, f: impl FnOnce(&Record) -> R) -> R {
        f(&self.rec.lock().unwrap())
    }
    pub fn name(&self) -> String {
        self.rec.lock().unwrap().name.clone()
    }
    pub fn state(&self) -> String {
        self.rec.lock().unwrap().state.clone()
    }
    pub fn is_thread(&self) -> bool {
        self.rec.lock().unwrap().thread.is_some()
    }
    pub fn effort_pending(&self) -> bool {
        self.rec.lock().unwrap().effort_next.is_some()
    }
    pub fn agent(&self) -> Option<String> {
        self.rec
            .lock()
            .unwrap()
            .harness
            .as_deref()
            .map(hmod::canonical_id)
            .filter(|h| !h.is_empty() && !hmod::is_builtin(h))
            .map(String::from)
    }
    pub fn is_agy(&self) -> bool {
        self.agent().is_some_and(|a| self.pool().registry().get(&a).is_some_and(|e| e.is_agy()))
    }
    pub fn freshness_stats(&self) -> (i64, u64) {
        let (sid, cp) = self.with_rec(|r| (r.session_id.clone(), r.compactions));
        if self.is_agy() {
            (crate::agy::context_used(None, &sid), cp.max(crate::agy::checkpoint_count(None, &sid) as u64))
        } else {
            (0, cp)
        }
    }
    pub(crate) fn default_harness_only(&self, what: &str) -> Result<(), String> {
        if let Some(a) = self.agent() {
            Err(format!("{} runs on the ACP agent {a}, which cannot {what}", self.name()))
        } else {
            Ok(())
        }
    }
    pub fn mode(&self) -> String {
        self.with_rec(|r| r.mode.clone().filter(|m| !m.is_empty()).unwrap_or_else(|| self.pool().mode.clone()))
    }
    pub fn granted(&self) -> Vec<String> {
        let enabled = self.pool().plugins.names();
        self.with_rec(|r| r.tools.iter().filter(|t| enabled.contains(t)).cloned().collect())
    }

    pub(super) fn edit<R>(&self, f: impl FnOnce(&mut Record) -> R) -> R {
        f(&mut self.rec.lock().unwrap())
    }

    pub(super) fn set(&self, state: &str, f: impl FnOnce(&mut Record)) {
        let (is_thread, has_ws, auto_note) = self.edit(|r| {
            r.state = state.into();
            r.updated = now();
            if !ACTIVE.contains(&state) {
                r.doing = Value::Null;
            }
            f(r);
            let note = if state == "asking" {
                r.question.clone()
            } else if matches!(state, "done" | "failed" | "stopped" | "interrupted") && !r.summary.is_empty() {
                Some(r.summary.clone())
            } else {
                None
            };
            (r.thread.is_some(), r.workspace_id.is_some(), note)
        });
        let pool = self.pool();
        if is_thread {
            pool.changed_threads();
        } else {
            pool.changed_workers();
            if has_ws {
                pool.changed_threads();
            }
            pool.board.lock().unwrap().follow_with_note(&self.id, state, auto_note.as_deref());
        }
    }

    pub(super) fn add(&self, ev: Value) {
        let _g = self.flash_lock.lock().unwrap();
        let _ = self.log.add(ev);
        let pool = self.pool();
        let kind = if self.is_thread() { "t" } else { "w" };
        pool.events.flash(json!({"type": kind, "id": self.id}));
    }

    fn cmd(self: &Arc<Self>, c: Cmd) {
        let mut g = self.tx.lock().unwrap();
        if g.as_ref().is_none_or(|tx| tx.is_closed()) {
            let (tx, rx) = mpsc::unbounded_channel();
            *g = Some(tx);
            tokio::spawn(Session::new(self.clone(), self.pool()).run(rx));
        }
        let _ = g.as_ref().unwrap().send(c);
    }

    pub(super) async fn rpc<R>(self: &Arc<Self>, make: impl FnOnce(oneshot::Sender<R>) -> Cmd) -> Option<R> {
        let (tx, rx) = oneshot::channel();
        self.cmd(make(tx));
        rx.await.ok()
    }

    pub fn prompt(&self) -> String {
        let pool = self.pool();
        if self.is_thread() {
            return thread::prompt(&pool.about);
        }
        let r = self.rec();
        let subagents_line =
            if r.subagents.is_empty() { String::new() } else { format!("Subagents default to `{}`.", r.subagents) };
        let steps_line = if r.ephemeral {
            String::new()
        } else {
            "Start with a short step list (3-8 steps) and keep it current as you go.".into()
        };
        let mut out = PROMPT
            .replace("{name}", &r.name)
            .replace("{subagents_line}", &subagents_line)
            .replace("{steps_line}", &steps_line)
            .replace("{about}", &pool.about);
        if r.role.as_deref() == Some("gate") {
            out.push_str(GATE_ROLE_NOTE);
        }
        if let Some(wt) = r.worktree.as_ref().filter(|w| !w.removed) {
            out.push_str(&format!("\n\nYou work in a git worktree of your own, {}, on branch {} of {}: commit your work there, on that branch.", wt.path, wt.branch, wt.repo));
        }
        let notes = pool.plugins.worker_notes();
        if !notes.is_empty() {
            out.push_str(&format!("\n\n{notes}"));
        }
        if !r.can_message.is_empty() {
            let names: Vec<String> = r
                .can_message
                .iter()
                .map(|id| pool.get(id).map_or_else(|| id.clone(), |w| format!("{} ({id})", w.name())))
                .collect();
            out.push_str(&format!(
                "\n\nLinked peers you may message via `message_peer`: {}. Max peer turns: {}.",
                names.join(", "),
                r.max_peer_turns.unwrap_or(DEFAULT_MAX_PEER_TURNS)
            ));
        }
        let granted = self.granted();
        if !granted.is_empty() {
            let pp = pool.plugins.prompt(Some(&granted));
            if !pp.is_empty() {
                out.push_str(&format!("\n\n{pp}"));
            }
        }
        if let Some(rules) = load_project_worker_rules(
            Path::new(&r.cwd),
            r.worktree.as_ref().map(|w| Path::new(w.repo.as_str())),
            &pool.denied(),
            pool.brief_prefix.get().map(String::as_str),
        ) {
            out = format!("[project worker rules]\n{rules}\n\n{out}");
        }
        out
    }

    pub async fn send(self: &Arc<Self>, text: &str, shown: Option<&str>, files: Vec<Value>) -> Result<(), String> {
        self.send_with(text, shown, files, Map::new()).await
    }

    pub async fn send_with(
        self: &Arc<Self>,
        text: &str,
        shown: Option<&str>,
        files: Vec<Value>,
        extra: Map<String, Value>,
    ) -> Result<(), String> {
        let _wt = self.worktree_lock.read().await;
        self.send_locked(text, shown, files, extra).await
    }

    async fn send_locked(
        self: &Arc<Self>,
        text: &str,
        shown: Option<&str>,
        files: Vec<Value>,
        extra: Map<String, Value>,
    ) -> Result<(), String> {
        if self.state() == "released" {
            return Err(format!(
                "{} is now your own session. Message it there, or tap Hand off to return it.",
                self.name()
            ));
        }
        if self.open_on_server() {
            return Err(format!("{} is open on the server; message it there, or close that window first", self.name()));
        }
        self.log.set_cache(EV_CACHE);
        self.rpc(|done| Cmd::Send { text: text.into(), shown: shown.map(String::from), files, extra, done })
            .await
            .unwrap_or_else(|| Err("its session ended".into()))
    }

    pub async fn stop(self: &Arc<Self>) {
        if matches!(self.state().as_str(), "queued" | "blocked") {
            self.set("stopped", |r| {
                r.lock_held = false;
                r.queued_task = None;
                r.queued_worktree = None;
                r.queued_base_ref = None;
                r.summary = "Stopped while queued".into();
            });
            self.pool().report(self, "stopped", "");
            return;
        }
        self.cmd(Cmd::Stop);
    }

    pub async fn start(self: &Arc<Self>) -> Result<bool, String> {
        self.rpc(Cmd::Start).await.unwrap_or_else(|| Err("session actor closed".into()))?;
        tokio::time::sleep(START_SETTLE).await;
        Ok(self.rpc(Cmd::Up).await.unwrap_or(false))
    }

    pub async fn let_go(self: &Arc<Self>) {
        let tx = self.tx.lock().unwrap().take();
        if let Some(tx) = tx {
            let (done_tx, done_rx) = oneshot::channel();
            if tx.send(Cmd::Close(done_tx)).is_ok() {
                let _ = tokio::time::timeout(Duration::from_secs(10), done_rx).await;
            }
        }
    }

    pub fn on_server(&self) -> bool {
        let (st, sid, win) = self.with_rec(|r| (r.state.clone(), r.session_id.clone(), r.server_window.clone()));
        if st != "laptop" {
            return false;
        }
        if let Some(w) = self.pool().plugins.windows()
            && !win.is_null()
            && w.window_open(&win) == Some(true)
        {
            return true;
        }
        if self.agent().is_some() {
            sessions::open_outside(&sid)
        } else {
            sessions::live(&Own::new()).iter().any(|s| s.is(&sid))
        }
    }

    fn open_on_server(&self) -> bool {
        if self.on_server() {
            return true;
        }
        if self.state() == "laptop" {
            self.set("done", |r| r.server_window = Value::Null);
        }
        false
    }

    async fn to_server(
        self: &Arc<Self>,
        title: &str,
        extra: &[&str],
        retitle_as: Option<&str>,
    ) -> Result<Option<Value>, String> {
        let pool = self.pool();
        let argv = pool.resume_argv(self)?;
        if !self.with_rec(|r| r.started) {
            return Err("it has no session yet".into());
        }
        if ACTIVE.contains(&self.state().as_str()) {
            self.stop().await;
            for _ in 0..60 {
                tokio::time::sleep(Duration::from_millis(500)).await;
                if !ACTIVE.contains(&self.state().as_str()) {
                    break;
                }
            }
            if ACTIVE.contains(&self.state().as_str()) {
                return Err("it did not stop in 30 s".into());
            }
        }
        self.let_go().await;
        let (sid, cwd) = self.with_rec(|r| (r.session_id.clone(), r.cwd.clone()));
        if let Some(t) = retitle_as
            && self.agent().is_none()
            && let Some(p) = transcript(&sid, &cwd)
        {
            let _ = retitle(&p, &sid, t);
        }
        pool.open_argv(argv, &cwd, title, extra).await
    }

    pub async fn hand_over(self: &Arc<Self>) -> Result<Option<Value>, String> {
        if self.state() == "released" {
            return Err("it is your session already".into());
        }
        if self.open_on_server() {
            return Err("it is already open on the server".into());
        }
        let win = self.to_server(&format!("shikigami {}", self.name()), &[], None).await?;
        self.set("laptop", |r| {
            r.summary = "Open on the server.".into();
            r.server_window = win.as_ref().map_or(Value::Null, |w| w["id"].clone());
        });
        Ok(win)
    }

    pub async fn release(self: &Arc<Self>) -> Result<Option<Value>, String> {
        if self.state() == "released" {
            return Err("it is your session already".into());
        }
        let name = self.name();
        let win = if self.open_on_server() {
            None
        } else {
            let extra: Vec<&str> = if self.agent().is_none() { vec!["--name", &name] } else { vec![] };
            self.to_server(&name, &extra, Some(&name)).await?
        };
        let (sid, cwd) = self.with_rec(|r| (r.session_id.clone(), r.cwd.clone()));
        let path = transcript(&sid, &cwd);
        let offset = path.as_deref().and_then(|p| std::fs::metadata(p).ok()).map_or(0, |m| m.len());
        self.set("released", |r| {
            r.released = Some(Released { at: now(), path: path.map(|p| p.display().to_string()), offset });
            r.summary = "You took it over.".into();
            r.question = None;
            r.server_window = Value::Null;
        });
        self.add(json!({"type": "system", "text": "You took it over."}));
        let pool = self.pool();
        pool.plugins.forget(&format!("shikigami {name}"), Some(&self.id));
        if let Some((tid, _)) = pool.current(&self.id) {
            let f = crate::tasks::Fields { owner: Some("you".into()), ..Default::default() };
            let _ = pool.board.lock().unwrap().update(&tid, &f);
        }
        Ok(win)
    }

    pub async fn tune(
        self: &Arc<Self>,
        effort: Option<&str>,
        model: Option<&str>,
        quiet: Option<bool>,
        by: &str,
    ) -> Result<Vec<String>, String> {
        if self.state() == "released" {
            return Err(format!("{} is now your own session.", self.name()));
        }
        if let Some(a_id) = self.agent() {
            let models = self.pool().agent(&a_id).map(|a| a.models).unwrap_or_default();
            if effort.is_some() || (model.is_some() && models.is_empty()) {
                return self.default_harness_only("change its effort or model").map(|()| vec![]);
            }
            if let Some(m) = model
                && !models.iter().any(|x| x == m)
            {
                return Err(format!("model is one of {}", models.join(", ")));
            }
        } else {
            if let Some(e) = effort
                && !EFFORTS.contains(&e)
            {
                return Err(format!("effort is one of {}", EFFORTS.join(", ")));
            }
            if let Some(m) = model
                && !MODELS.contains(&m)
            {
                return Err(format!("model is one of {}", MODELS.join(", ")));
            }
        }
        self.rpc(|done| Cmd::Tune {
            effort: effort.map(String::from),
            model: model.map(String::from),
            quiet,
            by: by.into(),
            done,
        })
        .await
        .unwrap_or_else(|| Err("its session ended".into()))
    }

    pub async fn set_mode(self: &Arc<Self>, mode: &str) -> Result<(), String> {
        if !permissions::MODES.contains(&mode) {
            return Err(format!("mode is one of {}", permissions::MODES.join(", ")));
        }
        self.rpc(|done| Cmd::SetMode { mode: mode.into(), done })
            .await
            .unwrap_or_else(|| Err("its session ended".into()))
    }

    fn mark_handed_off(&self, epoch: u64) {
        self.handoff_gen.store(epoch, Ordering::SeqCst);
    }

    fn take_handed_off(&self) -> bool {
        let g = self.send_gen.load(Ordering::SeqCst);
        self.handoff_gen.compare_exchange(g, 0, Ordering::SeqCst, Ordering::SeqCst).is_ok()
    }

    pub(crate) async fn call_async(self: &Arc<Self>, tool: &str, a: &Value) -> Value {
        if self.is_thread() {
            return self.call_workspace(tool, a).await;
        }
        if tool == "message_peer" {
            return self.call_message_peer(a).await;
        }
        self.call(tool, a)
    }

    async fn call_workspace(self: &Arc<Self>, tool: &str, a: &Value) -> Value {
        let pool = self.pool();
        match tool {
            "summon" => tools::call_summon_with(&pool, None, a, Some(&self.id)).await,
            "workers" => {
                let mut rows = vec![];
                for cw in pool.workspace_workers(&self.id) {
                    let r = cw.rec();
                    let mut line = format!("{} ({}): {}", r.name, r.id, r.state);
                    if let Some(c) = &r.cohort {
                        line.push_str(&format!(", cohort {c}"));
                    }
                    if !r.summary.is_empty() {
                        line.push_str(&format!(": {}", first_line(&r.summary, 160)));
                    }
                    rows.push(line);
                }
                if rows.is_empty() {
                    tools::text("No child shikigami in this project yet.", false)
                } else {
                    tools::text(&rows.join("\n"), false)
                }
            }
            "peek" => {
                let key = as_text(&a["worker"]);
                let Some(cw) = pool
                    .workspace_workers(&self.id)
                    .into_iter()
                    .find(|w| w.id == key || w.name().eq_ignore_ascii_case(key.trim()))
                else {
                    return tools::text(&format!("No child shikigami named \"{key}\" in this project."), true);
                };
                if crate::util::flag(&a["flush"])
                    && let Some(cid) = pool.cohort_holds_worker(&cw.id)
                {
                    pool.flush_cohort(&cid, "peek");
                }
                let r = cw.rec();
                let head = format!("{} ({}) [{}]:", r.name, r.id, r.state);
                let path = pool.state().join("workers").join(format!("{}.jsonl", r.id));
                if crate::util::flag(&a["full"]) {
                    let last = tools::peek_log_last_assistant(&path)
                        .or_else(|| (!r.result.is_empty()).then(|| r.result.clone()));
                    tools::text(&tools::whole(&head, last.as_deref(), &path.display().to_string()), false)
                } else {
                    let count = a["count"].as_u64().unwrap_or(30).clamp(1, 200) as usize;
                    let lines = tools::peek_log_recent(&path, count);
                    tools::text(&tools::capped(&head, &lines, &path.display().to_string()), false)
                }
            }
            "message" => {
                let key = as_text(&a["worker"]);
                let body = as_text(&a["text"]);
                if key.trim().is_empty() || body.trim().is_empty() {
                    return tools::text("worker and text are required", true);
                }
                let Some(cw) = pool
                    .workspace_workers(&self.id)
                    .into_iter()
                    .find(|w| w.id == key || w.name().eq_ignore_ascii_case(key.trim()))
                else {
                    return tools::text(&format!("No child shikigami named \"{key}\" in this project."), true);
                };
                match cw.send(&body, Some(&body), vec![]).await {
                    Ok(()) => tools::text(&format!("Sent to {}.", cw.name()), false),
                    Err(e) => tools::text(&e, true),
                }
            }
            "stop" => {
                if let Some(cid) = a["cohort"].as_str().map(str::trim).filter(|s| !s.is_empty()) {
                    let Some(c) = pool.cohort(cid) else {
                        return tools::text(&format!("No cohort named \"{cid}\"."), true);
                    };
                    if c.workspace_id.as_deref() != Some(self.id.as_str()) {
                        return tools::text(&format!("Cohort \"{cid}\" does not belong to this project."), true);
                    }
                    for wid in &c.members {
                        if let Some(cw) = pool.get(wid)
                            && stoppable(&cw.state())
                        {
                            cw.stop().await;
                        }
                    }
                    pool.flush_cohort(&c.id, "stop");
                    return tools::text(&format!("Stopped cohort \"{}\".", c.id), false);
                }
                let key = as_text(&a["worker"]);
                let Some(cw) = pool
                    .workspace_workers(&self.id)
                    .into_iter()
                    .find(|w| w.id == key || w.name().eq_ignore_ascii_case(key.trim()))
                else {
                    return tools::text(&format!("No child shikigami named \"{key}\" in this project."), true);
                };
                cw.stop().await;
                if let Some(cid) = pool.cohort_holds_worker(&cw.id) {
                    pool.flush_cohort(&cid, "stop");
                }
                tools::text(&format!("Stopping {}.", cw.name()), false)
            }
            "archive" => {
                let key = as_text(&a["worker"]);
                let Some(cw) = pool
                    .workspace_workers(&self.id)
                    .into_iter()
                    .find(|w| w.id == key || w.name().eq_ignore_ascii_case(key.trim()))
                else {
                    return tools::text(&format!("No child shikigami named \"{key}\" in this project."), true);
                };
                if !archive::ENDED.contains(&cw.state().as_str()) {
                    return tools::text(&format!("{} has not ended ({}); stop it first.", cw.name(), cw.state()), true);
                }
                match pool.set_archived(&cw, true) {
                    Ok(()) => tools::text(&format!("Archived {}.", cw.name()), false),
                    Err(e) => tools::text(&e.to_string(), true),
                }
            }
            _ => tools::text(&format!("Unknown project tool: {tool}"), true),
        }
    }

    fn call(self: &Arc<Self>, tool: &str, a: &Value) -> Value {
        let pool = self.pool();
        let name = self.name();
        match tool {
            "ask" => {
                let q = as_text(&a["question"]).trim().to_string();
                if q.is_empty() {
                    return tools::text("question is required", true);
                }
                self.set("asking", |r| r.question = Some(q.clone()));
                pool.report(self, "asking", &q);
                tools::text("Asked. The answer arrives as your next message; end your turn now.", false)
            }
            "board" => {
                let (act, id) = (as_text(&a["action"]), as_text(&a["id"]));
                let res = match act.as_str() {
                    "start" => {
                        pool.board.lock().unwrap().start(&self.id, &name, &self.state(), &id).map_err(|e| e.to_string())
                    }
                    "ship" => pool.board.lock().unwrap().ship(&self.id, &name, &id).map_err(|e| e.to_string()),
                    _ => Err("action is start or ship".into()),
                };
                match res {
                    Ok(t) => tools::text(&format!("{} {}: {}.", t.id, t.title, t.state), false),
                    Err(e) => tools::text(&e, true),
                }
            }
            "show_image" | "send_file" | "show_artifact" => {
                let mut from = Map::new();
                from.insert("from".into(), json!(name));
                from.insert("worker".into(), json!(self.id));
                from.insert("lane".into(), json!("c"));
                let res = pool.share_impl(tool, a, &from);
                if res["isError"] != true {
                    let what = if tool == "show_artifact" {
                        format!("shared artifact \"{}\"", as_text(&a["title"]))
                    } else if tool == "show_image" {
                        "showed the user an image".into()
                    } else {
                        format!("sent the user {}", as_text(&a["path"]))
                    };
                    pool.tell(&self.id, &format!("shikigami {name} ({}) {what}", self.id), false, None);
                }
                res
            }
            "after_reboot" => {
                let note = as_text(&a["note"]).trim().to_string();
                if note.is_empty() {
                    return tools::text("note is required", true);
                }
                let Some(w) = pool.watches.get() else {
                    return tools::text("watches are not available", true);
                };
                let rule = crate::watches::NewRule {
                    trigger: "after_reboot".into(),
                    note,
                    by: format!("shikigami {name}"),
                    level: "normal".into(),
                    ..crate::watches::NewRule::default()
                };
                match w.add(rule) {
                    Ok(r) => tools::text(
                        &format!("Noted: seimei hears it at its first start after a reboot ({}).", as_text(&r["id"])),
                        false,
                    ),
                    Err(e) => tools::text(&e, true),
                }
            }
            _ => tools::text(&format!("Unknown tool: {tool}"), true),
        }
    }

    async fn call_message_peer(self: &Arc<Self>, a: &Value) -> Value {
        if self.is_thread() {
            return tools::text("side threads cannot message peers", true);
        }
        let target_key = a["worker"].as_str().or_else(|| a["target"].as_str()).map(str::trim).unwrap_or("");
        let body = as_text(&a["text"]);
        if target_key.is_empty() || body.trim().is_empty() {
            return tools::text("worker and text are required", true);
        }
        let pool = self.pool();
        let Some(target) = pool.find(target_key) else {
            return tools::text(&format!("no shikigami named \"{target_key}\""), true);
        };
        if let Err(e) = pool.check_peer_link(self, &target) {
            return tools::text(&e, true);
        }
        let turn_gen = self.send_gen.load(Ordering::SeqCst);
        let rotate = crate::util::flag(&a["rotate"]);
        let (hop, cap) = match pool.reserve_peer_hop(self, &target) {
            Ok(x) => x,
            Err(e) => return tools::text(&e, true),
        };
        let nonce = hex(&random_bytes(4));
        let header = format!(
            "[peer message from {} ({}) hop {hop}/{cap}]\n--- peer message {nonce} ---\n{body}\n--- end peer message {nonce} ---",
            self.name(),
            self.id
        );
        let (dest, rotated) = if rotate {
            match pool.rotate_from_peer(&target, header, Some((self.id.clone(), hop))).await {
                Ok(fresh) => (fresh, true),
                Err(e) => {
                    pool.rollback_peer_hop(self, &target);
                    return tools::text(&e, true);
                }
            }
        } else {
            let _wt = target.worktree_lock.read().await;
            let was_asking = target.state() == "asking";
            let shown = format!("[from peer {} ({}) hop {hop}/{cap}]\n{body}", self.name(), self.id);
            let mut extra = Map::new();
            extra.insert("from_worker".into(), json!(self.id));
            extra.insert("peer_hop".into(), json!(hop));
            extra.insert("peer_cap".into(), json!(cap));
            if let Err(e) = target.send_locked(&header, Some(&shown), vec![], extra).await {
                pool.rollback_peer_hop(self, &target);
                return tools::text(&e, true);
            }
            if was_asking {
                let _ = pool
                    .events
                    .add(json!({"type": "worker", "event": "settled", "worker": target.id, "name": target.name()}));
            }
            (target.clone(), false)
        };
        self.mark_handed_off(turn_gen);
        let ev = json!({"type": "peer_message", "from": self.id, "from_name": self.name(), "to": dest.id, "to_name": dest.name(), "hop": hop, "cap": cap, "rotated": rotated, "text": chars(&body, 600)});
        self.add(ev.clone());
        let _ = pool.events.add(ev);
        pool.tell(
            &self.id,
            &format!(
                "shikigami {} ({}) messaged {} ({}) (hop {hop}/{cap})",
                self.name(),
                self.id,
                dest.name(),
                dest.id
            ),
            false,
            Some(&format!("peer:{}:{}", self.id, dest.id)),
        );
        let rot = if rotated { " (rotated)" } else { "" };
        tools::text(
            &format!(
                "Sent to peer {} ({}), hop {hop}/{cap}{rot}. End your turn now without extra report text if waiting for their reply.",
                dest.name(),
                dest.id
            ),
            false,
        )
    }
}

struct Side {
    w: Arc<Worker>,
    pool: Arc<Pool>,
}

impl RoleHooks for Side {
    fn worker_id(&self) -> Option<&str> {
        Some(&self.w.id)
    }
    fn mcp_server(&self) -> &'static str {
        "shikigami"
    }
    fn mode(&self) -> String {
        self.w.mode()
    }
    fn check_acp(&self, tool: &str, input: &Value, own: &[String]) -> Mode {
        let (cwd, denied) = (PathBuf::from(self.w.with_rec(|r| r.cwd.clone())), self.pool.denied());
        if self.w.is_thread() {
            acp::acp_thread_mode(tool, input, &cwd, &denied, own)
        } else {
            acp::acp_worker_mode(&self.mode(), tool, input, &cwd, own, &denied)
        }
    }
    fn denied_acp(&self, tool: &str, why: &str) {
        self.w.add(json!({"type": "system", "level": "warn", "text": format!("Blocked {tool}: {why}.")}));
    }
    fn decide(&self, req: PermissionRequest, mode: String) -> BoxFuture<Permission> {
        let (w, pool) = (self.w.clone(), self.pool.clone());
        Box::pin(async move {
            let who = format!("shikigami {}", w.name());
            let w_cb = w.clone();
            let p_cb = pool.clone();
            let waiting = move |target: Option<String>| {
                let seq = w_cb.asked.fetch_add(1, Ordering::SeqCst) + 1;
                let mut cards = w_cb.cards.lock().unwrap();
                match target {
                    Some(t) => {
                        cards.insert(seq, t.clone());
                        let top = cards.values().next_back().cloned();
                        drop(cards);
                        w_cb.edit(|r| r.card = top);
                        p_cb.changed_workers();
                        p_cb.board.lock().unwrap().follow(&w_cb.id, "asking");
                        p_cb.tell(
                            &w_cb.id,
                            &format!("shikigami {} ({}) waits on a permission card: {t}", w_cb.name(), w_cb.id),
                            false,
                            Some(&format!("perm:{}", w_cb.id)),
                        );
                    }
                    None => {
                        cards.pop_first();
                        let top = cards.values().next_back().cloned();
                        drop(cards);
                        w_cb.edit(|r| r.card = top);
                        p_cb.changed_workers();
                    }
                }
            };
            permissions::can_use(&pool.approvals, &who, Some(&w.id), &req, &pool.mode, &mode, Some(&waiting))
                .await
                .permission
        })
    }
    fn spawned(&self, pid: u32) {
        if !self.w.is_thread() {
            self.pool.plugins.root(&format!("shikigami {}", self.w.name()), Some(&self.w.id), Some(pid));
        }
    }
    fn on_nudge(&self, input: &Value) -> Value {
        if self.w.is_thread() || self.w.with_rec(|r| r.ephemeral) {
            return json!({});
        }
        if input.get("agent_id").is_some_and(|a| !a.is_null()) {
            return json!({});
        }
        let tool = input["tool_name"].as_str().unwrap_or("");
        if harness::TODO_TOOLS.contains(&tool) {
            return json!({});
        }
        let Some((tid, _)) = self.pool.current(&self.w.id) else { return json!({}) };
        let empty_steps = self.pool.board.lock().unwrap().find(&tid).is_some_and(|t| t.steps.is_empty());
        if !empty_steps {
            return json!({});
        }
        let n = self.w.edit(|r| {
            if r.nudge.task != tid {
                (r.nudge.task, r.nudge.calls) = (tid.clone(), 0);
            }
            r.nudge.calls += 1;
            r.nudge.calls
        });
        if n == NUDGE_AFTER {
            harness::after_tool_context(
                "Reminder: update your task's step list so the user can see progress on the board.",
            )
        } else {
            json!({})
        }
    }
    fn on_mcp(&self, message: Value) -> BoxFuture<Option<Value>> {
        let w = self.w.clone();
        let spec = if w.is_thread() {
            tools::workspace_spec(&self.pool)
        } else {
            tools::shikigami_spec(w.with_rec(|r| !r.can_message.is_empty()))
        };
        Box::pin(async move {
            tools::serve(&spec, message, |name, args| async move { w.call_async(&name, &args).await }).await
        })
    }
}

#[derive(Default)]
struct PollingDetector {
    batch_had_poll: bool,
    batch_had_other: bool,
    streak: u32,
}

impl PollingDetector {
    fn is_poll(name: &str) -> bool {
        matches!(name, "manage_task" | "schedule" | "TaskOutput")
            || name.ends_with("__manage_task")
            || name.ends_with("__schedule")
    }
    fn on_tool(&mut self, name: &str) {
        if Self::is_poll(name) {
            self.batch_had_poll = true;
        } else {
            self.batch_had_other = true;
        }
    }
    fn on_result(&mut self) -> Option<&'static str> {
        let (p, o) = (std::mem::take(&mut self.batch_had_poll), std::mem::take(&mut self.batch_had_other));
        if p && !o {
            self.streak += 1;
            if self.streak >= 2 {
                self.streak = 0;
                return Some(POLL_STEER);
            }
        } else if o {
            self.streak = 0;
        }
        None
    }
    fn reset(&mut self) {
        *self = Self::default();
    }
}

type DeferredSend = (String, Option<String>, Vec<Value>, Map<String, Value>, oneshot::Sender<Result<(), String>>);
type UserEvCache = HashMap<String, ((u64, u64, u32), Vec<Value>)>;

pub(super) struct Session {
    pub(super) w: Arc<Worker>,
    pub(super) pool: Arc<Pool>,
    session: Option<Box<dyn Harness>>,
    pub(super) turn: bool,
    pub(super) turn_text: bool,
    pub(super) stopping: bool,
    pub(super) stop_due: Option<tokio::time::Instant>,
    pub(super) idle: Option<tokio::time::Instant>,
    grace: Option<tokio::time::Instant>,
    chunk: String,
    chunk_until: Option<tokio::time::Instant>,
    streamed: bool,
    timeout_due: Option<tokio::time::Instant>,
    timeout_nudged: bool,
    timed_out: bool,
    pub(super) last_text: String,
    pub(super) message: String,
    pub(super) aside: Option<oneshot::Sender<Result<String, String>>>,
    tasks: HashSet<String>,
    shells: HashSet<String>,
    shell_wait: bool,
    pending_creates: HashMap<String, String>,
    compact: CompactGuard,
    contract_due: bool,
    deferred_sends: VecDeque<DeferredSend>,
    poll: PollingDetector,
}

impl Session {
    fn new(w: Arc<Worker>, pool: Arc<Pool>) -> Self {
        Self {
            w,
            pool,
            session: None,
            turn: false,
            turn_text: false,
            stopping: false,
            stop_due: None,
            idle: None,
            grace: None,
            chunk: String::new(),
            chunk_until: None,
            streamed: false,
            timeout_due: None,
            timeout_nudged: false,
            timed_out: false,
            last_text: String::new(),
            message: String::new(),
            aside: None,
            tasks: HashSet::new(),
            shells: HashSet::new(),
            shell_wait: false,
            pending_creates: HashMap::new(),
            compact: CompactGuard::default(),
            contract_due: false,
            deferred_sends: VecDeque::new(),
            poll: PollingDetector::default(),
        }
    }

    async fn run(mut self, mut rx: mpsc::UnboundedReceiver<Cmd>) {
        loop {
            let (grace, chunk_at, stop_at, to_at, idle_at) =
                (self.grace, self.chunk_until, self.stop_due, self.timeout_due, self.idle);
            tokio::select! {
                cmd = rx.recv() => match cmd {
                    Some(Cmd::Close(done)) => { self.close().await; let _ = done.send(()); return; }
                    Some(c) => self.command(c).await,
                    None => { self.close().await; return; }
                },
                ev = runtime::next_ev(self.session.as_mut()) => match ev {
                    Some(ev) => self.handle(ev).await,
                    None => self.ended().await,
                },
                _ = tokio::time::sleep_until(grace.unwrap_or_else(far)), if grace.is_some() => self.settle().await,
                _ = tokio::time::sleep_until(chunk_at.unwrap_or_else(far)), if chunk_at.is_some() => self.flush_chunk(),
                _ = tokio::time::sleep_until(stop_at.unwrap_or_else(far)), if stop_at.is_some() => self.stop_timed_out().await,
                _ = tokio::time::sleep_until(to_at.unwrap_or_else(far)), if to_at.is_some() => self.on_timeout().await,
                _ = tokio::time::sleep_until(idle_at.unwrap_or_else(far)), if idle_at.is_some() => {
                    self.idle = None;
                    if !ACTIVE.contains(&self.w.state().as_str()) && self.shells.is_empty() {
                        self.close().await;
                    }
                }
            }
        }
    }

    async fn connect(&mut self) -> Result<(), String> {
        if self.session.is_some() {
            return Ok(());
        }
        let r = self.w.rec();
        let is_thread = r.thread.is_some();
        let is_acp = self.w.agent().is_some();
        let cap = CONTEXTS.iter().find(|(k, _)| *k == r.context_cap).map(|(_, v)| *v);
        let extra_env = if is_acp { vec![] } else { harness::worker_env(&r.subagents, cap) };
        let handler = Arc::new(SessionCallbacks {
            audit: self.pool.audit.clone(),
            state: self.pool.state.clone(),
            calls: self.w.calls.clone(),
            hooks: Arc::new(Side { w: self.w.clone(), pool: self.pool.clone() }),
        });
        let spec = runtime::build_spec(
            &self.pool,
            SpecInput {
                role: if is_thread { Role::Thread } else { Role::Worker },
                label: format!("{} {}", if is_thread { "thread" } else { "shikigami" }, r.name),
                cwd: PathBuf::from(&r.cwd),
                harness: r.harness.clone(),
                model: if is_acp { r.model.clone() } else { crate::plan::get().model_id(&r.model) },
                explicit_model: is_acp.then(|| r.model.clone()),
                effort: r.effort.clone(),
                mode: self.w.mode(),
                prompt: self.w.prompt(),
                extra_env,
                session: r.session_id.clone(),
                fresh: !r.started,
                account: r.account.clone(),
                plugin_who: if is_thread { format!("project {}", r.name) } else { format!("shikigami {}", r.name) },
                worker_id: Some(self.w.id.clone()),
                granted_tools: (!is_thread).then(|| self.w.granted()),
                handler,
            },
        )?;
        let h = hmod::connect(spec).await?;
        self.w.tools_stale.store(false, Ordering::SeqCst);
        let sid = h.session_id();
        let acct = h.account();
        if !is_thread {
            self.pool.plugins.root(&format!("shikigami {}", r.name), Some(&self.w.id), h.pid());
        }
        let was_started = self.w.edit(|rec| {
            let prev = rec.started;
            if let Some(a) = acct {
                rec.account = Some(a);
            }
            rec.session_id = sid.clone();
            rec.started = true;
            prev
        });
        if was_started {
            let hk = self.pool.harness_key(r.harness.as_deref());
            runtime::on_session_resume(self.pool.usage.clone(), hk, sid).await;
        }
        self.session = Some(h);
        Ok(())
    }

    pub(super) async fn write_prompt(&mut self, text: &str) -> Result<(), String> {
        let was_connected = self.session.is_some();
        self.connect().await?;
        match self.session.as_mut().unwrap().send(text, &[]) {
            Ok(()) => Ok(()),
            Err(_) if was_connected => {
                self.close_session().await;
                self.connect().await?;
                self.session.as_mut().unwrap().send(text, &[])
            }
            Err(e) => Err(e),
        }
    }

    async fn close_session(&mut self) {
        self.pool.warm_remove(&self.w.id);
        if let Some(mut h) = self.session.take() {
            h.close().await;
        }
        if !self.w.is_thread() {
            self.pool.plugins.root(&format!("shikigami {}", self.w.name()), Some(&self.w.id), None);
        }
    }

    async fn close(&mut self) {
        self.close_session().await;
        (self.turn, self.idle, self.grace, self.stop_due, self.timeout_due, self.chunk_until) =
            (false, None, None, None, None, None);
        self.compact.compacting = false;
        if let Some(tx) = self.aside.take() {
            let _ = tx.send(Err("its session ended".into()));
        }
        for (_, _, _, _, done) in self.deferred_sends.drain(..) {
            let _ = done.send(Err("its session ended".into()));
        }
    }

    pub(super) fn go_idle(&mut self) {
        self.turn = false;
        self.timeout_due = None;
        self.schedule_idle();
    }

    fn schedule_idle(&mut self) {
        if ACTIVE.contains(&self.w.state().as_str()) || !self.shells.is_empty() {
            self.idle = None;
            return;
        }
        if self.w.tools_stale.load(Ordering::SeqCst) {
            self.idle = Some(tokio::time::Instant::now());
            return;
        }
        let st = self.w.state();
        if self.w.is_agy() && !self.w.is_thread() && matches!(st.as_str(), "done" | "asking") {
            self.idle = Some(tokio::time::Instant::now() + WARM_IDLE_DISCONNECT);
            self.pool.warm_register(&self.w.id);
        } else {
            self.idle = Some(tokio::time::Instant::now() + IDLE_DISCONNECT);
        }
    }

    async fn command(&mut self, c: Cmd) {
        match c {
            Cmd::Start(done) => {
                let _ = done.send(self.connect().await);
            }
            Cmd::Up(done) => {
                let _ = done.send(self.session.is_some());
            }
            Cmd::Send { text, shown, files, extra, done } => {
                if self.compact.compacting {
                    self.deferred_sends.push_back((text, shown, files, extra, done));
                } else {
                    let res = self.send(text, shown, files, extra).await;
                    let _ = done.send(res);
                }
            }
            Cmd::Quiet { text, done } => self.quiet_turn(&text, done).await,
            Cmd::Stop => self.stop().await,
            Cmd::Tune { effort, model, quiet, by, done } => {
                let res = self.tune(effort, model, quiet, &by).await;
                let _ = done.send(res);
            }
            Cmd::SetMode { mode, done } => {
                let res = self.set_mode(&mode).await;
                let _ = done.send(res);
            }
            Cmd::EvictIdle => {
                if !ACTIVE.contains(&self.w.state().as_str()) && self.shells.is_empty() && !self.turn {
                    self.close().await;
                }
            }
            Cmd::Close(_) => {}
        }
    }

    async fn send(
        &mut self,
        mut text: String,
        shown: Option<String>,
        files: Vec<Value>,
        extra: Map<String, Value>,
    ) -> Result<(), String> {
        self.idle = None;
        self.pool.warm_remove(&self.w.id);
        self.compact.just_compacted = false;
        let was_turn = self.turn;
        if !was_turn && self.shells.is_empty() && self.w.tools_stale.load(Ordering::SeqCst) {
            self.close_session().await;
        }
        if std::mem::take(&mut self.contract_due) && !self.w.is_thread() {
            text = format!("{COMPACT_CONTRACT}{text}");
        }
        let styled = crate::style::with(&text, &crate::style::text(&self.pool.state));
        self.w.log.set_cache(64);
        self.write_prompt(&styled).await?;
        let _ = self.w.send_gen.fetch_add(1, Ordering::SeqCst);
        self.w.handoff_gen.store(0, Ordering::SeqCst);
        (self.stopping, self.stop_due, self.grace, self.turn, self.shell_wait) = (false, None, None, true, false);
        if !was_turn {
            self.poll.reset();
            (self.timeout_nudged, self.timed_out) = (false, false);
            if let Some(m) = self.w.with_rec(|r| r.timeout_mins) {
                let secs = m as f64 * timeout_unit();
                self.w.edit(|r| r.timeout_at = Some(now() + secs));
                self.timeout_due = Some(tokio::time::Instant::now() + Duration::from_secs_f64(secs));
            }
        }
        let mut ev = json!({"type": "user", "text": shown.unwrap_or(text)});
        if !files.is_empty() {
            ev["files"] = json!(files);
        }
        if let Some(o) = ev.as_object_mut() {
            for (k, v) in extra {
                o.insert(k, v);
            }
        }
        self.w.add(ev);
        self.w.set("running", |r| r.question = None);
        Ok(())
    }

    async fn stop(&mut self) {
        if let Some(h) = self.session.as_mut() {
            let dropped = h.clear_queued();
            if let Some(msg) = runtime::dropped_notice(dropped) {
                self.w.add(json!({"type": "system", "level": "warn", "text": msg}));
            }
        }
        if self.session.is_none() {
            self.mark_stopped();
            self.go_idle();
            return;
        }
        if !self.turn {
            if !self.tasks.is_empty() || self.shell_wait {
                let _ = self.session.as_mut().unwrap().interrupt().await;
            }
            self.mark_stopped();
            self.go_idle();
            return;
        }
        self.stopping = true;
        let _ = self.session.as_mut().unwrap().interrupt().await;
        self.stop_due = Some(tokio::time::Instant::now() + runtime::STOP_TIMEOUT);
    }

    fn mark_stopped(&mut self) {
        (self.stopping, self.stop_due, self.grace, self.shell_wait) = (false, None, None, false);
        self.tasks.clear();
        let why = if std::mem::take(&mut self.timed_out) { "Stopped (timed out)" } else { "Stopped" };
        if self.w.is_thread() {
            self.w.set("idle", |_| {});
        } else {
            self.w.set("stopped", |r| r.summary = why.into());
            self.pool.report(&self.w, "stopped", "");
        }
    }

    async fn stop_timed_out(&mut self) {
        self.stop_due = None;
        self.close().await;
        self.mark_stopped();
    }

    async fn on_timeout(&mut self) {
        self.timeout_due = None;
        if !self.timeout_nudged {
            self.timeout_nudged = true;
            self.w.add(json!({"type": "system", "level": "warn", "text": "Time budget reached; nudging to wrap up."}));
            self.timeout_due = Some(tokio::time::Instant::now() + timeout_grace());
            if let Some(h) = self.session.as_mut() {
                let _ = h.send(TIMEOUT_NUDGE, &[]);
            }
        } else {
            self.timed_out = true;
            self.w.add(json!({"type": "system", "level": "warn", "text": "Time budget grace expired; stopping."}));
            self.stop().await;
        }
    }

    async fn tune(
        &mut self,
        effort: Option<String>,
        model: Option<String>,
        quiet: Option<bool>,
        by: &str,
    ) -> Result<Vec<String>, String> {
        let mut changed = vec![];
        if let Some(m) = model
            && self.w.with_rec(|r| r.model != m)
        {
            if let Some(h) = self.session.as_mut() {
                let wire = if self.w.agent().is_some() { m.clone() } else { crate::plan::get().model_id(&m) };
                h.set_model(&wire).await?;
            }
            self.w.edit(|r| r.model = m.clone());
            changed.push(format!("model to {m}"));
        }
        if let Some(e) = effort
            && self.w.with_rec(|r| r.effort.as_deref() != Some(e.as_str()))
        {
            if self.session.is_some() {
                self.w.edit(|r| r.effort_next = Some(e.clone()));
                if self.w.state() != "running" {
                    self.apply_effort().await;
                }
            } else {
                self.w.edit(|r| {
                    r.effort = Some(e.clone());
                    r.effort_next = None;
                });
            }
            changed.push(format!("effort to {e}"));
        }
        if let Some(q) = quiet
            && self.w.with_rec(|r| r.quiet != q)
        {
            self.w.edit(|r| r.quiet = q);
            changed.push(if q { "quiet on".into() } else { "quiet off".into() });
        }
        if !changed.is_empty() {
            let what = changed.join(", ");
            self.w.edit(|r| r.tunes.push(Tune { t: now(), by: by.into(), what: what.clone() }));
            self.w.add(json!({"type": "system", "text": format!("Changed {what} ({by}).")}));
            if self.w.is_thread() {
                self.pool.changed_threads();
            } else {
                self.pool.changed_workers();
            }
        }
        Ok(changed)
    }

    async fn apply_effort(&mut self) {
        let Some(e) = self.w.with_rec(|r| r.effort_next.clone()) else { return };
        if let Some(h) = self.session.as_mut()
            && h.set_effort(&e).is_ok()
        {
            self.w.edit(|r| {
                r.effort = Some(e);
                r.effort_next = None;
            });
            self.pool.changed_workers();
        }
    }

    async fn set_mode(&mut self, mode: &str) -> Result<(), String> {
        if let Some(h) = self.session.as_mut() {
            h.set_mode(mode).await?;
        }
        self.w.edit(|r| {
            r.mode = Some(mode.into());
            r.tunes.push(Tune { t: now(), by: "the user".into(), what: format!("mode to {mode}") });
        });
        self.w.add(json!({"type": "system", "text": format!("Mode set to {mode}.") }));
        self.pool.changed_workers();
        Ok(())
    }

    fn flush_chunk(&mut self) {
        self.chunk_until = None;
        let t = std::mem::take(&mut self.chunk);
        self.emit_reply(t, true);
    }

    fn emit_reply(&mut self, raw: String, append: bool) {
        if raw.trim().is_empty() {
            return;
        }
        if self.aside.is_some() {
            if append {
                self.message.push_str(&raw);
                self.last_text = self.message.clone();
            } else {
                self.last_text = raw.trim().into();
            }
            return;
        }
        let text = self.w.titled(&raw);
        if text.trim().is_empty() {
            return;
        }
        self.w.add(json!({"type": "assistant", "text": text}));
        self.w.edit(|r| r.doing = json!({"tool": "reply", "what": first_line(&text, 160)}));
        if append {
            self.message.push_str(&text);
            self.last_text = self.message.clone();
        } else {
            self.last_text = text;
        }
        self.turn_text = true;
        if self.w.is_thread() {
            self.pool.changed_threads();
        } else {
            self.pool.changed_workers();
        }
    }

    async fn handle(&mut self, ev: Ev) {
        match ev {
            Ev::Step => {
                self.flush_chunk();
                self.message.clear();
                self.turn = true;
            }
            Ev::Text(_) | Ev::Reply(_) | Ev::Update(_) if self.compact.compacting => {}
            Ev::Text(t) => {
                if !t.is_empty() {
                    self.streamed = true;
                    self.chunk.push_str(&t);
                    self.chunk_until = Some(tokio::time::Instant::now() + CHUNK_PAUSE);
                }
            }
            Ev::Thinking => {
                if self.aside.is_none() {
                    self.w.edit(|r| r.doing = json!({"tool": "thinking", "what": ""}));
                }
            }
            Ev::Update(t) => {
                self.flush_chunk();
                self.message.clear();
                if self.aside.is_none() && !t.trim().is_empty() {
                    self.w.add(json!({"type": "update", "text": t.trim()}));
                }
            }
            Ev::Reply(text) => {
                if std::mem::take(&mut self.streamed) {
                    self.flush_chunk();
                } else {
                    self.emit_reply(text, false);
                }
            }
            Ev::Compacted => {
                self.compact.on_compacted();
                self.contract_due = true;
                let n = self.w.edit(|r| {
                    r.compactions += 1;
                    r.compactions
                });
                self.w.add(json!({"type": "system", "text": "Context compacted."}));
                if n >= 3 && !self.w.is_thread() {
                    self.pool.tell(
                        &self.w.id,
                        &format!(
                            "shikigami {} ({}) compacted {n} times; consider rotating for a fresh context",
                            self.w.name(),
                            self.w.id
                        ),
                        false,
                        Some(&format!("freshness:{}", self.w.id)),
                    );
                }
            }
            Ev::Tool { id, name, input, display, agent } => {
                self.flush_chunk();
                self.poll.on_tool(&name);
                if agent.is_none() {
                    if name == "TaskCreate"
                        && let Some(sub) = input["subject"].as_str().filter(|s| !s.is_empty())
                    {
                        self.pending_creates.insert(id.clone(), sub.into());
                    } else if name == "TaskUpdate"
                        && let Some(tid) = input["taskId"].as_str()
                    {
                        let st = input["status"].as_str().unwrap_or("");
                        self.pool.board.lock().unwrap().step(&self.w.id, tid, None, Some(st));
                    }
                }
                let who = self.w.name();
                let sid = self.w.with_rec(|r| r.session_id.clone());
                if let Some((ev, shown_name, summary)) = runtime::audit_and_format_tool(
                    &self.pool.audit,
                    Call {
                        who: &who,
                        worker: Some(&self.w.id),
                        session: &sid,
                        id: &id,
                        tool: &name,
                        input: &input,
                        agent: agent.as_deref(),
                    },
                    display,
                ) && self.aside.is_none()
                {
                    self.w.add(ev);
                    self.w.edit(|r| r.doing = json!({"tool": shown_name, "what": summary}));
                    if self.w.is_thread() {
                        self.pool.changed_threads();
                    } else {
                        self.pool.changed_workers();
                    }
                }
            }
            Ev::Result { id, text, error } => {
                if let Some(sub) = self.pending_creates.remove(&id)
                    && let Some(m) = STEP.captures(&text)
                {
                    self.pool.board.lock().unwrap().step(&self.w.id, &m[1], Some(&sub), None);
                }
                if self.aside.is_none() {
                    self.w.add(json!({"type": "tool_result", "tool_id": id, "text": text, "error": error}));
                }
                if !self.w.is_thread()
                    && let Some(steer) = self.poll.on_result()
                    && let Some(h) = self.session.as_mut()
                    && h.can_steer()
                {
                    let _ = h.send(steer, &[]);
                }
            }
            Ev::Plan(entries) => {
                let refs: Vec<(&str, &str)> = entries.iter().map(|e| (e.content.as_str(), e.status.as_str())).collect();
                self.pool.board.lock().unwrap().set_plan_steps(&self.w.id, &refs);
            }
            Ev::TaskStarted { id, shell, .. } => {
                if shell {
                    self.shells.insert(id);
                } else {
                    self.tasks.insert(id);
                }
            }
            Ev::TaskEnded { id } => {
                self.tasks.remove(&id);
                if self.shells.remove(&id) && self.shells.is_empty() {
                    if self.shell_wait {
                        self.grace = Some(tokio::time::Instant::now() + SHELL_GRACE);
                    } else {
                        self.schedule_idle();
                    }
                }
            }
            Ev::Usage(sid, data) => {
                let (label, hk) =
                    self.w.with_rec(|r| (format!("shikigami {}", r.name), self.pool.harness_key(r.harness.as_deref())));
                self.w.edit(|r| r.turns += 1);
                let _ = runtime::record_usage(self.pool.usage.clone(), label, hk, sid, data, false, false).await;
            }
            Ev::RateLimit(info) => {
                if let Some(d) = self.pool.dispatcher.get() {
                    let (hk, name, sid) = self.w.with_rec(|r| {
                        (self.pool.harness_key(r.harness.as_deref()), r.name.clone(), r.session_id.clone())
                    });
                    d.rate_limit(&info, &hk, &format!("shikigami {name}"), &sid);
                }
            }
            Ev::Own(_) => {}
            Ev::End(end) => {
                self.flush_chunk();
                self.finish(end).await;
                if self.w.effort_pending() && self.w.state() != "running" {
                    self.apply_effort().await;
                }
            }
        }
    }

    async fn finish(&mut self, end: hmod::TurnEnd) {
        self.stop_due = None;
        if self.compact.compacting {
            self.compact.compacting = false;
            if let Some(h) = self.session.as_mut() {
                self.compact.finish_cap(h.as_mut()).await;
            }
            if let Some((t, s, f, e, done)) = self.deferred_sends.pop_front() {
                let res = self.send(t, s, f, e).await;
                let _ = done.send(res);
                return;
            }
            self.go_idle();
            return;
        }
        let (hk, sid) = self.w.with_rec(|r| (self.pool.harness_key(r.harness.as_deref()), r.session_id.clone()));
        for n in runtime::check_prompt_cache(self.pool.usage.clone(), hk, sid).await {
            self.w.add(json!({"type": "system", "level": "warn", "text": n}));
        }
        self.pool.usage.nudge();
        if let Some(tx) = self.aside.take() {
            let text = std::mem::take(&mut self.last_text);
            let _ = tx.send(match end.error {
                Some(e) => Err(e),
                None => Ok(text),
            });
            self.go_idle();
            return;
        }
        if end.continuing {
            self.w.handoff_gen.store(0, Ordering::SeqCst);
            (self.last_text, self.message, self.turn_text) = (String::new(), String::new(), false);
            return;
        }
        let text = std::mem::take(&mut self.last_text);
        self.message.clear();
        let stopped = std::mem::take(&mut self.stopping) || end.error.as_deref() == Some("cancelled");
        if self.w.is_thread() {
            self.thread_finish(text, end.error, stopped);
            return;
        }
        if let Some(msg) = runtime::dropped_notice(end.dropped) {
            self.w.add(json!({"type": "system", "level": "warn", "text": msg}));
        }
        if stopped {
            self.mark_stopped();
            self.go_idle();
            return;
        }
        if self.w.state() == "asking" {
            self.maybe_cap_compact().await;
            if !self.compact.compacting {
                self.go_idle();
            }
            return;
        }
        if !self.tasks.is_empty() {
            self.w.edit(|r| {
                r.doing = json!({"tool": "wait", "what": format!("Waiting for {} subagent(s)", self.tasks.len())})
            });
            self.pool.changed_workers();
            return;
        }
        if !self.shells.is_empty() {
            self.shell_wait = true;
            self.w.edit(|r| r.doing = json!({"tool": "wait", "what": format!("Waiting for {} background command(s)", self.shells.len())}));
            self.pool.changed_workers();
            return;
        }
        if let Some(why) = end.error {
            let cmd = runtime::agent_command(&self.pool, self.w.with_rec(|r| r.harness.clone()).as_deref());
            let clean = crate::util::turn_error(&why, Some(&cmd));
            self.w.add(json!({"type": "system", "level": "error", "text": format!("Turn failed: {clean}")}));
            let mut report = clean.clone();
            if !text.trim().is_empty() {
                report.push_str(&format!(" It said: {}", text.trim()));
            }
            if let Some(msg) = runtime::dropped_notice(end.dropped) {
                report.push_str(&format!(" {msg}"));
            }
            self.w.set("failed", |r| {
                r.summary = format!("Failed: {}", first_line(&clean, 160));
                r.result = report.clone();
            });
            self.pool.report(&self.w, "failed", &report);
            self.go_idle();
            return;
        }
        let handed_off = self.w.take_handed_off();
        if !handed_off && TRIVIAL.contains(&text.trim()) && self.w.state() == "running" {
            self.grace = Some(tokio::time::Instant::now() + TRIVIAL_GRACE);
            return;
        }
        self.done(text, handed_off).await;
    }

    async fn done(&mut self, text: String, handed_off: bool) {
        self.turn_text = false;
        self.w.set("done", |r| {
            r.summary = first_line(&text, 160);
            r.result = text.clone();
        });
        if handed_off {
            self.pool.report_peer_handoff(&self.w, &text);
        } else {
            self.pool.report(&self.w, "done", &text);
        }
        self.maybe_cap_compact().await;
        if !self.compact.compacting {
            self.go_idle();
        }
    }

    async fn maybe_cap_compact(&mut self) {
        if !self.w.is_agy() || self.w.is_thread() || !matches!(self.w.state().as_str(), "done" | "asking") {
            return;
        }
        let Some(h) = self.session.as_mut() else { return };
        let Ok(used) = h.context_used().await else { return };
        let cap = CONTEXTS
            .iter()
            .find(|(k, _)| *k == self.w.with_rec(|r| r.context_cap.clone()))
            .map_or(AGY_WORKER_CONTEXT_CAP, |(_, v)| (*v as i64).min(AGY_WORKER_CONTEXT_CAP));
        self.compact.record_trough(used);
        if self.compact.should_cap(used, Some(cap)) {
            self.w.add(json!({"type": "system", "text": format!("Compacting context at {}k tokens.", used / 1000)}));
            if self.compact.start(h.as_mut(), Some(used)).await.is_ok() {
                self.turn = true;
            }
        }
    }

    async fn settle(&mut self) {
        self.grace = None;
        if self.shell_wait && self.shells.is_empty() {
            self.shell_wait = false;
            if let Some(h) = self.session.as_mut() {
                let _ = h.send(SHELLS_DONE, &[]);
                self.turn = true;
            }
            return;
        }
        if self.w.state() == "running" && self.tasks.is_empty() {
            let text = std::mem::take(&mut self.last_text);
            self.done(text, false).await;
        }
    }

    async fn ended(&mut self) {
        self.close_session().await;
        if let Some(tx) = self.aside.take() {
            let _ = tx.send(Err("its session ended".into()));
        }
        if self.turn {
            self.turn = false;
            let text = std::mem::take(&mut self.last_text);
            if self.w.is_thread() {
                self.thread_finish(text, Some("session ended".into()), self.stopping);
            } else if self.stopping {
                self.mark_stopped();
            } else {
                self.w.set("failed", |r| r.summary = "Session ended unexpectedly.".into());
                self.pool.report(&self.w, "failed", "Session ended unexpectedly.");
            }
        }
    }
}

struct InheritedComms {
    can_message: Vec<String>,
    peer_turns: BTreeMap<String, u32>,
    max_peer_turns: Option<u32>,
}

pub struct Pool {
    me: Weak<Pool>,
    state: PathBuf,
    about: String,
    terminal: String,
    pub archive: Archive,
    pub aliases: Aliases,
    pub mode: String,
    pub events: Arc<EventLog>,
    pub board: Arc<Mutex<Board>>,
    pub(crate) approvals: Arc<Approvals>,
    pub audit: Arc<Audit>,
    pub files: Arc<Files>,
    pub uploads: Arc<Uploads>,
    pub artifacts: Arc<Artifacts>,
    usage: Arc<Usage>,
    pub dispatcher: OnceLock<Arc<dyn Listener>>,
    pub watches: OnceLock<Arc<crate::watches::Watches>>,
    pub push: OnceLock<Arc<crate::push::Push>>,
    pub plugins: Arc<Plugins>,
    pub agents: OnceLock<BTreeMap<String, Agent>>,
    pub default_harness: OnceLock<String>,
    pub brief_prefix: OnceLock<String>,
    pub thread_harness: OnceLock<String>,
    pub thread_model: OnceLock<String>,
    pub deny_paths: OnceLock<Vec<String>>,
    pub locks: OnceLock<BTreeMap<String, LockSpec>>,
    pub restart_pending: AtomicBool,
    pub on_restart: OnceLock<Arc<dyn Fn() + Send + Sync>>,
    workers: Mutex<Vec<Arc<Worker>>>,
    threads: Mutex<Vec<Arc<Worker>>>,
    cohorts: Mutex<Vec<Cohort>>,
    archived_count: Mutex<usize>,
    archived_sessions: Mutex<HashMap<String, String>>,
    sched_lock: tokio::sync::Mutex<()>,
    peer_lock: Mutex<()>,
    batch: Mutex<(Batch, bool)>,
    warm: Mutex<VecDeque<String>>,
    save_dirty: AtomicBool,
    save_threads_dirty: AtomicBool,
    save_scheduled: AtomicBool,
    user_ev_cache: Mutex<UserEvCache>,
}

impl Drop for Pool {
    fn drop(&mut self) {
        self.flush_saves_sync();
    }
}

fn load_records(path: &Path) -> Vec<Record> {
    let Some(Value::Array(arr)) = read_json(path) else { return vec![] };
    let (mut out, mut bad) = (vec![], false);
    for v in arr {
        match Record::parse(v) {
            Ok(r) if !r.id.is_empty() => out.push(r),
            _ => bad = true,
        }
    }
    if bad {
        let _ = std::fs::copy(path, path.with_extension("json.bad"));
    }
    out
}

fn load_archive_records(path: &Path, hot_ids: &HashSet<String>) -> Vec<Record> {
    let Ok(raw) = std::fs::read_to_string(path) else { return vec![] };
    let mut map: BTreeMap<String, Record> = BTreeMap::new();
    for line in raw.lines() {
        if let Ok(v) = serde_json::from_str::<Value>(line)
            && let Ok(r) = Record::parse(v)
            && !r.id.is_empty()
            && !hot_ids.contains(&r.id)
        {
            map.insert(r.id.clone(), r);
        }
    }
    map.into_values().collect()
}

impl Pool {
    pub fn new(state: &Path, mode: &str, about: &str, parts: Parts) -> std::io::Result<Arc<Pool>> {
        let _ = std::fs::create_dir_all(state.join("workers"));
        let _ = std::fs::create_dir_all(state.join("threads"));
        let archive = Archive::new(&state.join("archive.json"));
        let aliases = Aliases::new(&state.join("aliases.json"));
        let files = Arc::new(Files::new(state));
        let uploads = Arc::new(Uploads::new(state));
        let artifacts = Arc::new(Artifacts::new(state));
        let pool = Arc::new_cyclic(|me| {
            let mut ws = vec![];
            let mut hot_ids = HashSet::new();
            for r in load_records(&state.join("workers.json")) {
                hot_ids.insert(r.id.clone());
                let p = state.join("workers").join(format!("{}.jsonl", r.id));
                let log = if archive::ENDED.contains(&r.state.as_str()) {
                    EventLog::open_cold(&p)
                } else {
                    EventLog::open(&p)
                }
                .unwrap_or_else(|_| EventLog::open_cold(&p).expect("worker log"));
                ws.push(Worker::new(r, log, me.clone()));
            }
            let mut ts = vec![];
            for r in load_records(&state.join("threads.json")) {
                let p = state.join("threads").join(format!("{}.jsonl", r.id));
                let log = if archive.thread(&r) { EventLog::open_cold(&p) } else { EventLog::open(&p) }
                    .unwrap_or_else(|_| EventLog::open_cold(&p).expect("thread log"));
                ts.push(Worker::new(r, log, me.clone()));
            }
            let arch = load_archive_records(&state.join("workers-archive.jsonl"), &hot_ids);
            let mut arch_sess = HashMap::new();
            for r in &arch {
                if r.state != "released" && !r.session_id.is_empty() {
                    arch_sess.insert(r.session_id.clone(), format!("shikigami {}", r.name));
                }
            }
            let cohorts = cohort::load_cohorts(&state.join("cohorts.json"));
            Pool {
                me: me.clone(),
                state: state.to_path_buf(),
                about: about.into(),
                terminal: parts.terminal,
                archive,
                aliases,
                mode: mode.into(),
                events: parts.events,
                board: parts.board,
                approvals: parts.approvals,
                audit: parts.audit,
                files,
                uploads,
                artifacts,
                usage: parts.usage,
                dispatcher: OnceLock::new(),
                watches: OnceLock::new(),
                push: OnceLock::new(),
                plugins: parts.plugins,
                agents: OnceLock::new(),
                default_harness: OnceLock::new(),
                brief_prefix: OnceLock::new(),
                thread_harness: OnceLock::new(),
                thread_model: OnceLock::new(),
                deny_paths: OnceLock::new(),
                locks: OnceLock::new(),
                restart_pending: AtomicBool::new(false),
                on_restart: OnceLock::new(),
                workers: Mutex::new(ws),
                threads: Mutex::new(ts),
                cohorts: Mutex::new(cohorts),
                archived_count: Mutex::new(arch.len()),
                archived_sessions: Mutex::new(arch_sess),
                sched_lock: tokio::sync::Mutex::new(()),
                peer_lock: Mutex::default(),
                batch: Mutex::new((vec![], false)),
                warm: Mutex::default(),
                save_dirty: AtomicBool::new(false),
                save_threads_dirty: AtomicBool::new(false),
                save_scheduled: AtomicBool::new(false),
                user_ev_cache: Mutex::default(),
            }
        });
        let p_own = Arc::downgrade(&pool);
        let _ = pool.plugins.own.set(Box::new(move |id, tool, args| {
            let (p, id, tool, args) = (p_own.clone(), id.to_string(), tool.to_string(), args.clone());
            Box::pin(async move {
                Some(match p.upgrade().and_then(|pool| pool.get(&id).or_else(|| pool.thread(&id))) {
                    Some(w) => w.call_async(&tool, &args).await,
                    None => tools::text("unknown shikigami", true),
                })
            })
        }));
        let p_spec = Arc::downgrade(&pool);
        let _ = pool.plugins.own_spec.set(Box::new(move |id| {
            let pool = p_spec.upgrade()?;
            if pool.thread(id).is_some() {
                return Some(tools::workspace_spec(&pool));
            }
            let has = pool.get(id).is_some_and(|w| w.with_rec(|r| !r.can_message.is_empty()));
            Some(tools::shikigami_spec(has))
        }));
        let p_share = Arc::downgrade(&pool);
        let _ = pool.plugins.share.set(Box::new(move |pid, tool, args| {
            p_share.upgrade().map_or_else(|| tools::text("server stopping", true), |p| p.share_for(pid, tool, args))
        }));
        pool.archive_old_workers(HOT_ARCHIVE_AGE, HOT_FINISHED_CAP);
        Ok(pool)
    }

    pub fn denied(&self) -> Vec<String> {
        let mut out = self.deny_paths.get().cloned().unwrap_or_default();
        let sec = format!("{}/", self.state.join("secrets").display());
        if !out.contains(&sec) {
            out.push(sec);
        }
        out
    }
    pub fn registry(&self) -> hmod::HarnessRegistry {
        hmod::HarnessRegistry::build(self.agents.get(), self.default_harness(), self.thread_harness())
    }
    pub fn default_harness(&self) -> Option<&str> {
        self.default_harness.get().map(String::as_str).filter(|h| !h.is_empty() && !hmod::is_builtin(h))
    }
    pub fn thread_harness(&self) -> Option<&str> {
        self.thread_harness.get().map(String::as_str).filter(|h| !h.is_empty() && !hmod::is_builtin(h))
    }
    pub fn agent_names(&self) -> Vec<String> {
        self.agents.get().map(|m| m.keys().cloned().collect()).unwrap_or_default()
    }
    pub fn agents_map(&self) -> BTreeMap<String, Agent> {
        self.agents.get().cloned().unwrap_or_default()
    }
    pub fn is_acp_dispatcher(&self) -> bool {
        self.default_harness().is_some()
    }
    pub fn harness_key(&self, setting: Option<&str>) -> String {
        let c = setting.map(hmod::canonical_id).filter(|s| !s.is_empty());
        match c {
            None => harness::KIND.into(),
            Some(h) if hmod::is_builtin(h) => harness::KIND.into(),
            Some(h) => {
                if self.agent(h).is_some_and(|a| crate::agy::is_binary(Path::new(&a.command))) {
                    crate::agy::KIND.into()
                } else {
                    h.into()
                }
            }
        }
    }
    pub fn harnesses(&self) -> Value {
        self.registry().to_json()
    }
    pub fn brand(&self) -> &str {
        self.push.get().map_or(crate::brand::DEFAULT, |p| p.brand())
    }
    pub fn state(&self) -> &Path {
        &self.state
    }
    pub fn terminal(&self) -> &str {
        &self.terminal
    }
    pub fn all(&self) -> Vec<Arc<Worker>> {
        self.workers.lock().unwrap().clone()
    }
    pub fn running(&self) -> usize {
        self.workers.lock().unwrap().iter().filter(|w| ACTIVE.contains(&w.state().as_str())).count()
    }
    pub fn writers(&self, cwd: &str) -> Vec<Arc<Worker>> {
        self.all()
            .into_iter()
            .filter(|w| ACTIVE.contains(&w.state().as_str()) && w.with_rec(|r| r.cwd == cwd))
            .collect()
    }
    pub fn current(&self, worker: &str) -> Option<(String, String)> {
        self.board.lock().unwrap().current(worker).map(|t| (t.id.clone(), t.title.clone()))
    }
    pub fn adopt_harness(&self, kind: &str) -> Result<Option<(String, Agent)>, String> {
        let Some(src) = sessions::source_for_kind(kind) else { return Ok(None) };
        let agents = self.agents_map();
        let id = src.agent(&agents)?;
        let a = agents.get(&id).cloned().ok_or_else(|| format!("unknown agent {id}"))?;
        Ok(Some((id, a)))
    }
    pub fn adoptable(&self, row: &Value) -> bool {
        let kind = as_text(&row["kind"]);
        if kind == "interactive" || harness::background(row) {
            return true;
        }
        self.adopt_harness(&kind).is_ok_and(|x| x.is_some())
    }
    pub fn agent(&self, harness: &str) -> Option<Agent> {
        self.agents.get()?.get(hmod::canonical_id(harness)).cloned()
    }
    pub fn newest_first(&self) -> Vec<Arc<Worker>> {
        let mut ws: Vec<_> =
            self.workers.lock().unwrap().iter().map(|w| (w.with_rec(|r| r.updated), w.clone())).collect();
        ws.sort_by(|a, b| b.0.total_cmp(&a.0));
        ws.into_iter().map(|(_, w)| w).collect()
    }
    pub fn get(&self, id: &str) -> Option<Arc<Worker>> {
        if let Some(w) = self.workers.lock().unwrap().iter().find(|w| w.id == id).cloned() {
            return Some(w);
        }
        let hot: HashSet<String> = self.workers.lock().unwrap().iter().map(|w| w.id.clone()).collect();
        load_archive_records(&self.state.join("workers-archive.jsonl"), &hot).into_iter().find(|r| r.id == id).and_then(
            |r| {
                let p = self.state.join("workers").join(format!("{}.jsonl", r.id));
                Some(Worker::new(r, EventLog::open_cold(&p).ok()?, self.me.clone()))
            },
        )
    }
    pub fn find(&self, key: &str) -> Option<Arc<Worker>> {
        let k = key.trim();
        let hot = self.newest_first();
        if let Some(w) =
            hot.iter().find(|w| w.id == k).or_else(|| hot.iter().find(|w| w.name().eq_ignore_ascii_case(k)))
        {
            return Some(w.clone());
        }
        let hot_ids: HashSet<String> = hot.iter().map(|w| w.id.clone()).collect();
        let mut arch = load_archive_records(&self.state.join("workers-archive.jsonl"), &hot_ids);
        arch.sort_by(|a, b| b.updated.total_cmp(&a.updated));
        arch.into_iter().find(|r| r.id == k || r.name.eq_ignore_ascii_case(k)).and_then(|r| {
            let p = self.state.join("workers").join(format!("{}.jsonl", r.id));
            Some(Worker::new(r, EventLog::open_cold(&p).ok()?, self.me.clone()))
        })
    }

    pub fn archive_old_workers(&self, max_age_secs: f64, hot_finished_cap: usize) -> usize {
        let board_now: HashSet<String> =
            self.board.lock().unwrap().tasks().iter().filter_map(|t| t.worker.clone()).collect();
        let at = now();
        let mut ws = self.workers.lock().unwrap();
        let mut finished: Vec<(usize, f64)> = ws
            .iter()
            .enumerate()
            .filter_map(|(i, w)| {
                let r = w.rec();
                (archive::ENDED.contains(&r.state.as_str()) && !board_now.contains(&r.id) && r.updated > 0.0)
                    .then_some((i, r.updated))
            })
            .collect();
        finished.sort_by(|a, b| b.1.total_cmp(&a.1));
        let mut move_idx: HashSet<usize> = HashSet::new();
        for (rank, (idx, upd)) in finished.into_iter().enumerate() {
            if rank >= hot_finished_cap || at - upd >= max_age_secs {
                move_idx.insert(idx);
            }
        }
        if move_idx.is_empty() {
            return 0;
        }
        let mut moved = vec![];
        let mut kept = vec![];
        for (i, w) in ws.drain(..).enumerate() {
            if move_idx.contains(&i) {
                moved.push(w);
            } else {
                kept.push(w);
            }
        }
        *ws = kept;
        let snapshot: Vec<Record> = ws.iter().map(|w| w.rec()).collect();
        drop(ws);
        let arch_path = self.state.join("workers-archive.jsonl");
        if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(&arch_path) {
            let mut asess = self.archived_sessions.lock().unwrap();
            for w in &moved {
                let r = w.rec();
                if r.state != "released" && !r.session_id.is_empty() {
                    asess.insert(r.session_id.clone(), format!("shikigami {}", r.name));
                }
                let _ = writeln!(f, "{}", serde_json::to_string(&r).unwrap_or_default());
            }
        }
        *self.archived_count.lock().unwrap() += moved.len();
        save_json_compact(&self.state.join("workers.json"), &snapshot);
        moved.len()
    }

    pub fn archived_list(&self, limit: usize) -> Vec<Record> {
        let hot: HashSet<String> = self.workers.lock().unwrap().iter().map(|w| w.id.clone()).collect();
        let mut recs = load_archive_records(&self.state.join("workers-archive.jsonl"), &hot);
        for w in self.all() {
            let r = w.rec();
            if self.archive.worker(&r) {
                recs.push(r);
            }
        }
        recs.sort_by(|a, b| b.updated.total_cmp(&a.updated));
        recs.truncate(limit);
        recs
    }

    pub fn all_rows(&self, limit: usize) -> Vec<Value> {
        let hot: HashSet<String> = self.workers.lock().unwrap().iter().map(|w| w.id.clone()).collect();
        let mut recs: Vec<Record> = self.all().into_iter().map(|w| w.rec()).collect();
        recs.extend(load_archive_records(&self.state.join("workers-archive.jsonl"), &hot));
        recs.sort_by(|a, b| b.updated.total_cmp(&a.updated));
        recs.truncate(limit);
        let board = self.board.lock().unwrap();
        let by_w: HashMap<String, (String, String)> =
            board.tasks().iter().filter_map(|t| Some((t.worker.clone()?, (t.id.clone(), t.title.clone())))).collect();
        drop(board);
        recs.iter()
            .map(|r| {
                let mut v = self.info_with_now(r, by_w.get(&r.id).cloned());
                v["task"] = json!(chars(&r.task, 400));
                v
            })
            .collect()
    }

    pub async fn close_all(&self) {
        let all: Vec<Arc<Worker>> = self.all().into_iter().chain(self.threads()).collect();
        futures_util::future::join_all(all.iter().map(|w| w.let_go())).await;
        self.flush_saves();
    }

    pub fn info(&self, r: &Record) -> Value {
        self.info_with_now(r, self.current(&r.id))
    }

    pub fn info_with_now(&self, r: &Record, now_task: Option<(String, String)>) -> Value {
        let h = r.harness.as_deref().map(hmod::canonical_id).filter(|x| !x.is_empty()).unwrap_or(harness::KIND);
        let mut v = json!({
            "id": r.id, "name": r.name, "state": r.state, "cwd": r.cwd, "model": r.model, "harness": h,
            "effort": r.effort, "context_cap": r.context_cap, "subagents": r.subagents,
            "created": r.created, "updated": r.updated, "summary": r.summary, "question": r.question,
            "doing": r.doing, "card": r.card, "tunes": r.tunes, "effort_next": r.effort_next,
            "mode": r.mode.as_deref().filter(|m| !m.is_empty()).unwrap_or(&self.mode),
            "quiet": r.quiet, "ephemeral": r.ephemeral, "timeout_mins": r.timeout_mins,
            "started": r.started, "archived": self.archive.worker(r), "worktree": r.worktree,
        });
        if !r.can_message.is_empty() {
            v["can_message"] = json!(r.can_message);
            v["max_peer_turns"] = json!(r.max_peer_turns.unwrap_or(DEFAULT_MAX_PEER_TURNS));
        }
        if !r.peer_turns.is_empty() {
            v["peer_turns"] = json!(r.peer_turns);
        }
        if let Some(l) = &r.lock {
            v["lock"] = json!(l);
            v["lock_held"] = json!(r.lock_held);
        }
        if !r.after.is_empty() {
            v["after"] = json!(r.after);
        }
        if let Some(b) = &r.blocked_reason {
            v["blocked_reason"] = json!(b);
        }
        if let Some(role) = &r.role {
            v["role"] = json!(role);
        }
        if let Some(parent) = &r.parent_id {
            v["parent_id"] = json!(parent);
        }
        if let Some(thread) = &r.thread_id {
            v["thread_id"] = json!(thread);
        }
        if let Some(project) = &r.project {
            v["project"] = json!(project);
        }
        if let Some(ws_id) = &r.workspace_id {
            v["workspace_id"] = json!(ws_id);
            if let Some(ws) = self.thread(ws_id) {
                v["workspace_name"] = json!(ws.name());
            }
        }
        if let Some(c) = &r.cohort {
            v["cohort"] = json!(c);
        }
        if let Some(arr) = &r.arrival {
            v["arrival"] = json!(arr);
        }
        if let Some((tid, title)) = now_task {
            v["now"] = json!({"id": tid, "title": title});
        }
        v
    }

    pub fn drift_workers(&self, board: &Board) -> Vec<(String, String, String)> {
        let on_board: HashSet<String> = board.tasks().iter().filter_map(|t| t.worker.clone()).collect();
        self.all()
            .into_iter()
            .filter_map(|w| {
                let r = w.rec();
                (ACTIVE.contains(&r.state.as_str()) && !r.ephemeral && !on_board.contains(&r.id))
                    .then_some((r.id, r.name, r.state))
            })
            .collect()
    }

    pub fn listing(&self) -> Value {
        let ws = self.newest_first();
        let total = ws.len() + *self.archived_count.lock().unwrap();
        let board = self.board.lock().unwrap();
        let by_w: HashMap<String, (String, String)> =
            board.tasks().iter().filter_map(|t| Some((t.worker.clone()?, (t.id.clone(), t.title.clone())))).collect();
        drop(board);
        let at = now();
        let list: Vec<Value> = ws
            .into_iter()
            .filter_map(|w| {
                let r = w.rec();
                if r.state == "released" {
                    return None;
                }
                let keep = ACTIVE.contains(&r.state.as_str())
                    || matches!(r.state.as_str(), "queued" | "blocked")
                    || at - r.updated < RECENT;
                if !keep {
                    return None;
                }
                let mut v = self.info_with_now(&r, by_w.get(&r.id).cloned());
                let b = brief_of(&r);
                (v["project"], v["context"], v["effort_now"]) = (b.project, b.context, b.effort_now);
                Some(v)
            })
            .collect();
        json!({"type": "workers", "list": list, "total": total})
    }

    fn schedule_save(&self, threads: bool) {
        if threads {
            self.save_threads_dirty.store(true, Ordering::SeqCst);
        } else {
            self.save_dirty.store(true, Ordering::SeqCst);
        }
        if tokio::runtime::Handle::try_current().is_err() {
            self.flush_saves_sync();
            return;
        }
        if !self.save_scheduled.swap(true, Ordering::SeqCst)
            && let Some(me) = self.me.upgrade()
        {
            tokio::spawn(async move {
                tokio::time::sleep(SAVE_DEBOUNCE).await;
                me.save_scheduled.store(false, Ordering::SeqCst);
                let _ = tokio::task::spawn_blocking(move || me.flush_saves_sync()).await;
            });
        }
    }

    fn flush_saves_sync(&self) {
        if self.save_dirty.swap(false, Ordering::SeqCst) {
            let recs: Vec<Record> = self.workers.lock().unwrap().iter().map(|w| w.rec()).collect();
            save_json_compact(&self.state.join("workers.json"), &recs);
        }
        if self.save_threads_dirty.swap(false, Ordering::SeqCst) {
            let recs: Vec<Record> = self.threads.lock().unwrap().iter().map(|w| w.rec()).collect();
            save_json_compact(&self.state.join("threads.json"), &recs);
        }
    }

    pub fn flush_saves(&self) {
        self.flush_saves_sync();
    }
    pub fn changed_workers(&self) {
        self.schedule_save(false);
        self.events.flash(self.listing());
    }
    pub fn changed_threads(&self) {
        self.schedule_save(true);
        self.events.flash(self.thread_listing());
    }
    pub fn changed(&self) {
        self.changed_workers();
    }

    pub fn set_archived(&self, w: &Worker, on: bool) -> std::io::Result<()> {
        self.archive.set(&format!("w:{}", w.id), on)?;
        if !on {
            let mut ws = self.workers.lock().unwrap();
            if !ws.iter().any(|x| x.id == w.id) {
                let p = self.state.join("workers").join(format!("{}.jsonl", w.id));
                let log = EventLog::open_cold(&p).unwrap_or_else(|_| EventLog::open(&p).expect("log"));
                ws.push(Worker::new(w.rec(), log, self.me.clone()));
                let mut ac = self.archived_count.lock().unwrap();
                *ac = ac.saturating_sub(1);
            }
        }
        self.changed_workers();
        Ok(())
    }

    fn warm_register(&self, id: &str) {
        let evicted = {
            let mut q = self.warm.lock().unwrap();
            q.retain(|x| x != id);
            q.push_back(id.into());
            if q.len() > WARM_IDLE_CAP { q.pop_front() } else { None }
        };
        if let Some(old) = evicted
            && let Some(w) = self.get(&old)
        {
            w.cmd(Cmd::EvictIdle);
        }
    }

    fn warm_remove(&self, id: &str) {
        self.warm.lock().unwrap().retain(|x| x != id);
    }

    pub async fn remove_worktree(&self, w: &Arc<Worker>, force: bool) -> Result<String, String> {
        let _g = w.worktree_lock.write().await;
        let wt = w.with_rec(|r| r.worktree.clone()).ok_or("no worktree on this shikigami")?;
        if wt.removed {
            return Ok("Worktree was already removed.".into());
        }
        worktree::remove(&wt, force).await?;
        w.edit(|r| {
            if let Some(t) = r.worktree.as_mut() {
                t.removed = true;
            }
        });
        self.changed_workers();
        Ok(format!("Removed worktree {} (branch {} kept).", wt.path, wt.branch))
    }

    pub async fn list_worktrees(&self, into: Option<&str>, filter: Option<&str>) -> Vec<worktree::WorktreeStatus> {
        let mut out = vec![];
        let mut seen = HashSet::new();
        for w in self.newest_first() {
            let r = w.rec();
            let Some(wt) = r.worktree.as_ref() else { continue };
            if let Some(f) = filter
                && r.id != f
                && !r.name.eq_ignore_ascii_case(f)
                && wt.branch != f
                && wt.path != f
            {
                continue;
            }
            seen.insert(PathBuf::from(&wt.path));
            let active = ACTIVE.contains(&r.state.as_str()) || matches!(r.state.as_str(), "starting" | "queued");
            out.push(worktree::inspect(wt, Some(r.id), Some(r.name), Some(r.state), active, into).await);
        }
        let wt_dir = self.state.join("worktrees");
        if let Ok(rd) = std::fs::read_dir(&wt_dir) {
            for e in rd.flatten() {
                let p = e.path();
                if seen.contains(&p) {
                    continue;
                }
                if let Some(f) = filter
                    && p.file_name().and_then(|n| n.to_str()) != Some(f)
                    && p.display().to_string() != f
                {
                    continue;
                }
                if let Some(st) = worktree::inspect_orphan_dir(&p, into).await {
                    out.push(st);
                }
            }
        }
        out
    }

    pub async fn prune_worktrees(
        &self,
        into: Option<&str>,
        filter: Option<&str>,
        force: bool,
        dry_run: bool,
        delete_branch: bool,
    ) -> (Vec<String>, Vec<(String, String)>, Vec<(String, String)>) {
        let items = self.list_worktrees(into, filter).await;
        let (mut pruned, mut skipped, mut errors) = (vec![], vec![], vec![]);
        for it in items {
            if it.active_worker {
                skipped.push((it.path, it.reason));
                continue;
            }
            if !it.prunable && !force {
                skipped.push((it.path, it.reason));
                continue;
            }
            if dry_run {
                pruned.push(format!("{} (dry run)", it.path));
                continue;
            }
            let wt =
                Worktree { path: it.path.clone(), repo: it.repo.clone(), branch: it.branch.clone(), removed: false };
            match worktree::remove(&wt, force).await {
                Ok(()) => {
                    if let Some(wid) = &it.worker_id
                        && let Some(w) = self.get(wid)
                    {
                        w.edit(|r| {
                            if let Some(t) = r.worktree.as_mut() {
                                t.removed = true;
                            }
                        });
                        self.changed_workers();
                    }
                    let mut note = it.path.clone();
                    if delete_branch && !it.branch.is_empty() && it.branch != "HEAD" {
                        match worktree::delete_branch(Path::new(&it.repo), &it.branch, force).await {
                            Ok(()) => note.push_str(&format!(" (deleted branch {})", it.branch)),
                            Err(e) => errors.push((it.branch.clone(), e)),
                        }
                    }
                    pruned.push(note);
                }
                Err(e) => errors.push((it.path, e)),
            }
        }
        (pruned, skipped, errors)
    }

    pub async fn sweep(self: Arc<Self>) {
        let mut prev_hidden: HashSet<String> = HashSet::new();
        loop {
            tokio::time::sleep(Duration::from_secs(300)).await;
            self.sweep_cohort_timeouts();
            let mut hidden = HashSet::new();
            for w in self.all() {
                let r = w.rec();
                if self.archive.worker(&r) || archive::ENDED.contains(&r.state.as_str()) {
                    w.log.set_cache(0);
                    hidden.insert(r.id);
                }
            }
            for t in self.threads() {
                if self.archive.thread(&t.rec()) {
                    t.log.set_cache(0);
                }
            }
            let me = self.clone();
            let archived =
                tokio::task::spawn_blocking(move || me.archive_old_workers(HOT_ARCHIVE_AGE, HOT_FINISHED_CAP))
                    .await
                    .unwrap_or(0);
            if archived > 0 || hidden != prev_hidden {
                prev_hidden = hidden;
                self.events.flash(self.listing());
                self.events.flash(self.thread_listing());
            }
        }
    }

    pub fn metrics(&self, cost: &Cost, events: &WorkerEvents, only: Option<&str>) -> Vec<Value> {
        cost.refresh();
        let mut spend = cost.sessions(0.0, f64::INFINITY);
        for (sid, s) in self.usage.extra_sessions(
            &crate::agy::default_root(),
            &crate::usage_cache::default_codex_root(),
            &crate::usage_cache::default_vibe_roots(),
        ) {
            spend.entry(sid).or_default().merge(&s);
        }
        let (by_worker, at) = (events.get(), now());
        let targets: Vec<Arc<Worker>> = match only {
            Some(id) => self.get(id).into_iter().collect(),
            None => self.newest_first(),
        };
        targets
            .into_iter()
            .map(|w| {
                let rec = w.rec();
                let mut m = crate::metrics::worker_evs(
                    &rec,
                    &self.cached_user_events(&w),
                    by_worker.get(&w.id).map_or(&[][..], Vec::as_slice),
                    spend.get(&rec.session_id),
                    at,
                );
                m["harness"] = json!(self.harness_key(rec.harness.as_deref()));
                m
            })
            .collect()
    }

    fn cached_user_events(&self, w: &Worker) -> Vec<Value> {
        let sig = std::fs::metadata(w.log.path()).ok().and_then(|m| {
            let d = m.modified().ok()?.duration_since(UNIX_EPOCH).ok()?;
            Some((m.len(), d.as_secs(), d.subsec_nanos()))
        });
        if let Some(sig) = sig
            && let Some((prev, evs)) = self.user_ev_cache.lock().unwrap().get(&w.id)
            && *prev == sig
        {
            return evs.clone();
        }
        let evs = w.log.scan_user_events();
        if let Some(sig) = sig {
            let mut cache = self.user_ev_cache.lock().unwrap();
            if cache.len() >= USER_EV_CACHE_CAP && !cache.contains_key(&w.id) {
                cache.clear();
            }
            cache.insert(w.id.clone(), (sig, evs.clone()));
        }
        evs
    }

    pub fn session_meta_for(
        &self,
        events: &WorkerEvents,
        wanted: Option<&HashSet<String>>,
    ) -> HashMap<String, SessionMeta> {
        let (by_worker, at, mut out) = (events.get(), now(), HashMap::new());
        for (ws, is_t) in [(self.all(), false), (self.threads(), true)] {
            for w in ws {
                let keep = w.with_rec(|r| {
                    !((!is_t && r.state == "released") || r.session_id.is_empty())
                        && wanted.is_none_or(|s| s.contains(&r.session_id))
                });
                if !keep {
                    continue;
                }
                let rec = w.rec();
                let m = crate::metrics::worker_evs(
                    &rec,
                    &self.cached_user_events(&w),
                    by_worker.get(&w.id).map_or(&[][..], Vec::as_slice),
                    None,
                    at,
                );
                out.insert(
                    rec.session_id,
                    SessionMeta {
                        worker_id: (!is_t).then(|| rec.id.clone()),
                        thread_id: is_t.then_some(rec.id),
                        state: rec.state,
                        model: rec.model,
                        effort: rec.effort.unwrap_or_default(),
                        context: rec.context_cap,
                        cwd: rec.cwd,
                        wall_sec: m["wall"].as_f64().unwrap_or(0.0),
                        busy_sec: m["busy"].as_f64().unwrap_or(0.0),
                        reopened: !is_t && m["reopened"] == true,
                        followups: m["followups"].as_u64().unwrap_or(0) as usize,
                        followups_seimei: m["followups_by"]["seimei"].as_u64().unwrap_or(0) as usize,
                        followups_user: m["followups_by"]["user"].as_u64().unwrap_or(0) as usize,
                        asks: m["asks"].as_u64().unwrap_or(0) as usize,
                    },
                );
            }
        }
        out
    }

    pub fn own_sessions(&self) -> Own {
        let mut out = self.archived_sessions.lock().unwrap().clone();
        if let Some(sid) = self.dispatcher.get().and_then(|d| d.session_id()) {
            out.insert(sid, "seimei".into());
        }
        for w in self.all() {
            let r = w.rec();
            if r.state != "released" && !r.session_id.is_empty() {
                out.insert(r.session_id, format!("shikigami {}", r.name));
            }
        }
        for t in self.threads() {
            let r = t.rec();
            if !r.session_id.is_empty() {
                out.insert(r.session_id, format!("thread {}", r.name));
            }
        }
        out
    }

    pub fn user_sessions(&self) -> Vec<Value> {
        let mut rows = sessions::listing(&self.own_sessions());
        for r in &mut rows {
            r["adoptable"] = json!(self.adoptable(r));
        }
        rows
    }

    fn share_impl(&self, tool: &str, args: &Value, from: &Map<String, Value>) -> Value {
        if tool == "show_artifact" {
            tools::share_artifact(&self.events, &self.artifacts, &self.denied(), args, from)
        } else {
            tools::share(&self.events, &self.files, &self.uploads, &self.denied(), tool, args, from)
        }
    }

    pub fn share_for(&self, pid: u32, tool: &str, args: &Value) -> Value {
        let own = self.own_sessions();
        let live = sessions::all(&own);
        let mut cur = i64::from(pid);
        let mut found = None;
        for _ in 0..64 {
            if let Some(s) = live.iter().find(|s| {
                !own.contains_key(&s.session_id)
                    && (s.pid == cur || sessions::source_for(s).and_then(|src| src.holder_pid(s)) == Some(cur))
            }) {
                found = Some(s.clone());
                break;
            }
            match crate::procfs::stat(cur) {
                Some(st) if st.ppid > 1 => cur = st.ppid,
                _ => break,
            }
        }
        let Some(s) = found else {
            return tools::text("could not identify your session process", true);
        };
        let mut from = Map::new();
        from.insert("from".into(), json!(s.name));
        from.insert("session".into(), json!(s.session_id));
        from.insert("lane".into(), json!("c"));
        let res = self.share_impl(tool, args, &from);
        if res["isError"] != true {
            self.notify(&format!("the user's session \"{}\" showed the user {}", s.name, tool), false, None);
        }
        res
    }

    pub fn tell(&self, worker: &str, line: &str, urgent: bool, key: Option<&str>) {
        let quiet = self.get(worker).is_some_and(|w| w.with_rec(|r| r.quiet));
        self.notify(line, urgent && !quiet, key);
    }

    pub fn notify(&self, line: &str, urgent: bool, key: Option<&str>) {
        let spawn = {
            let mut g = self.batch.lock().unwrap();
            queue(&mut g.0, line, urgent, key);
            if !g.1 {
                g.1 = true;
                true
            } else {
                false
            }
        };
        if spawn && let Some(me) = self.me.upgrade() {
            let wait = batch_wait();
            if wait.is_zero() || tokio::runtime::Handle::try_current().is_err() {
                me.flush_batch();
            } else {
                tokio::spawn(async move {
                    tokio::time::sleep(wait).await;
                    me.flush_batch();
                });
            }
        }
    }

    fn flush_batch(&self) {
        let items = {
            let mut g = self.batch.lock().unwrap();
            g.1 = false;
            std::mem::take(&mut g.0)
        };
        let Some(d) = self.dispatcher.get() else { return };
        for out in flushed(&items) {
            match out {
                Out::Wake(t) => d.wake(&t),
                Out::Note(t, k) => d.note(&t, Some(&k)),
            }
        }
    }

    pub fn report(&self, w: &Worker, event: &str, text: &str) {
        let r = w.rec();
        let report_path = if matches!(event, "done" | "failed") {
            write_long_report(&self.state.join("workers"), &r.id, text)
        } else {
            None
        };
        let mut ev =
            json!({"type": "worker", "event": event, "worker": r.id, "name": r.name, "text": chars(text, 4000)});
        if let Some(c) = &r.cohort {
            ev["cohort"] = json!(c);
        }
        if let Some(ws_id) = &r.workspace_id {
            ev["workspace_id"] = json!(ws_id);
            if let Some(ws) = self.thread(ws_id) {
                ws.add(ev);
                self.changed_threads();
            }
        } else {
            let _ = self.events.add(ev);
        }
        let is_terminal = matches!(event, "done" | "failed" | "stopped" | "interrupted" | "blocked");
        let cohort_held = is_terminal && self.cohort_holds_worker(&r.id).is_some();
        let bundled = matches!(event, "done" | "failed" | "stopped" | "interrupted")
            && self.watches.get().is_some_and(|ws| ws.bundles_worker(&r.id));
        let body = if let Some(rp) = &report_path {
            let log_p = self.state.join("workers").join(format!("{}.jsonl", r.id));
            let (files, extra) = tools::edited_files_from_log(&log_p, END_WAKEUP_FILES);
            let mut s = format!("{}...\nFull report: {}", chars(text.trim(), END_WAKEUP_CHARS), rp.display());
            if !files.is_empty() {
                s.push_str(&format!("\nFiles: {}", files.join(", ")));
                if extra > 0 {
                    s.push_str(&format!(" (+{extra})"));
                }
            }
            s
        } else {
            text.to_string()
        };
        let line = match event {
            "done" => format!("shikigami {} ({}) finished: {}", r.name, r.id, body),
            "failed" => format!("shikigami {} ({}) failed: {}", r.name, r.id, body),
            "asking" => format!("shikigami {} ({}) asks: {}", r.name, r.id, body),
            "stopped" => format!("shikigami {} ({}) stopped", r.name, r.id),
            "interrupted" => format!("shikigami {} ({}) was interrupted by a restart", r.name, r.id),
            other => format!("shikigami {} ({}) {other}: {}", r.name, r.id, body),
        };
        if cohort_held {
            self.cohort_on_worker_event(&r.id, event, text);
        } else if !bundled {
            let urgent = matches!(event, "done" | "failed" | "asking");
            if let Some(ws_id) = &r.workspace_id {
                self.spawn_workspace_delivery(ws_id.clone(), line, urgent && !r.quiet);
            } else {
                self.tell(&r.id, &line, urgent, Some(&format!("w:{}:{event}", r.id)));
            }
        }
        if is_terminal
            && let Some(me) = self.me.upgrade()
            && tokio::runtime::Handle::try_current().is_ok()
        {
            tokio::spawn(me.process_queues(Some(r.id), Some(event.into())));
        }
    }

    pub fn report_peer_handoff(&self, w: &Worker, _text: &str) {
        let r = w.rec();
        self.tell(
            &r.id,
            &format!("shikigami {} ({}) handed off to peer", r.name, r.id),
            false,
            Some(&format!("w:{}:handoff", r.id)),
        );
        if let Some(me) = self.me.upgrade()
            && tokio::runtime::Handle::try_current().is_ok()
        {
            tokio::spawn(me.process_queues(Some(r.id), Some("done".into())));
        }
    }

    fn lock_is_busy(&self, lock: &str, ignore_id: Option<&str>) -> bool {
        self.workers.lock().unwrap().iter().any(|w| {
            ignore_id != Some(w.id.as_str())
                && w.with_rec(|r| {
                    r.lock.as_deref() == Some(lock)
                        && (r.lock_held || matches!(r.state.as_str(), "starting" | "running" | "asking"))
                })
        })
    }

    pub fn will_queue(&self, lock: Option<&str>, after: &[String]) -> bool {
        let deps_done = after.iter().all(|k| self.find(k).is_some_and(|w| w.state() == "done"));
        let busy = lock.is_some_and(|l| {
            self.lock_is_busy(l, None)
                || self
                    .workers
                    .lock()
                    .unwrap()
                    .iter()
                    .any(|w| w.with_rec(|r| r.lock.as_deref() == Some(l) && r.state == "queued"))
        });
        !deps_done || busy
    }

    fn validate_linked_worker(&self, key: &str, allow_archived: bool) -> Result<Arc<Worker>, String> {
        let w = self.find(key).ok_or_else(|| format!("no shikigami named \"{key}\""))?;
        let r = w.rec();
        if r.thread.is_some() {
            return Err(format!("{} is a project", r.name));
        }
        if r.state == "released" {
            return Err(format!("{} is released", r.name));
        }
        if !allow_archived && self.archive.worker(&r) {
            return Err(format!("{} is archived", r.name));
        }
        Ok(w)
    }

    fn check_peer_link(&self, from: &Worker, to: &Worker) -> Result<(), String> {
        if from.id == to.id {
            return Err("cannot message yourself".into());
        }
        let (a, b) = (from.rec(), to.rec());
        if b.thread.is_some() || b.state == "released" || self.archive.worker(&b) {
            return Err(format!("{} cannot receive peer messages", b.name));
        }
        if !a.can_message.contains(&b.id) || !b.can_message.contains(&a.id) {
            return Err(format!("{} and {} are not linked peers", a.name, b.name));
        }
        Ok(())
    }

    fn reserve_peer_hop(&self, from: &Worker, to: &Worker) -> Result<(u32, u32), String> {
        let _g = self.peer_lock.lock().unwrap();
        let (a, b) = (from.rec(), to.rec());
        let cap = peer_cap(&a, &b);
        let used = a.peer_turns.get(&b.id).copied().unwrap_or(0) + b.peer_turns.get(&a.id).copied().unwrap_or(0);
        if used >= cap {
            let msg = format!(
                "peer message limit reached ({used}/{cap}, max_peer_turns) between {} ({}) and {} ({}); escalating to seimei",
                a.name, a.id, b.name, b.id
            );
            from.add(json!({"type": "system", "level": "warn", "text": msg}));
            let _ = self.events.add(json!({"type": "system", "level": "warn", "text": msg}));
            self.notify(&msg, true, Some(&format!("peer_cap:{}:{}", a.id, b.id)));
            return Err(msg);
        }
        from.edit(|r| *r.peer_turns.entry(b.id.clone()).or_insert(0) += 1);
        self.changed_workers();
        Ok((used + 1, cap))
    }

    fn rollback_peer_hop(&self, from: &Worker, to: &Worker) {
        let _g = self.peer_lock.lock().unwrap();
        from.edit(|r| {
            if let Some(c) = r.peer_turns.get_mut(&to.id) {
                *c = c.saturating_sub(1);
                if *c == 0 {
                    r.peer_turns.remove(&to.id);
                }
            }
        });
        self.changed_workers();
    }

    fn link_peers(&self, w: &Arc<Worker>, peers: &[Arc<Worker>]) {
        let _g = self.peer_lock.lock().unwrap();
        for p in peers {
            let became = p.edit(|r| {
                let empty = r.can_message.is_empty();
                if !r.can_message.contains(&w.id) {
                    r.can_message.push(w.id.clone());
                }
                empty
            });
            if became {
                p.tools_stale.store(true, Ordering::SeqCst);
                if !ACTIVE.contains(&p.state().as_str()) {
                    p.cmd(Cmd::EvictIdle);
                }
            }
        }
    }

    fn unlink_peers(&self, id: &str, peers: &[Arc<Worker>]) {
        let _g = self.peer_lock.lock().unwrap();
        for p in peers {
            p.edit(|r| {
                r.can_message.retain(|x| x != id);
                r.peer_turns.remove(id);
            });
        }
    }

    fn handoff_block_for(&self, key: &str) -> Result<String, String> {
        if let Some(w) = self.find(key) {
            let r = w.rec();
            let path = self.state.join("workers").join(format!("{}.jsonl", r.id));
            let sum = tools::peek_log_last_assistant(&path)
                .or_else(|| (!r.result.is_empty()).then(|| r.result.clone()))
                .or_else(|| (!r.summary.is_empty()).then(|| r.summary.clone()));
            let (files, extra) = tools::edited_files_from_log(&path, tools::HANDOFF_FILES_MAX);
            return Ok(tools::format_handoff(&r.name, &r.id, sum.as_deref(), &files, extra));
        }
        let path = tools::safe_worker_log(&self.state, key).ok_or_else(|| format!("no shikigami named \"{key}\""))?;
        let sum = tools::peek_log_last_assistant(&path);
        let (files, extra) = tools::edited_files_from_log(&path, tools::HANDOFF_FILES_MAX);
        Ok(tools::format_handoff(key, key, sum.as_deref(), &files, extra))
    }

    fn build_after_handoff(&self, after_ids: &[String], task: &str) -> String {
        let blocks: Vec<String> = after_ids.iter().filter_map(|id| self.handoff_block_for(id).ok()).collect();
        if blocks.is_empty() { task.into() } else { format!("{}\n\n---\n\n{task}", blocks.join("\n\n")) }
    }

    fn propagate_blocked(&self, bad_ids: Vec<(String, String)>) {
        let mut queue: VecDeque<(String, String)> = bad_ids.into();
        let mut visited = HashSet::new();
        while let Some((bad_id, reason)) = queue.pop_front() {
            if !visited.insert(bad_id.clone()) {
                continue;
            }
            let dep_name = self.get(&bad_id).map(|d| d.name()).unwrap_or_else(|| bad_id.clone());
            for w in self.all() {
                let dep = w.with_rec(|r| r.state == "queued" && r.after.contains(&bad_id));
                if dep {
                    let msg = format!("upstream {dep_name} ({bad_id}) {reason}");
                    self.mark_blocked(&w, &msg);
                    queue.push_back((w.id.clone(), "blocked".into()));
                }
            }
        }
    }

    fn mark_blocked(&self, w: &Worker, reason: &str) {
        w.set("blocked", |r| {
            r.blocked_reason = Some(reason.into());
            r.lock_held = false;
            r.summary = format!("Blocked: {reason}");
        });
        let r = w.rec();
        let mut ev = json!({"type": "worker", "event": "blocked", "worker": w.id, "name": w.name(), "text": reason});
        if let Some(c) = &r.cohort {
            ev["cohort"] = json!(c);
        }
        if let Some(ws_id) = &r.workspace_id {
            ev["workspace_id"] = json!(ws_id);
            if let Some(ws) = self.thread(ws_id) {
                ws.add(ev);
                self.changed_threads();
            }
        } else {
            let _ = self.events.add(ev);
        }
        if self.cohort_holds_worker(&w.id).is_some() {
            self.cohort_on_worker_event(&w.id, "blocked", reason);
        } else if let Some(ws_id) = &r.workspace_id {
            let line = format!("shikigami {} ({}) blocked: {reason}", w.name(), w.id);
            self.spawn_workspace_delivery(ws_id.clone(), line, !r.quiet);
        } else {
            self.tell(
                &w.id,
                &format!("shikigami {} ({}) blocked: {reason}", w.name(), w.id),
                true,
                Some(&format!("w:{}:blocked", w.id)),
            );
        }
    }

    async fn run_lock_check(&self, lname: &str, prev: &Record, next: &Record) -> Result<(), String> {
        let Some(spec) = self.locks.get().and_then(|m| m.get(lname)).cloned() else { return Ok(()) };
        let Some(argv) = spec.check_command else { return Ok(()) };
        let (prog, args) = argv.split_first().ok_or("empty lock check_command")?;
        let mut cmd = tokio::process::Command::new(prog);
        cmd.args(args)
            .env("SEIMEI_LOCK_NAME", lname)
            .env("SEIMEI_PREV_WORKER_ID", &prev.id)
            .env("SEIMEI_PREV_WORKER_NAME", &prev.name)
            .env("SEIMEI_PREV_WORKER_STATE", &prev.state)
            .env("SEIMEI_NEXT_WORKER_ID", &next.id)
            .env("SEIMEI_NEXT_WORKER_NAME", &next.name)
            .kill_on_drop(true);
        let out = tokio::time::timeout(spec.timeout, cmd.output())
            .await
            .map_err(|_| "timed out".to_string())?
            .map_err(|e| e.to_string())?;
        if out.status.success() {
            Ok(())
        } else {
            let err = String::from_utf8_lossy(if out.stderr.is_empty() { &out.stdout } else { &out.stderr })
                .trim()
                .to_string();
            Err(if err.is_empty() { format!("exit {}", out.status.code().unwrap_or(-1)) } else { chars(&err, 200) })
        }
    }

    pub async fn process_queues(self: Arc<Self>, ended_id: Option<String>, ended_state: Option<String>) {
        let _sched = self.sched_lock.lock().await;
        let mut released_lock: Option<(String, Record)> = None;
        if let Some(eid) = &ended_id
            && let Some(w) = self.get(eid)
        {
            let prev = w.edit(|r| {
                let held = std::mem::take(&mut r.lock_held);
                held.then(|| (r.lock.clone(), r.clone()))
            });
            if let Some((Some(lname), rec)) = prev {
                self.changed_workers();
                released_lock = Some((lname, rec));
            }
        }
        if let (Some(eid), Some(st)) = (&ended_id, &ended_state)
            && matches!(st.as_str(), "failed" | "stopped" | "interrupted" | "blocked")
        {
            self.propagate_blocked(vec![(eid.clone(), st.clone())]);
        }
        // Scan queued workers for any stale bad upstream.
        let mut stale_bad = vec![];
        for w in self.all() {
            let r = w.rec();
            if r.state == "queued" {
                for dep in &r.after {
                    let st = self.get(dep).map(|d| d.state());
                    if st.as_deref().is_none_or(|s| matches!(s, "failed" | "stopped" | "interrupted" | "blocked")) {
                        stale_bad.push((dep.clone(), st.unwrap_or_else(|| "missing".into())));
                    }
                }
            }
        }
        if !stale_bad.is_empty() {
            self.propagate_blocked(stale_bad);
        }
        let mut queued: Vec<Arc<Worker>> = self.all().into_iter().filter(|w| w.state() == "queued").collect();
        queued.sort_by(|a, b| {
            a.with_rec(|x| (x.created, x.id.clone()))
                .partial_cmp(&b.with_rec(|y| (y.created, y.id.clone())))
                .unwrap_or(std::cmp::Ordering::Equal)
        });
        if let Some((lname, prev_rec)) = released_lock {
            let ready: Vec<Arc<Worker>> = queued
                .iter()
                .filter(|w| {
                    w.with_rec(|r| {
                        r.lock.as_deref() == Some(lname.as_str())
                            && r.after.iter().all(|d| self.get(d).is_some_and(|x| x.state() == "done"))
                    })
                })
                .cloned()
                .collect();
            if let Some(first) = ready.first()
                && let Err(e) = self.run_lock_check(&lname, &prev_rec, &first.rec()).await
            {
                let msg = format!("lock \"{lname}\" check_command failed: {e}");
                let mut bad = vec![];
                for w in ready {
                    self.mark_blocked(&w, &msg);
                    bad.push((w.id.clone(), "blocked".into()));
                }
                self.propagate_blocked(bad);
            }
        }
        for w in queued {
            if w.state() != "queued" || self.running() >= tools::MAX_RUNNING {
                continue;
            }
            let r = w.rec();
            let deps_done = r.after.iter().all(|d| self.get(d).is_some_and(|x| x.state() == "done"));
            if !deps_done || r.lock.as_deref().is_some_and(|l| self.lock_is_busy(l, Some(&w.id))) {
                continue;
            }
            if let Some(br) = r.queued_worktree.clone() {
                let wt_path = self.state.join("worktrees").join(format!("{}-{}", r.id, slug(&r.name)));
                match worktree::add(Path::new(&r.cwd), &br, r.queued_base_ref.as_deref(), &wt_path).await {
                    Ok((wt, inner)) => {
                        w.edit(|rec| {
                            rec.worktree = Some(wt);
                            rec.cwd = inner.display().to_string();
                        });
                    }
                    Err(e) => {
                        self.mark_blocked(&w, &e);
                        self.propagate_blocked(vec![(w.id.clone(), "blocked".into())]);
                        continue;
                    }
                }
            }
            let raw_task = r.queued_task.clone().unwrap_or_else(|| r.task.clone());
            let launch = if !r.after.is_empty() && r.after_handoff {
                self.build_after_handoff(&r.after, &raw_task)
            } else {
                raw_task
            };
            w.set("starting", |rec| {
                rec.task = launch.clone();
                rec.lock_held = rec.lock.is_some();
                rec.queued_task = None;
                rec.queued_worktree = None;
                rec.queued_base_ref = None;
            });
            let mut ev = json!({"type": "worker", "event": "summoned", "worker": r.id, "name": r.name, "cwd": w.with_rec(|x| x.cwd.clone()), "model": r.model});
            if let Some(c) = &r.cohort {
                ev["cohort"] = json!(c);
            }
            if let Some(ws_id) = &r.workspace_id {
                ev["workspace_id"] = json!(ws_id);
                if let Some(ws) = self.thread(ws_id) {
                    ws.add(ev);
                    self.changed_threads();
                }
            } else {
                let _ = self.events.add(ev);
            }
            if let Err(e) = w.send(&launch, Some(&r.task), vec![]).await {
                w.set("failed", |rec| {
                    rec.lock_held = false;
                    rec.summary = format!("Failed to start: {e}");
                });
                self.report(&w, "failed", &format!("Failed to start: {e}"));
                self.propagate_blocked(vec![(w.id.clone(), "failed".into())]);
            }
        }
    }

    pub async fn summon(&self, s: Summon) -> Result<Arc<Worker>, String> {
        self.summon_inner(s, None, None).await
    }

    pub async fn summon_batch(
        &self,
        items: Vec<Summon>,
        cohort: Option<String>,
        arrival: &str,
        workspace_id: Option<String>,
        timeout_secs: Option<f64>,
        fail_fast: bool,
    ) -> Result<(Option<String>, Vec<Arc<Worker>>), String> {
        if items.is_empty() {
            return Err("batch must contain at least one shikigami".into());
        }
        let resolved_ws = match workspace_id.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            Some(k) => Some(self.thread(k).ok_or_else(|| format!("no project named \"{k}\""))?.id.clone()),
            None => None,
        };
        let cohort_id = match cohort.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            Some(c) => Some(c.to_string()),
            None if arrival == ARRIVAL_COHORT => Some(format!("cohort-{}", hex(&random_bytes(3)))),
            None => None,
        };
        if let Some(cid) = &cohort_id {
            self.cohort_begin_batch(cid.clone(), resolved_ws.clone(), arrival, timeout_secs, fail_fast);
        }
        let mut spawned = Vec::with_capacity(items.len());
        let mut err = None;
        for mut item in items {
            if item.workspace_id.is_none() {
                item.workspace_id = resolved_ws.clone();
            }
            if item.cohort.is_none() {
                item.cohort = cohort_id.clone();
            }
            if item.arrival.is_none() && cohort_id.is_some() {
                item.arrival = Some(arrival.into());
            }
            if item.cohort_timeout_secs.is_none() {
                item.cohort_timeout_secs = timeout_secs;
            }
            item.cohort_fail_fast |= fail_fast;
            match self.summon_inner(item, None, None).await {
                Ok(w) => spawned.push(w),
                Err(e) => {
                    err = Some(e);
                    break;
                }
            }
        }
        if let Some(cid) = &cohort_id {
            self.cohort_finish_batch(cid);
        }
        if let Some(e) = err {
            if spawned.is_empty() {
                return Err(e);
            }
            return Err(format!("batch stopped after spawning {} worker(s): {e}", spawned.len()));
        }
        Ok((cohort_id, spawned))
    }

    async fn summon_inner(
        &self,
        mut s: Summon,
        existing_wt: Option<Worktree>,
        inherited: Option<InheritedComms>,
    ) -> Result<Arc<Worker>, String> {
        let workspace_id = match s.workspace_id.as_deref().map(str::trim).filter(|x| !x.is_empty()) {
            Some(k) => Some(self.thread(k).ok_or_else(|| format!("no project named \"{k}\""))?.id.clone()),
            None => None,
        };
        let cohort_name = s.cohort.as_deref().map(str::trim).filter(|x| !x.is_empty()).map(String::from);
        if let Some(c) = &cohort_name
            && (c.chars().count() > 64 || c.chars().any(char::is_control))
        {
            return Err("cohort must be 64 characters or fewer without control characters".into());
        }
        let arrival_mode = match s.arrival.as_deref().map(str::trim).filter(|x| !x.is_empty()) {
            Some(a) => Some(normalize_arrival(Some(a), false)?.to_string()),
            None => None,
        };
        if let Some(m) = s.mode.as_deref().filter(|m| !m.is_empty())
            && !permissions::within(m, &self.mode)
        {
            return Err(format!(
                "mode {m} lets through more than the shikigami mode set in config ({}); only the user can raise it, on the Agents page",
                self.mode
            ));
        }
        let raw_cwd = if s.cwd.trim().is_empty() { "~" } else { s.cwd.trim() };
        let cwd_p = PathBuf::from(expand(raw_cwd));
        let cwd_p = std::fs::canonicalize(&cwd_p).unwrap_or(cwd_p);
        if !cwd_p.is_dir() {
            return Err(format!("no such folder: {}", cwd_p.display()));
        }
        if let Some(e) = s.effort.as_deref().filter(|e| !e.is_empty())
            && !EFFORTS.contains(&e)
        {
            return Err(format!("effort is one of {}", EFFORTS.join(", ")));
        }
        let plan = crate::plan::get();
        if !s.context.is_empty() && !plan.contexts().contains(&s.context.as_str()) {
            return Err(format!("context is one of {}", plan.contexts().join(", ")));
        }
        if s.ephemeral && s.link.is_some() {
            return Err("ephemeral shikigami cannot be linked to a task_id".into());
        }
        if let Some(tid) = s.link.as_deref()
            && self.board.lock().unwrap().find(tid).is_none()
        {
            return Err(format!("no task {tid} on the board"));
        }
        let unk = self.plugins.unknown(&s.tools);
        if !unk.is_empty() {
            return Err(format!(
                "no such tool group: {} (enabled: {})",
                unk.join(", "),
                self.plugins.names().join(", ")
            ));
        }
        let h_raw =
            s.harness.as_deref().map(hmod::canonical_id).filter(|h| !h.is_empty()).or_else(|| self.default_harness());
        let reg = self.registry();
        let (harness_opt, model) = match h_raw.filter(|h| !hmod::is_builtin(h)) {
            Some(hid) => {
                let entry = reg.get(hid).ok_or_else(|| {
                    format!("harness is {} or an agent from config [agents] ({})", harness::KIND, reg.ids().join(", "))
                })?;
                let m = entry.resolve_model((!s.model.is_empty()).then_some(s.model.as_str()))?;
                (Some(hid.to_string()), m)
            }
            None => (None, if s.model.is_empty() { plan.work.clone() } else { s.model.clone() }),
        };
        if let Some(hf) = s.handoff_from.as_deref().filter(|x| !x.is_empty()) {
            let block = self.handoff_block_for(hf)?;
            s.task = format!("{block}\n\n---\n\n{}", s.task);
        }
        if let Some(r) = s.role.as_deref()
            && !matches!(r, "build" | "gate" | "lead")
        {
            return Err(format!("role is build, gate or lead, not {r}"));
        }
        if let Some(mp) = s.max_peer_turns
            && !(1..=HARD_MAX_PEER_TURNS).contains(&mp)
        {
            return Err(format!("max_peer_turns must be between 1 and {HARD_MAX_PEER_TURNS}"));
        }
        let mut peer_ws = vec![];
        for k in &s.can_message {
            peer_ws.push(self.validate_linked_worker(k, false)?);
        }
        let lock = s.lock.as_deref().map(str::trim).filter(|l| !l.is_empty()).map(String::from);
        if let Some(l) = &lock
            && (l.chars().count() > 64 || l.chars().any(char::is_control))
        {
            return Err("lock must be 64 characters or fewer without control characters".into());
        }
        let mut after_ids = vec![];
        for k in &s.after {
            let w = self.validate_linked_worker(k, true)?;
            if matches!(w.state().as_str(), "failed" | "stopped" | "interrupted" | "blocked") {
                return Err(format!("dependency {} is already {}", w.name(), w.state()));
            }
            after_ids.push(w.id.clone());
        }
        if s.base_ref.is_some() && s.worktree.is_none() {
            return Err("base_ref requires worktree".into());
        }
        let _sched = self.sched_lock.lock().await;
        let deps_done = after_ids.iter().all(|id| self.get(id).is_some_and(|w| w.state() == "done"));
        let lock_busy = lock.as_deref().is_some_and(|l| {
            self.lock_is_busy(l, None)
                || self
                    .workers
                    .lock()
                    .unwrap()
                    .iter()
                    .any(|w| w.with_rec(|r| r.lock.as_deref() == Some(l) && r.state == "queued"))
        });
        let should_queue = !deps_done || lock_busy;
        let id = hex(&random_bytes(4));
        let name = if s.name.trim().is_empty() { slug(&title_of(&s.task, &id)) } else { s.name.trim().to_string() };
        let (mut worktree, mut cwd, mut queued_wt, mut queued_base) =
            (existing_wt.clone(), cwd_p.display().to_string(), None, None);
        if worktree.is_none()
            && let Some(br) = s.worktree.as_deref().filter(|b| !b.is_empty())
        {
            if should_queue {
                worktree::validate_add(&cwd_p, br, s.base_ref.as_deref()).await?;
                (queued_wt, queued_base) = (Some(br.to_string()), s.base_ref.clone());
            } else {
                let wt_path = self.state.join("worktrees").join(format!("{id}-{}", slug(&name)));
                let (wt, inner) = worktree::add(&cwd_p, br, s.base_ref.as_deref(), &wt_path).await?;
                (worktree, cwd) = (Some(wt), inner.display().to_string());
            }
        }
        let after_handoff = s.after_handoff.unwrap_or(true);
        let launch_prompt = if !should_queue && !after_ids.is_empty() && after_handoff {
            self.build_after_handoff(&after_ids, &s.task)
        } else {
            s.task.clone()
        };
        let at = now();
        let mut can_message: Vec<String> = peer_ws.iter().map(|w| w.id.clone()).collect();
        let (peer_turns, max_peer_turns) = match inherited {
            Some(inh) => {
                for pid in inh.can_message {
                    if !can_message.contains(&pid) {
                        can_message.push(pid);
                    }
                }
                (inh.peer_turns, s.max_peer_turns.or(inh.max_peer_turns))
            }
            None => (BTreeMap::new(), s.max_peer_turns),
        };
        let timeout_mins = s.timeout_mins.filter(|&m| m >= 1);
        let rec = Record {
            id: id.clone(),
            name: name.clone(),
            task: s.task.clone(),
            cwd: cwd.clone(),
            model: model.clone(),
            effort: s.effort.clone(),
            context_cap: s.context.clone(),
            subagents: if s.subagents.is_empty() { plan.quick.clone() } else { s.subagents.clone() },
            session_id: uuid4(),
            state: if should_queue { "queued" } else { "starting" }.into(),
            created: at,
            updated: at,
            mode: s.mode.clone(),
            quiet: s.quiet,
            ephemeral: s.ephemeral,
            timeout_mins,
            timeout_at: timeout_mins.map(|m| at + m as f64 * timeout_unit()),
            role: s.role.clone(),
            can_message,
            max_peer_turns,
            peer_turns,
            harness: harness_opt,
            account: s.account.clone(),
            parent_id: s.parent_id.clone(),
            thread_id: s.thread_id.clone(),
            project: s.project.clone(),
            tools: s.tools.clone(),
            worktree: worktree.clone(),
            lock: lock.clone(),
            lock_held: !should_queue && lock.is_some(),
            after: after_ids.clone(),
            after_handoff,
            queued_task: should_queue.then(|| s.task.clone()),
            queued_worktree: queued_wt,
            queued_base_ref: queued_base,
            workspace_id: workspace_id.clone(),
            cohort: cohort_name.clone(),
            arrival: arrival_mode.clone(),
            ..Record::default()
        };
        let log_path = self.state.join("workers").join(format!("{id}.jsonl"));
        let log = EventLog::open(&log_path).map_err(|e| e.to_string())?;
        let w = Worker::new(rec, log, self.me.clone());
        self.workers.lock().unwrap().push(w.clone());
        self.link_peers(&w, &peer_ws);
        if let Some(cid) = &cohort_name {
            let eff_arr = arrival_mode.as_deref().unwrap_or(ARRIVAL_EACH);
            self.cohort_add_member(cid, &id, workspace_id.clone(), eff_arr, s.cohort_timeout_secs, s.cohort_fail_fast);
        }
        if !s.ephemeral {
            let board_res = if let Some(tid) = s.link.as_deref() {
                self.board.lock().unwrap().give(&id, &name, tid).map(|_| ()).map_err(|e| e.to_string())
            } else {
                let proj = s
                    .project
                    .clone()
                    .or_else(|| {
                        crate::transcripts::project_of(&format!("{}/x", w.with_rec(|r| r.project_dir().to_string())))
                    })
                    .unwrap_or_else(|| "general".into());
                let title = title_of(&s.task, &name);
                let mut nt = NewTask::new(&title, &proj, &name);
                nt.worker = Some(&id);
                self.board.lock().unwrap().add(nt).map(|_| ()).map_err(|e| e.to_string())
            };
            if let Err(e) = board_res {
                self.workers.lock().unwrap().retain(|x| x.id != id);
                self.unlink_peers(&id, &peer_ws);
                let _ = std::fs::remove_file(&log_path);
                if existing_wt.is_none()
                    && let Some(wt) = worktree
                {
                    let _ = worktree::remove(&wt, true).await;
                }
                return Err(e);
            }
        }
        drop(_sched);
        if should_queue {
            self.changed_workers();
            let mut ev = json!({"type": "worker", "event": "queued", "worker": id, "name": name, "cwd": cwd, "model": model, "lock": lock, "after": after_ids});
            if let Some(c) = &cohort_name {
                ev["cohort"] = json!(c);
            }
            if let Some(ws_id) = &workspace_id {
                ev["workspace_id"] = json!(ws_id);
                if let Some(ws) = self.thread(ws_id) {
                    ws.add(ev);
                    self.changed_threads();
                }
            } else {
                let _ = self.events.add(ev);
            }
            return Ok(w);
        }
        let mut ev =
            json!({"type": "worker", "event": "summoned", "worker": id, "name": name, "cwd": cwd, "model": model});
        if let Some(c) = &cohort_name {
            ev["cohort"] = json!(c);
        }
        if let Some(ws_id) = &workspace_id {
            ev["workspace_id"] = json!(ws_id);
            if let Some(ws) = self.thread(ws_id) {
                ws.add(ev);
                self.changed_threads();
            }
        } else {
            let _ = self.events.add(ev);
        }
        if let Err(e) = w.send(&launch_prompt, Some(&s.task), vec![]).await {
            self.unlink_peers(&id, &peer_ws);
            w.set("failed", |r| {
                r.lock_held = false;
                r.summary = format!("Failed to start: {e}");
                if existing_wt.is_none()
                    && let Some(wt) = r.worktree.take()
                {
                    r.cwd = wt.repo;
                } else if existing_wt.is_some() {
                    r.worktree = None;
                }
            });
            self.report(&w, "failed", &format!("Failed to start: {e}"));
            if existing_wt.is_none()
                && let Some(wt) = worktree
            {
                let _ = worktree::remove(&wt, true).await;
            }
            if let Some(me) = self.me.upgrade() {
                tokio::spawn(me.process_queues(Some(id), Some("failed".into())));
            }
            return Err(e);
        }
        Ok(w)
    }

    fn rotated_name(base: &str) -> String {
        let (stem, n) = match base.rsplit_once("-r") {
            Some((s, num)) if num.parse::<u32>().is_ok() => (s, num.parse::<u32>().unwrap() + 1),
            _ => (base, 2),
        };
        let suf = format!("-r{n}");
        format!("{}{suf}", chars(stem, 32usize.saturating_sub(suf.len())))
    }

    pub async fn rotate(
        &self,
        prev: &Arc<Worker>,
        task: String,
        tid: Option<&str>,
        max_running: usize,
        confirmed: bool,
    ) -> Result<Arc<Worker>, String> {
        self.rotate_locked(prev, task, tid.map(String::from), max_running, confirmed, true, None).await
    }

    async fn rotate_from_peer(
        &self,
        prev: &Arc<Worker>,
        task: String,
        from_hop: Option<(String, u32)>,
    ) -> Result<Arc<Worker>, String> {
        self.rotate_locked(prev, task, None, tools::MAX_RUNNING, true, false, from_hop).await
    }

    #[allow(clippy::too_many_arguments)]
    async fn rotate_locked(
        &self,
        prev: &Arc<Worker>,
        task: String,
        tid: Option<String>,
        max_running: usize,
        confirmed: bool,
        require_ended: bool,
        _from_hop: Option<(String, u32)>,
    ) -> Result<Arc<Worker>, String> {
        let _wt_g = prev.worktree_lock.write().await;
        let rec = prev.rec();
        if self.archive.worker(&rec) {
            return Err(format!("{} is archived", rec.name));
        }
        if require_ended {
            if !matches!(rec.state.as_str(), "done" | "failed" | "stopped" | "interrupted" | "asking") {
                return Err(format!("{} is {} (stop it first)", rec.name, rec.state));
            }
        } else if matches!(rec.state.as_str(), "running" | "starting" | "released") {
            return Err(format!("{} is {}", rec.name, rec.state));
        }
        if rec.state == "asking" {
            prev.stop().await;
            let _ =
                self.events.add(json!({"type": "worker", "event": "settled", "worker": prev.id, "name": prev.name()}));
        }
        if self.running() >= max_running && !confirmed {
            return Err(format!(
                "Already {} shikigami running (limit {max_running}); pass confirmed=true.",
                self.running()
            ));
        }
        prev.let_go().await;
        let active_wt = rec.worktree.clone().filter(|w| !w.removed);
        let link = tid.or_else(|| self.current(&prev.id).map(|(id, _)| id));
        let inh = InheritedComms {
            can_message: rec.can_message.clone(),
            peer_turns: rec.peer_turns.clone(),
            max_peer_turns: rec.max_peer_turns,
        };
        let s = Summon {
            name: Self::rotated_name(&rec.name),
            task,
            cwd: rec.cwd.clone(),
            model: rec.model.clone(),
            effort: rec.effort.clone(),
            context: rec.context_cap.clone(),
            subagents: rec.subagents.clone(),
            link,
            tools: rec.tools.clone(),
            mode: rec.mode.clone(),
            harness: rec.harness.clone(),
            account: rec.account.clone(),
            quiet: rec.quiet,
            ephemeral: rec.ephemeral,
            timeout_mins: rec.timeout_mins,
            handoff_from: Some(prev.id.clone()),
            role: rec.role.clone(),
            workspace_id: rec.workspace_id.clone(),
            ..Summon::default()
        };
        let fresh = self.summon_inner(s, active_wt.clone(), Some(inh)).await?;
        {
            let _pg = self.peer_lock.lock().unwrap();
            for pid in &rec.can_message {
                if let Some(peer) = self.get(pid) {
                    peer.edit(|r| {
                        for x in &mut r.can_message {
                            if x == &prev.id {
                                *x = fresh.id.clone();
                            }
                        }
                        if let Some(c) = r.peer_turns.remove(&prev.id) {
                            r.peer_turns.insert(fresh.id.clone(), c);
                        }
                    });
                }
            }
            prev.edit(|r| {
                r.can_message.clear();
                r.peer_turns.clear();
                if let Some(wt) = r.worktree.take() {
                    r.cwd = wt.repo;
                }
            });
        }
        let _ = self.set_archived(prev, true);
        Ok(fresh)
    }

    pub fn terminal_argv(&self, on: Option<&str>, name: &str, session_id: &str) -> Result<Vec<String>, String> {
        match on {
            None => Ok(harness::resume_argv(session_id.into())),
            Some(h) => {
                let a = self.agent(h).ok_or_else(|| format!("no ACP agent {h}"))?;
                crate::agy::resume_argv(&a, session_id)
                    .ok_or_else(|| format!("{name} runs on the ACP agent {h}, which cannot be opened in a terminal"))
            }
        }
    }

    pub fn resume_argv(&self, w: &Worker) -> Result<Vec<String>, String> {
        let r = w.rec();
        self.terminal_argv(w.agent().as_deref(), &r.name, &r.session_id)
    }

    pub async fn open_session(
        &self,
        name: &str,
        session_id: &str,
        cwd: &str,
        title: &str,
        extra: &[&str],
    ) -> Result<Option<Value>, String> {
        self.open_argv(self.terminal_argv(None, name, session_id)?, cwd, title, extra).await
    }

    pub async fn open_argv(
        &self,
        mut argv: Vec<String>,
        cwd: &str,
        title: &str,
        extra: &[&str],
    ) -> Result<Option<Value>, String> {
        argv.extend(extra.iter().map(|s| (*s).to_string()));
        let sh = |s: &str| shlex::try_quote(s).map(|c| c.into_owned()).unwrap_or_else(|_| s.into());
        let words: Vec<String> = argv.iter().map(|a| sh(a)).collect();
        let term = self.terminal.replace("{cwd}", &sh(cwd)).replace("{title}", &sh(title));
        let cmd = format!("{term} {}", words.join(" "));
        if let Some(w) = self.plugins.windows() {
            return w.spawn(&cmd, false).await;
        }
        let detach = crate::util::detach_argv("seimei-sessions");
        let argv = sessions::build_terminal_cmd(&self.terminal, cwd, title, &argv, &detach)?;
        let _ = sessions::spawn_detached_argv(&argv, cwd)?;
        Ok(None)
    }

    pub fn released(&self, session_id: &str, cwd: &str) -> Option<Arc<Worker>> {
        let want_p = transcript(session_id, cwd);
        self.all().into_iter().find(|w| {
            let r = w.rec();
            r.state == "released"
                && (r.session_id == session_id || (want_p.is_some() && transcript(&r.session_id, &r.cwd) == want_p))
        })
    }

    pub async fn adopt_start(&self, a: &Adoption) -> Result<(Arc<Worker>, Option<Record>), String> {
        let (w, before) = if let Some(prev) = self.released(&a.session_id, &a.cwd) {
            let old = prev.rec();
            prev.set("starting", |r| {
                r.started = true;
                r.released = None;
                r.server_window = Value::Null;
                r.question = None;
                r.model = a.model.clone();
                r.effort = a.effort.clone();
                r.context_cap = a.context.clone();
                r.harness = a.harness.clone();
            });
            (prev, Some(old))
        } else {
            let id = hex(&random_bytes(4));
            let at = now();
            let rec = Record {
                id: id.clone(),
                name: a.name.clone(),
                task: format!("Adopted session \"{}\"", a.origin),
                cwd: a.cwd.clone(),
                model: a.model.clone(),
                effort: a.effort.clone(),
                context_cap: a.context.clone(),
                subagents: crate::plan::get().quick.clone(),
                session_id: a.session_id.clone(),
                started: true,
                state: "starting".into(),
                created: at,
                updated: at,
                harness: a.harness.clone(),
                adopted: Some(a.origin.clone()),
                ..Record::default()
            };
            let log =
                EventLog::open(&self.state.join("workers").join(format!("{id}.jsonl"))).map_err(|e| e.to_string())?;
            let w = Worker::new(rec, log, self.me.clone());
            self.workers.lock().unwrap().push(w.clone());
            (w, None)
        };
        if let Err(e) = w.start().await {
            self.adopt_undo(&w, before).await;
            return Err(e);
        }
        Ok((w, before))
    }

    pub async fn adopt_undo(&self, w: &Arc<Worker>, before: Option<Record>) {
        w.let_go().await;
        self.plugins.forget(&format!("shikigami {}", w.name()), Some(&w.id));
        match before {
            Some(old) => {
                w.edit(|r| *r = old);
                self.changed_workers();
            }
            None => {
                self.workers.lock().unwrap().retain(|x| x.id != w.id);
                let _ = std::fs::remove_file(self.state.join("workers").join(format!("{}.jsonl", w.id)));
                self.changed_workers();
            }
        }
    }

    pub async fn adopt_go(
        &self,
        w: &Arc<Worker>,
        before: Option<Record>,
        a: &Adoption,
        first: &str,
    ) -> Result<(), String> {
        if let Some(old) = before {
            if let Some(rel) = old.released
                && let Some(p) = rel.path
            {
                let tl = sessions::timeline(Path::new(&p), Some(rel.offset), 200);
                for mut ev in tl["events"].as_array().cloned().unwrap_or_default() {
                    if let Some(o) = ev.as_object_mut() {
                        o.shift_remove("id");
                        o.shift_remove("t");
                    }
                    w.add(ev);
                }
            }
            if let Some(tid) = a.link.as_deref() {
                let _ = self.board.lock().unwrap().give(&w.id, &a.name, tid);
            }
        } else {
            if let Some(tid) = a.link.as_deref() {
                let _ = self.board.lock().unwrap().give(&w.id, &a.name, tid);
            } else {
                let proj = a
                    .project
                    .clone()
                    .or_else(|| crate::transcripts::project_of(&format!("{}/x", a.cwd)))
                    .unwrap_or_else(|| "general".into());
                let mut nt = NewTask::new(&a.name, &proj, &a.name);
                nt.worker = Some(&w.id);
                let _ = self.board.lock().unwrap().add(nt);
            }
        }
        let _ = self.events.add(json!({"type": "worker", "event": "summoned", "worker": w.id, "name": w.name(), "cwd": a.cwd, "model": a.model}));
        let prompt = if w.agent().is_some() { format!("{}\n\n{first}", w.prompt()) } else { first.into() };
        w.send(&prompt, Some(first), vec![]).await
    }

    pub fn startup(self: &Arc<Self>) -> Vec<String> {
        let mut notes = vec![];
        for t in self.threads() {
            if stoppable(&t.state()) {
                t.add(json!({"type": "system", "text": "Interrupted by a restart."}));
                t.set("idle", |_| {});
            }
        }
        let mut to_resume = vec![];
        let mut any_queued = false;
        let at = now();
        for w in self.all() {
            let st = w.state();
            if st == "queued" {
                any_queued = true;
                continue;
            }
            if !matches!(st.as_str(), "running" | "starting") {
                continue;
            }
            w.add(json!({"type": "system", "text": "Interrupted by a restart."}));
            let hit_cap = w.edit(|r| {
                r.resumes.retain(|&t| at - t < RESUME_WINDOW);
                if r.resumes.len() >= RESUME_CAP {
                    true
                } else {
                    r.resumes.push(at);
                    false
                }
            });
            if hit_cap {
                self.plugins.forget(&format!("shikigami {}", w.name()), Some(&w.id));
                w.set("interrupted", |r| r.summary = "Interrupted by repeated restarts.".into());
                self.report(&w, "interrupted", "");
                notes.push(format!("shikigami {} ({}) hit restart cap and stayed interrupted", w.name(), w.id));
            } else {
                to_resume.push(w);
            }
        }
        if !to_resume.is_empty() {
            let me = self.clone();
            tokio::spawn(async move {
                crate::deploys::settled(&me.state, Duration::from_secs(30)).await;
                let note = crate::deploys::note(&me.state);
                let extra = if note.is_empty() { String::new() } else { format!("\n{note}") };
                for w in to_resume {
                    let (started, task) = w.with_rec(|r| (r.started, r.task.clone()));
                    let (msg, shown) =
                        if started { (format!("{RESUME}{extra}"), RESUME.to_string()) } else { (task.clone(), task) };
                    if let Err(e) = w.send(&msg, Some(&shown), vec![]).await {
                        w.set("interrupted", |r| r.summary = format!("Could not resume: {e}"));
                        me.report(&w, "interrupted", "");
                    }
                }
            });
        }
        if any_queued {
            tokio::spawn(self.clone().process_queues(None, None));
        }
        notes
    }
}
