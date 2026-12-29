//! Shikigami: worker agent sessions summoned, scheduled, watched, and reported by seimei.
//!
//! Lock order: board -> sched_lock -> worktree_lock -> peer_lock -> pool/worker locks.

use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, LazyLock, Mutex, OnceLock, Weak};
use std::time::Duration;

use regex::Regex;
use seimei_proto::{BoxFuture, Permission, PermissionRequest, acp};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use tokio::sync::{mpsc, oneshot};
use tokio::time::{Instant, sleep_until};

use crate::aliases::Aliases;
use crate::approvals::Approvals;
use crate::archive::Archive;
use crate::artifacts::Artifacts;
use crate::audit::Audit;
use crate::cost::Cost;
use crate::events::EventLog;
use crate::files::Files;
use crate::harness::{Ev, Harness, Role, Spec, TurnEnd};
use crate::metrics::{self, WorkerEvents};
use crate::paths::{expand, home};
use crate::plugins::Plugins;
use crate::runtime::{self, CompactGuard, RoleHooks, STOP_TIMEOUT, SessionCallbacks, SpecInput};
use crate::sessions::{self, Own};
use crate::tasks::{Board, Fields};
use crate::transcripts::{brief, project_of};
use crate::uploads::Uploads;
use crate::usage::Usage;
use crate::util::{
    append_line, as_text, chars, far, file_sig, hex, now, random_bytes, read_state, save_json_compact, sh_quote, uuid4,
};

pub const HOT_ARCHIVE_AGE: f64 = 14.0 * 24.0 * 3600.0;
pub const HOT_FINISHED_CAP: usize = 200;
const SAVE_DEBOUNCE: Duration = Duration::from_millis(250);
const USER_EV_CACHE_CAP: usize = 512;

pub mod claude; // lint: allow scoped-name
mod thread;
pub mod worktree;
pub use crate::harness::acp::{Mode, acp_mode, shaped};
pub use claude as harness; // lint: allow scoped-name
use harness::transcript;
pub use thread::{NewThread, Quote, THREAD_AUTO, THREAD_TOOLS, Thread, split_title, thread_name};
pub use worktree::Worktree;

const PROMPT: &str = include_str!("worker.txt");
const COMPACT_CONTRACT: &str = "\
[seimei] After compaction reminder:
- End your final report with a 1-line `not exercised:` field listing untested paths (or `none`).
- Verify claims against primary sources (code, telemetry, binaries), never search snippets or mtimes.
- Prefer targeted `edit_file` edits over full overwrites and pass line ranges on files >300 lines; delegate >=40KB read-only scans on multi-step tasks to a `research` subagent.";
const GATE_ROLE_NOTE: &str = "\
Role: adversarial verification gate (read-only). Verify against primary sources (code, telemetry, binaries, \
abstracts) rather than summaries or file mtimes; mark anything unchecked as unverified. For ML or benchmark claims, \
check base sanity bounds (null/inverted metrics, leakage, nonzero gradients) before accepting a win.
Before writing or reviewing tests, state a brief contract: preconditions, invariants, and out-of-distribution bounds.
Run 1-2 adversarial mutant or null-sanity checks proving each key test actually fails when the underlying logic is broken.\n";

pub const EFFORTS: [&str; 5] = ["low", "medium", "high", "xhigh", "max"];
pub const MODELS: [&str; 4] = ["opus", "sonnet", "haiku", "fable"];
pub const CONTEXTS: [(&str, f64); 4] =
    [("200k", 200_000.0), ("256k", 256_000.0), ("400k", 400_000.0), ("1m", 1_000_000.0)];
pub const PROJECT_WORKER_RULES_MAX: usize = 4096;
pub const ACTIVE: [&str; 2] = ["running", "asking"];
pub const DEFAULT_MAX_PEER_TURNS: u32 = 6;
pub const HARD_MAX_PEER_TURNS: u32 = 20;

const DEFAULT_LOCK_CHECK_TIMEOUT: Duration = Duration::from_secs(30);
const START_SETTLE: Duration = Duration::from_secs(1);
const IDLE_DISCONNECT: Duration = Duration::from_secs(5);
const WARM_IDLE_DISCONNECT: Duration = Duration::from_secs(300);
const WARM_IDLE_CAP: usize = 3;
const AGY_WORKER_CONTEXT_CAP: i64 = 280_000;
const END_WAKEUP_CHARS: usize = 1500;
const END_WAKEUP_FILES: usize = 8;
const POLL_STEER: &str = "seimei: stop polling with manage_task/schedule; end your turn or do other work and wait reactively for the background task notification.";
const TRIVIAL_GRACE: Duration = Duration::from_secs(30);
const TRIVIAL: [&str; 2] = ["", "No response requested."];
const SHELL_GRACE: Duration = Duration::from_secs(20);
const SHELLS_DONE: &str =
    "seimei: your background commands have finished. Check their output, then finish the task with your report.";
const TIMEOUT_NUDGE: &str = "seimei: time budget reached: stop exploring and report your verified findings now.";
const CHUNK_PAUSE: Duration = Duration::from_millis(500);
const RESUME: &str = "continue: seimei restarted, check your state first";
const RESUME_CAP: usize = 3;
const RESUME_WINDOW: f64 = 3600.0;
const RECENT: f64 = 24.0 * 3600.0;
const NUDGE_AFTER: u64 = 25;

static STEP: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"Task #(\w+)").unwrap());

pub fn stoppable(state: &str) -> bool {
    ACTIVE.contains(&state) || matches!(state, "starting" | "queued")
}

fn env_secs(key: &str, default: f64, min: f64) -> f64 {
    std::env::var(key).ok().and_then(|v| v.parse::<f64>().ok()).unwrap_or(default).max(min)
}
fn timeout_grace() -> Duration {
    Duration::from_secs_f64(env_secs("SEIMEI_TIMEOUT_GRACE", 60.0, 0.05))
}
fn timeout_unit_secs() -> f64 {
    env_secs("SEIMEI_TIMEOUT_UNIT", 60.0, 0.05)
}
fn batch_wait() -> Duration {
    Duration::from_secs_f64(env_secs("SEIMEI_BATCH", 3.0, 0.0))
}
fn deadline_instant(timeout_at: Option<f64>) -> Option<Instant> {
    timeout_at.map(|at| Instant::now() + Duration::from_secs_f64((at - now()).max(0.0)))
}

/// Loads optional per-project worker rules from `[workers] brief_prefix`, `.seimei/workers.md`, or `WORKERS.md`.
pub fn load_project_worker_rules(
    cwd: &Path,
    fallback_repo: Option<&Path>,
    denied: &[String],
    brief_prefix: Option<&str>,
) -> Option<String> {
    let mut roots: Vec<&Path> = vec![cwd];
    let git_root = cwd.ancestors().find(|p| p.join(".git").exists()).map(Path::to_path_buf);
    if let Some(r) = git_root.as_deref().filter(|r| !roots.contains(r)) {
        roots.push(r);
    }
    if let Some(r) = fallback_repo.filter(|r| !roots.contains(r)) {
        roots.push(r);
    }
    let file_rules =
        roots.into_iter().flat_map(|r| [r.join(".seimei/workers.md"), r.join("WORKERS.md")]).find_map(|c| {
            if !c.is_file() || crate::permissions::path_denied(&c, denied) {
                return None;
            }
            let canon = std::fs::canonicalize(&c).unwrap_or(c);
            if crate::permissions::path_denied(&canon, denied) {
                return None;
            }
            std::fs::read_to_string(&canon).ok().map(|s| s.trim().to_string()).filter(|s| !s.is_empty())
        });
    let mut parts: Vec<String> =
        brief_prefix.map(str::trim).filter(|s| !s.is_empty()).map(String::from).into_iter().collect();
    if let Some(r) = file_rules {
        parts.push(r);
    }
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

#[derive(Deserialize, Default)]
#[serde(default)]
struct RawLock {
    check_command: Option<toml::Value>,
    timeout_secs: Option<i64>,
}

pub fn locks_from(cfg: Option<&toml::Table>) -> BTreeMap<String, LockSpec> {
    let mut out = BTreeMap::new();
    for (name, val) in cfg.into_iter().flatten() {
        let Ok(raw) = val.clone().try_into::<RawLock>() else { continue };
        let check_command = raw.check_command.and_then(|v| {
            crate::config::parse_command_argv(&v)
                .map_err(|e| eprintln!("seimei: [locks.{name}] check_command ignored: {e}"))
                .ok()
        });
        let timeout =
            raw.timeout_secs.filter(|&n| n > 0).map_or(DEFAULT_LOCK_CHECK_TIMEOUT, |n| Duration::from_secs(n as u64));
        out.insert(name.clone(), LockSpec { check_command, timeout });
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

fn default_protocol() -> String {
    "acp".into()
}
fn default_true() -> bool {
    true
}

#[derive(Deserialize)]
#[serde(default)]
struct RawAgent {
    label: Option<String>,
    command: String,
    args: Vec<String>,
    env: BTreeMap<String, String>,
    #[serde(default = "default_protocol")]
    protocol: String,
    model: Option<String>,
    models: Vec<String>,
    efforts: Vec<String>,
    default_effort: Option<String>,
    account_command: Option<String>,
    #[serde(default = "default_true")]
    usage: bool,
    usage_command: Option<toml::Value>,
    usage_timeout_secs: Option<i64>,
    usage_ttl_secs: Option<i64>,
}

impl Default for RawAgent {
    fn default() -> Self {
        Self {
            label: None,
            command: String::new(),
            args: vec![],
            env: BTreeMap::new(),
            protocol: "acp".into(),
            model: None,
            models: vec![],
            efforts: vec![],
            default_effort: None,
            account_command: None,
            usage: true,
            usage_command: None,
            usage_timeout_secs: None,
            usage_ttl_secs: None,
        }
    }
}

pub fn agents_from(cfg: Option<&toml::Table>) -> BTreeMap<String, Agent> {
    let mut out = BTreeMap::new();
    for (name, val) in cfg.into_iter().flatten() {
        let Ok(raw) = val.clone().try_into::<RawAgent>() else { continue };
        if raw.command.is_empty() {
            continue;
        }
        let usage_command = raw.usage_command.and_then(|v| {
            crate::config::parse_command_argv(&v)
                .map_err(|e| eprintln!("seimei: [agents.{name}] usage_command ignored: {e}"))
                .ok()
        });
        out.insert(
            name.clone(),
            Agent {
                label: raw.label.map(|s| s.trim().to_string()).filter(|s| !s.is_empty()),
                command: expand(&raw.command),
                args: raw.args,
                env: raw.env.into_iter().collect(),
                protocol: raw.protocol,
                model: raw.model.filter(|m| !m.is_empty()),
                models: raw.models,
                efforts: raw.efforts,
                default_effort: raw.default_effort.filter(|e| !e.is_empty()),
                account_command: raw.account_command.filter(|c| !c.is_empty()).map(|c| expand(&c)),
                usage: raw.usage,
                usage_command,
                usage_timeout_secs: raw.usage_timeout_secs.filter(|&n| n > 0).map(|n| n as u64),
                usage_ttl_secs: raw.usage_ttl_secs.filter(|&n| n > 0).map(|n| n as u64),
            },
        );
    }
    out
}

pub fn slug(name: &str) -> String {
    static NOT: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[^a-z0-9-]+").unwrap());
    let s = chars(NOT.replace_all(&name.to_lowercase(), "-").trim_matches('-'), 32);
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

fn capitalize(s: &str) -> String {
    let mut it = s.chars();
    it.next().map(|c| c.to_uppercase().chain(it.flat_map(char::to_lowercase)).collect()).unwrap_or_default()
}

pub(super) struct Brief {
    pub project: Value,
    pub context: Value,
    pub effort_now: Value,
}

pub(super) fn brief_of(r: &Record) -> Brief {
    let b = r
        .started
        .then(|| transcript(&r.session_id, &r.cwd))
        .flatten()
        .and_then(|p| brief(&p).ok())
        .unwrap_or_else(|| json!({}));
    let cap = CONTEXTS.iter().find(|c| r.context_cap == c.0).map(|c| c.1);
    let used = b["tokens"].as_f64().unwrap_or(0.0);
    let context = match cap {
        Some(cap) if used > 0.0 => json!((100.0 * used / cap).round()),
        _ => b["context"].clone(),
    };
    let project = if b["project"].is_string() {
        b["project"].clone()
    } else {
        json!(project_of(&format!("{}/x", r.project_dir())))
    };
    Brief { project, context, effort_now: b["effort"].clone() }
}

enum Cmd {
    Send {
        text: String,
        shown: Option<String>,
        files: Vec<Value>,
        extra: Map<String, Value>,
        done: oneshot::Sender<Result<(), String>>,
    },
    Stop {
        done: oneshot::Sender<()>,
    },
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
    Start {
        done: oneshot::Sender<Result<(), String>>,
    },
    Up {
        done: oneshot::Sender<bool>,
    },
    Close {
        done: oneshot::Sender<()>,
    },
    EvictIdle,
    EvictIdleWait {
        done: oneshot::Sender<()>,
    },
    Quiet {
        text: String,
        done: oneshot::Sender<Result<String, String>>,
    },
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
    #[serde(default, skip_serializing_if = "is_false")]
    pub ephemeral: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timeout_mins: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timeout_at: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub role: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub can_message: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_peer_turns: Option<u32>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub peer_turns: BTreeMap<String, u32>,
    #[serde(default, skip_serializing_if = "is_zero_u64")]
    pub compactions: u64,
    pub harness: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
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
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lock: Option<String>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub lock_held: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub after: Vec<String>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub after_handoff: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub blocked_reason: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub queued_task: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub queued_worktree: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub queued_base_ref: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub thread: Option<Thread>,
    #[serde(flatten)]
    pub other: Map<String, Value>,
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

#[derive(Serialize)]
struct WorkerRow<'a> {
    id: &'a str,
    name: &'a str,
    state: &'a str,
    cwd: &'a str,
    model: &'a str,
    harness: &'a str,
    effort: &'a Option<String>,
    context_cap: &'a str,
    subagents: &'a str,
    created: f64,
    updated: f64,
    summary: &'a str,
    question: &'a Option<String>,
    doing: &'a Value,
    card: &'a Option<String>,
    tunes: &'a [Tune],
    effort_next: &'a Option<String>,
    mode: &'a str,
    quiet: bool,
    ephemeral: bool,
    timeout_mins: Option<u32>,
    started: bool,
    archived: bool,
    worktree: &'a Option<Worktree>,
    #[serde(skip_serializing_if = "Option::is_none")]
    can_message: Option<&'a [String]>,
    #[serde(skip_serializing_if = "Option::is_none")]
    max_peer_turns: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    peer_turns: Option<&'a BTreeMap<String, u32>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    lock: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    lock_held: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    after: Option<&'a [String]>,
    #[serde(skip_serializing_if = "Option::is_none")]
    blocked_reason: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    now: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    project: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    context: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    effort_now: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    task: Option<String>,
}

pub struct Worker {
    pub id: String,
    rec: Mutex<Record>,
    pub log: EventLog,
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

fn peer_header(sender_name: &str, sender_id: &str, hop: u32, cap: u32) -> String {
    format!(
        "[peer {sender_name} ({sender_id}), hop {hop}/{cap} - reply with mcp__shikigami__message_peer or end your turn to report to seimei]"
    )
}

impl Worker {
    fn new(rec: Record, log: EventLog, pool: Weak<Pool>) -> Arc<Worker> {
        Arc::new(Worker {
            id: rec.id.clone(),
            rec: Mutex::new(rec),
            log,
            pool,
            tx: Mutex::new(None),
            asked: AtomicU64::new(0),
            cards: Mutex::new(BTreeMap::new()),
            calls: Arc::new(AtomicU64::new(0)),
            send_gen: AtomicU64::new(1),
            handoff_gen: AtomicU64::new(0),
            tools_stale: AtomicBool::new(false),
            worktree_lock: tokio::sync::RwLock::new(()),
            flash_lock: Mutex::new(()),
        })
    }

    fn mark_handed_off(&self, turn_gen: u64) {
        if self.send_gen.load(Ordering::SeqCst) == turn_gen {
            self.handoff_gen.store(turn_gen, Ordering::SeqCst);
        }
    }
    fn is_handed_off(&self) -> bool {
        self.handoff_gen.load(Ordering::SeqCst) == self.send_gen.load(Ordering::SeqCst)
    }
    fn take_handed_off(&self) -> bool {
        self.handoff_gen.swap(0, Ordering::SeqCst) == self.send_gen.load(Ordering::SeqCst)
    }
    fn clear_handed_off(&self) {
        self.handoff_gen.store(0, Ordering::SeqCst);
    }
    fn pool(&self) -> Arc<Pool> {
        self.pool.upgrade().expect("the pool outlives its workers")
    }

    pub fn rec(&self) -> Record {
        self.rec.lock().unwrap().clone()
    }
    pub fn with_rec<R>(&self, f: impl FnOnce(&Record) -> R) -> R {
        f(&self.rec.lock().unwrap())
    }
    pub fn name(&self) -> String {
        self.with_rec(|r| r.name.clone())
    }
    pub fn state(&self) -> String {
        self.with_rec(|r| r.state.clone())
    }
    pub fn is_thread(&self) -> bool {
        self.with_rec(|r| r.thread.is_some())
    }
    fn edit<R>(&self, f: impl FnOnce(&mut Record) -> R) -> R {
        f(&mut self.rec.lock().unwrap())
    }
    pub fn effort_pending(&self) -> bool {
        self.with_rec(|r| r.effort_next.as_ref().is_some_and(|e| !e.is_empty()))
    }

    pub fn agent(&self) -> Option<String> {
        self.with_rec(|r| {
            let id = crate::harness::canonical_id(r.harness.as_deref()?);
            (!crate::harness::is_builtin(id)).then(|| id.to_string())
        })
    }

    pub fn is_agy(&self) -> bool {
        self.agent().is_some_and(|name| self.pool().registry().get(&name).is_some_and(|e| e.is_agy()))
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
        match self.agent() {
            Some(a) => Err(format!("{} runs on the ACP agent {a}, which cannot {what}", self.name())),
            None => Ok(()),
        }
    }

    pub fn mode(&self) -> String {
        self.with_rec(|r| r.mode.clone()).filter(|m| !m.is_empty()).unwrap_or_else(|| self.pool().mode.clone())
    }

    fn set(&self, state: &str, f: impl FnOnce(&mut Record)) {
        let auto_note = self.edit(|r| {
            r.state = state.into();
            r.updated = now();
            f(r);
            match state {
                "asking" => r.question.clone(),
                "done" | "failed" | "stopped" | "interrupted" => {
                    (!r.summary.trim().is_empty()).then(|| r.summary.clone())
                }
                _ => None,
            }
        });
        let pool = self.pool();
        if self.is_thread() {
            pool.changed_threads();
        } else {
            pool.changed_workers();
            pool.board.lock().unwrap().follow_with_note(&self.id, state, auto_note.as_deref());
        }
    }

    fn add(&self, ev: Value) {
        // Add and flash under one lock so clients never observe out-of-order ids.
        let _guard = self.flash_lock.lock().unwrap();
        match self.log.add(ev) {
            Ok(ev) => self.pool().events.flash(json!({"type": "w", "worker": self.id, "ev": &*ev})),
            Err(e) => eprintln!("seimei: worker {} log: {e}", self.name()),
        }
    }

    fn doing(&self, what: Value) {
        self.edit(|r| r.doing = what);
        let pool = self.pool();
        pool.events.flash(if self.is_thread() { pool.thread_listing() } else { pool.listing() });
    }

    fn mode_chosen(&self, mode: &str) {
        self.edit(|r| r.mode = Some(mode.into()));
        self.pool().changed_workers();
    }

    fn waiting_card(&self, seq: u64, text: Option<String>) {
        let Some(card) = open_card(&mut self.cards.lock().unwrap(), seq, text.clone()) else { return };
        self.edit(|r| r.card = card.clone());
        let pool = self.pool();
        pool.changed_workers();
        let state = if card.is_some() { "asking".into() } else { self.state() };
        pool.board.lock().unwrap().follow_with_note(
            &self.id,
            &state,
            card.as_deref().map(|t| format!("permission card: {t}")).as_deref(),
        );
        if let Some(t) = text {
            pool.tell(&self.id, &format!("waits on a permission card: {t}"), false, Some(&format!("perm:{}", self.id)));
        }
    }

    pub fn granted(&self) -> Vec<String> {
        let enabled = self.pool().plugins.names();
        self.with_rec(|r| r.tools.iter().filter(|g| enabled.contains(g)).cloned().collect())
    }

    pub fn prompt(&self) -> String {
        let r = self.rec();
        let pool = self.pool();
        if r.thread.is_some() {
            return thread::prompt(&pool.about);
        }
        let subagents = if r.subagents.is_empty() { &crate::plan::get().quick } else { &r.subagents };
        let (sub_extra, step_a, step_b) = if self.agent().is_some() {
            (String::new(), String::new(), String::new())
        } else {
            (
                format!(" (they run on {subagents})"),
                format!(", {}", harness::TODO_TOOLS[0]),
                format!("{}: ", harness::TODO_TOOLS[1]),
            )
        };
        let subagents_line = format!(
            "Subagents are fine for searches and lookups{sub_extra}: on multi-step tasks, delegate read-only codebase or log scans >=40KB to a research subagent instead of pulling them into your main context. No big parallel fan-outs."
        );
        let steps_line = format!(
            "Start every task with a short step list (3-8 steps{step_a}) and keep it current as you go ({step_b}in_progress when you start a step, completed when it is done; add or delete steps when the plan changes). It shows live as your task's steps on the user's board. Skip it only for a one-step job."
        );
        let mut text = PROMPT
            .replace("{name}", &r.name)
            .replace("{subagents_line}", &subagents_line)
            .replace("{steps_line}", &steps_line)
            .replace("{about}", &pool.about);
        if r.role.as_deref() == Some("gate") {
            text += GATE_ROLE_NOTE;
        }
        if let Some(t) = r.worktree.as_ref().filter(|t| !t.removed) {
            text += &format!(
                "You work in a git worktree of your own, {}, on branch {} of {}: commit your work there, on that branch.\n",
                t.path, t.branch, t.repo
            );
        }
        let notes = pool.plugins.worker_notes();
        if !notes.is_empty() {
            text += &format!("{notes}\n");
        }
        if !r.can_message.is_empty() {
            let peers: Vec<String> = r
                .can_message
                .iter()
                .map(|id| match pool.get(id) {
                    Some(p) => format!("{} ({id}, max {} hops)", p.name(), peer_cap(&r, &p.rec())),
                    None => id.clone(),
                })
                .collect();
            text += &format!(
                "Linked peers (mcp__shikigami__message_peer): {}. Use message_peer to hand off directly without waking seimei; end your turn after handing off. End your turn without calling it to report to seimei.\n",
                peers.join(", ")
            );
        }
        let groups = self.granted();
        if let Some(first) = groups.first() {
            text += &format!(
                "\nYou have seimei's {} tools (mcp__{first}__...), with seimei's rules for them:\n\n{}\n",
                groups.join(", "),
                pool.plugins.prompt(Some(&groups))
            );
        }
        if let Some(rules) = load_project_worker_rules(
            Path::new(&r.cwd),
            r.worktree.as_ref().map(|t| Path::new(t.repo.as_str())),
            &pool.denied(),
            pool.brief_prefix.get().map(String::as_str),
        ) {
            text = format!("[project worker rules]\n{rules}\n\n{text}");
        }
        text
    }

    fn spec(self: &Arc<Self>) -> Result<Spec, String> {
        let r = self.rec();
        let pool = self.pool();
        let thread = self.is_thread();
        let subagents = if r.subagents.is_empty() { crate::plan::get().quick.clone() } else { r.subagents.clone() };
        let cap = CONTEXTS.iter().find(|c| r.context_cap == c.0).map(|c| c.1);
        let extra_env = if self.agent().is_none() {
            harness::worker_env(
                if thread { &crate::plan::get().quick } else { &subagents },
                if thread { None } else { cap },
            )
        } else {
            vec![]
        };
        let handler = Arc::new(SessionCallbacks {
            audit: pool.audit.clone(),
            state: pool.state.clone(),
            calls: self.calls.clone(),
            hooks: Arc::new(Side { w: self.clone() }),
        });
        runtime::build_spec(
            &pool,
            SpecInput {
                role: if thread { Role::Thread } else { Role::Worker },
                label: r.name.clone(),
                cwd: PathBuf::from(&r.cwd),
                harness: r.harness.clone(),
                model: crate::plan::get().model_id(&r.model),
                explicit_model: Some(r.model).filter(|m| !m.is_empty() && !m.starts_with("acp:")),
                effort: r.effort.filter(|e| !e.is_empty()),
                mode: self.mode(),
                prompt: self.prompt(),
                extra_env,
                session: r.session_id,
                fresh: !r.started,
                account: r.account,
                plugin_who: r.name,
                worker_id: Some(self.id.clone()),
                granted_tools: (!thread).then(|| self.granted()),
                handler,
            },
        )
    }

    fn cmd(self: &Arc<Self>, c: Cmd) {
        let mut tx = self.tx.lock().unwrap();
        if tx.as_ref().is_none_or(|t| t.is_closed()) {
            let (t, rx) = mpsc::unbounded_channel();
            tokio::spawn(Session::new(self.clone()).run(rx));
            *tx = Some(t);
        }
        let _ = tx.as_ref().expect("a channel").send(c);
    }

    async fn rpc<T>(self: &Arc<Self>, make: impl FnOnce(oneshot::Sender<T>) -> Cmd) -> Option<T> {
        let (done, rx) = oneshot::channel();
        self.cmd(make(done));
        rx.await.ok()
    }

    async fn rpc_if_up<T>(&self, make: impl FnOnce(oneshot::Sender<T>) -> Cmd) -> Option<T> {
        let tx = self.tx.lock().unwrap().clone().filter(|t| !t.is_closed())?;
        let (done, rx) = oneshot::channel();
        tx.send(make(done)).ok()?;
        rx.await.ok()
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
        let wt = self.worktree_lock.read().await;
        self.send_locked(text, shown, files, extra, &wt).await
    }

    async fn send_locked(
        self: &Arc<Self>,
        text: &str,
        shown: Option<&str>,
        files: Vec<Value>,
        extra: Map<String, Value>,
        _wt: &tokio::sync::RwLockReadGuard<'_, ()>,
    ) -> Result<(), String> {
        if self.state() == "released" {
            return Err(format!(
                "{} is now your own session. Message it there, or tap Hand off to return it.",
                self.name()
            ));
        }
        if self.open_on_server().await {
            return Err(format!("{} is open on the server; message it there, or close that window first", self.name()));
        }
        self.log.set_cache(crate::events::CACHE);
        self.rpc(|done| Cmd::Send { text: text.into(), shown: shown.map(String::from), files, extra, done })
            .await
            .unwrap_or_else(|| Err("its session ended".into()))
    }

    pub async fn stop(self: &Arc<Self>) {
        if matches!(self.state().as_str(), "queued" | "blocked") {
            self.set("stopped", |r| {
                r.lock_held = false;
                (r.queued_task, r.queued_worktree, r.queued_base_ref) = (None, None, None);
                r.summary = "Stopped while queued".into();
            });
            self.pool().report(self, "stopped", "");
            return;
        }
        let _ = self.rpc(|done| Cmd::Stop { done }).await;
    }

    pub async fn start(self: &Arc<Self>) -> Result<bool, String> {
        self.rpc(|done| Cmd::Start { done }).await.unwrap_or_else(|| Err("its session ended".into()))?;
        tokio::time::sleep(START_SETTLE).await;
        Ok(self.rpc(|done| Cmd::Up { done }).await.unwrap_or(false))
    }

    pub async fn let_go(self: &Arc<Self>) {
        self.close().await;
        *self.tx.lock().unwrap() = None;
    }
    async fn close(&self) {
        let _ = self.rpc_if_up(|done| Cmd::Close { done }).await;
    }
    async fn evict_idle(&self) {
        let _ = self.rpc_if_up(|done| Cmd::EvictIdleWait { done }).await;
    }

    pub fn on_server(&self) -> bool {
        if self.state() != "laptop" {
            return false;
        }
        let (win, sid) = self.with_rec(|r| (r.server_window.clone(), r.session_id.clone()));
        if let Some(d) = self.pool().plugins.windows()
            && d.window_open(&win) == Some(true)
        {
            return true;
        }
        if self.agent().is_some() {
            sessions::open_outside(&sid)
        } else {
            sessions::live(&Own::new()).iter().any(|s| s.is(&sid))
        }
    }

    async fn open_on_server(self: &Arc<Self>) -> bool {
        let w = self.clone();
        tokio::task::spawn_blocking(move || w.on_server()).await.unwrap_or(false)
    }

    pub async fn hand_over(self: &Arc<Self>) -> Result<Option<Value>, String> {
        if self.state() == "released" {
            return Err("it is your session already".into());
        }
        if self.open_on_server().await {
            return Err("it is already open on the server".into());
        }
        let win = self.to_server(&format!("shikigami {}", self.name()), &[], None).await?;
        let window = win.as_ref().map_or(Value::Null, |w| w["id"].clone());
        self.set("laptop", |r| {
            r.summary = "Open on the server.".into();
            r.server_window = window;
        });
        Ok(win)
    }

    pub async fn release(self: &Arc<Self>) -> Result<Option<Value>, String> {
        if self.state() == "released" {
            return Err("it is your session already".into());
        }
        let win = if self.open_on_server().await {
            None
        } else {
            let name = self.name();
            let extra: Vec<&str> = if self.agent().is_none() { vec!["--name", &name] } else { vec![] };
            self.to_server(&name, &extra, Some(&name)).await?
        };
        let (sid, cwd, old_win) = self.with_rec(|r| (r.session_id.clone(), r.cwd.clone(), r.server_window.clone()));
        let path = transcript(&sid, &cwd);
        let offset = path.as_deref().and_then(|p| std::fs::metadata(p).ok()).map_or(0, |m| m.len());
        let window = win.as_ref().map_or(old_win, |w| w["id"].clone());
        self.set("released", |r| {
            r.summary = "You took it over.".into();
            r.question = None;
            r.server_window = window;
            r.released = Some(Released { at: now(), path: path.as_ref().map(|p| p.display().to_string()), offset });
        });
        self.add(json!({"type": "system", "text": "You took it over."}));
        let pool = self.pool();
        pool.plugins.forget(&self.name(), Some(&self.id));
        let mut board = pool.board.lock().unwrap();
        if let Some(tid) = board.current(&self.id).map(|t| t.id.clone()) {
            let _ = board.update(&tid, &Fields { owner: Some("you".into()), ..Fields::default() });
        }
        Ok(win)
    }

    async fn to_server(
        self: &Arc<Self>,
        title: &str,
        extra: &[&str],
        rename: Option<&str>,
    ) -> Result<Option<Value>, String> {
        self.pool().resume_argv(self)?;
        if !self.with_rec(|r| r.started) {
            return Err("it has no session yet".into());
        }
        if ACTIVE.contains(&self.state().as_str()) {
            self.stop().await;
            for tries in 0..=150 {
                if !ACTIVE.contains(&self.state().as_str()) {
                    break;
                }
                if tries == 150 {
                    return Err("it did not stop in 30 s".into());
                }
                tokio::time::sleep(Duration::from_millis(200)).await;
            }
        }
        self.close().await;
        if let Some(name) = rename.filter(|_| self.agent().is_none()) {
            let (sid, cwd) = self.with_rec(|r| (r.session_id.clone(), r.cwd.clone()));
            if let Some(path) = transcript(&sid, &cwd) {
                retitle(&path, &sid, name).map_err(|e| format!("could not rename its session: {e}"))?;
            }
        }
        self.pool().open_terminal(self, title, extra).await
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
        if effort.is_some() || model.is_some() {
            if let Some(agent_name) = self.agent() {
                let models = self.pool().agent(&agent_name).map(|a| a.models).unwrap_or_default();
                if models.is_empty() || effort.is_some() {
                    self.default_harness_only("change its effort or model")?;
                }
                if let Some(m) = model
                    && !models.iter().any(|x| x == m)
                {
                    return Err(format!("model is one of {}", models.join(", ")));
                }
            } else {
                if effort.is_some_and(|e| !EFFORTS.contains(&e)) {
                    return Err(format!("effort is one of {}", EFFORTS.join(", ")));
                }
                if model.is_some_and(|m| !MODELS.contains(&m)) {
                    return Err(format!("model is one of {}", MODELS.join(", ")));
                }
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
        if !crate::permissions::MODES.contains(&mode) {
            return Err(format!("mode is one of {}", crate::permissions::MODES.join(", ")));
        }
        self.rpc(|done| Cmd::SetMode { mode: mode.into(), done })
            .await
            .unwrap_or_else(|| Err("its session ended".into()))
    }

    fn nudge(&self, inp: &Value) -> Value {
        if self.with_rec(|r| r.ephemeral) {
            return json!({});
        }
        let task = self.pool().board.lock().unwrap().current(&self.id).map(|t| (t.id.clone(), t.steps.is_empty()));
        let Some((tid, no_steps)) = task else { return json!({}) };
        let tool = inp["tool_name"].as_str().unwrap_or("");
        if inp.get("agent_id").is_some_and(|a| !a.is_null()) || !no_steps || harness::TODO_TOOLS.contains(&tool) {
            return json!({});
        }
        let calls = self.edit(|r| {
            if r.nudge.task != tid {
                r.nudge = Nudge { task: tid, calls: 0 };
            }
            r.nudge.calls += 1;
            r.nudge.calls
        });
        if calls != NUDGE_AFTER {
            return json!({});
        }
        let suffix = if self.agent().is_some() {
            " (3-8 steps) and keep it current".to_string()
        } else {
            format!(" (3-8 steps, {}) and keep it current with {}", harness::TODO_TOOLS[0], harness::TODO_TOOLS[1])
        };
        harness::after_tool_context(&format!(
            "seimei: you have made about {NUDGE_AFTER} tool calls on this task without a step list. Write one now{suffix}: it shows live on the user's board."
        ))
    }

    async fn call_async(self: &Arc<Self>, name: &str, a: &Value) -> Value {
        if name == "message_peer" {
            return self.message_peer(a).await;
        }
        let (w, name, a) = (self.clone(), name.to_string(), a.clone());
        tokio::task::spawn_blocking(move || w.call(&name, &a))
            .await
            .unwrap_or_else(|e| crate::tools::text(&format!("The tool failed: {e}"), true))
    }

    fn check_peer_link(&self, pool: &Pool, target: &Worker) -> Result<(Record, Record), String> {
        let (a_rec, b_rec) = (self.rec(), target.rec());
        if pool.archive.worker(&b_rec) {
            return Err(format!("{} is archived and cannot receive peer messages.", b_rec.name));
        }
        if b_rec.state == "released" {
            return Err(format!("{} is released to the user and cannot receive peer messages.", b_rec.name));
        }
        if !(a_rec.can_message.contains(&target.id) && b_rec.can_message.contains(&self.id)) {
            return Err(format!("not allowed to message {} (link is not symmetric).", b_rec.name));
        }
        Ok((a_rec, b_rec))
    }

    fn find_peer(&self, key: &str) -> Result<Arc<Worker>, String> {
        let key = key.trim();
        if key.is_empty() {
            return Err("message_peer needs a peer worker id or name.".into());
        }
        let pool = self.pool();
        let allowed = self.with_rec(|r| r.can_message.clone());
        if allowed.is_empty() {
            return Err(format!("not allowed to message {key} (no linked peers in can_message allowlist)."));
        }
        let candidates: Vec<Arc<Worker>> = allowed.iter().filter_map(|id| pool.get(id)).collect();
        let target = candidates.iter().find(|w| w.id == key).cloned().or_else(|| {
            candidates
                .into_iter()
                .filter(|w| w.name() == key)
                .max_by(|a, b| a.with_rec(|r| r.created).total_cmp(&b.with_rec(|r| r.created)))
        });
        let Some(target) = target else {
            return match pool.find(key) {
                Some(w) if w.id == self.id => Err("cannot message yourself with message_peer.".into()),
                Some(_) => Err(format!("not allowed to message {key} (not in can_message allowlist).")),
                None => Err(format!("no linked peer shikigami \"{key}\".")),
            };
        };
        if target.id == self.id {
            return Err("cannot message yourself with message_peer.".into());
        }
        if target.is_thread() {
            return Err("side threads cannot receive peer messages.".into());
        }
        self.check_peer_link(&pool, &target)?;
        Ok(target)
    }

    async fn message_peer(self: &Arc<Self>, a: &Value) -> Value {
        let text = crate::tools::text;
        if self.is_thread() {
            return text("side threads cannot send peer messages.", true);
        }
        let target_key = {
            let w = as_text(&a["worker"]).trim().to_string();
            if w.is_empty() { as_text(&a["target"]).trim().into() } else { w }
        };
        let msg_text = as_text(&a["text"]).trim().to_string();
        if msg_text.is_empty() {
            return text("message_peer needs non-empty text.", true);
        }
        let rotate = a["rotate"].as_bool().unwrap_or(false);
        let target = match self.find_peer(&target_key) {
            Ok(t) => t,
            Err(e) => return text(&e, true),
        };
        let (pool, sender_name, target_name_before, target_id_before) =
            (self.pool(), self.name(), target.name(), target.id.clone());
        let turn_gen = self.send_gen.load(Ordering::SeqCst);
        let delivered = if rotate {
            match pool.rotate_from_peer(&target, self, &msg_text).await {
                Ok((fresh, hop, cap)) => Ok((fresh.name(), fresh.id.clone(), hop, cap)),
                Err(PeerRotateErr::Escalated(msg)) => return text(&msg, true),
                Err(PeerRotateErr::Failed(e)) => Err(e),
            }
        } else {
            let target_wt = target.worktree_lock.read().await;
            let (hop, cap) = match self.reserve_peer_hop(&pool, &target) {
                Ok(v) => v,
                Err(msg) => return text(&msg, true),
            };
            let body = format!("{}\n\n{msg_text}", peer_header(&sender_name, &self.id, hop, cap));
            let asked = target.state() == "asking";
            let shown = format!("[from peer {sender_name} ({}), hop {hop}/{cap}]\n{msg_text}", self.id);
            let extra = Map::from_iter([
                ("from_worker".into(), json!(self.id)),
                ("from_name".into(), json!(sender_name)),
                ("peer_hop".into(), json!(hop)),
                ("peer_cap".into(), json!(cap)),
            ]);
            let res = target.send_locked(&body, Some(&shown), vec![], extra, &target_wt).await.map(|()| {
                if asked {
                    pool.emit_card(&target, "settled", "", &[("by", json!(sender_name))]);
                }
                (target.name(), target.id.clone(), hop, cap)
            });
            drop(target_wt);
            if res.is_err() {
                {
                    let _g = pool.peer_lock.lock().unwrap();
                    self.edit(|r| dec_peer_turn(&mut r.peer_turns, &target_id_before));
                }
                pool.changed_workers();
            }
            res
        };
        match delivered {
            Ok((target_name, target_id, hop, cap)) => {
                self.mark_handed_off(turn_gen);
                let suffix = if rotate { " (rotated)" } else { "" };
                let ev = json!({"type": "peer_message", "from_worker": self.id, "from_name": sender_name, "to_worker": target_id, "to_name": target_name, "hop": hop, "cap": cap, "rotated": rotate, "text": chars(&msg_text, 4000)});
                self.add(ev.clone());
                let _ = pool.events.add(ev);
                pool.tell(
                    &self.id,
                    &format!("sent peer message to {target_name} ({target_id}), hop {hop}/{cap}{suffix}"),
                    false,
                    Some(&format!("peer:{}:{}", self.id, target_id)),
                );
                pool.changed_workers();
                text(
                    &format!(
                        "Sent to peer {target_name} ({target_id}), hop {hop}/{cap}{suffix}. End your turn now without extra report text if waiting for their reply."
                    ),
                    false,
                )
            }
            Err(e) => text(&format!("Could not message peer {target_name_before}: {e}"), true),
        }
    }

    fn reserve_peer_hop(&self, pool: &Pool, target: &Worker) -> Result<(u32, u32), String> {
        let (sender_name, target_name, target_id) = (self.name(), target.name(), target.id.clone());
        let _guard = pool.peer_lock.lock().unwrap();
        let (a_rec, b_rec) = self.check_peer_link(pool, target)?;
        let cap = peer_cap(&a_rec, &b_rec);
        let used = a_rec
            .peer_turns
            .get(&target_id)
            .copied()
            .unwrap_or(0)
            .saturating_add(b_rec.peer_turns.get(&self.id).copied().unwrap_or(0));
        if used >= cap {
            let notice = format!(
                "hit max_peer_turns ({used}/{cap}) messaging {target_name} ({target_id}) - escalating to seimei"
            );
            self.add(json!({"type": "system", "level": "warn", "text": notice}));
            let _ =
                pool.events.add(json!({"type": "system", "level": "warn", "text": format!("{sender_name} {notice}")}));
            pool.notify(
                &format!("shikigami {sender_name} ({}) {notice}", self.id),
                true,
                Some(&format!("peer_cap:{}:{}", self.id, target_id)),
            );
            return Err(format!(
                "Peer turn limit reached ({used}/{cap} with {target_name}); escalated to seimei. End your turn now."
            ));
        }
        self.edit(|r| {
            let c = r.peer_turns.entry(target_id).or_insert(0);
            *c = c.saturating_add(1);
        });
        Ok((used + 1, cap))
    }

    fn call(&self, name: &str, a: &Value) -> Value {
        let text = crate::tools::text;
        match name {
            "show_image" | "send_file" | "show_artifact" => {
                let pool = self.pool();
                let (r, note) = pool.share_impl(name, a, json!({"from": self.name(), "worker": self.id, "lane": "c"}));
                if let Some(n) = note {
                    pool.tell(&self.id, &n, false, None);
                }
                r
            }
            "ask" => {
                let q = as_text(&a["question"]).trim().to_string();
                self.set("asking", |r| r.question = Some(q.clone()));
                self.pool().report(self, "asking", &q);
                text("Asked. The answer arrives as your next message; end your turn now.", false)
            }
            "after_reboot" => {
                let Some(watches) = self.pool().watches.get().cloned() else {
                    return text("seimei cannot keep notes now", true);
                };
                match watches.add(crate::watches::NewRule {
                    trigger: "after_reboot".into(),
                    note: as_text(&a["note"]).trim().into(),
                    by: format!("shikigami {}", self.name()),
                    level: "normal".into(),
                    ..Default::default()
                }) {
                    Ok(r) => text(
                        &format!(
                            "Noted: seimei hears it at its first start after a reboot, if one comes within {}.",
                            crate::watches::mins(r["expires"].as_f64().unwrap_or(0.0) - now())
                        ),
                        false,
                    ),
                    Err(e) => text(&e, true),
                }
            }
            "board" => {
                let (name, state) = (self.name(), self.state());
                let id = (!a["id"].is_null()).then(|| as_text(&a["id"]));
                let pool = self.pool();
                let mut board = pool.board.lock().unwrap();
                let got = match (a["action"].as_str(), id) {
                    (Some("start" | "ship"), None) => Err("id".to_string()),
                    (Some("start"), Some(id)) => board.start(&self.id, &name, &state, &id).map_err(|e| e.to_string()),
                    (Some("ship"), Some(id)) => board.ship(&self.id, &name, &id).map_err(|e| e.to_string()),
                    _ => Err("action is start or ship".into()),
                };
                match got {
                    Ok(t) => text(&format!("{} {}: {}.", t.id, t.title, t.state), false),
                    Err(e) => text(&e, true),
                }
            }
            _ => text(&format!("Tool '{name}' not found"), true),
        }
    }
}

struct Session {
    w: Arc<Worker>,
    pool: Arc<Pool>,
    session: Option<Box<dyn Harness>>,
    turn: bool,
    turn_counted: bool,
    chunk: String,
    chunk_until: Option<Instant>,
    streamed: bool,
    message: String,
    stopping: bool,
    stop_due: Option<Instant>,
    last_text: String,
    turn_text: bool,
    tasks: HashMap<String, String>,
    shells: HashSet<String>,
    shell_wait: bool,
    steps: HashMap<String, String>,
    grace: Option<Instant>,
    idle: Option<Instant>,
    timeout_due: Option<Instant>,
    timeout_nudged: bool,
    timed_out: bool,
    aside: Option<oneshot::Sender<Result<String, String>>>,
    polling: PollingDetector,
    compact: CompactGuard,
    deferred_sends: VecDeque<DeferredSend>,
    contract_due: bool,
}

struct DeferredSend {
    text: String,
    shown: Option<String>,
    files: Vec<Value>,
    extra: Map<String, Value>,
    done: oneshot::Sender<Result<(), String>>,
}

#[derive(Default)]
struct WarmPool {
    order: VecDeque<String>,
}

impl WarmPool {
    fn touch(&mut self, id: &str, cap: usize) -> Vec<String> {
        self.order.retain(|x| x != id);
        self.order.push_back(id.into());
        let mut evicted = vec![];
        while self.order.len() > cap {
            if let Some(old) = self.order.pop_front() {
                evicted.push(old);
            }
        }
        evicted
    }
    fn remove(&mut self, id: &str) {
        self.order.retain(|x| x != id);
    }
}

#[derive(Default)]
struct PollingDetector {
    in_flight: usize,
    saw_tool: bool,
    batch_poll_only: bool,
    consecutive_poll_batches: u32,
    steered: bool,
}

impl PollingDetector {
    fn on_tool(&mut self, name: &str) {
        let poll = matches!(name, "manage_task" | "schedule" | "TaskOutput")
            || name.ends_with("__manage_task")
            || name.ends_with("__schedule");
        if poll {
            if self.in_flight == 0 {
                self.batch_poll_only = true;
            }
        } else {
            (self.batch_poll_only, self.consecutive_poll_batches, self.steered) = (false, 0, false);
        }
        (self.in_flight, self.saw_tool) = (self.in_flight + 1, true);
    }
    fn on_result(&mut self) -> Option<&'static str> {
        self.in_flight = self.in_flight.saturating_sub(1);
        (self.in_flight == 0 && self.saw_tool).then(|| self.settle_batch()).flatten()
    }
    fn on_turn_end(&mut self) {
        self.in_flight = 0;
        if self.saw_tool {
            let _ = self.settle_batch();
        }
    }
    fn settle_batch(&mut self) -> Option<&'static str> {
        self.saw_tool = false;
        if self.batch_poll_only {
            self.consecutive_poll_batches += 1;
            if self.consecutive_poll_batches >= 2 && !self.steered {
                self.steered = true;
                return Some(POLL_STEER);
            }
        } else {
            self.consecutive_poll_batches = 0;
        }
        None
    }
}

fn agy_worker_cap(context_cap: &str) -> i64 {
    match CONTEXTS.iter().find(|c| c.0 == context_cap).map(|c| c.1 as i64) {
        Some(n) if n > 0 && n < AGY_WORKER_CONTEXT_CAP => n,
        _ => AGY_WORKER_CONTEXT_CAP,
    }
}

#[cfg(test)]
fn should_worker_cap_compact(used: i64, cap: i64, just_compacted: bool, last_compact_ctx: Option<i64>) -> bool {
    CompactGuard { compacting: false, just_compacted, last_ctx: last_compact_ctx }.should_cap(used, Some(cap))
}

fn rotated_name(name: &str) -> String {
    let (base, next) = match name.rsplit_once("-r") {
        Some((b, n)) if !b.is_empty() && n.chars().all(|c| c.is_ascii_digit()) => {
            (b, n.parse::<u32>().unwrap_or(1).saturating_add(1))
        }
        _ => (name, 2),
    };
    let suffix = format!("-r{next}");
    let head: String = base.chars().take(32usize.saturating_sub(suffix.len())).collect();
    slug(&format!("{}{suffix}", head.trim_end_matches('-')))
}

pub fn write_long_report(workers_dir: &Path, id: &str, text: &str) -> Option<PathBuf> {
    let path = workers_dir.join(format!("{id}.report.md"));
    if text.trim().chars().count() <= END_WAKEUP_CHARS {
        let _ = std::fs::remove_file(&path);
        return None;
    }
    if let Err(e) = std::fs::create_dir_all(workers_dir) {
        eprintln!("seimei: creating {}: {e}", workers_dir.display());
        return None;
    }
    match crate::util::write_file(&path, text.as_bytes()) {
        Ok(()) => Some(path),
        Err(e) => {
            eprintln!("seimei: writing {}: {e}", path.display());
            None
        }
    }
}

fn format_end_wakeup(verb: &str, text: &str, log_path: &Path, report_path: Option<&Path>) -> String {
    let mut out = format!("{verb}: {}", chars(text.trim(), END_WAKEUP_CHARS));
    let (files, overflow) = crate::tools::edited_files_from_log(log_path, END_WAKEUP_FILES);
    if !files.is_empty() {
        let more = if overflow > 0 { format!(" (+{overflow} more)") } else { String::new() };
        out.push_str(&format!("\nedited files: {}{more}", files.join(", ")));
    }
    if let Some(rp) = report_path {
        out.push_str(&format!("\nfull report: {}", rp.display()));
    }
    out
}

impl Session {
    fn new(w: Arc<Worker>) -> Session {
        let timeout_due = deadline_instant(w.with_rec(|r| r.timeout_at));
        Session {
            pool: w.pool(),
            w,
            session: None,
            turn: false,
            turn_counted: false,
            chunk: String::new(),
            chunk_until: None,
            streamed: false,
            message: String::new(),
            stopping: false,
            stop_due: None,
            last_text: String::new(),
            turn_text: false,
            tasks: HashMap::new(),
            shells: HashSet::new(),
            shell_wait: false,
            steps: HashMap::new(),
            grace: None,
            idle: None,
            timeout_due,
            timeout_nudged: false,
            timed_out: false,
            aside: None,
            polling: PollingDetector::default(),
            compact: CompactGuard::default(),
            deferred_sends: VecDeque::new(),
            contract_due: false,
        }
    }

    async fn run(mut self, mut rx: mpsc::UnboundedReceiver<Cmd>) {
        loop {
            let (grace, idle, chunk, stop_due, timeout_due) =
                (self.grace, self.idle, self.chunk_until, self.stop_due, self.timeout_due);
            tokio::select! {
                cmd = rx.recv() => match cmd { Some(c) => self.command(c).await, None => return },
                ev = runtime::next_ev(self.session.as_mut()) => match ev { Some(ev) => self.handle(ev).await, None => self.ended().await },
                _ = sleep_until(grace.unwrap_or_else(far)), if grace.is_some() => self.settle(),
                _ = sleep_until(chunk.unwrap_or_else(far)), if chunk.is_some() => self.flush_chunk(),
                _ = sleep_until(stop_due.unwrap_or_else(far)), if stop_due.is_some() => self.stop_timed_out().await,
                _ = sleep_until(timeout_due.unwrap_or_else(far)), if timeout_due.is_some() => self.on_timeout().await,
                _ = sleep_until(idle.unwrap_or_else(far)), if idle.is_some() => {
                    self.idle = None;
                    if !ACTIVE.contains(&self.w.state().as_str()) && self.shells.is_empty() { self.close().await; }
                }
            }
        }
    }

    async fn on_timeout(&mut self) {
        self.timeout_due = None;
        if self.w.is_thread() || !stoppable(&self.w.state()) {
            return;
        }
        if !self.timeout_nudged {
            self.timeout_nudged = true;
            self.timeout_due = Some(Instant::now() + timeout_grace());
            self.w.add(json!({"type": "system", "text": "Time budget reached; nudging to wrap up."}));
            if let Some(h) = self.session.as_mut()
                && let Err(e) = h.send(TIMEOUT_NUDGE, &[])
            {
                eprintln!("seimei: timeout nudge for {}: {e}", self.w.name());
            }
            return;
        }
        self.timed_out = true;
        self.w.add(json!({"type": "system", "text": "Time budget exceeded after wrap-up grace; stopping."}));
        self.stop().await;
    }

    async fn close(&mut self) {
        self.pool.warm_remove(&self.w.id);
        if let Some(mut h) = self.session.take() {
            h.close().await;
        }
        self.pool.plugins.disconnect(&self.w.name(), Some(&self.w.id));
        (self.turn, self.turn_counted, self.stopping, self.stop_due, self.chunk_until, self.streamed) =
            (false, false, false, None, None, false);
        (self.shell_wait, self.timeout_due, self.timeout_nudged, self.timed_out, self.compact.compacting) =
            (false, None, false, false, false);
        self.chunk.clear();
        self.shells.clear();
        while let Some(d) = self.deferred_sends.pop_front() {
            let _ = d.done.send(Err("its session ended".into()));
        }
    }

    fn note_dropped(&self, n: usize) -> String {
        match runtime::dropped_notice(n) {
            Some(msg) => {
                self.w.add(json!({"type": "system", "text": msg}));
                format!(" {msg}")
            }
            None => String::new(),
        }
    }

    async fn ended(&mut self) {
        let stopping = self.stopping;
        let dropped = self.session.as_mut().map_or(0, |h| h.clear_queued());
        self.close().await;
        if let Some(done) = self.aside.take() {
            let _ = done.send(Err("its process exited".into()));
        }
        self.note_dropped(dropped);
        if !stoppable(&self.w.state()) {
            return;
        }
        if stopping {
            self.stopped();
        } else if self.w.is_thread() {
            self.w.add(json!({"type": "system", "level": "error", "text": "Its process exited mid-turn"}));
            self.w.set("idle", |_| {});
        } else {
            self.w.set("failed", |r| r.summary = "The session's process exited.".into());
            self.pool.report(&self.w, "failed", "The session's process exited mid-turn (crashed or killed).");
        }
    }

    async fn stop_timed_out(&mut self) {
        self.stop_due = None;
        if !self.stopping {
            return;
        }
        self.tasks.clear();
        (self.grace, self.shell_wait) = (None, false);
        let dropped = self.session.as_mut().map_or(0, |h| h.clear_queued());
        self.note_dropped(dropped);
        self.close().await;
        if stoppable(&self.w.state()) {
            self.stopped();
        }
    }

    async fn command(&mut self, c: Cmd) {
        match c {
            Cmd::Send { text, shown, files, extra, done } if self.compact.compacting => {
                self.deferred_sends.push_back(DeferredSend { text, shown, files, extra, done });
            }
            Cmd::Send { text, shown, files, extra, done } => {
                let _ = done.send(self.send(&text, shown, files, extra).await);
            }
            Cmd::Quiet { text, done } => self.quiet_turn(&text, done).await,
            Cmd::Stop { done } => {
                self.stop().await;
                let _ = done.send(());
            }
            Cmd::Tune { effort, model, quiet, by, done } => {
                let _ = done.send(self.tune(effort, model, quiet, &by).await);
            }
            Cmd::SetMode { mode, done } => {
                let _ = done.send(self.set_mode(&mode).await);
            }
            Cmd::Start { done } => {
                let _ = done.send(self.connect().await);
            }
            Cmd::Up { done } => {
                let _ = done.send(self.session.is_some());
            }
            Cmd::Close { done } => {
                (self.idle, self.grace) = (None, None);
                self.tasks.clear();
                self.steps.clear();
                self.close().await;
                let _ = done.send(());
            }
            Cmd::EvictIdle => self.evict_idle_if_unused().await,
            Cmd::EvictIdleWait { done } => {
                self.evict_idle_if_unused().await;
                let _ = done.send(());
            }
        }
    }

    async fn evict_idle_if_unused(&mut self) {
        if !self.turn && !ACTIVE.contains(&self.w.state().as_str()) && self.shells.is_empty() {
            self.idle = None;
            self.close().await;
        }
    }

    pub(super) async fn write_prompt(&mut self, text: &str) -> Result<(), String> {
        let was_connected = self.session.is_some();
        self.connect().await?;
        match self.session.as_mut().expect("a session").send(text, &[]) {
            Ok(()) => Ok(()),
            Err(_) if was_connected => {
                self.close().await;
                self.connect().await?;
                self.session.as_mut().expect("a session").send(text, &[])
            }
            Err(e) => Err(e),
        }
    }

    async fn send(
        &mut self,
        text: &str,
        shown: Option<String>,
        files: Vec<Value>,
        extra: Map<String, Value>,
    ) -> Result<(), String> {
        self.idle = None;
        self.pool.warm_remove(&self.w.id);
        self.compact.just_compacted = false;
        self.w.log.set_cache(64);
        let mut ev = json!({"type": "user", "text": shown.unwrap_or_else(|| text.into())});
        if !files.is_empty() {
            ev["files"] = json!(files);
        }
        for (k, v) in extra {
            ev[k] = v;
        }
        let body = if std::mem::take(&mut self.contract_due) && !self.w.is_thread() {
            format!("{COMPACT_CONTRACT}\n\n{text}")
        } else {
            text.into()
        };
        let styled = crate::style::with(&body, &crate::style::text(self.pool.state()));
        let was_turn = self.turn;
        if !was_turn && self.shells.is_empty() && self.w.tools_stale.load(Ordering::SeqCst) {
            self.close().await;
        }
        self.write_prompt(&styled).await?;
        self.w.send_gen.fetch_add(1, Ordering::SeqCst);
        self.w.clear_handed_off();
        (self.stopping, self.stop_due, self.grace) = (false, None, None);
        if !was_turn {
            self.last_text.clear();
            self.message.clear();
            if self.timeout_due.is_none() {
                self.timeout_due = deadline_instant(self.w.with_rec(|r| r.timeout_at));
                (self.timeout_nudged, self.timed_out) = (false, false);
            }
        }
        self.w.add(ev);
        self.w.set("running", |r| r.question = None);
        self.turn = true;
        Ok(())
    }

    async fn connect(&mut self) -> Result<(), String> {
        if self.session.is_some() {
            return Ok(());
        }
        let started = self.w.with_rec(|r| r.started);
        let h = crate::harness::connect(self.w.spec()?).await?;
        self.w.tools_stale.store(false, Ordering::SeqCst);
        let (name, account_before, harness_opt) =
            self.w.with_rec(|r| (r.name.clone(), r.account.clone(), r.harness.clone()));
        if let Some(account) = h.account()
            && account_before.as_deref() != Some(account.as_str())
        {
            self.w.edit(|r| r.account = Some(account));
            self.pool.changed_workers();
        }
        if !self.w.is_thread() {
            self.pool.plugins.root(&name, Some(&self.w.id), h.pid());
        }
        let sid = h.session_id();
        if !started {
            if self.w.edit(|r| {
                let ch = r.session_id != sid;
                r.session_id = sid.clone();
                r.started = true;
                ch
            }) {
                if self.w.is_thread() {
                    self.pool.changed_threads();
                } else {
                    self.pool.changed_workers();
                }
            }
        } else {
            runtime::on_session_resume(self.pool.usage.clone(), self.pool.harness_key(harness_opt.as_deref()), sid)
                .await;
        }
        self.session = Some(h);
        Ok(())
    }

    async fn stop(&mut self) {
        if !stoppable(&self.w.state()) {
            return;
        }
        let dropped = self.session.as_mut().map_or(0, |h| h.clear_queued());
        self.note_dropped(dropped);
        let Some(h) = self.session.as_mut() else {
            self.stopped();
            self.go_idle();
            return;
        };
        if !self.turn {
            if (!self.tasks.is_empty() || self.shell_wait)
                && let Err(e) = h.interrupt().await
            {
                eprintln!("seimei: interrupting {}: {e}", self.w.name());
            }
            self.tasks.clear();
            (self.grace, self.shell_wait) = (None, false);
            self.stopped();
            self.go_idle();
            return;
        }
        self.stopping = true;
        if let Err(e) = h.interrupt().await {
            eprintln!("seimei: interrupting {}: {e}", self.w.name());
            self.stopped();
            self.go_idle();
            return;
        }
        self.stop_due = Some(Instant::now() + STOP_TIMEOUT);
    }

    async fn tune(
        &mut self,
        effort: Option<String>,
        model: Option<String>,
        quiet: Option<bool>,
        by: &str,
    ) -> Result<Vec<String>, String> {
        let r = self.w.rec();
        let mut changed = vec![];
        if let Some(m) = model.filter(|m| r.model != *m) {
            if let Some(h) = self.session.as_mut() {
                h.set_model(&m).await?;
            }
            changed.push(format!("model {} → {m}", r.model));
            self.w.edit(|r| r.model = m);
        }
        let now_effort = [&r.effort_next, &r.effort].into_iter().find_map(|v| v.as_deref().filter(|s| !s.is_empty()));
        if let Some(e) = effort.filter(|e| now_effort != Some(e.as_str())) {
            changed.push(format!("effort {} → {e}", now_effort.unwrap_or("default")));
            let running = self.session.is_some();
            self.w.edit(|r| if running { r.effort_next = Some(e) } else { r.effort = Some(e) });
        }
        if let Some(q) = quiet.filter(|q| r.quiet != *q) {
            changed.push(if q { "wakeups muted".into() } else { "wakeups unmuted".into() });
            self.w.edit(|r| r.quiet = q);
        }
        if !changed.is_empty() {
            let what = changed.join(", ");
            self.w.add(json!({"type": "system", "text": format!("{}, by {}", capitalize(&what), if by == "the user" { "you" } else { by })}));
            self.w.edit(|r| r.tunes.push(Tune { t: now(), by: by.into(), what }));
            self.pool.changed_workers();
            if self.w.effort_pending() && self.w.state() != "running" {
                self.apply_effort();
            }
        }
        Ok(changed)
    }

    fn apply_effort(&mut self) {
        let Some(effort) = self.w.edit(|r| r.effort_next.take()).filter(|e| !e.is_empty()) else { return };
        if let Some(h) = self.session.as_mut()
            && let Err(e) = h.set_effort(&effort)
        {
            eprintln!("seimei: /effort for {}: {e}", self.w.name());
        }
        self.w.edit(|r| r.effort = Some(effort));
        self.pool.changed_workers();
    }

    async fn set_mode(&mut self, mode: &str) -> Result<(), String> {
        let old = self.w.mode();
        if let Some(h) = self.session.as_mut() {
            h.set_mode(mode).await?;
        }
        if mode != old {
            let (a, b) = (crate::permissions::label(&old), crate::permissions::label(mode));
            self.w.edit(|r| {
                r.tunes.push(Tune { t: now(), by: "the user".into(), what: format!("permissions {a} → {b}") })
            });
            self.w.add(json!({"type": "system", "text": format!("Permissions: {a} → {b}, by you")}));
        }
        self.w.mode_chosen(mode);
        Ok(())
    }

    fn emit_reply(&mut self, text: String, append: bool) {
        if text.trim().is_empty() {
            return;
        }
        if self.aside.is_some() {
            if append {
                self.message.push_str(&text);
                self.last_text = self.message.clone();
            } else {
                self.last_text = text;
            }
            return;
        }
        if !append && !TRIVIAL.contains(&text.trim()) {
            self.turn_goes_on();
        }
        let text = self.w.titled(&text);
        if text.trim().is_empty() {
            return;
        }
        self.w.add(json!({"type": "assistant", "text": text}));
        if !append && TRIVIAL.contains(&text.trim()) {
            return;
        }
        self.w.doing(json!({"text": first_line(&text, 160)}));
        if append {
            self.message.push_str(&text);
            self.last_text = self.message.clone();
        } else {
            self.last_text = text;
        }
        self.turn_text = true;
    }

    fn flush_chunk(&mut self) {
        self.chunk_until = None;
        let t = std::mem::take(&mut self.chunk);
        self.emit_reply(t, true);
    }

    async fn handle(&mut self, ev: Ev) {
        match ev {
            Ev::Step => {
                self.flush_chunk();
                self.message.clear();
                self.turn = true;
            }
            Ev::Text(t) if !self.compact.compacting => {
                if self.aside.is_none() {
                    self.turn_goes_on();
                }
                self.streamed = true;
                self.chunk.push_str(&t);
                self.chunk_until = Some(Instant::now() + CHUNK_PAUSE);
            }
            Ev::Reply(text) if !self.compact.compacting => {
                if std::mem::take(&mut self.streamed) {
                    self.flush_chunk();
                } else {
                    self.emit_reply(text, false);
                }
            }
            Ev::Update(text) if !self.compact.compacting => {
                self.flush_chunk();
                self.message.clear();
                if self.aside.is_none() && !text.trim().is_empty() {
                    self.w.add(json!({"type": "update", "text": text.trim()}));
                }
            }
            Ev::Text(_) | Ev::Reply(_) | Ev::Update(_) | Ev::Thinking | Ev::Own(_) => {}
            Ev::Compacted => {
                self.compact.on_compacted();
                self.contract_due = true;
                let n = self.w.edit(|r| {
                    r.compactions += 1;
                    r.compactions
                });
                self.w.add(json!({"type": "system", "text": "Context compacted."}));
                if n >= 3 && !self.w.is_thread() {
                    let note = format!(
                        "has compacted {n} times; context quality degrades past 3 compactions - rotate to a fresh shikigami with handoff_from=\"{}\" (or message with rotate=true)",
                        self.w.name()
                    );
                    self.pool.tell(&self.w.id, &note, false, Some(&format!("freshness:{}", self.w.id)));
                }
            }
            Ev::Tool { id, name, input, display, agent } => {
                let (who, sid) = self.w.with_rec(|r| (r.name.clone(), r.session_id.clone()));
                let call = crate::audit::Call {
                    who: &who,
                    worker: Some(&self.w.id),
                    session: &sid,
                    agent: agent.as_deref(),
                    id: &id,
                    tool: &name,
                    input: &input,
                };
                let Some((ev, shown_name, summary)) = runtime::audit_and_format_tool(&self.pool.audit, call, display)
                else {
                    return;
                };
                if self.aside.is_some() {
                    return;
                }
                self.flush_chunk();
                self.message.clear();
                self.turn_goes_on();
                self.polling.on_tool(&name);
                self.step(&id, &name, &input);
                self.w.add(ev);
                self.w.doing(json!({"name": shown_name, "summary": summary}));
            }
            Ev::Result { id, text, error } => {
                if self.aside.is_some() {
                    return;
                }
                if let Some(subject) = self.steps.remove(&id)
                    && !error
                    && let Some(m) = STEP.captures(&text)
                {
                    self.pool.board.lock().unwrap().step(&self.w.id, &m[1], Some(&subject), None);
                }
                self.w.add(json!({"type": "tool_result", "tool_id": id, "error": error, "text": text}));
                if !self.w.is_thread()
                    && let Some(steer) = self.polling.on_result()
                    && let Some(h) = self.session.as_mut()
                    && h.can_steer()
                    && let Err(e) = h.send(steer, &[])
                {
                    eprintln!("seimei: polling steer for {}: {e}", self.w.name());
                }
            }
            Ev::Plan(entries) => {
                self.flush_chunk();
                self.message.clear();
                if !self.w.is_thread() && self.aside.is_none() {
                    let pairs: Vec<_> = entries.iter().map(|e| (e.content.as_str(), e.status.as_str())).collect();
                    self.pool.board.lock().unwrap().set_plan_steps(&self.w.id, &pairs);
                }
            }
            Ev::TaskStarted { id, shell, description } => {
                if shell {
                    self.shells.insert(id);
                } else {
                    self.tasks.insert(id, description);
                }
            }
            Ev::TaskEnded { id } => {
                self.tasks.remove(&id);
                if self.shells.remove(&id) && self.shells.is_empty() {
                    if self.shell_wait {
                        self.grace = Some(Instant::now() + SHELL_GRACE);
                    } else {
                        self.schedule_idle();
                    }
                }
            }
            Ev::Usage(session, usage) => {
                let fresh = self.w.edit(|r| {
                    r.turns += 1;
                    r.turns == 1
                });
                self.turn_counted = true;
                let (name, h_opt) = self.w.with_rec(|r| (r.name.clone(), r.harness.clone()));
                let label = format!("{} {name}", if self.w.is_thread() { "side thread" } else { "shikigami" });
                let _ = runtime::record_usage(
                    self.pool.usage.clone(),
                    label,
                    self.pool.harness_key(h_opt.as_deref()),
                    session,
                    usage,
                    fresh,
                    false,
                )
                .await;
            }
            Ev::RateLimit(info) => {
                if let Some(d) = self.pool.dispatcher.get() {
                    let (name, sid, h_opt) =
                        self.w.with_rec(|r| (r.name.clone(), r.session_id.clone(), r.harness.clone()));
                    d.rate_limit(&info, &self.pool.harness_key(h_opt.as_deref()), &name, &sid);
                }
            }
            Ev::End(end) => {
                self.flush_chunk();
                self.streamed = false;
                self.finish(end).await;
                if self.w.effort_pending() && self.w.state() != "running" {
                    self.apply_effort();
                }
            }
        }
    }

    fn step(&mut self, id: &str, name: &str, input: &Value) {
        if name == "TaskCreate" {
            self.steps.insert(id.into(), as_text(&input["subject"]).trim().into());
        } else if name == "TaskUpdate" && !input["taskId"].is_null() {
            let sid = match &input["taskId"] {
                Value::String(s) => s.trim_start_matches('#').into(),
                v => v.to_string(),
            };
            self.pool.board.lock().unwrap().step(
                &self.w.id,
                &sid,
                input["subject"].as_str().filter(|s| !s.is_empty()),
                input["status"].as_str(),
            );
        }
    }

    fn turn_goes_on(&mut self) {
        (self.turn, self.grace, self.shell_wait) = (true, None, false);
        if matches!(self.w.state().as_str(), "done" | "failed") {
            self.idle = None;
            self.pool.warm_remove(&self.w.id);
            self.w.set("running", |r| r.question = None);
        }
    }

    async fn finish(&mut self, end: TurnEnd) {
        self.stop_due = None;
        self.polling.on_turn_end();
        if std::mem::take(&mut self.compact.compacting) {
            self.turn = false;
            if let Some(h) = self.session.as_mut() {
                self.compact.finish_cap(&mut **h).await;
            }
            let mut started_followup = false;
            let mut queued = std::mem::take(&mut self.deferred_sends);
            while let Some(d) = queued.pop_front() {
                let res = self.send(&d.text, d.shown, d.files, d.extra).await;
                started_followup |= res.is_ok();
                let _ = d.done.send(res);
            }
            if !started_followup {
                self.go_idle();
            }
            return;
        }
        if !std::mem::take(&mut self.turn_counted) {
            self.w.edit(|r| r.turns += 1);
        }
        let (h_opt, sid, context_cap) =
            self.w.with_rec(|r| (r.harness.clone(), r.session_id.clone(), r.context_cap.clone()));
        if self.aside.is_none() {
            for text in
                runtime::check_prompt_cache(self.pool.usage.clone(), self.pool.harness_key(h_opt.as_deref()), sid).await
            {
                self.w.add(json!({"type": "system", "level": "warn", "text": text}));
            }
        }
        self.pool.usage.nudge();
        let agent_cmd = runtime::agent_command(&self.pool, h_opt.as_deref());
        let said = end.result.as_deref().unwrap_or("").trim().to_string();
        if let Some(done) = self.aside.take() {
            let reply = split_title(if said.is_empty() { &self.last_text } else { &said }).1.trim().to_string();
            let res = match end.error {
                None => Ok(reply),
                Some(why) => {
                    Err(crate::util::turn_error(if reply.is_empty() { &why } else { &reply }, Some(&agent_cmd)))
                }
            };
            let _ = done.send(res);
            self.go_idle();
            return;
        }
        if end.continuing {
            self.w.clear_handed_off();
            self.last_text.clear();
            self.message.clear();
            self.turn_text = false;
            return;
        }
        let unsent = self.note_dropped(end.dropped);
        let stopped = std::mem::take(&mut self.stopping) || end.error.as_deref() == Some("cancelled");
        if self.w.is_thread() {
            let text = split_title(if said.is_empty() { &self.last_text } else { &said }).1.trim().to_string();
            let error = end.error.map(|reason| {
                crate::harness::acp::stop_reason(&reason)
                    .filter(|_| end.result.is_none())
                    .map(String::from)
                    .unwrap_or_else(|| {
                        crate::util::turn_error(if text.is_empty() { &reason } else { &text }, Some(&agent_cmd))
                    })
            });
            self.thread_finish(text, error, stopped);
            return;
        }
        let trivial =
            end.result.is_some() && (said == "No response requested." || (said.is_empty() && !self.turn_text));
        self.turn_text = false;
        if !trivial && !said.is_empty() {
            self.last_text = said.clone();
        }
        let text = if said.is_empty() { self.last_text.trim().into() } else { said };
        let state = self.w.state();
        let handed_off = self.w.is_handed_off();
        if (state == "asking" && !stopped) || (trivial && matches!(state.as_str(), "done" | "failed" | "stopped")) {
            self.w.clear_handed_off();
        } else if stopped {
            self.w.clear_handed_off();
            self.stopped();
        } else if !self.tasks.is_empty() && end.error.is_none() {
            let n = self.tasks.len();
            self.w.set("running", |r| {
                r.doing = json!({"text": format!("Waiting for {n} subagent{}", if n > 1 { "s" } else { "" })})
            });
            self.turn = false;
            return;
        } else if !self.shells.is_empty() && end.error.is_none() {
            let n = self.shells.len();
            self.w.set("running", |r| {
                r.doing = json!({"text": format!("Waiting for {n} background command{}", if n > 1 { "s" } else { "" })})
            });
            (self.shell_wait, self.turn) = (true, false);
            return;
        } else if let Some(reason) = end.error {
            self.w.clear_handed_off();
            let (summary, report) = if end.result.is_none() {
                let why = crate::harness::acp::stop_reason(&reason)
                    .map(String::from)
                    .unwrap_or_else(|| format!("Failed: {reason}"));
                let rep = if text.is_empty() { why.clone() } else { format!("{why} It said: {text}") } + &unsent;
                (first_line(&why, 160), rep)
            } else {
                let err = crate::util::turn_error(if text.is_empty() { &reason } else { &text }, Some(&agent_cmd));
                (first_line(&err, 160), err + &unsent)
            };
            self.w.set("failed", |r| r.summary = summary);
            self.pool.report(&self.w, "failed", &report);
        } else if trivial && state == "running" && !handed_off {
            (self.grace, self.turn) = (Some(Instant::now() + TRIVIAL_GRACE), false);
            return;
        } else {
            let handed_off = self.w.take_handed_off();
            self.done(&text, handed_off);
        }
        if !self.maybe_cap_compact(&context_cap, stopped).await {
            self.go_idle();
        }
    }

    async fn maybe_cap_compact(&mut self, context_cap: &str, stopped: bool) -> bool {
        if stopped || self.w.is_thread() || !self.w.is_agy() || !matches!(self.w.state().as_str(), "done" | "asking") {
            return false;
        }
        let cap = agy_worker_cap(context_cap);
        let Some(h) = self.session.as_mut() else { return false };
        let Ok(used) = h.context_used().await else { return false };
        self.compact.record_trough(used);
        let ok = self.compact.should_cap(used, Some(cap));
        self.compact.just_compacted = false;
        if !ok {
            return false;
        }
        self.w.add(json!({"type": "system", "text": format!("Compacting context at {}k tokens (cap {}k).", used / 1000, cap / 1000)}));
        self.turn = true;
        if let Err(e) = self.compact.start(&mut **h, Some(used)).await {
            eprintln!("seimei: worker cap compaction for {}: {e}", self.w.name());
            self.turn = false;
            return false;
        }
        true
    }

    fn settle(&mut self) {
        self.grace = None;
        if std::mem::take(&mut self.shell_wait)
            && self.w.state() == "running"
            && let Some(h) = self.session.as_mut()
            && h.send(SHELLS_DONE, &[]).is_ok()
        {
            self.turn = true;
            return;
        }
        if self.w.state() == "running" && self.tasks.is_empty() {
            let text = self.last_text.trim().to_string();
            let handed_off = self.w.take_handed_off();
            self.done(&text, handed_off);
            self.go_idle();
        }
    }

    fn stopped(&self) {
        if self.w.is_thread() {
            self.w.set("idle", |_| {});
            return;
        }
        let summary = if self.timed_out { "Stopped (time budget reached)." } else { "Stopped." };
        self.w.set("stopped", |r| {
            r.summary = summary.into();
            r.question = None;
        });
        self.pool.report(&self.w, "stopped", "");
    }

    fn done(&self, text: &str, handed_off: bool) {
        self.w.set("done", |r| {
            r.summary = first_line(text, 160);
            r.result = chars(text, 4000);
        });
        if handed_off {
            self.pool.report_peer_handoff(&self.w, text);
        } else {
            self.pool.report(&self.w, "done", text);
        }
    }

    fn go_idle(&mut self) {
        (self.turn, self.stopping, self.stop_due) = (false, false, None);
        if !ACTIVE.contains(&self.w.state().as_str()) {
            (self.timeout_due, self.timeout_nudged, self.timed_out) = (None, false, false);
            self.w.edit(|r| r.timeout_at = None);
        }
        self.schedule_idle();
    }

    fn schedule_idle(&mut self) {
        if self.w.tools_stale.load(Ordering::SeqCst) {
            self.pool.warm_remove(&self.w.id);
            self.idle = Some(Instant::now());
        } else if self.w.is_agy() && !self.w.is_thread() && matches!(self.w.state().as_str(), "done" | "asking") {
            self.idle = Some(Instant::now() + WARM_IDLE_DISCONNECT);
            self.pool.warm_register(&self.w.id);
        } else {
            self.pool.warm_remove(&self.w.id);
            self.idle = Some(Instant::now() + IDLE_DISCONNECT);
        }
    }
}

struct Side {
    w: Arc<Worker>,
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
        let cwd = self.w.with_rec(|r| r.cwd.clone());
        let denied = self.w.pool().denied();
        if self.w.is_thread() {
            crate::harness::acp::acp_thread_mode(tool, input, Path::new(&cwd), &denied)
        } else {
            crate::harness::acp::acp_worker_mode(&self.w.mode(), tool, input, Path::new(&cwd), own, &denied)
        }
    }
    fn denied_acp(&self, tool: &str, why: &str) {
        self.w.add(json!({"type": "system", "text": format!("Blocked {tool}: {why}.")}));
    }
    fn decide(&self, req: PermissionRequest, mode: String) -> BoxFuture<Permission> {
        let w = self.w.clone();
        let seq = w.asked.fetch_add(1, Ordering::SeqCst) + 1;
        Box::pin(async move {
            let pool = w.pool();
            let waiting = |t: Option<String>| w.waiting_card(seq, t);
            let d = crate::permissions::can_use(
                &pool.approvals,
                &w.name(),
                Some(&w.id),
                &req,
                &pool.mode,
                &mode,
                Some(&waiting),
            )
            .await;
            if let Some(m) = d.mode {
                w.mode_chosen(&m);
            }
            d.permission
        })
    }
    fn spawned(&self, pid: u32) {
        if !self.w.is_thread() {
            self.w.pool().plugins.root(&self.w.name(), Some(&self.w.id), Some(pid));
        }
    }
    fn on_nudge(&self, input: &Value) -> Value {
        self.w.nudge(input)
    }
    fn on_mcp(&self, message: Value) -> BoxFuture<Option<Value>> {
        let w = self.w.clone();
        Box::pin(async move {
            let spec = crate::tools::shikigami_spec(w.with_rec(|r| !r.can_message.is_empty()));
            crate::tools::serve(&spec, message, |name, args| {
                let w = w.clone();
                async move { w.call_async(&name, &args).await }
            })
            .await
        })
    }
}

enum PeerRotateErr {
    Escalated(String),
    Failed(String),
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
}

struct InheritedComms {
    prev_id: String,
    can_message: Vec<String>,
    peer_turns: BTreeMap<String, u32>,
}

pub type Batch = Vec<(String, String, bool, u32)>;
#[derive(Debug, PartialEq)]
pub enum Out {
    Wake(String),
    Note(String, String),
}

pub fn queue(batch: &mut Batch, line: &str, urgent: bool, key: Option<&str>) {
    let k = key.unwrap_or(line).to_string();
    let old = batch.iter().position(|b| b.0 == k).map(|i| batch.remove(i));
    if line.is_empty() {
        batch.push((k, String::new(), false, 0));
        return;
    }
    let urgent = urgent || old.as_ref().is_some_and(|o| o.2);
    let n = match &old {
        Some(o) if key.is_none() => o.3 + 1,
        _ => 1,
    };
    batch.push((k, line.into(), urgent, n));
}

pub fn flushed(batch: &Batch) -> Vec<Out> {
    let shown = |line: &str, n: u32| if n > 1 { format!("{line} (×{n})") } else { line.into() };
    let (gone, batch): (Vec<_>, Vec<_>) = batch.iter().partition(|b| b.1.is_empty());
    let mut out: Vec<Out> = gone.iter().map(|b| Out::Note(String::new(), format!("w:{}", b.0))).collect();
    if batch.iter().any(|b| b.2) {
        let lines: Vec<String> = batch.iter().map(|b| shown(&b.1, b.3)).collect();
        let text = if lines.len() == 1 {
            lines[0].clone()
        } else {
            format!("Events:\n{}", lines.iter().map(|l| format!("- {l}")).collect::<Vec<_>>().join("\n"))
        };
        out.push(Out::Wake(text));
        return out;
    }
    out.extend(batch.iter().map(|(k, line, _, n)| Out::Note(shown(line, *n), format!("w:{k}"))));
    out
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

fn spawn_detached(command: &str) -> Result<Value, String> {
    let argv = shlex::split(command).filter(|a| !a.is_empty()).ok_or("the terminal command does not parse")?;
    Ok(json!({"id": null, "pid": crate::sessions::spawn_detached_argv(&argv, "")?}))
}

pub trait Listener: Send + Sync {
    fn wake(&self, text: &str);
    fn note(&self, text: &str, key: Option<&str>);
    fn session_id(&self) -> Option<String>;
    fn rate_limit(&self, info: &Value, harness: &str, from: &str, session: &str);
}

type UserEvCacheEntry = ((u64, i64, i64), Vec<Value>);

pub struct Pool {
    me: Weak<Pool>,
    workers: Mutex<Vec<Arc<Worker>>>,
    threads: Mutex<Vec<Arc<Worker>>>,
    pub archive: Archive,
    pub aliases: Aliases,
    pub mode: String,
    about: String,
    dir: PathBuf,
    path: PathBuf,
    state: PathBuf,
    pub events: Arc<EventLog>,
    pub board: Arc<Mutex<Board>>,
    usage: Arc<Usage>,
    pub(crate) approvals: Arc<Approvals>,
    pub audit: Arc<Audit>,
    pub files: Arc<Files>,
    pub uploads: Arc<Uploads>,
    pub artifacts: Arc<Artifacts>,
    pub dispatcher: OnceLock<Arc<dyn Listener>>,
    pub watches: OnceLock<Arc<crate::watches::Watches>>,
    pub push: OnceLock<Arc<crate::push::Push>>,
    terminal: String,
    pub plugins: Arc<Plugins>,
    pub acp: Arc<acp::Pool>,
    pub agents: OnceLock<BTreeMap<String, Agent>>,
    pub default_harness: OnceLock<String>,
    pub brief_prefix: OnceLock<String>,
    pub thread_harness: OnceLock<String>,
    pub thread_model: OnceLock<String>,
    pub deny_paths: OnceLock<Vec<String>>,
    pub locks: OnceLock<BTreeMap<String, LockSpec>>,
    sched_lock: tokio::sync::Mutex<()>,
    pub restart_pending: AtomicBool,
    pub on_restart: OnceLock<Arc<dyn Fn() + Send + Sync>>,
    batch: Mutex<Batch>,
    flushing: AtomicBool,
    hidden: Mutex<HashSet<String>>,
    warm_idle: Mutex<WarmPool>,
    peer_lock: Mutex<()>,
    saving: Mutex<()>,
    save_workers_dirty: AtomicBool,
    save_threads_dirty: AtomicBool,
    save_pending: AtomicBool,
    archive_path: PathBuf,
    archived_count: AtomicUsize,
    archived_sessions: Mutex<HashMap<String, String>>,
    user_ev_cache: Mutex<HashMap<String, UserEvCacheEntry>>,
}

impl Drop for Pool {
    fn drop(&mut self) {
        self.flush_saves_sync();
    }
}

impl Pool {
    pub fn new(state: &Path, mode: &str, about: &str, parts: Parts) -> std::io::Result<Arc<Pool>> {
        let (dir, path, archive_path) =
            (state.join("workers"), state.join("workers.json"), state.join("workers-archive.jsonl"));
        let archive = Archive::new(&state.join("archive.json"));
        let logs = load_records(state, "workers", |r| crate::archive::ENDED.contains(&r.state.as_str()))?;
        let threads =
            load_records(state, "threads", |r| crate::archive::ENDED.contains(&r.state.as_str()) || archive.thread(r))?;
        let hot_ids: HashSet<String> = logs.iter().map(|(r, _)| r.id.clone()).collect();
        let archived_recs = load_archive_records(&archive_path, &hot_ids);
        let archived_count = archived_recs.len();
        let archived_sessions = archived_recs
            .into_iter()
            .filter(|r| r.state != "released" && !r.session_id.is_empty())
            .map(|r| (r.session_id, format!("shikigami {}", r.name)))
            .collect();
        let pool = Arc::new_cyclic(|me: &Weak<Pool>| Pool {
            me: me.clone(),
            workers: Mutex::new(logs.into_iter().map(|(r, l)| Worker::new(r, l, me.clone())).collect()),
            threads: Mutex::new(threads.into_iter().map(|(r, l)| Worker::new(r, l, me.clone())).collect()),
            archive,
            aliases: Aliases::new(&state.join("aliases.json")),
            mode: mode.into(),
            about: about.into(),
            dir,
            path,
            state: state.into(),
            events: parts.events,
            board: parts.board,
            usage: parts.usage,
            approvals: parts.approvals,
            audit: parts.audit,
            files: Arc::new(Files::new(state)),
            uploads: Arc::new(Uploads::new(state)),
            artifacts: Arc::new(Artifacts::new(state)),
            dispatcher: OnceLock::new(),
            watches: OnceLock::new(),
            push: OnceLock::new(),
            terminal: parts.terminal,
            plugins: parts.plugins,
            acp: Arc::new(acp::Pool::new()),
            agents: OnceLock::new(),
            default_harness: OnceLock::new(),
            brief_prefix: OnceLock::new(),
            thread_harness: OnceLock::new(),
            thread_model: OnceLock::new(),
            deny_paths: OnceLock::new(),
            locks: OnceLock::new(),
            sched_lock: tokio::sync::Mutex::new(()),
            restart_pending: AtomicBool::new(false),
            on_restart: OnceLock::new(),
            batch: Mutex::new(vec![]),
            flushing: AtomicBool::new(false),
            hidden: Mutex::new(HashSet::new()),
            warm_idle: Mutex::new(WarmPool::default()),
            peer_lock: Mutex::new(()),
            saving: Mutex::new(()),
            save_workers_dirty: AtomicBool::new(false),
            save_threads_dirty: AtomicBool::new(false),
            save_pending: AtomicBool::new(false),
            archive_path,
            archived_count: AtomicUsize::new(archived_count),
            archived_sessions: Mutex::new(archived_sessions),
            user_ev_cache: Mutex::new(HashMap::new()),
        });
        pool.archive_old_workers(HOT_ARCHIVE_AGE, HOT_FINISHED_CAP);
        let me = Arc::downgrade(&pool);
        let _ = pool.plugins.own.set(Box::new(move |id, tool, args| {
            let (me, id, tool, args) = (me.clone(), id.to_string(), tool.to_string(), args.clone());
            Box::pin(async move { Some(me.upgrade()?.get(&id)?.call_async(&tool, &args).await) })
        }));
        let me = Arc::downgrade(&pool);
        let _ = pool.plugins.own_spec.set(Box::new(move |id| {
            Some(crate::tools::shikigami_spec(me.upgrade()?.get(id)?.with_rec(|r| !r.can_message.is_empty())))
        }));
        let me = Arc::downgrade(&pool);
        let _ = pool.plugins.share.set(Box::new(move |pid, tool, args| match me.upgrade() {
            Some(p) => p.share_for(pid, tool, args),
            None => crate::tools::text("seimei is shutting down", true),
        }));
        Ok(pool)
    }

    pub fn denied(&self) -> Vec<String> {
        self.deny_paths.get().cloned().unwrap_or_else(|| crate::permissions::deny_paths(&toml::Table::new()))
    }
    pub fn registry(&self) -> crate::harness::HarnessRegistry {
        crate::harness::HarnessRegistry::build(
            self.agents.get(),
            self.default_harness.get().map(String::as_str),
            self.thread_harness.get().map(String::as_str),
        )
    }
    pub fn default_harness(&self) -> Option<&str> {
        self.default_harness.get().map(|h| crate::harness::canonical_id(h)).filter(|h| !crate::harness::is_builtin(h))
    }
    pub fn thread_harness(&self) -> Option<&str> {
        self.thread_harness
            .get()
            .map(|h| crate::harness::canonical_id(h))
            .filter(|h| !crate::harness::is_builtin(h))
            .or_else(|| self.default_harness())
            .filter(|h| self.agent(h).is_some())
    }
    pub fn harness_key(&self, setting: Option<&str>) -> String {
        self.registry().usage_key(setting)
    }
    pub fn harnesses(&self) -> Value {
        self.registry().to_json()
    }
    pub fn brand(&self) -> &str {
        self.push.get().map_or(crate::brand::DEFAULT, |p| p.brand())
    }
    pub fn state(&self) -> &Path {
        self.path.parent().unwrap_or(Path::new("."))
    }
    pub fn terminal(&self) -> &str {
        &self.terminal
    }
    pub fn all(&self) -> Vec<Arc<Worker>> {
        self.workers.lock().unwrap().clone()
    }
    pub fn running(&self) -> usize {
        self.workers.lock().unwrap().iter().filter(|w| w.with_rec(|r| ACTIVE.contains(&r.state.as_str()))).count()
    }
    pub fn current(&self, worker: &str) -> Option<(String, String)> {
        self.board.lock().unwrap().current(worker).map(|t| (t.id.clone(), t.title.clone()))
    }

    pub fn adopt_harness(&self, kind: &str) -> Result<Option<(String, Agent)>, String> {
        let Some(src) = sessions::source_for_kind(kind) else { return Ok(None) };
        let agents = self.agents.get().cloned().unwrap_or_default();
        let name = src.agent(&agents)?;
        let agent = agents.get(&name).cloned().ok_or_else(|| format!("no ACP agent {name} in config [agents]"))?;
        Ok(Some((name, agent)))
    }

    pub fn adoptable(&self, row: &Value) -> bool {
        match self.adopt_harness(row["kind"].as_str().unwrap_or("")) {
            Ok(Some(_)) => true,
            Ok(None) => row["kind"] == "interactive" || harness::background(row),
            Err(_) => false,
        }
    }

    pub fn agent(&self, harness: &str) -> Option<Agent> {
        let name = crate::harness::canonical_id(harness);
        (!crate::harness::is_builtin(name)).then(|| self.agents.get()?.get(name).cloned()).flatten()
    }

    fn archive_records(&self, hot_ids: &HashSet<String>) -> Vec<Record> {
        if self.archived_count.load(Ordering::Relaxed) == 0 && !self.archive_path.exists() {
            return vec![];
        }
        load_archive_records(&self.archive_path, hot_ids)
    }

    fn load_archived_worker(&self, pred: impl Fn(&Record) -> bool) -> Option<Arc<Worker>> {
        let hot_ids: HashSet<String> = self.workers.lock().unwrap().iter().map(|w| w.id.clone()).collect();
        let rec =
            self.archive_records(&hot_ids).into_iter().filter(pred).max_by(|a, b| a.created.total_cmp(&b.created))?;
        let log = EventLog::open_cold(&self.dir.join(format!("{}.jsonl", rec.id))).ok()?;
        Some(Worker::new(rec, log, self.me.clone()))
    }

    pub fn get(&self, id: &str) -> Option<Arc<Worker>> {
        if let Some(w) = self.workers.lock().unwrap().iter().find(|w| w.id == id).cloned() {
            return Some(w);
        }
        self.load_archived_worker(|r| r.id == id)
    }

    pub fn find(&self, key: &str) -> Option<Arc<Worker>> {
        let key = key.trim();
        let ws = self.all();
        ws.iter()
            .find(|w| w.id == key)
            .cloned()
            .or_else(|| {
                ws.into_iter()
                    .filter(|w| w.with_rec(|r| r.name == key))
                    .max_by(|a, b| a.with_rec(|r| r.created).total_cmp(&b.with_rec(|r| r.created)))
            })
            .or_else(|| self.load_archived_worker(|r| r.id == key || r.name == key))
    }

    pub fn newest_first(&self) -> Vec<Arc<Worker>> {
        let mut ws: Vec<_> = self.all().into_iter().map(|w| (w.with_rec(|r| r.created), w)).collect();
        ws.sort_by(|a, b| b.0.total_cmp(&a.0));
        ws.into_iter().map(|(_, w)| w).collect()
    }

    pub fn archive_old_workers(&self, max_age_secs: f64, hot_finished_cap: usize) -> usize {
        let board_now = self.board.lock().unwrap().current_map();
        let at = now();
        let mut ended: Vec<(f64, String)> = self
            .workers
            .lock()
            .unwrap()
            .iter()
            .filter_map(|w| {
                w.with_rec(|r| {
                    (crate::archive::ENDED.contains(&r.state.as_str())
                        && !board_now.contains_key(&r.id)
                        && r.updated > 0.0
                        && r.state != "queued")
                        .then(|| (r.updated, r.id.clone()))
                })
            })
            .collect();
        if ended.is_empty() {
            return 0;
        }
        ended.sort_by(|a, b| b.0.total_cmp(&a.0));
        let to_archive: HashSet<String> = ended
            .into_iter()
            .enumerate()
            .filter(|&(rank, (upd, _))| rank >= hot_finished_cap || at - upd >= max_age_secs)
            .map(|(_, (_, id))| id)
            .collect();
        if to_archive.is_empty() {
            return 0;
        }
        let _saving = self.saving.lock().unwrap();
        let mut removed = Vec::new();
        {
            let mut ws = self.workers.lock().unwrap();
            let mut i = 0;
            while i < ws.len() {
                if to_archive.contains(&ws[i].id) {
                    removed.push(ws.remove(i).rec());
                } else {
                    i += 1;
                }
            }
        }
        if removed.is_empty() {
            return 0;
        }
        let mut appended = 0;
        let mut archived_sess = self.archived_sessions.lock().unwrap();
        for rec in &removed {
            if let Ok(line) = serde_json::to_string(rec)
                && append_line(&self.archive_path, &line).is_ok()
            {
                appended += 1;
                if rec.state != "released" && !rec.session_id.is_empty() {
                    archived_sess.insert(rec.session_id.clone(), format!("shikigami {}", rec.name));
                }
            }
        }
        drop(archived_sess);
        self.archived_count.fetch_add(appended, Ordering::Relaxed);
        let hot_recs: Vec<Record> = self.all().iter().map(|w| w.rec()).collect();
        save_json_compact(&self.path, &hot_recs);
        self.save_workers_dirty.store(false, Ordering::Release);
        appended
    }

    pub fn archived_list(&self, limit: usize) -> Vec<Record> {
        let (mut hot_ids, mut out) = (HashSet::new(), Vec::new());
        for w in self.all() {
            hot_ids.insert(w.id.clone());
            w.with_rec(|r| {
                if self.archive.worker(r) {
                    out.push(r.clone());
                }
            });
        }
        out.extend(self.archive_records(&hot_ids));
        out.sort_by(|x, y| y.updated.total_cmp(&x.updated));
        out.truncate(limit);
        out
    }

    pub fn all_rows(&self, limit: usize) -> Vec<Value> {
        let board_now = self.board.lock().unwrap().current_map();
        let mut hot_ids = HashSet::new();
        let mut recs: Vec<Record> = self
            .all()
            .into_iter()
            .map(|w| {
                hot_ids.insert(w.id.clone());
                w.rec()
            })
            .collect();
        recs.extend(self.archive_records(&hot_ids));
        recs.sort_by(|a, b| b.created.total_cmp(&a.created));
        recs.into_iter()
            .take(limit)
            .map(|rec| {
                let now_t = board_now.get(&rec.id).cloned();
                self.row_value(&rec, now_t, None, Some(chars(&rec.task, 400)))
            })
            .collect()
    }

    pub async fn close_all(&self) {
        let closing: Vec<_> = self
            .all()
            .into_iter()
            .chain(self.threads())
            .map(|w| tokio::spawn(async move { w.close().await }))
            .collect();
        for c in closing {
            let _ = c.await;
        }
        self.flush_saves();
    }

    pub fn info(&self, r: &Record) -> Value {
        self.info_with_now(r, self.current(&r.id))
    }
    pub fn info_with_now(&self, r: &Record, now_task: Option<(String, String)>) -> Value {
        self.row_value(r, now_task, None, None)
    }

    fn row_value(
        &self,
        r: &Record,
        now_task: Option<(String, String)>,
        brief: Option<Brief>,
        task: Option<String>,
    ) -> Value {
        let mode = r.mode.as_deref().filter(|m| !m.is_empty()).unwrap_or(&self.mode);
        let harness =
            r.harness.as_deref().map(crate::harness::canonical_id).filter(|h| !h.is_empty()).unwrap_or(harness::KIND);
        let (project, context, effort_now) = match brief {
            Some(b) => (Some(b.project), Some(b.context), Some(b.effort_now)),
            None => (None, None, None),
        };
        serde_json::to_value(WorkerRow {
            id: &r.id,
            name: &r.name,
            state: &r.state,
            cwd: &r.cwd,
            model: &r.model,
            harness,
            effort: &r.effort,
            context_cap: &r.context_cap,
            subagents: &r.subagents,
            created: r.created,
            updated: r.updated,
            summary: &r.summary,
            question: &r.question,
            doing: &r.doing,
            card: &r.card,
            tunes: &r.tunes,
            effort_next: &r.effort_next,
            mode,
            quiet: r.quiet,
            ephemeral: r.ephemeral,
            timeout_mins: r.timeout_mins,
            started: r.started,
            archived: self.archive.worker(r),
            worktree: &r.worktree,
            can_message: (!r.can_message.is_empty()).then_some(r.can_message.as_slice()),
            max_peer_turns: (!r.can_message.is_empty()).then_some(r.max_peer_turns.unwrap_or(DEFAULT_MAX_PEER_TURNS)),
            peer_turns: (!r.peer_turns.is_empty()).then_some(&r.peer_turns),
            lock: r.lock.as_deref(),
            lock_held: r.lock.is_some().then_some(r.lock_held),
            after: (!r.after.is_empty()).then_some(r.after.as_slice()),
            blocked_reason: r.blocked_reason.as_deref(),
            now: now_task.map(|(id, title)| json!({"id": id, "title": title})),
            project,
            context,
            effort_now,
            task,
        })
        .unwrap()
    }

    pub fn drift_workers(&self, board: &Board) -> Vec<(String, String, String)> {
        self.all()
            .iter()
            .filter_map(|w| {
                w.with_rec(|r| {
                    ((!self.archive.worker(r) && !r.ephemeral) || board.current(&w.id).is_some())
                        .then(|| (w.id.clone(), r.name.clone(), r.state.clone()))
                })
            })
            .collect()
    }

    pub fn listing(&self) -> Value {
        let (board_now, at, ws) = (self.board.lock().unwrap().current_map(), now(), self.all());
        let total = ws.len() + self.archived_count.load(Ordering::Relaxed);
        let list: Vec<Value> = ws
            .iter()
            .filter_map(|w| {
                w.with_rec(|r| {
                    let show = r.state != "released"
                        && (ACTIVE.contains(&r.state.as_str())
                            || matches!(r.state.as_str(), "queued" | "blocked")
                            || at - r.updated < RECENT);
                    show.then(|| self.row_value(r, board_now.get(&w.id).cloned(), Some(brief_of(r)), None))
                })
            })
            .collect();
        json!({"type": "workers", "list": list, "total": total})
    }

    pub fn flush_saves(&self) {
        self.flush_saves_sync();
    }

    fn flush_saves_sync(&self) {
        let (w, t) = (
            self.save_workers_dirty.swap(false, Ordering::AcqRel),
            self.save_threads_dirty.swap(false, Ordering::AcqRel),
        );
        if !w && !t {
            return;
        }
        let _saving = self.saving.lock().unwrap();
        if w {
            save_json_compact(&self.path, &self.all().iter().map(|w| w.rec()).collect::<Vec<_>>());
        }
        if t {
            save_json_compact(
                &self.state.join("threads.json"),
                &self.threads.lock().unwrap().iter().map(|w| w.rec()).collect::<Vec<_>>(),
            );
        }
    }

    fn schedule_save(&self, workers: bool, threads: bool) {
        if workers {
            self.save_workers_dirty.store(true, Ordering::Release);
        }
        if threads {
            self.save_threads_dirty.store(true, Ordering::Release);
        }
        if let Ok(handle) = tokio::runtime::Handle::try_current() {
            if !self.save_pending.swap(true, Ordering::AcqRel) {
                let me = self.me.clone();
                handle.spawn(async move {
                    tokio::time::sleep(SAVE_DEBOUNCE).await;
                    let Some(pool) = me.upgrade() else { return };
                    pool.save_pending.store(false, Ordering::Release);
                    let _ = tokio::task::spawn_blocking(move || pool.flush_saves_sync()).await;
                });
            }
        } else {
            self.flush_saves_sync();
        }
    }

    pub fn changed_workers(&self) {
        self.schedule_save(true, false);
        self.events.flash(self.listing());
    }
    pub fn changed_threads(&self) {
        self.schedule_save(false, true);
        self.events.flash(self.thread_listing());
    }
    pub fn changed(&self) {
        self.schedule_save(true, true);
        self.events.flash(self.listing());
        self.events.flash(self.thread_listing());
    }

    pub fn set_archived(&self, w: &Worker, on: bool) -> std::io::Result<()> {
        self.archive.set(&format!("w:{}", w.id), on)?;
        w.log.set_cache(if on { 0 } else { crate::events::CACHE });
        if on {
            self.plugins.forget(&w.name(), Some(&w.id));
            self.warm_remove(&w.id);
            if let Some(tx) = w.tx.lock().unwrap().as_ref() {
                let _ = tx.send(Cmd::EvictIdle);
            }
        } else {
            let missing = !self.workers.lock().unwrap().iter().any(|x| x.id == w.id);
            if missing && let Ok(log) = EventLog::open(&self.dir.join(format!("{}.jsonl", w.id))) {
                self.workers.lock().unwrap().push(Worker::new(w.rec(), log, self.me.clone()));
                self.archived_count.fetch_sub(1.min(self.archived_count.load(Ordering::Relaxed)), Ordering::Relaxed);
                self.schedule_save(true, false);
            }
        }
        self.events.flash(self.listing());
        Ok(())
    }

    fn mark_worktree_removed(&self, w: &Worker, wt: &Worktree) {
        w.edit(|r| {
            if let Some(t) = r.worktree.as_mut() {
                t.removed = true;
            }
            if let Ok(rel) = Path::new(&r.cwd).strip_prefix(&wt.path) {
                let sub = Path::new(&wt.repo).join(rel);
                r.cwd = if !rel.as_os_str().is_empty() && sub.is_dir() {
                    sub.display().to_string()
                } else {
                    wt.repo.clone()
                };
            }
        });
    }

    pub async fn remove_worktree(&self, w: &Worker, force: bool) -> Result<String, String> {
        let _wt = w.worktree_lock.write().await;
        let name = w.name();
        let Some(wt) = w.with_rec(|r| r.worktree.clone()) else {
            return Err(format!("{name} has no worktree of its own"));
        };
        if wt.removed {
            return Ok(format!("its worktree {} was removed already", wt.path));
        }
        if !crate::archive::ENDED.contains(&w.state().as_str()) {
            return Err(format!("{name} is {}: its worktree is in use", w.state()));
        }
        if !force && Path::new(&wt.path).exists() {
            let dirty = worktree::changes(&wt).await?;
            if !dirty.is_empty() {
                let shown: Vec<&str> = dirty.iter().take(5).map(String::as_str).collect();
                let more = if dirty.len() > 5 { format!(" and {} more", dirty.len() - 5) } else { String::new() };
                return Err(format!(
                    "{} has changes not committed ({}{more}); commit them, or pass force to drop them",
                    wt.path,
                    shown.join(", ")
                ));
            }
        }
        w.close().await;
        worktree::remove(&wt, force).await?;
        self.mark_worktree_removed(w, &wt);
        self.changed_workers();
        Ok(format!("removed its worktree {}; the branch {} stays in {}", wt.path, wt.branch, wt.repo))
    }

    pub async fn list_worktrees(&self, into: Option<&str>, filter: Option<&str>) -> Vec<worktree::WorktreeStatus> {
        let filter = filter.map(str::trim).filter(|s| !s.is_empty());
        let matches = |st: &worktree::WorktreeStatus| {
            filter.is_none_or(|f| {
                st.worker_id.as_deref() == Some(f)
                    || st.worker_name.as_deref() == Some(f)
                    || st.branch == f
                    || st.path == f
                    || Path::new(&st.path).file_name().and_then(|n| n.to_str()) == Some(f)
            })
        };
        let (mut seen, mut out) = (HashSet::new(), Vec::new());
        for w in self.all() {
            let r = w.rec();
            let Some(wt) = r.worktree.filter(|t| !t.removed) else { continue };
            seen.insert(wt.path.clone());
            let active = stoppable(&r.state);
            let st = worktree::inspect(&wt, Some(r.id), Some(r.name), Some(r.state), active, into).await;
            if matches(&st) {
                out.push(st);
            }
        }
        if let Ok(rd) = std::fs::read_dir(self.state.join("worktrees")) {
            let mut dirs: Vec<PathBuf> = rd.flatten().map(|e| e.path()).filter(|p| p.is_dir()).collect();
            dirs.sort();
            for dir in dirs {
                if seen.contains(&dir.display().to_string()) {
                    continue;
                }
                if let Some(st) = worktree::inspect_orphan_dir(&dir, into).await
                    && matches(&st)
                {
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
        let (mut pruned, mut skipped, mut errors, mut changed) = (Vec::new(), Vec::new(), Vec::new(), false);
        for item in self.list_worktrees(into, filter).await {
            let label = match (&item.worker_name, &item.worker_id) {
                (Some(n), Some(id)) => format!("{n} ({id}, {})", item.branch),
                _ => format!("{} ({})", item.path, item.branch),
            };
            if item.active_worker || (!item.prunable && !force) {
                skipped.push((label, item.reason));
                continue;
            }
            if dry_run {
                let extra = if delete_branch && !item.branch.is_empty() && item.branch != "HEAD" {
                    format!(" + delete branch {}", item.branch)
                } else {
                    String::new()
                };
                pruned.push(format!("{label}: would prune {} ({}){extra}", item.path, item.reason));
                continue;
            }
            let wt = Worktree {
                path: item.path.clone(),
                repo: item.repo.clone(),
                branch: item.branch.clone(),
                removed: false,
            };
            let removed = if let Some(w) = item.worker_id.as_deref().and_then(|id| self.get(id)) {
                let _guard = w.worktree_lock.write().await;
                if stoppable(&w.state()) {
                    skipped.push((label, format!("active worker ({})", w.state())));
                    continue;
                }
                w.close().await;
                worktree::remove(&wt, force).await.map(|()| {
                    self.mark_worktree_removed(&w, &wt);
                    changed = true;
                })
            } else {
                worktree::remove(&wt, force).await
            };
            match removed {
                Ok(()) => {
                    let mut note = format!("{label}: pruned {}", item.path);
                    if delete_branch && !item.branch.is_empty() && item.branch != "HEAD" {
                        match worktree::delete_branch(Path::new(&item.repo), &item.branch, force).await {
                            Ok(()) => note.push_str(&format!(" and deleted branch {}", item.branch)),
                            Err(e) => note.push_str(&format!(" (branch kept: {e})")),
                        }
                    }
                    pruned.push(note);
                }
                Err(e) => errors.push((label, e)),
            }
        }
        if changed {
            self.changed_workers();
        }
        (pruned, skipped, errors)
    }

    pub async fn sweep(self: Arc<Self>) {
        loop {
            let mut hidden = HashSet::new();
            for (ws, is_t) in [(self.all(), false), (self.threads(), true)] {
                for w in ws {
                    let (arch, ended) = w.with_rec(|r| {
                        (
                            if is_t { self.archive.thread(r) } else { self.archive.worker(r) },
                            crate::archive::ENDED.contains(&r.state.as_str()),
                        )
                    });
                    if arch {
                        hidden.insert(w.id.clone());
                    }
                    if arch || ended {
                        w.log.set_cache(0);
                    }
                }
            }
            let me = self.clone();
            let archived_now =
                tokio::task::spawn_blocking(move || me.archive_old_workers(HOT_ARCHIVE_AGE, HOT_FINISHED_CAP))
                    .await
                    .unwrap_or(0);
            let changed = {
                let mut h = self.hidden.lock().unwrap();
                let c = *h != hidden;
                *h = hidden;
                c
            };
            if changed || archived_now > 0 {
                self.events.flash(self.listing());
                self.events.flash(self.thread_listing());
            }
            tokio::time::sleep(Duration::from_secs(300)).await;
        }
    }

    fn cached_user_events(&self, w: &Worker) -> Vec<Value> {
        let sig = std::fs::metadata(w.log.path()).ok().map(|m| {
            let (_, len, mt, nsec) = file_sig(&m);
            (len, mt, nsec)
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

    pub fn metrics(&self, cost: &Cost, events: &WorkerEvents, only: Option<&str>) -> Vec<Value> {
        cost.refresh();
        let mut spend = cost.sessions(0.0, f64::INFINITY);
        for (sid, s) in
            self.usage.extra_sessions(&crate::agy::default_root(), &crate::usage_cache::default_codex_root())
        {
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
                let mut m = metrics::worker_evs(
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

    pub fn session_meta_for(
        &self,
        events: &WorkerEvents,
        wanted: Option<&HashSet<String>>,
    ) -> HashMap<String, crate::usage::SessionMeta> {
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
                let m = metrics::worker_evs(
                    &rec,
                    &self.cached_user_events(&w),
                    by_worker.get(&w.id).map_or(&[][..], Vec::as_slice),
                    None,
                    at,
                );
                out.insert(
                    rec.session_id,
                    crate::usage::SessionMeta {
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
                        followups: if is_t { 0 } else { m["followups"].as_u64().unwrap_or(0) as usize },
                        followups_seimei: if is_t {
                            0
                        } else {
                            m["followups_by"]["seimei"].as_u64().unwrap_or(0) as usize
                        },
                        followups_user: if is_t { 0 } else { m["followups_by"]["user"].as_u64().unwrap_or(0) as usize },
                        asks: if is_t { 0 } else { m["asks"].as_u64().unwrap_or(0) as usize },
                    },
                );
            }
        }
        out
    }

    pub fn own_sessions(&self) -> Own {
        let mut labels: Own = self.archived_sessions.lock().unwrap().clone();
        for w in self.all() {
            w.with_rec(|r| {
                if r.state != "released" && !r.session_id.is_empty() {
                    labels.insert(r.session_id.clone(), format!("shikigami {}", r.name));
                }
            });
        }
        for w in self.threads() {
            w.with_rec(|r| {
                if !r.session_id.is_empty() {
                    labels.insert(r.session_id.clone(), format!("side thread {}", r.name));
                }
            });
        }
        if let Some(sid) = self.dispatcher.get().and_then(|d| d.session_id()) {
            labels.insert(sid, "seimei (you)".into());
        }
        labels
    }

    pub fn user_sessions(&self) -> Vec<Value> {
        let mut rows = sessions::listing(&self.own_sessions());
        for r in &mut rows {
            r["adoptable"] = json!(self.adoptable(r));
        }
        rows
    }

    fn share_impl(&self, tool: &str, args: &Value, from: Value) -> (Value, Option<String>) {
        let r = if tool == "show_artifact" {
            crate::tools::share_artifact(&self.events, &self.artifacts, &self.denied(), args, from)
        } else {
            crate::tools::share(&self.events, &self.files, &self.uploads, &self.denied(), tool, args, from)
        };
        let note = (r["isError"] != true).then(|| {
            let (what, label) = if tool == "show_artifact" {
                ("an artifact", chars(as_text(&args["title"]).trim(), 200))
            } else {
                (if tool == "show_image" { "an image" } else { "a file" }, chars(&as_text(&args["caption"]), 200))
            };
            format!("showed the user {what}{}", if label.is_empty() { String::new() } else { format!(": {label}") })
        });
        (r, note)
    }

    pub fn share_for(&self, pid: u32, tool: &str, args: &Value) -> Value {
        let own = self.own_sessions();
        let rows = sessions::all(&own);
        let (mut p, mut found) = (pid as i64, None);
        for _ in 0..64 {
            found = rows
                .iter()
                .find(|s| s.pid == p || sessions::source_for(s).and_then(|src| src.holder_pid(s)) == Some(p));
            match crate::procfs::stat(p) {
                _ if found.is_some() => break,
                Some(s) if s.ppid > 1 => p = s.ppid,
                _ => break,
            }
        }
        let Some(s) = found.filter(|s| !own.contains_key(&s.session_id)) else {
            return crate::tools::text("seimei found no session of the user's that runs this server.", true);
        };
        let (r, note) = self.share_impl(tool, args, json!({"from": s.name, "session": s.session_id, "lane": "c"}));
        if let Some(n) = note {
            self.notify(&format!("the user's session \"{}\" {n}", s.name), false, None);
        }
        r
    }

    pub fn tell(&self, worker: &str, line: &str, urgent: bool, key: Option<&str>) {
        let (line, quiet) = match self.get(worker) {
            Some(w) => w.with_rec(|r| (format!("shikigami {} ({}) {line}", r.name, w.id), r.quiet)),
            None => (line.into(), false),
        };
        self.notify(&line, urgent && !quiet, key);
    }

    pub fn notify(&self, line: &str, urgent: bool, key: Option<&str>) {
        queue(&mut self.batch.lock().unwrap(), line, urgent, key);
        if !self.flushing.swap(true, Ordering::SeqCst) {
            let me = self.me.clone();
            tokio::spawn(async move {
                tokio::time::sleep(batch_wait()).await;
                if let Some(p) = me.upgrade() {
                    p.flush();
                }
            });
        }
    }

    fn flush(&self) {
        self.flushing.store(false, Ordering::SeqCst);
        let batch = std::mem::take(&mut *self.batch.lock().unwrap());
        let Some(d) = self.dispatcher.get() else { return };
        for out in flushed(&batch) {
            match out {
                Out::Wake(text) => d.wake(&text),
                Out::Note(text, key) => d.note(&text, Some(&key)),
            }
        }
    }

    fn warm_register(&self, id: &str) {
        for old_id in self.warm_idle.lock().unwrap().touch(id, WARM_IDLE_CAP) {
            if let Some(w) = self.get(&old_id)
                && let Some(tx) = w.tx.lock().unwrap().as_ref()
            {
                let _ = tx.send(Cmd::EvictIdle);
            }
        }
    }

    fn warm_remove(&self, id: &str) {
        self.warm_idle.lock().unwrap().remove(id);
    }

    fn emit_card(&self, w: &Worker, event: &str, text: &str, extra: &[(&str, Value)]) {
        let mut ev = json!({"type": "worker", "worker": w.id, "name": w.name(), "event": event});
        if !text.is_empty() || !extra.iter().any(|(k, _)| *k == "by") {
            ev["text"] = json!(text);
        }
        for (k, v) in extra {
            ev[*k] = v.clone();
        }
        let _ = self.events.add(ev);
    }

    pub fn report(&self, w: &Worker, event: &str, text: &str) {
        if w.is_thread() {
            return;
        }
        let report_path =
            matches!(event, "done" | "failed").then(|| write_long_report(&self.dir, &w.id, text)).flatten();
        let mut card_text = chars(text, 4000);
        if let Some(rp) = &report_path
            && text.chars().count() > 4000
        {
            card_text.push_str(&format!("\n\n[full report: {}]", rp.display()));
        }
        self.emit_card(w, event, &card_text, &[]);
        let line = match event {
            "done" => format_end_wakeup("finished", text, w.log.path(), report_path.as_deref()),
            "failed" => format_end_wakeup("failed", text, w.log.path(), report_path.as_deref()),
            "asking" => format!("asks: {}", chars(text, 1000)),
            "stopped" => "was stopped".into(),
            _ => "was interrupted by a restart".into(),
        };
        let bundled = matches!(event, "done" | "failed" | "stopped" | "interrupted")
            && self.watches.get().is_some_and(|ws| ws.bundles_worker(&w.id));
        self.tell(&w.id, &line, event != "stopped" && !bundled, Some(&format!("report:{}", w.id)));
        if matches!(event, "done" | "failed" | "stopped" | "interrupted" | "blocked") {
            self.schedule_after_end(&w.id, event);
        }
    }

    pub fn report_peer_handoff(&self, w: &Worker, text: &str) {
        if w.is_thread() {
            return;
        }
        let summary = first_line(text, 160);
        let note =
            if summary.is_empty() { "handed off to peer".into() } else { format!("handed off to peer: {summary}") };
        self.tell(&w.id, &note, false, Some(&format!("report:{}", w.id)));
        self.schedule_after_end(&w.id, "done");
    }

    pub fn will_queue(&self, lock: Option<&str>, after: &[String]) -> bool {
        lock.map(str::trim).filter(|s| !s.is_empty()).is_some_and(|l| self.lock_is_busy(l, None))
            || after
                .iter()
                .map(|k| k.trim())
                .filter(|k| !k.is_empty())
                .any(|k| self.find(k).is_some_and(|u| u.state() != "done"))
    }

    fn lock_is_busy(&self, lock_name: &str, ignore_id: Option<&str>) -> bool {
        self.workers.lock().unwrap().iter().any(|w| {
            ignore_id != Some(w.id.as_str())
                && w.with_rec(|r| {
                    r.lock.as_deref() == Some(lock_name)
                        && (r.lock_held || matches!(r.state.as_str(), "starting" | "running" | "asking"))
                })
        })
    }

    fn handoff_block_for(&self, key: &str, allow_raw_log: bool) -> Result<String, String> {
        let (name, id, log_path, fallback) = if let Some(prev) = self.find(key) {
            let (name, res, sum) = prev.with_rec(|r| (r.name.clone(), r.result.clone(), r.summary.clone()));
            let fb = if !res.trim().is_empty() {
                Some(res)
            } else if !sum.trim().is_empty() {
                Some(sum)
            } else {
                None
            };
            (name, prev.id.clone(), prev.log.path().to_path_buf(), fb)
        } else if allow_raw_log && let Some(path) = crate::tools::safe_worker_log(self.state(), key) {
            (key.into(), key.into(), path, None)
        } else {
            return Err(format!("no shikigami \"{key}\" to hand off from"));
        };
        let summary = crate::tools::peek_log_last_assistant(&log_path).or(fallback);
        let (files, extra) = crate::tools::edited_files_from_log(&log_path, crate::tools::HANDOFF_FILES_MAX);
        Ok(crate::tools::format_handoff(&name, &id, summary.as_deref(), &files, extra))
    }

    fn build_after_handoff(&self, after_ids: &[String], base_task: &str) -> String {
        let blocks: Vec<String> = after_ids.iter().filter_map(|id| self.handoff_block_for(id, false).ok()).collect();
        if blocks.is_empty() { base_task.into() } else { format!("{}\n\n---\n\n{base_task}", blocks.join("\n\n")) }
    }

    fn schedule_after_end(&self, ended_id: &str, ended_state: &str) {
        let Some(pool) = self.me.upgrade() else { return };
        let (id, st) = (ended_id.to_string(), ended_state.to_string());
        tokio::spawn(async move {
            pool.process_queues(Some(id), Some(st)).await;
        });
    }

    fn mark_blocked(&self, w: &Arc<Worker>, reason: &str) {
        w.set("blocked", |r| {
            r.lock_held = false;
            r.blocked_reason = Some(reason.into());
            r.summary = first_line(reason, 160);
            (r.queued_task, r.queued_worktree, r.queued_base_ref) = (None, None, None);
        });
        self.emit_card(w, "blocked", &chars(reason, 4000), &[]);
        self.tell(&w.id, &format!("blocked: {reason}"), true, Some(&format!("blocked:{}", w.id)));
    }

    fn propagate_blocked(&self, roots: Vec<(String, String, String)>) {
        let (mut queue, mut seen) = (VecDeque::from(roots), HashSet::new());
        while let Some((bad_id, bad_name, bad_state)) = queue.pop_front() {
            if !seen.insert(bad_id.clone()) {
                continue;
            }
            for w in self.all() {
                let (state, name, depends) =
                    w.with_rec(|r| (r.state.clone(), r.name.clone(), r.after.contains(&bad_id)));
                if state != "queued" || !depends {
                    continue;
                }
                self.mark_blocked(&w, &format!("upstream {bad_name} ({bad_id}) {bad_state}"));
                queue.push_back((w.id.clone(), name, "blocked".into()));
            }
        }
    }

    async fn run_lock_check(&self, lock_name: &str, prev: &Record, next: &Record) -> Result<(), String> {
        let Some(spec) = self.locks.get().and_then(|m| m.get(lock_name)) else { return Ok(()) };
        let Some(argv) = spec.check_command.as_ref() else { return Ok(()) };
        let Some((prog, args)) = argv.split_first() else { return Ok(()) };
        let mut cmd = tokio::process::Command::new(prog);
        cmd.args(args)
            .envs([
                ("SEIMEI_LOCK_NAME", lock_name),
                ("SEIMEI_PREV_WORKER_ID", &prev.id),
                ("SEIMEI_PREV_WORKER_NAME", &prev.name),
                ("SEIMEI_PREV_WORKER_STATE", &prev.state),
                ("SEIMEI_NEXT_WORKER_ID", &next.id),
                ("SEIMEI_NEXT_WORKER_NAME", &next.name),
            ])
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .kill_on_drop(true);
        let out = tokio::time::timeout(spec.timeout, cmd.output())
            .await
            .map_err(|_| format!("check_command timed out after {}s", spec.timeout.as_secs()))?
            .map_err(|e| format!("could not run check_command {prog:?}: {e}"))?;
        if out.status.success() {
            return Ok(());
        }
        let (err, std) = (
            String::from_utf8_lossy(&out.stderr).trim().to_string(),
            String::from_utf8_lossy(&out.stdout).trim().to_string(),
        );
        Err(if !err.is_empty() {
            err
        } else if !std.is_empty() {
            std
        } else {
            format!("exit {}", out.status)
        })
    }

    async fn fail_launch(&self, w: &Arc<Worker>, err: &str, created_wt: Option<&Worktree>, clear_wt: bool) {
        if let Some(wt) = created_wt {
            w.close().await;
            let _ = worktree::remove(wt, true).await;
        }
        self.plugins.forget(&w.name(), Some(&w.id));
        w.set("failed", |r| {
            r.lock_held = false;
            r.summary = first_line(err, 160);
            if let Some(wt) = created_wt {
                r.worktree = Some(Worktree { removed: true, ..wt.clone() });
                r.cwd = wt.repo.clone();
            } else if clear_wt {
                r.worktree = None;
            }
        });
        self.emit_card(w, "failed", &chars(err, 4000), &[]);
    }

    pub async fn process_queues(self: Arc<Self>, ended_id: Option<String>, ended_state: Option<String>) {
        let _sched = self.sched_lock.lock().await;
        let mut released_lock: Option<(String, Record)> = None;
        if let Some(eid) = ended_id.as_deref()
            && let Some(ended_w) = self.get(eid)
        {
            let mut prev_rec = ended_w.rec();
            if prev_rec.lock_held
                && let Some(lname) = prev_rec.lock.clone()
            {
                ended_w.edit(|r| r.lock_held = false);
                if let Some(st) = ended_state.as_deref() {
                    prev_rec.state = st.into();
                }
                released_lock = Some((lname, prev_rec.clone()));
            }
            if let Some(st) = ended_state.as_deref()
                && matches!(st, "failed" | "stopped" | "interrupted" | "blocked")
            {
                self.propagate_blocked(vec![(eid.into(), prev_rec.name, st.into())]);
            }
        }
        let mut stale_bad = Vec::new();
        for w in self.all() {
            let (state, name, after) = w.with_rec(|r| (r.state.clone(), r.name.clone(), r.after.clone()));
            if state != "queued" || after.is_empty() {
                continue;
            }
            for up_id in &after {
                match self.get(up_id) {
                    Some(up) => {
                        let ust = up.state();
                        if matches!(ust.as_str(), "failed" | "stopped" | "interrupted" | "blocked") {
                            stale_bad.push((up_id.clone(), up.name(), ust));
                            break;
                        }
                    }
                    None => {
                        self.mark_blocked(&w, &format!("upstream worker {up_id} no longer exists"));
                        stale_bad.push((w.id.clone(), name.clone(), "blocked".into()));
                        break;
                    }
                }
            }
        }
        if !stale_bad.is_empty() {
            self.propagate_blocked(stale_bad);
        }

        if let Some((lname, prev_rec)) = released_lock {
            let mut waiters: Vec<_> = self
                .all()
                .into_iter()
                .filter_map(|w| {
                    w.with_rec(|r| {
                        (r.state == "queued"
                            && r.lock.as_deref() == Some(lname.as_str())
                            && r.after.iter().all(|id| self.get(id).is_some_and(|u| u.state() == "done")))
                        .then(|| (r.created, r.id.clone(), w.clone()))
                    })
                })
                .collect();
            waiters.sort_by(|a, b| a.0.total_cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
            if let Some((_, _, first_waiter)) = waiters.first()
                && let Err(err) = self.run_lock_check(&lname, &prev_rec, &first_waiter.rec()).await
            {
                let reason = format!("lock \"{lname}\" check_command failed: {err}");
                let roots: Vec<_> = waiters
                    .into_iter()
                    .map(|(_, _, w)| {
                        let n = w.name();
                        self.mark_blocked(&w, &reason);
                        (w.id.clone(), n, "blocked".into())
                    })
                    .collect();
                self.propagate_blocked(roots);
            }
        }

        let mut queued: Vec<_> = self
            .all()
            .into_iter()
            .filter_map(|w| w.with_rec(|r| (r.state == "queued").then(|| (r.created, r.id.clone(), w.clone()))))
            .collect();
        queued.sort_by(|a, b| a.0.total_cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
        for (_, _, w) in queued {
            let r = w.rec();
            if r.state != "queued"
                || !r.after.iter().all(|id| self.get(id).is_some_and(|u| u.state() == "done"))
                || r.lock.as_deref().is_some_and(|l| self.lock_is_busy(l, Some(&w.id)))
                || self.running() >= crate::tools::MAX_RUNNING
            {
                continue;
            }
            let mut created_wt = None;
            if let Some(branch) = r.queued_worktree.as_deref() {
                let wt_at = self.state.join("worktrees").join(format!("{}-{}", w.id, r.name));
                match worktree::add(Path::new(&r.cwd), branch, r.queued_base_ref.as_deref(), &wt_at).await {
                    Ok((wt, inner)) => {
                        w.edit(|rec| {
                            rec.cwd = inner.display().to_string();
                            rec.worktree = Some(wt.clone());
                        });
                        created_wt = Some(wt);
                    }
                    Err(e) => {
                        self.mark_blocked(&w, &format!("worktree setup failed on launch: {e}"));
                        self.propagate_blocked(vec![(w.id.clone(), r.name.clone(), "blocked".into())]);
                        continue;
                    }
                }
            }
            let base_task = r.queued_task.clone().unwrap_or_else(|| r.task.clone());
            let launch_prompt = if !r.after.is_empty() && r.after_handoff {
                self.build_after_handoff(&r.after, &base_task)
            } else {
                base_task
            };
            w.set("starting", |rec| {
                rec.task = launch_prompt.clone();
                rec.lock_held = r.lock.is_some();
                rec.summary.clear();
                (rec.queued_task, rec.queued_worktree, rec.queued_base_ref) = (None, None, None);
            });
            self.summoned(&w, &launch_prompt);
            if let Err(e) = w.send(&launch_prompt, None, vec![]).await {
                self.fail_launch(&w, &e, created_wt.as_ref(), false).await;
                self.tell(&w.id, &format!("failed to start from queue: {e}"), true, Some(&format!("report:{}", w.id)));
                self.propagate_blocked(vec![(w.id.clone(), w.name(), "failed".into())]);
            }
        }
    }

    fn file(&self, w: &Worker, title: &str, project: Option<&str>, link: Option<&str>) -> Result<(), String> {
        let r = w.rec();
        let cwd = r.project_dir();
        let project = project.map(String::from).or_else(|| project_of(&format!("{cwd}/x"))).unwrap_or_else(|| {
            if Path::new(cwd) == home() {
                "home".into()
            } else {
                Path::new(cwd).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
            }
        });
        self.board.lock().unwrap().attach(&w.id, &r.name, &r.task, &project, title, link).map_err(|e| e.to_string())?;
        Ok(())
    }

    pub async fn summon(&self, s: Summon) -> Result<Arc<Worker>, String> {
        self.summon_inner(s, None, None).await
    }

    fn check_rotatable(&self, prev: &Worker, require_ended: bool) -> Result<(), String> {
        let st = prev.state();
        if require_ended {
            if !matches!(st.as_str(), "done" | "failed" | "stopped" | "interrupted" | "asking") {
                return Err(format!("{} is {st} (stop it first)", prev.name()));
            }
        } else if st == "running" || st == "starting" {
            return Err(format!(
                "{} is still {st}; wait for its turn to end (or stop it) before rotating",
                prev.name()
            ));
        } else if st == "released" {
            return Err(format!("{} is your own session; hand it back before rotating", prev.name()));
        }
        if prev.with_rec(|r| self.archive.worker(r)) {
            return Err(format!("{} is archived", prev.name()));
        }
        Ok(())
    }

    pub async fn rotate(
        &self,
        prev: &Arc<Worker>,
        task: String,
        tid: Option<String>,
        max_running: usize,
        confirmed: bool,
    ) -> Result<Arc<Worker>, String> {
        if prev.is_thread() {
            return Err("side threads cannot be rotated".into());
        }
        self.check_rotatable(prev, true)?;
        let _wt_lock = prev.worktree_lock.write().await;
        self.rotate_locked(prev, task, tid.as_deref(), max_running, confirmed, "seimei", &_wt_lock).await
    }

    async fn rotate_from_peer(
        &self,
        prev: &Arc<Worker>,
        sender: &Worker,
        msg_text: &str,
    ) -> Result<(Arc<Worker>, u32, u32), PeerRotateErr> {
        self.check_rotatable(prev, false).map_err(PeerRotateErr::Failed)?;
        let wt_lock = prev.worktree_lock.write().await;
        self.check_rotatable(prev, false).map_err(PeerRotateErr::Failed)?;
        let (hop, cap) = sender.reserve_peer_hop(self, prev).map_err(PeerRotateErr::Escalated)?;
        let sender_name = sender.name();
        let body = format!("{}\n\n{msg_text}", peer_header(&sender_name, &sender.id, hop, cap));
        match self.rotate_locked(prev, body, None, usize::MAX, true, &sender_name, &wt_lock).await {
            Ok(fresh) => Ok((fresh, hop, cap)),
            Err(e) => {
                {
                    let _g = self.peer_lock.lock().unwrap();
                    sender.edit(|r| dec_peer_turn(&mut r.peer_turns, &prev.id));
                }
                self.changed_workers();
                Err(PeerRotateErr::Failed(e))
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    async fn rotate_locked(
        &self,
        prev: &Arc<Worker>,
        task: String,
        tid: Option<&str>,
        max_running: usize,
        confirmed: bool,
        settled_by: &str,
        _wt: &tokio::sync::RwLockWriteGuard<'_, ()>,
    ) -> Result<Arc<Worker>, String> {
        self.check_rotatable(prev, false)?;
        if prev.state() == "asking" {
            prev.stop().await;
            self.emit_card(prev, "settled", "", &[("by", json!(settled_by))]);
        }
        let running = self.running();
        if running >= max_running && !confirmed {
            return Err(format!(
                "{running} shikigami are already running. Ask the user before rotating, then call again with confirmed=true."
            ));
        }
        prev.close().await;
        let rec = {
            let _g = self.peer_lock.lock().unwrap();
            prev.rec()
        };
        let active_wt = rec.worktree.clone().filter(|t| !t.removed);
        let link = tid
            .map(|t| t.trim().to_string())
            .filter(|t| !t.is_empty())
            .or_else(|| self.current(&prev.id).map(|(id, _)| id));
        let inherited = (!rec.can_message.is_empty() || !rec.peer_turns.is_empty()).then(|| InheritedComms {
            prev_id: prev.id.clone(),
            can_message: rec.can_message.clone(),
            peer_turns: rec.peer_turns.clone(),
        });
        let fresh = self
            .summon_inner(
                Summon {
                    name: rotated_name(&rec.name),
                    task,
                    cwd: rec.cwd.clone(),
                    model: rec.model.clone(),
                    effort: rec.effort.clone(),
                    context: rec.context_cap.clone(),
                    subagents: rec.subagents.clone(),
                    link: link.clone(),
                    tools: rec.tools.clone(),
                    mode: rec.mode.clone(),
                    harness: rec.harness.clone(),
                    account: rec.account.clone(),
                    quiet: rec.quiet,
                    ephemeral: rec.ephemeral && link.is_none(),
                    timeout_mins: rec.timeout_mins,
                    handoff_from: Some(prev.id.clone()),
                    role: rec.role.clone(),
                    max_peer_turns: rec.max_peer_turns,
                    ..Summon::default()
                },
                active_wt.clone(),
                inherited,
            )
            .await?;
        let cleared_peers = {
            let _g = self.peer_lock.lock().unwrap();
            let prev_rec = prev.rec();
            let had = !prev_rec.can_message.is_empty() || !prev_rec.peer_turns.is_empty();
            for peer_id in &prev_rec.can_message {
                if peer_id == &fresh.id {
                    continue;
                }
                if let Some(peer) = self.get(peer_id) {
                    peer.edit(|r| {
                        rewire_peer_list(&mut r.can_message, &prev.id, &fresh.id);
                        rewire_peer_turns(&mut r.peer_turns, &prev.id, &fresh.id);
                    });
                }
                fresh.edit(|r| {
                    if !r.can_message.contains(peer_id) {
                        r.can_message.push(peer_id.clone());
                    }
                });
            }
            if had {
                prev.edit(|r| {
                    r.can_message.clear();
                    r.peer_turns.clear();
                });
            }
            had
        };
        let transferred = active_wt.is_some();
        if let Some(wt) = active_wt {
            prev.edit(|r| {
                r.worktree = None;
                r.cwd = wt.repo;
            });
        }
        if cleared_peers || transferred {
            self.changed_workers();
        }
        let _ = self.set_archived(prev, true);
        Ok(fresh)
    }

    fn link_peers(&self, w: &Arc<Worker>, peer_ids: &[String], replacing: Option<&str>) -> (bool, Vec<Arc<Worker>>) {
        let _g = self.peer_lock.lock().unwrap();
        let (mut touched, mut newly_linked) = (false, vec![]);
        for peer_id in peer_ids {
            let Some(peer) = self.get(peer_id) else { continue };
            let was_empty = peer.edit(|r| {
                let empty = r.can_message.is_empty();
                match replacing {
                    Some(old) => {
                        rewire_peer_list(&mut r.can_message, old, &w.id);
                        rewire_peer_turns(&mut r.peer_turns, old, &w.id);
                    }
                    None => {
                        if !r.can_message.contains(&w.id) {
                            r.can_message.push(w.id.clone());
                        }
                    }
                }
                empty
            });
            touched = true;
            if was_empty && replacing.is_none() {
                peer.tools_stale.store(true, Ordering::SeqCst);
                newly_linked.push(peer);
            }
        }
        (touched, newly_linked)
    }

    fn unlink_peers(&self, w: &Arc<Worker>, peer_ids: &[String], replacing: Option<&str>, clear_new: bool) {
        let _g = self.peer_lock.lock().unwrap();
        for peer_id in peer_ids {
            let Some(peer) = self.get(peer_id) else { continue };
            let now_empty = peer.edit(|r| {
                match replacing {
                    Some(old) => {
                        rewire_peer_list(&mut r.can_message, &w.id, old);
                        rewire_peer_turns(&mut r.peer_turns, &w.id, old);
                    }
                    None => {
                        r.can_message.retain(|id| id != &w.id);
                        r.peer_turns.remove(&w.id);
                    }
                }
                r.can_message.is_empty()
            });
            if now_empty && replacing.is_none() {
                peer.tools_stale.store(false, Ordering::SeqCst);
            }
        }
        if clear_new {
            w.edit(|r| {
                r.can_message.clear();
                r.peer_turns.clear();
            });
        }
    }

    fn validate_linked_worker(&self, key: &str, for_after: bool) -> Result<String, String> {
        let w = self.find(key).ok_or_else(|| {
            format!("no shikigami \"{key}\" {}", if for_after { "for after dependency" } else { "to link" })
        })?;
        if w.is_thread() {
            return Err(format!("cannot {} side thread \"{key}\"", if for_after { "depend on" } else { "link" }));
        }
        w.with_rec(|r| {
            if !for_after && self.archive.worker(r) {
                Err(format!("cannot link archived shikigami \"{}\"", r.name))
            } else if r.state == "released" {
                Err(format!(
                    "cannot {} released shikigami \"{}\"",
                    if for_after { "depend on" } else { "link" },
                    r.name
                ))
            } else if for_after && matches!(r.state.as_str(), "failed" | "stopped" | "interrupted" | "blocked") {
                Err(format!("cannot depend on {} ({}): already {}", r.name, w.id, r.state))
            } else {
                Ok(w.id.clone())
            }
        })
    }

    async fn summon_inner(
        &self,
        s: Summon,
        existing_wt: Option<Worktree>,
        inherited_comms: Option<InheritedComms>,
    ) -> Result<Arc<Worker>, String> {
        let name = slug(&s.name);
        if let Some(m) = s.mode.as_deref().filter(|m| !crate::permissions::within(m, &self.mode)) {
            return Err(format!(
                "mode {m} lets through more than the shikigami mode set in config ({}); only the user can raise it, on the Agents page",
                self.mode
            ));
        }
        let raw = PathBuf::from(expand(if s.cwd.is_empty() { "~" } else { &s.cwd }));
        let path = std::fs::canonicalize(&raw).unwrap_or(raw);
        if !path.is_dir() {
            return Err(format!("no such folder: {}", path.display()));
        }
        if s.effort.as_deref().is_some_and(|e| !EFFORTS.contains(&e)) {
            return Err(format!("effort is one of {}", EFFORTS.join(", ")));
        }
        let contexts = crate::plan::get().contexts();
        if !contexts.contains(&s.context.as_str()) {
            return Err(format!("context is one of {}", contexts.join(", ")));
        }
        if s.ephemeral && s.link.is_some() {
            return Err("ephemeral shikigami cannot be linked to a task_id".into());
        }
        if let Some(link) = &s.link
            && !self.board.lock().unwrap().knows(link)
        {
            return Err(format!("no task {link} on the board"));
        }
        let unknown = self.plugins.unknown(&s.tools);
        if !unknown.is_empty() {
            let names = self.plugins.names();
            return Err(format!(
                "no such tool group: {} (enabled: {})",
                unknown.join(", "),
                if names.is_empty() { "none".into() } else { names.join(", ") }
            ));
        }
        let harness = s
            .harness
            .as_deref()
            .map(crate::harness::canonical_id)
            .filter(|h| !h.is_empty())
            .or_else(|| self.default_harness())
            .filter(|h| !crate::harness::is_builtin(h));
        let reg = self.registry();
        let entry = match harness {
            Some(h) => reg.get(h).ok_or_else(|| {
                let agents: Vec<&str> = self.agents.get().into_iter().flatten().map(|(k, _)| k.as_str()).collect();
                format!(
                    "harness is {} or an agent from config [agents] ({})",
                    harness::KIND,
                    if agents.is_empty() { "none in config".into() } else { agents.join(", ") }
                )
            })?,
            None => reg.get(harness::KIND).expect("builtin harness"),
        };
        let model = entry.resolve_model((!s.model.is_empty()).then_some(s.model.as_str()))?;
        let board_title = title_of(&s.task, &name);
        let task_prompt = match s.handoff_from.as_deref().map(str::trim).filter(|k| !k.is_empty()) {
            None => s.task.clone(),
            Some(from_key) => format!("{}\n\n---\n\n{}", self.handoff_block_for(from_key, true)?, s.task),
        };
        let (timeout_mins, at) = (s.timeout_mins.filter(|&m| m >= 1), now());
        let timeout_at = timeout_mins.map(|m| at + f64::from(m) * timeout_unit_secs());
        let subagents = if !s.subagents.is_empty() {
            s.subagents.clone()
        } else if harness.is_some() {
            String::new()
        } else {
            crate::plan::get().quick.clone()
        };
        let role = match s.role.as_deref().map(str::trim).filter(|r| !r.is_empty()) {
            None => None,
            Some(r @ ("build" | "gate")) => Some(r.into()),
            Some(r) => return Err(format!("role is build or gate, not {r}")),
        };
        let max_peer_turns = match s.max_peer_turns {
            None => None,
            Some(n) if (1..=HARD_MAX_PEER_TURNS).contains(&n) => Some(n),
            Some(_) => return Err(format!("max_peer_turns must be between 1 and {HARD_MAX_PEER_TURNS}")),
        };
        let (replacing_peer_id, peer_ids, peer_turns) = match inherited_comms {
            Some(c) => (Some(c.prev_id), c.can_message, c.peer_turns),
            None => {
                let mut ids = vec![];
                for key in s.can_message.iter().map(|k| k.trim()).filter(|k| !k.is_empty()) {
                    let id = self.validate_linked_worker(key, false)?;
                    if !ids.contains(&id) {
                        ids.push(id);
                    }
                }
                (None, ids, BTreeMap::new())
            }
        };
        let lock = match s.lock.as_deref().map(str::trim).filter(|l| !l.is_empty()) {
            None => None,
            Some(l) if l.chars().count() > 64 || l.chars().any(|c| c.is_control()) => {
                return Err("lock must be 64 characters or fewer without control characters".into());
            }
            Some(l) => Some(l.into()),
        };
        let mut after_ids = Vec::new();
        for key in s.after.iter().map(|k| k.trim()).filter(|k| !k.is_empty()) {
            let id = self.validate_linked_worker(key, true)?;
            if !after_ids.contains(&id) {
                after_ids.push(id);
            }
        }
        let after_handoff = s.after_handoff.unwrap_or(true);
        let sched = self.sched_lock.lock().await;
        let deps_done = after_ids.iter().all(|id| self.get(id).is_some_and(|u| u.state() == "done"));
        let lock_busy = lock.as_deref().is_some_and(|l| {
            self.lock_is_busy(l, None)
                || self
                    .workers
                    .lock()
                    .unwrap()
                    .iter()
                    .any(|w| w.with_rec(|r| r.state == "queued" && r.lock.as_deref() == Some(l)))
        });
        let should_queue = !deps_done || lock_busy;
        let (id, created_new_wt) = (hex(&random_bytes(4)), existing_wt.is_none() && !should_queue);
        let (base_ref, wt_branch) = (
            s.base_ref.as_deref().map(str::trim).filter(|b| !b.is_empty()),
            s.worktree.as_deref().map(str::trim).filter(|b| !b.is_empty()),
        );
        if wt_branch.is_none() && base_ref.is_some() {
            return Err("base_ref requires worktree".into());
        }
        let (cwd, tree, queued_worktree, queued_base_ref) = match (existing_wt, wt_branch) {
            (Some(wt), _) => (path.display().to_string(), Some(wt), None, None),
            (None, Some(branch)) if should_queue => {
                worktree::validate_add(&path, branch, base_ref).await?;
                (path.display().to_string(), None, Some(branch.into()), base_ref.map(String::from))
            }
            (None, Some(branch)) => {
                let (wt, inner) =
                    worktree::add(&path, branch, base_ref, &self.state.join("worktrees").join(format!("{id}-{name}")))
                        .await?;
                (inner.display().to_string(), Some(wt), None, None)
            }
            (None, None) => (path.display().to_string(), None, None, None),
        };
        let mut tools = vec![];
        for t in &s.tools {
            if !tools.contains(t) {
                tools.push(t.clone());
            }
        }
        let launch_prompt = if !should_queue && !after_ids.is_empty() && after_handoff {
            self.build_after_handoff(&after_ids, &task_prompt)
        } else {
            task_prompt.clone()
        };
        let queued_summary = if should_queue {
            let mut reasons = Vec::new();
            if !deps_done {
                let pending: Vec<String> = after_ids
                    .iter()
                    .filter_map(|uid| self.get(uid))
                    .filter(|u| u.state() != "done")
                    .map(|u| u.name())
                    .collect();
                if !pending.is_empty() {
                    reasons.push(format!("after {}", pending.join(", ")));
                }
            }
            if lock_busy && let Some(l) = &lock {
                reasons.push(format!("lock \"{l}\""));
            }
            format!("Queued ({})", reasons.join("; "))
        } else {
            String::new()
        };
        let rec = Record {
            id,
            name: name.clone(),
            task: launch_prompt.clone(),
            cwd,
            model,
            effort: s.effort.clone(),
            context_cap: s.context.clone(),
            subagents,
            session_id: uuid4(),
            state: if should_queue { "queued".into() } else { "starting".into() },
            created: at,
            updated: at,
            summary: queued_summary,
            mode: s.mode.clone(),
            quiet: s.quiet,
            ephemeral: s.ephemeral,
            timeout_mins,
            timeout_at,
            role,
            can_message: peer_ids.clone(),
            max_peer_turns,
            peer_turns,
            harness: harness.map(String::from),
            account: s.account.as_deref().map(str::trim).filter(|a| !a.is_empty()).map(String::from),
            tools,
            worktree: tree.clone(),
            lock: lock.clone(),
            lock_held: !should_queue && lock.is_some(),
            after: after_ids,
            after_handoff,
            blocked_reason: None,
            queued_task: should_queue.then_some(task_prompt),
            queued_worktree,
            queued_base_ref,
            ..Record::default()
        };
        let w = match self.add_worker(rec) {
            Ok(w) => w,
            Err(e) => {
                if created_new_wt && let Some(wt) = &tree {
                    let _ = worktree::remove(wt, true).await;
                }
                return Err(e);
            }
        };
        let (touched_peers, newly_linked_peers) = self.link_peers(&w, &peer_ids, replacing_peer_id.as_deref());
        if touched_peers {
            self.changed_workers();
        }
        if !s.ephemeral
            && let Err(e) = self.file(&w, &board_title, s.project.as_deref(), s.link.as_deref())
        {
            self.unlink_peers(&w, &peer_ids, replacing_peer_id.as_deref(), false);
            self.workers.lock().unwrap().retain(|x| x.id != w.id);
            let _ = std::fs::remove_file(self.dir.join(format!("{}.jsonl", w.id)));
            if touched_peers {
                self.changed_workers();
            }
            if created_new_wt && let Some(wt) = &tree {
                let _ = worktree::remove(wt, true).await;
            }
            return Err(e);
        }
        for peer in &newly_linked_peers {
            self.warm_remove(&peer.id);
            if !ACTIVE.contains(&peer.state().as_str()) {
                peer.evict_idle().await;
            }
        }
        drop(sched);
        if should_queue {
            self.changed_workers();
            let r = w.rec();
            self.emit_card(
                &w,
                "queued",
                &r.summary,
                &[("cwd", json!(r.cwd)), ("model", json!(r.model)), ("lock", json!(r.lock)), ("after", json!(r.after))],
            );
            return Ok(w);
        }
        self.summoned(&w, &launch_prompt);
        if let Err(e) = w.send(&launch_prompt, None, vec![]).await {
            self.unlink_peers(&w, &peer_ids, replacing_peer_id.as_deref(), true);
            if touched_peers {
                self.changed_workers();
            }
            self.fail_launch(&w, &e, created_new_wt.then_some(tree.as_ref()).flatten(), !created_new_wt).await;
            self.schedule_after_end(&w.id, "failed");
            return Err(e);
        }
        Ok(w)
    }

    fn summoned(&self, w: &Worker, text: &str) {
        let r = w.rec();
        self.emit_card(
            w,
            "summoned",
            text,
            &[
                ("cwd", json!(r.cwd)),
                ("model", json!(r.model)),
                ("effort", json!(r.effort)),
                ("context_cap", json!(r.context_cap)),
                ("subagents", json!(r.subagents)),
            ],
        );
    }

    fn add_worker(&self, rec: Record) -> Result<Arc<Worker>, String> {
        let log = EventLog::open(&self.dir.join(format!("{}.jsonl", rec.id))).map_err(|e| e.to_string())?;
        let w = Worker::new(rec, log, self.me.clone());
        self.workers.lock().unwrap().push(w.clone());
        Ok(w)
    }

    pub fn terminal_argv(&self, on: Option<&str>, name: &str, session_id: &str) -> Result<Vec<String>, String> {
        let argv = match on.map(crate::harness::canonical_id).filter(|h| !crate::harness::is_builtin(h)) {
            None => harness::resume_argv(session_id.into()),
            Some(h) => self
                .agent(h)
                .and_then(|a| crate::agy::resume_argv(&a, session_id))
                .ok_or_else(|| format!("{name} runs on the ACP agent {h}, which cannot open in a terminal"))?,
        };
        Ok(self.plugins.wrap(name, argv))
    }

    pub fn resume_argv(&self, w: &Worker) -> Result<Vec<String>, String> {
        let (name, sid) = w.with_rec(|r| (r.name.clone(), r.session_id.clone()));
        self.terminal_argv(w.agent().as_deref(), &name, &sid)
    }

    async fn open_terminal(&self, w: &Worker, title: &str, extra: &[&str]) -> Result<Option<Value>, String> {
        self.open_argv(self.resume_argv(w)?, &w.with_rec(|r| r.cwd.clone()), title, extra).await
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
        argv.extend(extra.iter().map(|a| a.to_string()));
        let words: Vec<String> = argv.iter().map(|a| sh_quote(a)).collect();
        let term = self.terminal.replace("{cwd}", &sh_quote(cwd)).replace("{title}", &sh_quote(title));
        let cmd = format!("{term} {}", words.join(" "));
        match self.plugins.windows() {
            Some(d) => d.spawn(&cmd, false).await,
            None => spawn_detached(&cmd).map(Some),
        }
    }

    pub async fn adopt_start(&self, a: &Adoption) -> Result<(Arc<Worker>, Option<Record>), String> {
        let (w, before) = match self.released(&a.session_id, &a.cwd) {
            Some(w) => {
                let r = w.rec();
                let or = |new: &str, old: &str| if new.is_empty() { old } else { new }.to_string();
                w.edit(|rec| {
                    rec.session_id = a.session_id.clone();
                    rec.model = or(&a.model, &r.model);
                    rec.effort = a.effort.clone().filter(|e| !e.is_empty()).or(r.effort.clone());
                    rec.context_cap = or(&a.context, &r.context_cap);
                    rec.started = true;
                    rec.released = None;
                    rec.server_window = Value::Null;
                    rec.adopted = Some(a.origin.clone());
                    rec.question = None;
                });
                w.set("starting", |r| r.summary.clear());
                (w, Some(r))
            }
            None => {
                let at = now();
                let rec = Record {
                    id: hex(&random_bytes(4)),
                    name: slug(&a.name),
                    task: format!("You handed off your session \"{}\"", a.origin),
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
                    adopted: Some(a.origin.clone()),
                    harness: a.harness.clone(),
                    ..Record::default()
                };
                (self.add_worker(rec)?, None)
            }
        };
        match w.start().await {
            Ok(true) => Ok((w, before)),
            Ok(false) => {
                self.adopt_undo(&w, before).await;
                Err("its shikigami's process exited as it started".into())
            }
            Err(e) => {
                self.adopt_undo(&w, before).await;
                Err(format!("its shikigami did not start ({e})"))
            }
        }
    }

    pub async fn adopt_undo(&self, w: &Arc<Worker>, before: Option<Record>) {
        w.let_go().await;
        self.plugins.forget(&w.name(), Some(&w.id));
        match before {
            None => self.workers.lock().unwrap().retain(|x| x.id != w.id),
            Some(r) => *w.rec.lock().unwrap() = r,
        }
        self.changed_workers();
    }

    pub async fn adopt_go(
        &self,
        w: &Arc<Worker>,
        before: Option<Record>,
        a: &Adoption,
        first: &str,
    ) -> Result<(), String> {
        let (task, cwd) = w.with_rec(|r| (r.task.clone(), r.cwd.clone()));
        let first =
            if before.is_none() && w.agent().is_some() { format!("{}\n{first}", w.prompt()) } else { first.into() };
        match before {
            None => {
                if self.file(w, &a.origin, a.project.as_deref(), a.link.as_deref()).is_err() {
                    self.file(w, &a.origin, a.project.as_deref(), None)?;
                }
                self.summoned(w, &task);
            }
            Some(old) => {
                if let Some(path) = transcript(&a.session_id, &cwd) {
                    let start = old
                        .released
                        .filter(|g| g.path.as_deref() == Some(&path.display().to_string()))
                        .map(|g| g.offset);
                    let tl =
                        tokio::task::spawn_blocking(move || sessions::timeline(&path, Some(start.unwrap_or(0)), 400))
                            .await
                            .unwrap_or_else(|_| json!({"events": []}));
                    let evs = tl["events"].as_array().cloned().unwrap_or_default();
                    if !evs.is_empty() {
                        w.add(json!({"type": "system", "text": format!("In your session \"{}\" on the server:", a.origin)}));
                        for mut ev in evs {
                            if let Some(o) = ev.as_object_mut() {
                                o.shift_remove("id");
                                o.shift_remove("t");
                            }
                            w.add(ev);
                        }
                    }
                }
                let cur = self.board.lock().unwrap().current(&w.id).map(|t| t.id.clone());
                let link = a.link.clone().or_else(|| cur.clone());
                if self.file(w, &a.origin, a.project.as_deref(), link.as_deref()).is_err() {
                    self.file(w, &a.origin, a.project.as_deref(), cur.as_deref())?;
                }
                self.summoned(w, "You handed it off");
            }
        }
        w.send(&first, None, vec![]).await
    }

    pub fn released(&self, session_id: &str, cwd: &str) -> Option<Arc<Worker>> {
        let cur = transcript(session_id, cwd);
        self.all().into_iter().find(|w| {
            w.with_rec(|r| {
                r.state == "released"
                    && (r.session_id == session_id || (cur.is_some() && transcript(&r.session_id, &r.cwd) == cur))
            })
        })
    }

    pub fn startup(self: &Arc<Self>) -> Vec<String> {
        let at = now();
        for w in self.threads() {
            if stoppable(&w.state()) {
                w.log.close_open_tools("Interrupted by a restart");
                w.add(json!({"type": "system", "text": "Interrupted by a restart"}));
                w.set("idle", |_| {});
            }
        }
        let mut resumed = vec![];
        for w in self.all() {
            if !matches!(w.state().as_str(), "running" | "starting") {
                continue;
            }
            w.log.close_open_tools("Interrupted by a restart");
            let mut recent: Vec<f64> =
                w.with_rec(|r| r.resumes.iter().copied().filter(|t| at - t < RESUME_WINDOW).collect());
            if recent.len() >= RESUME_CAP {
                self.plugins.forget(&w.name(), Some(&w.id));
                w.set("interrupted", |r| r.summary = "Interrupted by a restart".into());
                self.report(&w, "interrupted", "");
                continue;
            }
            recent.push(at);
            w.edit(|r| r.resumes = recent);
            resumed.push(w);
        }
        let names = resumed.iter().map(|w| w.name()).collect();
        if !resumed.is_empty() {
            tokio::spawn(self.clone().resume_all(resumed));
        }
        if self.workers.lock().unwrap().iter().any(|w| w.state() == "queued") {
            tokio::spawn(self.clone().process_queues(None, None));
        }
        names
    }

    async fn resume_all(self: Arc<Self>, ws: Vec<Arc<Worker>>) {
        let tasks: Vec<_> = ws.iter().map(|w| tokio::spawn(self.clone().resume(w.clone()))).collect();
        let mut names = vec![];
        for (w, t) in ws.iter().zip(tasks) {
            if t.await.unwrap_or(false) {
                names.push(w.name());
            }
        }
        if !names.is_empty() {
            let names = names.join(", ");
            let _ = self.events.add(json!({"type": "system", "text": format!("Resumed after the restart: {names}")}));
            self.notify(
                &format!("seimei restarted; resumed shikigami {names} (told to check their state first)"),
                false,
                None,
            );
        }
    }

    async fn resume(self: Arc<Self>, w: Arc<Worker>) -> bool {
        let (started, task) = w.with_rec(|r| (r.started, r.task.clone()));
        let sent = if started {
            crate::deploys::settled(&self.state, Duration::from_secs(30)).await;
            let said = crate::deploys::note(&self.state);
            let text = if said.is_empty() { RESUME.into() } else { format!("{RESUME}. {said}") };
            w.send(&text, None, vec![]).await
        } else {
            w.send(&task, Some(&format!("(its task again: {} restarted before it began)", self.brand())), vec![]).await
        };
        match sent {
            Ok(()) => true,
            Err(e) => {
                eprintln!("seimei: resuming {} failed: {e}", w.name());
                self.plugins.forget(&w.name(), Some(&w.id));
                w.set("interrupted", |r| r.summary = "Interrupted by a restart".into());
                self.report(&w, "interrupted", "");
                false
            }
        }
    }
}

fn load_archive_records(path: &Path, hot_ids: &HashSet<String>) -> Vec<Record> {
    use std::io::{BufRead, BufReader};
    let Ok(file) = std::fs::File::open(path) else { return Vec::new() };
    let mut by_id = HashMap::new();
    for line in BufReader::new(file).lines().map_while(Result::ok) {
        let t = line.trim();
        if !t.is_empty()
            && let Ok(v) = serde_json::from_str::<Value>(t)
            && let Ok(rec) = Record::parse(v)
            && !rec.id.is_empty()
            && !hot_ids.contains(&rec.id)
        {
            by_id.insert(rec.id.clone(), rec);
        }
    }
    by_id.into_values().collect()
}

fn load_records(state: &Path, kind: &str, cold: impl Fn(&Record) -> bool) -> std::io::Result<Vec<(Record, EventLog)>> {
    let dir = state.join(kind);
    std::fs::create_dir_all(&dir)?;
    let path = state.join(format!("{kind}.json"));
    let mut out = vec![];
    for v in read_state(&path).and_then(|v| v.as_array().cloned()).unwrap_or_default() {
        let rec = match Record::parse(v) {
            Ok(r) => r,
            Err(e) => {
                eprintln!("seimei: skipping a record in {kind}.json (a copy is in {kind}.json.bad): {e}");
                let _ = std::fs::copy(&path, state.join(format!("{kind}.json.bad")));
                continue;
            }
        };
        if !rec.id.is_empty() {
            let log_path = dir.join(format!("{}.jsonl", rec.id));
            let log = if cold(&rec) { EventLog::open_cold(&log_path)? } else { EventLog::open(&log_path)? };
            out.push((rec, log));
        }
    }
    Ok(out)
}

fn is_false(b: &bool) -> bool {
    !b
}
fn is_zero_u64(n: &u64) -> bool {
    *n == 0
}

fn dec_peer_turn(turns: &mut BTreeMap<String, u32>, peer_id: &str) {
    if let Some(n) = turns.get_mut(peer_id) {
        if *n <= 1 {
            turns.remove(peer_id);
        } else {
            *n -= 1;
        }
    }
}

fn rewire_peer_list(list: &mut Vec<String>, old_id: &str, new_id: &str) {
    let mut next = vec![];
    for id in list.iter() {
        let m = if id == old_id { new_id } else { id.as_str() };
        if !next.iter().any(|x: &String| x == m) {
            next.push(m.into());
        }
    }
    if !next.iter().any(|x| x == new_id) {
        next.push(new_id.into());
    }
    *list = next;
}

fn rewire_peer_turns(turns: &mut BTreeMap<String, u32>, old_id: &str, new_id: &str) {
    if let Some(count) = turns.remove(old_id) {
        let entry = turns.entry(new_id.into()).or_insert(0);
        *entry = entry.saturating_add(count);
    }
}

pub fn peer_cap(a: &Record, b: &Record) -> u32 {
    match (a.max_peer_turns, b.max_peer_turns) {
        (Some(x), Some(y)) => x.min(y),
        (Some(x), None) | (None, Some(x)) => x,
        (None, None) => DEFAULT_MAX_PEER_TURNS,
    }
    .clamp(1, HARD_MAX_PEER_TURNS)
}

fn open_card(open: &mut BTreeMap<u64, String>, seq: u64, text: Option<String>) -> Option<Option<String>> {
    let before = open.last_key_value().map(|(_, t)| t.clone());
    match text {
        Some(t) => open.insert(seq, t),
        None => open.remove(&seq),
    };
    let now = open.last_key_value().map(|(_, t)| t.clone());
    (now != before).then_some(now)
}

pub(crate) fn retitle(path: &Path, session_id: &str, title: &str) -> std::io::Result<()> {
    use std::io::{Read, Seek, SeekFrom, Write};
    let line = json!({"type": "custom-title", "customTitle": title, "sessionId": session_id});
    let mut f = std::fs::OpenOptions::new().read(true).append(true).open(path)?;
    let mut last = *b"\n";
    if f.metadata()?.len() > 0 {
        f.seek(SeekFrom::End(-1))?;
        f.read_exact(&mut last)?;
    }
    writeln!(f, "{}{line}", if last[0] == b'\n' { "" } else { "\n" })
}

#[cfg(test)]
mod tests {
    use super::*;

    struct TestPool {
        dir: PathBuf,
        pool: Arc<Pool>,
        events: Arc<EventLog>,
        plugins: Arc<Plugins>,
        approvals: Arc<Approvals>,
    }

    impl TestPool {
        fn open_in(dir: PathBuf, mode: &str, terminal: &str, http_base: Option<&str>) -> Self {
            std::fs::create_dir_all(&dir).unwrap();
            let events = Arc::new(EventLog::open(&dir.join("events.jsonl")).unwrap());
            let board = Arc::new(Mutex::new(Board::open(&dir.join("tasks.json"), Some(events.clone()))));
            let usage = Arc::new(Usage::new(&dir, Some(events.clone())));
            let approvals = Arc::new(Approvals::new(events.clone()));
            let audit = Arc::new(Audit::new(&dir));
            let plugins = Arc::new(Plugins::load(&toml::Table::new(), &dir, &[]));
            if let Some(base) = http_base {
                plugins.set_http_base(base.into());
            }
            let parts = Parts {
                events: events.clone(),
                board,
                usage,
                approvals: approvals.clone(),
                audit,
                terminal: terminal.into(),
                plugins: plugins.clone(),
            };
            let pool = Pool::new(&dir, mode, "test", parts).unwrap();
            Self { dir, pool, events, plugins, approvals }
        }

        fn new(tag: &str, workers: &[Value]) -> Self {
            Self::with_opts(tag, workers, &[], "default", "xterm", None)
        }

        fn with_opts(
            tag: &str,
            workers: &[Value],
            threads: &[Value],
            mode: &str,
            terminal: &str,
            http_base: Option<&str>,
        ) -> Self {
            let dir = std::env::temp_dir().join(format!("seimei-w-{tag}-{}", uuid4()));
            std::fs::create_dir_all(&dir).unwrap();
            if !workers.is_empty() {
                std::fs::write(dir.join("workers.json"), Value::Array(workers.to_vec()).to_string()).unwrap();
            }
            if !threads.is_empty() {
                std::fs::write(dir.join("threads.json"), Value::Array(threads.to_vec()).to_string()).unwrap();
            }
            Self::open_in(dir, mode, terminal, http_base)
        }

        fn token(&self, name: &str, id: &str) -> String {
            self.plugins.own_server(name, Some(id))["headers"]["Authorization"]
                .as_str()
                .unwrap()
                .strip_prefix("Bearer ")
                .unwrap()
                .to_string()
        }
    }

    impl Drop for TestPool {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    fn wrec(id: &str, name: &str, state: &str, cwd: &str) -> Value {
        json!({"id": id, "name": name, "state": state, "task": "work", "cwd": cwd, "model": "sonnet",
            "context_cap": "256k", "session_id": format!("s-{id}"), "started": true, "created": now(), "updated": now()})
    }

    fn trec(id: &str, name: &str, cwd: &str) -> Value {
        json!({"id": id, "name": name, "state": "idle", "task": "q", "cwd": cwd, "model": "sonnet",
            "session_id": format!("s-{id}"), "thread": {"parent": "seimei"}, "created": now(), "updated": now()})
    }

    #[test]
    fn a_released_session_is_retitled_in_its_transcript() {
        let dir = std::env::temp_dir().join(format!("seimei-retitle-{}", uuid4()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("s1.jsonl");
        std::fs::write(&path, "{\"type\":\"custom-title\",\"customTitle\":\"shikigami cleanup\"}\n{\"cut\":").unwrap();
        retitle(&path, "s1", "cleanup").unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        let last: Value = serde_json::from_str(text.lines().last().unwrap()).unwrap();
        assert_eq!(last, json!({"type": "custom-title", "customTitle": "cleanup", "sessionId": "s1"}));
        assert_eq!(text.lines().count(), 3, "the cut line stays apart");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn side_registers_root_pid_on_spawned() {
        let mut r = wrec("w1", "acp-worker", "starting", "/tmp");
        r["started"] = json!(false);
        let tp = TestPool::new("spawned", &[r]);
        let w = tp.pool.get("w1").unwrap();
        let _ = tp.plugins.own_server(&w.name(), Some(&w.id));
        let pid = std::process::id();
        assert!(!tp.plugins.root_holds(&w.name(), Some(&w.id), pid));
        Side { w: w.clone() }.spawned(pid);
        assert!(tp.plugins.root_holds(&w.name(), Some(&w.id), pid));
    }

    #[test]
    fn the_newest_open_card_is_shown() {
        let mut open = BTreeMap::new();
        assert_eq!(open_card(&mut open, 1, Some("a".into())), Some(Some("a".into())));
        assert_eq!(open_card(&mut open, 2, Some("b".into())), Some(Some("b".into())));
        assert_eq!(open_card(&mut open, 1, None), None);
        assert_eq!(open_card(&mut open, 2, None), Some(None));
        open_card(&mut open, 4, Some("d".into()));
        assert_eq!(open_card(&mut open, 3, Some("c".into())), None);
        assert_eq!(open_card(&mut open, 4, None), Some(Some("c".into())));
    }

    #[tokio::test]
    async fn startup_resumes_starting_workers() {
        let mut r = wrec("w1", "booter", "starting", "/tmp");
        r["started"] = json!(false);
        let tp = TestPool::new("startup", &[r]);
        assert_eq!(tp.pool.startup(), vec!["booter".to_string()]);
    }

    #[tokio::test]
    async fn quiet_worker_persists_and_suppresses_wakeups() {
        let mut r1 = wrec("w1", "hushed", "running", "/tmp");
        r1["quiet"] = json!(true);
        let tp = TestPool::new("quiet", &[r1, wrec("w2", "legacy", "done", "/tmp")]);
        let (pool, events) = (&tp.pool, &tp.events);
        let (w, legacy) = (pool.get("w1").unwrap(), pool.get("w2").unwrap());
        assert!(w.rec().quiet && !legacy.rec().quiet);
        assert_eq!((&pool.info(&w.rec())["quiet"], &pool.info(&legacy.rec())["quiet"]), (&json!(true), &json!(false)));

        for (ev, msg) in [("done", "finished work"), ("failed", "hit error"), ("asking", "which option?")] {
            pool.batch.lock().unwrap().clear();
            pool.report(&w, ev, msg);
            let outs = flushed(&pool.batch.lock().unwrap());
            assert!(!outs.is_empty() && outs.iter().all(|o| matches!(o, Out::Note(_, _))), "{ev}: {outs:?}");
        }
        let logged: Vec<String> = events
            .after(0)
            .into_iter()
            .filter(|e| e["type"] == "worker" && e["worker"] == "w1")
            .map(|e| e["event"].as_str().unwrap_or("").to_string())
            .collect();
        assert_eq!(logged, vec!["done", "failed", "asking"]);

        assert_eq!(w.tune(None, None, Some(false), "seimei").await.unwrap(), vec!["wakeups unmuted"]);
        assert!(!w.rec().quiet && pool.info(&w.rec())["quiet"] == false);
        pool.batch.lock().unwrap().clear();
        pool.report(&w, "done", "now loud");
        assert!(flushed(&pool.batch.lock().unwrap()).iter().any(|o| matches!(o, Out::Wake(_))));

        w.set("done", |_| {});
        assert_eq!(w.tune(None, None, Some(true), "the user").await.unwrap(), vec!["wakeups muted"]);
        pool.flush_saves();
        let reloaded = TestPool::open_in(tp.dir.clone(), "default", "xterm", None);
        assert!(reloaded.pool.get("w1").unwrap().rec().quiet);
        std::mem::forget(reloaded);
    }

    #[tokio::test]
    async fn worker_token_survives_close_and_forgets_on_archive_or_release() {
        let tp = TestPool::with_opts(
            "tok",
            &[wrec("w1", "stable", "done", "/tmp")],
            &[],
            "default",
            "/bin/true",
            Some("http://127.0.0.1:8417"),
        );
        let (pool, plugins, approvals) = (&tp.pool, &tp.plugins, &tp.approvals);
        let w = pool.get("w1").unwrap();
        let tok1 = tp.token(&w.name(), &w.id);
        let pid = std::process::id();
        plugins.root(&w.name(), Some(&w.id), Some(pid));
        assert!(plugins.root_holds(&w.name(), Some(&w.id), pid));

        let mut sess = Session::new(w.clone());
        sess.close().await;
        assert!(!plugins.root_holds(&w.name(), Some(&w.id), pid) && tp.token(&w.name(), &w.id) == tok1);
        let ping = |tok: &str, id: u64| {
            let tok = tok.to_string();
            async move {
                plugins
                    .handle_http_mcp("shikigami", &tok, json!({"jsonrpc":"2.0","id":id,"method":"ping"}), approvals)
                    .await
            }
        };
        assert!(ping(&tok1, 1).await.is_ok());

        pool.set_archived(&w, true).unwrap();
        assert_eq!(ping(&tok1, 2).await, Err(crate::plugins::McpError::Unauthorized));

        let tok2 = tp.token(&w.name(), &w.id);
        assert_ne!(tok2, tok1);
        w.release().await.unwrap();
        assert_eq!(ping(&tok2, 3).await, Err(crate::plugins::McpError::Unauthorized));
    }

    #[tokio::test]
    async fn bundled_watch_suppresses_intermediate_end_wakeups_not_questions() {
        let tp =
            TestPool::new("bundled", &[wrec("w1", "alpha", "running", "/tmp"), wrec("w2", "beta", "running", "/tmp")]);
        let (dir, pool) = (&tp.dir, &tp.pool);
        let push = crate::push::Push::new(
            tp.events.clone(),
            None,
            crate::push::Fcm::new(dir.join("fcm.json")),
            crate::push::WebPush::new(dir.join("vapid.pem"), "http://localhost"),
        );
        let watches = Arc::new(crate::watches::Watches::new(&dir.join("watches.json"), push, Box::new(|_| {})));
        watches
            .add(crate::watches::NewRule {
                trigger: "shikigami_all_done".into(),
                target: "alpha,beta".into(),
                note: "combine".into(),
                level: "normal".into(),
                hours: 24.0,
                shikigami: vec![
                    ("w1".into(), "alpha".into(), "running".into()),
                    ("w2".into(), "beta".into(), "running".into()),
                ],
                bundle: true,
                ..Default::default()
            })
            .unwrap();
        let _ = pool.watches.set(watches);
        let w1 = pool.get("w1").unwrap();
        for (ev, msg) in [("done", "alpha done"), ("failed", "alpha failed")] {
            pool.batch.lock().unwrap().clear();
            pool.report(&w1, ev, msg);
            assert!(flushed(&pool.batch.lock().unwrap()).iter().all(|o| matches!(o, Out::Note(_, _))));
        }
        pool.batch.lock().unwrap().clear();
        pool.report(&w1, "asking", "Need input?");
        assert!(flushed(&pool.batch.lock().unwrap()).iter().any(|o| matches!(o, Out::Wake(_))));
    }

    #[test]
    fn warm_pool_lru_keeps_newest_three_and_evicts_oldest() {
        let mut pool = WarmPool::default();
        for w in ["w1", "w2", "w3", "w1"] {
            assert!(pool.touch(w, WARM_IDLE_CAP).is_empty());
        }
        assert_eq!(pool.touch("w4", WARM_IDLE_CAP), vec!["w2"]);
        pool.remove("w3");
        assert!(pool.touch("w5", WARM_IDLE_CAP).is_empty());
        assert_eq!(pool.touch("w6", WARM_IDLE_CAP), vec!["w1"]);
    }

    #[test]
    fn agy_worker_cap_respects_lower_explicit_caps_and_defaults_to_280k() {
        for (cap, want) in [("200k", 200_000), ("256k", 256_000), ("400k", 280_000), ("1m", 280_000), ("", 280_000)] {
            assert_eq!(agy_worker_cap(cap), want);
        }
    }

    #[test]
    fn end_wakeup_inlines_1500_chars_and_edited_files() {
        let dir = std::env::temp_dir().join(format!("seimei-wakeup-{}", uuid4()));
        std::fs::create_dir_all(&dir).unwrap();
        let log = dir.join("w1.jsonl");
        let lines = [
            json!({"type": "tool", "name": "Edit", "summary": "crates/core/src/cost.rs"}),
            json!({"type": "tool", "name": "Write", "summary": "crates/core/src/recall.rs"}),
            json!({"type": "tool", "name": "Edit", "summary": "crates/core/src/cost.rs"}),
        ];
        std::fs::write(&log, lines.iter().map(|v| v.to_string()).collect::<Vec<_>>().join("\n") + "\n").unwrap();
        let body = format!("summary line\nsecond line\n{}", "a".repeat(2000));
        let got = format_end_wakeup("finished", &body, &log, None);
        assert!(
            got.starts_with("finished: summary line\nsecond line\n")
                && got.contains("\nedited files: crates/core/src/cost.rs, crates/core/src/recall.rs")
        );
        assert_eq!(
            got.split("\nedited files:").next().unwrap().strip_prefix("finished: ").unwrap().chars().count(),
            END_WAKEUP_CHARS
        );

        let rp = write_long_report(&dir, "w1", &body).expect("report file written");
        assert_eq!(std::fs::read_to_string(&rp).unwrap(), body);
        assert!(
            format_end_wakeup("finished", &body, &log, Some(&rp))
                .ends_with(&format!("\nfull report: {}", rp.display()))
        );
        assert_eq!(write_long_report(&dir, "w1", "short ok"), None);
        assert!(!rp.exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn polling_detector_steers_once_on_two_consecutive_poll_batches() {
        let mut p = PollingDetector::default();
        p.on_tool("manage_task");
        p.on_tool("schedule");
        assert_eq!((p.on_result(), p.on_result()), (None, None));
        p.on_tool("manage_task");
        assert_eq!(p.on_result(), Some(POLL_STEER));
        p.on_tool("schedule");
        assert_eq!(p.on_result(), None);
        p.on_tool("Bash");
        assert_eq!(p.on_result(), None);
        p.on_tool("manage_task");
        assert_eq!(p.on_result(), None);
        p.on_tool("schedule");
        assert_eq!(p.on_result(), Some(POLL_STEER));
    }

    #[test]
    fn worker_cap_compact_requires_growth_above_last_compact_ctx() {
        assert!(should_worker_cap_compact(280_000, 280_000, false, None));
        assert!(!should_worker_cap_compact(279_999, 280_000, false, None));
        assert!(!should_worker_cap_compact(300_000, 280_000, true, None));
        assert!(!should_worker_cap_compact(314_999, 280_000, false, Some(285_000)));
        assert!(should_worker_cap_compact(315_000, 280_000, false, Some(285_000)));
        assert!(should_worker_cap_compact(280_000, 280_000, false, Some(80_000)));
    }

    #[test]
    fn rotated_name_increments_suffix_and_stays_bounded() {
        assert_eq!(
            (rotated_name("worker"), rotated_name("worker-r2"), rotated_name("worker-r9")),
            ("worker-r2".into(), "worker-r3".into(), "worker-r10".into())
        );
        let long = rotated_name("aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa");
        assert!(long.ends_with("-r2") && long.len() <= 32, "{long}");
    }

    #[test]
    fn worker_spec_exports_seimei_worker_for_workers_only_and_gate_prompt_includes_contract() {
        let mut r1 = wrec("w1", "agy-gate", "done", "/tmp");
        (r1["model"], r1["harness"], r1["role"]) = (json!("gemini-4-neon-high"), json!("acp:agy"), json!("gate"));
        let mut t1 = trec("t1", "side-thread", "/tmp");
        (t1["model"], t1["harness"]) = (json!("gemini-4-neon-medium"), json!("acp:agy"));
        let tp = TestPool::with_opts(
            "env",
            &[r1, wrec("w2", "def-worker", "done", "/tmp")],
            &[t1],
            "default",
            "xterm",
            None,
        );
        let _ = tp.pool.agents.set(BTreeMap::from([(
            "agy".into(),
            Agent { command: "/usr/local/bin/agy".into(), protocol: "acp".into(), ..Agent::default() },
        )]));

        let w1 = tp.pool.get("w1").unwrap();
        assert!(w1.spec().unwrap().env.iter().any(|(k, v)| k == "SEIMEI_WORKER" && v == "1"));
        let prompt = w1.prompt();
        assert!(
            prompt.contains("preconditions, invariants, and out-of-distribution bounds")
                && prompt.contains("adversarial mutant or null-sanity checks")
        );
        assert!(tp.pool.get("w2").unwrap().spec().unwrap().env.iter().any(|(k, v)| k == "SEIMEI_WORKER" && v == "1"));
        assert!(!tp.pool.thread("t1").unwrap().spec().unwrap().env.iter().any(|(k, _)| k == "SEIMEI_WORKER"));
    }

    #[tokio::test]
    async fn rotate_rejects_threads_active_workers_and_max_running_and_evicts_on_archive() {
        let tp = TestPool::with_opts(
            "rot",
            &[wrec("w1", "busy", "running", "/tmp"), wrec("w2", "done-one", "done", "/tmp")],
            &[trec("t1", "side", "/tmp")],
            "default",
            "xterm",
            None,
        );
        let pool = &tp.pool;
        assert!(
            pool.rotate(&pool.thread("t1").unwrap(), "next".into(), None, 5, false)
                .await
                .err()
                .unwrap()
                .contains("side threads")
        );
        assert!(
            pool.rotate(&pool.get("w1").unwrap(), "next".into(), None, 5, false)
                .await
                .err()
                .unwrap()
                .contains("stop it first")
        );
        let w2 = pool.get("w2").unwrap();
        assert!(pool.rotate(&w2, "next".into(), None, 1, false).await.err().unwrap().contains("already running"));
        pool.warm_register("w2");
        assert!(pool.warm_idle.lock().unwrap().order.iter().any(|x| x == "w2"));
        pool.set_archived(&w2, true).unwrap();
        assert!(!pool.warm_idle.lock().unwrap().order.iter().any(|x| x == "w2"));
    }

    #[tokio::test]
    async fn peer_allowlist_circuit_breaker_and_handoff_suppression() {
        let (mut ra, mut rb, rc) = (
            wrec("wa", "builder", "done", "/tmp"),
            wrec("wb", "gate", "done", "/tmp"),
            wrec("wc", "outsider", "done", "/tmp"),
        );
        (ra["can_message"], ra["max_peer_turns"], ra["quiet"]) = (json!(["wb"]), json!(2), json!(true));
        rb["can_message"] = json!(["wa"]);
        let tp = TestPool::with_opts("peer", &[ra, rb, rc], &[], "default", "xterm", Some("http://127.0.0.1:8417"));
        let (pool, events, plugins, approvals) = (&tp.pool, &tp.events, &tp.plugins, &tp.approvals);
        let (wa, wb, wc) = (pool.get("wa").unwrap(), pool.get("wb").unwrap(), pool.get("wc").unwrap());

        assert_eq!(peer_cap(&wa.rec(), &wb.rec()), 2);
        assert_eq!(peer_cap(&wc.rec(), &wc.rec()), DEFAULT_MAX_PEER_TURNS);
        let mut high = wc.rec();
        high.max_peer_turns = Some(99);
        assert_eq!(peer_cap(&high, &high), HARD_MAX_PEER_TURNS);
        let wc_json = serde_json::to_value(wc.rec()).unwrap();
        assert!(
            wc_json.get("can_message").is_none()
                && wc_json.get("max_peer_turns").is_none()
                && wc_json.get("peer_turns").is_none()
        );

        let has_mp = |name: &str, id: &str| {
            let tok = tp.token(name, id);
            async move {
                let list = plugins
                    .handle_http_mcp(
                        "shikigami",
                        &tok,
                        json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list"}),
                        approvals,
                    )
                    .await
                    .unwrap()
                    .unwrap();
                list["result"]["tools"].as_array().unwrap().iter().any(|t| t["name"] == "message_peer")
            }
        };
        assert!(has_mp("builder", "wa").await && !has_mp("outsider", "wc").await);
        assert!(
            wa.prompt().contains("Linked peers (mcp__shikigami__message_peer): gate (wb, max 2 hops)")
                && !wc.prompt().contains("message_peer")
        );

        for (w, target, needle) in
            [(&wa, "outsider", "not in can_message"), (&wa, "wa", "yourself"), (&wc, "builder", "no linked peers")]
        {
            let res = w.call_async("message_peer", &json!({"worker": target, "text": "hi"})).await;
            assert!(res["isError"] == true && res["content"][0]["text"].as_str().unwrap().contains(needle), "{res}");
        }
        wb.edit(|r| r.can_message.clear());
        assert!(
            wa.call_async("message_peer", &json!({"worker": "wb", "text": "hi"})).await["content"][0]["text"]
                .as_str()
                .unwrap()
                .contains("not symmetric")
        );
        wb.edit(|r| r.can_message.push("wa".into()));

        wa.edit(|r| {
            r.peer_turns.insert("wb".into(), 1);
        });
        wb.edit(|r| {
            r.peer_turns.insert("wa".into(), 1);
        });
        pool.batch.lock().unwrap().clear();
        let tripped = wa.call_async("message_peer", &json!({"worker": "gate", "text": "round 3"})).await;
        assert!(
            tripped["isError"] == true
                && tripped["content"][0]["text"].as_str().unwrap().contains("limit reached (2/2")
                && !wa.is_handed_off()
        );
        assert!(
            flushed(&pool.batch.lock().unwrap())
                .iter()
                .any(|o| matches!(o, Out::Wake(t) if t.contains("max_peer_turns")))
        );

        wa.edit(|r| {
            rewire_peer_list(&mut r.can_message, "wb", "wb2");
            rewire_peer_turns(&mut r.peer_turns, "wb", "wb2");
        });
        assert!(wa.rec().can_message.contains(&"wb2".to_string()) && wa.rec().peer_turns.get("wb2") == Some(&1));
        wa.edit(|r| {
            rewire_peer_list(&mut r.can_message, "wb2", "wb");
            rewire_peer_turns(&mut r.peer_turns, "wb2", "wb");
        });

        pool.set_archived(&wb, true).unwrap();
        assert!(
            wa.call_async("message_peer", &json!({"worker": "wb", "text": "ping"})).await["content"][0]["text"]
                .as_str()
                .unwrap()
                .contains("archived")
        );
        assert!(pool.rotate(&wb, "next".into(), None, 5, false).await.err().unwrap().contains("archived"));
        assert!(
            pool.summon(Summon {
                name: "linker".into(),
                task: "hi".into(),
                cwd: tp.dir.display().to_string(),
                model: "sonnet".into(),
                effort: Some("low".into()),
                context: "256k".into(),
                ephemeral: true,
                can_message: vec!["wb".into()],
                ..Default::default()
            })
            .await
            .err()
            .unwrap()
            .contains("archived")
        );
        pool.set_archived(&wb, false).unwrap();

        pool.batch.lock().unwrap().clear();
        let ev_before = events.after(0).len();
        pool.report_peer_handoff(&wb, "handed off to builder");
        assert!(flushed(&pool.batch.lock().unwrap()).iter().all(|o| matches!(o, Out::Note(_, _))));
        assert!(events.after(0)[ev_before..].iter().all(|e| !(e["type"] == "worker" && e["event"] == "done")));
        pool.batch.lock().unwrap().clear();
        pool.report(&wb, "done", "all done");
        assert!(
            flushed(&pool.batch.lock().unwrap())
                .iter()
                .any(|o| matches!(o, Out::Wake(t) if t.contains("finished: all done")))
        );

        wa.set("running", |_| {});
        let g = wa.send_gen.load(Ordering::SeqCst);
        wa.mark_handed_off(g);
        let mut sess = Session::new(wa.clone());
        (sess.turn, sess.turn_text) = (true, false);
        pool.batch.lock().unwrap().clear();
        sess.finish(TurnEnd { result: Some("".into()), ..Default::default() }).await;
        assert!(wa.state() == "done" && sess.grace.is_none() && !wa.is_handed_off());
        assert!(flushed(&pool.batch.lock().unwrap()).iter().all(|o| matches!(o, Out::Note(_, _))));

        wa.set("running", |_| {});
        let old_gen = wa.send_gen.load(Ordering::SeqCst);
        wa.send_gen.fetch_add(1, Ordering::SeqCst);
        wa.mark_handed_off(old_gen);
        assert!(!wa.is_handed_off());

        wa.set("running", |_| {});
        wa.mark_handed_off(wa.send_gen.load(Ordering::SeqCst));
        sess.finish(TurnEnd { continuing: true, ..Default::default() }).await;
        assert!(!wa.is_handed_off());

        wa.set("running", |_| {});
        wa.mark_handed_off(wa.send_gen.load(Ordering::SeqCst));
        sess.tasks.insert("t1".into(), "bg".into());
        sess.finish(TurnEnd { result: Some("".into()), ..Default::default() }).await;
        assert!(wa.is_handed_off());
        sess.tasks.clear();
        sess.finish(TurnEnd { result: Some("done".into()), ..Default::default() }).await;
        assert!(!wa.is_handed_off());
    }

    #[tokio::test]
    async fn summon_preserves_explicit_account_and_rotate_carries_it() {
        let tp = TestPool::with_opts("acct", &[], &[], "bypassPermissions", "xterm", None);
        let (dir, pool) = (&tp.dir, &tp.pool);
        let (args_log, helper) = (dir.join("helper-args.log"), dir.join("account-helper.sh"));
        std::fs::write(
            &helper,
            format!("#!/bin/sh\necho \"$*\" >> '{}'\necho 'stop-after-account' >&2\nexit 1\n", args_log.display()),
        )
        .unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&helper, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        let _ = pool.agents.set(BTreeMap::from([(
            "mock".into(),
            Agent {
                command: "mock-agent".into(),
                protocol: "acp".into(),
                model: Some("m1".into()),
                models: vec!["m1".into()],
                account_command: Some(helper.display().to_string()),
                ..Agent::default()
            },
        )]));
        let tid = pool
            .board
            .lock()
            .unwrap()
            .add(crate::tasks::NewTask {
                tid: Some("#815"),
                ..crate::tasks::NewTask::new("#815 Account test", "test", "seimei")
            })
            .unwrap()
            .id;
        let mk = |name: &str, account: &str, link: Option<String>| Summon {
            name: name.into(),
            task: "test".into(),
            cwd: dir.display().to_string(),
            model: "m1".into(),
            context: "256k".into(),
            ephemeral: link.is_none(),
            link,
            harness: Some("acp:mock".into()),
            account: Some(account.into()),
            ..Default::default()
        };
        assert!(
            pool.summon(mk("acct-worker", " acct3 ", Some(tid))).await.err().unwrap().contains("stop-after-account")
        );
        let w = pool.find("acct-worker").unwrap();
        assert_eq!((w.rec().account.as_deref(), w.spec().unwrap().account.as_deref()), (Some("acct3"), Some("acct3")));
        assert!(pool.rotate(&w, "continue".into(), None, 5, false).await.err().unwrap().contains("stop-after-account"));
        assert!(pool.summon(mk("acct-blank", "  ", None)).await.err().unwrap().contains("stop-after-account"));
        let blank = pool.find("acct-blank").unwrap();
        assert_eq!((blank.rec().account, blank.spec().unwrap().account), (None, None));
        let lines: Vec<String> = std::fs::read_to_string(&args_log).unwrap().lines().map(String::from).collect();
        assert_eq!(
            lines,
            vec!["env --account acct3 --json", "env --account acct3 --json", "env --account auto --json"]
        );
    }

    #[tokio::test]
    async fn failed_summon_removes_newly_created_worktree_and_allows_retry() {
        let tp = TestPool::new("wt-fail", &[]);
        let repo = tp.dir.join("repo");
        std::fs::create_dir_all(&repo).unwrap();
        for args in [
            &["init", "-q", "-b", "main"][..],
            &["config", "user.email", "test@example.com"],
            &["config", "user.name", "Test"],
        ] {
            assert!(std::process::Command::new("git").arg("-C").arg(&repo).args(args).status().unwrap().success());
        }
        std::fs::write(repo.join("a.txt"), "hello\n").unwrap();
        for args in [&["add", "a.txt"][..], &["commit", "-q", "-m", "init"]] {
            assert!(std::process::Command::new("git").arg("-C").arg(&repo).args(args).status().unwrap().success());
        }
        let _ = tp.pool.agents.set(BTreeMap::from([(
            "broken".into(),
            Agent {
                command: "/nonexistent/seimei-missing-agent-bin".into(),
                protocol: "acp".into(),
                ..Agent::default()
            },
        )]));
        let mk = |name: &str| Summon {
            name: name.into(),
            task: "do work".into(),
            cwd: repo.display().to_string(),
            model: "m1".into(),
            context: "256k".into(),
            harness: Some("acp:broken".into()),
            worktree: Some("feat-retry".into()),
            ephemeral: true,
            ..Default::default()
        };
        assert!(tp.pool.summon(mk("w1")).await.is_err());
        let failed = tp.pool.find("w1").unwrap();
        let wt = failed.rec().worktree.unwrap();
        assert!(wt.removed && !Path::new(&wt.path).exists() && failed.rec().cwd == repo.display().to_string());
        assert!(!tp.pool.summon(mk("w2")).await.err().unwrap().contains("already used by worktree"));
    }

    #[tokio::test]
    async fn summon_rejects_base_ref_without_worktree() {
        let tp = TestPool::new("baseref", &[]);
        let err = tp
            .pool
            .summon(Summon {
                name: "nobase".into(),
                task: "test".into(),
                cwd: tp.dir.display().to_string(),
                model: "opus".into(),
                effort: Some("low".into()),
                context: "256k".into(),
                base_ref: Some("origin/main".into()),
                ephemeral: true,
                ..Default::default()
            })
            .await
            .err()
            .unwrap();
        assert!(err.contains("base_ref requires worktree"), "{err}");
    }

    #[test]
    fn project_worker_rules_auto_inject_from_cwd_repo_root_worktree_and_cap_4k() {
        let tp = TestPool::new("rules", &[]);
        let (repo, wt, alt) = (tp.dir.join("repo"), tp.dir.join("wt"), tp.dir.join("alt"));
        let sub = repo.join("crates/sub");
        for d in [repo.join(".git"), repo.join(".seimei"), sub.clone(), wt.clone(), alt.clone()] {
            std::fs::create_dir_all(&d).unwrap();
        }
        std::fs::write(repo.join(".seimei/workers.md"), "Use cargo test -p foo.\n").unwrap();
        assert_eq!(load_project_worker_rules(&sub, None, &[], None).as_deref(), Some("Use cargo test -p foo."));
        std::fs::create_dir_all(sub.join(".seimei")).unwrap();
        std::fs::write(sub.join(".seimei/workers.md"), "Subfolder rule.").unwrap();
        assert_eq!(
            load_project_worker_rules(&sub, None, &[], Some("Global rule.")).as_deref(),
            Some("Global rule.\n\nSubfolder rule.")
        );
        assert_eq!(load_project_worker_rules(&wt, Some(&repo), &[], None).as_deref(), Some("Use cargo test -p foo."));
        std::fs::write(alt.join("WORKERS.md"), "Fallback WORKERS.md rule.").unwrap();
        assert_eq!(load_project_worker_rules(&alt, None, &[], None).as_deref(), Some("Fallback WORKERS.md rule."));
        std::fs::write(alt.join("WORKERS.md"), "R".repeat(PROJECT_WORKER_RULES_MAX + 500)).unwrap();
        let capped = load_project_worker_rules(&alt, None, &[], None).unwrap();
        assert!(
            capped.ends_with(&format!("[... truncated at {PROJECT_WORKER_RULES_MAX} chars]"))
                && capped.len() < PROJECT_WORKER_RULES_MAX + 80
        );
        assert_eq!(load_project_worker_rules(&alt, None, &[format!("{}/", alt.display())], None), None);

        let tp2 = TestPool::new("rules2", &[wrec("wr1", "scout", "done", &sub.display().to_string())]);
        let _ = tp2.pool.brief_prefix.set("Org prefix.".into());
        let w = tp2.pool.find("wr1").unwrap();
        assert!(
            w.prompt().starts_with("[project worker rules]\nOrg prefix.\n\nSubfolder rule.\n\n# You are a shikigami")
        );
        assert_eq!(w.rec().task, "work");
    }

    #[test]
    fn archive_old_workers_rolls_to_jsonl_bounds_hot_and_stays_queryable() {
        let (at, old_t) = (now(), now() - (HOT_ARCHIVE_AGE + 3600.0));
        let mk = |id, name, state, t| {
            let mut r = wrec(id, name, state, "/tmp");
            (r["created"], r["updated"]) = (json!(t), json!(t));
            r
        };
        let tp = TestPool::new(
            "arch",
            &[
                mk("wrun", "active", "running", at - 10.0),
                mk("wnew", "recent", "done", at - 30.0),
                mk("wold1", "old-one", "done", old_t),
                mk("wold2", "old-two", "stopped", old_t - 10.0),
            ],
        );
        let pool = &tp.pool;
        assert_eq!(pool.all().len(), 2);
        assert!(tp.dir.join("workers-archive.jsonl").exists());
        let hot = std::fs::read_to_string(tp.dir.join("workers.json")).unwrap();
        assert!(!hot.contains('\n') && !hot.contains("wold1") && !hot.contains("wold2"));
        assert_eq!(pool.listing()["total"], 4);
        let own = pool.own_sessions();
        assert!(["s-wrun", "s-wold1", "s-wold2"].iter().all(|s| own.contains_key(*s)));
        assert_eq!(pool.all_rows(50).len(), 4);
        assert_eq!(
            (pool.get("wold1").unwrap().name(), pool.find("old-two").unwrap().id.clone()),
            ("old-one".into(), "wold2".into())
        );
        pool.set_archived(&pool.get("wold1").unwrap(), false).unwrap();
        assert!(pool.all().len() == 3 && pool.all().iter().any(|w| w.id == "wold1"));
    }

    #[test]
    fn session_meta_for_filters_wanted_sids_and_caches_user_events() {
        let tp = TestPool::new("meta", &[wrec("w1", "one", "done", "/tmp"), wrec("w2", "two", "done", "/tmp")]);
        std::fs::create_dir_all(tp.dir.join("workers")).unwrap();
        let at = now();
        for (id, txt) in [("w1", "hello"), ("w2", "skip me")] {
            std::fs::write(
                tp.dir.join(format!("workers/{id}.jsonl")),
                format!("{}\n", json!({"id": 1, "type": "user", "t": at - 50.0, "text": txt})),
            )
            .unwrap();
        }
        let wev = WorkerEvents::new(tp.events.clone());
        let wanted: HashSet<String> = ["s-w1".into()].into_iter().collect();
        let meta = tp.pool.session_meta_for(&wev, Some(&wanted));
        assert!(meta.contains_key("s-w1") && !meta.contains_key("s-w2"));
        let cache = tp.pool.user_ev_cache.lock().unwrap();
        assert!(cache.contains_key("w1") && !cache.contains_key("w2"));
    }
}
