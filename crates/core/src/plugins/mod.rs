//! Plugins: optional groups of tools on top of seimei's core, each enabled in config.toml ([plugins] in docs/config.md).
//! Each plugin is an MCP server named after it (tools mcp__<name>__<tool>) that the harness starts for each session that has it: a built-in as `seimei plugin <name>`, an external one from ~/.config/seimei/plugins/<name>/plugin.toml.
//! seimei has every enabled plugin; a shikigami gets the ones summon grants it.
//! A plugin raises a card through seimei's socket with its session's token: the card names that session, and a plugin cannot answer cards.
pub mod link;
pub mod sdk;
use crate::approvals::Approvals;
use crate::audit::Audit;
use crate::events::EventLog;
use crate::util::{config_file, token_urlsafe};
use crate::watches::Watches;
pub use seimei_proto::plugin as ipc;
use serde_json::{Map, Value, json};
use std::any::Any;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt};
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
pub type Make = fn(&toml::Table, &Path) -> Result<Arc<dyn Builtin>, String>;
pub type Notify = Box<dyn Fn(&str, bool, &str) + Send + Sync>;
pub trait Builtin: Any + Send + Sync {
    fn call<'a>(&'a self, tool: &'a str, args: &'a Value, session: &'a dyn Session) -> Fut<'a, Value>;
    fn prompt(&self, _about: &str) -> Option<String> {
        None
    }
    fn worker_note(&self, note: &str) -> String {
        note.to_string()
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
pub trait Windows: Send + Sync {
    fn window_open(&self, id: &Value) -> Option<bool>;
    fn spawn<'a>(&'a self, command: &'a str, own_workspace: bool) -> Fut<'a, Result<Option<Value>, String>>;
}
pub struct Host {
    pub state: PathBuf,
    pub dev: bool,
    pub events: Arc<EventLog>,
    pub approvals: Arc<Approvals>,
    pub notify: Notify,
    pub note: Box<dyn Fn(&str) + Send + Sync>,
}
const MCP_KEYS: [&str; 6] = ["type", "command", "args", "env", "url", "headers"];
pub type OwnTools = Box<dyn Fn(&str, &str, &Value) -> Fut<'static, Option<Value>> + Send + Sync>;
pub type OwnSpec = Box<dyn Fn(&str) -> Option<Value> + Send + Sync>;
pub type ShareTools = Box<dyn Fn(u32, &str, &Value) -> Value + Send + Sync>;
pub type SeimeiTools = Box<dyn Fn(Value) -> Fut<'static, Option<Value>> + Send + Sync>;
pub struct Plugin {
    pub name: String,
    mcp: Map<String, Value>,
    prompt: String,
    worker_note: String,
    own: bool,
    linked: bool,
}
type HttpInflightKey = (String, String, String);
type HttpInflight = HashMap<HttpInflightKey, (u64, tokio::task::AbortHandle)>;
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
    root: Option<Root>,
}
#[derive(Clone)]
struct Root {
    pid: u32,
    start: Option<u64>,
}
impl Root {
    fn of(pid: u32) -> Root {
        Root { pid, start: crate::procfs::stat(pid.into()).map(|s| s.start) }
    }
    fn holds(&self, pid: u32) -> bool {
        self.start.is_some_and(|s| crate::procfs::alive_with_start(self.pid.into(), s))
            && crate::procfs::descends_from(pid.into(), self.pid.into())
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
        Box::pin(async move { Ok(self.approvals.hold(what, self.who, self.worker).await.to_string()) })
    }
}
fn to_json(v: &toml::Value) -> Value {
    serde_json::to_value(v).unwrap_or(Value::Null)
}
fn manifest(text: &str) -> Result<(String, Vec<Value>, String, String), String> {
    let t: toml::Table = text.parse().map_err(|e| format!("plugin.toml: {e}"))?;
    let s = |k: &str| t.get(k).and_then(|v| v.as_str()).unwrap_or("").to_string();
    let args = t.get("args").and_then(|a| a.as_array()).map(|a| a.iter().map(to_json).collect()).unwrap_or_default();
    if s("command").is_empty() {
        return Err("plugin.toml has no command".into());
    }
    Ok((s("command"), args, s("prompt"), s("worker_note")))
}
impl Plugins {
    pub fn load(cfg: &toml::Table, state: &Path, builtins: &[Factory]) -> Plugins {
        let exe = std::env::current_exe().map(|p| p.display().to_string()).unwrap_or("seimei".into());
        Plugins::load_at(cfg, state, &exe, builtins)
    }
    pub fn load_at(cfg: &toml::Table, state: &Path, exe: &str, builtins: &[Factory]) -> Plugins {
        let dir = config_file().with_file_name("plugins");
        let mut out = Plugins {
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
        let enabled = cfg.get("enabled").and_then(|e| e.as_array()).cloned().unwrap_or_default();
        for name in enabled.iter().filter_map(|n| n.as_str()) {
            let own = cfg.get(name).and_then(|t| t.as_table()).cloned().unwrap_or_default();
            let made = match builtins.iter().find(|f| f.name == name) {
                Some(f) => out.factory(f, &own, state, exe),
                None => out.plugin(name, &own, &dir),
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
    fn factory(&mut self, f: &Factory, own: &toml::Table, state: &Path, exe: &str) -> Result<Plugin, String> {
        let (command, args, _, note) = manifest(f.manifest)?;
        let made = (f.make)(own, state)?;
        if let Ok(mut spec) = serde_json::from_str::<Value>(f.spec) {
            if let Some(v) = made.variant()
                && let Some(chosen) = spec.get(&v).cloned()
            {
                spec = chosen;
            }
            self.specs.insert(f.name.into(), spec);
        }
        let command = if command == "seimei" { exe.to_string() } else { command };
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
    pub fn get<T: Builtin>(&self, name: &str) -> Option<Arc<T>> {
        let (_, b) = self.made.iter().find(|(n, _)| *n == name)?;
        let any: Arc<dyn Any + Send + Sync> = b.clone();
        any.downcast().ok()
    }
    pub fn windows(&self) -> Option<Arc<dyn Windows>> {
        self.made.iter().find_map(|(_, b)| b.clone().windows())
    }
    pub fn halt(&self) -> String {
        let parts: Vec<String> = self.made.iter().map(|(_, b)| b.halt()).filter(|h| !h.is_empty()).collect();
        parts.join(" ")
    }
    pub fn start(&self, host: Arc<Host>) {
        for (_, b) in &self.made {
            b.clone().start(host.clone());
        }
    }
    fn plugin(&self, name: &str, own: &toml::Table, dir: &Path) -> Result<Plugin, String> {
        if name.is_empty() || !name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_') {
            return Err(format!("invalid plugin name {name:?}"));
        }
        let base = |mcp, prompt: String, worker_note: String, own, linked| Plugin {
            name: name.into(),
            mcp,
            prompt: prompt.trim().into(),
            worker_note: worker_note.trim().into(),
            own,
            linked,
        };
        let folder = dir.join(name);
        if let Ok(text) = std::fs::read_to_string(folder.join("plugin.toml")) {
            let (command, args, prompt, note) = manifest(&text)?;
            let prompt = if prompt.is_empty() {
                String::new()
            } else {
                std::fs::read_to_string(folder.join(&prompt)).unwrap_or_default()
            };
            let command = crate::paths::expand(&command);
            let mcp = Map::from_iter([("command".into(), json!(command)), ("args".into(), json!(args))]);
            return Ok(base(mcp, prompt, note, false, true));
        }
        if own.contains_key("command") || own.contains_key("url") {
            let mut mcp: Map<String, Value> =
                MCP_KEYS.iter().filter_map(|k| Some((k.to_string(), to_json(own.get(*k)?)))).collect();
            if mcp.contains_key("url") && !mcp.contains_key("type") {
                mcp.insert("type".into(), json!("http"));
            }
            let prompt = own.get("prompt").and_then(|p| p.as_str()).unwrap_or("").to_string();
            return Ok(base(mcp, prompt, String::new(), false, false));
        }
        Err(format!(
            "not built in, no {} and its [plugins.{name}] has no command or url",
            folder.join("plugin.toml").display()
        ))
    }
    pub fn about(mut self, about: &str) -> Plugins {
        for (name, b) in &self.made {
            if let Some(text) = b.prompt(about)
                && let Some(p) = self.list.iter_mut().find(|p| p.name == *name)
            {
                p.prompt = text;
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
        let g = Grant { who: who.into(), worker: worker.map(String::from), plugins: plugins.to_vec(), root: None };
        tokens.insert(t.clone(), g);
        t
    }
    pub fn root(&self, who: &str, worker: Option<&str>, pid: Option<u32>) {
        let mut tokens = self.tokens.lock().unwrap();
        if let Some(g) = tokens.values_mut().find(|g| g.who == who && g.worker.as_deref() == worker) {
            g.root = pid.map(Root::of);
        }
    }
    #[cfg(test)]
    pub(crate) fn root_holds(&self, who: &str, worker: Option<&str>, pid: u32) -> bool {
        self.tokens
            .lock()
            .unwrap()
            .values()
            .find(|g| g.who == who && g.worker.as_deref() == worker)
            .and_then(|g| g.root.as_ref())
            .is_some_and(|r| r.holds(pid))
    }
    pub fn disconnect(&self, who: &str, worker: Option<&str>) {
        let mut active = vec![];
        for (t, g) in self.tokens.lock().unwrap().iter_mut() {
            let matches = match worker {
                Some(id) => g.worker.as_deref() == Some(id),
                None => g.who == who && g.worker.is_none(),
            };
            if matches {
                g.root = None;
                active.push(t.clone());
            }
        }
        self.abort_inflight(&active);
    }
    pub fn forget(&self, who: &str, worker: Option<&str>) {
        let mut revoked = vec![];
        self.tokens.lock().unwrap().retain(|t, g| {
            let matches = match worker {
                Some(id) => g.worker.as_deref() == Some(id),
                None => g.who == who && g.worker.is_none(),
            };
            if matches {
                revoked.push(t.clone());
            }
            !matches
        });
        self.abort_inflight(&revoked);
        let cfg_id = worker.unwrap_or(who);
        let _ = std::fs::remove_file(self.config_file(cfg_id));
    }
    fn abort_inflight(&self, tokens: &[String]) {
        if tokens.is_empty() {
            return;
        }
        let mut inflight = self.http_inflight.lock().unwrap();
        let mut handles = vec![];
        inflight.retain(|(tok, _, _), (_, h)| {
            if tokens.iter().any(|r| r == tok) {
                handles.push(h.clone());
                false
            } else {
                true
            }
        });
        drop(inflight);
        for h in handles {
            h.abort();
        }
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
        let mut out = Map::new();
        let names: Vec<String> = self.wanted(groups).map(|p| p.name.clone()).collect();
        let mut tokens = self.tokens.lock().unwrap();
        if let Some(g) = tokens.values_mut().find(|g| g.who == who && g.worker.as_deref() == worker) {
            g.plugins = names.clone();
        }
        drop(tokens);
        let mut cached_token: Option<String> = None;
        for p in self.wanted(groups) {
            let needs_token = (p.own && http_base.is_some()) || p.linked;
            let token = if needs_token {
                cached_token.get_or_insert_with(|| self.token(who, worker, &names)).clone()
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
        let mut names = (self.tokens.lock().unwrap().values())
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
            if let Some(base) = http_base {
                return self.http_entry(base, name, token);
            }
            return Map::from_iter([
                ("command".into(), json!(self.exe)),
                ("args".into(), json!(["plugin", name])),
                ("env".into(), self.link_env(token)),
            ]);
        }
        let p = self.list.iter().find(|p| p.name == name);
        if p.is_some_and(|p| p.own)
            && let Some(base) = http_base
        {
            return self.http_entry(base, name, token);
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
            let fut = self.own.get().map(|f| f(&worker, &tool, &args));
            match fut {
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
        if self.seimei_mcp_attaches() > after {
            return true;
        }
        let deadline = tokio::time::Instant::now() + timeout;
        loop {
            let notified = self.seimei_mcp_notify.notified();
            if self.seimei_mcp_attaches() > after {
                return true;
            }
            let left = deadline.saturating_duration_since(tokio::time::Instant::now());
            if left.is_zero() {
                return self.seimei_mcp_attaches() > after;
            }
            if tokio::time::timeout(left, notified).await.is_err() {
                return self.seimei_mcp_attaches() > after;
            }
        }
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
            let key = (token.to_string(), plugin.to_string(), msg["params"]["requestId"].to_string());
            if let Some((_, h)) = self.http_inflight.lock().unwrap().remove(&key) {
                h.abort();
            }
            return Ok(None);
        }
        if plugin == "seimei" {
            if grant.worker.is_some() {
                return Err(McpError::Forbidden);
            }
            if self.seimei.get().is_none() {
                return Err(McpError::NotFound);
            }
        } else if plugin == "shikigami" {
            if grant.worker.is_none() {
                return Err(McpError::Forbidden);
            }
        } else if !self.specs.contains_key(plugin) {
            return Err(McpError::NotFound);
        }
        let req_key = msg.get("id").map(|id| (token.to_string(), plugin.to_string(), id.to_string()));
        let me = self.clone();
        let plugin_owned = plugin.to_string();
        let approvals = approvals.clone();
        let task = tokio::spawn(async move {
            let session =
                Local { state: &me.state, approvals: &approvals, who: &grant.who, worker: grant.worker.as_deref() };
            let target = match plugin_owned.as_str() {
                "seimei" => McpTarget::Seimei(&me),
                "shikigami" => McpTarget::Shikigami(&me, grant.worker.as_deref().unwrap_or("")),
                _ => McpTarget::Spec(me.specs.get(&plugin_owned)?),
            };
            let me2 = me.clone();
            let p = plugin_owned.clone();
            dispatch_mcp(target, msg, |tool, args| async move { me2.call(&p, &tool, &args, &session).await }).await
        });
        struct HttpCallGuard {
            plugins: Arc<Plugins>,
            key: Option<(String, String, String)>,
            seq: u64,
            handle: tokio::task::AbortHandle,
        }
        impl Drop for HttpCallGuard {
            fn drop(&mut self) {
                if let Some(key) = &self.key {
                    let mut inflight = self.plugins.http_inflight.lock().unwrap();
                    if inflight.get(key).is_some_and(|(s, _)| *s == self.seq) {
                        inflight.remove(key);
                    }
                }
                self.handle.abort();
            }
        }
        let seq = self.http_seq.fetch_add(1, Ordering::Relaxed);
        let handle = task.abort_handle();
        if let Some(key) = &req_key {
            self.http_inflight.lock().unwrap().insert(key.clone(), (seq, handle.clone()));
        }
        let _guard = HttpCallGuard { plugins: self.clone(), key: req_key, seq, handle };
        Ok(task.await.ok().flatten())
    }
    fn link_env(&self, token: &str) -> Value {
        json!({"SEIMEI_SOCKET": self.socket.display().to_string(), "SEIMEI_TOKEN": token,
            "SEIMEI_STATE": self.state.display().to_string()})
    }
    pub fn allowed(&self, groups: Option<&[String]>) -> Vec<String> {
        self.wanted(groups).filter(|p| p.own).map(|p| format!("mcp__{}", p.name)).collect()
    }
    pub fn prompt(&self, groups: Option<&[String]>) -> String {
        let parts: Vec<&str> = self.wanted(groups).map(|p| p.prompt.as_str()).filter(|p| !p.is_empty()).collect();
        parts.join("\n\n")
    }
    pub fn worker_notes(&self) -> String {
        let notes: Vec<&str> = self.list.iter().map(|p| p.worker_note.as_str()).filter(|n| !n.is_empty()).collect();
        notes.join("\n")
    }
    pub fn env(&self, name: &str) -> Vec<(String, String)> {
        let own = ("SEIMEI_SESSION".to_string(), name.to_string());
        std::iter::once(own).chain(self.made.iter().flat_map(|(_, b)| b.env(name))).collect()
    }
    pub fn wrap(&self, name: &str, argv: Vec<String>) -> Vec<String> {
        self.made.iter().fold(argv, |argv, (_, b)| b.wrap(name, argv))
    }
    pub fn triggers(&self) -> Vec<(&'static str, &'static str)> {
        self.made.iter().flat_map(|(_, b)| b.triggers().iter().copied()).collect()
    }
    pub fn check_trigger(&self, trigger: &str, target: &str) -> Result<(), String> {
        let owner = self.made.iter().find(|(_, b)| b.triggers().iter().any(|(t, _)| *t == trigger));
        owner.map_or(Ok(()), |(_, b)| b.check_trigger(trigger, target))
    }
    pub async fn watch(&self, watches: &Watches) {
        let rules = watches.rules();
        let futs = self
            .made
            .iter()
            .filter(|(_, b)| rules.iter().any(|r| b.triggers().iter().any(|(t, _)| r["trigger"] == *t)))
            .map(|(_, b)| b.watch(watches, &self.state));
        futures_util::future::join_all(futs).await;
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
        let (_, b) = self.made.iter().find(|(n, _)| *n == plugin)?;
        b.hook(target, headers, body, ctx).await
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
        let (_, b) = self.made.iter().find(|(n, b)| *n == panel || b.panel().is_some_and(|p| p.id == panel))?;
        Some(b.panel_action(action, id, body).await)
    }
    #[cfg(unix)]
    pub fn bind_socket(&self) -> Option<seimei_proto::local::LocalListener> {
        let _ = std::fs::remove_file(&self.socket);
        let listener = match seimei_proto::local::LocalListener::bind(&self.socket) {
            Ok(l) => l,
            Err(e) => {
                eprintln!("seimei: plugin socket {}: {e}", self.socket.display());
                return None;
            }
        };
        let _ = crate::util::set_mode(&self.socket, 0o600);
        Some(listener)
    }
    #[cfg(not(unix))]
    pub fn bind_socket(&self) -> Option<seimei_proto::local::LocalListener> {
        let _ = std::fs::remove_file(&self.socket);
        None
    }
    pub async fn listen(self: Arc<Self>, approvals: Arc<Approvals>) {
        let Some(listener) = self.bind_socket() else {
            return;
        };
        self.listen_on(listener, approvals).await;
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
                let (me2, approvals2) = (me.clone(), approvals.clone());
                serve_lines(rd, wr, move |req: Value| {
                    let (me, approvals) = (me2.clone(), approvals2.clone());
                    async move { Some(me.socket_reply(&req, pid, &approvals).await) }
                })
                .await;
            });
        }
    }
    async fn socket_reply(self: &Arc<Self>, req: &Value, pid: Option<u32>, approvals: &Arc<Approvals>) -> Value {
        let grant = self.tokens.lock().unwrap().get(req["token"].as_str().unwrap_or("")).cloned();
        let mine = |g: &Grant| matches!((pid, &g.root), (Some(p), Some(r)) if r.holds(p));
        match (grant, req["op"].as_str()) {
            (None, Some("call")) if req["plugin"] == "session" => {
                let (tool, args) = (req["tool"].as_str().unwrap_or("").to_string(), req["args"].clone());
                let me = self.clone();
                let run = move || Some(me.share.get()?(pid?, &tool, &args));
                match tokio::task::spawn_blocking(run).await.ok().flatten() {
                    Some(r) => json!({"result": r}),
                    None => json!({"error": "seimei cannot tell which session this is"}),
                }
            }
            (None, _) => json!({"error": "unknown session"}),
            (Some(g), _) if !mine(&g) => json!({"error": "not this session's process"}),
            (Some(g), Some("mcp")) => {
                if req["plugin"].as_str() == Some("shikigami") {
                    let Some(worker) = g.worker.as_deref().filter(|_| g.plugins.iter().any(|p| p == "shikigami"))
                    else {
                        return json!({"error": "this session has no shikigami tools"});
                    };
                    let r = dispatch_mcp(McpTarget::Shikigami(self, worker), req["message"].clone(), |_, _| async {
                        Value::Null
                    })
                    .await;
                    json!({"result": r})
                } else {
                    let ok =
                        self.seimei.get().is_some() && g.worker.is_none() && g.plugins.iter().any(|p| p == "seimei");
                    if !ok {
                        return json!({"error": "this session has no seimei tools"});
                    }
                    let r = dispatch_mcp(McpTarget::Seimei(self), req["message"].clone(), |_, _| async { Value::Null })
                        .await;
                    json!({"result": r})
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
                    let (tool, args) = (req["tool"].as_str().unwrap_or(""), &req["args"]);
                    let got = match self.own.get().map(|f| f(w, tool, args)) {
                        Some(fut) => fut.await,
                        None => None,
                    };
                    match got {
                        Some(r) => json!({"result": r}),
                        None => json!({"error": "this session has no shikigami tools"}),
                    }
                } else {
                    let session = Local { state: &self.state, approvals, who: &g.who, worker: g.worker.as_deref() };
                    let (tool, args) = (req["tool"].as_str().unwrap_or(""), &req["args"]);
                    json!({"result": self.call(plugin, tool, args, &session).await})
                }
            }
            (Some(Grant { who, worker, .. }), Some("card")) => {
                let c = &req["card"];
                let what = json!({"action": c["action"].as_str().unwrap_or("plugin"),
                    "target": c["target"].as_str().unwrap_or(""), "detail": c["detail"].as_str().unwrap_or("")});
                json!({"outcome": approvals.hold(what, &who, worker.as_deref()).await})
            }
            _ => json!({"error": "unknown op"}),
        }
    }
}
pub type Fut<'a, T> = std::pin::Pin<Box<dyn Future<Output = T> + Send + 'a>>;
pub trait Session: Send + Sync {
    fn state(&self) -> &Path;
    fn card(&self, what: Value) -> Fut<'_, Result<String, String>>;
}
pub fn int(v: &Value) -> Result<i64, String> {
    match v {
        Value::Number(n) => n.as_i64().or(n.as_f64().map(|f| f as i64)).ok_or(format!("not an integer: {n}")),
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
        let n = match req(a, k)? {
            Value::Number(n) => n.as_f64(),
            Value::String(s) => super::strip(s).parse().ok(),
            _ => None,
        };
        n.ok_or_else(|| format!("{k} must be a number"))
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
        tokio::task::spawn_blocking(f).await.expect("a plugin blocking task")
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
const SHOTS_KEPT: usize = 30;
pub fn shot_file(folder: &Path, data: &[u8], mime: &str) -> Result<PathBuf, String> {
    use crate::util::DirBuilderExt;
    let _ = std::fs::DirBuilder::new().mode(0o700).create(folder);
    let t = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default();
    let stamp = chrono::Local::now().format("%Y%m%d-%H%M%S");
    let ext = if mime == "image/png" { ".png" } else { ".jpg" };
    let path = folder.join(format!("{stamp}-{:06}{ext}", (t.as_nanos() % 1_000_000) as u64));
    std::fs::write(&path, data).map_err(|e| e.to_string())?;
    let mut all: Vec<PathBuf> =
        std::fs::read_dir(folder).map_err(|e| e.to_string())?.flatten().map(|e| e.path()).collect();
    all.sort();
    let extra = all.len().saturating_sub(SHOTS_KEPT);
    for old in &all[..extra] {
        let _ = std::fs::remove_file(old);
    }
    Ok(path)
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
        Box::pin(self.ask(what))
    }
}
const LOST: &str = "seimei restarted, ask again";
impl Remote {
    async fn request(&self, req: Value) -> Option<Value> {
        ipc::request(Path::new(&self.socket), &req, None).await.ok()
    }
    async fn ask(&self, what: Value) -> Result<String, String> {
        let reply = self.request(json!({"token": self.token, "op": "card", "card": what})).await;
        reply.and_then(|r| r["outcome"].as_str().map(String::from)).ok_or_else(|| LOST.into())
    }
    async fn forward(&self, tool: &str, args: &Value) -> Value {
        let req = json!({"token": self.token, "op": "call", "plugin": self.plugin, "tool": tool, "args": args});
        let reply = self.request(req).await.unwrap_or_default();
        match reply.get("result") {
            Some(r) => r.clone(),
            None => crate::tools::text(reply["error"].as_str().unwrap_or(LOST), true),
        }
    }
}
enum McpTarget<'a> {
    Seimei(&'a Plugins),
    Shikigami(&'a Plugins, &'a str),
    Spec(&'a Value),
}
async fn dispatch_mcp<F, Fut>(target: McpTarget<'_>, msg: Value, call: F) -> Option<Value>
where
    F: FnOnce(String, Value) -> Fut,
    Fut: Future<Output = Value>,
{
    match target {
        McpTarget::Seimei(p) => {
            if matches!(msg["method"].as_str(), Some("initialize" | "tools/list" | "tools/call")) {
                p.record_seimei_mcp_attach();
            }
            p.seimei.get()?(msg).await
        }
        McpTarget::Shikigami(p, worker) => p.serve_shikigami(worker, msg).await,
        McpTarget::Spec(spec) => crate::tools::serve(spec, msg, call).await,
    }
}
async fn serve_lines<R, W, F, Fut>(rd: R, wr: Arc<tokio::sync::Mutex<W>>, handle: F)
where
    R: tokio::io::AsyncRead + Unpin,
    W: tokio::io::AsyncWrite + Unpin + Send + 'static,
    F: Fn(Value) -> Fut + Send + Sync + Clone + 'static,
    Fut: Future<Output = Option<Value>> + Send + 'static,
{
    let running: Arc<Mutex<HashMap<String, tokio::task::AbortHandle>>> = Arc::default();
    let mut seq: u64 = 0;
    let mut lines = tokio::io::BufReader::new(rd).lines();
    while let Ok(Some(line)) = lines.next_line().await {
        let Ok(msg) = serde_json::from_str::<Value>(&line) else { continue };
        if msg["method"] == "notifications/cancelled" {
            if let Some(h) = running.lock().unwrap().remove(&msg["params"]["requestId"].to_string()) {
                h.abort();
            }
            continue;
        }
        // Track every in-flight task (including socket calls with no JSON-RPC id) so EOF aborts pending cards.
        let key = msg.get("id").map(|i| i.to_string()).unwrap_or_else(|| {
            seq += 1;
            format!("anon:{seq}")
        });
        let (wr2, running2, handle2, key2) = (wr.clone(), running.clone(), handle.clone(), key.clone());
        let task = tokio::spawn(async move {
            if let Some(r) = handle2(msg).await {
                let mut out = wr2.lock().await;
                let _ = out.write_all(ipc::line(&r).as_bytes()).await;
                let _ = out.flush().await;
            }
            running2.lock().unwrap().remove(&key2);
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
    let forward_raw = matches!(name, "seimei" | "shikigami");
    let (spec, local) = if forward_raw {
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
                let own = cfg
                    .get("plugins")
                    .and_then(|p| p.get(name))
                    .and_then(|t| t.as_table())
                    .cloned()
                    .unwrap_or_default();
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
    let handler = move |msg: Value| {
        let (spec, local, remote) = (spec.clone(), local.clone(), remote.clone());
        async move {
            if let Some(spec) = spec {
                let (local, remote) = (local.clone(), remote.clone());
                dispatch_mcp(McpTarget::Spec(&spec), msg, |tool, args| async move {
                    match &local {
                        Some(b) => b.call(&tool, &args, remote.as_ref()).await,
                        None => remote.forward(&tool, &args).await,
                    }
                })
                .await
            } else {
                let id = msg.get("id").cloned();
                id.as_ref()?;
                let req = json!({"token": remote.token, "op": "mcp", "plugin": remote.plugin, "message": msg});
                let got = remote.request(req).await.unwrap_or_default();
                Some(match got.get("result") {
                    Some(r) if !r.is_null() => r.clone(),
                    _ => {
                        json!({"jsonrpc": "2.0", "id": id.unwrap_or(Value::Null), "error": {"code": -32603, "message": got["error"].as_str().unwrap_or(LOST)}})
                    }
                })
            }
        }
    };
    serve_lines(tokio::io::stdin(), out, handler).await;
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;
    struct Dummy;
    impl Builtin for Dummy {
        fn call<'a>(&'a self, tool: &'a str, args: &'a Value, session: &'a dyn Session) -> Fut<'a, Value> {
            if tool == "hold" {
                return Box::pin(async move {
                    let out = session.card(json!({"action": "hold", "target": "t", "detail": "d"})).await;
                    crate::tools::text(&out.unwrap_or_else(|e| e), false)
                });
            }
            let msg = format!("{tool}:{}", args["x"].as_str().unwrap_or(""));
            Box::pin(async move { crate::tools::text(&msg, false) })
        }
    }
    fn dummy_factory() -> Factory {
        Factory {
            name: "dummy",
            what: "test",
            needs: "",
            found: || true,
            manifest: "command = \"seimei\"\nargs = [\"plugin\", \"dummy\"]\n",
            prompt: "",
            spec: r#"{"initialize":{"protocolVersion":"2024-11-05","capabilities":{"tools":{}},"serverInfo":{"name":"dummy","version":"1"}},"tools":[{"name":"echo","description":"echo","inputSchema":{"type":"object"}},{"name":"hold","description":"hold","inputSchema":{"type":"object"}}]}"#,
            hosted: true,
            make: |_, _| Ok(Arc::new(Dummy)),
        }
    }
    fn setup(tag: &str) -> (PathBuf, Arc<Plugins>, Arc<Approvals>, Arc<EventLog>) {
        let dir = std::env::temp_dir().join(format!("seimei-{tag}-{}", crate::util::uuid4()));
        std::fs::create_dir_all(&dir).unwrap();
        let cfg: toml::Table = "enabled = [\"dummy\"]\n".parse().unwrap();
        let plugins = Arc::new(Plugins::load_at(&cfg, &dir, "seimei", &[dummy_factory()]));
        plugins.set_http_base("http://127.0.0.1:8417".into());
        let events = Arc::new(EventLog::open(&dir.join("events.jsonl")).unwrap());
        let approvals = Arc::new(Approvals::new(events.clone()));
        (dir, plugins, approvals, events)
    }
    #[cfg(unix)]
    #[test]
    fn a_root_is_its_process_not_its_pid() {
        let me = std::process::id();
        assert!(Root::of(me).holds(me));
        assert!(!Root { pid: me, start: Some(1) }.holds(me));
        assert!(!Root::of(u32::MAX).holds(me));
    }
    #[tokio::test]
    async fn http_mcp_serves_in_process_and_enforces_token_and_grants() {
        let (dir, plugins, approvals, _) = setup("http-mcp");
        let servers = plugins.servers("seimei", None, None);
        assert_eq!(servers["dummy"]["type"], "http");
        assert_eq!(servers["dummy"]["url"], "http://127.0.0.1:8417/_mcp/dummy");
        let token = servers["dummy"]["headers"]["Authorization"].as_str().unwrap().strip_prefix("Bearer ").unwrap();
        let stdio = plugins.stdio_servers("seimei", None, None);
        assert_eq!(stdio["dummy"]["command"], "seimei");
        assert_eq!(stdio["dummy"]["args"], json!(["plugin", "dummy"]));
        async fn call(
            p: &Arc<Plugins>,
            a: &Arc<Approvals>,
            plugin: &str,
            token: &str,
            msg: Value,
        ) -> Result<Option<Value>, McpError> {
            p.handle_http_mcp(plugin, token, msg, a).await
        }
        assert_eq!(
            call(&plugins, &approvals, "dummy", "wrong", json!({"jsonrpc":"2.0","id":1,"method":"ping"})).await,
            Err(McpError::Unauthorized)
        );
        assert_eq!(
            call(&plugins, &approvals, "other", token, json!({"jsonrpc":"2.0","id":1,"method":"ping"})).await,
            Err(McpError::Forbidden)
        );
        let init = call(
            &plugins,
            &approvals,
            "dummy",
            token,
            json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-03-26"}}),
        )
        .await
        .unwrap()
        .unwrap();
        assert_eq!(init["result"]["protocolVersion"], "2025-03-26");
        assert!(
            call(&plugins, &approvals, "dummy", token, json!({"jsonrpc":"2.0","method":"notifications/initialized"}))
                .await
                .unwrap()
                .is_none()
        );
        let list = call(&plugins, &approvals, "dummy", token, json!({"jsonrpc":"2.0","id":2,"method":"tools/list"}))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(list["result"]["tools"][0]["name"], "echo");
        let got = call(
            &plugins,
            &approvals,
            "dummy",
            token,
            json!({"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"echo","arguments":{"x":"hi"}}}),
        )
        .await
        .unwrap()
        .unwrap();
        assert_eq!(got["result"]["content"][0]["text"], "echo:hi");
        let ping = call(&plugins, &approvals, "dummy", token, json!({"jsonrpc":"2.0","id":4,"method":"ping"}))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(ping["result"], json!({}));
        let _ = std::fs::remove_dir_all(&dir);
    }
    #[tokio::test]
    async fn http_mcp_cancels_inflight_cards_and_revokes_worker_tokens() {
        let (dir, plugins, approvals, events) = setup("http-mcp-cancel");
        let token = plugins.servers("worker", Some("w1"), None)["dummy"]["headers"]["Authorization"]
            .as_str()
            .unwrap()
            .strip_prefix("Bearer ")
            .unwrap()
            .to_string();
        let (p1, t1, a1) = (plugins.clone(), token.clone(), approvals.clone());
        let call = tokio::spawn(async move {
            p1.handle_http_mcp(
                "dummy",
                &t1,
                json!({"jsonrpc":"2.0","id":9,"method":"tools/call","params":{"name":"hold","arguments":{}}}),
                &a1,
            )
            .await
        });
        for _ in 0..100 {
            if events.before(None, 20).iter().any(|e| e["type"] == "approval") {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        assert!(events.before(None, 20).iter().any(|e| e["type"] == "approval"));
        let cancel = plugins
            .handle_http_mcp(
                "dummy",
                &token,
                json!({"jsonrpc":"2.0","method":"notifications/cancelled","params":{"requestId":9}}),
                &approvals,
            )
            .await;
        assert_eq!(cancel, Ok(None));
        assert_eq!(tokio::time::timeout(std::time::Duration::from_secs(2), call).await.unwrap().unwrap(), Ok(None));
        for _ in 0..50 {
            if events.before(None, 20).iter().any(|e| e["type"] == "approval_done" && e["outcome"] == "cancelled") {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        assert!(events.before(None, 20).iter().any(|e| e["type"] == "approval_done" && e["outcome"] == "cancelled"));
        plugins.forget("worker", Some("w1"));
        assert_eq!(
            plugins
                .handle_http_mcp("dummy", &token, json!({"jsonrpc":"2.0","id":10,"method":"ping"}), &approvals)
                .await,
            Err(McpError::Unauthorized)
        );
        let token2 = plugins.servers("worker", Some("w1"), None)["dummy"]["headers"]["Authorization"]
            .as_str()
            .unwrap()
            .strip_prefix("Bearer ")
            .unwrap()
            .to_string();
        assert_ne!(token, token2);
        let ok = plugins
            .handle_http_mcp("dummy", &token2, json!({"jsonrpc":"2.0","id":11,"method":"ping"}), &approvals)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(ok["result"], json!({}));
        let bad_cfg: toml::Table = "enabled = [\"../escape\", \"a/b\"]\n".parse().unwrap();
        assert!(Plugins::load_at(&bad_cfg, &dir, "seimei", &[]).names().is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }
    #[tokio::test]
    async fn seimei_mcp_attach_detects_missing_and_attached_dispatcher_tools() {
        let dir = std::env::temp_dir().join(format!("seimei-mcp-attach-{}", crate::util::uuid4()));
        std::fs::create_dir_all(&dir).unwrap();
        let events = Arc::new(EventLog::open(&dir.join("events.jsonl")).unwrap());
        let approvals = Arc::new(Approvals::new(events));
        let plugins = Arc::new(Plugins::load_at(&toml::Table::new(), &dir, "seimei", &[]));
        plugins.set_http_base("http://127.0.0.1:8417".into());
        let _ = plugins.seimei.set(Box::new(|msg| {
            Box::pin(async move {
                let id = msg.get("id").cloned().unwrap_or(Value::Null);
                Some(json!({"jsonrpc": "2.0", "id": id, "result": {"tools": []}}))
            })
        }));
        let before = plugins.seimei_mcp_attaches();
        assert!(!plugins.wait_seimei_mcp_attach(before, std::time::Duration::from_millis(40)).await);
        let own = plugins.own_server("seimei", None);
        let token = own["headers"]["Authorization"].as_str().unwrap().strip_prefix("Bearer ").unwrap().to_string();
        let (p2, a2) = (plugins.clone(), approvals.clone());
        tokio::spawn(async move {
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
            let _ = p2
                .handle_http_mcp("seimei", &token, json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list"}), &a2)
                .await;
        });
        assert!(plugins.wait_seimei_mcp_attach(before, std::time::Duration::from_secs(2)).await);
        assert!(plugins.seimei_mcp_attaches() > before);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
