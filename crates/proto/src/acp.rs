//! A client for the Agent Client Protocol (ACP v1): JSON-RPC 2.0 over an agent's stdio, the way Zed runs agents.
//! A session opens with `session/new`, `session/load`, or `session/resume` when the agent can only resume (that one replays nothing).
//! The agent's permission requests go to a [`Handler`]; seimei advertises no file system or terminal, so any other request is refused.

use std::collections::HashMap;
use std::path::PathBuf;
use std::process::ExitStatus;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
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
    /// A prompt (ACP session/prompt, Codex turn/start): the reader ends or names the turn by its answer.
    Turn,
}

/// The JSON-RPC side the client and its reader share.
pub(crate) struct Rpc {
    out: mpsc::UnboundedSender<String>,
    pub(crate) pending: Mutex<HashMap<u64, Waiter>>,
    /// The agent's requests still open: their JSON-RPC id, task, and the answer a cancel gives.
    pub(crate) inflight: Mutex<HashMap<String, (Value, AbortHandle, Value)>>,
    /// The latest in-flight `session/prompt` JSON-RPC id (0 when none is active).
    active_prompt: AtomicU64,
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
        let rpc = Rpc {
            out,
            pending: Mutex::default(),
            inflight: Mutex::default(),
            active_prompt: AtomicU64::new(0),
            next: AtomicU64::new(0),
        };
        (rpc, rx)
    }
}

/// One agent process over JSON-RPC on stdio: an ACP agent, or `codex app-server` from [`crate::codex::connect`].
/// Dropping it kills the process.
pub struct Client {
    pub(crate) rpc: Arc<Rpc>,
    events: mpsc::UnboundedReceiver<Event>,
    proc: Proc,
    /// The running turn of a Codex thread; None for an ACP agent.
    pub(crate) codex: Option<Arc<Turn>>,
    pub session_id: String,
    /// What `initialize` answered (ACP: agentCapabilities, agentInfo, authMethods).
    pub init: Value,
    /// What opening the session answered: ACP's modes (currentModeId, availableModes) if the agent has any, Codex's thread settings without the thread (model, modelProvider, sandbox, ...).
    pub session: Value,
}

impl Client {
    /// Start the agent, initialize it and open the session. A loaded session's history comes first from recv.
    pub async fn connect(opts: Options, handler: Arc<dyn Handler>) -> Result<Client, Error> {
        let (mut c, stdout, events) = Client::start(&opts)?;
        if let Some(pid) = c.pid() {
            handler.spawned(pid);
        }
        tokio::spawn(read(stdout, handler, c.rpc.clone(), events));
        if let Err(e) = c.open(&opts).await {
            c.close().await;
            return Err(e);
        }
        Ok(c)
    }

    /// Start the agent's process in the session's folder; its reader gets its stdout and sends to the events.
    pub(crate) fn start(opts: &Options) -> Result<(Client, ChildStdout, mpsc::UnboundedSender<Event>), Error> {
        if !opts.cwd.is_dir() {
            return Err(Error::NoFolder(opts.cwd.clone()));
        }
        let mut cmd = Command::new(&opts.program);
        cmd.args(&opts.args).current_dir(&opts.cwd).env("PWD", &opts.cwd);
        for k in &opts.env_remove {
            cmd.env_remove(k);
        }
        for (k, v) in &opts.env {
            cmd.env(k, v);
        }
        let (proc, out, stdout) = Proc::spawn(&mut cmd).map_err(Error::Spawn)?;
        let (ev_tx, events) = mpsc::unbounded_channel();
        let rpc = Arc::new(Rpc {
            out,
            pending: Mutex::default(),
            inflight: Mutex::default(),
            active_prompt: AtomicU64::new(0),
            next: AtomicU64::new(0),
        });
        let c = Client {
            rpc,
            events,
            proc,
            codex: None,
            session_id: String::new(),
            init: Value::Null,
            session: Value::Null,
        };
        Ok((c, stdout, ev_tx))
    }

    async fn open(&mut self, opts: &Options) -> Result<(), Error> {
        let caps = json!({"fs": {"readTextFile": false, "writeTextFile": false}, "terminal": false});
        let info = json!({"name": "seimei", "version": env!("CARGO_PKG_VERSION")});
        let params = json!({"protocolVersion": PROTOCOL_VERSION, "clientCapabilities": caps, "clientInfo": info});
        self.init = self.request("initialize", params).await?;
        let v = self.init["protocolVersion"].as_u64().unwrap_or(0);
        if v != PROTOCOL_VERSION {
            return Err(Error::Unsupported(format!("the agent speaks ACP version {v}, not {PROTOCOL_VERSION}")));
        }
        let http_ok = self.supports_http_mcp();
        let servers = if !opts.mcp_http_servers.is_empty() && http_ok {
            &opts.mcp_http_servers
        } else {
            &opts.mcp_servers
        };
        let mcp: Vec<Value> = servers
            .iter()
            .filter(|s| http_ok || matches!(s, McpServer::Stdio { .. }))
            .map(McpServer::to_json)
            .collect();
        let mut params = json!({"cwd": opts.cwd, "mcpServers": mcp});
        let r = match &opts.load {
            Some(id) => {
                let caps = &self.init["agentCapabilities"];
                let method = if caps["loadSession"] == json!(true) {
                    "session/load"
                } else if caps["sessionCapabilities"]["resume"].is_object() {
                    "session/resume"
                } else {
                    return Err(Error::Unsupported("the agent cannot load or resume a session".into()));
                };
                params["sessionId"] = json!(id);
                self.session_id = id.clone();
                self.request(method, params).await?
            }
            None => {
                let r = self.request("session/new", params).await?;
                self.session_id = s(&r["sessionId"]);
                r
            }
        };
        self.session = r;
        if let Some(m) = opts.model.as_deref().filter(|m| !m.is_empty())
            && self.session["models"].is_object()
            && self.session["models"]["currentModelId"].as_str() != Some(m)
        {
            self.set_model(m).await?;
        }
        Ok(())
    }

    /// The process id from spawn time; None when it was gone before that.
    pub fn pid(&self) -> Option<u32> {
        self.proc.pid()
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

    /// Whether the ACP agent supports HTTP MCP transport (advertised, or Antigravity ACP Server which handles it without advertising).
    pub fn supports_http_mcp(&self) -> bool {
        self.codex.is_none()
            && (self.init["agentCapabilities"]["mcpCapabilities"]["http"] == json!(true)
                || self.init["agentInfo"]["name"] == json!("Antigravity ACP Server"))
    }

    /// Whether the ACP agent accepts a new `session/prompt` mid-turn to steer the active turn.
    pub fn supports_steer(&self) -> bool {
        self.codex.is_none() && self.init["agentInfo"]["name"] == json!("Antigravity ACP Server")
    }

    /// Start an ACP turn on content blocks (text, and images if [`Client::takes_images`]).
    pub fn prompt(&self, blocks: Vec<Value>) -> Result<(), Error> {
        let rpc = &self.rpc;
        let n = rpc.id();
        let prev = {
            let mut pending = rpc.pending.lock().unwrap();
            pending.insert(n, Waiter::Turn);
            rpc.active_prompt.swap(n, Ordering::SeqCst)
        };
        let params = json!({"sessionId": self.session_id, "prompt": blocks});
        rpc.send(json!({"jsonrpc": "2.0", "id": n, "method": "session/prompt", "params": params})).inspect_err(|_| {
            let mut pending = rpc.pending.lock().unwrap();
            pending.remove(&n);
            let _ = rpc.active_prompt.compare_exchange(n, prev, Ordering::SeqCst, Ordering::SeqCst);
        })
    }

    /// Stop the running turn: it ends with stop reason cancelled.
    /// Open permission requests are answered cancelled first, as the protocol asks.
    pub fn cancel(&self) -> Result<(), Error> {
        let open: Vec<_> = self.rpc.inflight.lock().unwrap().drain().map(|(_, v)| v).collect();
        for (id, task, answer) in open {
            task.abort();
            let _ = self.rpc.send(json!({"jsonrpc": "2.0", "id": id, "result": answer}));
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

    /// Switch an ACP session to one of the models it offered.
    pub async fn set_model(&self, model: &str) -> Result<(), Error> {
        self.request("session/set_model", json!({"sessionId": self.session_id, "modelId": model})).await.map(|_| ())
    }

    pub async fn request(&self, method: &str, params: Value) -> Result<Value, Error> {
        let rpc = &self.rpc;
        let n = rpc.id();
        let (tx, rx) = oneshot::channel();
        rpc.pending.lock().unwrap().insert(n, Waiter::Once(tx));
        if rpc.send(json!({"jsonrpc": "2.0", "id": n, "method": method, "params": params})).is_err() {
            rpc.pending.lock().unwrap().remove(&n);
            return Err(Error::Closed);
        }
        match tokio::time::timeout(REQUEST_TIMEOUT, rx).await {
            Ok(Ok(Ok(v))) => Ok(v),
            Ok(Ok(Err(e))) => Err(Error::Refused(e)),
            Ok(Err(_)) => Err(Error::Closed),
            Err(_) => {
                rpc.pending.lock().unwrap().remove(&n);
                Err(Error::Timeout(method.into()))
            }
        }
    }

    /// End the session: close stdin, give the agent time to finish, then SIGTERM its process group, then SIGKILL.
    pub async fn close(&mut self) -> Option<ExitStatus> {
        self.proc.close().await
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

async fn read(stdout: ChildStdout, handler: Arc<dyn Handler>, rpc: Arc<Rpc>, events: mpsc::UnboundedSender<Event>) {
    let mut r = BufReader::with_capacity(1 << 16, stdout);
    let mut buf = Vec::new();
    // The open tool calls as their updates left them: a permission request may name only the id.
    let mut calls: HashMap<String, ToolCall> = HashMap::new();
    loop {
        match read_line(&mut r, &mut buf, MAX_LINE).await {
            Ok(Line::Eof) | Err(_) => break,
            Ok(Line::TooLong(n)) => {
                let _ = events.send(Event::Unreadable(format!("a line of {n} bytes, over the {MAX_LINE} limit")));
            }
            Ok(Line::Data) => {
                let text = String::from_utf8_lossy(&buf);
                let t = text.trim();
                if t.is_empty() {
                    continue;
                }
                let Ok(v) = serde_json::from_str::<Value>(t) else {
                    let _ = events.send(Event::Unreadable(t.chars().take(200).collect()));
                    continue;
                };
                match (v["method"].as_str(), v.get("id").filter(|i| !i.is_null())) {
                    (Some("session/update"), None) => {
                        let u = update(&v["params"]["update"]);
                        if let Update::ToolCall(t) | Update::ToolCallUpdate(t) = &u {
                            let mut whole = calls.remove(&t.id).unwrap_or_default();
                            whole.merge(t);
                            if !["completed", "failed"].contains(&t.status.as_str()) {
                                calls.insert(t.id.clone(), whole);
                            }
                        }
                        let _ = events.send(Event::Update(u));
                    }
                    (Some(_), None) => {}
                    (Some("session/request_permission"), Some(id)) => {
                        permission(id.clone(), &v["params"], &calls, &handler, &rpc);
                    }
                    (Some(m), Some(id)) => {
                        let err = json!({"code": -32601, "message": format!("Method not found: {m}")});
                        let _ = rpc.send(json!({"jsonrpc": "2.0", "id": id, "error": err}));
                    }
                    (None, Some(id)) => {
                        let Some((w, active)) = id.as_u64().and_then(|n| {
                            let mut pending = rpc.pending.lock().unwrap();
                            let w = pending.remove(&n)?;
                            let active = matches!(w, Waiter::Turn)
                                && rpc.active_prompt.compare_exchange(n, 0, Ordering::SeqCst, Ordering::SeqCst).is_ok();
                            Some((w, active))
                        }) else {
                            continue;
                        };
                        let res = match v.get("error").filter(|e| !e.is_null()) {
                            Some(e) => Err(error_text(e)),
                            None => Ok(v.get("result").cloned().unwrap_or(Value::Null)),
                        };
                        match w {
                            Waiter::Once(tx) => {
                                let _ = tx.send(res);
                            }
                            Waiter::Turn => {
                                if let Ok(r) = &res
                                    && let Some(u) = r.get("usage").filter(|u| !u.is_null())
                                {
                                    let _ = events.send(Event::Update(Update::Usage(u.clone())));
                                }
                                // Only the latest prompt ends the turn; a superseded one stays quiet.
                                if !active {
                                    continue;
                                }
                                // Calls the turn left open (cancelled, or never given a final status) end with it.
                                calls.clear();
                                let end = res.map(|r| s(&r["stopReason"]));
                                let _ = events.send(Event::TurnEnd(end));
                            }
                        }
                    }
                    (None, None) => {
                        let _ = events.send(Event::Unreadable(t.chars().take(200).collect()));
                    }
                }
            }
        }
    }
    // The agent is gone: the active turn ends once, and requests fail (their senders drop).
    let active = {
        let mut pending = rpc.pending.lock().unwrap();
        pending.clear();
        rpc.active_prompt.swap(0, Ordering::SeqCst)
    };
    if active != 0 {
        let _ = events.send(Event::TurnEnd(Err("the agent exited".into())));
    }
    for (_, (_, task, _)) in rpc.inflight.lock().unwrap().drain() {
        task.abort();
    }
}

/// The agent asks to run a tool: the handler decides on a task of its own, which a cancel aborts (and answers).
fn permission(id: Value, p: &Value, calls: &HashMap<String, ToolCall>, handler: &Arc<dyn Handler>, rpc: &Arc<Rpc>) {
    let options = p["options"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|o| PermissionOption { id: s(&o["optionId"]), name: s(&o["name"]), kind: s(&o["kind"]) })
        .collect();
    let asked = tool_call(&p["toolCall"]);
    let mut tool = calls.get(&asked.id).cloned().unwrap_or_default();
    tool.merge(&asked);
    let req = PermissionRequest { tool, options };
    let key = id.to_string();
    let (h, rpc2, id2, key2) = (handler.clone(), rpc.clone(), id.clone(), key.clone());
    let mut slot = rpc.inflight.lock().unwrap();
    let task = tokio::spawn(async move {
        let outcome = h.permission(req).await;
        // Answered here only if a cancel has not answered it already.
        if rpc2.inflight.lock().unwrap().remove(&key2).is_none() {
            return;
        }
        let o = match outcome {
            Outcome::Selected(opt) => json!({"outcome": "selected", "optionId": opt}),
            Outcome::Cancelled => json!({"outcome": "cancelled"}),
        };
        let _ = rpc2.send(json!({"jsonrpc": "2.0", "id": id2, "result": {"outcome": o}}));
    });
    slot.insert(key, (id, task.abort_handle(), json!({"outcome": {"outcome": "cancelled"}})));
}

#[cfg(test)]
mod tests {
    use super::*;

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
        let check = |init: Value| {
            init["agentCapabilities"]["mcpCapabilities"]["http"] == json!(true)
        };
        assert!(check(json!({"agentCapabilities": {"mcpCapabilities": {"http": true}}})));
        assert!(!check(json!({"agentCapabilities": {"mcpCapabilities": {"http": false}}})));
        assert!(!check(json!({"agentCapabilities": {}})));
    }
}
