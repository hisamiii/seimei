//! Plugin host: built-in & external MCP servers, session token + SO_PEERCRED auth, HTTP/Unix-socket/stdio dispatch, hooks, and panels.

pub mod link;
pub mod sdk;

use std::any::Any;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

pub use seimei_proto::plugin as ipc;
use serde_json::{Map, Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt};

use crate::approvals::Approvals;
use crate::audit::Audit;
use crate::events::EventLog;
use crate::util::{config_file, token_urlsafe};
use crate::watches::Watches;

pub type Fut<'a, T> = std::pin::Pin<Box<dyn Future<Output = T> + Send + 'a>>;
pub type Make = fn(&toml::Table, &Path) -> Result<Arc<dyn Builtin>, String>;
pub type Notify = Box<dyn Fn(&str, bool, &str) + Send + Sync>;
pub type OwnTools = Box<dyn Fn(&str, &str, &Value) -> Fut<'static, Option<Value>> + Send + Sync>;
pub type OwnSpec = Box<dyn Fn(&str) -> Option<Value> + Send + Sync>;
pub type ShareTools = Box<dyn Fn(u32, &str, &Value) -> Value + Send + Sync>;
pub type SeimeiTools = Box<dyn Fn(Value) -> Fut<'static, Option<Value>> + Send + Sync>;

pub struct HookContext<'a> {
    pub audit: &'a Audit,
    pub wake: &'a (dyn Fn(&str) + Send + Sync),
}
pub struct HookReply {
    pub status: u16,
    pub body: Value,
}

#[derive(Clone, Copy)]
pub struct Factory {
    pub name: &'static str,
    pub what: &'static str,
    pub needs: &'static str,
    pub found: fn() -> bool,
    pub manifest: &'static str,
    pub prompt: &'static str,
    pub spec: &'static str,
    pub hosted: bool,
    pub make: Make,
}

#[derive(Clone, Debug, serde::Serialize)]
pub struct PanelAction {
    pub id: String,
    pub label: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub confirm: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub style: Option<String>,
}
#[derive(Clone, Debug, serde::Serialize)]
pub struct PanelItem {
    pub id: String,
    pub title: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub subtitle: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub badge: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub active: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub meta: Option<Value>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub actions: Vec<PanelAction>,
}
#[derive(Clone, Debug, serde::Serialize)]
pub struct PanelSection {
    pub id: String,
    pub title: String,
    pub items: Vec<PanelItem>,
}
#[derive(Clone, Debug, serde::Serialize)]
pub struct Panel {
    pub id: String,
    pub title: String,
    pub icon: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub badge: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub empty: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub sections: Vec<PanelSection>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub items: Vec<PanelItem>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub actions: Vec<PanelAction>,
}

pub trait Session: Send + Sync {
    fn state(&self) -> &Path;
    fn card(&self, what: Value) -> Fut<'_, Result<String, String>>;
}

pub trait Windows: Send + Sync {
    fn window_open(&self, id: &Value) -> Option<bool>;
    fn spawn<'a>(&'a self, command: &'a str, own_workspace: bool) -> Fut<'a, Result<Option<Value>, String>>;
}

pub trait Builtin: Any + Send + Sync {
    fn call<'a>(&'a self, tool: &'a str, args: &'a Value, session: &'a dyn Session) -> Fut<'a, Value>;
    fn prompt(&self, _about: &str) -> Option<String> {
        None
    }
    fn worker_note(&self, note: &str) -> String {
        note.into()
    }
    fn env(&self, _session: &str) -> Vec<(String, String)> {
        vec![]
    }
    fn wrap(&self, _session: &str, argv: Vec<String>) -> Vec<String> {
        argv
    }
    fn triggers(&self) -> &'static [(&'static str, &'static str)] {
        &[]
    }
    fn check_trigger(&self, _trigger: &str, _target: &str) -> Result<(), String> {
        Ok(())
    }
    fn watch<'a>(&'a self, _watches: &'a Watches, _state: &'a Path) -> Fut<'a, ()> {
        Box::pin(async {})
    }
    fn start(self: Arc<Self>, _host: Arc<Host>) {}
    fn variant(&self) -> Option<String> {
        None
    }
    fn halt(&self) -> String {
        String::new()
    }
    fn windows(self: Arc<Self>) -> Option<Arc<dyn Windows>> {
        None
    }
    fn hook<'a>(
        &'a self,
        _target: &'a str,
        _headers: &'a http::HeaderMap,
        _body: &'a [u8],
        _ctx: &'a HookContext<'a>,
    ) -> Fut<'a, Option<HookReply>> {
        Box::pin(async { None })
    }
    fn panel(&self) -> Option<Panel> {
        None
    }
    fn panel_action<'a>(&'a self, _action: &'a str, _id: &'a str, _body: &'a Value) -> Fut<'a, Result<Value, String>> {
        Box::pin(async { Err("panel action not supported".into()) })
    }
}

pub struct Host {
    pub state: PathBuf,
    pub dev: bool,
    pub events: Arc<EventLog>,
    pub approvals: Arc<Approvals>,
    pub notify: Notify,
    pub note: Box<dyn Fn(&str) + Send + Sync>,
}

pub struct Plugin {
    pub name: String,
    mcp: Map<String, Value>,
    prompt: String,
    worker_note: String,
    own: bool,
    linked: bool,
}

#[derive(Debug, PartialEq, Eq)]
pub enum McpError {
    Unauthorized,
    Forbidden,
    NotFound,
}

#[derive(Clone)]
struct Grant {
    who: String,
    worker: Option<String>,
    plugins: Vec<String>,
    root: Option<(u32, Option<u64>)>,
}
impl Grant {
    fn holds(&self, pid: u32) -> bool {
        self.root.is_some_and(|(rpid, start)| {
            start.is_some_and(|s| crate::procfs::alive_with_start(rpid.into(), s))
                && crate::procfs::descends_from(pid.into(), rpid.into())
        })
    }
}

struct Local<'a> {
    state: &'a Path,
    approvals: &'a Approvals,
    who: &'a str,
    worker: Option<&'a str>,
}
impl Session for Local<'_> {
    fn state(&self) -> &Path {
        self.state
    }
    fn card(&self, what: Value) -> Fut<'_, Result<String, String>> {
        Box::pin(async move { Ok(self.approvals.hold(what, self.who, self.worker).await.into()) })
    }
}

type HttpInflight = HashMap<(String, String, String), (u64, tokio::task::AbortHandle)>;

pub struct Plugins {
    list: Vec<Plugin>,
    made: Vec<(&'static str, Arc<dyn Builtin>)>,
    specs: HashMap<String, Value>,
    state: PathBuf,
    socket: PathBuf,
    exe: String,
    http_base: OnceLock<String>,
    tokens: Mutex<HashMap<String, Grant>>,
    http_inflight: Mutex<HttpInflight>,
    http_seq: AtomicU64,
    seimei_mcp_attaches: AtomicU64,
    seimei_mcp_notify: tokio::sync::Notify,
    pub own: OnceLock<OwnTools>,
    pub own_spec: OnceLock<OwnSpec>,
    pub seimei: OnceLock<SeimeiTools>,
    pub share: OnceLock<ShareTools>,
}

fn manifest(text: &str) -> Result<(String, Vec<Value>, String, String), String> {
    let t: toml::Table = text.parse().map_err(|e| format!("plugin.toml: {e}"))?;
    let s = |k: &str| t.get(k).and_then(|v| v.as_str()).unwrap_or("").to_string();
    let args = t
        .get("args")
        .and_then(|a| a.as_array())
        .map(|a| a.iter().map(|v| serde_json::to_value(v).unwrap_or(Value::Null)).collect())
        .unwrap_or_default();
    if s("command").is_empty() {
        return Err("plugin.toml has no command".into());
    }
    Ok((s("command"), args, s("prompt"), s("worker_note")))
}

impl Plugins {
    pub fn load(cfg: &toml::Table, state: &Path, builtins: &[Factory]) -> Self {
        let exe = std::env::current_exe().map(|p| p.display().to_string()).unwrap_or_else(|_| "seimei".into());
        Self::load_at(cfg, state, &exe, builtins)
    }

    pub fn load_at(cfg: &toml::Table, state: &Path, exe: &str, builtins: &[Factory]) -> Self {
        let dir = config_file().with_file_name("plugins");
        let mut out = Self {
            list: vec![],
            made: vec![],
            specs: HashMap::new(),
            state: state.into(),
            socket: state.join("plugins.sock"),
            exe: exe.into(),
            http_base: OnceLock::new(),
            tokens: Mutex::default(),
            http_inflight: Mutex::default(),
            http_seq: AtomicU64::new(0),
            seimei_mcp_attaches: AtomicU64::new(0),
            seimei_mcp_notify: tokio::sync::Notify::new(),
            own: OnceLock::new(),
            own_spec: OnceLock::new(),
            seimei: OnceLock::new(),
            share: OnceLock::new(),
        };
        for name in cfg.get("enabled").and_then(|e| e.as_array()).into_iter().flatten().filter_map(|n| n.as_str()) {
            let own = cfg.get(name).and_then(|t| t.as_table()).cloned().unwrap_or_default();
            let made = match builtins.iter().find(|f| f.name == name) {
                Some(f) => out.load_builtin(f, &own, state, exe),
                None => out.load_external(name, &own, &dir),
            };
            match made {
                Ok(p) => out.list.push(p),
                Err(e) => eprintln!("seimei: plugin {name}: {e}; seimei goes on without it"),
            }
        }
        let names = out.names();
        eprintln!("seimei: plugins: {}", if names.is_empty() { "none".into() } else { names.join(", ") });
        out
    }

    fn load_builtin(&mut self, f: &Factory, own: &toml::Table, state: &Path, exe: &str) -> Result<Plugin, String> {
        let (cmd, args, _, note) = manifest(f.manifest)?;
        let made = (f.make)(own, state)?;
        if let Ok(mut spec) = serde_json::from_str::<Value>(f.spec) {
            if let Some(v) = made.variant()
                && let Some(chosen) = spec.get(&v).cloned()
            {
                spec = chosen;
            }
            self.specs.insert(f.name.into(), spec);
        }
        let command = if cmd == "seimei" { exe.to_string() } else { cmd };
        let mcp = Map::from_iter([("command".into(), json!(command)), ("args".into(), json!(args))]);
        let p = Plugin {
            name: f.name.into(),
            mcp,
            prompt: f.prompt.trim().into(),
            worker_note: made.worker_note(&note).trim().into(),
            own: true,
            linked: true,
        };
        self.made.push((f.name, made));
        Ok(p)
    }

    fn load_external(&self, name: &str, own: &toml::Table, dir: &Path) -> Result<Plugin, String> {
        if name.is_empty() || !name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_') {
            return Err(format!("invalid plugin name {name:?}"));
        }
        let folder = dir.join(name);
        if let Ok(text) = std::fs::read_to_string(folder.join("plugin.toml")) {
            let (cmd, args, prompt, note) = manifest(&text)?;
            let prompt = if prompt.is_empty() {
                String::new()
            } else {
                std::fs::read_to_string(folder.join(&prompt)).unwrap_or_default()
            };
            let mcp =
                Map::from_iter([("command".into(), json!(crate::paths::expand(&cmd))), ("args".into(), json!(args))]);
            return Ok(Plugin {
                name: name.into(),
                mcp,
                prompt: prompt.trim().into(),
                worker_note: note.trim().into(),
                own: false,
                linked: true,
            });
        }
        if own.contains_key("command") || own.contains_key("url") {
            let mut mcp: Map<String, Value> = ["type", "command", "args", "env", "url", "headers"]
                .iter()
                .filter_map(|k| Some(((*k).into(), serde_json::to_value(own.get(*k)?).unwrap_or(Value::Null))))
                .collect();
            if mcp.contains_key("url") && !mcp.contains_key("type") {
                mcp.insert("type".into(), json!("http"));
            }
            let prompt = own.get("prompt").and_then(|p| p.as_str()).unwrap_or("").trim().into();
            return Ok(Plugin {
                name: name.into(),
                mcp,
                prompt,
                worker_note: String::new(),
                own: false,
                linked: false,
            });
        }
        Err(format!(
            "not built in, no {} and its [plugins.{name}] has no command or url",
            folder.join("plugin.toml").display()
        ))
    }

    pub fn get<T: Builtin>(&self, name: &str) -> Option<Arc<T>> {
        let (_, b) = self.made.iter().find(|(n, _)| *n == name)?;
        (b.clone() as Arc<dyn Any + Send + Sync>).downcast().ok()
    }
    pub fn windows(&self) -> Option<Arc<dyn Windows>> {
        self.made.iter().find_map(|(_, b)| b.clone().windows())
    }
    pub fn halt(&self) -> String {
        self.made.iter().map(|(_, b)| b.halt()).filter(|h| !h.is_empty()).collect::<Vec<_>>().join(" ")
    }
    pub fn start(&self, host: Arc<Host>) {
        for (_, b) in &self.made {
            b.clone().start(host.clone());
        }
    }
    pub fn about(mut self, about: &str) -> Self {
        for (name, b) in &self.made {
            if let Some(t) = b.prompt(about)
                && let Some(p) = self.list.iter_mut().find(|p| p.name == *name)
            {
                p.prompt = t;
            }
        }
        self
    }
    pub fn names(&self) -> Vec<String> {
        self.list.iter().map(|p| p.name.clone()).collect()
    }
    pub fn own(&self, name: &str) -> bool {
        self.list.iter().any(|p| p.name == name && p.own)
    }
    pub fn unknown(&self, groups: &[String]) -> Vec<String> {
        groups.iter().filter(|g| !self.list.iter().any(|p| p.name == **g)).cloned().collect()
    }
    fn wanted<'a>(&'a self, groups: Option<&'a [String]>) -> impl Iterator<Item = &'a Plugin> {
        self.list.iter().filter(move |p| groups.is_none_or(|g| g.contains(&p.name)))
    }

    fn token(&self, who: &str, worker: Option<&str>, plugins: &[String]) -> String {
        let mut tokens = self.tokens.lock().unwrap();
        if let Some((t, g)) = tokens.iter_mut().find(|(_, g)| g.who == who && g.worker.as_deref() == worker) {
            g.plugins = plugins.to_vec();
            return t.clone();
        }
        let t = token_urlsafe(24);
        tokens.insert(
            t.clone(),
            Grant { who: who.into(), worker: worker.map(String::from), plugins: plugins.to_vec(), root: None },
        );
        t
    }

    pub fn root(&self, who: &str, worker: Option<&str>, pid: Option<u32>) {
        if let Some(g) =
            self.tokens.lock().unwrap().values_mut().find(|g| g.who == who && g.worker.as_deref() == worker)
        {
            g.root = pid.map(|p| (p, crate::procfs::stat(p.into()).map(|s| s.start)));
        }
    }

    pub fn disconnect(&self, who: &str, worker: Option<&str>) {
        let mut active = vec![];
        for (t, g) in self.tokens.lock().unwrap().iter_mut() {
            let m = worker.map_or_else(|| g.who == who && g.worker.is_none(), |id| g.worker.as_deref() == Some(id));
            if m {
                g.root = None;
                active.push(t.clone());
            }
        }
        self.abort_inflight(&active);
    }

    pub fn forget(&self, who: &str, worker: Option<&str>) {
        let mut revoked = vec![];
        self.tokens.lock().unwrap().retain(|t, g| {
            let m = worker.map_or_else(|| g.who == who && g.worker.is_none(), |id| g.worker.as_deref() == Some(id));
            if m {
                revoked.push(t.clone());
            }
            !m
        });
        self.abort_inflight(&revoked);
        let _ = std::fs::remove_file(self.config_file(worker.unwrap_or(who)));
    }

    fn abort_inflight(&self, tokens: &[String]) {
        if tokens.is_empty() {
            return;
        }
        let mut handles = vec![];
        self.http_inflight.lock().unwrap().retain(|(tok, _, _), (_, h)| {
            if tokens.iter().any(|r| r == tok) {
                handles.push(h.clone());
                false
            } else {
                true
            }
        });
        handles.into_iter().for_each(|h| h.abort());
    }

    pub fn config_file(&self, id: &str) -> PathBuf {
        self.state.join("mcp").join(format!("{id}.json"))
    }
    pub fn set_http_base(&self, base: String) {
        let _ = self.http_base.set(base);
    }
    fn http_entry(&self, base: &str, name: &str, token: &str) -> Map<String, Value> {
        Map::from_iter([
            ("type".into(), json!("http")),
            ("url".into(), json!(format!("{base}/_mcp/{name}"))),
            ("headers".into(), json!({"Authorization": format!("Bearer {token}")})),
        ])
    }
    fn link_env(&self, token: &str) -> Value {
        json!({"SEIMEI_SOCKET": self.socket.display().to_string(), "SEIMEI_TOKEN": token, "SEIMEI_STATE": self.state.display().to_string()})
    }
    pub fn servers(&self, who: &str, worker: Option<&str>, groups: Option<&[String]>) -> Map<String, Value> {
        self.build_servers(who, worker, groups, self.http_base.get().map(String::as_str))
    }
    pub fn stdio_servers(&self, who: &str, worker: Option<&str>, groups: Option<&[String]>) -> Map<String, Value> {
        self.build_servers(who, worker, groups, None)
    }

    fn build_servers(
        &self,
        who: &str,
        worker: Option<&str>,
        groups: Option<&[String]>,
        http_base: Option<&str>,
    ) -> Map<String, Value> {
        let names: Vec<String> = self.wanted(groups).map(|p| p.name.clone()).collect();
        if let Some(g) =
            self.tokens.lock().unwrap().values_mut().find(|g| g.who == who && g.worker.as_deref() == worker)
        {
            g.plugins = names.clone();
        }
        let (mut out, mut tok) = (Map::new(), None::<String>);
        for p in self.wanted(groups) {
            let token = if (p.own && http_base.is_some()) || p.linked {
                tok.get_or_insert_with(|| self.token(who, worker, &names)).clone()
            } else {
                String::new()
            };
            out.insert(p.name.clone(), Value::Object(self.session_entry(&p.name, http_base, &token, false)));
        }
        out
    }

    pub fn own_server(&self, who: &str, worker: Option<&str>) -> Map<String, Value> {
        self.build_own_server(who, worker, self.http_base.get().map(String::as_str))
    }
    pub fn own_stdio_server(&self, who: &str, worker: Option<&str>) -> Map<String, Value> {
        self.build_own_server(who, worker, None)
    }

    fn build_own_server(&self, who: &str, worker: Option<&str>, http_base: Option<&str>) -> Map<String, Value> {
        let own = if worker.is_some() { "shikigami" } else { "seimei" };
        let mut names = self
            .tokens
            .lock()
            .unwrap()
            .values()
            .find(|g| g.who == who && g.worker.as_deref() == worker)
            .map(|g| g.plugins.clone())
            .unwrap_or_default();
        names.retain(|n| n != own);
        names.push(own.into());
        let token = self.token(who, worker, &names);
        self.session_entry(own, http_base, &token, true)
    }

    fn session_entry(&self, name: &str, http_base: Option<&str>, token: &str, own_server: bool) -> Map<String, Value> {
        if own_server {
            return match http_base {
                Some(b) => self.http_entry(b, name, token),
                None => Map::from_iter([
                    ("command".into(), json!(self.exe)),
                    ("args".into(), json!(["plugin", name])),
                    ("env".into(), self.link_env(token)),
                ]),
            };
        }
        let p = self.list.iter().find(|p| p.name == name);
        if p.is_some_and(|p| p.own)
            && let Some(b) = http_base
        {
            return self.http_entry(b, name, token);
        }
        let mut entry = p.map(|p| p.mcp.clone()).unwrap_or_default();
        if p.is_some_and(|p| p.linked) {
            let mut env = self.link_env(token);
            if let Some(v) = self.made.iter().find(|(n, _)| *n == name).and_then(|(_, b)| b.variant()) {
                env["SEIMEI_VARIANT"] = json!(v);
            }
            entry.insert("env".into(), env);
        }
        entry
    }

    async fn serve_shikigami(&self, worker: &str, msg: Value) -> Option<Value> {
        let spec = self.own_spec.get().and_then(|f| f(worker)).unwrap_or_else(|| crate::tools::shikigami_spec(false));
        let worker = worker.to_string();
        crate::tools::serve(&spec, msg, move |tool, args| async move {
            match self.own.get().map(|f| f(&worker, &tool, &args)) {
                Some(fut) => {
                    fut.await.unwrap_or_else(|| crate::tools::text("this session has no shikigami tools", true))
                }
                None => crate::tools::text("this session has no shikigami tools", true),
            }
        })
        .await
    }

    pub fn seimei_mcp_attaches(&self) -> u64 {
        self.seimei_mcp_attaches.load(Ordering::Acquire)
    }
    pub fn record_seimei_mcp_attach(&self) {
        self.seimei_mcp_attaches.fetch_add(1, Ordering::Release);
        self.seimei_mcp_notify.notify_waiters();
    }

    pub async fn wait_seimei_mcp_attach(&self, after: u64, timeout: std::time::Duration) -> bool {
        let deadline = tokio::time::Instant::now() + timeout;
        while self.seimei_mcp_attaches() <= after {
            let n = self.seimei_mcp_notify.notified();
            if self.seimei_mcp_attaches() > after {
                return true;
            }
            let left = deadline.saturating_duration_since(tokio::time::Instant::now());
            if left.is_zero() || tokio::time::timeout(left, n).await.is_err() {
                break;
            }
        }
        self.seimei_mcp_attaches() > after
    }

    pub async fn handle_http_mcp(
        self: &Arc<Self>,
        plugin: &str,
        token: &str,
        msg: Value,
        approvals: &Arc<Approvals>,
    ) -> Result<Option<Value>, McpError> {
        let grant = self.tokens.lock().unwrap().get(token).cloned().ok_or(McpError::Unauthorized)?;
        if !grant.plugins.iter().any(|p| p == plugin) {
            return Err(McpError::Forbidden);
        }
        if msg["method"] == "notifications/cancelled" {
            if let Some((_, h)) = self.http_inflight.lock().unwrap().remove(&(
                token.into(),
                plugin.into(),
                msg["params"]["requestId"].to_string(),
            )) {
                h.abort();
            }
            return Ok(None);
        }
        match plugin {
            "seimei" if grant.worker.is_some() => return Err(McpError::Forbidden),
            "seimei" if self.seimei.get().is_none() => return Err(McpError::NotFound),
            "shikigami" if grant.worker.is_none() => return Err(McpError::Forbidden),
            "seimei" | "shikigami" => {}
            _ if !self.specs.contains_key(plugin) => return Err(McpError::NotFound),
            _ => {}
        }
        let req_key = msg.get("id").map(|id| (token.to_string(), plugin.to_string(), id.to_string()));
        let (me, po, approvals) = (self.clone(), plugin.to_string(), approvals.clone());
        let task = tokio::spawn(async move {
            let session =
                Local { state: &me.state, approvals: &approvals, who: &grant.who, worker: grant.worker.as_deref() };
            let target = match po.as_str() {
                "seimei" => McpTarget::Seimei(&me),
                "shikigami" => McpTarget::Shikigami(&me, grant.worker.as_deref().unwrap_or("")),
                _ => McpTarget::Spec(me.specs.get(&po)?),
            };
            let (me2, p) = (me.clone(), po.clone());
            dispatch_mcp(target, msg, |tool, args| async move { me2.call(&p, &tool, &args, &session).await }).await
        });
        struct Guard(Arc<Plugins>, Option<(String, String, String)>, u64, tokio::task::AbortHandle);
        impl Drop for Guard {
            fn drop(&mut self) {
                if let Some(k) = &self.1 {
                    let mut inf = self.0.http_inflight.lock().unwrap();
                    if inf.get(k).is_some_and(|(s, _)| *s == self.2) {
                        inf.remove(k);
                    }
                }
                self.3.abort();
            }
        }
        let (seq, handle) = (self.http_seq.fetch_add(1, Ordering::Relaxed), task.abort_handle());
        if let Some(k) = &req_key {
            self.http_inflight.lock().unwrap().insert(k.clone(), (seq, handle.clone()));
        }
        let _guard = Guard(self.clone(), req_key, seq, handle);
        Ok(task.await.ok().flatten())
    }

    pub fn allowed(&self, groups: Option<&[String]>) -> Vec<String> {
        self.wanted(groups).filter(|p| p.own).map(|p| format!("mcp__{}", p.name)).collect()
    }
    pub fn prompt(&self, groups: Option<&[String]>) -> String {
        self.wanted(groups).map(|p| p.prompt.as_str()).filter(|p| !p.is_empty()).collect::<Vec<_>>().join("\n\n")
    }
    pub fn worker_notes(&self) -> String {
        self.list.iter().map(|p| p.worker_note.as_str()).filter(|n| !n.is_empty()).collect::<Vec<_>>().join("\n")
    }
    pub fn env(&self, name: &str) -> Vec<(String, String)> {
        std::iter::once(("SEIMEI_SESSION".into(), name.into()))
            .chain(self.made.iter().flat_map(|(_, b)| b.env(name)))
            .collect()
    }
    pub fn wrap(&self, name: &str, argv: Vec<String>) -> Vec<String> {
        self.made.iter().fold(argv, |a, (_, b)| b.wrap(name, a))
    }
    pub fn triggers(&self) -> Vec<(&'static str, &'static str)> {
        self.made.iter().flat_map(|(_, b)| b.triggers().iter().copied()).collect()
    }
    pub fn check_trigger(&self, trigger: &str, target: &str) -> Result<(), String> {
        self.made
            .iter()
            .find(|(_, b)| b.triggers().iter().any(|(t, _)| *t == trigger))
            .map_or(Ok(()), |(_, b)| b.check_trigger(trigger, target))
    }
    pub async fn watch(&self, watches: &Watches) {
        let rules = watches.rules();
        futures_util::future::join_all(
            self.made
                .iter()
                .filter(|(_, b)| rules.iter().any(|r| b.triggers().iter().any(|(t, _)| r["trigger"] == *t)))
                .map(|(_, b)| b.watch(watches, &self.state)),
        )
        .await;
    }
    async fn call(&self, plugin: &str, tool: &str, args: &Value, session: &dyn Session) -> Value {
        match self.made.iter().find(|(n, _)| *n == plugin) {
            Some((_, b)) => b.call(tool, args, session).await,
            None => crate::tools::text(&format!("{plugin} is not on"), true),
        }
    }
    pub async fn hook(
        &self,
        plugin: &str,
        target: &str,
        headers: &http::HeaderMap,
        body: &[u8],
        ctx: &HookContext<'_>,
    ) -> Option<HookReply> {
        self.made.iter().find(|(n, _)| *n == plugin)?.1.hook(target, headers, body, ctx).await
    }
    pub fn panels(&self) -> Vec<Panel> {
        self.made.iter().filter_map(|(_, b)| b.panel()).collect()
    }
    pub async fn panel_action(
        &self,
        panel: &str,
        action: &str,
        id: &str,
        body: &Value,
    ) -> Option<Result<Value, String>> {
        Some(
            self.made
                .iter()
                .find(|(n, b)| *n == panel || b.panel().is_some_and(|p| p.id == panel))?
                .1
                .panel_action(action, id, body)
                .await,
        )
    }

    #[cfg(unix)]
    pub fn bind_socket(&self) -> Option<seimei_proto::local::LocalListener> {
        let _ = std::fs::remove_file(&self.socket);
        let l = seimei_proto::local::LocalListener::bind(&self.socket)
            .map_err(|e| eprintln!("seimei: plugin socket {}: {e}", self.socket.display()))
            .ok()?;
        let _ = crate::util::set_mode(&self.socket, 0o600);
        Some(l)
    }
    #[cfg(not(unix))]
    pub fn bind_socket(&self) -> Option<seimei_proto::local::LocalListener> {
        let _ = std::fs::remove_file(&self.socket);
        None
    }

    pub async fn listen(self: Arc<Self>, approvals: Arc<Approvals>) {
        if let Some(l) = self.bind_socket() {
            self.listen_on(l, approvals).await;
        }
    }

    pub async fn listen_on(self: Arc<Self>, listener: seimei_proto::local::LocalListener, approvals: Arc<Approvals>) {
        while let Ok((sock, _)) = listener.accept().await {
            let (me, approvals) = (self.clone(), approvals.clone());
            #[cfg(unix)]
            let pid = sock.peer_cred().ok().and_then(|c| c.pid()).map(|p| p as u32);
            #[cfg(not(unix))]
            let pid: Option<u32> = None;
            tokio::spawn(async move {
                let (rd, wr) = sock.into_split();
                let wr = Arc::new(tokio::sync::Mutex::new(wr));
                serve_lines(rd, wr, move |req: Value| {
                    let (me, approvals) = (me.clone(), approvals.clone());
                    async move { Some(me.socket_reply(&req, pid, &approvals).await) }
                })
                .await;
            });
        }
    }

    async fn socket_reply(self: &Arc<Self>, req: &Value, pid: Option<u32>, approvals: &Arc<Approvals>) -> Value {
        let grant = self.tokens.lock().unwrap().get(req["token"].as_str().unwrap_or("")).cloned();
        match (grant, req["op"].as_str()) {
            (None, Some("call")) if req["plugin"] == "session" => {
                let (tool, args, me) =
                    (req["tool"].as_str().unwrap_or("").to_string(), req["args"].clone(), self.clone());
                match tokio::task::spawn_blocking(move || Some(me.share.get()?(pid?, &tool, &args)))
                    .await
                    .ok()
                    .flatten()
                {
                    Some(r) => json!({"result": r}),
                    None => json!({"error": "seimei cannot tell which session this is"}),
                }
            }
            (None, _) => json!({"error": "unknown session"}),
            (Some(g), _) if !pid.is_some_and(|p| g.holds(p)) => json!({"error": "not this session's process"}),
            (Some(g), Some("mcp")) => {
                if req["plugin"].as_str() == Some("shikigami") {
                    let Some(w) = g.worker.as_deref().filter(|_| g.plugins.iter().any(|p| p == "shikigami")) else {
                        return json!({"error": "this session has no shikigami tools"});
                    };
                    json!({"result": dispatch_mcp(McpTarget::Shikigami(self, w), req["message"].clone(), |_, _| async { Value::Null }).await})
                } else if self.seimei.get().is_some() && g.worker.is_none() && g.plugins.iter().any(|p| p == "seimei") {
                    json!({"result": dispatch_mcp(McpTarget::Seimei(self), req["message"].clone(), |_, _| async { Value::Null }).await})
                } else {
                    json!({"error": "this session has no seimei tools"})
                }
            }
            (Some(g), Some("call")) => {
                let plugin = req["plugin"].as_str().unwrap_or("");
                if !g.plugins.iter().any(|p| p == plugin) {
                    json!({"error": format!("this session has no {plugin} tools")})
                } else if plugin == "shikigami" {
                    let Some(w) = g.worker.as_deref() else {
                        return json!({"error": "this session has no shikigami tools"});
                    };
                    let got = match self.own.get().map(|f| f(w, req["tool"].as_str().unwrap_or(""), &req["args"])) {
                        Some(fut) => fut.await,
                        None => None,
                    };
                    match got {
                        Some(r) => json!({"result": r}),
                        None => json!({"error": "this session has no shikigami tools"}),
                    }
                } else {
                    let session = Local { state: &self.state, approvals, who: &g.who, worker: g.worker.as_deref() };
                    json!({"result": self.call(plugin, req["tool"].as_str().unwrap_or(""), &req["args"], &session).await})
                }
            }
            (Some(Grant { who, worker, .. }), Some("card")) => {
                let c = &req["card"];
                let what = json!({"action": c["action"].as_str().unwrap_or("plugin"), "target": c["target"].as_str().unwrap_or(""), "detail": c["detail"].as_str().unwrap_or("")});
                json!({"outcome": approvals.hold(what, &who, worker.as_deref()).await})
            }
            _ => json!({"error": "unknown op"}),
        }
    }
}

pub fn int(v: &Value) -> Result<i64, String> {
    match v {
        Value::Number(n) => n.as_i64().or(n.as_f64().map(|f| f as i64)).ok_or_else(|| format!("not an integer: {n}")),
        Value::String(s) => strip(s).parse().map_err(|_| format!("not an integer: {s}")),
        v => Err(format!("not an integer: {v}")),
    }
}
pub fn space(c: char) -> bool {
    c.is_whitespace() || ('\u{1c}'..='\u{1f}').contains(&c)
}
pub fn strip(s: &str) -> &str {
    s.trim_matches(space)
}
pub fn size(n: i64) -> String {
    if n < 1024 {
        format!("{n} B")
    } else if n < 1 << 20 {
        format!("{} KB", n >> 10)
    } else {
        format!("{:.1} MB", n as f64 / (1u64 << 20) as f64)
    }
}
pub fn shot_file(folder: &Path, data: &[u8], mime: &str) -> Result<PathBuf, String> {
    use crate::util::DirBuilderExt;
    let _ = std::fs::DirBuilder::new().mode(0o700).create(folder);
    let t = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default();
    let ext = if mime == "image/png" { ".png" } else { ".jpg" };
    let path = folder.join(format!(
        "{}-{:06}{ext}",
        chrono::Local::now().format("%Y%m%d-%H%M%S"),
        (t.as_nanos() % 1_000_000) as u64
    ));
    std::fs::write(&path, data).map_err(|e| e.to_string())?;
    let mut all: Vec<PathBuf> =
        std::fs::read_dir(folder).map_err(|e| e.to_string())?.flatten().map(|e| e.path()).collect();
    all.sort();
    for old in &all[..all.len().saturating_sub(30)] {
        let _ = std::fs::remove_file(old);
    }
    Ok(path)
}

pub mod args {
    use crate::tools::text;
    use crate::util::as_text;
    use serde_json::Value;
    pub fn req<'a>(a: &'a Value, k: &str) -> Result<&'a Value, String> {
        a.get(k).ok_or_else(|| format!("{k} is missing"))
    }
    pub fn req_str(a: &Value, k: &str) -> Result<String, String> {
        req(a, k).map(as_text)
    }
    pub fn opt_str(a: &Value, k: &str) -> Option<String> {
        a.get(k).filter(|v| !v.is_null()).map(as_text).filter(|s| !s.is_empty())
    }
    pub fn req_i64(a: &Value, k: &str) -> Result<i64, String> {
        super::int(req(a, k)?)
    }
    pub fn opt_i64(a: &Value, k: &str) -> Result<Option<i64>, String> {
        match a.get(k) {
            Some(v) if !v.is_null() => super::int(v).map(Some),
            _ => Ok(None),
        }
    }
    pub fn req_f64(a: &Value, k: &str) -> Result<f64, String> {
        match req(a, k)? {
            Value::Number(n) => n.as_f64(),
            Value::String(s) => super::strip(s).parse().ok(),
            _ => None,
        }
        .ok_or_else(|| format!("{k} must be a number"))
    }
    pub fn opt_f64(a: &Value, k: &str) -> Option<f64> {
        a.get(k).and_then(Value::as_f64)
    }
    pub fn mcp_result(r: Result<String, String>) -> Value {
        match r {
            Ok(t) => text(&t, false),
            Err(e) => text(&e, true),
        }
    }
    pub fn mcp_value(r: Result<Value, String>) -> Value {
        r.unwrap_or_else(|e| text(&e, true))
    }
    pub async fn run_blocking<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> T {
        tokio::task::spawn_blocking(f).await.expect("plugin blocking task")
    }
}

#[macro_export]
macro_rules! builtin_factory {
    (
        name: $name:expr, what: $what:expr, needs: $needs:expr, found: $found:expr, hosted: $hosted:expr,
        $(prompt: $prompt:expr,)?
        $(spec: $spec:expr,)?
        make: $make:expr $(,)?
    ) => {
        pub const PLUGIN: $crate::plugins::Factory = $crate::plugins::Factory {
            name: $name, what: $what, needs: $needs, found: $found, manifest: include_str!("../plugin.toml"),
            prompt: $crate::builtin_factory!(@or $($prompt)? ; include_str!("../prompt.md")),
            spec: $crate::builtin_factory!(@or $($spec)? ; include_str!("../tools.json")), hosted: $hosted, make: $make,
        };
    }; (@or $v:expr ; $def:expr) => { $v }; (@or ; $def:expr) => { $def };
}

const LOST: &str = "seimei restarted, ask again";
struct Remote {
    plugin: String,
    socket: String,
    token: String,
    state: PathBuf,
}
impl Session for Remote {
    fn state(&self) -> &Path {
        &self.state
    }
    fn card(&self, what: Value) -> Fut<'_, Result<String, String>> {
        Box::pin(async move {
            ipc::request(Path::new(&self.socket), &json!({"token": self.token, "op": "card", "card": what}), None)
                .await
                .ok()
                .and_then(|r| r["outcome"].as_str().map(String::from))
                .ok_or_else(|| LOST.into())
        })
    }
}

enum McpTarget<'a> {
    Seimei(&'a Plugins),
    Shikigami(&'a Plugins, &'a str),
    Spec(&'a Value),
}

async fn dispatch_mcp<F, Fu>(target: McpTarget<'_>, msg: Value, call: F) -> Option<Value>
where
    F: FnOnce(String, Value) -> Fu,
    Fu: Future<Output = Value>,
{
    match target {
        McpTarget::Seimei(p) => {
            if matches!(msg["method"].as_str(), Some("initialize" | "tools/list" | "tools/call")) {
                p.record_seimei_mcp_attach();
            }
            p.seimei.get()?(msg).await
        }
        McpTarget::Shikigami(p, w) => p.serve_shikigami(w, msg).await,
        McpTarget::Spec(spec) => crate::tools::serve(spec, msg, call).await,
    }
}

async fn serve_lines<R, W, F, Fu>(rd: R, wr: Arc<tokio::sync::Mutex<W>>, handle: F)
where
    R: tokio::io::AsyncRead + Unpin,
    W: tokio::io::AsyncWrite + Unpin + Send + 'static,
    F: Fn(Value) -> Fu + Send + Sync + Clone + 'static,
    Fu: Future<Output = Option<Value>> + Send + 'static,
{
    let running: Arc<Mutex<HashMap<String, tokio::task::AbortHandle>>> = Arc::default();
    let (mut seq, mut lines) = (0u64, tokio::io::BufReader::new(rd).lines());
    while let Ok(Some(line)) = lines.next_line().await {
        let Ok(msg) = serde_json::from_str::<Value>(&line) else { continue };
        if msg["method"] == "notifications/cancelled" {
            if let Some(h) = running.lock().unwrap().remove(&msg["params"]["requestId"].to_string()) {
                h.abort();
            }
            continue;
        }
        let key = msg.get("id").map(|i| i.to_string()).unwrap_or_else(|| {
            seq += 1;
            format!("anon:{seq}")
        });
        let (wr2, run2, h2, k2) = (wr.clone(), running.clone(), handle.clone(), key.clone());
        let task = tokio::spawn(async move {
            if let Some(r) = h2(msg).await {
                let mut out = wr2.lock().await;
                let _ = out.write_all(ipc::line(&r).as_bytes()).await;
                let _ = out.flush().await;
            }
            run2.lock().unwrap().remove(&k2);
        });
        if !task.is_finished() {
            running.lock().unwrap().insert(key, task.abort_handle());
        }
    }
    for (_, h) in running.lock().unwrap().drain() {
        h.abort();
    }
}

pub async fn serve_stdio(name: &str, builtins: &[Factory]) -> Result<(), String> {
    let var = |k: &str| std::env::var(k).unwrap_or_default();
    let (spec, local) = if matches!(name, "seimei" | "shikigami") {
        (None, None)
    } else {
        let factory = builtins.iter().find(|f| f.name == name);
        let mut spec = match (name, factory) {
            ("session", _) if !var("SEIMEI_SESSION").is_empty() => {
                json!({"initialize": crate::tools::SERVER["session"]["initialize"], "tools": []})
            }
            ("session", _) => crate::tools::SERVER["session"].clone(),
            (_, Some(f)) => serde_json::from_str(f.spec).map_err(|e| format!("{name}'s tools: {e}"))?,
            _ => return Err(format!("no built-in plugin {name}")),
        };
        let local = match factory.filter(|f| !f.hosted) {
            Some(f) => {
                let cfg: toml::Table =
                    std::fs::read_to_string(config_file()).ok().and_then(|t| t.parse().ok()).unwrap_or_default();
                let own = cfg.get("plugins").and_then(|p| p.get(name)?.as_table()).cloned().unwrap_or_default();
                Some((f.make)(&own, Path::new(&var("SEIMEI_STATE")))?)
            }
            None => None,
        };
        let variant = var("SEIMEI_VARIANT");
        if !variant.is_empty() {
            spec = spec.get(&variant).cloned().ok_or(format!("{name} has no variant {variant:?}"))?;
        }
        (Some(Arc::new(spec)), local)
    };
    let socket = Some(var("SEIMEI_SOCKET"))
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| crate::util::data_dir().join("plugins.sock").display().to_string());
    let remote =
        Arc::new(Remote { plugin: name.into(), socket, token: var("SEIMEI_TOKEN"), state: var("SEIMEI_STATE").into() });
    let out = Arc::new(tokio::sync::Mutex::new(tokio::io::stdout()));
    serve_lines(tokio::io::stdin(), out, move |msg: Value| {
        let (spec, local, remote) = (spec.clone(), local.clone(), remote.clone());
        async move {
            if let Some(spec) = spec {
                let (local, remote) = (local.clone(), remote.clone());
                dispatch_mcp(McpTarget::Spec(&spec), msg, |tool, args| async move {
                    match &local {
                        Some(b) => b.call(&tool, &args, remote.as_ref()).await,
                        None => {
                            let req = json!({"token": remote.token, "op": "call", "plugin": remote.plugin, "tool": tool, "args": args});
                            let reply = ipc::request(Path::new(&remote.socket), &req, None).await.unwrap_or_default();
                            reply.get("result").cloned().unwrap_or_else(|| crate::tools::text(reply["error"].as_str().unwrap_or(LOST), true))
                        }
                    }
                }).await
            } else {
                let id = msg.get("id").cloned()?;
                let req = json!({"token": remote.token, "op": "mcp", "plugin": remote.plugin, "message": msg});
                let got = ipc::request(Path::new(&remote.socket), &req, None).await.unwrap_or_default();
                Some(match got.get("result") {
                    Some(r) if !r.is_null() => r.clone(),
                    _ => json!({"jsonrpc": "2.0", "id": id, "error": {"code": -32603, "message": got["error"].as_str().unwrap_or(LOST)}}),
                })
            }
        }
    }).await;
    Ok(())
}
