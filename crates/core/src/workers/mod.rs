//! Shikigami: worker agent sessions that seimei summons, watches and reports on.
//!
//! Each one has a record (workers.json), its own log (workers/<id>.jsonl) and, while it works, a session owned by a task of its own; the rest reach that task through a command channel.
//! The record is shared: permission cards, hooks and its tools (on the session's handler tasks) change it too.
//!
//! Lock order: the board before the pool and the records, never the other way round (the dispatcher's drift line reads the pool under the board lock), so nothing here touches the board while it holds a pool or record lock.

use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, LazyLock, Mutex, OnceLock, Weak};
use std::time::Duration;

use regex::Regex;
use seimei_proto::{BoxFuture, Handler, Permission, PermissionRequest, acp};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use tokio::sync::{mpsc, oneshot};
use tokio::time::{Instant, sleep_until};

use crate::aliases::Aliases;
use crate::approvals::Approvals;
use crate::archive::Archive;
use crate::artifacts::Artifacts;
use crate::audit::{Audit, Call};
use crate::cost::Cost;
use crate::dispatcher::summarize;
use crate::events::EventLog;
use crate::files::Files;
use crate::harness::{Callbacks, Ev, Fut, Harness, Role, Spec, TurnEnd};
use crate::metrics::{self, WorkerEvents};
use crate::paths::{expand, home};
use crate::plugins::Plugins;
use crate::sessions::{self, Own};
use crate::tasks::{Board, Fields};
use crate::transcripts::{brief, project_of};
use crate::uploads::Uploads;
use crate::usage::Usage;
use crate::util::{
    append_line, as_text, chars, far, file_sig, hex, now, random_bytes, read_state, save_json_compact, sh_quote, uuid4,
};

/// Ended workers older than this move out of hot `workers.json` into append-only `workers-archive.jsonl`.
pub const HOT_ARCHIVE_AGE: f64 = 14.0 * 24.0 * 3600.0;
/// Maximum finished workers kept in hot `workers.json` before older ones roll to `workers-archive.jsonl`.
pub const HOT_FINISHED_CAP: usize = 200;
/// Coalescing window for debounced `workers.json` / `threads.json` background saves.
const SAVE_DEBOUNCE: Duration = Duration::from_millis(250);
/// Maximum cached per-worker `scan_user_events` entries held in memory.
const USER_EV_CACHE_CAP: usize = 512;

pub mod claude; // lint: allow scoped-name
mod thread;
pub mod worktree;
pub use crate::harness::acp::{Mode, acp_mode, shaped};
pub use claude as harness; // lint: allow scoped-name
use harness::transcript;
pub use thread::{NewThread, Quote, THREAD_AUTO, THREAD_TOOLS, Thread, split_title, thread_name};
pub use worktree::Worktree;

const PROMPT: &str = "\
# You are a shikigami
You are `{name}`, a worker summoned by seimei, the user's dispatcher on their {about}.
Nobody watches your terminal: work on the task on your own until it is done.
Your final message is shown to the user on their phone as your report: start it with a one-line summary, keep it short.
Lead with (a) primary metric delta vs baseline (or honest failure/regression), (b) live physics/throughput sanity (`MB/s`, `tracks/s`, stray procs = 0), and (c) anything skipped or lossy.
Never bury bad news, regressions, or skipped checks under hygiene trivia.
Before reporting done, run the checks that prove it (tests, build, a command, a screenshot) and list them with their result in the report. If you could not verify, say so in the first line.
End your report with a 1-line `not exercised:` field listing every runtime path, target or edge case you did not test directly (or `not exercised: none`).
Verify claims, root causes, prices and papers against primary sources (code, telemetry, binaries, docs), never search snippets or file mtimes; mark anything unchecked as unverified.
Prefer targeted `edit_file` edits over full-file overwrites on existing files, and pass line ranges when reading files over 300 lines.
Before your final message, wait for the background commands you started (or stop them): the report goes out only once they end.
If you are blocked on a decision only the user can make, call mcp__shikigami__ask with the question and end your turn.
If you need a token, password or key, never ask the user to paste it: ask seimei with mcp__shikigami__ask to get it on a secret card, and use the file path it sends you, never the value: let the program read the file (a *_file setting, stdin, --password-stdin), or else an environment variable (TOKEN=\"$(cat 'path')\" cmd), never a command's arguments, where ps shows it, and never printed.
{subagents_line}
{steps_line}
When you switch to a queued board item, start it (mcp__shikigami__board); when it is deployed or delivered, ship it.
To show the user a picture (a screenshot, a render), hand them a file, or share an interactive HTML/SVG preview, use mcp__shikigami__show_image, mcp__shikigami__send_file, or mcp__shikigami__show_artifact.
Before a reboot of the machine, leave what must happen after it with mcp__shikigami__after_reboot.
";
/// Concise closing contract re-injected on the next message after compaction so quality gates survive compaction.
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
Run 1-2 adversarial mutant or null-sanity checks proving each key test actually fails when the underlying logic is broken.
";
pub const EFFORTS: [&str; 5] = ["low", "medium", "high", "xhigh", "max"];
pub const MODELS: [&str; 4] = ["opus", "sonnet", "haiku", "fable"];
/// The context a shikigami may fill before it compacts, in tokens: most at 256-400k, 1m only where really needed,
/// 200k where the plan's models hold no more (crate::plan says which it offers).
pub const CONTEXTS: [(&str, f64); 4] =
    [("200k", 200_000.0), ("256k", 256_000.0), ("400k", 400_000.0), ("1m", 1_000_000.0)];
/// Maximum characters kept from auto-injected project worker rules (`.seimei/workers.md`, `WORKERS.md`, or `brief_prefix`).
pub const PROJECT_WORKER_RULES_MAX: usize = 4096;

/// Walks `dir` ancestors to locate the enclosing git checkout root (`.git` directory or worktree pointer file).
fn git_root_of(dir: &Path) -> Option<PathBuf> {
    dir.ancestors().find(|p| p.join(".git").exists()).map(Path::to_path_buf)
}

/// Reads the first non-empty, non-denied candidate file from `candidates`.
fn read_first_rules_file(candidates: &[PathBuf], denied: &[String]) -> Option<String> {
    for cand in candidates {
        if !cand.is_file() {
            continue;
        }
        if crate::permissions::path_denied(cand, denied) {
            continue;
        }
        let canon = std::fs::canonicalize(cand).unwrap_or_else(|_| cand.clone());
        if crate::permissions::path_denied(&canon, denied) {
            continue;
        }
        if let Ok(raw) = std::fs::read_to_string(&canon) {
            let trimmed = raw.trim();
            if !trimmed.is_empty() {
                return Some(trimmed.to_string());
            }
        }
    }
    None
}

/// Loads optional per-project worker rules from `[workers] brief_prefix` and `<cwd>/.seimei/workers.md`
/// (falling back to `<cwd>/WORKERS.md`, enclosing git root, or worktree repo root), capped at 4 KiB.
pub fn load_project_worker_rules(
    cwd: &Path,
    fallback_repo: Option<&Path>,
    denied: &[String],
    brief_prefix: Option<&str>,
) -> Option<String> {
    let mut candidates: Vec<PathBuf> = vec![cwd.join(".seimei").join("workers.md"), cwd.join("WORKERS.md")];
    if let Some(root) = git_root_of(cwd)
        && root != cwd
    {
        candidates.push(root.join(".seimei").join("workers.md"));
        candidates.push(root.join("WORKERS.md"));
    }
    if let Some(repo) = fallback_repo
        && repo != cwd
    {
        let c1 = repo.join(".seimei").join("workers.md");
        if !candidates.contains(&c1) {
            candidates.push(c1);
        }
        let c2 = repo.join("WORKERS.md");
        if !candidates.contains(&c2) {
            candidates.push(c2);
        }
    }
    let mut parts: Vec<String> = vec![];
    if let Some(prefix) = brief_prefix.map(str::trim).filter(|s| !s.is_empty()) {
        parts.push(prefix.to_string());
    }
    if let Some(file_rules) = read_first_rules_file(&candidates, denied) {
        parts.push(file_rules);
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

/// The states in which a shikigami counts as working.
pub const ACTIVE: [&str; 2] = ["running", "asking"];
/// Default cap on total peer-to-peer hops per linked pair before escalating to the dispatcher.
pub const DEFAULT_MAX_PEER_TURNS: u32 = 6;
/// Hard ceiling for `max_peer_turns` so linked workers cannot loop indefinitely.
pub const HARD_MAX_PEER_TURNS: u32 = 20;
/// Default cap on total broadcasts per shared channel before escalating to the dispatcher.
pub const DEFAULT_MAX_CHANNEL_MESSAGES: u32 = 20;
/// Hard ceiling for `max_channel_messages` so group channels cannot storm indefinitely.
pub const HARD_MAX_CHANNEL_MESSAGES: u32 = 50;
/// Default minimum seconds between consecutive broadcasts by the same sender to the same channel.
const DEFAULT_CHANNEL_COOLDOWN_SECS: f64 = 2.0;
/// Window in seconds during which an identical broadcast from the same sender to the same channel is dropped.
const CHANNEL_DEDUPE_SECS: f64 = 60.0;

/// Whether a worker or side thread in `state` can be stopped.
pub fn stoppable(state: &str) -> bool {
    ACTIVE.contains(&state) || matches!(state, "starting" | "queued")
}

/// Default timeout for `[locks.<name>] check_command` hooks.
const DEFAULT_LOCK_CHECK_TIMEOUT: Duration = Duration::from_secs(30);

/// Configuration for a named worker mutex from `[locks.<name>]` in `config.toml`.
#[derive(Clone, Debug)]
pub struct LockSpec {
    pub check_command: Option<Vec<String>>,
    pub timeout: Duration,
}

/// Parses `[locks.<name>]` entries from `config.toml`.
pub fn locks_from(cfg: Option<&toml::Table>) -> BTreeMap<String, LockSpec> {
    let mut out = BTreeMap::new();
    for (name, val) in cfg.into_iter().flatten() {
        let Some(sub) = val.as_table() else { continue };
        let check_command = sub.get("check_command").and_then(|v| match crate::config::parse_command_argv(v) {
            Ok(argv) => Some(argv),
            Err(e) => {
                eprintln!("seimei: [locks.{name}] check_command ignored: {e}");
                None
            }
        });
        let timeout = sub
            .get("timeout_secs")
            .and_then(|v| v.as_integer())
            .filter(|&n| n > 0)
            .map(|n| Duration::from_secs(n as u64))
            .unwrap_or(DEFAULT_LOCK_CHECK_TIMEOUT);
        out.insert(name.clone(), LockSpec { check_command, timeout });
    }
    out
}

/// How long stop waits for a cancelled turn to end before closing a hung session.
const STOP_TIMEOUT: Duration = Duration::from_secs(10);
/// How long a started process must stay up before adopt ends the user's session.
const START_SETTLE: Duration = Duration::from_secs(1);
/// A shikigami's process is closed this soon after its turn ends (each idle one holds about 330 MB); the next message resumes the session, a cold start of about 3 s.
/// The few seconds let the process finish what it writes after its result.
const IDLE_DISCONNECT: Duration = Duration::from_secs(5);
/// Finished Antigravity workers stay connected in a warm LRU pool for this long to preserve prompt caches on follow-ups.
const WARM_IDLE_DISCONNECT: Duration = Duration::from_secs(300);
/// Maximum finished Antigravity workers kept warm in the LRU pool at once; older idle workers are evicted.
const WARM_IDLE_CAP: usize = 3;
/// Default context cap enforced at turn boundaries on Antigravity workers.
const AGY_WORKER_CONTEXT_CAP: i64 = 280_000;
/// Minimum additional token growth above the last compacted context required before re-compacting a worker.
const COMPACT_GROWTH_MIN: i64 = 30_000;
/// Maximum characters inlined from a worker's final report in its end wakeup to the dispatcher.
const END_WAKEUP_CHARS: usize = 1500;
/// Maximum unique edited/written file paths appended to a worker's end wakeup.
const END_WAKEUP_FILES: usize = 8;
/// Mid-turn steer sent once when a worker polls `manage_task` or `schedule` for >= 2 consecutive tool rounds.
const POLL_STEER: &str = "seimei: stop polling with manage_task/schedule; end your turn or do other work and wait \
     reactively for the background task notification.";
/// A turn with nothing to say (a stale task notification replayed on resume) is no report: wait this long for the real turn before calling the worker done.
const TRIVIAL_GRACE: Duration = Duration::from_secs(30);
const TRIVIAL: [&str; 2] = ["", "No response requested."];
/// Its last background command ended and no turn started within this: it is asked to read the output and report.
const SHELL_GRACE: Duration = Duration::from_secs(20);
const SHELLS_DONE: &str = "seimei: your background commands have finished. Check their output, then finish the task \
     with your report.";
/// Polite wrap-up prompt sent when a worker's `timeout_mins` wall-clock budget elapses.
const TIMEOUT_NUDGE: &str = "seimei: time budget reached: stop exploring and report your verified findings now.";
/// Grace period after `TIMEOUT_NUDGE` before stopping a worker that is still running.
fn timeout_grace() -> Duration {
    let s = std::env::var("SEIMEI_TIMEOUT_GRACE").ok().and_then(|v| v.parse::<f64>().ok()).unwrap_or(60.0);
    Duration::from_secs_f64(s.max(0.05))
}
fn timeout_unit_secs() -> f64 {
    std::env::var("SEIMEI_TIMEOUT_UNIT").ok().and_then(|v| v.parse::<f64>().ok()).unwrap_or(60.0).max(0.05)
}
fn deadline_instant(timeout_at: Option<f64>) -> Option<Instant> {
    let at = timeout_at?;
    let left = (at - now()).max(0.0);
    Some(Instant::now() + Duration::from_secs_f64(left))
}
/// An ACP agent's text chunks are one event; this long without another, what came so far is said.
const CHUNK_PAUSE: Duration = Duration::from_millis(500);
/// A worker cut off by a restart is resumed with this; one resumed this often within the window stays interrupted instead (a crash loop would otherwise keep poking it).
const RESUME: &str = "continue: seimei restarted, check your state first";
const RESUME_CAP: usize = 3;
const RESUME_WINDOW: f64 = 3600.0;
/// Ended ones stay in the Agents listing this long.
const RECENT: f64 = 24.0 * 3600.0;
/// Tool calls a shikigami may make on a task without a step list before it is reminded, once.
const NUDGE_AFTER: u64 = 25;
static STEP: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"Task #(\w+)").unwrap());
/// An agent a shikigami can run on (config [agents.<name>]: command, args, env, protocol, model, models). It uses its own login:
/// seimei never handles its keys.
#[derive(Clone, Debug)]
pub struct Agent {
    pub command: String,
    pub args: Vec<String>,
    pub env: Vec<(String, String)>,
    /// "acp" (the default), or "codex" for `codex app-server`.
    pub protocol: String,
    /// Default model id passed via ACP session/set_model when none is picked.
    pub model: Option<String>,
    /// Selectable model ids for summon and tune on this agent.
    pub models: Vec<String>,
    /// A helper that names the login account a new process runs as (config key account_command):
    /// run as `<cmd> env --account <auto|name> --json`, it answers the env to inject and the vars to drop.
    pub account_command: Option<String>,
    /// Whether this agent participates in usage/quota tracking by default (set `usage = false` to opt out).
    pub usage: bool,
    /// Optional external command returning multi-window usage JSON for this agent.
    pub usage_command: Option<Vec<String>>,
    /// Optional per-agent timeout in seconds for `usage_command`.
    pub usage_timeout_secs: Option<u64>,
    /// Optional per-agent cache TTL in seconds for `usage_command`.
    pub usage_ttl_secs: Option<u64>,
}

impl Default for Agent {
    fn default() -> Self {
        Agent {
            command: String::new(),
            args: Vec::new(),
            env: Vec::new(),
            protocol: String::new(),
            model: None,
            models: Vec::new(),
            account_command: None,
            usage: true,
            usage_command: None,
            usage_timeout_secs: None,
            usage_ttl_secs: None,
        }
    }
}

/// The [agents] table: each entry with a command.
pub fn agents_from(cfg: Option<&toml::Table>) -> BTreeMap<String, Agent> {
    let mut out = BTreeMap::new();
    for (name, a) in cfg.into_iter().flatten() {
        let Some(command) = a.get("command").and_then(|c| c.as_str()).filter(|c| !c.is_empty()) else { continue };
        let strs = |v: Option<&toml::Value>| -> Vec<String> {
            v.and_then(|v| v.as_array()).into_iter().flatten().filter_map(|x| x.as_str().map(String::from)).collect()
        };
        let env = (a.get("env").and_then(|e| e.as_table()).into_iter().flatten())
            .filter_map(|(k, v)| v.as_str().map(|v| (k.clone(), v.to_string())))
            .collect();
        let protocol = a.get("protocol").and_then(|p| p.as_str()).unwrap_or("acp").to_string();
        let model = a.get("model").and_then(|m| m.as_str()).filter(|m| !m.is_empty()).map(String::from);
        let models = strs(a.get("models"));
        let account_command =
            a.get("account_command").and_then(|c| c.as_str()).filter(|c| !c.is_empty()).map(expand);
        let usage = a.get("usage").and_then(|v| v.as_bool()).unwrap_or(true);
        let usage_command = a.get("usage_command").and_then(|v| match crate::config::parse_command_argv(v) {
            Ok(argv) => Some(argv),
            Err(e) => {
                eprintln!("seimei: [agents.{name}] usage_command ignored: {e}");
                None
            }
        });
        let usage_timeout_secs =
            a.get("usage_timeout_secs").and_then(|v| v.as_integer()).filter(|&n| n > 0).map(|n| n as u64);
        let usage_ttl_secs =
            a.get("usage_ttl_secs").and_then(|v| v.as_integer()).filter(|&n| n > 0).map(|n| n as u64);
        out.insert(
            name.clone(),
            Agent {
                command: expand(command),
                args: strs(a.get("args")),
                env,
                protocol,
                model,
                models,
                account_command,
                usage,
                usage_command,
                usage_timeout_secs,
                usage_ttl_secs,
            },
        );
    }
    out
}

/// Seconds to gather a burst of events into one message for the dispatcher.
fn batch_wait() -> Duration {
    let s = std::env::var("SEIMEI_BATCH").ok().and_then(|v| v.parse::<f64>().ok()).unwrap_or(3.0);
    Duration::from_secs_f64(s.max(0.0))
}

/// A summoned name: lowercase letters, digits and dashes, at most 32.
pub fn slug(name: &str) -> String {
    static NOT: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[^a-z0-9-]+").unwrap());
    let s = NOT.replace_all(&name.to_lowercase(), "-").trim_matches('-').to_string();
    let s = chars(&s, 32);
    if s.is_empty() { "worker".into() } else { s }
}

/// A board title for a summoned task: its first sentence without seimei's #NN or a leading aside like "(user OK):", cut at a word near 60 chars.
pub fn title_of(task: &str, name: &str) -> String {
    static LEAD: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^\s*(#\d+\b|\([^)]*\))[\s:,.;-]*").unwrap());
    static ASIDE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^\s*\([^)]*\)[\s:,.;-]*").unwrap());
    let line = LEAD.replace(&first_line(task, 400), "").into_owned();
    let line = ASIDE.replace(&line, "").into_owned();
    // The first sentence: up to whitespace after . ! or ?
    let mut end = line.len();
    let mut prev = None;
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

/// The first non-blank line, at most n chars, with an ellipsis when cut.
pub fn first_line(text: &str, n: usize) -> String {
    let line = text.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or("");
    if line.chars().count() <= n { line.into() } else { format!("{}…", chars(line, n.saturating_sub(1))) }
}

fn capitalize(s: &str) -> String {
    let mut it = s.chars();
    it.next().map(|c| c.to_uppercase().chain(it.flat_map(char::to_lowercase)).collect()).unwrap_or_default()
}

/// Project and context use from its transcript, as the user's sessions show them.
fn brief_of(r: &Record) -> Value {
    let cwd = &r.cwd;
    let b = (r.started)
        .then(|| transcript(&r.session_id, cwd))
        .flatten()
        .and_then(|p| brief(&p).ok())
        .unwrap_or_else(|| json!({}));
    let cap = CONTEXTS.iter().find(|c| r.context_cap == c.0).map(|c| c.1);
    let used = b["tokens"].as_f64().unwrap_or(0.0);
    // The ring fills toward the point where this shikigami compacts.
    let context = match cap {
        Some(cap) if used > 0.0 => json!((100.0 * used / cap).round()),
        _ => b["context"].clone(),
    };
    let project = if b["project"].is_string() {
        b["project"].clone()
    } else {
        json!(project_of(&format!("{}/x", r.project_dir())))
    };
    json!({"project": project, "context": context, "effort_now": b["effort"]})
}

enum Cmd {
    Send {
        text: String,
        shown: Option<String>,
        files: Vec<Value>,
        /// More fields for its user event in the log.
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
        channels: Option<Vec<String>>,
        max_channel_messages: Option<u32>,
        by: String,
        done: oneshot::Sender<Result<Vec<String>, String>>,
    },
    SetMode {
        mode: String,
        done: oneshot::Sender<Result<(), String>>,
    },
    /// Start its process without a message.
    Start {
        done: oneshot::Sender<Result<(), String>>,
    },
    /// Whether its process runs.
    Up {
        done: oneshot::Sender<bool>,
    },
    /// Let go of its process (it opens in a terminal next); the next message resumes it here.
    Close {
        done: oneshot::Sender<()>,
    },
    /// Evict a finished idle worker from the warm LRU pool; no-op if it became active again.
    EvictIdle,
    /// Same as EvictIdle, notifying the caller once the idle process has closed.
    EvictIdleWait {
        done: oneshot::Sender<()>,
    },
    /// A side thread's turn that only answers the caller: nothing of it shows in its log.
    Quiet {
        text: String,
        done: oneshot::Sender<Result<String, String>>,
    },
}

/// A shikigami's record in workers.json; Pool::info makes its row for the lists.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Record {
    pub id: String,
    pub name: String,
    /// What summon gave it: its first task.
    pub task: String,
    pub cwd: String,
    /// The model, or the harness for an ACP agent (which picks its own).
    pub model: String,
    pub effort: Option<String>,
    /// An effort set while it works: it applies at the next turn boundary.
    pub effort_next: Option<String>,
    pub context_cap: String,
    pub subagents: String,
    pub session_id: String,
    /// Its session exists, so the next start resumes (or loads) it.
    pub started: bool,
    pub state: String,
    pub created: f64,
    pub updated: f64,
    pub summary: String,
    pub result: String,
    pub question: Option<String>,
    /// The latest step, for the Agents page.
    pub doing: Value,
    /// The permission card it waits on.
    pub card: Option<String>,
    /// Its permission mode, when summon or the user set one.
    pub mode: Option<String>,
    /// When true, its events do not wake the dispatcher (still recorded as notes).
    pub quiet: bool,
    /// When true, no board item is filed for it and it never triggers board drift.
    #[serde(default, skip_serializing_if = "is_false")]
    pub ephemeral: bool,
    /// Optional wall-clock budget in minutes; when reached while running, nudge then stop after grace.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timeout_mins: Option<u32>,
    /// Unix timestamp when the wall-clock timeout fires.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timeout_at: Option<f64>,
    /// Optional worker role ("build" or "gate").
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub role: Option<String>,
    /// Worker IDs this shikigami may message directly (symmetric links).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub can_message: Vec<String>,
    /// Optional cap on total peer-to-peer hops per linked pair (default 6, hard cap 20).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_peer_turns: Option<u32>,
    /// Peer-to-peer hops sent by this worker, keyed by linked peer worker ID.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub peer_turns: BTreeMap<String, u32>,
    /// Shared group channels this shikigami belongs to (normalized slugs without leading '#').
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub channels: Vec<String>,
    /// Optional cap on total broadcasts per shared channel (default 20, hard cap 50).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_channel_messages: Option<u32>,
    /// Broadcast messages sent by this worker, keyed by normalized channel name.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub channel_turns: BTreeMap<String, u32>,
    /// Number of context compactions observed on this worker.
    #[serde(default, skip_serializing_if = "is_zero_u64")]
    pub compactions: u64,
    /// "acp:<agent>"; None for the default harness.
    pub harness: Option<String>,
    /// The login account pick for an agent with account_command: "auto" or a name; None leaves it to the helper's default.
    /// Once a session connected, the account it resolved to.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account: Option<String>,
    /// The plugin groups summon granted.
    pub tools: Vec<String>,
    pub tunes: Vec<Tune>,
    pub turns: u64,
    /// When restarts resumed it, for RESUME_CAP.
    pub resumes: Vec<f64>,
    pub nudge: Nudge,
    /// Its terminal window on the server, while lent or released. Its state then is "laptop", a name kept for the clients and old records.
    #[serde(rename = "laptop_window")]
    pub server_window: Value,
    pub released: Option<Released>,
    /// The name of the user's session it was adopted from.
    pub adopted: Option<String>,
    /// The git worktree summon made for it; cwd is in it.
    pub worktree: Option<Worktree>,
    /// Optional named mutex held by this worker while running (FIFO queue on contention).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lock: Option<String>,
    /// Whether this worker currently holds its named mutex.
    #[serde(default, skip_serializing_if = "is_false")]
    pub lock_held: bool,
    /// Upstream worker IDs that must finish cleanly ("done") before this worker launches.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub after: Vec<String>,
    /// When true, final summaries and edited files from `after` upstreams are prepended on launch.
    #[serde(default, skip_serializing_if = "is_false")]
    pub after_handoff: bool,
    /// Explanation when a queued worker transitions to "blocked" (upstream failed or lock check failed).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub blocked_reason: Option<String>,
    /// Base task prompt saved while waiting in "queued" state until launch.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub queued_task: Option<String>,
    /// Deferred worktree branch to create when launching from "queued".
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub queued_worktree: Option<String>,
    /// Deferred worktree base_ref to branch from when launching from "queued".
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub queued_base_ref: Option<String>,
    /// A side thread's own fields; None for a shikigami.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub thread: Option<Thread>,
    #[serde(flatten)]
    pub other: Map<String, Value>,
}

/// A change of effort, model or permissions on the way: when, by whom, what.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Tune {
    pub t: f64,
    pub by: String,
    pub what: String,
}

/// Its tool calls on a board task with no step list, for NUDGE_AFTER.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Nudge {
    pub task: String,
    pub calls: u64,
}

/// Where its transcript stood when the user took it over, so adopting it back reads on from there.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Released {
    pub at: f64,
    pub path: Option<String>,
    pub offset: u64,
}

impl Record {
    /// The folder its project is named from: the checkout its worktree came from, else its cwd.
    pub fn project_dir(&self) -> &str {
        self.worktree.as_ref().map_or(&self.cwd, |t| &t.repo)
    }

    /// A record from workers.json, where null stands for unset.
    pub fn parse(mut v: Value) -> serde_json::Result<Record> {
        if let Some(o) = v.as_object_mut() {
            o.retain(|_, x| !x.is_null());
        }
        serde_json::from_value(v)
    }
}

/// One shikigami: its record in workers.json, its own event log, and the task that drives its agent process.
pub struct Worker {
    pub id: String,
    rec: Mutex<Record>,
    pub log: EventLog,
    pool: Weak<Pool>,
    /// Its session's task, started with the first command.
    tx: Mutex<Option<mpsc::UnboundedSender<Cmd>>>,
    /// Permission requests numbered as the harness sent them, and its open cards by that number: cards asked together are handled on separate tasks, and the newest open one is the one it waits on.
    asked: AtomicU64,
    cards: Mutex<BTreeMap<u64, String>>,
    /// Its own tool calls (not its subagents'): every style::EVERY of them hears the user's style again.
    calls: AtomicU64,
    /// Set when `message_peer` succeeds in the running turn so turn-end suppresses the normal dispatcher wakeup.
    /// Monotonic generation incremented on each incoming `Session::send`; pairs with `handoff_gen`.
    send_gen: AtomicU64,
    /// Set to `send_gen` when this turn handed off via `message_peer`; suppresses `worker/done` only if no newer send arrived.
    handoff_gen: AtomicU64,
    /// Set when a retroactive peer link adds `message_peer` so the next idle turn reconnects for a fresh `tools/list`.
    tools_stale: AtomicBool,
    /// Serializes worktree removal against concurrent follow-up sends.
    worktree_lock: tokio::sync::RwLock<()>,
    /// Serializes a worker event's append and its flash, so clients see rising ids.
    flash_lock: Mutex<()>,
}

impl Worker {
    fn new(rec: Record, log: EventLog, pool: Weak<Pool>) -> Arc<Worker> {
        let (asked, calls) = (AtomicU64::new(0), AtomicU64::new(0));
        Arc::new(Worker {
            id: rec.id.clone(),
            rec: Mutex::new(rec),
            log,
            pool,
            tx: Mutex::new(None),
            asked,
            cards: Mutex::new(BTreeMap::new()),
            calls,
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

    /// Its record as it is now.
    pub fn rec(&self) -> Record {
        self.rec.lock().unwrap().clone()
    }

    /// Reads fields from the worker's record under its lock without cloning `Record`.
    pub fn with_rec<R>(&self, f: impl FnOnce(&Record) -> R) -> R {
        f(&self.rec.lock().unwrap())
    }

    pub fn name(&self) -> String {
        self.rec.lock().unwrap().name.clone()
    }

    pub fn state(&self) -> String {
        self.rec.lock().unwrap().state.clone()
    }

    /// A side thread, not a shikigami.
    pub fn is_thread(&self) -> bool {
        self.rec.lock().unwrap().thread.is_some()
    }

    fn edit<R>(&self, f: impl FnOnce(&mut Record) -> R) -> R {
        f(&mut self.rec.lock().unwrap())
    }

    /// An effort change waits for the end of its turn.
    pub fn effort_pending(&self) -> bool {
        self.rec.lock().unwrap().effort_next.as_ref().is_some_and(|e| !e.is_empty())
    }

    /// The ACP agent it runs on (harness acp:<agent>); None for the default harness.
    pub fn agent(&self) -> Option<String> {
        self.rec.lock().unwrap().harness.as_deref().and_then(|h| h.strip_prefix("acp:")).map(String::from)
    }

    /// Whether this worker runs on an Antigravity CLI ACP agent.
    pub fn is_agy(&self) -> bool {
        let Some(name) = self.agent() else { return false };
        self.pool()
            .agents
            .get()
            .and_then(|m| m.get(&name))
            .is_some_and(|a| crate::agy::is_binary(Path::new(&a.command)))
    }

    /// Latest known `(context_used, compactions)` for freshness checks; blocking when reading an Antigravity transcript.
    pub fn freshness_stats(&self) -> (i64, u64) {
        let r = self.rec();
        if self.is_agy() {
            let ctx = crate::agy::context_used(None, &r.session_id);
            let cp = crate::agy::checkpoint_count(None, &r.session_id) as u64;
            (ctx, r.compactions.max(cp))
        } else {
            (0, r.compactions)
        }
    }

    /// What only the default harness can do, not an ACP shikigami.
    pub(crate) fn default_harness_only(&self, what: &str) -> Result<(), String> {
        match self.agent() {
            Some(a) => Err(format!("{} runs on the ACP agent {a}, which cannot {what}", self.name())),
            None => Ok(()),
        }
    }

    /// Its permission mode: what summon or the user set, else the configured one.
    pub fn mode(&self) -> String {
        let m = self.rec.lock().unwrap().mode.clone();
        m.filter(|m| !m.is_empty()).unwrap_or_else(|| self.pool().mode.clone())
    }

    /// A new state, with what else f changes; its board task follows.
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
        // Add and flash under one lock: two producers racing here would flash a higher id before a lower one.
        // A client that drops late lower ids would miss the event until a refresh.
        let _guard = self.flash_lock.lock().unwrap();
        // A failed append publishes nothing: no flash of an event the log does not have.
        match self.log.add(ev) {
            Ok(ev) => self.pool().events.flash(json!({"type": "w", "worker": self.id, "ev": &*ev})),
            Err(e) => eprintln!("seimei: worker {} log: {e}", self.name()),
        }
    }

    /// The latest step, for the Agents page; the next listing write carries it to disk.
    fn doing(&self, what: Value) {
        self.edit(|r| r.doing = what);
        let pool = self.pool();
        pool.events.flash(if self.is_thread() { pool.thread_listing() } else { pool.listing() });
    }

    /// The user picked a mode on one of its cards (Allow edits for this session, Go ahead on a plan).
    fn mode_chosen(&self, mode: &str) {
        self.edit(|r| r.mode = Some(mode.into()));
        self.pool().changed();
    }

    /// A permission card of its is open (what it wants) or settled (None): the Agents page and its board task show that it waits on the user, and seimei hears it.
    fn waiting_card(&self, seq: u64, text: Option<String>) {
        let Some(card) = open_card(&mut self.cards.lock().unwrap(), seq, text.clone()) else { return };
        self.edit(|r| r.card = card.clone());
        let pool = self.pool();
        pool.changed();
        let state = if card.is_some() { "asking".to_string() } else { self.state() };
        let card_note = card.as_deref().map(|t| format!("permission card: {t}"));
        pool.board.lock().unwrap().follow_with_note(&self.id, &state, card_note.as_deref());
        if let Some(t) = text {
            pool.tell(&self.id, &format!("waits on a permission card: {t}"), false, Some(&format!("perm:{}", self.id)));
        }
    }

    /// The plugin groups it may use: what summon granted that is still enabled.
    pub fn granted(&self) -> Vec<String> {
        let enabled = self.pool().plugins.names();
        self.rec.lock().unwrap().tools.iter().filter(|g| enabled.contains(g)).cloned().collect()
    }

    /// Its system prompt: the shikigami prompt with its name, the machine and the plugins' notes filled in.
    pub fn prompt(&self) -> String {
        let r = self.rec();
        let pool = self.pool();
        if r.thread.is_some() {
            return thread::prompt(&pool.about);
        }
        let subagents = if r.subagents.is_empty() { &crate::plan::get().quick } else { &r.subagents };
        let (subagents_line, steps_line) = if self.agent().is_some() {
            (
                "Subagents are fine for searches and lookups: on multi-step tasks, delegate read-only codebase or log \
                 scans >=40KB to a research subagent instead of pulling them into your main context. No big parallel \
                 fan-outs."
                    .to_string(),
                "Start every task with a short step list (3-8 steps) and keep it current as you go (in_progress when \
                 you start a step, completed when it is done; add or delete steps when the plan changes). It shows \
                 live as your task's steps on the user's board. Skip it only for a one-step job."
                    .to_string(),
            )
        } else {
            (
                format!(
                    "Subagents are fine for searches and lookups (they run on {subagents}): on multi-step tasks, \
                     delegate read-only codebase or log scans >=40KB to a research subagent. No big parallel fan-outs."
                ),
                format!(
                    "Start every task with a short step list (3-8 steps, {}) and keep it current as you go ({}: \
                     in_progress when you start a step, completed when it is done; add or delete steps when the plan \
                     changes). It shows live as your task's steps on the user's board. Skip it only for a one-step job.",
                    harness::TODO_TOOLS[0],
                    harness::TODO_TOOLS[1]
                ),
            )
        };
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
                "Linked peers (mcp__shikigami__message_peer): {}. Use message_peer to hand off directly without \
                 waking seimei; end your turn after handing off. End your turn without calling it to report to seimei.\n",
                peers.join(", ")
            );
        }
        if !r.channels.is_empty() {
            let all_recs: Vec<Record> = pool.all().into_iter().map(|w| w.rec()).collect();
            let ch_desc: Vec<String> = r
                .channels
                .iter()
                .map(|ch| {
                    let members: Vec<String> = all_recs
                        .iter()
                        .filter(|o| {
                            o.id != self.id
                                && o.thread.is_none()
                                && !pool.archive.worker(o)
                                && o.state != "released"
                                && o.channels.contains(ch)
                        })
                        .map(|o| format!("{} ({})", o.name, o.id))
                        .collect();
                    let cap = channel_cap(all_recs.iter().filter(|o| !pool.archive.worker(o) && o.state != "released"), ch);
                    if members.is_empty() {
                        format!("#{ch} (max {cap} msgs)")
                    } else {
                        format!("#{ch} [members: {}; max {cap} msgs]", members.join(", "))
                    }
                })
                .collect();
            text += &format!(
                "Group channels (mcp__shikigami__broadcast_channel or mcp__shikigami__message_peer): {}. Broadcast \
                 to everyone else in a channel with broadcast_channel (or message_peer worker=\"#<channel>\"), or \
                 message any member directly with message_peer; end your turn after handing off so seimei stays quiet \
                 until final completion, ask, error or hitting a cap.\n",
                ch_desc.join(", ")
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
        let fallback_repo = r.worktree.as_ref().map(|t| Path::new(t.repo.as_str()));
        if let Some(rules) = load_project_worker_rules(
            Path::new(&r.cwd),
            fallback_repo,
            &pool.denied(),
            pool.brief_prefix.get().map(String::as_str),
        ) {
            text = format!("[project worker rules]\n{rules}\n\n{text}");
        }
        text
    }

    fn env(&self) -> Vec<(String, String)> {
        let r = self.rec();
        let subagents = if r.subagents.is_empty() { &crate::plan::get().quick } else { &r.subagents };
        let mut env = self.pool().plugins.env(&r.name);
        let cap = CONTEXTS.iter().find(|c| r.context_cap == c.0).map(|c| c.1);
        env.extend(harness::worker_env(subagents, cap));
        env
    }

    fn spec(self: &Arc<Self>) -> Result<Spec, String> {
        let r = self.rec();
        let pool = self.pool();
        let thread = self.is_thread();
        let agent = match self.agent() {
            None => None,
            Some(name) => Some(
                (pool.agents.get().and_then(|m| m.get(&name)).cloned())
                    .ok_or_else(|| format!("no ACP agent {name} in config [agents]"))?,
            ),
        };
        let (mcp_servers, mcp_stdio_servers, mcp_config_file, own_server, own_stdio_server, allowed_tools) = if thread {
            (Map::new(), Map::new(), None, Map::new(), Map::new(), vec![])
        } else {
            let (plugins, groups) = (&pool.plugins, self.granted());
            (
                plugins.servers(&r.name, Some(&self.id), Some(&groups)),
                plugins.stdio_servers(&r.name, Some(&self.id), Some(&groups)),
                Some(plugins.config_file(&self.id)),
                plugins.own_server(&r.name, Some(&self.id)),
                plugins.own_stdio_server(&r.name, Some(&self.id)),
                plugins.allowed(Some(&groups)),
            )
        };
        let mut env = match (&agent, thread) {
            // ACP sessions share one process per agent config, so generic ACP env stays session-neutral.
            (Some(a), _) => pool.plugins.env(if a.protocol == "codex" { &r.name } else { "seimei" }),
            (None, true) => harness::worker_env(&crate::plan::get().quick, None),
            (None, false) => self.env(),
        };
        // Mark shikigami worker subprocesses (never dispatcher or side threads) so native agent hooks can scope to workers.
        if !thread
            && (agent.is_none()
                || agent
                    .as_ref()
                    .is_some_and(|a| a.protocol == "codex" || crate::agy::is_binary(Path::new(&a.command))))
        {
            env.push(("SEIMEI_WORKER".into(), "1".into()));
        }
        let explicit_model = Some(r.model.clone()).filter(|m| !m.is_empty() && !m.starts_with("acp:"));
        Ok(Spec {
            role: if thread { Role::Thread } else { Role::Worker },
            label: r.name,
            cwd: PathBuf::from(&r.cwd),
            model: crate::plan::get().model_id(&r.model),
            explicit_model,
            effort: r.effort.clone().filter(|e| !e.is_empty()),
            mode: self.mode(),
            prompt: self.prompt(),
            env,
            session: r.session_id,
            fresh: !r.started,
            agent,
            account: r.account.clone(),
            acp: pool.acp.clone(),
            mcp_servers,
            mcp_stdio_servers,
            mcp_config_file,
            own_server,
            own_stdio_server,
            allowed_tools,
            deny: pool.denied(),
            handler: Arc::new(Side { w: self.clone() }),
        })
    }

    /// Its session's command channel, starting the task on first use.
    fn cmd(self: &Arc<Self>, c: Cmd) {
        let mut tx = self.tx.lock().unwrap();
        if tx.as_ref().is_none_or(|t| t.is_closed()) {
            let (t, rx) = mpsc::unbounded_channel();
            tokio::spawn(Session::new(self.clone()).run(rx));
            *tx = Some(t);
        }
        let _ = tx.as_ref().expect("a channel").send(c);
    }

    /// Start the session if needed and hand it a message; folds into a running turn.
    /// The log keeps what the user wrote (shown) and their files as chips; the session gets text, with the files' paths.
    pub async fn send(self: &Arc<Self>, text: &str, shown: Option<&str>, files: Vec<Value>) -> Result<(), String> {
        self.send_with(text, shown, files, Map::new()).await
    }

    /// send, with more fields for its user event in the log.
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

    /// Sends while the caller already holds `self.worktree_lock.read()`.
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
        let (done, rx) = oneshot::channel();
        self.cmd(Cmd::Send { text: text.into(), shown: shown.map(String::from), files, extra, done });
        rx.await.unwrap_or_else(|_| Err("its session ended".into()))
    }

    /// Interrupts its turn and ends its process; returns once that is done.
    /// A queued or blocked worker has no process yet and transitions directly to stopped.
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
        let (done, rx) = oneshot::channel();
        self.cmd(Cmd::Stop { done });
        let _ = rx.await;
    }

    /// Start its agent process without a message: adopt does this before it ends the user's session.
    /// Whether the process is up (one that exits right after the handshake shows here, not as an error).
    pub async fn start(self: &Arc<Self>) -> Result<bool, String> {
        let (done, rx) = oneshot::channel();
        self.cmd(Cmd::Start { done });
        rx.await.unwrap_or_else(|_| Err("its session ended".into()))?;
        tokio::time::sleep(START_SETTLE).await;
        let (done, rx) = oneshot::channel();
        self.cmd(Cmd::Up { done });
        Ok(rx.await.unwrap_or(false))
    }

    /// Close its process without a word to anyone (a start adopt takes back); its session task ends too.
    pub async fn let_go(self: &Arc<Self>) {
        self.close().await;
        *self.tx.lock().unwrap() = None;
    }

    /// Close its process, if one runs, and wait until it has exited: two agent processes must never run one session.
    async fn close(&self) {
        let tx = self.tx.lock().unwrap().clone();
        if let Some(tx) = tx.filter(|t| !t.is_closed()) {
            let (done, rx) = oneshot::channel();
            if tx.send(Cmd::Close { done }).is_ok() {
                let _ = rx.await;
            }
        }
    }

    /// The session is open on the server (after Open on server): its terminal window is still there, or a running
    /// The agent holds the session (a trust prompt delays that, hence the window check). Blocking.
    pub fn on_server(&self) -> bool {
        if self.state() != "laptop" {
            return false;
        }
        if let Some(d) = self.pool().plugins.windows()
            && d.window_open(&self.rec().server_window) == Some(true)
        {
            return true;
        }
        let sid = self.rec().session_id;
        if self.agent().is_some() {
            return sessions::open_outside(&sid);
        }
        sessions::live(&Own::new()).iter().any(|s| s.is(&sid))
    }

    async fn open_on_server(self: &Arc<Self>) -> bool {
        let w = self.clone();
        tokio::task::spawn_blocking(move || w.on_server()).await.unwrap_or(false)
    }

    /// Lend the session to the user: resume it in a terminal window on the server.
    /// It stays a shikigami: once the window is closed, the next message resumes it here.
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

    /// Give the session to the user for good: it opens like a loan, but as one of their sessions under its own name.
    /// No reports, no resume, no messages from seimei; adopting the session makes it this shikigami again.
    pub async fn release(self: &Arc<Self>) -> Result<Option<Value>, String> {
        if self.state() == "released" {
            return Err("it is your session already".into());
        }
        // Lent already: that window becomes theirs as it is.
        let win = if self.open_on_server().await {
            None
        } else {
            let name = self.name();
            // The default harness takes the session's name on the command line; an ACP agent keeps its own title.
            let extra: Vec<&str> = if self.agent().is_none() { vec!["--name", &name] } else { vec![] };
            self.to_server(&name, &extra, Some(&name)).await?
        };
        let r = self.rec();
        let path = transcript(&r.session_id, &r.cwd);
        let offset = path.as_deref().and_then(|p| std::fs::metadata(p).ok()).map_or(0, |m| m.len());
        let window = win.as_ref().map_or_else(|| r.server_window.clone(), |w| w["id"].clone());
        let at = path.as_ref().map(|p| p.display().to_string());
        self.set("released", |r| {
            r.summary = "You took it over.".into();
            r.question = None;
            r.server_window = window;
            r.released = Some(Released { at: now(), path: at, offset });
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

    /// Stop it if it works, let go of its process, and resume the session in a terminal on the server.
    /// rename: the session's new title, written before it resumes (a resume keeps the title its transcript names last).
    async fn to_server(
        self: &Arc<Self>,
        title: &str,
        extra: &[&str],
        rename: Option<&str>,
    ) -> Result<Option<Value>, String> {
        self.pool().resume_argv(self)?;
        if !self.rec().started {
            return Err("it has no session yet".into());
        }
        if ACTIVE.contains(&self.state().as_str()) {
            self.stop().await;
            let mut tries = 0;
            while ACTIVE.contains(&self.state().as_str()) {
                if tries == 150 {
                    return Err("it did not stop in 30 s".into());
                }
                tries += 1;
                tokio::time::sleep(Duration::from_millis(200)).await;
            }
        }
        self.close().await;
        if let Some(name) = rename.filter(|_| self.agent().is_none()) {
            let r = self.rec();
            if let Some(path) = transcript(&r.session_id, &r.cwd) {
                retitle(&path, &r.session_id, name).map_err(|e| format!("could not rename its session: {e}"))?;
            }
        }
        self.pool().open_terminal(self, title, extra).await
    }

    /// Change its effort, model and/or wakeup muting without restarting the task.
    /// The model switches at its next request; the effort through the harness's effort command at the next turn boundary (sent mid-turn it would reach the model as text).
    /// Its log and its record keep what changed.
    pub async fn tune(
        self: &Arc<Self>,
        effort: Option<&str>,
        model: Option<&str>,
        quiet: Option<bool>,
        channels: Option<Vec<String>>,
        max_channel_messages: Option<u32>,
        by: &str,
    ) -> Result<Vec<String>, String> {
        if self.state() == "released" {
            return Err(format!("{} is now your own session.", self.name()));
        }
        let channels = match channels {
            Some(raw) => Some(normalize_channels(&raw)?),
            None => None,
        };
        if let Some(cap) = max_channel_messages
            && !(1..=HARD_MAX_CHANNEL_MESSAGES).contains(&cap)
        {
            return Err(format!("max_channel_messages must be between 1 and {HARD_MAX_CHANNEL_MESSAGES}"));
        }
        if effort.is_some() || model.is_some() {
            if let Some(agent_name) = self.agent() {
                let models = self
                    .pool()
                    .agents
                    .get()
                    .and_then(|m| m.get(&agent_name))
                    .map(|a| a.models.clone())
                    .unwrap_or_default();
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
        let (done, rx) = oneshot::channel();
        let (effort, model) = (effort.map(String::from), model.map(String::from));
        self.cmd(Cmd::Tune { effort, model, quiet, channels, max_channel_messages, by: by.into(), done });
        rx.await.unwrap_or_else(|_| Err("its session ended".into()))
    }

    /// The user changed its mode on the Agents page; a running session switches at once.
    pub async fn set_mode(self: &Arc<Self>, mode: &str) -> Result<(), String> {
        if !crate::permissions::MODES.contains(&mode) {
            return Err(format!("mode is one of {}", crate::permissions::MODES.join(", ")));
        }
        let (done, rx) = oneshot::channel();
        self.cmd(Cmd::SetMode { mode: mode.into(), done });
        rx.await.unwrap_or_else(|_| Err("its session ended".into()))
    }

    /// About NUDGE_AFTER tool calls into a task with no step list: remind it once (per task).
    fn nudge(&self, inp: &Value) -> Value {
        if self.rec().ephemeral {
            return json!({});
        }
        let task = {
            let board = self.pool().board.clone();
            let board = board.lock().unwrap();
            board.current(&self.id).map(|t| (t.id.clone(), t.steps.is_empty()))
        };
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
        let nudge = if self.agent().is_some() {
            format!(
                "seimei: you have made about {NUDGE_AFTER} tool calls on this task without a step list. Write one now \
                 (3-8 steps) and keep it current: it shows live on the user's board."
            )
        } else {
            format!(
                "seimei: you have made about {NUDGE_AFTER} tool calls on this task without a step list. Write one now \
                 (3-8 steps, {}) and keep it current with {}: it shows live on the user's board.",
                harness::TODO_TOOLS[0],
                harness::TODO_TOOLS[1]
            )
        };
        harness::after_tool_context(&nudge)
    }

    /// Its own tools, supporting async peer and channel messaging without starving the blocking thread pool.
    async fn call_async(self: &Arc<Self>, name: &str, a: &Value) -> Value {
        if name == "message_peer" {
            return self.message_peer(a).await;
        }
        if name == "broadcast_channel" {
            return self.broadcast_channel(a).await;
        }
        let (w, name, a) = (self.clone(), name.to_string(), a.clone());
        tokio::task::spawn_blocking(move || w.call(&name, &a))
            .await
            .unwrap_or_else(|e| crate::tools::text(&format!("The tool failed: {e}"), true))
    }

    /// Closes an idle process without disturbing active turns or background shells, waiting until it exits.
    async fn evict_idle(&self) {
        let tx = self.tx.lock().unwrap().clone();
        if let Some(tx) = tx.filter(|t| !t.is_closed()) {
            let (done, rx) = oneshot::channel();
            if tx.send(Cmd::EvictIdleWait { done }).is_ok() {
                let _ = rx.await;
            }
        }
    }

    /// Resolves a linked or same-channel peer target by id or name, enforcing allowlist, archive state, and symmetry.
    fn find_peer(&self, key: &str) -> Result<(Arc<Worker>, Option<String>), String> {
        let key = key.trim();
        if key.is_empty() {
            return Err("message_peer needs a peer worker id or name.".into());
        }
        let pool = self.pool();
        let my_rec = self.rec();
        if my_rec.can_message.is_empty() && my_rec.channels.is_empty() {
            return Err(format!("not allowed to message {key} (no linked peers in can_message allowlist)."));
        }
        let mut candidates: Vec<Arc<Worker>> = vec![];
        for id in &my_rec.can_message {
            if let Some(w) = pool.get(id)
                && !candidates.iter().any(|x| x.id == w.id)
            {
                candidates.push(w);
            }
        }
        if !my_rec.channels.is_empty() {
            for w in pool.all() {
                if w.id == self.id || w.is_thread() || candidates.iter().any(|x| x.id == w.id) {
                    continue;
                }
                let wr = w.rec();
                if !pool.archive.worker(&wr) && wr.state != "released" && shared_channel(&my_rec, &wr).is_some() {
                    candidates.push(w);
                }
            }
        }
        let target = if let Some(exact) = candidates.iter().find(|w| w.id == key) {
            Some(exact.clone())
        } else {
            let mut named: Vec<Arc<Worker>> = candidates.into_iter().filter(|w| w.name() == key).collect();
            named.sort_by(|a, b| a.rec().created.total_cmp(&b.rec().created));
            named.pop()
        };
        let Some(target) = target else {
            return match pool.find(key) {
                Some(w) if w.id == self.id => Err("cannot message yourself with message_peer.".into()),
                Some(w) => {
                    let wr = w.rec();
                    if shared_channel(&my_rec, &wr).is_some() {
                        if pool.archive.worker(&wr) {
                            return Err(format!("{} is archived and cannot receive peer messages.", wr.name));
                        }
                        if wr.state == "released" {
                            return Err(format!(
                                "{} is released to the user and cannot receive peer messages.",
                                wr.name
                            ));
                        }
                    }
                    Err(format!("not allowed to message {key} (not in can_message allowlist or shared channel)."))
                }
                None => Err(format!("no linked peer shikigami \"{key}\".")),
            };
        };
        if target.id == self.id {
            return Err("cannot message yourself with message_peer.".into());
        }
        if target.is_thread() {
            return Err("side threads cannot receive peer messages.".into());
        }
        let target_rec = target.rec();
        if pool.archive.worker(&target_rec) {
            return Err(format!("{} is archived and cannot receive peer messages.", target_rec.name));
        }
        if target_rec.state == "released" {
            return Err(format!("{} is released to the user and cannot receive peer messages.", target_rec.name));
        }
        let sym = my_rec.can_message.iter().any(|id| id == &target.id)
            && target_rec.can_message.iter().any(|id| id == &self.id);
        let shared = shared_channel(&my_rec, &target_rec);
        if !sym && shared.is_none() {
            return Err(format!("not allowed to message {} (link is not symmetric).", target_rec.name));
        }
        Ok((target, if sym { None } else { shared }))
    }

    async fn message_peer(self: &Arc<Self>, a: &Value) -> Value {
        let text = crate::tools::text;
        if self.is_thread() {
            return text("side threads cannot send peer messages.", true);
        }
        let target_key = {
            let w = as_text(&a["worker"]).trim().to_string();
            if w.is_empty() { as_text(&a["target"]).trim().to_string() } else { w }
        };
        let msg_text = as_text(&a["text"]).trim().to_string();
        if msg_text.is_empty() {
            return text("message_peer needs non-empty text.", true);
        }
        let rotate = a["rotate"].as_bool().unwrap_or(false);
        if target_key.starts_with('#') {
            if rotate {
                return text("rotate=true is only supported for a single peer, not a #channel broadcast.", true);
            }
            return self.broadcast_channel_inner(&target_key, &msg_text).await;
        }
        let (target, via_channel) = match self.find_peer(&target_key) {
            Ok(t) => t,
            Err(e) => return text(&e, true),
        };
        let pool = self.pool();
        let sender_name = self.name();
        let (target_name_before, target_id_before) = (target.name(), target.id.clone());
        let turn_gen = self.send_gen.load(Ordering::SeqCst);
        let delivered = if rotate {
            // Peer rotate reserves the hop under target.worktree_lock.write() + peer_lock so concurrent rotates cannot leak hops.
            match pool.rotate_from_peer(&target, self, &msg_text).await {
                Ok((fresh, hop, cap)) => Ok((fresh.name(), fresh.id.clone(), hop, cap)),
                Err(PeerRotateErr::Escalated(msg)) => return text(&msg, true),
                Err(PeerRotateErr::Failed(e)) => Err(e),
            }
        } else {
            // Hold target.worktree_lock.read() across archive/symmetry checks and send so rotate cannot archive target mid-flight.
            let target_wt = target.worktree_lock.read().await;
            let (hop, cap) = match self.reserve_peer_hop(&pool, &target) {
                Ok(v) => v,
                Err(msg) => return text(&msg, true),
            };
            let header = format!(
                "[peer {sender_name} ({}), hop {hop}/{cap} - reply with mcp__shikigami__message_peer or end your turn to report to seimei]",
                self.id
            );
            let body = format!("{header}\n\n{msg_text}");
            let asked = target.state() == "asking";
            let shown = format!("[from peer {sender_name} ({}), hop {hop}/{cap}]\n{msg_text}", self.id);
            let mut extra = Map::new();
            extra.insert("from_worker".into(), json!(self.id));
            extra.insert("from_name".into(), json!(sender_name));
            extra.insert("peer_hop".into(), json!(hop));
            extra.insert("peer_cap".into(), json!(cap));
            if let Some(ch) = &via_channel {
                extra.insert("channel".into(), json!(ch));
            }
            let res = target.send_locked(&body, Some(&shown), vec![], extra, &target_wt).await.map(|()| {
                if asked {
                    let _ = pool.events.add(json!({
                        "type": "worker",
                        "event": "settled",
                        "worker": target.id,
                        "name": target.name(),
                        "by": sender_name,
                    }));
                }
                (target.name(), target.id.clone(), hop, cap)
            });
            drop(target_wt);
            if res.is_err() {
                {
                    let _guard = pool.peer_lock.lock().unwrap();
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
                let mut ev = json!({
                    "type": "peer_message",
                    "from_worker": self.id,
                    "from_name": sender_name,
                    "to_worker": target_id,
                    "to_name": target_name,
                    "hop": hop,
                    "cap": cap,
                    "rotated": rotate,
                    "text": chars(&msg_text, 4000),
                });
                if let Some(ch) = &via_channel {
                    ev["channel"] = json!(ch);
                }
                self.add(ev.clone());
                let _ = pool.events.add(ev);
                // Passive note only: intermediate peer hops must not wake the dispatcher.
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

    async fn broadcast_channel(self: &Arc<Self>, a: &Value) -> Value {
        let ch = as_text(&a["channel"]).trim().to_string();
        let msg = as_text(&a["text"]).trim().to_string();
        self.broadcast_channel_inner(&ch, &msg).await
    }

    async fn broadcast_channel_inner(self: &Arc<Self>, raw_channel: &str, msg_text: &str) -> Value {
        let text = crate::tools::text;
        let turn_gen = self.send_gen.load(Ordering::SeqCst);
        if self.is_thread() {
            return text("side threads cannot broadcast to channels.", true);
        }
        if msg_text.is_empty() {
            return text("broadcast_channel needs non-empty text.", true);
        }
        let channel = match normalize_channel(raw_channel) {
            Ok(c) => c,
            Err(e) => return text(&e, true),
        };
        let pool = self.pool();
        let sender_name = self.name();
        let (msg_num, cap, recipients, prev_last) = {
            let mut state = pool.peer_lock.lock().unwrap();
            let my_rec = self.rec();
            if !my_rec.channels.contains(&channel) {
                return text(&format!("not a member of channel #{channel}."), true);
            }
            let all = pool.all();
            let all_recs: Vec<(Arc<Worker>, Record)> = all.into_iter().map(|w| {
                let r = w.rec();
                (w, r)
            }).collect();
            let recipients: Vec<Arc<Worker>> = all_recs
                .iter()
                .filter(|(w, r)| {
                    w.id != self.id
                        && !w.is_thread()
                        && !pool.archive.worker(r)
                        && r.state != "released"
                        && r.channels.contains(&channel)
                })
                .map(|(w, _)| w.clone())
                .collect();
            if recipients.is_empty() {
                return text(&format!("no other active workers in channel #{channel}."), true);
            }
            let at = now();
            let last_key = (channel.clone(), self.id.clone());
            if let Some((last_at, last_text)) = state.channel_last.get(&last_key) {
                let dt = at - *last_at;
                if last_text == msg_text && dt < CHANNEL_DEDUPE_SECS {
                    return text(
                        &format!("Duplicate broadcast to #{channel} suppressed (already sent recently)."),
                        true,
                    );
                }
                if state.channel_cooldown_secs > 0.0 && dt < state.channel_cooldown_secs {
                    return text(
                        &format!(
                            "Cooldown active on #{channel}; wait briefly before broadcasting again."
                        ),
                        true,
                    );
                }
            }
            let active_recs = all_recs
                .iter()
                .map(|(_, r)| r)
                .filter(|r| r.thread.is_none() && !pool.archive.worker(r) && r.state != "released");
            let cap = channel_cap(active_recs, &channel);
            let used: u32 = all_recs
                .iter()
                .map(|(_, r)| r.channel_turns.get(&channel).copied().unwrap_or(0))
                .fold(0u32, u32::saturating_add);
            if used >= cap {
                let notice = format!(
                    "hit max_channel_messages ({used}/{cap}) in #{channel} - escalating to seimei"
                );
                self.add(json!({"type": "system", "level": "warn", "text": notice}));
                let _ = pool.events.add(json!({"type": "system", "level": "warn", "text": format!("{sender_name} {notice}")}));
                let wake_line = format!("shikigami {sender_name} ({}) {notice}", self.id);
                // Always wake the dispatcher on circuit-breaker escalation, even for quiet workers.
                pool.notify(&wake_line, true, Some(&format!("channel_cap:{channel}")));
                return text(
                    &format!(
                        "Channel #{channel} message limit reached ({used}/{cap}); escalated to seimei. End your turn now."
                    ),
                    true,
                );
            }
            self.edit(|r| {
                let count = r.channel_turns.entry(channel.clone()).or_insert(0);
                *count = count.saturating_add(1);
            });
            let prev = state.channel_last.insert(last_key, (at, msg_text.to_string()));
            (used + 1, cap, recipients, prev)
        };

        let header = format!(
            "[channel #{channel} from {sender_name} ({}), msg {msg_num}/{cap} - reply with mcp__shikigami__broadcast_channel or mcp__shikigami__message_peer, or end your turn to report to seimei]",
            self.id
        );
        let body = format!("{header}\n\n{msg_text}");
        let shown = format!("[from #{channel} - {sender_name} ({}), msg {msg_num}/{cap}]\n{msg_text}", self.id);
        let mut delivered: Vec<(String, String)> = vec![];
        let mut failed: Vec<(String, String)> = vec![];
        for target in recipients {
            let asked = target.state() == "asking";
            let mut extra = Map::new();
            extra.insert("from_worker".into(), json!(self.id));
            extra.insert("from_name".into(), json!(sender_name));
            extra.insert("channel".into(), json!(channel));
            extra.insert("peer_hop".into(), json!(msg_num));
            extra.insert("peer_cap".into(), json!(cap));
            match target.send_with(&body, Some(&shown), vec![], extra).await {
                Ok(()) => {
                    if asked {
                        let _ = pool.events.add(json!({
                            "type": "worker",
                            "event": "settled",
                            "worker": target.id,
                            "name": target.name(),
                            "by": sender_name,
                        }));
                    }
                    delivered.push((target.id.clone(), target.name()));
                }
                Err(e) => failed.push((target.name(), e)),
            }
        }
        if delivered.is_empty() {
            {
                let mut state = pool.peer_lock.lock().unwrap();
                self.edit(|r| dec_peer_turn(&mut r.channel_turns, &channel));
                let key = (channel.clone(), self.id.clone());
                match prev_last {
                    Some(prev) => {
                        state.channel_last.insert(key, prev);
                    }
                    None => {
                        state.channel_last.remove(&key);
                    }
                }
            }
            pool.changed_workers();
            let errs: Vec<String> = failed.into_iter().map(|(n, e)| format!("{n}: {e}")).collect();
            return text(&format!("Could not broadcast to #{channel}: {}", errs.join("; ")), true);
        }
        self.mark_handed_off(turn_gen);
        let recipient_names: Vec<String> = delivered.iter().map(|(_, n)| n.clone()).collect();
        let recipient_ids: Vec<String> = delivered.iter().map(|(id, _)| id.clone()).collect();
        let ev = json!({
            "type": "channel_message",
            "channel": channel,
            "from_worker": self.id,
            "from_name": sender_name,
            "recipients": recipient_names,
            "recipient_ids": recipient_ids,
            "hop": msg_num,
            "cap": cap,
            "text": chars(msg_text, 4000),
        });
        self.add(ev.clone());
        let _ = pool.events.add(ev);
        // Passive note only: intermediate channel broadcasts must not wake the dispatcher.
        pool.tell(
            &self.id,
            &format!("broadcast to #{channel} ({}), msg {msg_num}/{cap}", recipient_names.join(", ")),
            false,
            Some(&format!("channel:{channel}:{}", self.id)),
        );
        pool.changed_workers();
        let fail_note = if failed.is_empty() {
            String::new()
        } else {
            let errs: Vec<String> = failed.into_iter().map(|(n, e)| format!("{n}: {e}")).collect();
            format!(" Failed: {}.", errs.join("; "))
        };
        text(
            &format!(
                "Broadcast to #{channel} ({}), msg {msg_num}/{cap}.{fail_note} End your turn now without extra report text if waiting for replies.",
                recipient_names.join(", ")
            ),
            false,
        )
    }

    /// Validates archive status, symmetric peer link (or shared channel), and max_peer_turns under peer_lock, reserving one hop on success.
    fn reserve_peer_hop(&self, pool: &Pool, target: &Worker) -> Result<(u32, u32), String> {
        let sender_name = self.name();
        let target_name = target.name();
        let target_id = target.id.clone();
        let _guard = pool.peer_lock.lock().unwrap();
        let a_rec = self.rec();
        let b_rec = target.rec();
        if pool.archive.worker(&b_rec) {
            return Err(format!("{target_name} is archived and cannot receive peer messages."));
        }
        let sym = a_rec.can_message.iter().any(|id| id == &target_id)
            && b_rec.can_message.iter().any(|id| id == &self.id);
        if !sym && shared_channel(&a_rec, &b_rec).is_none() {
            return Err(format!("not allowed to message {target_name} (link is not symmetric)."));
        }
        let cap = peer_cap(&a_rec, &b_rec);
        let sent_ab = a_rec.peer_turns.get(&target_id).copied().unwrap_or(0);
        let sent_ba = b_rec.peer_turns.get(&self.id).copied().unwrap_or(0);
        let used = sent_ab.saturating_add(sent_ba);
        if used >= cap {
            let notice =
                format!("hit max_peer_turns ({used}/{cap}) messaging {target_name} ({target_id}) - escalating to seimei");
            self.add(json!({"type": "system", "level": "warn", "text": notice}));
            let _ = pool.events.add(json!({"type": "system", "level": "warn", "text": format!("{sender_name} {notice}")}));
            let wake_line = format!("shikigami {sender_name} ({}) {notice}", self.id);
            // Always wake the dispatcher on circuit-breaker escalation, even for quiet workers.
            pool.notify(&wake_line, true, Some(&format!("peer_cap:{}:{}", self.id, target_id)));
            return Err(format!(
                "Peer turn limit reached ({used}/{cap} with {target_name}); escalated to seimei. End your turn now."
            ));
        }
        self.edit(|r| {
            let count = r.peer_turns.entry(target_id).or_insert(0);
            *count = count.saturating_add(1);
        });
        Ok((used + 1, cap))
    }

    /// Its own tools: ask, board, show_image, send_file, show_artifact, after_reboot.
    fn call(&self, name: &str, a: &Value) -> Value {
        let text = crate::tools::text;
        match name {
            "show_image" | "send_file" => {
                let pool = self.pool();
                let from = json!({"from": self.name(), "worker": self.id, "lane": "c"});
                let r = crate::tools::share(&pool.events, &pool.files, &pool.uploads, &pool.denied(), name, a, from);
                if r["isError"] != true {
                    let what = if name == "show_image" { "an image" } else { "a file" };
                    let caption = as_text(&a["caption"]);
                    let caption =
                        if caption.is_empty() { String::new() } else { format!(": {}", chars(&caption, 200)) };
                    pool.tell(&self.id, &format!("showed the user {what}{caption}"), false, None);
                }
                r
            }
            "show_artifact" => {
                let pool = self.pool();
                let from = json!({"from": self.name(), "worker": self.id, "lane": "c"});
                let r = crate::tools::share_artifact(&pool.events, &pool.artifacts, &pool.denied(), a, from);
                if r["isError"] != true {
                    let title = chars(as_text(&a["title"]).trim(), 200);
                    let suffix = if title.is_empty() { String::new() } else { format!(": {title}") };
                    pool.tell(&self.id, &format!("showed the user an artifact{suffix}"), false, None);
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
                let note = as_text(&a["note"]).trim().to_string();
                let Some(watches) = self.pool().watches.get().cloned() else {
                    return text("seimei cannot keep notes now", true);
                };
                let rule = crate::watches::NewRule {
                    trigger: "after_reboot".into(),
                    note,
                    by: format!("shikigami {}", self.name()),
                    level: "normal".into(),
                    ..Default::default()
                };
                match watches.add(rule) {
                    Ok(r) => {
                        let left = crate::watches::mins(r["expires"].as_f64().unwrap_or(0.0) - now());
                        text(
                            &format!(
                                "Noted: seimei hears it at its first start after a reboot, if one comes within {left}."
                            ),
                            false,
                        )
                    }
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

/// A shikigami's session and its turn: owned by its task.
struct Session {
    w: Arc<Worker>,
    pool: Arc<Pool>,
    session: Option<Box<dyn Harness>>,
    /// A turn runs on the connected harness.
    turn: bool,
    /// True once `Ev::Usage` already incremented `r.turns` for the running turn.
    turn_counted: bool,
    /// Streamed text chunks (`Ev::Text`), flushed on pause or boundary; `streamed` marks the current reply as chunked.
    chunk: String,
    chunk_until: Option<Instant>,
    streamed: bool,
    /// The message the chunks make so far (a pause may say it in parts): its report is all of it.
    message: String,
    stopping: bool,
    stop_due: Option<Instant>,
    last_text: String,
    turn_text: bool,
    /// Subagents still working in the background: the turn may end before they report back.
    tasks: HashMap<String, String>,
    /// Background shells still running: they live in its process, so it stays up until they end.
    shells: HashSet<String>,
    /// Its turn ended while shells ran: the report waits for them, then for a turn that reads their output.
    shell_wait: bool,
    /// TaskCreate calls waiting for their result, which names the step's id.
    steps: HashMap<String, String>,
    grace: Option<Instant>,
    idle: Option<Instant>,
    /// Wall-clock deadline for `timeout_mins`, and whether the wrap-up nudge already went out.
    timeout_due: Option<Instant>,
    timeout_nudged: bool,
    timed_out: bool,
    /// A side thread's quiet turn runs: its answer goes here, not to the log.
    aside: Option<oneshot::Sender<Result<String, String>>>,
    /// Tracks consecutive `manage_task`/`schedule`-only tool rounds to steer reactive waiting once.
    polling: PollingDetector,
    /// True while a turn-boundary cap compaction `/compact` runs on an Antigravity worker.
    compacting_cap: bool,
    /// Suppresses immediate repeat cap compaction after a compaction just ran.
    just_compacted: bool,
    /// Context size recorded at the last compaction (or post-compact trough) to prevent repeat re-compaction loops.
    last_compact_ctx: Option<i64>,
    /// Follow-up sends deferred while `compacting_cap` runs so they execute cleanly after compaction ends.
    deferred_sends: VecDeque<DeferredSend>,
    /// True after a compaction so the next follow-up message re-injects the concise worker closing contract.
    contract_due: bool,
}

struct DeferredSend {
    text: String,
    shown: Option<String>,
    files: Vec<Value>,
    extra: Map<String, Value>,
    done: oneshot::Sender<Result<(), String>>,
}

/// Keeps the `WARM_IDLE_CAP` most-recently-finished idle Antigravity workers connected, evicting oldest above cap.
#[derive(Default)]
struct WarmPool {
    order: VecDeque<String>,
}

impl WarmPool {
    fn touch(&mut self, id: &str, cap: usize) -> Vec<String> {
        self.order.retain(|x| x != id);
        self.order.push_back(id.to_string());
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

/// Detects `>= 2` consecutive `manage_task`/`schedule`-only tool rounds and emits a reactive-wait steer once.
#[derive(Default)]
struct PollingDetector {
    in_flight: usize,
    saw_tool: bool,
    batch_poll_only: bool,
    consecutive_poll_batches: u32,
    steered: bool,
}

fn is_poll_tool(name: &str) -> bool {
    matches!(name, "manage_task" | "schedule" | "TaskOutput")
        || name.ends_with("__manage_task")
        || name.ends_with("__schedule")
}

impl PollingDetector {
    fn on_tool(&mut self, name: &str) {
        if is_poll_tool(name) {
            if self.in_flight == 0 {
                self.batch_poll_only = true;
            }
        } else {
            self.batch_poll_only = false;
            self.consecutive_poll_batches = 0;
            self.steered = false;
        }
        self.in_flight += 1;
        self.saw_tool = true;
    }

    fn on_result(&mut self) -> Option<&'static str> {
        self.in_flight = self.in_flight.saturating_sub(1);
        if self.in_flight == 0 && self.saw_tool {
            self.settle_batch()
        } else {
            None
        }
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

/// Effective Antigravity context compaction cap for a worker, honoring lower explicit caps and defaulting to 280k.
fn agy_worker_cap(context_cap: &str) -> i64 {
    let parsed = CONTEXTS.iter().find(|c| c.0 == context_cap).map(|c| c.1 as i64);
    match parsed {
        Some(n) if n > 0 && n < AGY_WORKER_CONTEXT_CAP => n,
        _ => AGY_WORKER_CONTEXT_CAP,
    }
}

/// Whether a worker turn boundary should trigger cap compaction: requires `>= cap` and `>= last_compact_ctx + 30k`.
fn should_worker_cap_compact(used: i64, cap: i64, just_compacted: bool, last_compact_ctx: Option<i64>) -> bool {
    if just_compacted || cap <= 0 || used < cap {
        return false;
    }
    last_compact_ctx.is_none_or(|prev| used >= prev.saturating_add(COMPACT_GROWTH_MIN))
}

/// Disambiguated name for a rotated replacement worker (`foo` -> `foo-r2`, `foo-r2` -> `foo-r3`).
fn rotated_name(name: &str) -> String {
    let (base, next) = match name.rsplit_once("-r") {
        Some((b, n)) if !b.is_empty() && n.chars().all(|c| c.is_ascii_digit()) => {
            (b, n.parse::<u32>().unwrap_or(1).saturating_add(1))
        }
        _ => (name, 2),
    };
    let suffix = format!("-r{next}");
    let keep = 32usize.saturating_sub(suffix.len());
    let head: String = base.chars().take(keep).collect();
    slug(&format!("{}{suffix}", head.trim_end_matches('-')))
}

/// Writes `<workers_dir>/<id>.report.md` when a worker's final message exceeds `END_WAKEUP_CHARS`.
/// Clears any stale report file when the new message fits inline.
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

/// Formats a worker's `done`/`failed` wakeup with up to 1500 chars of its report, edited file paths, and optional full-report path.
fn format_end_wakeup(verb: &str, text: &str, log_path: &Path, report_path: Option<&Path>) -> String {
    let summary = chars(text.trim(), END_WAKEUP_CHARS);
    let mut out = format!("{verb}: {summary}");
    let (files, overflow) = crate::tools::edited_files_from_log(log_path, END_WAKEUP_FILES);
    if !files.is_empty() {
        let mut line = files.join(", ");
        if overflow > 0 {
            line.push_str(&format!(" (+{overflow} more)"));
        }
        out.push_str(&format!("\nedited files: {line}"));
    }
    if let Some(rp) = report_path {
        out.push_str(&format!("\nfull report: {}", rp.display()));
    }
    out
}

/// The next event of a process that runs; without one, nothing ever.
async fn next<T>(recv: Option<impl Future<Output = Option<T>>>) -> Option<T> {
    match recv {
        Some(r) => r.await,
        None => std::future::pending().await,
    }
}

impl Session {
    fn new(w: Arc<Worker>) -> Session {
        let timeout_due = deadline_instant(w.rec().timeout_at);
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
            compacting_cap: false,
            just_compacted: false,
            last_compact_ctx: None,
            deferred_sends: VecDeque::new(),
            contract_due: false,
        }
    }

    async fn run(mut self, mut rx: mpsc::UnboundedReceiver<Cmd>) {
        loop {
            let (grace, idle, chunk, stop_due, timeout_due) =
                (self.grace, self.idle, self.chunk_until, self.stop_due, self.timeout_due);
            tokio::select! {
                cmd = rx.recv() => match cmd {
                    Some(c) => self.command(c).await,
                    None => return,
                },
                ev = next(self.session.as_mut().map(|h| h.recv())) => match ev {
                    Some(ev) => self.handle(ev).await,
                    None => self.ended().await,
                },
                _ = sleep_until(grace.unwrap_or_else(far)), if grace.is_some() => self.settle(),
                _ = sleep_until(chunk.unwrap_or_else(far)), if chunk.is_some() => self.flush_chunk(),
                _ = sleep_until(stop_due.unwrap_or_else(far)), if stop_due.is_some() => self.stop_timed_out().await,
                _ = sleep_until(timeout_due.unwrap_or_else(far)), if timeout_due.is_some() => self.on_timeout().await,
                _ = sleep_until(idle.unwrap_or_else(far)), if idle.is_some() => {
                    // Close an idle session's process; the next message resumes it.
                    self.idle = None;
                    if !ACTIVE.contains(&self.w.state().as_str()) && self.shells.is_empty() {
                        self.close().await;
                    }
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
        // Keep the session's token across idle disconnects so resumes send the same MCP credentials.
        self.pool.plugins.disconnect(&self.w.name(), Some(&self.w.id));
        self.turn = false;
        self.turn_counted = false;
        self.stopping = false;
        self.stop_due = None;
        self.chunk.clear();
        self.chunk_until = None;
        self.streamed = false;
        self.shells.clear();
        self.shell_wait = false;
        self.timeout_due = None;
        self.timeout_nudged = false;
        self.timed_out = false;
        self.compacting_cap = false;
        while let Some(d) = self.deferred_sends.pop_front() {
            let _ = d.done.send(Err("its session ended".into()));
        }
    }

    /// Records a system note when queued mid-turn messages were dropped, returning the suffix for failure reports.
    fn note_dropped(&self, n: usize) -> String {
        let unsent = match n {
            0 => return String::new(),
            1 => " The message sent during the turn did not go.".to_string(),
            n => format!(" The {n} messages sent during the turn did not go."),
        };
        self.w.add(json!({"type": "system", "text": unsent.trim()}));
        unsent
    }

    /// The stream ended: the agent process is gone.
    async fn ended(&mut self) {
        let stopping = self.stopping;
        let dropped = self.session.as_mut().map_or(0, |h| h.clear_queued());
        self.close().await;
        if let Some(done) = self.aside.take() {
            let _ = done.send(Err("its process exited".into()));
        }
        self.note_dropped(dropped);
        if stopping && stoppable(&self.w.state()) {
            self.stopped();
        } else if self.w.is_thread() && stoppable(&self.w.state()) {
            self.w.add(json!({"type": "system", "level": "error", "text": "Its process exited mid-turn"}));
            self.w.set("idle", |_| {});
        } else if stoppable(&self.w.state()) {
            self.w.set("failed", |r| r.summary = "The session's process exited.".into());
            self.pool.report(&self.w, "failed", "The session's process exited mid-turn (crashed or killed).");
        }
    }

    /// A cancelled turn did not end in time: close the hung session and settle as stopped.
    async fn stop_timed_out(&mut self) {
        self.stop_due = None;
        if !self.stopping {
            return;
        }
        self.tasks.clear();
        self.grace = None;
        self.shell_wait = false;
        let dropped = self.session.as_mut().map_or(0, |h| h.clear_queued());
        self.note_dropped(dropped);
        self.close().await;
        if stoppable(&self.w.state()) {
            self.stopped();
        }
    }

    async fn command(&mut self, c: Cmd) {
        match c {
            Cmd::Send { text, shown, files, extra, done } => {
                if self.compacting_cap {
                    self.deferred_sends.push_back(DeferredSend { text, shown, files, extra, done });
                } else {
                    let _ = done.send(self.send(&text, shown, files, extra).await);
                }
            }
            Cmd::Quiet { text, done } => self.quiet_turn(&text, done).await,
            Cmd::Stop { done } => {
                self.stop().await;
                let _ = done.send(());
            }
            Cmd::Tune { effort, model, quiet, channels, max_channel_messages, by, done } => {
                let _ = done.send(self.tune(effort, model, quiet, channels, max_channel_messages, &by).await);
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
                self.idle = None;
                self.grace = None;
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

    /// Sends `text` to the connected harness, reconnecting once if a previously connected child died before the write.
    pub(super) async fn write_prompt(&mut self, text: &str) -> Result<(), String> {
        let was_connected = self.session.is_some();
        self.connect().await?;
        let res = self.session.as_mut().expect("a session").send(text, &[]);
        match res {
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
        self.just_compacted = false;
        // Warm a cold log back up when a finished or archived worker receives a new message.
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
            text.to_string()
        };
        // The user's style rides on every message, for the model only (its log has what the user saw).
        let styled = crate::style::with(&body, &crate::style::text(self.pool.state()));
        let was_turn = self.turn;
        if !was_turn && self.shells.is_empty() && self.w.tools_stale.load(Ordering::SeqCst) {
            self.close().await;
        }
        self.write_prompt(&styled).await?;
        // Advance send_gen on every incoming message so an in-flight message_peer from the prior turn cannot suppress this report.
        self.w.send_gen.fetch_add(1, Ordering::SeqCst);
        self.w.clear_handed_off();
        self.stopping = false;
        self.stop_due = None;
        self.grace = None;
        if !was_turn {
            self.last_text.clear();
            self.message.clear();
            if self.timeout_due.is_none() {
                self.timeout_due = deadline_instant(self.w.rec().timeout_at);
                self.timeout_nudged = false;
                self.timed_out = false;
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
        let started = self.w.rec().started;
        let h = crate::harness::connect(self.w.spec()?).await?;
        self.w.tools_stale.store(false, Ordering::SeqCst);
        let r = self.w.rec();
        // The account a pool helper picked stays on the record, so a reconnect resumes on the same login instead of picking a different one.
        if let Some(account) = h.account()
            && r.account.as_deref() != Some(account.as_str())
        {
            self.w.edit(|r| r.account = Some(account));
            self.pool.changed();
        }
        if !self.w.is_thread() {
            // Its plugins run under this process: their session token is good only from there.
            self.pool.plugins.root(&r.name, Some(&self.w.id), h.pid());
        }
        let sid = h.session_id();
        if !started {
            let changed = self.w.edit(|r| {
                let changed = r.session_id != sid;
                r.session_id = sid.clone();
                r.started = true;
                changed
            });
            if changed {
                self.pool.changed();
            }
        } else {
            let (u, key) = (self.pool.usage.clone(), self.pool.harness_key(r.harness.as_deref()));
            let _ = tokio::task::spawn_blocking(move || u.on_session_resume(&key, &sid)).await;
        }
        self.session = Some(h);
        Ok(())
    }

    async fn stop(&mut self) {
        let state = self.w.state();
        if !stoppable(&state) {
            return;
        }
        // Drop queued messages right away so nothing starts a new turn after cancel.
        let dropped = self.session.as_mut().map_or(0, |h| h.clear_queued());
        self.note_dropped(dropped);
        let Some(h) = self.session.as_mut() else {
            self.stopped();
            self.go_idle();
            return;
        };
        if !self.turn {
            // No turn runs (asking after turn end, or waiting on subagents/shells/grace): no result will follow.
            if (!self.tasks.is_empty() || self.shell_wait)
                && let Err(e) = h.interrupt().await
            {
                eprintln!("seimei: interrupting {}: {e}", self.w.name());
            }
            self.tasks.clear();
            self.grace = None;
            self.shell_wait = false;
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
        channels: Option<Vec<String>>,
        max_channel_messages: Option<u32>,
        by: &str,
    ) -> Result<Vec<String>, String> {
        let r = self.w.rec();
        let had_peers_before = !r.can_message.is_empty() || !r.channels.is_empty();
        let had_channels_before = !r.channels.is_empty();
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
            // Not running: the next start picks it up from the record.
            let running = self.session.is_some();
            self.w.edit(|r| if running { r.effort_next = Some(e) } else { r.effort = Some(e) });
        }
        if let Some(q) = quiet.filter(|q| r.quiet != *q) {
            changed.push(if q { "wakeups muted".into() } else { "wakeups unmuted".into() });
            self.w.edit(|r| r.quiet = q);
        }
        if let Some(chs) = channels.filter(|c| r.channels != *c) {
            if chs.is_empty() {
                changed.push("channels cleared".into());
            } else {
                let labels: Vec<String> = chs.iter().map(|c| format!("#{c}")).collect();
                changed.push(format!("channels {}", labels.join(", ")));
            }
            self.w.edit(|r| r.channels = chs);
        }
        if let Some(cap) = max_channel_messages.filter(|c| r.max_channel_messages != Some(*c)) {
            changed.push(format!("max_channel_messages {cap}"));
            self.w.edit(|r| r.max_channel_messages = Some(cap));
        }
        if !changed.is_empty() {
            let after = self.w.rec();
            let has_peers_now = !after.can_message.is_empty() || !after.channels.is_empty();
            let has_channels_now = !after.channels.is_empty();
            if had_peers_before != has_peers_now || had_channels_before != has_channels_now {
                self.w.tools_stale.store(true, Ordering::SeqCst);
                if !self.turn && !ACTIVE.contains(&self.w.state().as_str()) && self.shells.is_empty() {
                    self.pool.warm_remove(&self.w.id);
                    self.idle = None;
                    self.close().await;
                }
            }
            let what = changed.join(", ");
            self.w.add(json!({"type": "system", "text": format!("{}, by {}", capitalize(&what), if by == "the user" { "you" } else { by })}));
            self.w.edit(|r| r.tunes.push(Tune { t: now(), by: by.into(), what }));
            self.pool.changed();
            if self.w.effort_pending() && self.w.state() != "running" {
                self.apply_effort();
            }
        }
        Ok(changed)
    }

    /// A pending effort change, sent while no turn runs.
    fn apply_effort(&mut self) {
        let effort = self.w.edit(|r| r.effort_next.take());
        let Some(effort) = effort.filter(|e| !e.is_empty()) else { return };
        if let Some(h) = self.session.as_mut()
            && let Err(e) = h.set_effort(&effort)
        {
            eprintln!("seimei: /effort for {}: {e}", self.w.name());
        }
        self.w.edit(|r| r.effort = Some(effort));
        self.pool.changed();
    }

    async fn set_mode(&mut self, mode: &str) -> Result<(), String> {
        let old = self.w.mode();
        if let Some(h) = self.session.as_mut() {
            h.set_mode(mode).await?;
        }
        if mode != old {
            let (a, b) = (crate::permissions::label(&old), crate::permissions::label(mode));
            let what = format!("permissions {a} → {b}");
            self.w.edit(|r| r.tunes.push(Tune { t: now(), by: "the user".into(), what }));
            self.w.add(json!({"type": "system", "text": format!("Permissions: {a} → {b}, by you")}));
        }
        self.w.mode_chosen(mode);
        Ok(())
    }

    /// Records one assistant reply or flushed chunk (`append` accumulates pause-split chunks into `message`).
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

    /// Flushes streamed text chunks as one assistant event.
    fn flush_chunk(&mut self) {
        self.chunk_until = None;
        let text = std::mem::take(&mut self.chunk);
        self.emit_reply(text, true);
    }

    async fn handle(&mut self, ev: Ev) {
        match ev {
            Ev::Step => {
                self.flush_chunk();
                self.message.clear();
                self.turn = true;
            }
            Ev::Text(t) => {
                if self.compacting_cap {
                    return;
                }
                if self.aside.is_none() {
                    self.turn_goes_on();
                }
                self.streamed = true;
                self.chunk.push_str(&t);
                self.chunk_until = Some(Instant::now() + CHUNK_PAUSE);
            }
            Ev::Reply(text) => {
                if self.compacting_cap {
                    return;
                }
                if std::mem::take(&mut self.streamed) {
                    self.flush_chunk();
                } else {
                    self.emit_reply(text, false);
                }
            }
            Ev::Thinking | Ev::Own(_) => {}
            Ev::Compacted => {
                self.just_compacted = true;
                self.contract_due = true;
                let n = self.w.edit(|r| {
                    r.compactions += 1;
                    r.compactions
                });
                self.w.add(json!({"type": "system", "text": "Context compacted."}));
                if n >= 3 && !self.w.is_thread() {
                    let note = format!(
                        "has compacted {n} times; context quality degrades past 3 compactions - rotate to a fresh \
                         shikigami with handoff_from=\"{}\" (or message with rotate=true)",
                        self.w.name()
                    );
                    self.pool.tell(&self.w.id, &note, false, Some(&format!("freshness:{}", self.w.id)));
                }
            }
            Ev::Update(text) => {
                if self.compacting_cap {
                    return;
                }
                self.flush_chunk();
                self.message.clear();
                if self.aside.is_none() && !text.trim().is_empty() {
                    self.w.add(json!({"type": "update", "text": text.trim()}));
                }
            }
            Ev::Tool { id, name, input, display, agent } => {
                let r = self.w.rec();
                let (who, worker, session) = (&r.name, Some(self.w.id.as_str()), &r.session_id);
                let call = Call { who, worker, session, agent: agent.as_deref(), id: &id, tool: &name, input: &input };
                self.pool.audit.call(call);
                if agent.is_some() || self.aside.is_some() {
                    return;
                }
                self.flush_chunk();
                self.message.clear();
                self.turn_goes_on();
                self.polling.on_tool(&name);
                self.step(&id, &name, &input);
                let (shown_name, summary) = display.unwrap_or_else(|| (name, summarize(&input)));
                let mut ev = json!({"type": "tool", "tool_id": id, "name": shown_name, "summary": summary});
                if let Some(cmd) = crate::transcripts::full_command(&input, &summary) {
                    ev["command"] = json!(cmd);
                }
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
                    let pairs: Vec<(&str, &str)> =
                        entries.iter().map(|e| (e.content.as_str(), e.status.as_str())).collect();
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
                // The last background shell ended: the process may close again, and a held report gets a turn to read the output (settle nudges it when none starts by itself).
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
                let r = self.w.rec();
                let label = format!("{} {}", if self.w.is_thread() { "side thread" } else { "shikigami" }, r.name);
                let (u, key) = (self.pool.usage.clone(), self.pool.harness_key(r.harness.as_deref()));
                let _ =
                    tokio::task::spawn_blocking(move || u.turn(&label, &key, &session, usage.as_ref(), fresh)).await;
            }
            Ev::RateLimit(info) => {
                if let Some(d) = self.pool.dispatcher.get() {
                    let r = self.w.rec();
                    d.rate_limit(&info, &self.pool.harness_key(r.harness.as_deref()), &r.name, &r.session_id);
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

    /// Its own todo list, mirrored onto its task: a TaskCreate gets its id from the result; a TaskUpdate applies now.
    fn step(&mut self, id: &str, name: &str, input: &Value) {
        if name == "TaskCreate" {
            self.steps.insert(id.into(), as_text(&input["subject"]).trim().to_string());
        } else if name == "TaskUpdate" && !input["taskId"].is_null() {
            let sid = match &input["taskId"] {
                Value::String(s) => s.trim_start_matches('#').to_string(),
                v => v.to_string(),
            };
            let title = input["subject"].as_str().filter(|s| !s.is_empty());
            let state = input["status"].as_str();
            self.pool.board.lock().unwrap().step(&self.w.id, &sid, title, state);
        }
    }

    /// A new turn after the worker settled (its queued message, a subagent's report): it runs again.
    fn turn_goes_on(&mut self) {
        self.turn = true;
        self.grace = None;
        self.shell_wait = false;
        if matches!(self.w.state().as_str(), "done" | "failed") {
            self.idle = None;
            self.pool.warm_remove(&self.w.id);
            self.w.set("running", |r| r.question = None);
        }
    }

    async fn finish(&mut self, end: TurnEnd) {
        self.stop_due = None;
        self.polling.on_turn_end();
        if std::mem::take(&mut self.compacting_cap) {
            self.turn = false;
            if let Some(h) = self.session.as_mut()
                && let Ok(used_after) = h.context_used().await
                && used_after > 0
            {
                self.last_compact_ctx = Some(used_after);
            }
            let mut started_followup = false;
            // Drain into a local queue first so a reconnect inside self.send() does not abort subsequent deferred sends.
            let mut queued = std::mem::take(&mut self.deferred_sends);
            while let Some(d) = queued.pop_front() {
                let res = self.send(&d.text, d.shown, d.files, d.extra).await;
                if res.is_ok() {
                    started_followup = true;
                }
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
        let r = self.w.rec();
        if self.aside.is_none() {
            let (u, key, sid) = (self.pool.usage.clone(), self.pool.harness_key(r.harness.as_deref()), r.session_id);
            let notices =
                tokio::task::spawn_blocking(move || u.check_prompt_cache(&key, &sid)).await.unwrap_or_default();
            for text in notices {
                self.w.add(json!({"type": "system", "level": "warn", "text": text}));
            }
        }
        self.pool.usage.nudge();
        let agent_cmd = self
            .w
            .agent()
            .and_then(|n| self.pool.agents.get()?.get(&n).map(|a| a.command.clone()))
            .or_else(|| self.w.agent())
            .unwrap_or_else(|| harness::KIND.into());
        let said = end.result.as_deref().unwrap_or("").trim().to_string();
        if let Some(done) = self.aside.take() {
            let raw = if said.is_empty() { &self.last_text } else { &said };
            let reply = split_title(raw).1.trim().to_string();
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
            let raw = if said.is_empty() { &self.last_text } else { &said };
            let text = split_title(raw).1.trim().to_string();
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
        let trivial = end.result.is_some() && (said == "No response requested." || said.is_empty() && !self.turn_text);
        self.turn_text = false;
        if !trivial && !said.is_empty() {
            self.last_text = said.clone();
        }
        let text = if said.is_empty() { self.last_text.trim().to_string() } else { said };
        let state = self.w.state();
        let handed_off = self.w.is_handed_off();
        if (state == "asking" && !stopped) || (trivial && matches!(state.as_str(), "done" | "failed" | "stopped")) {
            self.w.clear_handed_off();
        } else if stopped {
            self.w.clear_handed_off();
            self.stopped();
        } else if !self.tasks.is_empty() && end.error.is_none() {
            // Background subagents report back with a new turn; keep handoff_gen until the turn finalizes.
            let n = self.tasks.len();
            let doing = format!("Waiting for {n} subagent{}", if n > 1 { "s" } else { "" });
            self.w.set("running", |r| r.doing = json!({"text": doing}));
            self.turn = false;
            return;
        } else if !self.shells.is_empty() && end.error.is_none() {
            // Its background commands still run: keep handoff_gen until the turn finalizes.
            let n = self.shells.len();
            let doing = format!("Waiting for {n} background command{}", if n > 1 { "s" } else { "" });
            self.w.set("running", |r| r.doing = json!({"text": doing}));
            self.shell_wait = true;
            self.turn = false;
            return;
        } else if let Some(reason) = end.error {
            self.w.clear_handed_off();
            if end.result.is_none() {
                let why = crate::harness::acp::stop_reason(&reason)
                    .map(String::from)
                    .unwrap_or_else(|| format!("Failed: {reason}"));
                self.w.set("failed", |r| r.summary = first_line(&why, 160));
                let report = if text.is_empty() { why } else { format!("{why} It said: {text}") } + &unsent;
                self.pool.report(&self.w, "failed", &report);
            } else {
                let said = crate::util::turn_error(if text.is_empty() { &reason } else { &text }, Some(&agent_cmd));
                self.w.set("failed", |r| r.summary = first_line(&said, 160));
                self.pool.report(&self.w, "failed", &(said + &unsent));
            }
        } else if trivial && state == "running" && !handed_off {
            // Nothing said: most likely a replayed notification ahead of the user's message, so no report yet.
            self.grace = Some(Instant::now() + TRIVIAL_GRACE);
            self.turn = false;
            return;
        } else {
            let handed_off = self.w.take_handed_off();
            self.done(&text, handed_off);
        }
        if !self.maybe_cap_compact(&r.context_cap, stopped).await {
            self.go_idle();
        }
    }

    /// Enforce `context_cap` at turn boundaries on Antigravity workers; returns true when a `/compact` turn started.
    async fn maybe_cap_compact(&mut self, context_cap: &str, stopped: bool) -> bool {
        if stopped
            || self.w.is_thread()
            || !self.w.is_agy()
            || !matches!(self.w.state().as_str(), "done" | "asking")
        {
            return false;
        }
        let just_compacted = std::mem::take(&mut self.just_compacted);
        let cap = agy_worker_cap(context_cap);
        let Some(h) = self.session.as_mut() else { return false };
        let used = match h.context_used().await {
            Ok(n) => n,
            Err(_) => return false,
        };
        // Track post-compact trough so a session that actually shrank below `last_compact_ctx` re-arms at `cap`.
        if let Some(prev) = self.last_compact_ctx
            && used > 0
            && used < prev
        {
            self.last_compact_ctx = Some(used);
        }
        if !should_worker_cap_compact(used, cap, just_compacted, self.last_compact_ctx) {
            return false;
        }
        let msg = format!("Compacting context at {}k tokens (cap {}k).", used / 1000, cap / 1000);
        self.w.add(json!({"type": "system", "text": msg}));
        self.compacting_cap = true;
        self.just_compacted = true;
        self.last_compact_ctx = Some(used);
        self.turn = true;
        if let Err(e) = h.compact().await {
            eprintln!("seimei: worker cap compaction for {}: {e}", self.w.name());
            self.compacting_cap = false;
            self.turn = false;
            return false;
        }
        true
    }

    /// No turn followed a trivial one: done, with the last thing it said.
    /// No turn followed the end of its background commands: it is asked to read them and report.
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

    /// Stopped: its record and its report.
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

    /// Done: what it said last is its summary, result and report (suppressed into a passive note on peer handoff).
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
        self.turn = false;
        self.stopping = false;
        self.stop_due = None;
        if !ACTIVE.contains(&self.w.state().as_str()) {
            self.timeout_due = None;
            self.timeout_nudged = false;
            self.timed_out = false;
            self.w.edit(|r| r.timeout_at = None);
        }
        self.schedule_idle();
    }

    /// Schedules idle disconnect: warm 5m LRU pool for done/asking Antigravity workers, 5s disconnect otherwise.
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

/// What a shikigami's harness asks of seimei: permission cards, the audit's hooks, its own tools.
struct Side {
    w: Arc<Worker>,
}

impl Side {
    fn decide(&self, req: PermissionRequest, mode: String) -> BoxFuture<Permission> {
        let w = self.w.clone();
        let seq = w.asked.fetch_add(1, Ordering::SeqCst) + 1;
        Box::pin(async move {
            let pool = w.pool();
            let waiting = |t: Option<String>| w.waiting_card(seq, t);
            let name = w.name();
            let d = crate::permissions::can_use(
                &pool.approvals,
                &name,
                Some(&w.id),
                &req,
                &pool.mode,
                &mode,
                Some(&waiting),
            )
            .await;
            // A card's "from now on" option (allow edits, bypass) becomes the session's mode for subsequent requests.
            if let Some(m) = d.mode {
                w.mode_chosen(&m);
            }
            d.permission
        })
    }
}

impl Callbacks for Side {
    fn mode(&self) -> String {
        self.w.mode()
    }

    fn check_acp(&self, tool: &str, input: &Value, own: &[String]) -> Mode {
        if self.w.is_thread() {
            let r = self.w.rec();
            return crate::harness::acp::acp_thread_mode(tool, input, Path::new(&r.cwd), &self.w.pool().denied());
        }
        acp_mode(&self.w.mode(), tool, own)
    }

    fn denied_acp(&self, tool: &str, why: &str) {
        self.w.add(json!({"type": "system", "text": format!("Blocked {tool}: {why}.")}));
    }

    fn acp_card(&self, req: PermissionRequest) -> Fut<'_, Permission> {
        // acp_mode already applied the session's mode; what is left is a card ("default").
        self.decide(req, "default".into())
    }

    fn spawned(&self, pid: u32) {
        if !self.w.is_thread() {
            self.w.pool().plugins.root(&self.w.name(), Some(&self.w.id), Some(pid));
        }
    }
}

impl Handler for Side {
    fn can_use_tool(&self, req: PermissionRequest) -> BoxFuture<Permission> {
        self.decide(req, self.w.mode())
    }

    fn hook(&self, callback_id: String, input: Value, tool_use_id: Option<String>) -> BoxFuture<Value> {
        let w = self.w.clone();
        Box::pin(async move {
            let audit = w.pool().audit.clone();
            match callback_id.as_str() {
                "failed" => audit.failed(Some(&w.id), &input, tool_use_id.as_deref()),
                "done" => audit.done(Some(&w.id), &input),
                "nudge" => w.nudge(&input),
                "style" if input.get("agent_id").is_none_or(|a| a.is_null()) => {
                    crate::style::reminder(w.calls.fetch_add(1, Ordering::Relaxed) + 1, w.pool().state())
                }
                _ => json!({}),
            }
        })
    }

    fn mcp(&self, server: String, message: Value) -> BoxFuture<Option<Value>> {
        let w = self.w.clone();
        Box::pin(async move {
            if server != "shikigami" {
                let id = message.get("id").cloned().unwrap_or(Value::Null);
                let error = json!({"code": -32601, "message": format!("Server '{server}' not found")});
                return Some(json!({"jsonrpc": "2.0", "id": id, "error": error}));
            }
            let r = w.rec();
            let spec = crate::tools::shikigami_spec(!r.can_message.is_empty() || !r.channels.is_empty(), !r.channels.is_empty());
            crate::tools::serve(&spec, message, |name, args| {
                let w = w.clone();
                async move { w.call_async(&name, &args).await }
            })
            .await
        })
    }
}

/// Error returned by `Pool::rotate_from_peer`, distinguishing circuit-breaker escalation from launch failure.
enum PeerRotateErr {
    Escalated(String),
    Failed(String),
}

/// What summon gets: every pick, made for this task.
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
    /// The default harness (None) or acp:<agent>, an agent from config [agents].
    pub harness: Option<String>,
    /// The login account pick for an agent with account_command: "auto" or a name.
    pub account: Option<String>,
    /// A branch: it works in a git worktree of its own on it, made from cwd's checkout.
    pub worktree: Option<String>,
    /// Optional git ref to branch from when creating a new worktree branch instead of HEAD.
    pub base_ref: Option<String>,
    /// When true, its events do not wake the dispatcher.
    pub quiet: bool,
    /// When true, no board item is filed for it and it never triggers board drift.
    pub ephemeral: bool,
    /// Optional wall-clock budget in minutes; when reached while running, nudge then stop after grace.
    pub timeout_mins: Option<u32>,
    /// Optional worker id or name whose final summary and edited file list are prepended as a handoff section.
    pub handoff_from: Option<String>,
    /// Optional worker role ("build" or "gate").
    pub role: Option<String>,
    /// Existing worker names or ids to link bidirectionally for direct peer messaging.
    pub can_message: Vec<String>,
    /// Optional cap on total peer-to-peer hops per linked pair (default 6, hard cap 20).
    pub max_peer_turns: Option<u32>,
    /// Optional shared group channels this worker joins on summon.
    pub channels: Vec<String>,
    /// Optional cap on total broadcasts per shared channel (default 20, hard cap 50).
    pub max_channel_messages: Option<u32>,
    /// Optional named mutex; only one running worker holds a given lock name at a time (FIFO queue).
    pub lock: Option<String>,
    /// Optional upstream worker names or ids that must finish cleanly ("done") before launching.
    pub after: Vec<String>,
    /// Whether to auto-attach upstream final summaries when `after` upstreams finish (default true).
    pub after_handoff: Option<bool>,
}

struct PeerState {
    /// Per `(channel, sender_id)` last broadcast timestamp and text for cooldown and dedupe.
    channel_last: BTreeMap<(String, String), (f64, String)>,
    /// Minimum seconds between broadcasts by the same sender to the same channel.
    channel_cooldown_secs: f64,
}

impl Default for PeerState {
    fn default() -> Self {
        Self { channel_last: BTreeMap::new(), channel_cooldown_secs: DEFAULT_CHANNEL_COOLDOWN_SECS }
    }
}

struct InheritedComms {
    prev_id: String,
    can_message: Vec<String>,
    peer_turns: BTreeMap<String, u32>,
    channel_turns: BTreeMap<String, u32>,
}

/// Lines for the dispatcher not sent yet: (key, line, urgent, repeats), oldest first.
pub type Batch = Vec<(String, String, bool, u32)>;

/// What a batch becomes for the dispatcher.
#[derive(Debug, PartialEq)]
pub enum Out {
    /// A turn now (or into the running one).
    Wake(String),
    /// For its next turn, replacing an earlier note with the same key.
    Note(String, String),
}

/// A line joins the batch: a repeat moves to the end, keeps being urgent once it was, and counts (unless keyed: a keyed line replaces the one before).
pub fn queue(batch: &mut Batch, line: &str, urgent: bool, key: Option<&str>) {
    let k = key.unwrap_or(line).to_string();
    let old = batch.iter().position(|b| b.0 == k).map(|i| batch.remove(i));
    if line.is_empty() {
        // Taken back: the line goes, here and in the dispatcher's notes.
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

/// Only what needs the dispatcher starts a turn (or joins the running one); info-only lines wait for its next turn even while it is busy, since a line that reaches a turn just as it ends starts a turn of its own.
pub fn flushed(batch: &Batch) -> Vec<Out> {
    let shown = |line: &str, n: u32| if n > 1 { format!("{line} (×{n})") } else { line.to_string() };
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

/// What the pool needs from the rest of seimei.
pub struct Parts {
    pub events: Arc<EventLog>,
    pub board: Arc<Mutex<Board>>,
    pub usage: Arc<Usage>,
    pub approvals: Arc<Approvals>,
    pub audit: Arc<Audit>,
    /// A released or lent session opens in this terminal ({cwd} and {title} filled in, quoted); config [sessions].
    pub terminal: String,
    /// The plugins enabled in config.
    pub plugins: Arc<Plugins>,
}

/// A user's session that goes on as a shikigami.
pub struct Adoption {
    pub name: String,
    pub session_id: String,
    pub cwd: String,
    /// "acp:<agent>" for an external app's session, None for the default harness.
    pub harness: Option<String>,
    pub model: String,
    pub effort: Option<String>,
    pub context: String,
    /// The session's name as the user knew it.
    pub origin: String,
    pub project: Option<String>,
    pub link: Option<String>,
}

/// Start a command on its own, outside seimei (it opens wherever seimei's environment points it).
fn spawn_detached(command: &str) -> Result<Value, String> {
    let argv = shlex::split(command).filter(|a| !a.is_empty()).ok_or("the terminal command does not parse")?;
    let mut c = std::process::Command::new(&argv[0]);
    c.args(&argv[1..]).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    harness::strip_env(&mut c);
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        // SAFETY: setsid only moves the child into a session of its own; it runs between fork and exec.
        unsafe {
            c.pre_exec(|| {
                libc::setsid();
                Ok(())
            });
        }
    }
    crate::sys::detach_command(&mut c);
    let mut child = c.spawn().map_err(|e| format!("{}: {e}", argv[0]))?;
    let pid = child.id();
    // Reaped when it ends, so it never lingers as a zombie.
    std::thread::spawn(move || child.wait());
    Ok(json!({"id": null, "pid": pid}))
}

/// What the pool and the watchers tell the dispatcher: the Dispatcher, or a test's stand-in.
pub trait Listener: Send + Sync {
    /// Something to act on now.
    fn wake(&self, text: &str);
    /// Something for its next message; a note with a key replaces the earlier one with the same key.
    fn note(&self, text: &str, key: Option<&str>);
    /// Its session id, once it has one.
    fn session_id(&self) -> Option<String>;
    /// A rate-limit reading from a shikigami's session (harness: its key in usage.json, from: its name).
    fn rate_limit(&self, info: &Value, harness: &str, from: &str, session: &str);
}

/// All shikigami, workers.json and the line of events they send the dispatcher.
pub struct Pool {
    me: Weak<Pool>,
    /// In workers.json's order.
    workers: Mutex<Vec<Arc<Worker>>>,
    /// The side threads, in threads.json's order.
    threads: Mutex<Vec<Arc<Worker>>>,
    pub archive: Archive,
    /// The dispatcher's own names for sessions.
    pub aliases: Aliases,
    /// The shikigami permission mode from config ([approvals] shikigami): their default and ceiling.
    pub mode: String,
    /// The machine, for the shikigami prompt ("their <about>"); config [host] about.
    about: String,
    dir: PathBuf,
    path: PathBuf,
    state: PathBuf,
    pub events: Arc<EventLog>,
    pub board: Arc<Mutex<Board>>,
    usage: Arc<Usage>,
    pub(crate) approvals: Arc<Approvals>,
    pub audit: Arc<Audit>,
    /// The pictures, files, and artifacts shown to the user, here for the shikigami's share tools.
    pub files: Arc<Files>,
    pub uploads: Arc<Uploads>,
    pub artifacts: Arc<Artifacts>,
    pub dispatcher: OnceLock<Arc<dyn Listener>>,
    /// The watch rules, for a shikigami's after_reboot note; set by the wiring.
    pub watches: OnceLock<Arc<crate::watches::Watches>>,
    /// The phones, for a side thread's answer; set by the wiring.
    pub push: OnceLock<Arc<crate::push::Push>>,
    terminal: String,
    /// The enabled plugins: their env, the groups summon grants, and how a session opens in a terminal.
    pub plugins: Arc<Plugins>,
    /// Shared ACP process pool for the dispatcher, the shikigami and the side threads: one process per folder on a multiplexing agent.
    pub acp: Arc<acp::Pool>,
    /// The ACP agents a shikigami can run on (config [agents]), set once at startup.
    pub agents: OnceLock<BTreeMap<String, Agent>>,
    /// The default harness for shikigami when summon names none (config [workers] harness), set once at startup.
    pub default_harness: OnceLock<String>,
    /// Optional global worker prompt prefix from config `[workers] brief_prefix`, set once at startup.
    pub brief_prefix: OnceLock<String>,
    /// The dispatcher's ACP harness and explicit model, for side threads; set once at startup.
    pub thread_harness: OnceLock<String>,
    pub thread_model: OnceLock<String>,
    /// The paths no agent may read or edit (config [approvals] deny_paths), set once at startup.
    pub deny_paths: OnceLock<Vec<String>>,
    /// Configured named lock checks (`[locks.<name>]`), set once at startup.
    pub locks: OnceLock<BTreeMap<String, LockSpec>>,
    /// Serializes named-lock acquisition, check_command hooks, and DAG queued-worker promotion.
    sched_lock: tokio::sync::Mutex<()>,
    /// Set once a clean server restart has been scheduled via the `restart` tool.
    pub restart_pending: AtomicBool,
    /// Callback wired by the binary to perform a deferred restart once the current dispatcher turn finishes.
    pub on_restart: OnceLock<Arc<dyn Fn() + Send + Sync>>,
    batch: Mutex<Batch>,
    flushing: AtomicBool,
    hidden: Mutex<HashSet<String>>,
    /// Warm LRU pool of finished Antigravity worker ids kept connected for up to `WARM_IDLE_DISCONNECT`.
    warm_idle: Mutex<WarmPool>,
    /// Serializes peer/channel hop checks, cooldown/dedupe state, and counter updates across concurrent calls.
    peer_lock: Mutex<PeerState>,
    /// Held from the snapshot to the rename: a slower save of an older list must not land last.
    saving: Mutex<()>,
    /// Dirty flags and coalescing flag for debounced `spawn_blocking` saves of workers.json / threads.json.
    save_workers_dirty: AtomicBool,
    save_threads_dirty: AtomicBool,
    save_pending: AtomicBool,
    /// Path to append-only historical worker archive (`workers-archive.jsonl`).
    archive_path: PathBuf,
    /// Number of distinct workers stored only in `workers-archive.jsonl`.
    archived_count: AtomicUsize,
    /// Lightweight `(session_id -> "shikigami <name>")` index for archived workers so `own_sessions()` stays O(1) without holding full `Record`s.
    archived_sessions: Mutex<HashMap<String, String>>,
    /// Cached `scan_user_events` per worker keyed by `(len, mtime_sec, mtime_nsec)` to avoid rescanning cold `.jsonl` logs.
    user_ev_cache: Mutex<HashMap<String, UserEvCacheEntry>>,
}

type UserEvCacheEntry = ((u64, i64, i64), Vec<Value>);

impl Drop for Pool {
    fn drop(&mut self) {
        self.flush_saves_sync();
    }
}

impl Pool {
    pub fn new(state: &Path, mode: &str, about: &str, parts: Parts) -> std::io::Result<Arc<Pool>> {
        let dir = state.join("workers");
        let path = state.join("workers.json");
        let archive_path = state.join("workers-archive.jsonl");
        let archive = Archive::new(&state.join("archive.json"));
        let logs = load_records(state, "workers", |r| crate::archive::ENDED.contains(&r.state.as_str()))?;
        let threads =
            load_records(state, "threads", |r| crate::archive::ENDED.contains(&r.state.as_str()) || archive.thread(r))?;
        let hot_ids: HashSet<String> = logs.iter().map(|(r, _)| r.id.clone()).collect();
        let archived_recs = load_archive_records(&archive_path, &hot_ids);
        let archived_count = archived_recs.len();
        let archived_sessions: HashMap<String, String> = archived_recs
            .into_iter()
            .filter(|r| r.state != "released" && !r.session_id.is_empty())
            .map(|r| (r.session_id, format!("shikigami {}", r.name)))
            .collect();
        let pool = Arc::new_cyclic(|me: &Weak<Pool>| {
            let workers = logs.into_iter().map(|(rec, log)| Worker::new(rec, log, me.clone())).collect();
            let threads = threads.into_iter().map(|(rec, log)| Worker::new(rec, log, me.clone())).collect();
            Pool {
                me: me.clone(),
                workers: Mutex::new(workers),
                threads: Mutex::new(threads),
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
                peer_lock: Mutex::new(PeerState::default()),
                saving: Mutex::new(()),
                save_workers_dirty: AtomicBool::new(false),
                save_threads_dirty: AtomicBool::new(false),
                save_pending: AtomicBool::new(false),
                archive_path,
                archived_count: AtomicUsize::new(archived_count),
                archived_sessions: Mutex::new(archived_sessions),
                user_ev_cache: Mutex::new(HashMap::new()),
            }
        });
        // Roll historical ended workers out of hot workers.json on startup.
        pool.archive_old_workers(HOT_ARCHIVE_AGE, HOT_FINISHED_CAP);
        // An ACP agent reaches its own tools through the plugin socket or HTTP MCP.
        let me = Arc::downgrade(&pool);
        let _ = pool.plugins.own.set(Box::new(move |id, tool, args| {
            let (me, tool, args) = (me.clone(), tool.to_string(), args.clone());
            let id = id.to_string();
            Box::pin(async move {
                let w = me.upgrade()?.get(&id)?;
                Some(w.call_async(&tool, &args).await)
            })
        }));
        let me = Arc::downgrade(&pool);
        let _ = pool.plugins.own_spec.set(Box::new(move |id| {
            let w = me.upgrade()?.get(id)?;
            let r = w.rec();
            Some(crate::tools::shikigami_spec(
                !r.can_message.is_empty() || !r.channels.is_empty(),
                !r.channels.is_empty(),
            ))
        }));
        let me = Arc::downgrade(&pool);
        let _ = pool.plugins.share.set(Box::new(move |pid, tool, args| match me.upgrade() {
            Some(pool) => pool.share_for(pid, tool, args),
            None => crate::tools::text("seimei is shutting down", true),
        }));
        Ok(pool)
    }

    /// The paths no agent may read or edit: config's, or seimei's own secrets when it was not read.
    pub fn denied(&self) -> Vec<String> {
        self.deny_paths.get().cloned().unwrap_or_else(|| crate::permissions::deny_paths(&toml::Table::new()))
    }

    /// The configured default shikigami harness (an acp:<name> entry), or None for the default harness.
    pub fn default_harness(&self) -> Option<&str> {
        self.default_harness.get().map(String::as_str).filter(|h| h.starts_with("acp:"))
    }

    /// The ACP harness side threads run on: the dispatcher's when it is an ACP agent, else the workers' default.
    pub fn thread_harness(&self) -> Option<&str> {
        self.thread_harness
            .get()
            .map(String::as_str)
            .filter(|h| h.starts_with("acp:"))
            .or_else(|| self.default_harness())
            .filter(|h| self.agent(h).is_some())
    }

    /// A harness setting's key in usage.json (see `usage::harness_key`).
    pub fn harness_key(&self, setting: Option<&str>) -> String {
        crate::usage::harness_key(setting, self.agents.get())
    }

    /// The harness a session of the user's goes on under when adopted, with its agent: None for the default harness's own sessions.
    /// An external app's session needs the [agents] entry that runs that app; Err says why there is none.
    pub fn adopt_harness(&self, kind: &str) -> Result<Option<(String, Agent)>, String> {
        let Some(src) = sessions::source_for_kind(kind) else { return Ok(None) };
        let agents = self.agents.get().cloned().unwrap_or_default();
        let name = src.agent(&agents)?;
        let agent = agents.get(&name).cloned().ok_or_else(|| format!("no ACP agent {name} in config [agents]"))?;
        Ok(Some((format!("acp:{name}"), agent)))
    }

    /// Whether a row of the session list can be handed off: the harness's interactive and background sessions, and an external app's when an agent runs it.
    pub fn adoptable(&self, row: &Value) -> bool {
        match self.adopt_harness(row["kind"].as_str().unwrap_or("")) {
            Ok(Some(_)) => true,
            Ok(None) => row["kind"] == "interactive" || harness::background(row),
            Err(_) => false,
        }
    }

    /// Configured harnesses with their selectable models and effort support, for client model pickers.
    pub fn harnesses(&self) -> Value {
        let plan = crate::plan::get();
        let mut list = serde_json::Map::new();
        list.insert(
            harness::KIND.into(),
            json!({
                "models": MODELS,
                "default_model": plan.work,
                "effort": true,
                "efforts": EFFORTS,
            }),
        );
        for (name, a) in self.agents.get().into_iter().flatten() {
            let default_model = a.model.clone().or_else(|| a.models.first().cloned()).unwrap_or_default();
            list.insert(
                format!("acp:{name}"),
                json!({
                    "models": a.models,
                    "default_model": default_model,
                    "effort": false,
                    "efforts": [],
                }),
            );
        }
        json!({
            "default": self.default_harness().unwrap_or(harness::KIND),
            "thread": self.thread_harness().unwrap_or(harness::KIND),
            "list": Value::Object(list),
        })
    }

    /// The configured ACP agent for a harness name ("acp:<name>"), if any.
    pub fn agent(&self, harness: &str) -> Option<Agent> {
        let name = harness.strip_prefix("acp:")?;
        self.agents.get()?.get(name).cloned()
    }

    /// Every worker, in workers.json's order.
    pub fn all(&self) -> Vec<Arc<Worker>> {
        self.workers.lock().unwrap().clone()
    }

    pub fn get(&self, id: &str) -> Option<Arc<Worker>> {
        if let Some(w) = self.workers.lock().unwrap().iter().find(|w| w.id == id).cloned() {
            return Some(w);
        }
        self.load_archived_worker(|r| r.id == id)
    }

    /// By id, or the newest by that name.
    pub fn find(&self, key: &str) -> Option<Arc<Worker>> {
        let key = key.trim();
        let ws = self.all();
        if let Some(w) = ws.iter().find(|w| w.id == key) {
            return Some(w.clone());
        }
        let hot = ws
            .into_iter()
            .filter(|w| w.with_rec(|r| r.name == key))
            .max_by(|a, b| a.with_rec(|r| r.created).total_cmp(&b.with_rec(|r| r.created)));
        if hot.is_some() {
            return hot;
        }
        self.load_archived_worker(|r| r.id == key || r.name == key)
    }

    /// Every hot worker, newest first.
    pub fn newest_first(&self) -> Vec<Arc<Worker>> {
        let mut ws: Vec<(f64, Arc<Worker>)> =
            self.all().into_iter().map(|w| (w.with_rec(|r| r.created), w)).collect();
        ws.sort_by(|a, b| b.0.total_cmp(&a.0));
        ws.into_iter().map(|(_, w)| w).collect()
    }

    /// Loads one worker from `workers-archive.jsonl` (picking the newest matching record) with a cold log handle.
    fn load_archived_worker(&self, pred: impl Fn(&Record) -> bool) -> Option<Arc<Worker>> {
        if self.archived_count.load(Ordering::Relaxed) == 0 && !self.archive_path.exists() {
            return None;
        }
        let hot_ids: HashSet<String> = self.workers.lock().unwrap().iter().map(|w| w.id.clone()).collect();
        let rec = load_archive_records(&self.archive_path, &hot_ids)
            .into_iter()
            .filter(pred)
            .max_by(|a, b| a.created.total_cmp(&b.created))?;
        let log_path = self.dir.join(format!("{}.jsonl", rec.id));
        let log = EventLog::open_cold(&log_path).ok()?;
        Some(Worker::new(rec, log, self.me.clone()))
    }

    /// Moves ended workers older than `max_age_secs` (or beyond the newest `hot_finished_cap` ended workers) from hot `workers.json` into `workers-archive.jsonl`.
    pub fn archive_old_workers(&self, max_age_secs: f64, hot_finished_cap: usize) -> usize {
        // Respect lock order: board before pool/records.
        let board_now = self.board.lock().unwrap().current_map();
        let at = now();
        let mut ended: Vec<(f64, String)> = Vec::new();
        {
            let ws = self.workers.lock().unwrap();
            for w in ws.iter() {
                let candidate = w.with_rec(|r| {
                    crate::archive::ENDED.contains(&r.state.as_str())
                        && !board_now.contains_key(&r.id)
                        && r.updated
                        > 0.0
                        && r.state != "queued"
                });
                if candidate {
                    ended.push((w.with_rec(|r| r.updated), w.id.clone()));
                }
            }
        }
        if ended.is_empty() {
            return 0;
        }
        ended.sort_by(|a, b| b.0.total_cmp(&a.0));
        let mut to_archive: HashSet<String> = HashSet::new();
        for (rank, (updated, id)) in ended.into_iter().enumerate() {
            if rank >= hot_finished_cap || at - updated >= max_age_secs {
                to_archive.insert(id);
            }
        }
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
                    let w = ws.remove(i);
                    removed.push(w.rec());
                } else {
                    i += 1;
                }
            }
        }
        if removed.is_empty() {
            return 0;
        }
        let mut appended = 0usize;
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

    /// Up to `limit` archived workers (both hot archived and historical `workers-archive.jsonl`), newest updated first.
    pub fn archived_list(&self, limit: usize) -> Vec<Record> {
        let mut hot_ids = HashSet::new();
        let mut out: Vec<Record> = Vec::new();
        for w in self.all() {
            hot_ids.insert(w.id.clone());
            w.with_rec(|r| {
                if self.archive.worker(r) {
                    out.push(r.clone());
                }
            });
        }
        if self.archived_count.load(Ordering::Relaxed) > 0 || self.archive_path.exists() {
            out.extend(load_archive_records(&self.archive_path, &hot_ids));
        }
        out.sort_by(|x, y| y.updated.total_cmp(&x.updated));
        out.truncate(limit);
        out
    }

    /// Up to `limit` worker rows (hot + archived), newest created first, for `GET /api/workers`.
    pub fn all_rows(&self, limit: usize) -> Vec<Value> {
        let board_now = self.board.lock().unwrap().current_map();
        let mut hot_ids = HashSet::new();
        let mut recs: Vec<Record> = Vec::new();
        for w in self.all() {
            hot_ids.insert(w.id.clone());
            recs.push(w.rec());
        }
        if self.archived_count.load(Ordering::Relaxed) > 0 || self.archive_path.exists() {
            recs.extend(load_archive_records(&self.archive_path, &hot_ids));
        }
        recs.sort_by(|a, b| b.created.total_cmp(&a.created));
        recs.into_iter()
            .take(limit)
            .map(|rec| {
                let now_t = board_now.get(&rec.id).cloned();
                let mut row = self.info_with_now(&rec, now_t);
                // The task too, trimmed: the Archived list searches it.
                row["task"] = json!(chars(&rec.task, 400));
                row
            })
            .collect()
    }

    /// User-facing brand name from the server's push config.
    pub fn brand(&self) -> &str {
        self.push.get().map_or(crate::brand::DEFAULT, |p| p.brand())
    }

    /// seimei's state folder.
    pub fn state(&self) -> &Path {
        self.path.parent().unwrap_or(Path::new("."))
    }

    /// Configured terminal command template (`{cwd}` and `{title}` placeholders).
    pub fn terminal(&self) -> &str {
        &self.terminal
    }

    /// seimei stops: every shikigami's and thread's process closes as after an idle spell (its transcript complete); the records stay for the restart.
    pub async fn close_all(&self) {
        let all = self.all().into_iter().chain(self.threads());
        let closing: Vec<_> = all.map(|w| tokio::spawn(async move { w.close().await })).collect();
        for c in closing {
            let _ = c.await;
        }
        self.flush_saves();
    }

    pub fn running(&self) -> usize {
        self.all().iter().filter(|w| w.with_rec(|r| ACTIVE.contains(&r.state.as_str()))).count()
    }

    /// A worker's row for the lists.
    pub fn info(&self, r: &Record) -> Value {
        self.info_with_now(r, self.current(&r.id))
    }

    /// A worker's row using a pre-snapshotted board current task to avoid per-row board locking.
    pub fn info_with_now(&self, r: &Record, now_task: Option<(String, String)>) -> Value {
        let mode = r.mode.as_deref().filter(|m| !m.is_empty()).unwrap_or(&self.mode);
        let mut out = json!({"id": r.id, "name": r.name, "state": r.state, "cwd": r.cwd, "model": r.model,
            "harness": r.harness.as_deref().unwrap_or(harness::KIND), "effort": r.effort,
            "context_cap": r.context_cap, "subagents": r.subagents, "created": r.created,
            "updated": r.updated, "summary": r.summary, "question": r.question, "doing": r.doing, "card": r.card,
            "tunes": r.tunes, "effort_next": r.effort_next, "mode": mode, "quiet": r.quiet, "ephemeral": r.ephemeral,
            "timeout_mins": r.timeout_mins, "started": r.started, "archived": self.archive.worker(r), "worktree": r.worktree});
        if !r.can_message.is_empty() {
            out["can_message"] = json!(r.can_message);
            out["max_peer_turns"] = json!(r.max_peer_turns.unwrap_or(DEFAULT_MAX_PEER_TURNS));
        }
        if !r.peer_turns.is_empty() {
            out["peer_turns"] = json!(r.peer_turns);
        }
        if !r.channels.is_empty() {
            out["channels"] = json!(r.channels);
            out["max_channel_messages"] = json!(r.max_channel_messages.unwrap_or(DEFAULT_MAX_CHANNEL_MESSAGES));
        }
        if !r.channel_turns.is_empty() {
            out["channel_turns"] = json!(r.channel_turns);
        }
        if let Some(lock) = &r.lock {
            out["lock"] = json!(lock);
            out["lock_held"] = json!(r.lock_held);
        }
        if !r.after.is_empty() {
            out["after"] = json!(r.after);
        }
        if let Some(reason) = &r.blocked_reason {
            out["blocked_reason"] = json!(reason);
        }
        // What it works on now, from the board: the summon text is only its first task.
        if let Some((id, title)) = now_task {
            out["now"] = json!({"id": id, "title": title});
        }
        out
    }

    /// The board item a worker works on now: its id and title.
    pub fn current(&self, worker: &str) -> Option<(String, String)> {
        self.board.lock().unwrap().current(worker).map(|t| (t.id.clone(), t.title.clone()))
    }

    /// Workers included in board drift checks: archived and ephemeral workers stay out unless a task still links them.
    pub fn drift_workers(&self, board: &Board) -> Vec<(String, String, String)> {
        self.all()
            .iter()
            .filter_map(|w| {
                w.with_rec(|rec| {
                    ((!self.archive.worker(rec) && !rec.ephemeral) || board.current(&w.id).is_some())
                        .then(|| (w.id.clone(), rec.name.clone(), rec.state.clone()))
                })
            })
            .collect()
    }

    /// The Agents page's live list: active ones and those that ended in the last day, released ones aside.
    pub fn listing(&self) -> Value {
        let board_now = self.board.lock().unwrap().current_map();
        let at = now();
        let ws = self.all();
        let total = ws.len() + self.archived_count.load(Ordering::Relaxed);
        let mut list = Vec::new();
        for w in &ws {
            let show = w.with_rec(|r| {
                r.state != "released"
                    && (ACTIVE.contains(&r.state.as_str())
                        || matches!(r.state.as_str(), "queued" | "blocked")
                        || at - r.updated < RECENT)
            });
            if !show {
                continue;
            }
            let now_t = board_now.get(&w.id).cloned();
            let row = w.with_rec(|r| {
                let mut row = self.info_with_now(r, now_t);
                for (k, v) in brief_of(r).as_object().into_iter().flatten() {
                    row[k] = v.clone();
                }
                row
            });
            list.push(row);
        }
        json!({"type": "workers", "list": list, "total": total})
    }

    /// Flushes any pending dirty saves synchronously (compact JSON).
    pub fn flush_saves(&self) {
        self.flush_saves_sync();
    }

    fn flush_saves_sync(&self) {
        let w = self.save_workers_dirty.swap(false, Ordering::AcqRel);
        let t = self.save_threads_dirty.swap(false, Ordering::AcqRel);
        if !w && !t {
            return;
        }
        let _saving = self.saving.lock().unwrap();
        if w {
            let recs: Vec<Record> = self.all().iter().map(|w| w.rec()).collect();
            save_json_compact(&self.path, &recs);
        }
        if t {
            let recs: Vec<Record> = self.threads.lock().unwrap().iter().map(|w| w.rec()).collect();
            save_json_compact(&self.state.join("threads.json"), &recs);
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

    /// Saves workers.json (coalesced compact write) and flashes the workers list.
    pub fn changed_workers(&self) {
        self.schedule_save(true, false);
        self.events.flash(self.listing());
    }

    /// Saves threads.json (coalesced compact write) and flashes the threads list.
    pub fn changed_threads(&self) {
        self.schedule_save(false, true);
        self.events.flash(self.thread_listing());
    }

    /// Saves workers.json and threads.json (coalesced compact write) and sends the pages the new lists.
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
        } else if !self.workers.lock().unwrap().iter().any(|x| x.id == w.id) {
            // Re-promote a historical worker from workers-archive.jsonl back into the hot pool when unarchived.
            let log_path = self.dir.join(format!("{}.jsonl", w.id));
            if let Ok(log) = EventLog::open(&log_path) {
                let promoted = Worker::new(w.rec(), log, self.me.clone());
                self.workers.lock().unwrap().push(promoted);
                self.archived_count.fetch_sub(1.min(self.archived_count.load(Ordering::Relaxed)), Ordering::Relaxed);
                self.schedule_save(true, false);
            }
        }
        self.events.flash(self.listing());
        Ok(())
    }

    /// Removes the folder of an ended shikigami's worktree, and says what it did; its branch stays.
    /// Changes not committed there keep it unless `force`: removing them cannot be undone.
    pub async fn remove_worktree(&self, w: &Worker, force: bool) -> Result<String, String> {
        let _wt = w.worktree_lock.write().await;
        let name = w.name();
        let Some(wt) = w.rec().worktree else { return Err(format!("{name} has no worktree of its own")) };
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
        // Close any idle process still holding the worktree directory so follow-up sends start in the repo.
        w.close().await;
        worktree::remove(&wt, force).await?;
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
        self.changed();
        Ok(format!("removed its worktree {}; the branch {} stays in {}", wt.path, wt.branch, wt.repo))
    }

    /// Lists all tracked non-removed seimei worktrees and any orphan directories under `<state>/worktrees/`.
    pub async fn list_worktrees(&self, into: Option<&str>, filter: Option<&str>) -> Vec<worktree::WorktreeStatus> {
        let filter = filter.map(str::trim).filter(|s| !s.is_empty());
        let matches_filter = |st: &worktree::WorktreeStatus| -> bool {
            let Some(f) = filter else { return true };
            st.worker_id.as_deref() == Some(f)
                || st.worker_name.as_deref() == Some(f)
                || st.branch == f
                || st.path == f
                || Path::new(&st.path).file_name().and_then(|n| n.to_str()) == Some(f)
        };
        let mut seen_paths: HashSet<String> = HashSet::new();
        let mut out = Vec::new();
        for w in self.all() {
            let r = w.rec();
            let Some(wt) = r.worktree.filter(|t| !t.removed) else { continue };
            seen_paths.insert(wt.path.clone());
            let active = ACTIVE.contains(&r.state.as_str()) || matches!(r.state.as_str(), "starting" | "queued");
            let st = worktree::inspect(&wt, Some(r.id), Some(r.name), Some(r.state), active, into).await;
            if matches_filter(&st) {
                out.push(st);
            }
        }
        let wt_root = self.state.join("worktrees");
        if let Ok(rd) = std::fs::read_dir(&wt_root) {
            let mut dirs: Vec<PathBuf> = rd.flatten().map(|e| e.path()).filter(|p| p.is_dir()).collect();
            dirs.sort();
            for dir in dirs {
                let pstr = dir.display().to_string();
                if seen_paths.contains(&pstr) {
                    continue;
                }
                if let Some(st) = worktree::inspect_orphan_dir(&dir, into).await
                    && matches_filter(&st)
                {
                    out.push(st);
                }
            }
        }
        out
    }

    /// Prunes merged/stale seimei worktrees, strictly refusing active, dirty, or unmerged worktrees unless `force` is true (active workers are always refused).
    pub async fn prune_worktrees(
        &self,
        into: Option<&str>,
        filter: Option<&str>,
        force: bool,
        dry_run: bool,
        delete_branch: bool,
    ) -> (Vec<String>, Vec<(String, String)>, Vec<(String, String)>) {
        let items = self.list_worktrees(into, filter).await;
        let mut pruned = Vec::new();
        let mut skipped = Vec::new();
        let mut errors = Vec::new();
        let mut changed = false;

        for item in items {
            let label = match (&item.worker_name, &item.worker_id) {
                (Some(n), Some(id)) => format!("{n} ({id}, {})", item.branch),
                _ => format!("{} ({})", item.path, item.branch),
            };
            if item.active_worker {
                skipped.push((label, item.reason));
                continue;
            }
            if !item.prunable && !force {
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

            let wt = worktree::Worktree {
                path: item.path.clone(),
                repo: item.repo.clone(),
                branch: item.branch.clone(),
                removed: false,
            };
            let removed = if let Some(wid) = item.worker_id.as_deref()
                && let Some(w) = self.get(wid)
            {
                let _guard = w.worktree_lock.write().await;
                if ACTIVE.contains(&w.state().as_str()) || matches!(w.state().as_str(), "starting" | "queued") {
                    skipped.push((label, format!("active worker ({})", w.state())));
                    continue;
                }
                w.close().await;
                match worktree::remove(&wt, force).await {
                    Ok(()) => {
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
                        changed = true;
                        Ok(())
                    }
                    Err(e) => Err(e),
                }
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
            self.changed();
        }
        (pruned, skipped, errors)
    }

    /// Auto-archiving needs no event: tell the pages when a shikigami's 12 hours or a thread's 24 run out.
    /// Also drops in-memory log caches on ended or auto-archived workers and rolls old finished workers to workers-archive.jsonl.
    pub async fn sweep(self: Arc<Self>) {
        loop {
            let mut hidden: HashSet<String> = HashSet::new();
            for w in self.all() {
                let (archived, ended) =
                    w.with_rec(|rec| (self.archive.worker(rec), crate::archive::ENDED.contains(&rec.state.as_str())));
                if archived {
                    hidden.insert(w.id.clone());
                }
                if archived || ended {
                    w.log.set_cache(0);
                }
            }
            for w in self.threads() {
                let (archived, ended) =
                    w.with_rec(|rec| (self.archive.thread(rec), crate::archive::ENDED.contains(&rec.state.as_str())));
                if archived {
                    hidden.insert(w.id.clone());
                }
                if archived || ended {
                    w.log.set_cache(0);
                }
            }
            let me = self.clone();
            let archived_now = tokio::task::spawn_blocking(move || me.archive_old_workers(HOT_ARCHIVE_AGE, HOT_FINISHED_CAP))
                .await
                .unwrap_or(0);
            let changed = {
                let mut h = self.hidden.lock().unwrap();
                let changed = *h != hidden;
                *h = hidden;
                changed
            };
            if changed || archived_now > 0 {
                self.events.flash(self.listing());
                self.events.flash(self.thread_listing());
            }
            tokio::time::sleep(Duration::from_secs(300)).await;
        }
    }

    /// Cached `scan_user_events` for a worker log keyed by `(len, mtime_secs, mtime_nsec)`.
    fn cached_user_events(&self, w: &Worker) -> Vec<Value> {
        let sig = std::fs::metadata(w.log.path()).ok().map(|m| {
            let (_, len, mt, nsec) = file_sig(&m);
            (len, mt, nsec)
        });
        if let Some(sig) = sig {
            let cache = self.user_ev_cache.lock().unwrap();
            if let Some((prev, evs)) = cache.get(&w.id)
                && *prev == sig
            {
                return evs.clone();
            }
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

    /// Metrics for every hot shikigami (or one, including archived), newest first. Blocking: it prices transcripts across all harnesses.
    pub fn metrics(&self, cost: &Cost, events: &WorkerEvents, only: Option<&str>) -> Vec<Value> {
        cost.refresh();
        let mut spend = cost.sessions(0.0, f64::INFINITY);
        let extra = self.usage.extra_sessions(&crate::agy::default_root(), &crate::usage_cache::default_codex_root());
        for (sid, s) in extra {
            spend.entry(sid).or_default().merge(&s);
        }
        let by_worker = events.get();
        let at = now();
        let targets: Vec<Arc<Worker>> = match only {
            Some(id) => self.get(id).into_iter().collect(),
            None => self.newest_first(),
        };
        let mut out = Vec::with_capacity(targets.len());
        for w in targets {
            let rec = w.rec();
            let log = self.cached_user_events(&w);
            let evs = by_worker.get(&w.id).map_or(&[][..], Vec::as_slice);
            let s = spend.get(&rec.session_id);
            let mut m = metrics::worker_evs(&rec, &log, evs, s, at);
            m["harness"] = json!(self.harness_key(rec.harness.as_deref()));
            out.push(m);
        }
        out
    }

    /// Per-session metadata for shikigami and side threads, keyed by session id, for Usage enrichment.
    pub fn session_meta(&self, events: &WorkerEvents) -> HashMap<String, crate::usage::SessionMeta> {
        self.session_meta_for(events, None)
    }

    /// Like `session_meta`, scanning logs only for workers whose `session_id` is in `wanted` (when provided).
    pub fn session_meta_for(
        &self,
        events: &WorkerEvents,
        wanted: Option<&HashSet<String>>,
    ) -> HashMap<String, crate::usage::SessionMeta> {
        let by_worker = events.get();
        let at = now();
        let mut out = HashMap::new();
        let mut add = |w: Arc<Worker>, is_thread: bool| {
            let wanted_match = w.with_rec(|r| {
                !((!is_thread && r.state == "released") || r.session_id.is_empty())
                    && wanted.is_none_or(|set| set.contains(&r.session_id))
            });
            if !wanted_match {
                return;
            }
            let rec = w.rec();
            let log = self.cached_user_events(&w);
            let evs = by_worker.get(&w.id).map_or(&[][..], Vec::as_slice);
            let m = metrics::worker_evs(&rec, &log, evs, None, at);
            out.insert(
                rec.session_id,
                crate::usage::SessionMeta {
                    worker_id: (!is_thread).then(|| rec.id.clone()),
                    thread_id: is_thread.then_some(rec.id),
                    state: rec.state,
                    model: rec.model,
                    effort: rec.effort.unwrap_or_default(),
                    context: rec.context_cap,
                    cwd: rec.cwd,
                    wall_sec: m["wall"].as_f64().unwrap_or(0.0),
                    busy_sec: m["busy"].as_f64().unwrap_or(0.0),
                    reopened: !is_thread && m["reopened"] == true,
                    followups: if is_thread { 0 } else { m["followups"].as_u64().unwrap_or(0) as usize },
                    followups_seimei: if is_thread {
                        0
                    } else {
                        m["followups_by"]["seimei"].as_u64().unwrap_or(0) as usize
                    },
                    followups_user: if is_thread {
                        0
                    } else {
                        m["followups_by"]["user"].as_u64().unwrap_or(0) as usize
                    },
                    asks: if is_thread { 0 } else { m["asks"].as_u64().unwrap_or(0) as usize },
                },
            );
        };
        for w in self.all() {
            add(w, false);
        }
        for w in self.threads() {
            add(w, true);
        }
        out
    }

    /// seimei's own sessions by session id, so listings can tell them from the user's.
    /// A released one is the user's: it shows with their sessions.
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

    /// The user's running sessions, as the page lists them.
    pub fn user_sessions(&self) -> Vec<Value> {
        let mut rows = sessions::listing(&self.own_sessions());
        for r in &mut rows {
            r["adoptable"] = json!(self.adoptable(r));
        }
        rows
    }

    /// show_image and send_file for one of the user's own sessions (`seimei mcp`): the session is the one whose process runs the caller.
    pub fn share_for(&self, pid: u32, tool: &str, args: &Value) -> Value {
        let own = self.own_sessions();
        let rows = sessions::all(&own);
        // The nearest session up the caller's process tree: a session started inside another one is its own.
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
        let from = json!({"from": s.name, "session": s.session_id, "lane": "c"});
        let r = if tool == "show_artifact" {
            crate::tools::share_artifact(&self.events, &self.artifacts, &self.denied(), args, from)
        } else {
            crate::tools::share(&self.events, &self.files, &self.uploads, &self.denied(), tool, args, from)
        };
        if r["isError"] != true {
            let (what, label) = if tool == "show_artifact" {
                ("an artifact", chars(as_text(&args["title"]).trim(), 200))
            } else {
                (if tool == "show_image" { "an image" } else { "a file" }, chars(&as_text(&args["caption"]), 200))
            };
            let suffix = if label.is_empty() { label } else { format!(": {label}") };
            self.notify(&format!("the user's session \"{}\" showed the user {what}{suffix}", s.name), false, None);
        }
        r
    }

    /// An event line about one shikigami for the dispatcher. Lines with the same key replace each other; an empty line takes one back.
    /// A quiet shikigami's events still become notes, never urgent wakeups.
    pub fn tell(&self, worker: &str, line: &str, urgent: bool, key: Option<&str>) {
        let (line, quiet) = match self.get(worker) {
            Some(w) => w.with_rec(|r| (format!("shikigami {} ({}) {line}", r.name, w.id), r.quiet)),
            None => (line.into(), false),
        };
        self.notify(&line, urgent && !quiet, key);
    }

    /// An event line for the dispatcher: lines close together go as one message, repeats collapse.
    /// Urgent ones go now; the rest wait for its next turn (Dispatcher::note, at most HOLD).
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

    /// Registers a finished Antigravity worker in the warm LRU pool and evicts oldest idle workers beyond `WARM_IDLE_CAP`.
    fn warm_register(&self, id: &str) {
        let evicted = self.warm_idle.lock().unwrap().touch(id, WARM_IDLE_CAP);
        for old_id in evicted {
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

    /// A card in the conversation; the dispatcher hears about it now (a stop: at its next turn).
    pub fn report(&self, w: &Worker, event: &str, text: &str) {
        if w.is_thread() {
            return;
        }
        let name = w.name();
        let report_path =
            matches!(event, "done" | "failed").then(|| write_long_report(&self.dir, &w.id, text)).flatten();
        let mut card_text = chars(text, 4000);
        if let Some(rp) = &report_path
            && text.chars().count() > 4000
        {
            card_text.push_str(&format!("\n\n[full report: {}]", rp.display()));
        }
        let _ = self
            .events
            .add(json!({"type": "worker", "worker": w.id, "name": name, "event": event, "text": card_text}));
        let line = match event {
            "done" => format_end_wakeup("finished", text, w.log.path(), report_path.as_deref()),
            "failed" => format_end_wakeup("failed", text, w.log.path(), report_path.as_deref()),
            "asking" => format!("asks: {}", chars(text, 1000)),
            "stopped" => "was stopped".into(),
            _ => "was interrupted by a restart".into(),
        };
        let bundled = matches!(event, "done" | "failed" | "stopped" | "interrupted")
            && self.watches.get().is_some_and(|ws| ws.bundles_worker(&w.id));
        // Everything but a stop the user asked for (or an end covered by a bundled watch) wakes the dispatcher.
        self.tell(&w.id, &line, event != "stopped" && !bundled, Some(&format!("report:{}", w.id)));
        if matches!(event, "done" | "failed" | "stopped" | "interrupted" | "blocked") {
            self.schedule_after_end(&w.id, event);
        }
    }

    /// Passive note after a worker finishes a turn that handed off to a linked peer (no full report card, no wakeup).
    pub fn report_peer_handoff(&self, w: &Worker, text: &str) {
        if w.is_thread() {
            return;
        }
        let summary = first_line(text, 160);
        let note = if summary.is_empty() {
            "handed off to peer".into()
        } else {
            format!("handed off to peer: {summary}")
        };
        self.tell(&w.id, &note, false, Some(&format!("report:{}", w.id)));
        self.schedule_after_end(&w.id, "done");
    }

    /// Returns whether a summon with `lock` and `after` would enter `"queued"` instead of launching immediately.
    pub fn will_queue(&self, lock: Option<&str>, after: &[String]) -> bool {
        let lock = lock.map(str::trim).filter(|s| !s.is_empty());
        if let Some(l) = lock
            && self.lock_is_busy(l, None)
        {
            return true;
        }
        for key in after {
            let key = key.trim();
            if key.is_empty() {
                continue;
            }
            if let Some(up) = self.find(key)
                && up.state() != "done"
            {
                return true;
            }
        }
        false
    }

    fn lock_spec(&self, name: &str) -> Option<&LockSpec> {
        self.locks.get().and_then(|m| m.get(name))
    }

    fn lock_is_busy(&self, lock_name: &str, ignore_id: Option<&str>) -> bool {
        self.all().iter().any(|w| {
            if ignore_id == Some(w.id.as_str()) {
                return false;
            }
            let r = w.rec();
            r.lock.as_deref() == Some(lock_name)
                && (r.lock_held || matches!(r.state.as_str(), "starting" | "running" | "asking"))
        })
    }

    fn build_after_handoff(&self, after_ids: &[String], base_task: &str) -> String {
        let mut blocks = Vec::new();
        for up_id in after_ids {
            let Some(up) = self.get(up_id) else { continue };
            let pr = up.rec();
            let fb = if !pr.result.trim().is_empty() {
                Some(pr.result)
            } else if !pr.summary.trim().is_empty() {
                Some(pr.summary)
            } else {
                None
            };
            let log_path = up.log.path().to_path_buf();
            let summary = crate::tools::peek_log_last_assistant(&log_path).or(fb);
            let (files, extra) = crate::tools::edited_files_from_log(&log_path, crate::tools::HANDOFF_FILES_MAX);
            blocks.push(crate::tools::format_handoff(&pr.name, &up.id, summary.as_deref(), &files, extra));
        }
        if blocks.is_empty() {
            base_task.to_string()
        } else {
            format!("{}\n\n---\n\n{base_task}", blocks.join("\n\n"))
        }
    }

    fn schedule_after_end(&self, ended_id: &str, ended_state: &str) {
        let Some(pool) = self.me.upgrade() else { return };
        let id = ended_id.to_string();
        let st = ended_state.to_string();
        tokio::spawn(async move {
            pool.process_queues(Some(id), Some(st)).await;
        });
    }

    /// Marks `w` blocked with `reason`, emits a worker card + urgent dispatcher wakeup, and returns its id.
    fn mark_blocked(&self, w: &Arc<Worker>, reason: &str) {
        w.set("blocked", |r| {
            r.lock_held = false;
            r.blocked_reason = Some(reason.to_string());
            r.summary = first_line(reason, 160);
            r.queued_task = None;
            r.queued_worktree = None;
            r.queued_base_ref = None;
        });
        let _ = self.events.add(json!({
            "type": "worker",
            "worker": w.id,
            "name": w.name(),
            "event": "blocked",
            "text": chars(reason, 4000),
        }));
        self.tell(&w.id, &format!("blocked: {reason}"), true, Some(&format!("blocked:{}", w.id)));
    }

    /// Propagates upstream failure/stop/block to all transitive `"queued"` dependents so none hang forever.
    fn propagate_blocked(&self, roots: Vec<(String, String, String)>) {
        let mut queue = std::collections::VecDeque::from(roots);
        let mut seen = HashSet::new();
        while let Some((bad_id, bad_name, bad_state)) = queue.pop_front() {
            if !seen.insert(bad_id.clone()) {
                continue;
            }
            for w in self.all() {
                let r = w.rec();
                if r.state != "queued" || !r.after.contains(&bad_id) {
                    continue;
                }
                let reason = format!("upstream {bad_name} ({bad_id}) {bad_state}");
                self.mark_blocked(&w, &reason);
                queue.push_back((w.id.clone(), r.name, "blocked".into()));
            }
        }
    }

    async fn run_lock_check(&self, lock_name: &str, prev: &Record, next: &Record) -> Result<(), String> {
        let Some(spec) = self.lock_spec(lock_name) else { return Ok(()) };
        let Some(argv) = spec.check_command.as_ref() else { return Ok(()) };
        let Some((prog, args)) = argv.split_first() else { return Ok(()) };
        let mut cmd = tokio::process::Command::new(prog);
        cmd.args(args)
            .env("SEIMEI_LOCK_NAME", lock_name)
            .env("SEIMEI_PREV_WORKER_ID", &prev.id)
            .env("SEIMEI_PREV_WORKER_NAME", &prev.name)
            .env("SEIMEI_PREV_WORKER_STATE", &prev.state)
            .env("SEIMEI_NEXT_WORKER_ID", &next.id)
            .env("SEIMEI_NEXT_WORKER_NAME", &next.name)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .kill_on_drop(true);
        let out = tokio::time::timeout(spec.timeout, cmd.output())
            .await
            .map_err(|_| format!("check_command timed out after {}s", spec.timeout.as_secs()))?
            .map_err(|e| format!("could not run check_command {prog:?}: {e}"))?;
        if out.status.success() {
            Ok(())
        } else {
            let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
            let stdout = String::from_utf8_lossy(&out.stdout).trim().to_string();
            let detail = if !stderr.is_empty() {
                stderr
            } else if !stdout.is_empty() {
                stdout
            } else {
                format!("exit {}", out.status)
            };
            Err(detail)
        }
    }

    /// Serializes lock handoffs (`check_command`), DAG upstream failure propagation, and FIFO promotion of ready `"queued"` workers.
    pub async fn process_queues(self: Arc<Self>, ended_id: Option<String>, ended_state: Option<String>) {
        let _sched = self.sched_lock.lock().await;

        let mut released_lock: Option<(String, Record)> = None;
        if let Some(eid) = ended_id.as_deref()
            && let Some(ended_w) = self.get(eid)
        {
            let prev_rec = ended_w.rec();
            if prev_rec.lock_held
                && let Some(lname) = prev_rec.lock.clone()
            {
                ended_w.edit(|r| r.lock_held = false);
                let mut updated_prev = prev_rec.clone();
                if let Some(st) = ended_state.as_deref() {
                    updated_prev.state = st.to_string();
                }
                released_lock = Some((lname, updated_prev));
            }
            if let Some(st) = ended_state.as_deref()
                && matches!(st, "failed" | "stopped" | "interrupted" | "blocked")
            {
                self.propagate_blocked(vec![(eid.to_string(), prev_rec.name, st.to_string())]);
            }
        }

        // Sweep any queued worker whose upstream already ended non-done (e.g. after restart).
        let mut stale_bad = Vec::new();
        for w in self.all() {
            let r = w.rec();
            if r.state != "queued" || r.after.is_empty() {
                continue;
            }
            for up_id in &r.after {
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
                        stale_bad.push((w.id.clone(), r.name.clone(), "blocked".into()));
                        break;
                    }
                }
            }
        }
        if !stale_bad.is_empty() {
            self.propagate_blocked(stale_bad);
        }

        // If a lock was just released and has a ready FIFO waiter, run its configured check_command before handoff.
        if let Some((lname, prev_rec)) = released_lock {
            let mut waiters: Vec<(f64, String, Arc<Worker>)> = self
                .all()
                .into_iter()
                .filter_map(|w| {
                    let r = w.rec();
                    if r.state != "queued" || r.lock.as_deref() != Some(lname.as_str()) {
                        return None;
                    }
                    let deps_done = r.after.iter().all(|id| self.get(id).is_some_and(|u| u.state() == "done"));
                    deps_done.then_some((r.created, r.id, w))
                })
                .collect();
            waiters.sort_by(|a, b| a.0.total_cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
            if let Some((_, _, first_waiter)) = waiters.first() {
                let next_rec = first_waiter.rec();
                if let Err(err) = self.run_lock_check(&lname, &prev_rec, &next_rec).await {
                    let reason = format!("lock \"{lname}\" check_command failed: {err}");
                    let mut blocked_roots = Vec::new();
                    for (_, _, w) in waiters {
                        let name = w.name();
                        self.mark_blocked(&w, &reason);
                        blocked_roots.push((w.id.clone(), name, "blocked".into()));
                    }
                    self.propagate_blocked(blocked_roots);
                }
            }
        }

        // Promote ready queued workers in strict FIFO order (created, id).
        let mut queued: Vec<(f64, String, Arc<Worker>)> = self
            .all()
            .into_iter()
            .filter_map(|w| {
                let r = w.rec();
                (r.state == "queued").then_some((r.created, r.id, w))
            })
            .collect();
        queued.sort_by(|a, b| a.0.total_cmp(&b.0).then_with(|| a.1.cmp(&b.1)));

        for (_, _, w) in queued {
            let r = w.rec();
            if r.state != "queued" {
                continue;
            }
            let deps_done = r.after.iter().all(|id| self.get(id).is_some_and(|u| u.state() == "done"));
            if !deps_done {
                continue;
            }
            if let Some(lname) = r.lock.as_deref()
                && self.lock_is_busy(lname, Some(&w.id))
            {
                continue;
            }
            if self.running() >= crate::tools::MAX_RUNNING {
                continue;
            }

            // Prepare deferred worktree (if any) and assemble upstream handoff summaries at launch time.
            let mut created_wt: Option<Worktree> = None;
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
                        let reason = format!("worktree setup failed on launch: {e}");
                        self.mark_blocked(&w, &reason);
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
            let holds_lock = r.lock.is_some();
            w.set("starting", |rec| {
                rec.task = launch_prompt.clone();
                rec.lock_held = holds_lock;
                rec.summary.clear();
                rec.queued_task = None;
                rec.queued_worktree = None;
                rec.queued_base_ref = None;
            });
            self.summoned(&w, &launch_prompt);
            if let Err(e) = w.send(&launch_prompt, None, vec![]).await {
                if let Some(wt) = &created_wt {
                    w.close().await;
                    let _ = worktree::remove(wt, true).await;
                }
                self.plugins.forget(&w.name(), Some(&w.id));
                w.set("failed", |rec| {
                    rec.lock_held = false;
                    rec.summary = first_line(&e, 160);
                    if let Some(wt) = &created_wt {
                        rec.worktree = Some(Worktree { removed: true, ..wt.clone() });
                        rec.cwd = wt.repo.clone();
                    }
                });
                let _ = self.events.add(json!({
                    "type": "worker",
                    "worker": w.id,
                    "name": w.name(),
                    "event": "failed",
                    "text": chars(&e, 4000),
                }));
                self.tell(&w.id, &format!("failed to start from queue: {e}"), true, Some(&format!("report:{}", w.id)));
                self.propagate_blocked(vec![(w.id.clone(), w.name(), "failed".into())]);
            }
        }
    }

    /// Its task on the board: the one seimei named, or a new one (project from its folder unless given).
    fn file(&self, w: &Worker, title: &str, project: Option<&str>, link: Option<&str>) -> Result<(), String> {
        let r = w.rec();
        let cwd = r.project_dir();
        let project = project.map(String::from).or_else(|| project_of(&format!("{cwd}/x"))).unwrap_or_else(|| {
            if Path::new(&cwd) == home() {
                "home".into()
            } else {
                Path::new(&cwd).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
            }
        });
        let mut board = self.board.lock().unwrap();
        board.attach(&w.id, &r.name, &r.task, &project, title, link).map_err(|e| e.to_string())?;
        Ok(())
    }

    /// Starts a new shikigami on its first task. Errors are for the dispatcher: a mode above the config's ceiling, an unknown effort, context, board item, tool group or harness.
    pub async fn summon(&self, s: Summon) -> Result<Arc<Worker>, String> {
        self.summon_inner(s, None, None).await
    }

    /// Replaces a finished, stopped or asking shikigami with a fresh session carrying its handoff, board task and active worktree.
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
        let check_state = |st: &str| {
            if matches!(st, "done" | "failed" | "stopped" | "interrupted" | "asking") {
                Ok(())
            } else {
                Err(format!("{} is {} (stop it first)", prev.name(), st))
            }
        };
        let check_archived = || {
            if self.archive.worker(&prev.rec()) {
                Err(format!("{} is archived", prev.name()))
            } else {
                Ok(())
            }
        };
        check_state(&prev.state())?;
        check_archived()?;
        let _wt_lock = prev.worktree_lock.write().await;
        self.rotate_locked(prev, task, tid.as_deref(), max_running, confirmed, "seimei", &_wt_lock).await
    }

    /// Rotates `prev` on behalf of `sender` (`message_peer(..., rotate=true)`), reserving the hop under `prev.worktree_lock`.
    async fn rotate_from_peer(
        &self,
        prev: &Arc<Worker>,
        sender: &Worker,
        msg_text: &str,
    ) -> Result<(Arc<Worker>, u32, u32), PeerRotateErr> {
        let check_state = |st: &str| {
            if st == "running" || st == "starting" {
                Err(format!(
                    "{} is still {st}; wait for its turn to end (or stop it) before rotating",
                    prev.name()
                ))
            } else if st == "released" {
                Err(format!("{} is your own session; hand it back before rotating", prev.name()))
            } else {
                Ok(())
            }
        };
        check_state(&prev.state()).map_err(PeerRotateErr::Failed)?;
        let wt_lock = prev.worktree_lock.write().await;
        check_state(&prev.state()).map_err(PeerRotateErr::Failed)?;
        let (hop, cap) = sender.reserve_peer_hop(self, prev).map_err(PeerRotateErr::Escalated)?;
        let sender_name = sender.name();
        let header = format!(
            "[peer {sender_name} ({}), hop {hop}/{cap} - reply with mcp__shikigami__message_peer or end your turn to report to seimei]",
            sender.id
        );
        let body = format!("{header}\n\n{msg_text}");
        // Peer rotate replaces an ended/asking peer 1-for-1; bypass MAX_RUNNING since workers cannot pass confirmed=true.
        match self.rotate_locked(prev, body, None, usize::MAX, true, &sender_name, &wt_lock).await {
            Ok(fresh) => Ok((fresh, hop, cap)),
            Err(e) => {
                {
                    let _guard = self.peer_lock.lock().unwrap();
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
        _wt_lock: &tokio::sync::RwLockWriteGuard<'_, ()>,
    ) -> Result<Arc<Worker>, String> {
        let check_state = |st: &str| {
            if st == "running" || st == "starting" {
                Err(format!(
                    "{} is still {st}; wait for its turn to end (or stop it) before rotating",
                    prev.name()
                ))
            } else if st == "released" {
                Err(format!("{} is your own session; hand it back before rotating", prev.name()))
            } else {
                Ok(())
            }
        };
        let check_archived = || {
            if self.archive.worker(&prev.rec()) {
                Err(format!("{} is archived", prev.name()))
            } else {
                Ok(())
            }
        };
        let state = prev.state();
        check_state(&state)?;
        check_archived()?;
        if state == "asking" {
            prev.stop().await;
            let _ = self.events.add(json!({
                "type": "worker",
                "event": "settled",
                "worker": prev.id,
                "name": prev.name(),
                "by": settled_by,
            }));
        }
        let running = self.running();
        if running >= max_running && !confirmed {
            return Err(format!(
                "{running} shikigami are already running. Ask the user before rotating, then call again with \
                 confirmed=true."
            ));
        }
        prev.close().await;
        let rec = {
            let _guard = self.peer_lock.lock().unwrap();
            prev.rec()
        };
        let active_wt = rec.worktree.clone().filter(|t| !t.removed);
        let link = tid
            .map(|t| t.trim().to_string())
            .filter(|t| !t.is_empty())
            .or_else(|| self.current(&prev.id).map(|(id, _)| id));
        let s = Summon {
            name: rotated_name(&rec.name),
            task,
            cwd: rec.cwd.clone(),
            model: rec.model.clone(),
            effort: rec.effort.clone(),
            context: rec.context_cap.clone(),
            subagents: rec.subagents.clone(),
            project: None,
            link: link.clone(),
            tools: rec.tools.clone(),
            mode: rec.mode.clone(),
            harness: rec.harness.clone(),
            account: rec.account.clone(),
            worktree: None,
            base_ref: None,
            quiet: rec.quiet,
            ephemeral: rec.ephemeral && link.is_none(),
            timeout_mins: rec.timeout_mins,
            handoff_from: Some(prev.id.clone()),
            role: rec.role.clone(),
            can_message: vec![],
            max_peer_turns: rec.max_peer_turns,
            channels: rec.channels.clone(),
            max_channel_messages: rec.max_channel_messages,
            ..Summon::default()
        };
        let inherited = (!rec.can_message.is_empty()
            || !rec.peer_turns.is_empty()
            || !rec.channel_turns.is_empty())
        .then(|| InheritedComms {
            prev_id: prev.id.clone(),
            can_message: rec.can_message.clone(),
            peer_turns: rec.peer_turns.clone(),
            channel_turns: rec.channel_turns.clone(),
        });
        let fresh = self.summon_inner(s, active_wt.clone(), inherited).await?;
        let cleared_peers = {
            let _guard = self.peer_lock.lock().unwrap();
            let prev_rec = prev.rec();
            let had_comms = !prev_rec.can_message.is_empty()
                || !prev_rec.peer_turns.is_empty()
                || !prev_rec.channels.is_empty()
                || !prev_rec.channel_turns.is_empty();
            // Rewire any peer linked to `prev` while `summon_inner` was running so no asymmetric link remains.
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
            if had_comms {
                prev.edit(|r| {
                    r.can_message.clear();
                    r.peer_turns.clear();
                    r.channels.clear();
                    r.channel_turns.clear();
                });
            }
            had_comms
        };
        let transferred_wt = active_wt.is_some();
        if let Some(wt) = active_wt {
            // Transfer worktree ownership to `fresh` so `remove_worktree(prev)` can never delete an active checkout.
            prev.edit(|r| {
                r.worktree = None;
                r.cwd = wt.repo;
            });
        }
        if cleared_peers || transferred_wt {
            self.changed_workers();
        }
        let _ = self.set_archived(prev, true);
        Ok(fresh)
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
                "mode {m} lets through more than the shikigami mode set in config ({}); only the user can raise it, \
                 on the Agents page",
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
            let enabled = if names.is_empty() { "none".into() } else { names.join(", ") };
            return Err(format!("no such tool group: {} (enabled: {enabled})", unknown.join(", ")));
        }
        let harness = s
            .harness
            .as_deref()
            .filter(|h| !h.is_empty())
            .or_else(|| self.default_harness())
            .filter(|h| *h != harness::KIND);
        let agent = if let Some(h) = harness {
            match self.agent(h) {
                Some(a) => Some(a),
                None => {
                    let agents = self.agents.get().map(|a| a.keys().map(|k| format!("acp:{k}")).collect::<Vec<_>>());
                    let agents = agents.unwrap_or_default();
                    let known = if agents.is_empty() { "none in config".into() } else { agents.join(", ") };
                    return Err(format!("harness is {} or an ACP agent from config [agents] ({known})", harness::KIND));
                }
            }
        } else {
            None
        };
        let board_title = title_of(&s.task, &name);
        let task_prompt = match s.handoff_from.as_deref().map(str::trim).filter(|k| !k.is_empty()) {
            None => s.task.clone(),
            Some(from_key) => {
                let (from_name, from_id, log_path, fallback_summary) = if let Some(prev) = self.find(from_key) {
                    let pr = prev.rec();
                    let fb = if !pr.result.trim().is_empty() {
                        Some(pr.result)
                    } else if !pr.summary.trim().is_empty() {
                        Some(pr.summary)
                    } else {
                        None
                    };
                    (pr.name, prev.id.clone(), prev.log.path().to_path_buf(), fb)
                } else if let Some(path) = crate::tools::safe_worker_log(self.state(), from_key) {
                    (from_key.to_string(), from_key.to_string(), path, None)
                } else {
                    return Err(format!("no shikigami \"{from_key}\" to hand off from"));
                };
                let summary = crate::tools::peek_log_last_assistant(&log_path).or(fallback_summary);
                let (files, extra) = crate::tools::edited_files_from_log(&log_path, crate::tools::HANDOFF_FILES_MAX);
                let block = crate::tools::format_handoff(&from_name, &from_id, summary.as_deref(), &files, extra);
                format!("{block}\n\n---\n\n{}", s.task)
            }
        };
        let timeout_mins = s.timeout_mins.filter(|&m| m >= 1);
        let at = now();
        let timeout_at = timeout_mins.map(|m| at + f64::from(m) * timeout_unit_secs());
        let model = match (harness, agent) {
            (Some(h), Some(a)) if !a.models.is_empty() => {
                if s.model.is_empty() {
                    a.model.unwrap_or_else(|| a.models[0].clone())
                } else if a.models.iter().any(|m| m == &s.model) {
                    s.model.clone()
                } else {
                    return Err(format!("model for {h} is one of {}", a.models.join(", ")));
                }
            }
            (Some(h), Some(a)) => a.model.unwrap_or_else(|| h.to_string()),
            (Some(h), None) => h.to_string(),
            (None, _) if s.model.is_empty() => crate::plan::get().work.clone(),
            (None, _) => s.model.clone(),
        };
        let subagents = if s.subagents.is_empty() {
            if harness.is_some() { String::new() } else { crate::plan::get().quick.clone() }
        } else {
            s.subagents.clone()
        };
        let role = match s.role.as_deref().map(str::trim).filter(|r| !r.is_empty()) {
            None => None,
            Some(r @ ("build" | "gate")) => Some(r.to_string()),
            Some(r) => return Err(format!("role is build or gate, not {r}")),
        };
        let max_peer_turns = match s.max_peer_turns {
            None => None,
            Some(n) if (1..=HARD_MAX_PEER_TURNS).contains(&n) => Some(n),
            Some(_) => return Err(format!("max_peer_turns must be between 1 and {HARD_MAX_PEER_TURNS}")),
        };
        let channels = normalize_channels(&s.channels)?;
        let max_channel_messages = match s.max_channel_messages {
            None => None,
            Some(n) if (1..=HARD_MAX_CHANNEL_MESSAGES).contains(&n) => Some(n),
            Some(_) => return Err(format!("max_channel_messages must be between 1 and {HARD_MAX_CHANNEL_MESSAGES}")),
        };
        let (replacing_peer_id, peer_ids, peer_turns, channel_turns) = match inherited_comms {
            Some(c) => (Some(c.prev_id), c.can_message, c.peer_turns, c.channel_turns),
            None => {
                let mut ids: Vec<String> = vec![];
                for key in &s.can_message {
                    let key = key.trim();
                    if key.is_empty() {
                        continue;
                    }
                    let Some(peer) = self.find(key) else {
                        return Err(format!("no shikigami \"{key}\" to link"));
                    };
                    if peer.is_thread() {
                        return Err(format!("cannot link side thread \"{key}\""));
                    }
                    let peer_rec = peer.rec();
                    if self.archive.worker(&peer_rec) {
                        return Err(format!("cannot link archived shikigami \"{}\"", peer_rec.name));
                    }
                    if peer_rec.state == "released" {
                        return Err(format!("cannot link released shikigami \"{}\"", peer_rec.name));
                    }
                    if !ids.contains(&peer.id) {
                        ids.push(peer.id.clone());
                    }
                }
                (None, ids, BTreeMap::new(), BTreeMap::new())
            }
        };
        let lock = match s.lock.as_deref().map(str::trim).filter(|l| !l.is_empty()) {
            None => None,
            Some(l) if l.chars().count() > 64 || l.chars().any(|c| c.is_control()) => {
                return Err("lock must be 64 characters or fewer without control characters".into());
            }
            Some(l) => Some(l.to_string()),
        };
        let mut after_ids: Vec<String> = Vec::new();
        for key in &s.after {
            let key = key.trim();
            if key.is_empty() {
                continue;
            }
            let Some(up) = self.find(key) else {
                return Err(format!("no shikigami \"{key}\" for after dependency"));
            };
            if up.is_thread() {
                return Err(format!("cannot depend on side thread \"{key}\""));
            }
            let up_rec = up.rec();
            if up_rec.state == "released" {
                return Err(format!("cannot depend on released shikigami \"{}\"", up_rec.name));
            }
            if matches!(up_rec.state.as_str(), "failed" | "stopped" | "interrupted" | "blocked") {
                return Err(format!(
                    "cannot depend on {} ({}): already {}",
                    up_rec.name, up.id, up_rec.state
                ));
            }
            if !after_ids.contains(&up.id) {
                after_ids.push(up.id.clone());
            }
        }
        let after_handoff = s.after_handoff.unwrap_or(true);

        // Serialize lock/DAG scheduling checks so concurrent summons for the same lock never race.
        let sched = self.sched_lock.lock().await;
        let deps_done = after_ids.iter().all(|id| self.get(id).is_some_and(|u| u.state() == "done"));
        let lock_busy = lock.as_deref().is_some_and(|l| {
            self.lock_is_busy(l, None)
                || self.all().iter().any(|w| {
                    let r = w.rec();
                    r.state == "queued" && r.lock.as_deref() == Some(l)
                })
        });
        let should_queue = !deps_done || lock_busy;

        let id = hex(&random_bytes(4));
        let created_new_wt = existing_wt.is_none() && !should_queue;
        let base_ref = s.base_ref.as_deref().map(str::trim).filter(|b| !b.is_empty());
        let wt_branch = s.worktree.as_deref().map(str::trim).filter(|b| !b.is_empty());
        if wt_branch.is_none() && base_ref.is_some() {
            return Err("base_ref requires worktree".into());
        }
        let (cwd, tree, queued_worktree, queued_base_ref) = match existing_wt {
            Some(wt) => (path.display().to_string(), Some(wt), None, None),
            None => match wt_branch {
                Some(branch) if should_queue => {
                    worktree::validate_add(&path, branch, base_ref).await?;
                    (
                        path.display().to_string(),
                        None,
                        Some(branch.to_string()),
                        base_ref.map(String::from),
                    )
                }
                Some(branch) => {
                    let at = self.state.join("worktrees").join(format!("{id}-{name}"));
                    let (wt, inner) = worktree::add(&path, branch, base_ref, &at).await?;
                    (inner.display().to_string(), Some(wt), None, None)
                }
                None => (path.display().to_string(), None, None, None),
            },
        };
        let mut tools: Vec<String> = vec![];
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
            if lock_busy
                && let Some(l) = &lock
            {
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
            cwd: cwd.clone(),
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
            channels,
            max_channel_messages,
            channel_turns,
            harness: harness.map(String::from),
            account: s.account.as_deref().map(str::trim).filter(|a| !a.is_empty()).map(String::from),
            tools,
            worktree: tree.clone(),
            lock: lock.clone(),
            lock_held: !should_queue && lock.is_some(),
            after: after_ids,
            after_handoff,
            blocked_reason: None,
            queued_task: should_queue.then_some(task_prompt.clone()),
            queued_worktree,
            queued_base_ref,
            ..Record::default()
        };
        // Never started: no record and no newly created worktree stay behind.
        let undo = async |e: String| {
            if created_new_wt
                && let Some(wt) = &tree
            {
                let _ = worktree::remove(wt, true).await;
            }
            Err(e)
        };
        let w = match self.add_worker(rec.clone()) {
            Ok(w) => w,
            Err(e) => return undo(e).await,
        };
        // Record symmetric reverse links (or rewire them on rotate) under peer_lock before spawning.
        let (touched_peers, newly_linked_peers) = {
            let _guard = self.peer_lock.lock().unwrap();
            let mut touched = false;
            let mut newly_linked: Vec<Arc<Worker>> = vec![];
            for peer_id in &peer_ids {
                if let Some(peer) = self.get(peer_id) {
                    let was_empty = peer.edit(|r| {
                        let empty = r.can_message.is_empty();
                        match replacing_peer_id.as_deref() {
                            Some(old_id) => {
                                rewire_peer_list(&mut r.can_message, old_id, &w.id);
                                rewire_peer_turns(&mut r.peer_turns, old_id, &w.id);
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
                    if was_empty && replacing_peer_id.is_none() {
                        peer.tools_stale.store(true, Ordering::SeqCst);
                        newly_linked.push(peer);
                    }
                }
            }
            (touched, newly_linked)
        };
        let rollback_peers = |clear_new: bool| {
            let _guard = self.peer_lock.lock().unwrap();
            for peer_id in &peer_ids {
                if let Some(peer) = self.get(peer_id) {
                    let now_empty = peer.edit(|r| {
                        match replacing_peer_id.as_deref() {
                            Some(old_id) => {
                                rewire_peer_list(&mut r.can_message, &w.id, old_id);
                                rewire_peer_turns(&mut r.peer_turns, &w.id, old_id);
                            }
                            None => {
                                r.can_message.retain(|id| id != &w.id);
                                r.peer_turns.remove(&w.id);
                            }
                        }
                        r.can_message.is_empty()
                    });
                    if now_empty && replacing_peer_id.is_none() {
                        peer.tools_stale.store(false, Ordering::SeqCst);
                    }
                }
            }
            if clear_new {
                w.edit(|r| {
                    r.can_message.clear();
                    r.peer_turns.clear();
                });
            }
        };
        if touched_peers {
            self.changed_workers();
        }
        if !s.ephemeral
            && let Err(e) = self.file(&w, &board_title, s.project.as_deref(), s.link.as_deref())
        {
            rollback_peers(false);
            self.workers.lock().unwrap().retain(|x| x.id != w.id);
            let _ = std::fs::remove_file(self.dir.join(format!("{}.jsonl", w.id)));
            if touched_peers {
                self.changed_workers();
            }
            return undo(e).await;
        }
        // Evict idle sessions on retroactively linked peers after filing succeeds so their next turn fetches message_peer.
        for peer in &newly_linked_peers {
            self.warm_remove(&peer.id);
            if !ACTIVE.contains(&peer.state().as_str()) {
                peer.evict_idle().await;
            }
        }
        // Release scheduling lock before sending or returning queued.
        drop(sched);
        if should_queue {
            self.changed_workers();
            let r = w.rec();
            let _ = self.events.add(json!({
                "type": "worker",
                "worker": w.id,
                "name": r.name,
                "event": "queued",
                "text": r.summary,
                "cwd": r.cwd,
                "model": r.model,
                "lock": r.lock,
                "after": r.after,
            }));
            return Ok(w);
        }
        self.summoned(&w, &launch_prompt);
        if let Err(e) = w.send(&launch_prompt, None, vec![]).await {
            rollback_peers(true);
            if touched_peers {
                self.changed_workers();
            }
            // Remove a newly created worktree when initial launch fails so retries on the same branch are not blocked.
            if created_new_wt
                && let Some(wt) = &tree
            {
                w.close().await;
                let _ = worktree::remove(wt, true).await;
            }
            // Its card is in the chat already: it shows as failed, not as starting for good.
            self.plugins.forget(&w.name(), Some(&w.id));
            w.set("failed", |r| {
                r.lock_held = false;
                r.summary = first_line(&e, 160);
                if created_new_wt
                    && let Some(wt) = &tree
                {
                    r.worktree = Some(Worktree { removed: true, ..wt.clone() });
                    r.cwd = wt.repo.clone();
                } else if !created_new_wt {
                    r.worktree = None;
                }
            });
            let _ = self.events.add(json!({"type": "worker", "worker": w.id, "name": w.name(), "event": "failed",
                "text": chars(&e, 4000)}));
            self.schedule_after_end(&w.id, "failed");
            return Err(e);
        }
        Ok(w)
    }

    /// Its card in the conversation: how it starts out.
    fn summoned(&self, w: &Worker, text: &str) {
        let r = w.rec();
        let _ = self.events.add(json!({"type": "worker", "worker": w.id, "name": r.name, "event": "summoned", "text": text,
            "cwd": r.cwd, "model": r.model, "effort": r.effort, "context_cap": r.context_cap,
            "subagents": r.subagents}));
    }

    /// A new worker on its record, with its log.
    fn add_worker(&self, rec: Record) -> Result<Arc<Worker>, String> {
        let log = EventLog::open(&self.dir.join(format!("{}.jsonl", rec.id))).map_err(|e| e.to_string())?;
        let w = Worker::new(rec, log, self.me.clone());
        self.workers.lock().unwrap().push(w.clone());
        Ok(w)
    }

    /// The command that resumes a session in a terminal, as the plugins run it (the queue's wrapper).
    /// `on` is an ACP harness, or None for the default; Err: that agent has no terminal command for its sessions.
    pub fn terminal_argv(&self, on: Option<&str>, name: &str, session_id: &str) -> Result<Vec<String>, String> {
        let argv = match on {
            None => harness::resume_argv(session_id.into()),
            Some(h) => (self.agent(h).and_then(|a| crate::agy::resume_argv(&a, session_id))).ok_or_else(|| {
                let agent = h.strip_prefix("acp:").unwrap_or(h);
                format!("{name} runs on the ACP agent {agent}, which cannot open in a terminal")
            })?,
        };
        Ok(self.plugins.wrap(name, argv))
    }

    /// The command that resumes a shikigami's session in a terminal.
    pub fn resume_argv(&self, w: &Worker) -> Result<Vec<String>, String> {
        let r = w.rec();
        let h = w.agent().map(|a| format!("acp:{a}"));
        self.terminal_argv(h.as_deref(), &r.name, &r.session_id)
    }

    /// Open its session in a terminal on the server: the window it opened in (its id, when known).
    async fn open_terminal(&self, w: &Worker, title: &str, extra: &[&str]) -> Result<Option<Value>, String> {
        let argv = self.resume_argv(w)?;
        self.open_argv(argv, &w.rec().cwd, title, extra).await
    }

    /// Resume a session in a terminal on the server, in its folder, with `extra` after the command (a first message).
    pub async fn open_session(
        &self,
        name: &str,
        session_id: &str,
        cwd: &str,
        title: &str,
        extra: &[&str],
    ) -> Result<Option<Value>, String> {
        let argv = self.terminal_argv(None, name, session_id)?;
        self.open_argv(argv, cwd, title, extra).await
    }

    /// Run a command in a terminal on the server, in cwd, with `extra` after it.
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

    /// Adopting one of the user's sessions, step one: the shikigami's agent process starts on it while the user's still runs (adopt ends that one next, then adopt_go).
    /// One released earlier comes back as itself: same id, name and log.
    /// Returns the worker and its record from before (None: a new one), for adopt_undo.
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
                let task = format!("You handed off your session \"{}\"", a.origin);
                let rec = Record {
                    id: hex(&random_bytes(4)),
                    name: slug(&a.name),
                    task,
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

    /// Take a start back: no worker (or the released one as it was), and the user's session goes on.
    pub async fn adopt_undo(&self, w: &Arc<Worker>, before: Option<Record>) {
        w.let_go().await;
        self.plugins.forget(&w.name(), Some(&w.id));
        match before {
            None => self.workers.lock().unwrap().retain(|x| x.id != w.id),
            Some(r) => *w.rec.lock().unwrap() = r,
        }
        self.changed();
    }

    /// Step two, once the user's process ended: on the board, in the conversation, and its first message.
    pub async fn adopt_go(
        &self,
        w: &Arc<Worker>,
        before: Option<Record>,
        a: &Adoption,
        first: &str,
    ) -> Result<(), String> {
        let r = w.rec();
        // A loaded ACP session never had the shikigami prompt: its first message carries it, as a new session's does.
        let first =
            if before.is_none() && w.agent().is_some() { format!("{}\n{first}", w.prompt()) } else { first.into() };
        match before {
            None => {
                if self.file(w, &a.origin, a.project.as_deref(), a.link.as_deref()).is_err() {
                    // The session is adopted already: a wrong task id only costs the link.
                    self.file(w, &a.origin, a.project.as_deref(), None)?;
                }
                self.summoned(w, &r.task);
            }
            Some(old) => {
                if let Some(path) = transcript(&a.session_id, &r.cwd) {
                    // What the user and the session did on the server, so the page reads on without a gap.
                    let at = Some(path.display().to_string());
                    let start = old.released.filter(|g| g.path == at).map(|g| g.offset);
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

    /// The released shikigami this session is (the harness may have moved it on to a new transcript).
    pub fn released(&self, session_id: &str, cwd: &str) -> Option<Arc<Worker>> {
        let now = transcript(session_id, cwd);
        self.all().into_iter().find(|w| {
            let r = w.rec();
            r.state == "released"
                && (r.session_id == session_id || now.is_some() && transcript(&r.session_id, &r.cwd) == now)
        })
    }

    /// Workers that were running when seimei stopped lost their turn: each is resumed with a note to check its state first (one never started gets its task again).
    /// An asking one had ended its turn already: it keeps waiting, and the answer resumes its session.
    /// Returns the names resumed.
    pub fn startup(self: &Arc<Self>) -> Vec<String> {
        let at = now();
        // A thread cut off mid-answer is not resumed: the user asks again when they want.
        for w in self.threads() {
            if ACTIVE.contains(&w.state().as_str()) || w.state() == "starting" {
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
            let recent: Vec<f64> = w.rec().resumes.into_iter().filter(|t| at - t < RESUME_WINDOW).collect();
            if recent.len() >= RESUME_CAP {
                self.plugins.forget(&w.name(), Some(&w.id));
                w.set("interrupted", |r| r.summary = "Interrupted by a restart".into());
                self.report(&w, "interrupted", "");
                continue;
            }
            let mut times = recent;
            times.push(at);
            w.edit(|r| r.resumes = times);
            resumed.push(w);
        }
        let names = resumed.iter().map(|w| w.name()).collect();
        if !resumed.is_empty() {
            tokio::spawn(self.clone().resume_all(resumed));
        }
        // Re-evaluate any persisted queued workers (lock waiters or DAG dependents) after restart.
        if self.all().iter().any(|w| w.state() == "queued") {
            tokio::spawn(self.clone().process_queues(None, None));
        }
        names
    }

    /// Resume them together, then say once which ones went on (a failed one reports as interrupted).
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
        let sent = if w.rec().started {
            // A deploy ends with this restart: whoever started it hears how it went.
            crate::deploys::settled(&self.state, Duration::from_secs(30)).await;
            let said = crate::deploys::note(&self.state);
            let text = if said.is_empty() { RESUME.to_string() } else { format!("{RESUME}. {said}") };
            w.send(&text, None, vec![]).await
        } else {
            let task = w.rec().task;
            let shown = format!("(its task again: {} restarted before it began)", self.brand());
            w.send(&task, Some(&shown), vec![]).await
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

/// Loads distinct historical records from append-only `workers-archive.jsonl`, skipping any id still in `hot_ids`.
fn load_archive_records(path: &Path, hot_ids: &HashSet<String>) -> Vec<Record> {
    use std::io::{BufRead, BufReader};
    let Ok(file) = std::fs::File::open(path) else { return Vec::new() };
    let mut by_id: HashMap<String, Record> = HashMap::new();
    for line in BufReader::new(file).lines().map_while(Result::ok) {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if let Ok(v) = serde_json::from_str::<Value>(trimmed)
            && let Ok(rec) = Record::parse(v)
            && !rec.id.is_empty()
            && !hot_ids.contains(&rec.id)
        {
            by_id.insert(rec.id.clone(), rec);
        }
    }
    by_id.into_values().collect()
}

/// The records in <kind>.json with their logs in <kind>/; a record that does not parse is left out, its file kept as <kind>.json.bad.
fn load_records(state: &Path, kind: &str, cold: impl Fn(&Record) -> bool) -> std::io::Result<Vec<(Record, EventLog)>> {
    let dir = state.join(kind);
    std::fs::create_dir_all(&dir)?;
    let path = state.join(format!("{kind}.json"));
    let recs = read_state(&path).and_then(|v| v.as_array().cloned()).unwrap_or_default();
    let mut out = vec![];
    for v in recs {
        let rec = match Record::parse(v) {
            Ok(rec) => rec,
            Err(e) => {
                // The next save leaves it out: keep the file as it was beside it.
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
        let mapped = if id == old_id { new_id } else { id.as_str() };
        if !next.iter().any(|x: &String| x == mapped) {
            next.push(mapped.to_string());
        }
    }
    if !next.iter().any(|x| x == new_id) {
        next.push(new_id.to_string());
    }
    *list = next;
}

fn rewire_peer_turns(turns: &mut BTreeMap<String, u32>, old_id: &str, new_id: &str) {
    if let Some(count) = turns.remove(old_id) {
        let entry = turns.entry(new_id.to_string()).or_insert(0);
        *entry = entry.saturating_add(count);
    }
}

/// Effective peer hop cap between two linked workers: minimum of explicit caps, defaulting to 6 and capped at 20.
pub fn peer_cap(a: &Record, b: &Record) -> u32 {
    match (a.max_peer_turns, b.max_peer_turns) {
        (Some(x), Some(y)) => x.min(y),
        (Some(x), None) | (None, Some(x)) => x,
        (None, None) => DEFAULT_MAX_PEER_TURNS,
    }
    .clamp(1, HARD_MAX_PEER_TURNS)
}

/// Normalizes a shared channel name (strips optional leading '#', lowercases, validates `[a-z0-9][a-z0-9_-]{0,47}`).
pub fn normalize_channel(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim().strip_prefix('#').unwrap_or(raw.trim()).trim();
    if trimmed.is_empty() || trimmed.len() > 48 {
        return Err("channel name must be 1-48 chars of a-z, 0-9, '-' or '_'.".into());
    }
    let lowered = trimmed.to_ascii_lowercase();
    let mut chars = lowered.chars();
    let valid_start = chars.next().is_some_and(|c| c.is_ascii_alphanumeric());
    let valid_rest = chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'));
    if !valid_start || !valid_rest {
        return Err(format!(
            "invalid channel name \"{trimmed}\" (use 1-48 ASCII chars: a-z, 0-9, '-' or '_', starting with letter/digit)."
        ));
    }
    Ok(lowered)
}

/// Normalizes and deduplicates a list of shared channel names, preserving order.
pub fn normalize_channels(raw: &[String]) -> Result<Vec<String>, String> {
    let mut out = vec![];
    for item in raw {
        let trimmed = item.trim();
        if trimmed.is_empty() {
            continue;
        }
        let ch = normalize_channel(trimmed)?;
        if !out.contains(&ch) {
            out.push(ch);
        }
    }
    Ok(out)
}

/// First shared channel name between two workers, if any.
fn shared_channel(a: &Record, b: &Record) -> Option<String> {
    a.channels.iter().find(|c| b.channels.contains(c)).cloned()
}

/// Effective message cap for a shared channel: minimum explicit cap among active members, defaulting to 20 and capped at 50.
pub fn channel_cap<'a>(members: impl IntoIterator<Item = &'a Record>, channel: &str) -> u32 {
    members
        .into_iter()
        .filter(|r| r.channels.iter().any(|c| c == channel))
        .filter_map(|r| r.max_channel_messages)
        .min()
        .unwrap_or(DEFAULT_MAX_CHANNEL_MESSAGES)
        .clamp(1, HARD_MAX_CHANNEL_MESSAGES)
}

/// A card opened (Some) or settled (None) among a worker's open ones: what its record shows now, when that changed. The newest open card is shown.
fn open_card(open: &mut BTreeMap<u64, String>, seq: u64, text: Option<String>) -> Option<Option<String>> {
    let before = open.last_key_value().map(|(_, t)| t.clone());
    match text {
        Some(t) => open.insert(seq, t),
        None => open.remove(&seq),
    };
    let now = open.last_key_value().map(|(_, t)| t.clone());
    (now != before).then_some(now)
}

/// Names a session as the harness's own rename does: a title line at the end of its transcript, which the next resume reads.
pub(crate) fn retitle(path: &std::path::Path, session_id: &str, title: &str) -> std::io::Result<()> {
    use std::io::{Read, Seek, SeekFrom, Write};
    let line = json!({"type": "custom-title", "customTitle": title, "sessionId": session_id});
    let mut f = std::fs::OpenOptions::new().read(true).append(true).open(path)?;
    // A transcript cut mid-line gets its own line ended first.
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
    }

    impl Drop for TestPool {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    #[test]
    fn a_released_session_is_retitled_in_its_transcript() {
        let dir = std::env::temp_dir().join(format!("seimei-retitle-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("s1.jsonl");
        std::fs::write(&path, "{\"type\":\"custom-title\",\"customTitle\":\"shikigami cleanup\"}\n{\"cut\":").unwrap();
        retitle(&path, "s1", "cleanup").unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        let last: Value = serde_json::from_str(text.lines().last().unwrap()).unwrap();
        assert_eq!(last, json!({"type": "custom-title", "customTitle": "cleanup", "sessionId": "s1"}));
        assert_eq!(text.lines().count(), 3, "the cut line stays apart");
        std::fs::remove_file(&path).unwrap();
        std::fs::remove_dir(&dir).unwrap();
    }

    #[test]
    fn side_registers_root_pid_on_spawned() {
        let dir = std::env::temp_dir().join(format!("seimei-acp-spawned-{}", crate::util::uuid4()));
        std::fs::create_dir_all(&dir).unwrap();
        let rec = json!([{
            "id": "w1", "name": "acp-worker", "state": "starting", "task": "hello",
            "cwd": dir.display().to_string(), "session_id": "s1", "started": false,
            "created": now(), "updated": now()
        }]);
        std::fs::write(dir.join("workers.json"), rec.to_string()).unwrap();
        let tp = TestPool::open_in(dir, "default", "xterm", None);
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
        // The older one settles: the newer one still waits.
        assert_eq!(open_card(&mut open, 1, None), None);
        assert_eq!(open_card(&mut open, 2, None), Some(None));
        // A card asked first but handled last does not hide the newer one.
        open_card(&mut open, 4, Some("d".into()));
        assert_eq!(open_card(&mut open, 3, Some("c".into())), None);
        assert_eq!(open_card(&mut open, 4, None), Some(Some("c".into())));
    }

    #[tokio::test]
    async fn startup_resumes_starting_workers() {
        let dir = std::env::temp_dir().join(format!("seimei-startup-starting-{}", uuid4()));
        std::fs::create_dir_all(&dir).unwrap();
        let rec = json!([{
            "id": "w1", "name": "booter", "state": "starting", "task": "hello",
            "cwd": dir.display().to_string(), "session_id": "s1", "started": false,
            "created": now(), "updated": now()
        }]);
        std::fs::write(dir.join("workers.json"), rec.to_string()).unwrap();
        let tp = TestPool::open_in(dir, "default", "xterm", None);
        assert_eq!(tp.pool.startup(), vec!["booter".to_string()]);
    }

    #[tokio::test]
    async fn quiet_worker_persists_and_suppresses_wakeups() {
        let dir = std::env::temp_dir().join(format!("seimei-quiet-worker-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let recs = json!([
            {
                "id": "w1",
                "name": "hushed",
                "state": "running",
                "task": "work quietly",
                "cwd": dir.display().to_string(),
                "model": "sonnet",
                "session_id": "s1",
                "started": true,
                "quiet": true,
                "created": now(),
                "updated": now()
            },
            {
                "id": "w2",
                "name": "legacy",
                "state": "done",
                "task": "old record without quiet field",
                "cwd": dir.display().to_string(),
                "model": "sonnet",
                "session_id": "s2",
                "started": true,
                "created": now(),
                "updated": now()
            }
        ]);
        std::fs::write(dir.join("workers.json"), recs.to_string()).unwrap();
        let make_pool = || {
            let events = Arc::new(EventLog::open(&dir.join("events.jsonl")).unwrap());
            let board = Arc::new(Mutex::new(Board::open(&dir.join("tasks.json"), None)));
            let usage = Arc::new(Usage::new(&dir, None));
            let approvals = Arc::new(Approvals::new(events.clone()));
            let audit = Arc::new(Audit::new(&dir));
            let plugins = Arc::new(Plugins::load(&toml::Table::new(), &dir, &[]));
            let parts =
                Parts { events: events.clone(), board, usage, approvals, audit, terminal: "xterm".into(), plugins };
            (Pool::new(&dir, "default", "test", parts).unwrap(), events)
        };
        let (pool, events) = make_pool();
        let w = pool.get("w1").unwrap();
        let legacy = pool.get("w2").unwrap();
        assert!(w.rec().quiet);
        assert!(!legacy.rec().quiet);
        assert_eq!(pool.info(&w.rec())["quiet"], true);
        assert_eq!(pool.info(&legacy.rec())["quiet"], false);

        // Quiet worker events record UI cards and passive notes, never urgent wakeups.
        for (ev, msg) in [("done", "finished work"), ("failed", "hit error"), ("asking", "which option?")] {
            pool.batch.lock().unwrap().clear();
            pool.report(&w, ev, msg);
            let outs = flushed(&pool.batch.lock().unwrap());
            assert!(!outs.is_empty(), "expected passive note for {ev}");
            assert!(outs.iter().all(|o| matches!(o, Out::Note(_, _))), "unexpected wake for {ev}: {outs:?}");
        }
        let logged: Vec<String> = events
            .after(0)
            .into_iter()
            .filter(|e| e["type"] == "worker" && e["worker"] == "w1")
            .map(|e| e["event"].as_str().unwrap_or("").to_string())
            .collect();
        assert_eq!(logged, vec!["done", "failed", "asking"]);

        // Toggling quiet off on a running worker restores wakeups even when effort and model are omitted.
        let changed = w.tune(None, None, Some(false), None, None, "seimei").await.unwrap();
        assert_eq!(changed, vec!["wakeups unmuted".to_string()]);
        assert!(!w.rec().quiet);
        assert_eq!(pool.info(&w.rec())["quiet"], false);
        pool.batch.lock().unwrap().clear();
        pool.report(&w, "done", "now loud");
        let outs = flushed(&pool.batch.lock().unwrap());
        assert!(outs.iter().any(|o| matches!(o, Out::Wake(_))), "expected wake after unmute: {outs:?}");

        // Toggling quiet on a finished worker works and survives a pool reload.
        w.set("done", |_| {});
        let changed = w.tune(None, None, Some(true), None, None, "the user").await.unwrap();
        assert_eq!(changed, vec!["wakeups muted".to_string()]);
        assert!(w.rec().quiet);
        pool.flush_saves();
        let (reloaded, _) = make_pool();
        assert!(reloaded.get("w1").unwrap().rec().quiet);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn worker_token_survives_close_and_forgets_on_archive_or_release() {
        let dir = std::env::temp_dir().join(format!("seimei-worker-token-{}", crate::util::uuid4()));
        std::fs::create_dir_all(&dir).unwrap();
        let rec = json!([{
            "id": "w1", "name": "stable", "state": "done", "task": "hello",
            "cwd": dir.display().to_string(), "session_id": "s1", "started": true,
            "created": now(), "updated": now()
        }]);
        std::fs::write(dir.join("workers.json"), rec.to_string()).unwrap();
        let tp = TestPool::open_in(dir, "default", "/bin/true", Some("http://127.0.0.1:8417"));
        let (pool, plugins, approvals) = (&tp.pool, &tp.plugins, &tp.approvals);
        let w = pool.get("w1").unwrap();

        let token_of = || {
            plugins.own_server(&w.name(), Some(&w.id))["headers"]["Authorization"]
                .as_str()
                .unwrap()
                .strip_prefix("Bearer ")
                .unwrap()
                .to_string()
        };
        let tok1 = token_of();
        let pid = std::process::id();
        plugins.root(&w.name(), Some(&w.id), Some(pid));
        assert!(plugins.root_holds(&w.name(), Some(&w.id), pid));

        // Idle disconnect clears the process root but keeps the token stable for resume.
        let mut sess = Session::new(w.clone());
        sess.close().await;
        assert!(!plugins.root_holds(&w.name(), Some(&w.id), pid));
        assert_eq!(token_of(), tok1);
        let ping = plugins
            .handle_http_mcp("shikigami", &tok1, json!({"jsonrpc":"2.0","id":1,"method":"ping"}), approvals)
            .await;
        assert!(ping.is_ok(), "{ping:?}");

        // Archiving revokes the token.
        pool.set_archived(&w, true).unwrap();
        let err = plugins
            .handle_http_mcp("shikigami", &tok1, json!({"jsonrpc":"2.0","id":2,"method":"ping"}), approvals)
            .await;
        assert_eq!(err, Err(crate::plugins::McpError::Unauthorized));

        // Releasing revokes a freshly issued token too.
        let tok2 = token_of();
        assert_ne!(tok2, tok1);
        w.release().await.unwrap();
        let err = plugins
            .handle_http_mcp("shikigami", &tok2, json!({"jsonrpc":"2.0","id":3,"method":"ping"}), approvals)
            .await;
        assert_eq!(err, Err(crate::plugins::McpError::Unauthorized));
    }

    #[tokio::test]
    async fn bundled_watch_suppresses_intermediate_end_wakeups_not_questions() {
        let dir = std::env::temp_dir().join(format!("seimei-bundled-suppress-{}", crate::util::uuid4()));
        std::fs::create_dir_all(&dir).unwrap();
        let recs = json!([
            {
                "id": "w1", "name": "alpha", "state": "running", "task": "first",
                "cwd": dir.display().to_string(), "model": "sonnet", "session_id": "s1",
                "started": true, "created": now(), "updated": now()
            },
            {
                "id": "w2", "name": "beta", "state": "running", "task": "second",
                "cwd": dir.display().to_string(), "model": "sonnet", "session_id": "s2",
                "started": true, "created": now(), "updated": now()
            }
        ]);
        std::fs::write(dir.join("workers.json"), recs.to_string()).unwrap();
        let tp = TestPool::open_in(dir, "default", "xterm", None);
        let (dir, pool, events) = (&tp.dir, &tp.pool, tp.events.clone());
        let push = crate::push::Push::new(
            events,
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
                shikigami: vec![("w1".into(), "alpha".into(), "running".into()), ("w2".into(), "beta".into(), "running".into())],
                bundle: true,
                ..Default::default()
            })
            .unwrap();
        let _ = pool.watches.set(watches);

        let w1 = pool.get("w1").unwrap();
        for (ev, msg) in [("done", "alpha done"), ("failed", "alpha failed")] {
            pool.batch.lock().unwrap().clear();
            pool.report(&w1, ev, msg);
            let outs = flushed(&pool.batch.lock().unwrap());
            assert!(outs.iter().all(|o| matches!(o, Out::Note(_, _))), "expected note for {ev}: {outs:?}");
        }
        // Questions still wake immediately even under a bundled watch.
        pool.batch.lock().unwrap().clear();
        pool.report(&w1, "asking", "Need input?");
        let outs = flushed(&pool.batch.lock().unwrap());
        assert!(outs.iter().any(|o| matches!(o, Out::Wake(_))), "expected wake for asking: {outs:?}");

        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn warm_pool_lru_keeps_newest_three_and_evicts_oldest() {
        let mut pool = WarmPool::default();
        assert!(pool.touch("w1", WARM_IDLE_CAP).is_empty());
        assert!(pool.touch("w2", WARM_IDLE_CAP).is_empty());
        assert!(pool.touch("w3", WARM_IDLE_CAP).is_empty());
        // Touching w1 again promotes it to most-recently-finished so w2 becomes oldest.
        assert!(pool.touch("w1", WARM_IDLE_CAP).is_empty());
        assert_eq!(pool.touch("w4", WARM_IDLE_CAP), vec!["w2"]);
        // Removing an active worker frees a slot so the next finish evicts nobody.
        pool.remove("w3");
        assert!(pool.touch("w5", WARM_IDLE_CAP).is_empty());
        assert_eq!(pool.touch("w6", WARM_IDLE_CAP), vec!["w1"]);
    }

    #[test]
    fn agy_worker_cap_respects_lower_explicit_caps_and_defaults_to_280k() {
        assert_eq!(agy_worker_cap("200k"), 200_000);
        assert_eq!(agy_worker_cap("256k"), 256_000);
        assert_eq!(agy_worker_cap("400k"), 280_000);
        assert_eq!(agy_worker_cap("1m"), 280_000);
        assert_eq!(agy_worker_cap(""), 280_000);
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
        assert!(got.starts_with("finished: summary line\nsecond line\n"), "{got}");
        assert!(got.contains("\nedited files: crates/core/src/cost.rs, crates/core/src/recall.rs"), "{got}");
        let report_part = got.split("\nedited files:").next().unwrap().strip_prefix("finished: ").unwrap();
        assert_eq!(report_part.chars().count(), END_WAKEUP_CHARS);

        // Long reports write <state>/workers/<id>.report.md and include its exact path in the finish notice.
        let rp = write_long_report(&dir, "w1", &body).expect("report file written");
        assert_eq!(rp, dir.join("w1.report.md"));
        assert_eq!(std::fs::read_to_string(&rp).unwrap(), body);
        let with_path = format_end_wakeup("finished", &body, &log, Some(&rp));
        assert!(with_path.ends_with(&format!("\nfull report: {}", rp.display())), "{with_path}");

        // A subsequent short finish writes no report file and removes the stale one.
        assert_eq!(write_long_report(&dir, "w1", "short ok"), None);
        assert!(!rp.exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn polling_detector_steers_once_on_two_consecutive_poll_batches() {
        let mut p = PollingDetector::default();
        // A single batch with parallel manage_task + schedule does not steer.
        p.on_tool("manage_task");
        p.on_tool("schedule");
        assert_eq!(p.on_result(), None);
        assert_eq!(p.on_result(), None);
        // Second consecutive poll-only batch steers once.
        p.on_tool("manage_task");
        assert_eq!(p.on_result(), Some(POLL_STEER));
        // Third consecutive poll-only batch stays quiet until a non-poll tool runs.
        p.on_tool("schedule");
        assert_eq!(p.on_result(), None);
        // A non-poll tool resets the detector.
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
        // If context stayed high after compaction (285k), do not re-compact until +30k growth (315k).
        assert!(!should_worker_cap_compact(314_999, 280_000, false, Some(285_000)));
        assert!(should_worker_cap_compact(315_000, 280_000, false, Some(285_000)));
        // If context dropped to 80k after compaction, hitting 280k again passes >= 80k + 30k.
        assert!(should_worker_cap_compact(280_000, 280_000, false, Some(80_000)));
    }

    #[test]
    fn rotated_name_increments_suffix_and_stays_bounded() {
        assert_eq!(rotated_name("worker"), "worker-r2");
        assert_eq!(rotated_name("worker-r2"), "worker-r3");
        assert_eq!(rotated_name("worker-r9"), "worker-r10");
        let long = rotated_name("aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa");
        assert!(long.ends_with("-r2") && long.len() <= 32, "{long}");
    }

    #[test]
    fn worker_spec_exports_seimei_worker_for_workers_only_and_gate_prompt_includes_contract() {
        let dir = std::env::temp_dir().join(format!("seimei-worker-env-{}", uuid4()));
        std::fs::create_dir_all(&dir).unwrap();
        let recs = json!([
            {
                "id": "w1", "name": "agy-gate", "state": "done", "task": "audit",
                "cwd": dir.display().to_string(), "model": "gemini-4-neon-high",
                "harness": "acp:agy", "role": "gate", "session_id": "s1",
                "created": now(), "updated": now()
            },
            {
                "id": "w2", "name": "def-worker", "state": "done", "task": "build",
                "cwd": dir.display().to_string(), "model": "sonnet", "session_id": "s2",
                "created": now(), "updated": now()
            }
        ]);
        let threads = json!([{
            "id": "t1", "name": "side-thread", "state": "idle", "task": "tangent",
            "cwd": dir.display().to_string(), "model": "gemini-4-neon-medium",
            "harness": "acp:agy", "session_id": "s3", "thread": {"parent": "seimei"},
            "created": now(), "updated": now()
        }]);
        std::fs::write(dir.join("workers.json"), recs.to_string()).unwrap();
        std::fs::write(dir.join("threads.json"), threads.to_string()).unwrap();
        let tp = TestPool::open_in(dir, "default", "xterm", None);
        let pool = &tp.pool;
        let _ = pool.agents.set(BTreeMap::from([(
            "agy".into(),
            Agent { command: "/usr/local/bin/agy".into(), protocol: "acp".into(), ..Agent::default() },
        )]));

        let w1 = pool.get("w1").unwrap();
        let s1 = w1.spec().unwrap();
        assert!(s1.env.iter().any(|(k, v)| k == "SEIMEI_WORKER" && v == "1"), "{:?}", s1.env);
        let prompt = w1.prompt();
        assert!(prompt.contains("preconditions, invariants, and out-of-distribution bounds"), "{prompt}");
        assert!(prompt.contains("adversarial mutant or null-sanity checks"), "{prompt}");

        let w2 = pool.get("w2").unwrap();
        let s2 = w2.spec().unwrap();
        assert!(s2.env.iter().any(|(k, v)| k == "SEIMEI_WORKER" && v == "1"), "{:?}", s2.env);

        let t1 = pool.thread("t1").unwrap();
        let st1 = t1.spec().unwrap();
        assert!(!st1.env.iter().any(|(k, _)| k == "SEIMEI_WORKER"), "{:?}", st1.env);
    }

    #[tokio::test]
    async fn rotate_rejects_threads_active_workers_and_max_running_and_evicts_on_archive() {
        let dir = std::env::temp_dir().join(format!("seimei-rotate-guards-{}", uuid4()));
        std::fs::create_dir_all(&dir).unwrap();
        let recs = json!([
            {
                "id": "w1", "name": "busy", "state": "running", "task": "work",
                "cwd": dir.display().to_string(), "model": "sonnet", "context_cap": "256k",
                "session_id": "s1", "created": now(), "updated": now()
            },
            {
                "id": "w2", "name": "done-one", "state": "done", "task": "work",
                "cwd": dir.display().to_string(), "model": "sonnet", "context_cap": "256k",
                "session_id": "s2", "created": now(), "updated": now()
            }
        ]);
        let threads = json!([{
            "id": "t1", "name": "side", "state": "idle", "task": "q",
            "cwd": dir.display().to_string(), "model": "sonnet", "session_id": "s3",
            "thread": {"parent": "seimei"}, "created": now(), "updated": now()
        }]);
        std::fs::write(dir.join("workers.json"), recs.to_string()).unwrap();
        std::fs::write(dir.join("threads.json"), threads.to_string()).unwrap();
        let tp = TestPool::open_in(dir, "default", "xterm", None);
        let pool = &tp.pool;

        let t1 = pool.thread("t1").unwrap();
        let err = pool.rotate(&t1, "next".into(), None, 5, false).await.err().unwrap();
        assert!(err.contains("side threads"), "{err}");

        let w1 = pool.get("w1").unwrap();
        let err = pool.rotate(&w1, "next".into(), None, 5, false).await.err().unwrap();
        assert!(err.contains("stop it first"), "{err}");

        // MAX_RUNNING guard: 1 running worker with max_running=1 requires confirmed=true.
        let w2 = pool.get("w2").unwrap();
        let err = pool.rotate(&w2, "next".into(), None, 1, false).await.err().unwrap();
        assert!(err.contains("already running"), "{err}");

        // Archiving removes the worker from WarmPool immediately.
        pool.warm_register("w2");
        assert!(pool.warm_idle.lock().unwrap().order.iter().any(|x| x == "w2"));
        pool.set_archived(&w2, true).unwrap();
        assert!(!pool.warm_idle.lock().unwrap().order.iter().any(|x| x == "w2"));
    }

    #[tokio::test]
    async fn peer_allowlist_circuit_breaker_and_handoff_suppression() {
        let dir = std::env::temp_dir().join(format!("seimei-peer-unit-{}", uuid4()));
        std::fs::create_dir_all(&dir).unwrap();
        let recs = json!([
            {
                "id": "wa",
                "name": "builder",
                "state": "done",
                "task": "build it",
                "cwd": dir.display().to_string(),
                "model": "sonnet",
                "context_cap": "256k",
                "session_id": "sa",
                "started": true,
                "can_message": ["wb"],
                "max_peer_turns": 2,
                "quiet": true,
                "created": now(),
                "updated": now()
            },
            {
                "id": "wb",
                "name": "gate",
                "state": "done",
                "task": "check it",
                "cwd": dir.display().to_string(),
                "model": "sonnet",
                "context_cap": "256k",
                "session_id": "sb",
                "started": true,
                "can_message": ["wa"],
                "created": now(),
                "updated": now()
            },
            {
                "id": "wc",
                "name": "outsider",
                "state": "done",
                "task": "unrelated",
                "cwd": dir.display().to_string(),
                "model": "sonnet",
                "context_cap": "256k",
                "session_id": "sc",
                "started": true,
                "created": now(),
                "updated": now()
            }
        ]);
        std::fs::write(dir.join("workers.json"), recs.to_string()).unwrap();
        let tp = TestPool::open_in(dir, "default", "xterm", Some("http://127.0.0.1:8417"));
        let (dir, pool, events, plugins, approvals) = (&tp.dir, &tp.pool, &tp.events, &tp.plugins, &tp.approvals);
        let wa = pool.get("wa").unwrap();
        let wb = pool.get("wb").unwrap();
        let wc = pool.get("wc").unwrap();

        // Effective cap: min of explicit caps, default 6, hard ceiling 20.
        assert_eq!(peer_cap(&wa.rec(), &wb.rec()), 2);
        assert_eq!(peer_cap(&wc.rec(), &wc.rec()), DEFAULT_MAX_PEER_TURNS);
        let mut high = wc.rec();
        high.max_peer_turns = Some(99);
        assert_eq!(peer_cap(&high, &high), HARD_MAX_PEER_TURNS);

        // Record serialization omits default empty peer fields.
        let wc_json = serde_json::to_value(wc.rec()).unwrap();
        assert!(wc_json.get("can_message").is_none());
        assert!(wc_json.get("max_peer_turns").is_none());
        assert!(wc_json.get("peer_turns").is_none());

        // HTTP MCP tools/list exposes message_peer only when can_message is non-empty.
        let tok_a = plugins.own_server("builder", Some("wa"))["headers"]["Authorization"]
            .as_str()
            .unwrap()
            .strip_prefix("Bearer ")
            .unwrap()
            .to_string();
        let tok_c = plugins.own_server("outsider", Some("wc"))["headers"]["Authorization"]
            .as_str()
            .unwrap()
            .strip_prefix("Bearer ")
            .unwrap()
            .to_string();
        let list_a = plugins
            .handle_http_mcp("shikigami", &tok_a, json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list"}), approvals)
            .await
            .unwrap()
            .unwrap();
        let list_c = plugins
            .handle_http_mcp("shikigami", &tok_c, json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list"}), approvals)
            .await
            .unwrap()
            .unwrap();
        let names = |v: &Value| -> Vec<String> {
            v["result"]["tools"]
                .as_array()
                .unwrap()
                .iter()
                .filter_map(|t| t["name"].as_str().map(String::from))
                .collect()
        };
        assert!(names(&list_a).iter().any(|n| n == "message_peer"));
        assert!(!names(&list_c).iter().any(|n| n == "message_peer"));

        // Prompt includes linked peer note only when linked.
        assert!(wa.prompt().contains("Linked peers (mcp__shikigami__message_peer): gate (wb, max 2 hops)"));
        assert!(!wc.prompt().contains("message_peer"));

        // Allowlist, self, and empty-list checks.
        let denied = wa.call_async("message_peer", &json!({"worker": "outsider", "text": "hi"})).await;
        assert_eq!(denied["isError"], true);
        assert!(denied["content"][0]["text"].as_str().unwrap().contains("not in can_message"), "{denied}");
        let self_err = wa.call_async("message_peer", &json!({"worker": "wa", "text": "hi"})).await;
        assert_eq!(self_err["isError"], true);
        assert!(self_err["content"][0]["text"].as_str().unwrap().contains("yourself"), "{self_err}");
        let empty_err = wc.call_async("message_peer", &json!({"worker": "builder", "text": "hi"})).await;
        assert_eq!(empty_err["isError"], true);
        assert!(empty_err["content"][0]["text"].as_str().unwrap().contains("no linked peers"), "{empty_err}");

        // Asymmetric link rejected even if sender lists target.
        wb.edit(|r| r.can_message.clear());
        let asym = wa.call_async("message_peer", &json!({"worker": "wb", "text": "hi"})).await;
        assert_eq!(asym["isError"], true);
        assert!(asym["content"][0]["text"].as_str().unwrap().contains("not symmetric"), "{asym}");
        wb.edit(|r| r.can_message.push("wa".into()));

        // Circuit breaker rejects at max_peer_turns per pair and wakes dispatcher urgently even for quiet workers.
        wa.edit(|r| {
            r.peer_turns.insert("wb".into(), 1);
        });
        wb.edit(|r| {
            r.peer_turns.insert("wa".into(), 1);
        });
        pool.batch.lock().unwrap().clear();
        let tripped = wa.call_async("message_peer", &json!({"worker": "gate", "text": "round 3"})).await;
        assert_eq!(tripped["isError"], true);
        assert!(tripped["content"][0]["text"].as_str().unwrap().contains("limit reached (2/2"), "{tripped}");
        assert!(!wa.is_handed_off());
        let outs = flushed(&pool.batch.lock().unwrap());
        assert!(
            outs.iter().any(|o| matches!(o, Out::Wake(t) if t.contains("max_peer_turns"))),
            "expected urgent escalation wake: {outs:?}"
        );

        // Per-pair isolation: exhausting wa<->wb must not exhaust wa<->wc.
        wc.edit(|r| r.can_message.push("wa".into()));
        wa.edit(|r| r.can_message.push("wc".into()));
        let wa_to_c_used = wa.rec().peer_turns.get("wc").copied().unwrap_or(0)
            + wc.rec().peer_turns.get("wa").copied().unwrap_or(0);
        assert_eq!(wa_to_c_used, 0);
        // Rewire helpers keep can_message and peer_turns maps consistent without duplicates.
        wa.edit(|r| {
            rewire_peer_list(&mut r.can_message, "wb", "wb2");
            rewire_peer_turns(&mut r.peer_turns, "wb", "wb2");
        });
        assert!(wa.rec().can_message.contains(&"wb2".to_string()));
        assert!(!wa.rec().can_message.contains(&"wb".to_string()));
        assert_eq!(wa.rec().peer_turns.get("wb2").copied(), Some(1));
        assert_eq!(wa.rec().peer_turns.get("wb").copied(), None);
        wa.edit(|r| {
            rewire_peer_list(&mut r.can_message, "wb2", "wb");
            rewire_peer_turns(&mut r.peer_turns, "wb2", "wb");
        });
        wc.edit(|r| r.can_message.retain(|id| id != "wa"));
        wa.edit(|r| r.can_message.retain(|id| id != "wc"));

        // Archived peer is rejected by find_peer, summon_inner(can_message), and rotate.
        pool.set_archived(&wb, true).unwrap();
        let arch_peer = wa.call_async("message_peer", &json!({"worker": "wb", "text": "ping"})).await;
        assert_eq!(arch_peer["isError"], true);
        assert!(arch_peer["content"][0]["text"].as_str().unwrap().contains("archived"), "{arch_peer}");
        let arch_rot = pool.rotate(&wb, "next".into(), None, 5, false).await.err().unwrap();
        assert!(arch_rot.contains("archived"), "{arch_rot}");
        let arch_summon = pool
            .summon(Summon {
                name: "linker".into(),
                task: "hi".into(),
                cwd: dir.display().to_string(),
                model: "sonnet".into(),
                effort: Some("low".into()),
                context: "256k".into(),
                ephemeral: true,
                can_message: vec!["wb".into()],
                ..Default::default()
            })
            .await
            .err()
            .unwrap();
        assert!(arch_summon.contains("archived"), "{arch_summon}");
        pool.set_archived(&wb, false).unwrap();

        // Peer handoff suppresses dispatcher wakeup and full done card; normal done still wakes.
        pool.batch.lock().unwrap().clear();
        let ev_before = events.after(0).len();
        pool.report_peer_handoff(&wb, "handed off to builder");
        let outs = flushed(&pool.batch.lock().unwrap());
        assert!(outs.iter().all(|o| matches!(o, Out::Note(_, _))), "unexpected wake on handoff: {outs:?}");
        assert!(
            events.after(0)[ev_before..].iter().all(|e| !(e["type"] == "worker" && e["event"] == "done")),
            "handoff must not emit a full worker/done card"
        );
        pool.batch.lock().unwrap().clear();
        pool.report(&wb, "done", "all done");
        let outs = flushed(&pool.batch.lock().unwrap());
        assert!(outs.iter().any(|o| matches!(o, Out::Wake(t) if t.contains("finished: all done"))), "{outs:?}");

        // Silent peer handoff bypasses TRIVIAL_GRACE and clears handoff_gen only on finalization.
        wa.set("running", |_| {});
        let g = wa.send_gen.load(Ordering::SeqCst);
        wa.mark_handed_off(g);
        let mut sess = Session::new(wa.clone());
        sess.turn = true;
        sess.turn_text = false;
        pool.batch.lock().unwrap().clear();
        sess.finish(TurnEnd { result: Some("".into()), error: None, continuing: false, dropped: 0 }).await;
        assert_eq!(wa.state(), "done");
        assert!(sess.grace.is_none(), "silent handoff must bypass TRIVIAL_GRACE");
        assert!(!wa.is_handed_off());
        let outs = flushed(&pool.batch.lock().unwrap());
        assert!(outs.iter().all(|o| matches!(o, Out::Note(_, _))), "silent handoff must stay quiet: {outs:?}");

        // A stale in-flight message_peer completing after a newer send_gen cannot suppress the new turn's final report.
        wa.set("running", |_| {});
        let old_gen = wa.send_gen.load(Ordering::SeqCst);
        wa.send_gen.fetch_add(1, Ordering::SeqCst);
        wa.mark_handed_off(old_gen);
        assert!(!wa.is_handed_off(), "stale handoff_gen must not suppress a newer turn");

        // end.continuing clears stale handoff_gen so a following turn reports normally.
        wa.set("running", |_| {});
        let g = wa.send_gen.load(Ordering::SeqCst);
        wa.mark_handed_off(g);
        sess.finish(TurnEnd { result: None, error: None, continuing: true, dropped: 0 }).await;
        assert!(!wa.is_handed_off());

        // Tasks/shells early return preserves handoff_gen until the turn finalizes.
        wa.set("running", |_| {});
        let g = wa.send_gen.load(Ordering::SeqCst);
        wa.mark_handed_off(g);
        sess.tasks.insert("t1".into(), "bg".into());
        sess.finish(TurnEnd { result: Some("".into()), error: None, continuing: false, dropped: 0 }).await;
        assert!(wa.is_handed_off(), "subagent wait must preserve handoff_gen");
        sess.tasks.clear();
        sess.finish(TurnEnd { result: Some("done".into()), error: None, continuing: false, dropped: 0 }).await;
        assert!(!wa.is_handed_off());

        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn channel_normalization_and_cap_rules() {
        assert_eq!(normalize_channel(" #Swarm-Alpha_1 ").unwrap(), "swarm-alpha_1");
        assert_eq!(normalize_channel("team_b").unwrap(), "team_b");
        assert!(normalize_channel("").is_err());
        assert!(normalize_channel("#").is_err());
        assert!(normalize_channel("-bad").is_err());
        assert!(normalize_channel("bad space").is_err());
        assert!(normalize_channel(&"a".repeat(49)).is_err());

        let deduped = normalize_channels(&["#Team-A".into(), "team-a".into(), "  ".into(), "Team-B".into()]).unwrap();
        assert_eq!(deduped, vec!["team-a".to_string(), "team-b".to_string()]);

        let a = Record { channels: vec!["team-a".into()], max_channel_messages: Some(12), ..Record::default() };
        let b = Record { channels: vec!["team-a".into()], max_channel_messages: Some(8), ..Record::default() };
        let c = Record { channels: vec!["other".into()], max_channel_messages: Some(2), ..Record::default() };
        assert_eq!(channel_cap([&a, &b, &c], "team-a"), 8);
        assert_eq!(channel_cap([&c], "team-a"), DEFAULT_MAX_CHANNEL_MESSAGES);
        let high = Record { channels: vec!["team-a".into()], max_channel_messages: Some(999), ..Record::default() };
        assert_eq!(channel_cap([&high], "team-a"), HARD_MAX_CHANNEL_MESSAGES);
    }

    #[tokio::test]
    async fn group_channels_tune_antistorm_dedupe_cooldown_and_escalation() {
        let dir = std::env::temp_dir().join(format!("seimei-channel-unit-{}", uuid4()));
        std::fs::create_dir_all(&dir).unwrap();
        let recs = json!([
            {
                "id": "wa",
                "name": "builder",
                "state": "done",
                "task": "build it",
                "cwd": dir.display().to_string(),
                "model": "sonnet",
                "context_cap": "256k",
                "session_id": "sa",
                "started": true,
                "channels": ["swarm-a"],
                "max_channel_messages": 3,
                "quiet": true,
                "created": now(),
                "updated": now()
            },
            {
                "id": "wb",
                "name": "gate",
                "state": "done",
                "task": "check it",
                "cwd": dir.display().to_string(),
                "model": "sonnet",
                "context_cap": "256k",
                "session_id": "sb",
                "started": true,
                "channels": ["swarm-a"],
                "created": now(),
                "updated": now()
            },
            {
                "id": "wc",
                "name": "scout",
                "state": "done",
                "task": "scout it",
                "cwd": dir.display().to_string(),
                "model": "sonnet",
                "context_cap": "256k",
                "session_id": "sc",
                "started": true,
                "quiet": true,
                "created": now(),
                "updated": now()
            }
        ]);
        std::fs::write(dir.join("workers.json"), recs.to_string()).unwrap();
        let tp = TestPool::open_in(dir, "default", "xterm", Some("http://127.0.0.1:8417"));
        let (_dir, pool, _events, plugins, approvals) = (&tp.dir, &tp.pool, &tp.events, &tp.plugins, &tp.approvals);
        let wa = pool.get("wa").unwrap();
        let wb = pool.get("wb").unwrap();
        let wc = pool.get("wc").unwrap();

        // Empty channel fields are omitted from serialized records.
        let wc_json = serde_json::to_value(wc.rec()).unwrap();
        assert!(wc_json.get("channels").is_none());
        assert!(wc_json.get("max_channel_messages").is_none());
        assert!(wc_json.get("channel_turns").is_none());

        // HTTP MCP tools/list exposes both message_peer and broadcast_channel for channel members, neither for outsider.
        let tools_for = |name: &str, id: &str| {
            let plugins = plugins.clone();
            let approvals = approvals.clone();
            let name = name.to_string();
            let id = id.to_string();
            async move {
                let tok = plugins.own_server(&name, Some(&id))["headers"]["Authorization"]
                    .as_str()
                    .unwrap()
                    .strip_prefix("Bearer ")
                    .unwrap()
                    .to_string();
                let list = plugins
                    .handle_http_mcp("shikigami", &tok, json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list"}), &approvals)
                    .await
                    .unwrap()
                    .unwrap();
                list["result"]["tools"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .filter_map(|t| t["name"].as_str().map(String::from))
                    .collect::<Vec<_>>()
            }
        };
        let names_a = tools_for("builder", "wa").await;
        let names_c = tools_for("scout", "wc").await;
        assert!(names_a.iter().any(|n| n == "message_peer"), "{names_a:?}");
        assert!(names_a.iter().any(|n| n == "broadcast_channel"), "{names_a:?}");
        assert!(!names_c.iter().any(|n| n == "message_peer"), "{names_c:?}");
        assert!(!names_c.iter().any(|n| n == "broadcast_channel"), "{names_c:?}");

        // Prompt lists group channels and active members.
        assert!(wa.prompt().contains("Group channels (mcp__shikigami__broadcast_channel"));
        assert!(wa.prompt().contains("#swarm-a [members: gate (wb); max 3 msgs]"));
        assert!(!wc.prompt().contains("Group channels"));

        // Non-member cannot broadcast or message channel members directly.
        let not_mem = wc.call_async("broadcast_channel", &json!({"channel": "swarm-a", "text": "hi"})).await;
        assert_eq!(not_mem["isError"], true);
        assert!(not_mem["content"][0]["text"].as_str().unwrap().contains("not a member"), "{not_mem}");

        // rotate=true is rejected on #channel broadcasts via message_peer.
        let bad_rot = wa.call_async("message_peer", &json!({"worker": "#swarm-a", "text": "hi", "rotate": true})).await;
        assert_eq!(bad_rot["isError"], true);
        assert!(bad_rot["content"][0]["text"].as_str().unwrap().contains("rotate=true"), "{bad_rot}");

        // Joining via tune enables channel tools and allows direct find_peer without pairwise can_message.
        let changed = wc
            .tune(None, None, None, Some(vec!["#Swarm-A".into()]), None, "seimei")
            .await
            .unwrap();
        assert!(changed.iter().any(|c| c == "channels #swarm-a"), "{changed:?}");
        assert_eq!(wc.rec().channels, vec!["swarm-a".to_string()]);
        assert!(wc.tools_stale.load(Ordering::SeqCst));
        let names_c2 = tools_for("scout", "wc").await;
        assert!(names_c2.iter().any(|n| n == "message_peer"), "{names_c2:?}");
        assert!(names_c2.iter().any(|n| n == "broadcast_channel"), "{names_c2:?}");
        let (peer, via) = wa.find_peer("scout").unwrap();
        assert_eq!(peer.id, "wc");
        assert_eq!(via.as_deref(), Some("swarm-a"));

        // Anti-storm dedupe and per-sender cooldown reject without consuming budget or waking dispatcher.
        {
            let mut st = pool.peer_lock.lock().unwrap();
            st.channel_last.insert(("swarm-a".into(), "wa".into()), (now(), "sync now".into()));
        }
        pool.batch.lock().unwrap().clear();
        let dup = wa.call_async("broadcast_channel", &json!({"channel": "swarm-a", "text": "sync now"})).await;
        assert_eq!(dup["isError"], true);
        assert!(dup["content"][0]["text"].as_str().unwrap().contains("Duplicate broadcast"), "{dup}");
        let cool = wa.call_async("broadcast_channel", &json!({"channel": "swarm-a", "text": "another update"})).await;
        assert_eq!(cool["isError"], true);
        assert!(cool["content"][0]["text"].as_str().unwrap().contains("Cooldown active"), "{cool}");
        assert!(wa.rec().channel_turns.is_empty());
        assert!(flushed(&pool.batch.lock().unwrap()).is_empty());

        // Shared channel budget cap rejects at max_channel_messages and urgently wakes dispatcher even for quiet workers.
        wa.edit(|r| {
            r.channel_turns.insert("swarm-a".into(), 2);
        });
        wb.edit(|r| {
            r.channel_turns.insert("swarm-a".into(), 1);
        });
        pool.batch.lock().unwrap().clear();
        let capped = wc.call_async("broadcast_channel", &json!({"channel": "swarm-a", "text": "over budget"})).await;
        assert_eq!(capped["isError"], true);
        assert!(capped["content"][0]["text"].as_str().unwrap().contains("limit reached (3/3)"), "{capped}");
        assert!(!wc.is_handed_off());
        let outs = flushed(&pool.batch.lock().unwrap());
        assert!(
            outs.iter().any(|o| matches!(o, Out::Wake(t) if t.contains("max_channel_messages"))),
            "expected urgent escalation wake on channel cap: {outs:?}"
        );

        // Leaving all channels via tune removes broadcast_channel and message_peer from tools/list.
        let left = wc.tune(None, None, None, Some(vec![]), None, "seimei").await.unwrap();
        assert!(left.iter().any(|c| c == "channels cleared"), "{left:?}");
        assert!(wc.rec().channels.is_empty());
        let names_c3 = tools_for("scout", "wc").await;
        assert!(!names_c3.iter().any(|n| n == "broadcast_channel"), "{names_c3:?}");
        assert!(!names_c3.iter().any(|n| n == "message_peer"), "{names_c3:?}");
    }

    #[tokio::test]
    async fn summon_preserves_explicit_account_and_rotate_carries_it() {
        let tp = TestPool::open_in(
            std::env::temp_dir().join(format!("seimei-acct-summon-{}", uuid4())),
            "bypassPermissions",
            "xterm",
            None,
        );
        let (dir, pool) = (&tp.dir, &tp.pool);
        let args_log = dir.join("helper-args.log");
        let helper = dir.join("account-helper.sh");
        std::fs::write(
            &helper,
            format!(
                "#!/bin/sh\necho \"$*\" >> '{}'\necho 'stop-after-account' >&2\nexit 1\n",
                args_log.display()
            ),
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
                args: vec![],
                env: vec![],
                protocol: "acp".into(),
                model: Some("m1".into()),
                models: vec!["m1".into()],
                account_command: Some(helper.display().to_string()),
                ..Agent::default()
            },
        )]));

        // Link a real board task to verify task_id never drops or overrides explicit account.
        let task_id = pool
            .board
            .lock()
            .unwrap()
            .add(crate::tasks::NewTask {
                title: "#815 Account test",
                project: "test",
                owner: "seimei",
                state: "open",
                worker: None,
                numbered: true,
                tid: Some("#815"),
                note: None,
            })
            .unwrap()
            .id;
        let err = pool
            .summon(Summon {
                name: "acct-worker".into(),
                task: "test explicit account".into(),
                cwd: dir.display().to_string(),
                model: "m1".into(),
                context: "256k".into(),
                link: Some(task_id),
                harness: Some("acp:mock".into()),
                account: Some(" acct3 ".into()),
                ..Default::default()
            })
            .await
            .err()
            .unwrap();
        assert!(err.contains("stop-after-account"), "{err}");

        let w = pool.find("acct-worker").unwrap();
        assert_eq!(w.rec().account.as_deref(), Some("acct3"));
        assert_eq!(w.spec().unwrap().account.as_deref(), Some("acct3"));

        // Rotating carries the resolved account onto the replacement worker.
        let rot_err = pool.rotate(&w, "continue".into(), None, 5, false).await.err().unwrap();
        assert!(rot_err.contains("stop-after-account"), "{rot_err}");

        // Blank account normalizes to None and invokes the helper with --account auto.
        let blank_err = pool
            .summon(Summon {
                name: "acct-blank".into(),
                task: "test blank account".into(),
                cwd: dir.display().to_string(),
                model: "m1".into(),
                context: "256k".into(),
                harness: Some("acp:mock".into()),
                account: Some("  ".into()),
                ephemeral: true,
                ..Default::default()
            })
            .await
            .err()
            .unwrap();
        assert!(blank_err.contains("stop-after-account"), "{blank_err}");
        let blank = pool.find("acct-blank").unwrap();
        assert_eq!(blank.rec().account, None);
        assert_eq!(blank.spec().unwrap().account, None);

        let lines: Vec<String> = std::fs::read_to_string(&args_log).unwrap().lines().map(String::from).collect();
        assert_eq!(
            lines,
            vec![
                "env --account acct3 --json",
                "env --account acct3 --json",
                "env --account auto --json",
            ]
        );

        let _ = std::fs::remove_dir_all(dir);
    }

    #[tokio::test]
    async fn failed_summon_removes_newly_created_worktree_and_allows_retry() {
        let dir = std::env::temp_dir().join(format!("seimei-wt-fail-{}", uuid4()));
        let repo = dir.join("repo");
        std::fs::create_dir_all(&repo).unwrap();
        let git = |args: &[&str]| {
            let out = std::process::Command::new("git").arg("-C").arg(&repo).args(args).output().unwrap();
            assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
        };
        git(&["init", "-q", "-b", "main"]);
        git(&["config", "user.email", "test@example.com"]);
        git(&["config", "user.name", "Test"]);
        std::fs::write(repo.join("a.txt"), "hello\n").unwrap();
        git(&["add", "a.txt"]);
        git(&["commit", "-q", "-m", "init"]);

        let events = Arc::new(EventLog::open(&dir.join("events.jsonl")).unwrap());
        let board = Arc::new(Mutex::new(Board::open(&dir.join("tasks.json"), None)));
        let usage = Arc::new(Usage::new(&dir, None));
        let approvals = Arc::new(Approvals::new(events.clone()));
        let audit = Arc::new(Audit::new(&dir));
        let plugins = Arc::new(Plugins::load(&toml::Table::new(), &dir, &[]));
        let parts = Parts { events, board, usage, approvals, audit, terminal: String::new(), plugins };
        let pool = Pool::new(&dir, "default", "test", parts).unwrap();
        let mut agents = BTreeMap::new();
        agents.insert(
            "broken".into(),
            Agent {
                command: "/nonexistent/seimei-missing-agent-bin".into(),
                args: vec![],
                env: vec![],
                protocol: "acp".into(),
                model: None,
                models: vec![],
                account_command: None,
                ..Agent::default()
            },
        );
        let _ = pool.agents.set(agents);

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

        assert!(pool.summon(mk("w1")).await.is_err());
        let failed = pool.find("w1").expect("failed worker record");
        let wt = failed.rec().worktree.expect("worktree recorded");
        assert!(wt.removed, "failed summon must mark newly created worktree as removed");
        assert!(!Path::new(&wt.path).exists(), "worktree dir must be removed on disk: {}", wt.path);
        assert_eq!(failed.rec().cwd, repo.display().to_string());

        // Retrying the same branch must not fail with 'already used by worktree'.
        let err = pool.summon(mk("w2")).await.err().unwrap();
        assert!(!err.contains("already used by worktree"), "branch lock leaked: {err}");

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn summon_rejects_base_ref_without_worktree() {
        let base = std::env::temp_dir().join(format!("seimei-wt-baseref-{}", uuid4()));
        let (state, work) = (base.join("state"), base.join("work"));
        std::fs::create_dir_all(&state).unwrap();
        std::fs::create_dir_all(&work).unwrap();
        let events = Arc::new(EventLog::open(&state.join("events.jsonl")).unwrap());
        let approvals = Arc::new(Approvals::new(events.clone()));
        let plugins = Arc::new(Plugins::load(&toml::Table::new(), &state, &[]));
        let parts = Parts {
            events: events.clone(),
            board: Arc::new(Mutex::new(Board::open(&state.join("tasks.json"), Some(events.clone())))),
            usage: Arc::new(Usage::new(&state, Some(events.clone()))),
            approvals,
            audit: Arc::new(Audit::new(&state)),
            terminal: String::new(),
            plugins,
        };
        let pool = Pool::new(&state, "default", "test", parts).unwrap();
        let err = pool
            .summon(Summon {
                name: "nobase".into(),
                task: "test".into(),
                cwd: work.display().to_string(),
                model: "opus".into(),
                effort: Some("low".into()),
                context: "256k".into(),
                base_ref: Some("origin/main".into()),
                ephemeral: true,
                ..Default::default()
            })
            .await
            .err()
            .expect("base_ref without worktree must fail");
        assert!(err.contains("base_ref requires worktree"), "{err}");
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn project_worker_rules_auto_inject_from_cwd_repo_root_worktree_and_cap_4k() {
        let base = std::env::temp_dir().join(format!("seimei-worker-rules-{}", uuid4()));
        let repo = base.join("repo");
        let sub = repo.join("crates").join("sub");
        std::fs::create_dir_all(repo.join(".git")).unwrap();
        std::fs::create_dir_all(repo.join(".seimei")).unwrap();
        std::fs::create_dir_all(&sub).unwrap();

        // Repo-root .seimei/workers.md is discovered from nested subfolder.
        std::fs::write(repo.join(".seimei").join("workers.md"), "Use cargo test -p foo.\n").unwrap();
        let got = load_project_worker_rules(&sub, None, &[], None).unwrap();
        assert_eq!(got, "Use cargo test -p foo.");

        // Closer cwd/.seimei/workers.md overrides repo-root rules.
        std::fs::create_dir_all(sub.join(".seimei")).unwrap();
        std::fs::write(sub.join(".seimei").join("workers.md"), "Subfolder rule.").unwrap();
        let sub_got = load_project_worker_rules(&sub, None, &[], Some("Global rule.")).unwrap();
        assert_eq!(sub_got, "Global rule.\n\nSubfolder rule.");

        // Worktree fallback discovers gitignored repo-root rules when absent in worktree.
        let wt = base.join("wt");
        std::fs::create_dir_all(&wt).unwrap();
        let wt_got = load_project_worker_rules(&wt, Some(&repo), &[], None).unwrap();
        assert_eq!(wt_got, "Use cargo test -p foo.");

        // WORKERS.md fallback works when .seimei/workers.md does not exist.
        let alt = base.join("alt");
        std::fs::create_dir_all(&alt).unwrap();
        std::fs::write(alt.join("WORKERS.md"), "Fallback WORKERS.md rule.").unwrap();
        assert_eq!(load_project_worker_rules(&alt, None, &[], None).as_deref(), Some("Fallback WORKERS.md rule."));

        // Content exceeding 4 KiB is capped cleanly.
        let long_rules = "R".repeat(PROJECT_WORKER_RULES_MAX + 500);
        std::fs::write(alt.join("WORKERS.md"), &long_rules).unwrap();
        let capped = load_project_worker_rules(&alt, None, &[], None).unwrap();
        assert!(capped.ends_with(&format!("[... truncated at {PROJECT_WORKER_RULES_MAX} chars]")), "{capped}");
        assert!(capped.len() < PROJECT_WORKER_RULES_MAX + 80);

        // Denied paths are never injected.
        let denied = vec![format!("{}/", alt.display())];
        assert_eq!(load_project_worker_rules(&alt, None, &denied, None), None);

        // Worker::prompt() prepends `[project worker rules]` without altering Record::task.
        let state = base.join("state");
        std::fs::create_dir_all(&state).unwrap();
        let workers_json = json!([{
            "id": "wr1",
            "name": "scout",
            "task": "short task",
            "cwd": sub.display().to_string(),
            "model": "opus",
            "context_cap": "256k",
            "session_id": "s1",
            "state": "done",
            "created": 1.0,
            "updated": 1.0
        }]);
        std::fs::write(state.join("workers.json"), workers_json.to_string()).unwrap();
        let events = Arc::new(EventLog::open(&state.join("events.jsonl")).unwrap());
        let approvals = Arc::new(Approvals::new(events.clone()));
        let plugins = Arc::new(Plugins::load(&toml::Table::new(), &state, &[]));
        let parts = Parts {
            events: events.clone(),
            board: Arc::new(Mutex::new(Board::open(&state.join("tasks.json"), Some(events.clone())))),
            usage: Arc::new(Usage::new(&state, Some(events.clone()))),
            approvals,
            audit: Arc::new(Audit::new(&state)),
            terminal: String::new(),
            plugins,
        };
        let pool = Pool::new(&state, "default", "test", parts).unwrap();
        let _ = pool.brief_prefix.set("Org prefix.".into());
        let w = pool.find("wr1").unwrap();
        let prompt = w.prompt();
        assert!(prompt.starts_with("[project worker rules]\nOrg prefix.\n\nSubfolder rule.\n\n# You are a shikigami"), "{prompt}");
        assert_eq!(w.rec().task, "short task");

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn archive_old_workers_rolls_to_jsonl_bounds_hot_and_stays_queryable() {
        let dir = std::env::temp_dir().join(format!("seimei-archive-roll-{}", uuid4()));
        std::fs::create_dir_all(&dir).unwrap();
        let at = now();
        let old_t = at - (HOT_ARCHIVE_AGE + 3600.0);
        let recs = json!([
            {"id": "wrun", "name": "active", "state": "running", "task": "run", "cwd": dir.display().to_string(),
             "model": "sonnet", "session_id": "s-run", "created": at - 60.0, "updated": at - 10.0},
            {"id": "wnew", "name": "recent", "state": "done", "task": "recent", "cwd": dir.display().to_string(),
             "model": "sonnet", "session_id": "s-new", "created": at - 120.0, "updated": at - 30.0},
            {"id": "wold1", "name": "old-one", "state": "done", "task": "old task one", "cwd": dir.display().to_string(),
             "model": "sonnet", "session_id": "s-old1", "created": old_t, "updated": old_t},
            {"id": "wold2", "name": "old-two", "state": "stopped", "task": "old task two", "cwd": dir.display().to_string(),
             "model": "sonnet", "session_id": "s-old2", "created": old_t - 10.0, "updated": old_t - 10.0},
        ]);
        std::fs::write(dir.join("workers.json"), recs.to_string()).unwrap();

        let tp = TestPool::open_in(dir.clone(), "default", "xterm", None);
        let pool = &tp.pool;

        // Startup archived both >14d ended workers out of hot workers.json into workers-archive.jsonl.
        assert_eq!(pool.all().len(), 2);
        assert!(dir.join("workers-archive.jsonl").exists());
        let hot_text = std::fs::read_to_string(dir.join("workers.json")).unwrap();
        assert!(!hot_text.contains('\n'), "workers.json must be compact JSON");
        assert!(!hot_text.contains("wold1") && !hot_text.contains("wold2"));

        // Total, own_sessions, archived_list, all_rows, get and find still see archived workers.
        assert_eq!(pool.listing()["total"], 4);
        let own = pool.own_sessions();
        assert!(own.contains_key("s-run") && own.contains_key("s-old1") && own.contains_key("s-old2"));
        let arch = pool.archived_list(50);
        assert!(arch.iter().any(|r| r.id == "wold1") && arch.iter().any(|r| r.id == "wold2"));
        assert_eq!(pool.all_rows(50).len(), 4);
        assert_eq!(pool.get("wold1").unwrap().name(), "old-one");
        assert_eq!(pool.find("old-two").unwrap().id, "wold2");

        // Unarchiving an archived worker re-promotes it back into the hot pool.
        let wold1 = pool.get("wold1").unwrap();
        pool.set_archived(&wold1, false).unwrap();
        assert_eq!(pool.all().len(), 3);
        assert!(pool.all().iter().any(|w| w.id == "wold1"));
    }

    #[test]
    fn session_meta_for_filters_wanted_sids_and_caches_user_events() {
        let dir = std::env::temp_dir().join(format!("seimei-meta-filter-{}", uuid4()));
        std::fs::create_dir_all(dir.join("workers")).unwrap();
        let at = now();
        let recs = json!([
            {"id": "w1", "name": "one", "state": "done", "task": "t1", "cwd": dir.display().to_string(),
             "model": "sonnet", "session_id": "sid-1", "created": at - 60.0, "updated": at - 10.0},
            {"id": "w2", "name": "two", "state": "done", "task": "t2", "cwd": dir.display().to_string(),
             "model": "sonnet", "session_id": "sid-2", "created": at - 60.0, "updated": at - 10.0},
        ]);
        std::fs::write(dir.join("workers.json"), recs.to_string()).unwrap();
        std::fs::write(
            dir.join("workers/w1.jsonl"),
            format!("{}\n", json!({"id": 1, "type": "user", "t": at - 50.0, "text": "hello"})),
        )
        .unwrap();
        std::fs::write(
            dir.join("workers/w2.jsonl"),
            format!("{}\n", json!({"id": 1, "type": "user", "t": at - 50.0, "text": "skip me"})),
        )
        .unwrap();

        let tp = TestPool::open_in(dir, "default", "xterm", None);
        let wev = WorkerEvents::new(tp.events.clone());
        let wanted: HashSet<String> = ["sid-1".into()].into_iter().collect();
        let meta = tp.pool.session_meta_for(&wev, Some(&wanted));
        assert!(meta.contains_key("sid-1") && !meta.contains_key("sid-2"));
        let cache = tp.pool.user_ev_cache.lock().unwrap();
        assert!(cache.contains_key("w1") && !cache.contains_key("w2"));
    }
}
