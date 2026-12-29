//! Claude Code stream-json client, CLI options, wire messages, and unified protocol error.

use std::collections::HashMap;
use std::fmt;
use std::future::Future;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::process::ExitStatus;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use tokio::process::ChildStdout;
use tokio::sync::{mpsc, oneshot};
use tokio::task::AbortHandle;

use crate::proc::Proc;
use crate::rpc::{Frame, read_json_lines, short};

pub type BoxFuture<T> = Pin<Box<dyn Future<Output = T> + Send + 'static>>;
pub const DEFAULT_MAX_LINE: usize = 64 << 20;
const REQUEST_TIMEOUT: Duration = Duration::from_secs(60);

#[derive(Debug)]
pub enum Error {
    Spawn(std::io::Error),
    Config(PathBuf, std::io::Error),
    NoFolder(PathBuf),
    Closed,
    Timeout(String),
    Refused(String),
    Unsupported(String),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::Spawn(e) => write!(f, "could not start the agent: {e}"),
            Error::Config(p, e) => write!(f, "could not write {}: {e}", p.display()),
            Error::NoFolder(cwd) => write!(f, "Working directory does not exist: {}", cwd.display()),
            Error::Closed => write!(f, "the agent exited"),
            Error::Timeout(s) => write!(f, "request timeout: {s}"),
            Error::Refused(e) => write!(f, "the agent refused: {e}"),
            Error::Unsupported(e) => write!(f, "{e}"),
        }
    }
}
impl std::error::Error for Error {}

#[derive(Clone, Debug, Deserialize, PartialEq)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ContentBlock {
    Text {
        text: String,
    },
    Thinking {
        #[serde(default)]
        thinking: String,
    },
    ToolUse {
        id: String,
        name: String,
        #[serde(default)]
        input: Value,
    },
    ToolResult {
        tool_use_id: String,
        #[serde(default)]
        content: Value,
        #[serde(default)]
        is_error: Option<bool>,
    },
    #[serde(other)]
    Other,
}

#[derive(Clone, Debug, Deserialize)]
pub struct AssistantBody {
    #[serde(default)]
    pub model: String,
    #[serde(default)]
    pub content: Vec<ContentBlock>,
}

#[derive(Clone, Debug, Deserialize)]
pub struct AssistantMessage {
    pub message: AssistantBody,
    #[serde(default)]
    pub parent_tool_use_id: Option<String>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(untagged)]
pub enum UserContent {
    Text(String),
    Blocks(Vec<ContentBlock>),
}

#[derive(Clone, Debug, Deserialize)]
pub struct UserBody {
    pub content: UserContent,
}

#[derive(Clone, Debug, Deserialize)]
pub struct UserMessage {
    pub message: UserBody,
    #[serde(default)]
    pub parent_tool_use_id: Option<String>,
}

#[derive(Clone, Debug)]
pub struct SystemMessage {
    pub subtype: String,
    pub data: Value,
}

#[derive(Clone, Debug, Deserialize)]
pub struct ResultMessage {
    pub subtype: String,
    pub is_error: bool,
    #[serde(default)]
    pub num_turns: u64,
    #[serde(default)]
    pub session_id: String,
    #[serde(default)]
    pub result: Option<String>,
    #[serde(default, rename = "modelUsage")]
    pub model_usage: Option<Value>,
    #[serde(default)]
    pub terminal_reason: Option<String>,
}

impl ResultMessage {
    pub fn aborted(&self) -> bool {
        matches!(self.terminal_reason.as_deref(), Some("aborted_streaming" | "aborted_tools"))
            || self.is_error && self.subtype == "error_during_execution"
    }
}

#[derive(Clone, Debug, Deserialize)]
pub struct StreamEvent {
    pub event: Value,
    #[serde(default)]
    pub parent_tool_use_id: Option<String>,
}

#[derive(Clone, Debug)]
pub enum Message {
    Assistant(AssistantMessage),
    User(UserMessage),
    System(SystemMessage),
    Result(ResultMessage),
    StreamEvent(StreamEvent),
    RateLimit(Value),
    Other(Value),
    Unreadable { error: String, line: String },
}

impl Message {
    pub(crate) fn from_value(mut v: Value, raw: Option<&str>) -> Self {
        match v.get("type").and_then(Value::as_str).unwrap_or("") {
            "assistant" => decode(v, "assistant", raw, Self::Assistant),
            "user" => decode(v, "user", raw, Self::User),
            "result" => decode(v, "result", raw, Self::Result),
            "stream_event" => decode(v, "stream_event", raw, Self::StreamEvent),
            "system" => Self::System(SystemMessage {
                subtype: v.get("subtype").and_then(Value::as_str).unwrap_or("").into(),
                data: v,
            }),
            "rate_limit_event" => {
                Self::RateLimit(v.as_object_mut().and_then(|o| o.remove("rate_limit_info")).unwrap_or(Value::Null))
            }
            _ => Self::Other(v),
        }
    }
}

fn decode<T: serde::de::DeserializeOwned>(v: Value, kind: &str, raw: Option<&str>, wrap: fn(T) -> Message) -> Message {
    serde_json::from_value(v)
        .map(wrap)
        .unwrap_or_else(|e| Message::Unreadable { error: format!("{kind}: {e}"), line: short(raw.unwrap_or(""), 300) })
}

#[derive(Clone, Debug)]
pub enum SystemPrompt {
    Preset { append: Option<String> },
    Custom(String),
}
impl Default for SystemPrompt {
    fn default() -> Self {
        Self::Preset { append: None }
    }
}

#[derive(Clone, Debug, Default, Serialize)]
pub struct HookMatcher {
    pub matcher: Option<String>,
    #[serde(rename = "hookCallbackIds")]
    pub callbacks: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub timeout: Option<f64>,
}

#[derive(Clone, Debug, Default)]
pub struct Options {
    pub cli: Option<PathBuf>,
    pub cwd: Option<PathBuf>,
    pub model: Option<String>,
    pub permission_mode: Option<String>,
    pub allowed_tools: Vec<String>,
    pub disallowed_tools: Vec<String>,
    pub system_prompt: SystemPrompt,
    pub setting_sources: Option<Vec<String>>,
    pub resume: Option<String>,
    pub session_id: Option<String>,
    pub sdk_mcp_servers: Vec<String>,
    pub mcp_servers: Map<String, Value>,
    pub mcp_config_file: Option<PathBuf>,
    pub include_partial_messages: bool,
    pub can_use_tool: bool,
    pub settings: Option<String>,
    pub effort: Option<String>,
    pub extra_args: Vec<(String, Option<String>)>,
    pub env: Vec<(String, String)>,
    pub env_remove: Vec<String>,
    pub hooks: Vec<(String, Vec<HookMatcher>)>,
    pub skills: Option<Vec<String>>,
    pub max_line: usize,
}

pub fn default_cli() -> PathBuf {
    std::env::var_os("SEIMEI_CLAUDE").filter(|p| !p.is_empty()).map_or_else(|| PathBuf::from("claude"), PathBuf::from)
}

impl Options {
    pub fn mcp_config(&self) -> Option<String> {
        let mut servers = self.mcp_servers.clone();
        for n in &self.sdk_mcp_servers {
            servers.insert(n.clone(), json!({"type": "sdk", "name": n}));
        }
        (!servers.is_empty()).then(|| json!({"mcpServers": servers}).to_string())
    }

    pub fn cli_path(&self) -> PathBuf {
        self.cli.clone().unwrap_or_else(default_cli)
    }

    pub fn argv(&self) -> Vec<String> {
        let mut a: Vec<String> = vec!["--output-format".into(), "stream-json".into(), "--verbose".into()];
        let kv = |a: &mut Vec<String>, k: &str, v: String| {
            a.push(k.into());
            a.push(v);
        };
        match &self.system_prompt {
            SystemPrompt::Custom(p) => kv(&mut a, "--system-prompt", p.clone()),
            SystemPrompt::Preset { append: Some(t) } => kv(&mut a, "--append-system-prompt", t.clone()),
            SystemPrompt::Preset { append: None } => {}
        }
        let mut allowed = self.allowed_tools.clone();
        for name in self.skills.iter().flatten() {
            let rule = format!("Skill({name})");
            if !allowed.contains(&rule) {
                allowed.push(rule);
            }
        }
        if !allowed.is_empty() {
            kv(&mut a, "--allowedTools", allowed.join(","));
        }
        if !self.disallowed_tools.is_empty() {
            kv(&mut a, "--disallowedTools", self.disallowed_tools.join(","));
        }
        if let Some(m) = &self.model {
            kv(&mut a, "--model", m.clone());
        }
        if self.can_use_tool {
            kv(&mut a, "--permission-prompt-tool", "stdio".into());
        }
        if let Some(m) = &self.permission_mode {
            kv(&mut a, "--permission-mode", m.clone());
        }
        if let Some(s) = &self.resume {
            a.push(format!("--resume={s}"));
        } else if let Some(s) = &self.session_id {
            a.push(format!("--session-id={s}"));
        }
        if let Some(s) = &self.settings {
            kv(&mut a, "--settings", s.clone());
        }
        if let Some(cfg) = self.mcp_config() {
            kv(&mut a, "--mcp-config", self.mcp_config_file.as_ref().map_or(cfg, |f| f.display().to_string()));
        }
        if self.include_partial_messages {
            a.push("--include-partial-messages".into());
        }
        let sources = self
            .setting_sources
            .as_ref()
            .map(|s| s.join(","))
            .or_else(|| self.skills.as_ref().map(|_| "user,project".into()));
        if let Some(s) = sources {
            a.push(format!("--setting-sources={s}"));
        }
        for (k, v) in &self.extra_args {
            a.push(format!("--{k}"));
            if let Some(v) = v {
                a.push(v.clone());
            }
        }
        if let Some(e) = &self.effort {
            kv(&mut a, "--effort", e.clone());
        }
        kv(&mut a, "--input-format", "stream-json".into());
        a
    }

    fn hooks_config(&self) -> Value {
        if self.hooks.iter().all(|(_, m)| m.is_empty()) {
            return Value::Null;
        }
        Value::Object(self.hooks.iter().map(|(ev, m)| (ev.clone(), json!(m))).collect())
    }
}

fn write_private(path: &Path, text: &str) -> std::io::Result<()> {
    use std::io::Write;
    #[cfg(unix)]
    {
        use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt};
        if let Some(dir) = path.parent() {
            std::fs::DirBuilder::new().recursive(true).mode(0o700).create(dir)?;
        }
        let mut f = std::fs::OpenOptions::new().write(true).create(true).truncate(true).mode(0o600).open(path)?;
        f.set_permissions(std::fs::Permissions::from_mode(0o600))?;
        f.write_all(text.as_bytes())
    }
    #[cfg(not(unix))]
    {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        std::fs::OpenOptions::new().write(true).create(true).truncate(true).open(path)?.write_all(text.as_bytes())
    }
}

fn null_default<'de, D: serde::Deserializer<'de>, T: Default + Deserialize<'de>>(d: D) -> Result<T, D::Error> {
    Ok(Option::deserialize(d)?.unwrap_or_default())
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct PermissionRequest {
    #[serde(default, deserialize_with = "null_default")]
    pub tool_name: String,
    #[serde(default)]
    pub input: Value,
    #[serde(default, rename = "permission_suggestions", deserialize_with = "null_default")]
    pub suggestions: Vec<Value>,
    #[serde(default)]
    pub tool_use_id: Option<String>,
    #[serde(default)]
    pub agent_id: Option<String>,
    #[serde(default)]
    pub decision_reason: Option<String>,
    #[serde(default)]
    pub description: Option<String>,
}

#[derive(Clone, Debug)]
pub enum Permission {
    Allow { updated_input: Option<Value>, updated_permissions: Option<Vec<Value>> },
    Deny { message: String, interrupt: bool },
}

pub trait Handler: Send + Sync + 'static {
    fn can_use_tool(&self, _req: PermissionRequest) -> BoxFuture<Permission> {
        Box::pin(async {
            Permission::Deny { message: "Nobody can be asked in this session.".into(), interrupt: false }
        })
    }
    fn hook(&self, _callback_id: String, _input: Value, _tool_use_id: Option<String>) -> BoxFuture<Value> {
        Box::pin(async { json!({}) })
    }
    fn mcp(&self, server: String, message: Value) -> BoxFuture<Option<Value>> {
        let id = message.get("id").cloned().unwrap_or(Value::Null);
        Box::pin(async move {
            Some(
                json!({"jsonrpc": "2.0", "id": id, "error": {"code": -32601, "message": format!("Server '{server}' not found")}}),
            )
        })
    }
}

type Pending = Arc<Mutex<HashMap<String, oneshot::Sender<Result<Value, String>>>>>;
type Inflight = Arc<Mutex<HashMap<String, AbortHandle>>>;

pub struct Client {
    out: mpsc::UnboundedSender<String>,
    pending: Pending,
    next: AtomicU64,
    messages: mpsc::UnboundedReceiver<Message>,
    proc: Proc,
    pub init: Value,
}

impl Client {
    pub async fn connect(opts: Options, handler: Arc<dyn Handler>) -> Result<Self, Error> {
        if let (Some(path), Some(cfg)) = (&opts.mcp_config_file, opts.mcp_config()) {
            write_private(path, &cfg).map_err(|e| Error::Config(path.clone(), e))?;
        }
        if let Some(cwd) = &opts.cwd
            && !cwd.is_dir()
        {
            return Err(Error::NoFolder(cwd.clone()));
        }
        let (proc, out, stdout) = Proc::spawn_cmd(
            &opts.cli_path(),
            &opts.argv(),
            opts.cwd.as_deref(),
            &opts.env_remove,
            &opts.env,
            &["CLAUDECODE"],
            &[("CLAUDE_CODE_ENTRYPOINT", "sdk-py")],
        )
        .map_err(Error::Spawn)?;
        let (msg_tx, messages) = mpsc::unbounded_channel();
        let pending: Pending = Arc::default();
        let max_line = if opts.max_line == 0 { DEFAULT_MAX_LINE } else { opts.max_line };
        tokio::spawn(read_claude(stdout, max_line, handler, out.clone(), pending.clone(), msg_tx));
        let mut client = Self { out, pending, next: AtomicU64::new(0), messages, proc, init: Value::Null };
        let mut req = json!({"subtype": "initialize", "hooks": opts.hooks_config()});
        if let Some(s) = &opts.skills {
            req["skills"] = json!(s);
        }
        match client.request(req, REQUEST_TIMEOUT).await {
            Ok(v) => {
                client.init = v;
                Ok(client)
            }
            Err(e) => {
                client.close().await;
                Err(e)
            }
        }
    }

    pub fn pid(&self) -> Option<u32> {
        self.proc.pid()
    }
    pub async fn recv(&mut self) -> Option<Message> {
        self.messages.recv().await
    }
    pub fn query(&self, text: &str) -> Result<(), Error> {
        self.user(json!(text), None)
    }
    pub fn steer(&self, content: Value) -> Result<(), Error> {
        self.user(content, Some("now"))
    }
    pub fn query_content(&self, content: Value) -> Result<(), Error> {
        self.user(content, None)
    }
    pub async fn interrupt(&self) -> Result<(), Error> {
        self.request(json!({"subtype": "interrupt"}), REQUEST_TIMEOUT).await.map(|_| ())
    }
    pub async fn set_permission_mode(&self, mode: &str) -> Result<(), Error> {
        self.request(json!({"subtype": "set_permission_mode", "mode": mode}), REQUEST_TIMEOUT).await.map(|_| ())
    }
    pub async fn set_model(&self, model: Option<&str>) -> Result<(), Error> {
        self.request(json!({"subtype": "set_model", "model": model}), REQUEST_TIMEOUT).await.map(|_| ())
    }
    pub async fn context_usage(&self) -> Result<Value, Error> {
        self.request(json!({"subtype": "get_context_usage"}), REQUEST_TIMEOUT).await
    }
    pub async fn close(&mut self) -> Option<ExitStatus> {
        self.proc.close().await
    }

    fn user(&self, content: Value, priority: Option<&str>) -> Result<(), Error> {
        let mut m = json!({"type": "user", "message": {"role": "user", "content": content}, "parent_tool_use_id": null, "session_id": "default"});
        if let Some(p) = priority {
            m["priority"] = json!(p);
        }
        self.out.send(m.to_string()).map_err(|_| Error::Closed)
    }

    pub async fn request(&self, req: Value, timeout: Duration) -> Result<Value, Error> {
        let id = format!("req_{}", self.next.fetch_add(1, Ordering::Relaxed) + 1);
        let sub = req["subtype"].as_str().unwrap_or("").to_string();
        let (tx, rx) = oneshot::channel();
        self.pending.lock().unwrap().insert(id.clone(), tx);
        if self.out.send(json!({"type": "control_request", "request_id": id, "request": req}).to_string()).is_err() {
            self.pending.lock().unwrap().remove(&id);
            return Err(Error::Closed);
        }
        match tokio::time::timeout(timeout, rx).await {
            Ok(Ok(Ok(v))) => Ok(v),
            Ok(Ok(Err(e))) => Err(Error::Refused(e)),
            Ok(Err(_)) => Err(Error::Closed),
            Err(_) => {
                self.pending.lock().unwrap().remove(&id);
                Err(Error::Timeout(sub))
            }
        }
    }
}

async fn read_claude(
    stdout: ChildStdout,
    max: usize,
    handler: Arc<dyn Handler>,
    out: mpsc::UnboundedSender<String>,
    pending: Pending,
    msgs: mpsc::UnboundedSender<Message>,
) {
    let inflight: Inflight = Arc::default();
    read_json_lines(stdout, max, |frame| match frame {
        Frame::TooLong(n) => {
            let _ = msgs.send(Message::Unreadable {
                error: format!("a line of {n} bytes, over the {max} limit"),
                line: String::new(),
            });
        }
        Frame::Unreadable(error, t) => {
            let _ = msgs.send(Message::Unreadable { error, line: short(&t, 300) });
        }
        Frame::Json(v, t) => match v["type"].as_str() {
            Some("control_response") => {
                let r = &v["response"];
                if let Some(tx) = r["request_id"].as_str().and_then(|id| pending.lock().unwrap().remove(id)) {
                    let res = if r["subtype"] == "error" {
                        Err(r["error"].as_str().unwrap_or("Unknown error").into())
                    } else {
                        Ok(r.get("response").cloned().unwrap_or_else(|| json!({})))
                    };
                    let _ = tx.send(res);
                }
            }
            Some("control_request") => handle_control(
                v["request_id"].as_str().unwrap_or("").into(),
                v.get("request").cloned().unwrap_or(Value::Null),
                &handler,
                &out,
                &inflight,
            ),
            Some("control_cancel_request") => {
                if let Some(h) = v["request_id"].as_str().and_then(|id| inflight.lock().unwrap().remove(id)) {
                    h.abort();
                }
            }
            _ => {
                let _ = msgs.send(Message::from_value(v, Some(t)));
            }
        },
    })
    .await;
    for (_, tx) in pending.lock().unwrap().drain() {
        let _ = tx.send(Err("Claude Code exited".into()));
    }
    for (_, h) in inflight.lock().unwrap().drain() {
        h.abort();
    }
}

fn handle_control(
    id: String,
    req: Value,
    handler: &Arc<dyn Handler>,
    out: &mpsc::UnboundedSender<String>,
    inflight: &Inflight,
) {
    let s = |k: &str| req.get(k).and_then(Value::as_str).map(str::to_string);
    let work: BoxFuture<Result<Value, String>> = match req["subtype"].as_str().unwrap_or("") {
        "can_use_tool" => {
            let orig = req.get("input").cloned().unwrap_or(Value::Null);
            let asked = handler.can_use_tool(serde_json::from_value::<PermissionRequest>(req).unwrap_or_default());
            Box::pin(async move {
                Ok(match asked.await {
                    Permission::Allow { updated_input, updated_permissions } => {
                        let mut o = json!({"behavior": "allow", "updatedInput": updated_input.unwrap_or(orig)});
                        if let Some(p) = updated_permissions {
                            o["updatedPermissions"] = Value::Array(p);
                        }
                        o
                    }
                    Permission::Deny { message, interrupt } => {
                        let mut o = json!({"behavior": "deny", "message": message});
                        if interrupt {
                            o["interrupt"] = json!(true);
                        }
                        o
                    }
                })
            })
        }
        "hook_callback" => {
            let call = handler.hook(
                s("callback_id").unwrap_or_default(),
                req.get("input").cloned().unwrap_or(Value::Null),
                s("tool_use_id"),
            );
            Box::pin(async move { Ok(call.await) })
        }
        "mcp_message" => match (s("server_name"), req.get("message").cloned()) {
            (Some(srv), Some(msg)) => {
                let call = handler.mcp(srv, msg);
                Box::pin(async move {
                    Ok(json!({"mcp_response": call.await.unwrap_or_else(|| json!({"jsonrpc": "2.0", "result": {}}))}))
                })
            }
            _ => Box::pin(async { Err("Missing server_name or message for MCP request".into()) }),
        },
        other => {
            let e = format!("Unsupported control request subtype: {other}");
            Box::pin(async move { Err(e) })
        }
    };
    let (out, done, rid) = (out.clone(), inflight.clone(), id.clone());
    let mut map = inflight.lock().unwrap();
    let task = tokio::spawn(async move {
        let r = work.await;
        done.lock().unwrap().remove(&rid);
        let resp = match r {
            Ok(v) => {
                json!({"type": "control_response", "response": {"subtype": "success", "request_id": rid, "response": v}})
            }
            Err(e) => {
                json!({"type": "control_response", "response": {"subtype": "error", "request_id": rid, "error": e}})
            }
        };
        let _ = out.send(resp.to_string());
    });
    map.insert(id, task.abort_handle());
}
