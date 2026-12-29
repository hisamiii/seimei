//! A client for the Agent Client Protocol (ACP v1): JSON-RPC 2.0 over an agent's stdio, the way Zed runs agents.
//! A session opens with `session/new`, `session/load`, or `session/resume` when the agent can only resume (that one replays nothing).
//! The agent's permission requests go to a [`Handler`]; seimei advertises no file system or terminal, so any other request is refused.

use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;
use std::process::ExitStatus;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, Weak};
use std::time::Duration;

use serde_json::{Value, json};
use tokio::io::BufReader;
use tokio::process::{ChildStdout, Command};
use tokio::sync::{mpsc, oneshot};
use tokio::task::AbortHandle;

use crate::client::{BoxFuture, Line, read_line};
use crate::codex::Turn;
use crate::proc::Proc;

/// The protocol version this client speaks.
pub const PROTOCOL_VERSION: u64 = 1;
/// How long a request waits for its answer (a prompt waits for as long as its turn runs).
const REQUEST_TIMEOUT: Duration = Duration::from_secs(60);
/// How long `session/close` waits before detaching from a shared agent.
const CLOSE_TIMEOUT: Duration = Duration::from_secs(5);
/// How long an unused shared agent stays warm before shutting down.
const DEFAULT_IDLE: Duration = Duration::from_secs(300);
/// The longest line read from the agent.
const MAX_LINE: usize = 16 << 20;

#[derive(Debug)]
pub enum Error {
    /// The agent could not be started.
    Spawn(std::io::Error),
    /// The session's folder is not there.
    NoFolder(PathBuf),
    /// The agent is gone (or its stdin is closed).
    Closed,
    /// A request got no answer in time (its method).
    Timeout(String),
    /// The agent answered with an error.
    Refused(String),
    /// The agent cannot load sessions, or speaks another protocol version.
    Unsupported(String),
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Error::Spawn(e) => write!(f, "could not start the agent: {e}"),
            Error::NoFolder(cwd) => write!(f, "Working directory does not exist: {}", cwd.display()),
            Error::Closed => write!(f, "the agent exited"),
            Error::Timeout(m) => write!(f, "the agent did not answer {m}"),
            Error::Refused(e) => write!(f, "the agent refused: {e}"),
            Error::Unsupported(e) => write!(f, "{e}"),
        }
    }
}

impl std::error::Error for Error {}

/// An MCP server the agent connects to for the session: stdio or Streamable HTTP.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum McpServer {
    Stdio {
        name: String,
        command: String,
        args: Vec<String>,
        env: Vec<(String, String)>,
    },
    Http {
        name: String,
        url: String,
        headers: Vec<(String, String)>,
    },
}

impl McpServer {
    pub fn to_json(&self) -> Value {
        match self {
            McpServer::Stdio { name, command, args, env } => {
                let env: Vec<Value> = env.iter().map(|(k, v)| json!({"name": k, "value": v})).collect();
                json!({"name": name, "command": command, "args": args, "env": env})
            }
            McpServer::Http { name, url, headers } => {
                let headers: Vec<Value> = headers.iter().map(|(k, v)| json!({"name": k, "value": v})).collect();
                json!({"type": "http", "name": name, "url": url, "headers": headers})
            }
        }
    }
}

/// How to start the agent and which session to open.
#[derive(Clone, Debug, Default)]
pub struct Options {
    pub program: PathBuf,
    pub args: Vec<String>,
    /// The session's folder; the agent runs there too.
    pub cwd: PathBuf,
    pub env: Vec<(String, String)>,
    pub env_remove: Vec<String>,
    pub mcp_servers: Vec<McpServer>,
    /// Preferred MCP servers when the agent advertises `agentCapabilities.mcpCapabilities.http: true`.
    pub mcp_http_servers: Vec<McpServer>,
    /// Go on with this session (session/load) instead of a new one.
    pub load: Option<String>,
    /// Model to switch the session to once opened (session/set_model).
    pub model: Option<String>,
    /// Codex's developer instructions for the thread; an ACP agent has no place for them.
    pub instructions: Option<String>,
}

/// A tool call as the agent reports it; an update carries only what changed (empty strings, None, no content).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ToolCall {
    pub id: String,
    /// The tool's raw name when the agent sends one alongside the display title.
    pub name: String,
    pub title: String,
    /// read, edit, delete, move, search, execute, think, fetch, switch_mode or other.
    pub kind: String,
    /// pending, in_progress, completed or failed.
    pub status: String,
    pub input: Option<Value>,
    /// Its output as text: each content block, a diff as "diff <path>", a terminal as "terminal <id>".
    pub content: Vec<String>,
}

impl ToolCall {
    /// What an update (or a permission request's partial call) says, over what was known; it takes its id.
    pub(crate) fn merge(&mut self, u: &ToolCall) {
        self.id.clone_from(&u.id);
        for (mine, theirs) in [
            (&mut self.name, &u.name),
            (&mut self.title, &u.title),
            (&mut self.kind, &u.kind),
            (&mut self.status, &u.status),
        ] {
            if !theirs.is_empty() {
                mine.clone_from(theirs);
            }
        }
        if u.input.is_some() {
            self.input.clone_from(&u.input);
        }
        if !u.content.is_empty() {
            self.content.clone_from(&u.content);
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct PlanEntry {
    pub content: String,
    /// pending, in_progress or completed.
    pub status: String,
    pub priority: String,
}

/// What the agent tells about the session.
#[derive(Clone, Debug, PartialEq)]
pub enum Update {
    /// The user's words (a loaded session replays its history).
    User(String),
    Text(String),
    Thought(String),
    ToolCall(ToolCall),
    ToolCallUpdate(ToolCall),
    /// The whole plan, each time it changes.
    Plan(Vec<PlanEntry>),
    Mode(String),
    /// Codex compacted the thread's context.
    Compacted,
    /// Codex's token use of the thread (its ThreadTokenUsage: total, last, modelContextWindow).
    Usage(Value),
    /// Codex's rate-limit windows for its account (a RateLimitSnapshot: primary, secondary, ...).
    RateLimits(Value),
    /// Anything else (commands, usage, session info), as sent.
    Other(Value),
}

#[derive(Clone, Debug, PartialEq)]
pub enum Event {
    Update(Update),
    /// A prompt's turn ended: its stop reason (end_turn, max_tokens, max_turn_requests, refusal, cancelled), or why it failed.
    TurnEnd(Result<String, String>),
    /// A prompt that a newer one superseded (a mid-turn steer) was answered: its stop reason, or why it failed.
    /// The turn goes on under the newer prompt. A superseded prompt still open when the turn ends gets no event.
    Superseded(Result<String, String>),
    /// A line that is not JSON-RPC.
    Unreadable(String),
}

#[derive(Clone, Debug, PartialEq)]
pub struct PermissionOption {
    pub id: String,
    pub name: String,
    /// allow_once, allow_always, reject_once or reject_always.
    pub kind: String,
}

/// `session/request_permission`: the tool call (what the request says over what its updates said) and the options the agent offers.
#[derive(Clone, Debug)]
pub struct PermissionRequest {
    pub tool: ToolCall,
    pub options: Vec<PermissionOption>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Outcome {
    /// The option the user picked (its id).
    Selected(String),
    Cancelled,
}

/// A question the agent puts to the user (Codex's requestUserInput), with its options as (label, description).
#[derive(Clone, Debug, PartialEq)]
pub struct Question {
    pub id: String,
    pub header: String,
    pub question: String,
    pub options: Vec<(String, String)>,
}

/// What the agent asks of the session's owner.
/// Each request runs on its own task; a cancel drops it and answers cancelled.
pub trait Handler: Send + Sync + 'static {
    fn permission(&self, _req: PermissionRequest) -> BoxFuture<Outcome> {
        Box::pin(async { Outcome::Cancelled })
    }

    /// The answers by question id; one left out is not answered.
    fn questions(&self, _qs: Vec<Question>) -> BoxFuture<HashMap<String, Vec<String>>> {
        Box::pin(async { HashMap::new() })
    }

    /// The agent's process started, before it opens the session and starts its MCP servers.
    fn spawned(&self, _pid: u32) {}
}

pub(crate) enum Waiter {
    Once(oneshot::Sender<Result<Value, String>>),
    /// A Codex turn (`turn/start`): its reader ends or names the turn by its answer.
    Turn,
    /// An ACP `session/new`: registers the session slot in the reader before any later line is read.
    NewSession { slot: Arc<SessionSlot>, tx: oneshot::Sender<Result<Value, String>> },
    /// A timed-out shared `session/new`: a late reply must send `session/close` so the daemon does not leak it.
    OrphanSession,
    /// An ACP `session/prompt`: carries its session slot so steering and turn ends stay per session.
    Prompt(Arc<SessionSlot>),
}

/// Per-session state shared between a [`Client`] and the process reader task.
pub(crate) struct SessionSlot {
    events: Mutex<Option<mpsc::UnboundedSender<Event>>>,
    handler: Arc<dyn Handler>,
    /// The latest in-flight `session/prompt` JSON-RPC id for this session (0 when none is active).
    active_prompt: AtomicU64,
    /// Open permission requests for this session: request key -> (JSON-RPC id, task, cancel answer).
    inflight: Mutex<HashMap<String, (Value, AbortHandle, Value)>>,
    /// Open tool calls as their updates left them: a permission request may name only the id.
    calls: Mutex<HashMap<String, ToolCall>>,
}

impl SessionSlot {
    fn new(events: mpsc::UnboundedSender<Event>, handler: Arc<dyn Handler>) -> SessionSlot {
        SessionSlot {
            events: Mutex::new(Some(events)),
            handler,
            active_prompt: AtomicU64::new(0),
            inflight: Mutex::default(),
            calls: Mutex::default(),
        }
    }

    fn send_event(&self, ev: Event) {
        if let Some(tx) = self.events.lock().unwrap().as_ref() {
            let _ = tx.send(ev);
        }
    }

    fn close_events(&self) {
        self.events.lock().unwrap().take();
    }

    fn cancel_inflight(&self, rpc: &Rpc) {
        cancel_inflight_map(&self.inflight, rpc);
    }

    fn abort_inflight(&self) {
        for (_, (_, task, _)) in self.inflight.lock().unwrap().drain() {
            task.abort();
        }
    }
}

/// Routes incoming ACP notifications and requests by `sessionId` to each session's slot.
#[derive(Default)]
struct Router {
    sessions: Mutex<HashMap<String, Arc<SessionSlot>>>,
}

impl Router {
    fn insert(&self, sid: String, slot: Arc<SessionSlot>) {
        self.sessions.lock().unwrap().insert(sid, slot);
    }

    fn get(&self, sid: &str) -> Option<Arc<SessionSlot>> {
        let sessions = self.sessions.lock().unwrap();
        if !sid.is_empty() {
            return sessions.get(sid).cloned();
        }
        if sessions.len() == 1 {
            return sessions.values().next().cloned();
        }
        None
    }

    fn remove_if(&self, sid: &str, slot: &Arc<SessionSlot>) {
        let mut sessions = self.sessions.lock().unwrap();
        if sessions.get(sid).is_some_and(|cur| Arc::ptr_eq(cur, slot)) {
            sessions.remove(sid);
        }
    }

    fn all(&self) -> Vec<Arc<SessionSlot>> {
        self.sessions.lock().unwrap().values().cloned().collect()
    }

    fn drain(&self) -> Vec<Arc<SessionSlot>> {
        self.sessions.lock().unwrap().drain().map(|(_, s)| s).collect()
    }
}

enum ExitHook {
    Running(Option<Box<dyn FnOnce() + Send>>),
    Exited,
}

/// Process exit state shared between a reader task and its pool entry.
struct DaemonState {
    alive: AtomicBool,
    exit: Mutex<ExitHook>,
}

impl DaemonState {
    fn new() -> DaemonState {
        DaemonState { alive: AtomicBool::new(true), exit: Mutex::new(ExitHook::Running(None)) }
    }

    fn is_alive(&self) -> bool {
        self.alive.load(Ordering::SeqCst)
    }

    fn set_on_exit(&self, cb: Box<dyn FnOnce() + Send>) -> bool {
        let mut exit = self.exit.lock().unwrap();
        match &mut *exit {
            ExitHook::Running(slot) => {
                *slot = Some(cb);
                true
            }
            ExitHook::Exited => false,
        }
    }

    fn mark_dead(&self) {
        self.alive.store(false, Ordering::SeqCst);
        let cb = {
            let mut exit = self.exit.lock().unwrap();
            match std::mem::replace(&mut *exit, ExitHook::Exited) {
                ExitHook::Running(cb) => cb,
                ExitHook::Exited => None,
            }
        };
        if let Some(cb) = cb {
            cb();
        }
    }
}

/// Key identifying a reusable ACP agent process: folder, command, arguments and normalized environment.
/// The folder is part of the key: an agent may put every folder its process serves into each session's system prompt.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct DaemonKey {
    cwd: PathBuf,
    program: PathBuf,
    args: Vec<String>,
    env: Vec<(String, String)>,
    env_remove: Vec<String>,
}

impl DaemonKey {
    fn from_opts(opts: &Options) -> DaemonKey {
        let mut env_map = BTreeMap::new();
        for (k, v) in &opts.env {
            env_map.insert(k.as_str(), v.as_str());
        }
        let env = env_map.into_iter().map(|(k, v)| (k.to_string(), v.to_string())).collect();
        let mut env_remove = opts.env_remove.clone();
        env_remove.sort();
        env_remove.dedup();
        DaemonKey { cwd: opts.cwd.clone(), program: opts.program.clone(), args: opts.args.clone(), env, env_remove }
    }
}

/// One shared ACP process hosting multiple concurrent sessions over a single stdio pipe.
struct Daemon {
    rpc: Arc<Rpc>,
    router: Arc<Router>,
    state: Arc<DaemonState>,
    proc: tokio::sync::Mutex<Proc>,
    pid: Option<u32>,
    init: Value,
    refs: AtomicUsize,
    idle_gen: AtomicU64,
    key: DaemonKey,
    pool: Weak<PoolInner>,
}

impl Daemon {
    fn acquire(self: &Arc<Self>) -> SessionGuard {
        self.idle_gen.fetch_add(1, Ordering::SeqCst);
        self.refs.fetch_add(1, Ordering::SeqCst);
        SessionGuard { daemon: self.clone() }
    }

    fn schedule_idle(self: &Arc<Self>) {
        let Some(inner) = self.pool.upgrade() else { return };
        let Some(dur) = inner.idle else { return };
        let Ok(rt) = tokio::runtime::Handle::try_current() else { return };
        let epoch = self.idle_gen.fetch_add(1, Ordering::SeqCst) + 1;
        let key = self.key.clone();
        let weak = Arc::downgrade(self);
        rt.spawn(async move {
            tokio::time::sleep(dur).await;
            let Some(d) = weak.upgrade() else { return };
            if d.idle_gen.load(Ordering::SeqCst) != epoch || d.refs.load(Ordering::SeqCst) != 0 {
                return;
            }
            let slot = { inner.slots.lock().unwrap().get(&key).cloned() };
            let Some(slot) = slot else { return };
            let mut cur = slot.lock().await;
            if d.idle_gen.load(Ordering::SeqCst) == epoch
                && d.refs.load(Ordering::SeqCst) == 0
                && cur.as_ref().is_some_and(|live| Arc::ptr_eq(live, &d))
            {
                *cur = None;
                inner.forget(&key, &slot);
                drop(cur);
                d.shutdown().await;
            }
        });
    }

    async fn shutdown(&self) {
        self.state.mark_dead();
        self.proc.lock().await.close().await;
    }
}

/// Keeps a shared daemon's active session count accurate across returns, errors and drops.
struct SessionGuard {
    daemon: Arc<Daemon>,
}

impl Drop for SessionGuard {
    fn drop(&mut self) {
        if self.daemon.refs.fetch_sub(1, Ordering::SeqCst) == 1 && self.daemon.state.is_alive() {
            self.daemon.schedule_idle();
        }
    }
}

type DaemonSlot = Arc<tokio::sync::Mutex<Option<Arc<Daemon>>>>;

struct PoolInner {
    slots: Mutex<HashMap<DaemonKey, DaemonSlot>>,
    idle: Option<Duration>,
    closing: AtomicBool,
    request_timeout: Duration,
}

impl PoolInner {
    fn slot(&self, key: &DaemonKey) -> DaemonSlot {
        let mut slots = self.slots.lock().unwrap();
        slots.entry(key.clone()).or_insert_with(|| Arc::new(tokio::sync::Mutex::new(None))).clone()
    }

    fn holds(&self, key: &DaemonKey, slot: &DaemonSlot) -> bool {
        self.slots.lock().unwrap().get(key).is_some_and(|s| Arc::ptr_eq(s, slot))
    }

    /// Drop an emptied slot, so a folder no session uses any more leaves nothing behind.
    /// Call it with the slot's lock held: `connect` checks `holds` under that lock.
    fn forget(&self, key: &DaemonKey, slot: &DaemonSlot) {
        let mut slots = self.slots.lock().unwrap();
        if slots.get(key).is_some_and(|s| Arc::ptr_eq(s, slot)) {
            slots.remove(key);
        }
    }
}

/// Pool of shared ACP processes keyed by folder, command, arguments and environment.
/// Agents that advertise `sessionCapabilities.close` share one process across the sessions in one folder; others run one process per session.
/// Each process runs in its sessions' folder, so the agent sees that folder as its only workspace.
pub struct Pool {
    inner: Arc<PoolInner>,
}

impl Default for Pool {
    fn default() -> Pool {
        Pool::new()
    }
}

impl Pool {
    pub fn new() -> Pool {
        Pool {
            inner: Arc::new(PoolInner {
                slots: Mutex::default(),
                idle: Some(DEFAULT_IDLE),
                closing: AtomicBool::new(false),
                request_timeout: REQUEST_TIMEOUT,
            }),
        }
    }

    /// How long an unused shared process stays warm after its last session closes; None keeps it until shutdown.
    pub fn with_idle(mut self, idle: Option<Duration>) -> Pool {
        Arc::get_mut(&mut self.inner).expect("unique pool").idle = idle;
        self
    }

    #[cfg(test)]
    pub(crate) fn with_request_timeout(mut self, timeout: Duration) -> Pool {
        Arc::get_mut(&mut self.inner).expect("unique pool").request_timeout = timeout;
        self
    }

    async fn evict_dead_daemon(&self, key: &DaemonKey, slot: &DaemonSlot, daemon: &Arc<Daemon>) {
        daemon.state.mark_dead();
        let mut cur = slot.lock().await;
        if cur.as_ref().is_some_and(|live| Arc::ptr_eq(live, daemon)) {
            *cur = None;
            self.inner.forget(key, slot);
        }
        drop(cur);
        let d = daemon.clone();
        tokio::spawn(async move { d.shutdown().await });
    }

    /// Open a session on a shared process for this folder/command/args/env, or a standalone process if the agent does not multiplex.
    pub async fn connect(&self, opts: Options, handler: Arc<dyn Handler>) -> Result<Client, Error> {
        if !opts.cwd.is_dir() {
            return Err(Error::NoFolder(opts.cwd.clone()));
        }
        let key = DaemonKey::from_opts(&opts);
        let mut retried = false;
        loop {
            if self.inner.closing.load(Ordering::Acquire) {
                return Err(Error::Closed);
            }
            let slot = self.inner.slot(&key);
            let mut cur = slot.lock().await;
            if self.inner.closing.load(Ordering::Acquire) {
                self.inner.forget(&key, &slot);
                return Err(Error::Closed);
            }
            // The slot was forgotten while this waited for its lock: take the one the map holds now.
            if !self.inner.holds(&key, &slot) {
                continue;
            }
            if let Some(daemon) = cur.clone() {
                if daemon.state.is_alive() {
                    let guard = daemon.acquire();
                    drop(cur);
                    match open_shared(&daemon, &opts, handler.clone(), guard, self.inner.request_timeout).await {
                        Ok(c) => return Ok(c),
                        Err(Error::Closed) if !retried => {
                            retried = true;
                            daemon.state.mark_dead();
                            continue;
                        }
                        Err(Error::Timeout(m)) => {
                            // A shared daemon with no live sessions that times out on open is wedged: replace it instead of looping forever.
                            if daemon.refs.load(Ordering::SeqCst) == 0 {
                                self.evict_dead_daemon(&key, &slot, &daemon).await;
                                if !retried {
                                    retried = true;
                                    continue;
                                }
                            }
                            return Err(Error::Timeout(m));
                        }
                        Err(e) => return Err(e),
                    }
                }
                *cur = None;
            }
            let (mut proc, rpc, router, state, init) = match spawn_and_init(&opts, self.inner.request_timeout).await {
                Ok(v) => v,
                Err(e) => {
                    self.inner.forget(&key, &slot);
                    return Err(e);
                }
            };
            if self.inner.closing.load(Ordering::Acquire) {
                self.inner.forget(&key, &slot);
                drop(cur);
                proc.close().await;
                return Err(Error::Closed);
            }
            if !supports_multiplex(&init, &opts) {
                self.inner.forget(&key, &slot);
                drop(cur);
                let pid = proc.pid();
                if let Some(pid) = pid {
                    handler.spawned(pid);
                }
                return open_session(
                    &rpc,
                    &router,
                    &init,
                    &opts,
                    handler,
                    Owner::Solo(proc),
                    pid,
                    self.inner.request_timeout,
                )
                .await;
            }
            let pid = proc.pid();
            let daemon = Arc::new(Daemon {
                rpc,
                router,
                state: state.clone(),
                proc: tokio::sync::Mutex::new(proc),
                pid,
                init,
                refs: AtomicUsize::new(0),
                idle_gen: AtomicU64::new(0),
                key: key.clone(),
                pool: Arc::downgrade(&self.inner),
            });
            let (evict_slot, evict_key, weak_inner) = (slot.clone(), key.clone(), Arc::downgrade(&self.inner));
            let weak_daemon = Arc::downgrade(&daemon);
            let armed = state.set_on_exit(Box::new(move || {
                let Ok(rt) = tokio::runtime::Handle::try_current() else { return };
                rt.spawn(async move {
                    let Some(d) = weak_daemon.upgrade() else { return };
                    let mut g = evict_slot.lock().await;
                    if g.as_ref().is_some_and(|live| Arc::ptr_eq(live, &d)) {
                        *g = None;
                        if let Some(inner) = weak_inner.upgrade() {
                            inner.forget(&evict_key, &evict_slot);
                        }
                    }
                    drop(g);
                    d.proc.lock().await.close().await;
                });
            }));
            if !armed {
                self.inner.forget(&key, &slot);
                drop(cur);
                daemon.shutdown().await;
                return Err(Error::Closed);
            }
            let guard = daemon.acquire();
            *cur = Some(daemon.clone());
            drop(cur);
            match open_shared(&daemon, &opts, handler, guard, self.inner.request_timeout).await {
                Ok(c) => return Ok(c),
                Err(Error::Timeout(m)) => {
                    if daemon.refs.load(Ordering::SeqCst) == 0 {
                        self.evict_dead_daemon(&key, &slot, &daemon).await;
                    }
                    return Err(Error::Timeout(m));
                }
                Err(e) => return Err(e),
            }
        }
    }

    /// Cleanly close every shared agent process in the pool without letting a slow slot block live daemons.
    pub async fn close_all(&self) {
        self.inner.closing.store(true, Ordering::Release);
        let slots: Vec<DaemonSlot> = self.inner.slots.lock().unwrap().drain().map(|(_, s)| s).collect();
        let closing: Vec<_> = slots
            .into_iter()
            .map(|slot| {
                tokio::spawn(async move {
                    if let Some(d) = slot.lock().await.take() {
                        d.shutdown().await;
                    }
                })
            })
            .collect();
        for c in closing {
            let _ = c.await;
        }
    }
}

/// The JSON-RPC side the client and its reader share.
pub(crate) struct Rpc {
    out: mpsc::UnboundedSender<String>,
    pub(crate) pending: Mutex<HashMap<u64, Waiter>>,
    /// Open requests from a Codex server: JSON-RPC id, task, and the answer a cancel gives.
    pub(crate) inflight: Mutex<HashMap<String, (Value, AbortHandle, Value)>>,
    next: AtomicU64,
}

impl Rpc {
    pub(crate) fn send(&self, msg: Value) -> Result<(), Error> {
        self.out.send(msg.to_string()).map_err(|_| Error::Closed)
    }

    pub(crate) fn id(&self) -> u64 {
        self.next.fetch_add(1, Ordering::Relaxed) + 1
    }

    /// An Rpc with no process: what it sends comes out of the receiver.
    #[cfg(test)]
    pub(crate) fn detached() -> (Rpc, mpsc::UnboundedReceiver<String>) {
        let (out, rx) = mpsc::unbounded_channel();
        let rpc = Rpc { out, pending: Mutex::default(), inflight: Mutex::default(), next: AtomicU64::new(0) };
        (rpc, rx)
    }
}

#[allow(clippy::large_enum_variant)] // Proc's Child is a little bigger on Windows
enum Owner {
    /// Standalone process owned exclusively by this Client.
    Solo(Proc),
    /// Shared process managed by a [`Pool`]: closing this Client sends `session/close` and leaves the process running.
    Shared { daemon: Arc<Daemon>, closed: bool, guard: Option<SessionGuard> },
}

/// One agent session over JSON-RPC on stdio: an ACP session (standalone or multiplexed) or `codex app-server`.
/// Dropping a standalone client kills the process; dropping a shared client closes only its session.
pub struct Client {
    pub(crate) rpc: Arc<Rpc>,
    /// Per-session routing state for ACP; None for Codex.
    slot: Option<Arc<SessionSlot>>,
    events: mpsc::UnboundedReceiver<Event>,
    owner: Owner,
    pid: Option<u32>,
    /// The running turn of a Codex thread; None for an ACP agent.
    pub(crate) codex: Option<Arc<Turn>>,
    pub session_id: String,
    /// What `initialize` answered (ACP: agentCapabilities, agentInfo, authMethods).
    pub init: Value,
    /// What opening the session answered: ACP's modes (currentModeId, availableModes) if the agent has any, Codex's thread settings without the thread (model, modelProvider, sandbox, ...).
    pub session: Value,
    /// True when this session passed at least one HTTP MCP server to an HTTP-capable agent.
    uses_http_mcp: bool,
}

impl Drop for Client {
    fn drop(&mut self) {
        if let Owner::Shared { daemon, closed, guard } = &mut self.owner {
            if !*closed {
                *closed = true;
                if detach_and_cancel(&self.slot, daemon, &self.rpc, &self.session_id) {
                    let n = self.rpc.id();
                    let _ = self.rpc.send(json!({
                        "jsonrpc": "2.0",
                        "id": n,
                        "method": "session/close",
                        "params": {"sessionId": self.session_id}
                    }));
                }
            }
            *guard = None;
        }
    }
}

fn cancel_inflight_map(map: &Mutex<HashMap<String, (Value, AbortHandle, Value)>>, rpc: &Rpc) {
    let open: Vec<_> = map.lock().unwrap().drain().map(|(_, v)| v).collect();
    for (id, task, answer) in open {
        task.abort();
        let _ = rpc.send(json!({"jsonrpc": "2.0", "id": id, "result": answer}));
    }
}

/// Detach a shared session slot, cancel any active turn, and return whether `session/close` should still be sent.
fn detach_and_cancel(slot: &Option<Arc<SessionSlot>>, daemon: &Daemon, rpc: &Rpc, session_id: &str) -> bool {
    let was_active = if let Some(slot) = slot {
        slot.cancel_inflight(rpc);
        daemon.router.remove_if(session_id, slot);
        slot.close_events();
        slot.active_prompt.swap(0, Ordering::SeqCst) != 0
    } else {
        false
    };
    if session_id.is_empty() || !daemon.state.is_alive() {
        return false;
    }
    if was_active {
        let _ = rpc.send(json!({
            "jsonrpc": "2.0",
            "method": "session/cancel",
            "params": {"sessionId": session_id}
        }));
    }
    true
}

fn supports_http_mcp_init(init: &Value) -> bool {
    init["agentCapabilities"]["mcpCapabilities"]["http"] == json!(true)
        || init["agentInfo"]["name"] == json!("Antigravity ACP Server")
}

/// Whether an ACP agent accepts a mid-turn `session/prompt` to steer the active turn. True for Antigravity ACP Server (by name) or any agent advertising `agentCapabilities._meta.steer == true` in its initialize response.
fn supports_steer_init(init: &Value) -> bool {
    init["agentInfo"]["name"] == json!("Antigravity ACP Server")
        || init["agentCapabilities"]["_meta"]["steer"] == json!(true)
}

/// Whether an ACP agent supports multiple sessions on one process via `session/close`.
fn supports_multiplex(init: &Value, opts: &Options) -> bool {
    !opts.args.iter().any(|a| a == "--process-per-session")
        && init["agentCapabilities"]["sessionCapabilities"]["close"].is_object()
}

fn spawn_proc(opts: &Options) -> Result<(Proc, Arc<Rpc>, ChildStdout), Error> {
    let mut cmd = Command::new(&opts.program);
    cmd.args(&opts.args).current_dir(&opts.cwd).env("PWD", &opts.cwd);
    for k in &opts.env_remove {
        cmd.env_remove(k);
    }
    for (k, v) in &opts.env {
        cmd.env(k, v);
    }
    let (proc, out, stdout) = Proc::spawn(&mut cmd).map_err(Error::Spawn)?;
    let rpc = Arc::new(Rpc { out, pending: Mutex::default(), inflight: Mutex::default(), next: AtomicU64::new(0) });
    Ok((proc, rpc, stdout))
}

async fn spawn_and_init(
    opts: &Options,
    timeout: Duration,
) -> Result<(Proc, Arc<Rpc>, Arc<Router>, Arc<DaemonState>, Value), Error> {
    let (mut proc, rpc, stdout) = spawn_proc(opts)?;
    let router = Arc::new(Router::default());
    let state = Arc::new(DaemonState::new());
    tokio::spawn(read(stdout, rpc.clone(), router.clone(), state.clone()));
    let caps = json!({"fs": {"readTextFile": false, "writeTextFile": false}, "terminal": false});
    let info = json!({"name": "seimei", "version": env!("CARGO_PKG_VERSION")});
    let params = json!({"protocolVersion": PROTOCOL_VERSION, "clientCapabilities": caps, "clientInfo": info});
    let init = match rpc_request_timeout(&rpc, "initialize", params, timeout).await {
        Ok(v) => v,
        Err(e) => {
            proc.close().await;
            return Err(e);
        }
    };
    let v = init["protocolVersion"].as_u64().unwrap_or(0);
    if v != PROTOCOL_VERSION {
        proc.close().await;
        return Err(Error::Unsupported(format!("the agent speaks ACP version {v}, not {PROTOCOL_VERSION}")));
    }
    Ok((proc, rpc, router, state, init))
}

async fn open_shared(
    daemon: &Arc<Daemon>,
    opts: &Options,
    handler: Arc<dyn Handler>,
    guard: SessionGuard,
    timeout: Duration,
) -> Result<Client, Error> {
    if let Some(pid) = daemon.pid {
        handler.spawned(pid);
    }
    let owner = Owner::Shared { daemon: daemon.clone(), closed: false, guard: Some(guard) };
    open_session(&daemon.rpc, &daemon.router, &daemon.init, opts, handler, owner, daemon.pid, timeout).await
}

async fn fail_owner(mut owner: Owner, err: Error) -> Error {
    if let Owner::Solo(p) = &mut owner {
        p.close().await;
    }
    err
}

#[allow(clippy::too_many_arguments)]
async fn open_session(
    rpc: &Arc<Rpc>,
    router: &Arc<Router>,
    init: &Value,
    opts: &Options,
    handler: Arc<dyn Handler>,
    owner: Owner,
    pid: Option<u32>,
    timeout: Duration,
) -> Result<Client, Error> {
    let http_ok = supports_http_mcp_init(init);
    let uses_http_mcp = http_ok && opts.mcp_http_servers.iter().any(|s| matches!(s, McpServer::Http { .. }));
    let servers =
        if !opts.mcp_http_servers.is_empty() && http_ok { &opts.mcp_http_servers } else { &opts.mcp_servers };
    let mcp: Vec<Value> = servers
        .iter()
        .filter(|s| http_ok || matches!(s, McpServer::Stdio { .. }))
        .map(McpServer::to_json)
        .collect();
    let mut params = json!({"cwd": opts.cwd, "mcpServers": mcp});
    let (ev_tx, events) = mpsc::unbounded_channel();
    let slot = Arc::new(SessionSlot::new(ev_tx, handler));
    let (session_id, session) = match &opts.load {
        Some(id) => {
            let caps = &init["agentCapabilities"];
            let method = if caps["loadSession"] == json!(true) {
                "session/load"
            } else if caps["sessionCapabilities"]["resume"].is_object() {
                "session/resume"
            } else {
                slot.close_events();
                return Err(fail_owner(owner, Error::Unsupported("the agent cannot load or resume a session".into())).await);
            };
            params["sessionId"] = json!(id);
            // Register before sending so history updates replayed during session/load reach this slot.
            router.insert(id.clone(), slot.clone());
            match rpc_request_timeout(rpc, method, params, timeout).await {
                Ok(r) => (id.clone(), r),
                Err(e) => {
                    router.remove_if(id, &slot);
                    slot.close_events();
                    return Err(fail_owner(owner, e).await);
                }
            }
        }
        None => {
            let s_slot = slot.clone();
            let orphan_on_timeout = matches!(owner, Owner::Shared { .. });
            match rpc_request_with(
                rpc,
                "session/new",
                params,
                timeout,
                orphan_on_timeout,
                |tx| Waiter::NewSession { slot: s_slot, tx },
            )
            .await
            {
                Ok(r) => {
                    let sid = s(&r["sessionId"]);
                    if sid.is_empty() {
                        slot.close_events();
                        return Err(
                            fail_owner(owner, Error::Refused("session/new returned an empty sessionId".into())).await,
                        );
                    }
                    (sid, r)
                }
                Err(e) => {
                    slot.close_events();
                    return Err(fail_owner(owner, e).await);
                }
            }
        }
    };
    let mut client = Client {
        rpc: rpc.clone(),
        slot: Some(slot),
        events,
        owner,
        pid,
        codex: None,
        session_id,
        init: init.clone(),
        session,
        uses_http_mcp,
    };
    if let Some(m) = opts.model.as_deref().filter(|m| !m.is_empty()) {
        if client.session["models"].is_object() {
            if client.session["models"]["currentModelId"].as_str() != Some(m)
                && let Err(e) = client.set_model(m).await
            {
                client.close().await;
                return Err(e);
            }
        } else if let Some((id, val, current)) = resolve_config_model(&client.session, m)
            && current.as_deref() != Some(val.as_str())
            && let Err(e) = client.set_config_option(&id, &val).await
        {
            client.close().await;
            return Err(e);
        }
    }
    Ok(client)
}

/// Return the active model id advertised through ACP `configOptions`, decoding `["provider","model"]` values.
pub fn current_config_model(session: &Value) -> Option<String> {
    let opt = find_model_config_option(session)?;
    let raw = opt["currentValue"].as_str()?;
    Some(decode_config_model(raw))
}

/// Return model ids advertised through ACP `models.availableModels` or `configOptions` (flat or grouped).
pub fn available_config_models(session: &Value) -> Vec<String> {
    let mut out = Vec::new();
    let mut push_unique = |id: String| {
        if !id.is_empty() && !out.iter().any(|x| x == &id) {
            out.push(id);
        }
    };
    if let Some(arr) = session["models"]["availableModels"].as_array() {
        for m in arr {
            if let Some(id) = m["modelId"].as_str().or_else(|| m["id"].as_str()).or_else(|| m.as_str()) {
                push_unique(id.to_string());
            }
        }
    }
    if let Some(opt) = find_model_config_option(session)
        && let Some(entries) = opt["options"].as_array()
    {
        for entry in entries {
            if let Some(v) = entry["value"].as_str() {
                push_unique(decode_config_model(v));
            }
            if let Some(group) = entry["options"].as_array() {
                for item in group {
                    if let Some(v) = item["value"].as_str() {
                        push_unique(decode_config_model(v));
                    }
                }
            }
        }
    }
    out
}

fn find_model_config_option(session: &Value) -> Option<&Value> {
    session["configOptions"]
        .as_array()?
        .iter()
        .find(|o| o["category"].as_str() == Some("model") || o["id"].as_str() == Some("model"))
}

fn decode_config_model(raw: &str) -> String {
    if let Ok(Value::Array(parts)) = serde_json::from_str::<Value>(raw)
        && parts.len() == 2
        && let Some(model) = parts[1].as_str()
    {
        return model.to_string();
    }
    raw.to_string()
}

/// Find `(config_id, value, current_value)` for a requested model in ACP `configOptions` (flat or grouped).
fn resolve_config_model(session: &Value, want: &str) -> Option<(String, String, Option<String>)> {
    let opt = find_model_config_option(session)?;
    let id = opt["id"].as_str()?.to_string();
    let current = opt["currentValue"].as_str().map(String::from);
    let matches = |v: &str| v == want || decode_config_model(v) == want;
    for entry in opt["options"].as_array()? {
        if let Some(v) = entry["value"].as_str()
            && matches(v)
        {
            return Some((id, v.to_string(), current));
        }
        if let Some(group) = entry["options"].as_array() {
            for item in group {
                if let Some(v) = item["value"].as_str()
                    && matches(v)
                {
                    return Some((id, v.to_string(), current));
                }
            }
        }
    }
    None
}

async fn rpc_request(rpc: &Rpc, method: &str, params: Value) -> Result<Value, Error> {
    rpc_request_timeout(rpc, method, params, REQUEST_TIMEOUT).await
}

async fn rpc_request_timeout(rpc: &Rpc, method: &str, params: Value, timeout: Duration) -> Result<Value, Error> {
    rpc_request_with(rpc, method, params, timeout, false, Waiter::Once).await
}

async fn rpc_request_with(
    rpc: &Rpc,
    method: &str,
    params: Value,
    timeout: Duration,
    orphan_on_timeout: bool,
    waiter: impl FnOnce(oneshot::Sender<Result<Value, String>>) -> Waiter,
) -> Result<Value, Error> {
    let n = rpc.id();
    let (tx, rx) = oneshot::channel();
    rpc.pending.lock().unwrap().insert(n, waiter(tx));
    if rpc.send(json!({"jsonrpc": "2.0", "id": n, "method": method, "params": params})).is_err() {
        rpc.pending.lock().unwrap().remove(&n);
        return Err(Error::Closed);
    }
    match tokio::time::timeout(timeout, rx).await {
        Ok(Ok(Ok(v))) => Ok(v),
        Ok(Ok(Err(e))) => Err(Error::Refused(e)),
        Ok(Err(_)) => Err(Error::Closed),
        Err(_) => {
            let mut pending = rpc.pending.lock().unwrap();
            if orphan_on_timeout {
                pending.insert(n, Waiter::OrphanSession);
            } else {
                pending.remove(&n);
            }
            Err(Error::Timeout(method.into()))
        }
    }
}

impl Client {
    /// Start the agent, initialize it and open the session. A loaded session's history comes first from recv.
    pub async fn connect(opts: Options, handler: Arc<dyn Handler>) -> Result<Client, Error> {
        if !opts.cwd.is_dir() {
            return Err(Error::NoFolder(opts.cwd.clone()));
        }
        let (proc, rpc, router, _state, init) = spawn_and_init(&opts, REQUEST_TIMEOUT).await?;
        let pid = proc.pid();
        if let Some(pid) = pid {
            handler.spawned(pid);
        }
        open_session(&rpc, &router, &init, &opts, handler, Owner::Solo(proc), pid, REQUEST_TIMEOUT).await
    }

    /// Start the agent's process in the session's folder; its reader gets its stdout and sends to the events.
    pub(crate) fn start(opts: &Options) -> Result<(Client, ChildStdout, mpsc::UnboundedSender<Event>), Error> {
        if !opts.cwd.is_dir() {
            return Err(Error::NoFolder(opts.cwd.clone()));
        }
        let (proc, rpc, stdout) = spawn_proc(opts)?;
        let pid = proc.pid();
        let (ev_tx, events) = mpsc::unbounded_channel();
        let c = Client {
            rpc,
            slot: None,
            events,
            owner: Owner::Solo(proc),
            pid,
            codex: None,
            session_id: String::new(),
            init: Value::Null,
            session: Value::Null,
            uses_http_mcp: false,
        };
        Ok((c, stdout, ev_tx))
    }

    /// The process id from spawn time; None when it was gone before that.
    pub fn pid(&self) -> Option<u32> {
        self.pid
    }

    /// The next event; None once the agent has exited and everything it wrote was read.
    pub async fn recv(&mut self) -> Option<Event> {
        self.events.recv().await
    }

    /// Drop the events read so far: a loaded session's history, which its owner keeps already.
    pub fn drain(&mut self) {
        while self.events.try_recv().is_ok() {}
    }

    /// Start a turn; its updates and then its TurnEnd come from recv.
    pub fn prompt_text(&self, text: &str) -> Result<(), Error> {
        if let Some(turn) = &self.codex {
            return turn.start(&self.rpc, &self.session_id, text);
        }
        self.prompt(vec![json!({"type": "text", "text": text})])
    }

    /// Whether the session can be opened again after a restart: Codex threads resume, an ACP agent says whether it loads or resumes.
    pub fn resumes(&self) -> bool {
        let caps = &self.init["agentCapabilities"];
        self.codex.is_some() || caps["loadSession"] == json!(true) || caps["sessionCapabilities"]["resume"].is_object()
    }

    /// Whether a prompt may carry image blocks: an ACP agent that says so.
    pub fn takes_images(&self) -> bool {
        self.codex.is_none() && self.init["agentCapabilities"]["promptCapabilities"]["image"] == json!(true)
    }

    /// Whether the agent accepts inline audio blocks in `session/prompt` (`promptCapabilities.audio: true`).
    pub fn takes_audio(&self) -> bool {
        self.codex.is_none() && self.init["agentCapabilities"]["promptCapabilities"]["audio"] == json!(true)
    }

    /// Whether the ACP agent accepts a new `session/prompt` mid-turn to steer the active turn. True for Antigravity ACP Server (by name) or any agent advertising `agentCapabilities._meta.steer == true` in its initialize response. The wire method is `session/prompt`: a second prompt sent while one is active supersedes the first; the superseded prompt's response arrives as `Superseded`.
    pub fn supports_steer(&self) -> bool {
        self.codex.is_none() && supports_steer_init(&self.init)
    }

    /// The raw names of tool calls currently in flight (not yet completed or failed), as the reader task last saw them. Used to decide when a steer-cancel is safe.
    pub fn inflight_tool_names(&self) -> Vec<String> {
        let Some(slot) = &self.slot else { return vec![] };
        slot.calls
            .lock()
            .unwrap()
            .values()
            .map(|c| if !c.name.is_empty() { c.name.clone() } else { c.title.clone() })
            .collect()
    }

    /// Whether this session configured HTTP MCP servers for an HTTP-capable agent.
    pub fn uses_http_mcp(&self) -> bool {
        self.uses_http_mcp
    }

    /// Close this session and evict any shared daemon behind it so the next connect spawns a fresh process.
    pub async fn evict_daemon(&mut self) {
        let shared = match &self.owner {
            Owner::Shared { daemon, .. } => Some(daemon.clone()),
            Owner::Solo(_) => None,
        };
        let _ = self.close().await;
        if let Some(daemon) = shared {
            daemon.state.mark_dead();
            if let Some(inner) = daemon.pool.upgrade() {
                let slot = { inner.slots.lock().unwrap().get(&daemon.key).cloned() };
                if let Some(slot) = slot {
                    let mut cur = slot.lock().await;
                    if cur.as_ref().is_some_and(|live| Arc::ptr_eq(live, &daemon)) {
                        *cur = None;
                        inner.forget(&daemon.key, &slot);
                    }
                }
            }
            daemon.shutdown().await;
        }
    }

    /// Whether the ACP agent supports `session/close`.
    pub fn supports_close(&self) -> bool {
        self.codex.is_none() && self.init["agentCapabilities"]["sessionCapabilities"]["close"].is_object()
    }

    /// Start an ACP turn on content blocks (text, and images if [`Client::takes_images`]).
    pub fn prompt(&self, blocks: Vec<Value>) -> Result<(), Error> {
        let slot = self.slot.as_ref().expect("an ACP session");
        let rpc = &self.rpc;
        let n = rpc.id();
        let prev = {
            let mut pending = rpc.pending.lock().unwrap();
            pending.insert(n, Waiter::Prompt(slot.clone()));
            slot.active_prompt.swap(n, Ordering::SeqCst)
        };
        let params = json!({"sessionId": self.session_id, "prompt": blocks});
        rpc.send(json!({"jsonrpc": "2.0", "id": n, "method": "session/prompt", "params": params})).inspect_err(|_| {
            let mut pending = rpc.pending.lock().unwrap();
            pending.remove(&n);
            let _ = slot.active_prompt.compare_exchange(n, prev, Ordering::SeqCst, Ordering::SeqCst);
        })
    }

    /// Stop the running turn: it ends with stop reason cancelled.
    /// Open permission requests are answered cancelled first, as the protocol asks.
    pub fn cancel(&self) -> Result<(), Error> {
        if let Some(slot) = &self.slot {
            slot.cancel_inflight(&self.rpc);
        } else {
            cancel_inflight_map(&self.rpc.inflight, &self.rpc);
        }
        if let Some(turn) = &self.codex {
            return turn.cancel(&self.rpc);
        }
        let params = json!({"sessionId": self.session_id});
        self.rpc.send(json!({"jsonrpc": "2.0", "method": "session/cancel", "params": params}))
    }

    /// Switch an ACP session to one of the modes it offered.
    pub async fn set_mode(&self, mode: &str) -> Result<(), Error> {
        self.request("session/set_mode", json!({"sessionId": self.session_id, "modeId": mode})).await.map(|_| ())
    }

    /// Switch an ACP session to one of the models it offered (`session/set_model` or `session/set_config_option`).
    pub async fn set_model(&self, model: &str) -> Result<(), Error> {
        if !self.session["models"].is_object()
            && let Some((id, val, _)) = resolve_config_model(&self.session, model)
        {
            return self.set_config_option(&id, &val).await;
        }
        self.request("session/set_model", json!({"sessionId": self.session_id, "modelId": model})).await.map(|_| ())
    }

    /// Update an ACP session configuration option (`session/set_config_option`).
    pub async fn set_config_option(&self, config_id: &str, value: &str) -> Result<(), Error> {
        self.request(
            "session/set_config_option",
            json!({"sessionId": self.session_id, "configId": config_id, "value": value}),
        )
        .await
        .map(|_| ())
    }

    pub async fn request(&self, method: &str, params: Value) -> Result<Value, Error> {
        rpc_request(&self.rpc, method, params).await
    }

    /// End the session: a standalone process closes its stdin then signals its group; a shared session sends `session/close`.
    pub async fn close(&mut self) -> Option<ExitStatus> {
        match &mut self.owner {
            Owner::Solo(proc) => {
                if let Some(slot) = &self.slot {
                    slot.abort_inflight();
                    slot.close_events();
                } else {
                    cancel_inflight_map(&self.rpc.inflight, &self.rpc);
                }
                proc.close().await
            }
            Owner::Shared { daemon, closed, guard } => {
                if *closed {
                    return None;
                }
                *closed = true;
                if detach_and_cancel(&self.slot, daemon, &self.rpc, &self.session_id) {
                    let _ = rpc_request_timeout(
                        &self.rpc,
                        "session/close",
                        json!({"sessionId": self.session_id}),
                        CLOSE_TIMEOUT,
                    )
                    .await;
                }
                *guard = None;
                None
            }
        }
    }
}

pub(crate) fn s(v: &Value) -> String {
    v.as_str().unwrap_or("").to_string()
}

/// A content block as text; what is not text says what it was.
fn text_of(b: &Value) -> String {
    match b["type"].as_str() {
        Some("text") => s(&b["text"]),
        Some("resource_link") => format!("[{}]", s(&b["uri"])),
        Some("resource") => {
            b["resource"]["text"].as_str().map_or_else(|| format!("[{}]", s(&b["resource"]["uri"])), String::from)
        }
        Some(t) => format!("[{t}]"),
        None => String::new(),
    }
}

fn tool_call(u: &Value) -> ToolCall {
    let content = u["content"].as_array().map_or(vec![], |c| {
        c.iter()
            .map(|c| match c["type"].as_str() {
                Some("content") => text_of(&c["content"]),
                Some("diff") => format!("diff {}", s(&c["path"])),
                Some("terminal") => format!("terminal {}", s(&c["terminalId"])),
                _ => String::new(),
            })
            .collect()
    });
    ToolCall {
        id: s(&u["toolCallId"]),
        name: s(&u["name"]),
        title: s(&u["title"]),
        kind: s(&u["kind"]),
        status: s(&u["status"]),
        input: u.get("rawInput").filter(|v| !v.is_null()).cloned(),
        content,
    }
}

fn update(u: &Value) -> Update {
    let chunk = || text_of(&u["content"]);
    match u["sessionUpdate"].as_str().unwrap_or("") {
        "user_message_chunk" => Update::User(chunk()),
        "agent_message_chunk" => Update::Text(chunk()),
        "agent_thought_chunk" => Update::Thought(chunk()),
        "tool_call" => Update::ToolCall(tool_call(u)),
        "tool_call_update" => Update::ToolCallUpdate(tool_call(u)),
        "plan" => Update::Plan(
            u["entries"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|e| PlanEntry { content: s(&e["content"]), status: s(&e["status"]), priority: s(&e["priority"]) })
                .collect(),
        ),
        "current_mode_update" => Update::Mode(s(&u["currentModeId"])),
        _ => Update::Other(u.clone()),
    }
}

pub(crate) fn error_text(e: &Value) -> String {
    let m = e["message"].as_str().unwrap_or("unknown error");
    match e.get("data").filter(|d| !d.is_null()) {
        Some(d) => format!("{m} ({})", d.as_str().map_or_else(|| d.to_string(), String::from)),
        None => m.to_string(),
    }
}

async fn read(stdout: ChildStdout, rpc: Arc<Rpc>, router: Arc<Router>, state: Arc<DaemonState>) {
    let mut r = BufReader::with_capacity(1 << 16, stdout);
    let mut buf = Vec::new();
    let unreadable = |router: &Router, msg: String| {
        for slot in router.all() {
            slot.send_event(Event::Unreadable(msg.clone()));
        }
    };
    loop {
        match read_line(&mut r, &mut buf, MAX_LINE).await {
            Ok(Line::Eof) | Err(_) => break,
            Ok(Line::TooLong(n)) => {
                unreadable(&router, format!("a line of {n} bytes, over the {MAX_LINE} limit"));
            }
            Ok(Line::Data) => {
                let text = String::from_utf8_lossy(&buf);
                let t = text.trim();
                if t.is_empty() {
                    continue;
                }
                let Ok(v) = serde_json::from_str::<Value>(t) else {
                    unreadable(&router, t.chars().take(200).collect());
                    continue;
                };
                match (v["method"].as_str(), v.get("id").filter(|i| !i.is_null())) {
                    (Some("session/update"), None) => {
                        let sid = v["params"]["sessionId"].as_str().unwrap_or("");
                        let Some(slot) = router.get(sid) else { continue };
                        let u = update(&v["params"]["update"]);
                        if let Update::ToolCall(t) | Update::ToolCallUpdate(t) = &u {
                            let mut calls = slot.calls.lock().unwrap();
                            let mut whole = calls.remove(&t.id).unwrap_or_default();
                            whole.merge(t);
                            if !["completed", "failed"].contains(&t.status.as_str()) {
                                calls.insert(t.id.clone(), whole);
                            }
                        }
                        slot.send_event(Event::Update(u));
                    }
                    (Some(_), None) => {}
                    (Some("session/request_permission"), Some(id)) => {
                        let sid = s(&v["params"]["sessionId"]);
                        if let Some(slot) = router.get(&sid) {
                            permission(id.clone(), &v["params"], &slot, &rpc);
                        } else {
                            let _ = rpc.send(json!({
                                "jsonrpc": "2.0",
                                "id": id,
                                "result": {"outcome": {"outcome": "cancelled"}}
                            }));
                        }
                    }
                    (Some(m), Some(id)) => {
                        let err = json!({"code": -32601, "message": format!("Method not found: {m}")});
                        let _ = rpc.send(json!({"jsonrpc": "2.0", "id": id, "error": err}));
                    }
                    (None, Some(id)) => {
                        if let Some(n) = id.as_u64() {
                            answered(&rpc, &router, n, &v);
                        }
                    }
                    (None, None) => {
                        unreadable(&router, t.chars().take(200).collect());
                    }
                }
            }
        }
        if buf.capacity() > 256 * 1024 {
            buf = Vec::new();
        }
    }
    // Mark the process dead before notifying sessions so an immediate reconnect spawns a fresh process.
    state.mark_dead();
    rpc.pending.lock().unwrap().clear();
    for slot in router.drain() {
        if slot.active_prompt.swap(0, Ordering::SeqCst) != 0 {
            slot.send_event(Event::TurnEnd(Err("the agent exited".into())));
        }
        slot.close_events();
        slot.abort_inflight();
    }
}

/// The answer to our request `n`: its waiter gets the result, and a prompt's answer ends the turn or marks its prompt superseded.
fn answered(rpc: &Rpc, router: &Router, n: u64, v: &Value) {
    let (w, active) = {
        let mut pending = rpc.pending.lock().unwrap();
        let Some(w) = pending.remove(&n) else { return };
        let active = match &w {
            Waiter::Prompt(slot) => {
                let active = slot.active_prompt.compare_exchange(n, 0, Ordering::SeqCst, Ordering::SeqCst).is_ok();
                // Superseded prompts still open end with the turn: a late answer must not mark a boundary in the next one.
                if active {
                    pending.retain(|_, o| !matches!(o, Waiter::Prompt(s) if Arc::ptr_eq(s, slot)));
                }
                active
            }
            _ => false,
        };
        (w, active)
    };
    let res = match v.get("error").filter(|e| !e.is_null()) {
        Some(e) => Err(error_text(e)),
        None => Ok(v.get("result").cloned().unwrap_or(Value::Null)),
    };
    match w {
        Waiter::Once(tx) => {
            let _ = tx.send(res);
        }
        Waiter::NewSession { slot, tx } => {
            if let Ok(r) = &res {
                let sid = s(&r["sessionId"]);
                if !sid.is_empty() {
                    router.insert(sid, slot);
                }
            }
            let _ = tx.send(res);
        }
        Waiter::OrphanSession => {
            if let Ok(r) = res {
                let sid = s(&r["sessionId"]);
                if !sid.is_empty() {
                    let close_id = rpc.id();
                    let _ = rpc.send(json!({
                        "jsonrpc": "2.0",
                        "id": close_id,
                        "method": "session/close",
                        "params": {"sessionId": sid}
                    }));
                }
            }
        }
        Waiter::Prompt(slot) => {
            if let Ok(r) = &res
                && let Some(u) = r.get("usage").filter(|u| !u.is_null())
            {
                slot.send_event(Event::Update(Update::Usage(u.clone())));
            }
            let end = res.map(|r| s(&r["stopReason"]));
            // Only the latest prompt ends the turn; a superseded one marks where the steer took over.
            if !active {
                slot.send_event(Event::Superseded(end));
                return;
            }
            // Calls the turn left open (cancelled, or never given a final status) end with it.
            slot.calls.lock().unwrap().clear();
            slot.send_event(Event::TurnEnd(end));
        }
        Waiter::Turn => {}
    }
}

/// The agent asks to run a tool: the handler decides on a task of its own, which a cancel aborts (and answers).
fn permission(id: Value, p: &Value, slot: &Arc<SessionSlot>, rpc: &Arc<Rpc>) {
    let options = p["options"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|o| PermissionOption { id: s(&o["optionId"]), name: s(&o["name"]), kind: s(&o["kind"]) })
        .collect();
    let asked = tool_call(&p["toolCall"]);
    let mut tool = slot.calls.lock().unwrap().get(&asked.id).cloned().unwrap_or_default();
    tool.merge(&asked);
    let req = PermissionRequest { tool, options };
    let key = id.to_string();
    let (slot2, rpc2, id2, key2) = (slot.clone(), rpc.clone(), id.clone(), key.clone());
    let mut inflight = slot.inflight.lock().unwrap();
    let task = tokio::spawn(async move {
        let outcome = slot2.handler.permission(req).await;
        // Answered here only if a cancel has not answered it already.
        if slot2.inflight.lock().unwrap().remove(&key2).is_none() {
            return;
        }
        let o = match outcome {
            Outcome::Selected(opt) => json!({"outcome": "selected", "optionId": opt}),
            Outcome::Cancelled => json!({"outcome": "cancelled"}),
        };
        let _ = rpc2.send(json!({"jsonrpc": "2.0", "id": id2, "result": {"outcome": o}}));
    });
    inflight.insert(key, (id, task.abort_handle(), json!({"outcome": {"outcome": "cancelled"}})));
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A folder's slot leaves the pool once its idle process exits.
    #[tokio::test]
    async fn pool_forgets_idle_folders() {
        let dir = std::env::temp_dir().join(format!("seimei-acp-unit-{}-forget", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let program = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../tests/fakes/acp.py");
        let env = vec![("FAKE_ACP_DIR".into(), dir.display().to_string()), ("FAKE_ACP_MUX".into(), "1".into())];
        let opts = Options { program, cwd: dir.clone(), env, ..Options::default() };
        let pool = Pool::new().with_idle(Some(Duration::from_millis(100)));
        let mut c = pool.connect(opts, Arc::new(Quiet)).await.unwrap();
        assert_eq!(pool.inner.slots.lock().unwrap().len(), 1);
        c.close().await;
        tokio::time::sleep(Duration::from_millis(500)).await;
        assert!(pool.inner.slots.lock().unwrap().is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn mcp_server_http_and_stdio_json_formats() {
        let http = McpServer::Http {
            name: "queue".into(),
            url: "http://127.0.0.1:8417/_mcp/queue".into(),
            headers: vec![("Authorization".into(), "Bearer tok123".into())],
        };
        assert_eq!(
            http.to_json(),
            json!({
                "type": "http",
                "name": "queue",
                "url": "http://127.0.0.1:8417/_mcp/queue",
                "headers": [{"name": "Authorization", "value": "Bearer tok123"}]
            })
        );
        let stdio = McpServer::Stdio {
            name: "queue".into(),
            command: "/usr/bin/seimei".into(),
            args: vec!["plugin".into(), "queue".into()],
            env: vec![("SEIMEI_TOKEN".into(), "tok123".into())],
        };
        assert_eq!(
            stdio.to_json(),
            json!({
                "name": "queue",
                "command": "/usr/bin/seimei",
                "args": ["plugin", "queue"],
                "env": [{"name": "SEIMEI_TOKEN", "value": "tok123"}]
            })
        );
    }

    #[test]
    fn supports_http_mcp_checks_agent_capabilities() {
        assert!(supports_http_mcp_init(&json!({"agentCapabilities": {"mcpCapabilities": {"http": true}}})));
        assert!(!supports_http_mcp_init(&json!({"agentCapabilities": {"mcpCapabilities": {"http": false}}})));
        assert!(!supports_http_mcp_init(&json!({"agentCapabilities": {}})));
    }

    #[test]
    fn supports_steer_checks_name_and_meta_capability() {
        // Antigravity ACP Server by name.
        assert!(supports_steer_init(&json!({"agentInfo": {"name": "Antigravity ACP Server"}, "agentCapabilities": {}})));
        // Explicit capability via agentCapabilities._meta.steer == true.
        assert!(supports_steer_init(&json!({"agentInfo": {"name": "vibe-ptc-acp"}, "agentCapabilities": {"_meta": {"steer": true}}})));
        // No steer capability.
        assert!(!supports_steer_init(&json!({"agentInfo": {"name": "fake-acp"}, "agentCapabilities": {}})));
        // _meta.steer explicitly false.
        assert!(!supports_steer_init(&json!({"agentInfo": {"name": "vibe-ptc-acp"}, "agentCapabilities": {"_meta": {"steer": false}}})));
        // _meta present but steer missing.
        assert!(!supports_steer_init(&json!({"agentInfo": {"name": "vibe-ptc-acp"}, "agentCapabilities": {"_meta": {}}})));
    }

    #[test]
    fn daemon_key_normalizes_env_and_ignores_session_fields() {
        let a = Options {
            program: "agy".into(),
            args: vec!["acp".into()],
            cwd: PathBuf::from("/tmp/a"),
            env: vec![("B".into(), "2".into()), ("A".into(), "1".into()), ("B".into(), "3".into())],
            env_remove: vec!["Z".into(), "A".into(), "Z".into()],
            model: Some("m1".into()),
            load: Some("s1".into()),
            ..Options::default()
        };
        let b = Options {
            program: "agy".into(),
            args: vec!["acp".into()],
            cwd: PathBuf::from("/tmp/a"),
            env: vec![("A".into(), "1".into()), ("B".into(), "3".into())],
            env_remove: vec!["A".into(), "Z".into()],
            model: Some("m2".into()),
            load: None,
            ..Options::default()
        };
        assert_eq!(DaemonKey::from_opts(&a), DaemonKey::from_opts(&b));
        let elsewhere = Options { cwd: PathBuf::from("/tmp/b"), ..b.clone() };
        assert_ne!(DaemonKey::from_opts(&a), DaemonKey::from_opts(&elsewhere));
        let c = Options { args: vec!["acp".into(), "--flag".into()], ..b };
        assert_ne!(DaemonKey::from_opts(&a), DaemonKey::from_opts(&c));
    }

    #[test]
    fn supports_multiplex_requires_close_capability_and_no_opt_out() {
        let with_close = json!({"agentCapabilities": {"sessionCapabilities": {"close": {}}}});
        let without_close = json!({"agentCapabilities": {"sessionCapabilities": {"resume": {}}}});
        let opts = Options { program: "agy".into(), args: vec!["acp".into()], ..Options::default() };
        assert!(supports_multiplex(&with_close, &opts));
        assert!(!supports_multiplex(&without_close, &opts));
        let opt_out =
            Options { args: vec!["acp".into(), "--process-per-session".into()], ..opts };
        assert!(!supports_multiplex(&with_close, &opt_out));
    }

    struct Quiet;
    impl Handler for Quiet {}

    /// A prompt as `Client::prompt` registers it: the slot's latest.
    fn begin(rpc: &Rpc, slot: &Arc<SessionSlot>) -> u64 {
        let n = rpc.id();
        rpc.pending.lock().unwrap().insert(n, Waiter::Prompt(slot.clone()));
        slot.active_prompt.store(n, Ordering::SeqCst);
        n
    }

    fn events(rx: &mut mpsc::UnboundedReceiver<Event>) -> Vec<Event> {
        std::iter::from_fn(|| rx.try_recv().ok()).collect()
    }

    #[test]
    fn superseded_prompts_mark_a_boundary_and_only_the_latest_ends_the_turn() {
        let (rpc, _out) = Rpc::detached();
        let router = Router::default();
        let (tx, mut rx) = mpsc::unbounded_channel();
        let slot = Arc::new(SessionSlot::new(tx, Arc::new(Quiet)));
        let end = |stop: &str| json!({"result": {"stopReason": stop}});

        // Two steers in a row: each superseded prompt's answer is a boundary, in order, with its usage first.
        let first = begin(&rpc, &slot);
        let second = begin(&rpc, &slot);
        let third = begin(&rpc, &slot);
        answered(&rpc, &router, first, &json!({"result": {"stopReason": "end_turn", "usage": {"inputTokens": 7}}}));
        answered(&rpc, &router, second, &json!({"error": {"code": -32603, "message": "boom"}}));
        assert_eq!(
            events(&mut rx),
            [
                Event::Update(Update::Usage(json!({"inputTokens": 7}))),
                Event::Superseded(Ok("end_turn".into())),
                Event::Superseded(Err("boom".into())),
            ]
        );
        answered(&rpc, &router, third, &end("end_turn"));
        assert_eq!(events(&mut rx), [Event::TurnEnd(Ok("end_turn".into()))]);
        assert_eq!(slot.active_prompt.load(Ordering::SeqCst), 0);

        // The turn ends before a superseded prompt answers: its late answer marks nothing in the next turn.
        let old = begin(&rpc, &slot);
        let latest = begin(&rpc, &slot);
        answered(&rpc, &router, latest, &end("cancelled"));
        assert_eq!(events(&mut rx), [Event::TurnEnd(Ok("cancelled".into()))]);
        assert!(rpc.pending.lock().unwrap().is_empty());
        let next = begin(&rpc, &slot);
        answered(&rpc, &router, old, &end("cancelled"));
        assert_eq!(events(&mut rx), []);
        answered(&rpc, &router, next, &end("end_turn"));
        assert_eq!(events(&mut rx), [Event::TurnEnd(Ok("end_turn".into()))]);
    }

    #[test]
    fn a_turn_end_leaves_other_sessions_prompts_open() {
        let (rpc, _out) = Rpc::detached();
        let router = Router::default();
        let (tx_a, mut rx_a) = mpsc::unbounded_channel();
        let (tx_b, mut rx_b) = mpsc::unbounded_channel();
        let a = Arc::new(SessionSlot::new(tx_a, Arc::new(Quiet)));
        let b = Arc::new(SessionSlot::new(tx_b, Arc::new(Quiet)));
        let (pa, pb) = (begin(&rpc, &a), begin(&rpc, &b));
        answered(&rpc, &router, pa, &json!({"result": {"stopReason": "end_turn"}}));
        assert_eq!(events(&mut rx_a), [Event::TurnEnd(Ok("end_turn".into()))]);
        answered(&rpc, &router, pb, &json!({"result": {"stopReason": "end_turn"}}));
        assert_eq!(events(&mut rx_b), [Event::TurnEnd(Ok("end_turn".into()))]);
    }

    #[test]
    fn orphan_session_waiter_sends_session_close_on_late_reply() {
        let (rpc, mut out) = Rpc::detached();
        let router = Router::default();
        let n = rpc.id();
        rpc.pending.lock().unwrap().insert(n, Waiter::OrphanSession);
        answered(&rpc, &router, n, &json!({"result": {"sessionId": "late-sess-1"}}));
        let sent = out.try_recv().expect("expected session/close for late orphan session");
        let msg: Value = serde_json::from_str(&sent).unwrap();
        assert_eq!(msg["method"], "session/close");
        assert_eq!(msg["params"]["sessionId"], "late-sess-1");
        assert!(router.get("late-sess-1").is_none());
    }

    #[tokio::test]
    async fn pool_replaces_wedged_shared_daemon_after_session_new_timeout() {
        let dir = std::env::temp_dir().join(format!("seimei-acp-wedge-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let flag = dir.join("wedged-once");
        let script = dir.join("fake-wedge.py");
        std::fs::write(
            &script,
            r#"import json, os, sys, time
flag = sys.argv[1]
wedged = False
for line in sys.stdin:
    msg = json.loads(line)
    m = msg.get("method")
    i = msg.get("id")
    if m == "initialize":
        resp = {"jsonrpc": "2.0", "id": i, "result": {"protocolVersion": 1, "agentCapabilities": {"sessionCapabilities": {"close": {}}}}}
        print(json.dumps(resp), flush=True)
    elif m == "session/new":
        if not os.path.exists(flag):
            open(flag, "w").close()
            wedged = True
            # First session succeeds, then daemon wedges on the second session/new.
            print(json.dumps({"jsonrpc": "2.0", "id": i, "result": {"sessionId": "s1"}}), flush=True)
        elif wedged:
            time.sleep(10)
        else:
            print(json.dumps({"jsonrpc": "2.0", "id": i, "result": {"sessionId": "s2"}}), flush=True)
    elif m == "session/close":
        print(json.dumps({"jsonrpc": "2.0", "id": i, "result": {}}), flush=True)
"#,
        )
        .unwrap();
        let pool = Pool::new().with_idle(None).with_request_timeout(Duration::from_millis(250));
        let opts = Options {
            program: "python3".into(),
            args: vec!["-u".into(), script.display().to_string(), flag.display().to_string()],
            cwd: dir.clone(),
            ..Options::default()
        };
        let mut first = pool.connect(opts.clone(), Arc::new(Quiet)).await.unwrap();
        assert_eq!(first.session_id, "s1");
        first.close().await;
        // Second connect hits the wedged daemon (times out in 250ms), evicts it, and succeeds on a fresh daemon.
        let mut second = pool.connect(opts, Arc::new(Quiet)).await.unwrap();
        assert_eq!(second.session_id, "s2");
        second.close().await;
        pool.close_all().await;
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn pool_close_all_rejects_new_connects() {
        let dir = std::env::temp_dir().join(format!("seimei-acp-closing-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let pool = Pool::new();
        pool.close_all().await;
        let opts = Options { program: "true".into(), cwd: dir.clone(), ..Options::default() };
        assert!(matches!(pool.connect(opts, Arc::new(Quiet)).await, Err(Error::Closed)));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn resolves_model_from_config_options() {
        let session = json!({
            "configOptions": [{
                "id": "model",
                "category": "model",
                "type": "select",
                "currentValue": "[\"fortytwo\",\"deepseek/deepseek-v4.1-flash-1214\"]",
                "options": [{
                    "group": "fortytwo",
                    "name": "Fortytwo",
                    "options": [
                        {"value": "[\"fortytwo\",\"deepseek/deepseek-v4.1-flash-1214\"]", "name": "DeepSeek V4.1 Flash"},
                        {"value": "[\"fortytwo\",\"fortytwo/laser-blue\"]", "name": "Fortytwo Laser Blue"}
                    ]
                }]
            }]
        });
        assert_eq!(current_config_model(&session).as_deref(), Some("deepseek/deepseek-v4.1-flash-1214"));
        assert_eq!(
            resolve_config_model(&session, "fortytwo/laser-blue"),
            Some((
                "model".into(),
                "[\"fortytwo\",\"fortytwo/laser-blue\"]".into(),
                Some("[\"fortytwo\",\"deepseek/deepseek-v4.1-flash-1214\"]".into()),
            ))
        );
        assert_eq!(resolve_config_model(&session, "missing/model"), None);
        assert_eq!(
            available_config_models(&session),
            vec!["deepseek/deepseek-v4.1-flash-1214", "fortytwo/laser-blue"]
        );
        let models_session = json!({
            "models": {
                "currentModelId": "m-a",
                "availableModels": [{"modelId": "m-a"}, {"modelId": "m-b"}]
            }
        });
        assert_eq!(available_config_models(&models_session), vec!["m-a", "m-b"]);
    }
}
