//! A client for the Agent Client Protocol (ACP v1): JSON-RPC 2.0 over stdio, one process per session.

use std::collections::HashMap;
use std::path::PathBuf;
use std::process::ExitStatus;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::{Value, json};
use tokio::process::ChildStdout;
use tokio::sync::mpsc;

use crate::client::BoxFuture;
use crate::codex::Turn;
use crate::proc::Proc;
use crate::rpc::{Frame, MAX_LINE, Rpc, Waiter, read_json_lines, response_result, s, short};

pub const PROTOCOL_VERSION: u64 = 1;
const REQUEST_TIMEOUT: Duration = Duration::from_secs(60);

#[derive(Debug)]
pub enum Error {
    Spawn(std::io::Error),
    NoFolder(PathBuf),
    Closed,
    Timeout(String),
    Refused(String),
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

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum McpServer {
    Stdio { name: String, command: String, args: Vec<String>, env: Vec<(String, String)> },
    Http { name: String, url: String, headers: Vec<(String, String)> },
}
impl McpServer {
    pub fn to_json(&self) -> Value {
        let kv =
            |pairs: &[(String, String)]| pairs.iter().map(|(k, v)| json!({"name": k, "value": v})).collect::<Vec<_>>();
        match self {
            McpServer::Stdio { name, command, args, env } => {
                json!({"name": name, "command": command, "args": args, "env": kv(env)})
            }
            McpServer::Http { name, url, headers } => {
                json!({"type": "http", "name": name, "url": url, "headers": kv(headers)})
            }
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct Options {
    pub program: PathBuf,
    pub args: Vec<String>,
    pub cwd: PathBuf,
    pub env: Vec<(String, String)>,
    pub env_remove: Vec<String>,
    pub mcp_servers: Vec<McpServer>,
    pub mcp_http_servers: Vec<McpServer>,
    pub load: Option<String>,
    pub model: Option<String>,
    pub instructions: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct ToolCall {
    pub id: String,
    pub name: String,
    pub title: String,
    pub kind: String,
    pub status: String,
    pub input: Option<Value>,
    pub content: Vec<String>,
}
impl ToolCall {
    pub(crate) fn merge(&mut self, u: &ToolCall) {
        self.id.clone_from(&u.id);
        for (m, t) in [
            (&mut self.name, &u.name),
            (&mut self.title, &u.title),
            (&mut self.kind, &u.kind),
            (&mut self.status, &u.status),
        ] {
            if !t.is_empty() {
                m.clone_from(t);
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
    pub status: String,
    pub priority: String,
}
#[derive(Clone, Debug, PartialEq)]
pub enum Update {
    User(String),
    Text(String),
    Thought(String),
    ToolCall(ToolCall),
    ToolCallUpdate(ToolCall),
    Plan(Vec<PlanEntry>),
    Mode(String),
    Compacted,
    Usage(Value),
    RateLimits(Value),
    Other(Value),
}
#[derive(Clone, Debug, PartialEq)]
pub enum Event {
    Update(Update),
    TurnEnd(Result<String, String>),
    Superseded(Result<String, String>),
    Unreadable(String),
}
#[derive(Clone, Debug, PartialEq)]
pub struct PermissionOption {
    pub id: String,
    pub name: String,
    pub kind: String,
}
#[derive(Clone, Debug)]
pub struct PermissionRequest {
    pub tool: ToolCall,
    pub options: Vec<PermissionOption>,
}
#[derive(Clone, Debug, PartialEq)]
pub enum Outcome {
    Selected(String),
    Cancelled,
}
#[derive(Clone, Debug, PartialEq)]
pub struct Question {
    pub id: String,
    pub header: String,
    pub question: String,
    pub options: Vec<(String, String)>,
}

pub trait Handler: Send + Sync + 'static {
    fn permission(&self, _req: PermissionRequest) -> BoxFuture<Outcome> {
        Box::pin(async { Outcome::Cancelled })
    }
    fn questions(&self, _qs: Vec<Question>) -> BoxFuture<HashMap<String, Vec<String>>> {
        Box::pin(async { HashMap::new() })
    }
    fn spawned(&self, _pid: u32) {}
}

#[derive(Default)]
pub struct Pool;
impl Pool {
    pub fn new() -> Self {
        Self
    }
    pub async fn connect(&self, opts: Options, handler: Arc<dyn Handler>) -> Result<Client, Error> {
        Client::connect(opts, handler).await
    }
    pub async fn close_all(&self) {}
}

pub(crate) struct SessionState {
    events: mpsc::UnboundedSender<Event>,
    handler: Arc<dyn Handler>,
    active_prompt: AtomicU64,
    calls: Mutex<HashMap<String, ToolCall>>,
}
pub(crate) enum Backend {
    Acp(Arc<SessionState>),
    Codex(Arc<Turn>),
}

pub struct Client {
    pub(crate) rpc: Arc<Rpc>,
    pub(crate) backend: Backend,
    events: mpsc::UnboundedReceiver<Event>,
    proc: Proc,
    pub session_id: String,
    pub init: Value,
    pub session: Value,
    uses_http_mcp: bool,
}

fn supports_http_mcp_init(init: &Value) -> bool {
    init["agentCapabilities"]["mcpCapabilities"]["http"] == json!(true)
        || init["agentInfo"]["name"] == json!("Antigravity ACP Server")
}
fn supports_steer_init(init: &Value) -> bool {
    init["agentInfo"]["name"] == json!("Antigravity ACP Server")
        || init["agentCapabilities"]["_meta"]["steer"] == json!(true)
}
type Spawned = (Proc, Arc<Rpc>, ChildStdout, mpsc::UnboundedSender<Event>, mpsc::UnboundedReceiver<Event>);

impl Client {
    pub async fn connect(opts: Options, handler: Arc<dyn Handler>) -> Result<Client, Error> {
        let (proc, rpc, stdout, ev_tx, events) = Self::spawn(&opts, &*handler)?;
        let state = Arc::new(SessionState {
            events: ev_tx,
            handler,
            active_prompt: AtomicU64::new(0),
            calls: Mutex::default(),
        });
        tokio::spawn(read(stdout, rpc.clone(), state.clone()));
        let mut client = Client {
            rpc,
            backend: Backend::Acp(state),
            events,
            proc,
            session_id: String::new(),
            init: Value::Null,
            session: Value::Null,
            uses_http_mcp: false,
        };
        if let Err(e) = open_acp(&mut client, &opts).await {
            client.close().await;
            return Err(e);
        }
        Ok(client)
    }

    pub(crate) fn start_codex(
        opts: &Options,
        handler: &dyn Handler,
        turn: Arc<Turn>,
    ) -> Result<(Client, ChildStdout, mpsc::UnboundedSender<Event>), Error> {
        let (proc, rpc, stdout, ev_tx, events) = Self::spawn(opts, handler)?;
        Ok((
            Client {
                rpc,
                backend: Backend::Codex(turn),
                events,
                proc,
                session_id: String::new(),
                init: Value::Null,
                session: Value::Null,
                uses_http_mcp: false,
            },
            stdout,
            ev_tx,
        ))
    }

    fn spawn(opts: &Options, handler: &dyn Handler) -> Result<Spawned, Error> {
        if !opts.cwd.is_dir() {
            return Err(Error::NoFolder(opts.cwd.clone()));
        }
        let (proc, out, stdout) =
            Proc::spawn_cmd(&opts.program, &opts.args, Some(&opts.cwd), &opts.env_remove, &opts.env, &[], &[])
                .map_err(Error::Spawn)?;
        if let Some(pid) = proc.pid() {
            handler.spawned(pid);
        }
        let (ev_tx, events) = mpsc::unbounded_channel();
        Ok((proc, Rpc::new(out), stdout, ev_tx, events))
    }

    fn is_codex(&self) -> bool {
        matches!(self.backend, Backend::Codex(_))
    }
    pub fn pid(&self) -> Option<u32> {
        self.proc.pid()
    }
    pub async fn recv(&mut self) -> Option<Event> {
        self.events.recv().await
    }
    pub fn drain(&mut self) {
        while self.events.try_recv().is_ok() {}
    }
    pub fn uses_http_mcp(&self) -> bool {
        self.uses_http_mcp
    }
    pub async fn evict_daemon(&mut self) {
        let _ = self.close().await;
    }
    pub fn resumes(&self) -> bool {
        let c = &self.init["agentCapabilities"];
        self.is_codex() || c["loadSession"] == json!(true) || c["sessionCapabilities"]["resume"].is_object()
    }
    pub fn takes_images(&self) -> bool {
        !self.is_codex() && self.init["agentCapabilities"]["promptCapabilities"]["image"] == json!(true)
    }
    pub fn takes_audio(&self) -> bool {
        !self.is_codex() && self.init["agentCapabilities"]["promptCapabilities"]["audio"] == json!(true)
    }
    pub fn supports_steer(&self) -> bool {
        !self.is_codex() && supports_steer_init(&self.init)
    }
    pub async fn request(&self, method: &str, params: Value) -> Result<Value, Error> {
        self.rpc.request(method, params, REQUEST_TIMEOUT).await
    }
    pub async fn set_mode(&self, mode: &str) -> Result<(), Error> {
        self.request("session/set_mode", json!({"sessionId": self.session_id, "modeId": mode})).await.map(|_| ())
    }
    pub async fn set_config_option(&self, config_id: &str, value: &str) -> Result<(), Error> {
        self.request(
            "session/set_config_option",
            json!({"sessionId": self.session_id, "configId": config_id, "value": value}),
        )
        .await
        .map(|_| ())
    }
    pub async fn close(&mut self) -> Option<ExitStatus> {
        self.rpc.abort_inflight();
        self.proc.close().await
    }

    pub fn prompt_text(&self, text: &str) -> Result<(), Error> {
        match &self.backend {
            Backend::Codex(turn) => turn.start(&self.rpc, &self.session_id, text),
            Backend::Acp(_) => self.prompt(vec![json!({"type": "text", "text": text})]),
        }
    }

    pub fn inflight_tool_names(&self) -> Vec<String> {
        match &self.backend {
            Backend::Acp(st) => st
                .calls
                .lock()
                .unwrap()
                .values()
                .map(|c| if !c.name.is_empty() { c.name.clone() } else { c.title.clone() })
                .collect(),
            Backend::Codex(_) => vec![],
        }
    }

    pub fn prompt(&self, blocks: Vec<Value>) -> Result<(), Error> {
        let Backend::Acp(state) = &self.backend else { panic!("an ACP session") };
        let n = self.rpc.id();
        let prev = {
            let mut p = self.rpc.pending.lock().unwrap();
            p.insert(n, Waiter::Prompt);
            state.active_prompt.swap(n, Ordering::SeqCst)
        };
        self.rpc.call_raw(n, "session/prompt", json!({"sessionId": self.session_id, "prompt": blocks})).inspect_err(
            |_| {
                self.rpc.pending.lock().unwrap().remove(&n);
                let _ = state.active_prompt.compare_exchange(n, prev, Ordering::SeqCst, Ordering::SeqCst);
            },
        )
    }

    pub fn cancel(&self) -> Result<(), Error> {
        self.rpc.cancel_inflight();
        match &self.backend {
            Backend::Codex(turn) => turn.cancel(&self.rpc),
            Backend::Acp(_) => self.rpc.notify("session/cancel", Some(json!({"sessionId": self.session_id}))),
        }
    }

    pub async fn set_model(&self, model: &str) -> Result<(), Error> {
        if !self.session["models"].is_object()
            && let Some((id, val, _)) = resolve_config_model(&self.session, model)
        {
            return self.set_config_option(&id, &val).await;
        }
        self.request("session/set_model", json!({"sessionId": self.session_id, "modelId": model})).await.map(|_| ())
    }
}

async fn open_acp(client: &mut Client, opts: &Options) -> Result<(), Error> {
    let caps = json!({"fs": {"readTextFile": false, "writeTextFile": false}, "terminal": false});
    let info = json!({"name": "seimei", "version": env!("CARGO_PKG_VERSION")});
    client.init = client
        .request(
            "initialize",
            json!({"protocolVersion": PROTOCOL_VERSION, "clientCapabilities": caps, "clientInfo": info}),
        )
        .await?;
    let v = client.init["protocolVersion"].as_u64().unwrap_or(0);
    if v != PROTOCOL_VERSION {
        return Err(Error::Unsupported(format!("the agent speaks ACP version {v}, not {PROTOCOL_VERSION}")));
    }
    let http_ok = supports_http_mcp_init(&client.init);
    client.uses_http_mcp = http_ok && opts.mcp_http_servers.iter().any(|s| matches!(s, McpServer::Http { .. }));
    let servers = if !opts.mcp_http_servers.is_empty() && http_ok { &opts.mcp_http_servers } else { &opts.mcp_servers };
    let mcp: Vec<Value> =
        servers.iter().filter(|s| http_ok || matches!(s, McpServer::Stdio { .. })).map(McpServer::to_json).collect();
    let mut params = json!({"cwd": opts.cwd, "mcpServers": mcp});
    (client.session_id, client.session) = match &opts.load {
        Some(id) => {
            let caps = &client.init["agentCapabilities"];
            let method = if caps["loadSession"] == json!(true) {
                "session/load"
            } else if caps["sessionCapabilities"]["resume"].is_object() {
                "session/resume"
            } else {
                return Err(Error::Unsupported("the agent cannot load or resume a session".into()));
            };
            params["sessionId"] = json!(id);
            (id.clone(), client.request(method, params).await?)
        }
        None => {
            let r = client.request("session/new", params).await?;
            let sid = s(&r["sessionId"]);
            if sid.is_empty() {
                return Err(Error::Refused("session/new returned an empty sessionId".into()));
            }
            (sid, r)
        }
    };
    if let Some(m) = opts.model.as_deref().filter(|m| !m.is_empty()) {
        if client.session["models"].is_object() {
            if client.session["models"]["currentModelId"].as_str() != Some(m) {
                client.set_model(m).await?;
            }
        } else if let Some((id, val, cur)) = resolve_config_model(&client.session, m)
            && cur.as_deref() != Some(val.as_str())
        {
            client.set_config_option(&id, &val).await?;
        }
    }
    Ok(())
}

pub fn current_config_model(session: &Value) -> Option<String> {
    find_model_config_option(session)?["currentValue"].as_str().map(decode_config_model)
}
pub fn available_config_models(session: &Value) -> Vec<String> {
    let mut out = Vec::new();
    let mut push = |id: String| {
        if !id.is_empty() && !out.contains(&id) {
            out.push(id);
        }
    };
    for m in session["models"]["availableModels"].as_array().into_iter().flatten() {
        if let Some(id) = m["modelId"].as_str().or_else(|| m["id"].as_str()).or_else(|| m.as_str()) {
            push(id.into());
        }
    }
    if let Some(opt) = find_model_config_option(session) {
        for v in config_option_values(opt) {
            push(decode_config_model(v));
        }
    }
    out
}
fn find_model_config_option(session: &Value) -> Option<&Value> {
    session["configOptions"].as_array()?.iter().find(|o| o["category"] == "model" || o["id"] == "model")
}
fn config_option_values(opt: &Value) -> impl Iterator<Item = &str> {
    opt["options"].as_array().into_iter().flatten().flat_map(|e| {
        e["value"]
            .as_str()
            .into_iter()
            .chain(e["options"].as_array().into_iter().flatten().filter_map(|i| i["value"].as_str()))
    })
}
fn decode_config_model(raw: &str) -> String {
    if let Ok(Value::Array(p)) = serde_json::from_str::<Value>(raw)
        && p.len() == 2
        && let Some(m) = p[1].as_str()
    {
        m.into()
    } else {
        raw.into()
    }
}
fn resolve_config_model(session: &Value, want: &str) -> Option<(String, String, Option<String>)> {
    let opt = find_model_config_option(session)?;
    let (id, cur) = (opt["id"].as_str()?.into(), opt["currentValue"].as_str().map(String::from));
    Some((id, config_option_values(opt).find(|v| *v == want || decode_config_model(v) == want)?.into(), cur))
}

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
    match u["sessionUpdate"].as_str().unwrap_or("") {
        "user_message_chunk" => Update::User(text_of(&u["content"])),
        "agent_message_chunk" => Update::Text(text_of(&u["content"])),
        "agent_thought_chunk" => Update::Thought(text_of(&u["content"])),
        "tool_call" => Update::ToolCall(tool_call(u)),
        "tool_call_update" => Update::ToolCallUpdate(tool_call(u)),
        "current_mode_update" => Update::Mode(s(&u["currentModeId"])),
        "plan" => Update::Plan(
            u["entries"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|e| PlanEntry { content: s(&e["content"]), status: s(&e["status"]), priority: s(&e["priority"]) })
                .collect(),
        ),
        _ => Update::Other(u.clone()),
    }
}

async fn read(stdout: ChildStdout, rpc: Arc<Rpc>, state: Arc<SessionState>) {
    read_json_lines(stdout, MAX_LINE, |frame| match frame {
        Frame::TooLong(n) => {
            let _ = state.events.send(Event::Unreadable(format!("a line of {n} bytes, over the {MAX_LINE} limit")));
        }
        Frame::Unreadable(_, t) => {
            let _ = state.events.send(Event::Unreadable(short(&t, 200)));
        }
        Frame::Json(v, t) => match (v["method"].as_str(), v.get("id").filter(|i| !i.is_null())) {
            (Some("session/update"), None) => {
                let u = update(&v["params"]["update"]);
                if let Update::ToolCall(tc) | Update::ToolCallUpdate(tc) = &u {
                    let mut calls = state.calls.lock().unwrap();
                    let mut whole = calls.remove(&tc.id).unwrap_or_default();
                    whole.merge(tc);
                    if !matches!(tc.status.as_str(), "completed" | "failed") {
                        calls.insert(tc.id.clone(), whole);
                    }
                }
                let _ = state.events.send(Event::Update(u));
            }
            (Some(_), None) => {}
            (Some("session/request_permission"), Some(id)) => permission(id.clone(), &v["params"], &state, &rpc),
            (Some(m), Some(id)) => {
                let _ = rpc.reply_err(id.clone(), -32601, format!("Method not found: {m}"));
            }
            (None, Some(id)) => {
                if let Some(n) = id.as_u64() {
                    answered(&rpc, &state, n, &v);
                }
            }
            (None, None) => {
                let _ = state.events.send(Event::Unreadable(short(t, 200)));
            }
        },
    })
    .await;
    rpc.pending.lock().unwrap().clear();
    if state.active_prompt.swap(0, Ordering::SeqCst) != 0 {
        let _ = state.events.send(Event::TurnEnd(Err("the agent exited".into())));
    }
    rpc.abort_inflight();
}

fn answered(rpc: &Rpc, state: &SessionState, n: u64, v: &Value) {
    let (w, active) = {
        let mut p = rpc.pending.lock().unwrap();
        let Some(w) = p.remove(&n) else { return };
        let active = matches!(w, Waiter::Prompt) && {
            let ok = state.active_prompt.compare_exchange(n, 0, Ordering::SeqCst, Ordering::SeqCst).is_ok();
            if ok {
                p.retain(|_, o| !matches!(o, Waiter::Prompt));
            }
            ok
        };
        (w, active)
    };
    let res = response_result(v);
    match w {
        Waiter::Once(tx) => {
            let _ = tx.send(res);
        }
        Waiter::Prompt => {
            if let Ok(r) = &res
                && let Some(u) = r.get("usage").filter(|u| !u.is_null())
            {
                let _ = state.events.send(Event::Update(Update::Usage(u.clone())));
            }
            let end = res.map(|r| s(&r["stopReason"]));
            if !active {
                let _ = state.events.send(Event::Superseded(end));
                return;
            }
            state.calls.lock().unwrap().clear();
            let _ = state.events.send(Event::TurnEnd(end));
        }
        Waiter::Turn => {}
    }
}

fn permission(id: Value, p: &Value, state: &Arc<SessionState>, rpc: &Arc<Rpc>) {
    let options = p["options"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|o| PermissionOption { id: s(&o["optionId"]), name: s(&o["name"]), kind: s(&o["kind"]) })
        .collect();
    let asked = tool_call(&p["toolCall"]);
    let mut tool = state.calls.lock().unwrap().get(&asked.id).cloned().unwrap_or_default();
    tool.merge(&asked);
    let (req, handler) = (PermissionRequest { tool, options }, state.handler.clone());
    rpc.spawn_inflight(id, json!({"outcome": {"outcome": "cancelled"}}), async move {
        let o = match handler.permission(req).await {
            Outcome::Selected(opt) => json!({"outcome": "selected", "optionId": opt}),
            Outcome::Cancelled => json!({"outcome": "cancelled"}),
        };
        json!({"outcome": o})
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Quiet;
    impl Handler for Quiet {}

    #[test]
    fn mcp_server_http_and_stdio_json_formats() {
        let http = McpServer::Http {
            name: "queue".into(),
            url: "http://127.0.0.1:8417/_mcp/queue".into(),
            headers: vec![("Authorization".into(), "Bearer tok123".into())],
        };
        assert_eq!(
            http.to_json(),
            json!({"type": "http", "name": "queue", "url": "http://127.0.0.1:8417/_mcp/queue", "headers": [{"name": "Authorization", "value": "Bearer tok123"}]})
        );
        let stdio = McpServer::Stdio {
            name: "queue".into(),
            command: "/usr/bin/seimei".into(),
            args: vec!["plugin".into(), "queue".into()],
            env: vec![("SEIMEI_TOKEN".into(), "tok123".into())],
        };
        assert_eq!(
            stdio.to_json(),
            json!({"name": "queue", "command": "/usr/bin/seimei", "args": ["plugin", "queue"], "env": [{"name": "SEIMEI_TOKEN", "value": "tok123"}]})
        );
    }

    #[test]
    fn capability_checks_and_model_resolution() {
        assert!(supports_http_mcp_init(&json!({"agentCapabilities": {"mcpCapabilities": {"http": true}}})));
        assert!(!supports_http_mcp_init(&json!({"agentCapabilities": {}})));
        assert!(supports_steer_init(
            &json!({"agentInfo": {"name": "Antigravity ACP Server"}, "agentCapabilities": {}})
        ));
        assert!(supports_steer_init(
            &json!({"agentInfo": {"name": "v"}, "agentCapabilities": {"_meta": {"steer": true}}})
        ));
        assert!(!supports_steer_init(&json!({"agentInfo": {"name": "fake"}, "agentCapabilities": {}})));

        let session = json!({"configOptions": [{"id": "model", "category": "model", "currentValue": "[\"p\",\"m1\"]", "options": [{"options": [{"value": "[\"p\",\"m1\"]"}, {"value": "[\"p\",\"m2\"]"}]}]}]});
        assert_eq!(current_config_model(&session).as_deref(), Some("m1"));
        assert_eq!(
            resolve_config_model(&session, "m2"),
            Some(("model".into(), "[\"p\",\"m2\"]".into(), Some("[\"p\",\"m1\"]".into())))
        );
        assert_eq!(available_config_models(&session), vec!["m1", "m2"]);
    }

    #[test]
    fn superseded_prompts_mark_boundary_and_only_latest_ends_turn() {
        let (rpc, _out) = Rpc::detached();
        let (tx, mut rx) = mpsc::unbounded_channel();
        let state = SessionState {
            events: tx,
            handler: Arc::new(Quiet),
            active_prompt: AtomicU64::new(0),
            calls: Mutex::default(),
        };
        let begin = || {
            let n = rpc.id();
            rpc.pending.lock().unwrap().insert(n, Waiter::Prompt);
            state.active_prompt.store(n, Ordering::SeqCst);
            n
        };
        let drain =
            |rx: &mut mpsc::UnboundedReceiver<Event>| std::iter::from_fn(|| rx.try_recv().ok()).collect::<Vec<_>>();
        let (p1, p2, p3) = (begin(), begin(), begin());
        answered(&rpc, &state, p1, &json!({"result": {"stopReason": "end_turn", "usage": {"inputTokens": 7}}}));
        answered(&rpc, &state, p2, &json!({"error": {"code": -32603, "message": "boom"}}));
        assert_eq!(
            drain(&mut rx),
            [
                Event::Update(Update::Usage(json!({"inputTokens": 7}))),
                Event::Superseded(Ok("end_turn".into())),
                Event::Superseded(Err("boom".into()))
            ]
        );
        answered(&rpc, &state, p3, &json!({"result": {"stopReason": "end_turn"}}));
        assert_eq!(drain(&mut rx), [Event::TurnEnd(Ok("end_turn".into()))]);
        assert_eq!(state.active_prompt.load(Ordering::SeqCst), 0);

        let (old, latest) = (begin(), begin());
        answered(&rpc, &state, latest, &json!({"result": {"stopReason": "cancelled"}}));
        assert_eq!(drain(&mut rx), [Event::TurnEnd(Ok("cancelled".into()))]);
        let next = begin();
        answered(&rpc, &state, old, &json!({"result": {"stopReason": "cancelled"}}));
        assert_eq!(drain(&mut rx), []);
        answered(&rpc, &state, next, &json!({"result": {"stopReason": "end_turn"}}));
        assert_eq!(drain(&mut rx), [Event::TurnEnd(Ok("end_turn".into()))]);
    }
}
