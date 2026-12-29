//! One Claude Code process: spawn, initialize, reader/writer tasks, control requests, shutdown.

use std::collections::HashMap;
use std::fmt;
use std::future::Future;
use std::pin::Pin;
use std::process::ExitStatus;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde::Deserialize;
use serde_json::{Value, json};
use tokio::process::ChildStdout;
use tokio::sync::{mpsc, oneshot};
use tokio::task::AbortHandle;

use crate::message::Message;
use crate::options::Options;
use crate::proc::Proc;
use crate::rpc::{Frame, read_json_lines, short};

pub type BoxFuture<T> = Pin<Box<dyn Future<Output = T> + Send + 'static>>;
const REQUEST_TIMEOUT: Duration = Duration::from_secs(60);

#[derive(Debug)]
pub enum Error {
    Spawn(std::io::Error),
    Config(std::path::PathBuf, std::io::Error),
    NoFolder(std::path::PathBuf),
    Closed,
    Timeout(String),
    Refused(String),
}
impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::Spawn(e) => write!(f, "could not start claude: {e}"),
            Error::Config(p, e) => write!(f, "could not write {}: {e}", p.display()),
            Error::NoFolder(cwd) => write!(f, "Working directory does not exist: {}", cwd.display()),
            Error::Closed => write!(f, "Claude Code exited"),
            Error::Timeout(s) => write!(f, "control request timeout: {s}"),
            Error::Refused(e) => write!(f, "Claude Code refused: {e}"),
        }
    }
}
impl std::error::Error for Error {}

/// Mode 0600 from creation in a 0700 directory: the file holds plugin tokens.
fn write_private(path: &std::path::Path, text: &str) -> std::io::Result<()> {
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
    pub async fn connect(opts: Options, handler: Arc<dyn Handler>) -> Result<Client, Error> {
        if let (Some(path), Some(config)) = (&opts.mcp_config_file, opts.mcp_config()) {
            write_private(path, &config).map_err(|e| Error::Config(path.clone(), e))?;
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
        tokio::spawn(read(stdout, opts.line_limit(), handler, out.clone(), pending.clone(), msg_tx));
        let mut client = Client { out, pending, next: AtomicU64::new(0), messages, proc, init: Value::Null };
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

async fn read(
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
            Some("control_request") => control(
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
                let _ = msgs.send(Message::from_value_with_raw(v, Some(t)));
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

fn control(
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
    // Held while the task is registered so a fast task cannot unregister first.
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

#[cfg(all(test, unix))]
mod tests {
    use super::write_private;
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn write_private_sets_dir_700_and_file_600() {
        let base = std::env::temp_dir().join(format!("seimei-proto-priv-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let dir = base.join("mcp");
        let file = dir.join("seimei.json");
        write_private(&file, "{\"ok\":true}").unwrap();
        assert_eq!(std::fs::metadata(&dir).unwrap().permissions().mode() & 0o777, 0o700);
        assert_eq!(std::fs::metadata(&file).unwrap().permissions().mode() & 0o777, 0o600);
        let _ = std::fs::remove_dir_all(&base);
    }
}
