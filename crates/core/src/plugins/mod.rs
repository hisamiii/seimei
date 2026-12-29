//! Plugins: optional groups of tools on top of seimei's core, each enabled in config.toml ([plugins] in docs/config.md).
//!
//! Each plugin is an MCP server named after it (tools mcp__<name>__<tool>) that the harness starts for each session that has it: a built-in as `seimei plugin <name>`, an external one from ~/.config/seimei/plugins/<name>/plugin.toml.
//! seimei has every enabled plugin; a shikigami gets the ones summon grants it.
//! A plugin raises a card through seimei's socket with its session's token: the card names that session, and a plugin cannot answer cards.

pub mod link;

use std::any::Any;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

use serde_json::{Map, Value, json};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt};

use crate::approvals::Approvals;
use crate::audit::Audit;
use crate::events::EventLog;
use crate::util::{config_file, token_urlsafe};
use crate::watches::Watches;

/// Context passed to a built-in plugin's inbound HTTP hook.
pub struct HookContext<'a> {
    pub audit: &'a Audit,
    pub wake: &'a (dyn Fn(&str) + Send + Sync),
}

/// Response from a built-in plugin's inbound HTTP hook.
pub struct HookReply {
    pub status: u16,
    pub body: Value,
}

/// A plugin built into the binary, from its crate under plugins/: what it ships and how it is made.
#[derive(Clone, Copy)]
pub struct Factory {
    pub name: &'static str,
    /// For setup's list: what it does, and what it needs on the machine.
    pub what: &'static str,
    pub needs: &'static str,
    /// Whether what it needs looks present here, for setup's hint.
    pub found: fn() -> bool,
    /// Its plugin.toml and its prompt section.
    pub manifest: &'static str,
    pub prompt: &'static str,
    /// Its MCP server as the harness sees it: {"initialize", "tools"} as JSON.
    pub spec: &'static str,
    /// Its tools run inside seimei (they share a connector), and its `seimei plugin` process forwards each call.
    pub hosted: bool,
    /// The plugin from its [plugins.<name>] table and seimei's state folder, in seimei or in its own process; Err keeps it off.
    pub make: Make,
}

/// Declarative action button attached to a plugin panel or one of its items.
#[derive(Clone, Debug, Default, serde::Serialize)]
pub struct PanelAction {
    pub id: String,
    pub label: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub confirm: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub style: Option<String>,
}

/// One row/item inside a declarative plugin UI panel.
#[derive(Clone, Debug, Default, serde::Serialize)]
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

/// Named group of items inside a declarative plugin UI panel.
#[derive(Clone, Debug, Default, serde::Serialize)]
pub struct PanelSection {
    pub id: String,
    pub title: String,
    pub items: Vec<PanelItem>,
}

/// Compact declarative UI panel served over `/api/panels` and SSE `panels` updates.
#[derive(Clone, Debug, Default, serde::Serialize)]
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

/// How a Factory makes its plugin.
pub type Make = fn(&toml::Table, &Path) -> Result<Arc<dyn Builtin>, String>;
/// A line for the dispatcher: (text, urgent, key).
pub type Notify = Box<dyn Fn(&str, bool, &str) + Send + Sync>;

/// A built-in plugin once made. Only `call` is required; the rest are hooks into seimei a plugin may use.
pub trait Builtin: Any + Send + Sync {
    /// One tool call, for the session it serves: the tool's result, errors as an error result.
    fn call<'a>(&'a self, tool: &'a str, args: &'a Value, session: &'a dyn Session) -> Fut<'a, Value>;
    /// Its prompt section when it depends on the machine (config [host] about); None keeps the shipped one.
    fn prompt(&self, _about: &str) -> Option<String> {
        None
    }
    /// plugin.toml's worker_note, with what only the plugin knows filled in.
    fn worker_note(&self, note: &str) -> String {
        note.to_string()
    }
    /// Environment for every session (seimei's own and each shikigami's), whether it has the plugin or not.
    fn env(&self, _session: &str) -> Vec<(String, String)> {
        vec![]
    }
    /// How a session's command runs when it opens in a terminal (a release or a loan).
    fn wrap(&self, _session: &str, argv: Vec<String>) -> Vec<String> {
        argv
    }
    /// Watch triggers it adds: (name, what fires it).
    fn triggers(&self) -> &'static [(&'static str, &'static str)] {
        &[]
    }
    /// Whether a watch rule on one of its triggers makes sense; Err says why not.
    fn check_trigger(&self, _trigger: &str, _target: &str) -> Result<(), String> {
        Ok(())
    }
    /// One watch tick while a rule uses one of its triggers.
    fn watch<'a>(&'a self, _watches: &'a Watches, _state: &'a Path) -> Fut<'a, ()> {
        Box::pin(async {})
    }
    /// Its background work inside seimei (a connector's socket, a watcher), started once when the server is up.
    fn start(self: Arc<Self>, _host: Arc<Host>) {}
    /// Which variant of its spec its `seimei plugin` process serves (the desktop: one per window manager), for a spec that is a map of them.
    fn variant(&self) -> Option<String> {
        None
    }
    /// The stop key: end what it is driving; what it stopped, for the dispatcher ("" for nothing).
    fn halt(&self) -> String {
        String::new()
    }
    /// The desktop's windows, when it drives them: sessions opened in a terminal use them.
    fn windows(self: Arc<Self>) -> Option<Arc<dyn Windows>> {
        None
    }
    /// An inbound HTTP webhook (`POST /hooks/<plugin>/<target>`): None when this plugin handles no hooks.
    fn hook<'a>(
        &'a self,
        _target: &'a str,
        _headers: &'a http::HeaderMap,
        _body: &'a [u8],
        _ctx: &'a HookContext<'a>,
    ) -> Fut<'a, Option<HookReply>> {
        Box::pin(async { None })
    }
    /// Declarative UI panel exposed via `/api/panels`; None when this plugin has no panel.
    fn panel(&self) -> Option<Panel> {
        None
    }
    /// Handle an action invoked from `/api/panels/{panel}/{action}`.
    fn panel_action<'a>(&'a self, _action: &'a str, _id: &'a str, _body: &'a Value) -> Fut<'a, Result<Value, String>> {
        Box::pin(async { Err("panel action not supported".into()) })
    }
}

/// The desktop's windows, as the worker pool uses them for a session it opens in a terminal.
pub trait Windows: Send + Sync {
    /// Whether a window seimei opened is still there; None when it cannot tell.
    fn window_open(&self, id: &Value) -> Option<bool>;
    /// Runs a command on the desktop (on seimei's own workspace, or the user's); the window it opened, when known.
    fn spawn<'a>(&'a self, command: &'a str, own_workspace: bool) -> Fut<'a, Result<Option<Value>, String>>;
}

/// What a plugin's background work in seimei may use.
pub struct Host {
    pub state: PathBuf,
    /// A dev server: connector sockets get their -dev names.
    pub dev: bool,
    pub events: Arc<EventLog>,
    pub approvals: Arc<Approvals>,
    /// A line for the dispatcher, batched with the others.
    pub notify: Notify,
    /// A line for the dispatcher at once, unbatched.
    pub note: Box<dyn Fn(&str) + Send + Sync>,
}
/// What an external entry may pass on to the harness (its mcpServers format).
const MCP_KEYS: [&str; 6] = ["type", "command", "args", "env", "url", "headers"];

/// Runs a shikigami's own tool for it: (worker id, tool, args) to the tool's result, None for no such worker.
pub type OwnTools = Box<dyn Fn(&str, &str, &Value) -> Fut<'static, Option<Value>> + Send + Sync>;
/// Builds the shikigami MCP server spec for one worker id (filtering worker-only tools like message_peer).
pub type OwnSpec = Box<dyn Fn(&str) -> Option<Value> + Send + Sync>;
/// show_image and send_file for one of the user's own sessions: (the caller's pid, tool, args) to the tool's result.
pub type ShareTools = Box<dyn Fn(u32, &str, &Value) -> Value + Send + Sync>;
/// The dispatcher's own MCP server: one JSON-RPC message to its response, None for a notification or when seimei is shutting down.
pub type SeimeiTools = Box<dyn Fn(Value) -> Fut<'static, Option<Value>> + Send + Sync>;

/// One enabled plugin: its MCP server entry and the text it adds to the prompts.
pub struct Plugin {
    pub name: String,
    /// The server entry for the harness, without the session's env.
    mcp: Map<String, Value>,
    prompt: String,
    worker_note: String,
    /// Built in: its risky tools carry their own cards. An external server's calls ask like the rest.
    own: bool,
    /// It gets seimei's socket and a session token.
    linked: bool,
}

type HttpInflightKey = (String, String, String);
type HttpInflight = HashMap<HttpInflightKey, (u64, tokio::task::AbortHandle)>;

/// The enabled plugins, built once from config at startup.
pub struct Plugins {
    list: Vec<Plugin>,
    /// The enabled built-ins that are Factories, made.
    made: Vec<(&'static str, Arc<dyn Builtin>)>,
    /// The parsed MCP specs for built-in plugins (variant-resolved), for in-process HTTP MCP.
    specs: HashMap<String, Value>,
    state: PathBuf,
    socket: PathBuf,
    /// The seimei binary the built-ins run as.
    exe: String,
    /// Base URL for in-process HTTP MCP (e.g. "http://127.0.0.1:8417"); None uses stdio.
    http_base: OnceLock<String>,
    /// Session tokens and what each may do.
    tokens: Mutex<HashMap<String, Grant>>,
    /// In-flight HTTP MCP calls keyed by (token, plugin, requestId) so notifications/cancelled aborts them.
    http_inflight: Mutex<HttpInflight>,
    http_seq: AtomicU64,
    /// Counts dispatcher `seimei` MCP handshakes/listings so startup can detect tool-less sessions.
    seimei_mcp_attaches: AtomicU64,
    seimei_mcp_notify: tokio::sync::Notify,
    /// The shikigami's own tools, for a session that reaches them through the socket; set by the worker pool.
    pub own: OnceLock<OwnTools>,
    /// Per-worker shikigami MCP spec builder; set by the worker pool.
    pub own_spec: OnceLock<OwnSpec>,
    /// The dispatcher's own tools, for a harness that cannot serve them in-process; set by the server.
    pub seimei: OnceLock<SeimeiTools>,
    /// `seimei mcp` in the user's own sessions; set by the worker pool.
    pub share: OnceLock<ShareTools>,
}

/// Error from an in-process HTTP MCP request.
#[derive(Debug, PartialEq, Eq)]
pub enum McpError {
    /// Missing or unknown session token.
    Unauthorized,
    /// Valid token, but this session was not granted the requested plugin.
    Forbidden,
    /// No built-in plugin with this name.
    NotFound,
}

/// A session token's session: who it is, the plugins it was given, and its agent process.
/// Only that process and its children may use the token (another process of the user's could read it from the plugin's environment).
#[derive(Clone)]
struct Grant {
    who: String,
    worker: Option<String>,
    plugins: Vec<String>,
    root: Option<Root>,
}

/// An agent process: its pid and its start time, so a later process that gets the pid again is not taken for it.
#[derive(Clone)]
struct Root {
    pid: u32,
    start: Option<u64>,
}

impl Root {
    fn of(pid: u32) -> Root {
        Root { pid, start: crate::procfs::stat(pid.into()).map(|s| s.start) }
    }

    /// Whether pid is this process, still running, or runs under it.
    fn holds(&self, pid: u32) -> bool {
        self.start.is_some_and(|s| crate::procfs::alive_with_start(self.pid.into(), s))
            && crate::procfs::descends_from(pid.into(), self.pid.into())
    }
}

/// A built-in's tools inside seimei, for the session a token names: its cards go to the user.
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

/// A plugin.toml: (command, args, prompt file, worker note).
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
    /// The enabled plugins from config [plugins], with the built-ins the binary has; one that cannot load is skipped with a warning.
    pub fn load(cfg: &toml::Table, state: &Path, builtins: &[Factory]) -> Plugins {
        let exe = std::env::current_exe().map(|p| p.display().to_string()).unwrap_or("seimei".into());
        Plugins::load_at(cfg, state, &exe, builtins)
    }

    /// The same, with the built-ins run by exe (a test runs the built seimei, not itself).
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
            if let Some(f) = builtins.iter().find(|f| f.name == name) {
                match out.factory(f, &own, state, exe) {
                    Ok(p) => out.list.push(p),
                    Err(e) => eprintln!("seimei: plugin {name}: {e}; seimei goes on without it"),
                }
                continue;
            }
            match out.plugin(name, &own, &dir) {
                Ok(p) => out.list.push(p),
                Err(e) => eprintln!("seimei: plugin {name}: {e}; seimei goes on without it"),
            }
        }
        let names = out.names();
        eprintln!("seimei: plugins: {}", if names.is_empty() { "none".into() } else { names.join(", ") });
        out
    }

    /// A built-in Factory, made and listed.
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

    /// A made built-in of type T, for the binary's own wiring.
    pub fn get<T: Builtin>(&self, name: &str) -> Option<Arc<T>> {
        let (_, b) = self.made.iter().find(|(n, _)| *n == name)?;
        let any: Arc<dyn Any + Send + Sync> = b.clone();
        any.downcast().ok()
    }

    /// The desktop's windows, when a built-in drives them.
    pub fn windows(&self) -> Option<Arc<dyn Windows>> {
        self.made.iter().find_map(|(_, b)| b.clone().windows())
    }

    /// The stop key: every built-in ends what it is driving; what they stopped, for the dispatcher.
    pub fn halt(&self) -> String {
        let parts: Vec<String> = self.made.iter().map(|(_, b)| b.halt()).filter(|h| !h.is_empty()).collect();
        parts.join(" ")
    }

    /// Starts the built-ins' background work.
    pub fn start(&self, host: Arc<Host>) {
        for (_, b) in &self.made {
            b.clone().start(host.clone());
        }
    }

    fn plugin(&self, name: &str, own: &toml::Table, dir: &Path) -> Result<Plugin, String> {
        if name.is_empty()
            || !name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
        {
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

    /// The computer seimei runs on, from config [host] about: the desktop's prompt names it.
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

    /// A plugin seimei ships (its risky tools carry their own cards), not an external MCP server.
    pub fn own(&self, name: &str) -> bool {
        self.list.iter().any(|p| p.name == name && p.own)
    }

    /// The asked-for groups that are not enabled.
    pub fn unknown(&self, groups: &[String]) -> Vec<String> {
        groups.iter().filter(|g| !self.list.iter().any(|p| p.name == **g)).cloned().collect()
    }

    fn wanted<'a>(&'a self, groups: Option<&'a [String]>) -> impl Iterator<Item = &'a Plugin> {
        self.list.iter().filter(move |p| groups.is_none_or(|g| g.contains(&p.name)))
    }

    /// The session token for who (and worker), given these plugins: the same one for as long as seimei runs.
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

    /// The agent process a session runs in (it starts the session's plugins): set each time the session starts.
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

    /// Clear the session's process root and abort any in-flight HTTP MCP calls, keeping its token for resume.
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

    /// Drop a session's token and abort any in-flight HTTP MCP calls made with it.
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

    /// Where a session's MCP config goes (it holds its plugin token): `id` is "seimei" or a shikigami's id.
    pub fn config_file(&self, id: &str) -> PathBuf {
        self.state.join("mcp").join(format!("{id}.json"))
    }

    /// Enable in-process HTTP MCP serving at `base` (e.g. "http://127.0.0.1:8417").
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

    /// MCP servers for a session: all plugins (seimei, groups None), or the granted groups (a shikigami).
    /// When `http_base` is set, built-in plugins are served in-process over localhost HTTP MCP.
    pub fn servers(&self, who: &str, worker: Option<&str>, groups: Option<&[String]>) -> Map<String, Value> {
        self.build_servers(who, worker, groups, self.http_base.get().map(String::as_str))
    }

    /// The same, always using stdio entries for built-ins (fallback for harnesses without HTTP MCP).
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
        // A session that keeps its token keeps only what it is given now, even when that is no plugin at all.
        let mut tokens = self.tokens.lock().unwrap();
        if let Some(g) = tokens.values_mut().find(|g| g.who == who && g.worker.as_deref() == worker) {
            g.plugins = names.clone();
        }
        drop(tokens);
        let mut cached_token: Option<String> = None;
        for p in self.wanted(groups) {
            if p.own
                && let Some(base) = http_base
            {
                let token = cached_token.get_or_insert_with(|| self.token(who, worker, &names));
                out.insert(p.name.clone(), Value::Object(self.http_entry(base, &p.name, token)));
                continue;
            }
            let mut entry = p.mcp.clone();
            if p.linked {
                let token = cached_token.get_or_insert_with(|| self.token(who, worker, &names)).clone();
                let mut env = self.link_env(token);
                // Which of its specs the process serves (the desktop's tools are named after its window manager).
                if let Some(v) = self.made.iter().find(|(n, _)| *n == p.name).and_then(|(_, b)| b.variant()) {
                    env["SEIMEI_VARIANT"] = json!(v);
                }
                entry.insert("env".into(), env);
            }
            out.insert(p.name.clone(), Value::Object(entry));
        }
        out
    }

    /// A session's own tools as an MCP server, for an agent that cannot be served in-process: a shikigami's (ask, board), or the dispatcher's with no worker.
    /// Call after servers(): its token then carries the granted plugins and these.
    pub fn own_server(&self, who: &str, worker: Option<&str>) -> Map<String, Value> {
        self.build_own_server(who, worker, self.http_base.get().map(String::as_str))
    }

    /// The same, always as a stdio MCP server (fallback for harnesses without HTTP MCP).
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
        if let Some(base) = http_base {
            return self.http_entry(base, own, &token);
        }
        let env = self.link_env(token);
        Map::from_iter([
            ("command".into(), json!(self.exe)),
            ("args".into(), json!(["plugin", own])),
            ("env".into(), env),
        ])
    }

    /// Serves one JSON-RPC message for a shikigami's own MCP server using its per-worker tool list.
    async fn serve_shikigami(&self, worker: &str, msg: Value) -> Option<Value> {
        let spec = self
            .own_spec
            .get()
            .and_then(|f| f(worker))
            .unwrap_or_else(|| crate::tools::shikigami_spec(false, false));
        let worker = worker.to_string();
        crate::tools::serve(&spec, msg, move |tool, args| async move {
            let fut = self.own.get().map(|f| f(&worker, &tool, &args));
            match fut {
                Some(fut) => fut.await.unwrap_or_else(|| crate::tools::text("this session has no shikigami tools", true)),
                None => crate::tools::text("this session has no shikigami tools", true),
            }
        })
        .await
    }

    /// Current count of dispatcher `seimei` MCP attach handshakes (`initialize` / `tools/list` / `tools/call`).
    pub fn seimei_mcp_attaches(&self) -> u64 {
        self.seimei_mcp_attaches.load(Ordering::Acquire)
    }

    /// Records that the dispatcher's harness reached the `seimei` MCP server.
    pub fn record_seimei_mcp_attach(&self) {
        self.seimei_mcp_attaches.fetch_add(1, Ordering::Release);
        self.seimei_mcp_notify.notify_waiters();
    }

    /// Waits up to `timeout` for a new `seimei` MCP attach beyond `after`; returns true when attached.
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

    /// Handle one Streamable HTTP MCP JSON-RPC message in-process, authenticated by the session's bearer token.
    /// Returns Ok(Some(reply)) for requests, Ok(None) for notifications, or Err(McpError) on auth/plugin failure.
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
            if matches!(msg["method"].as_str(), Some("initialize" | "tools/list" | "tools/call")) {
                self.record_seimei_mcp_attach();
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
            if plugin_owned == "seimei" {
                let tools = me.seimei.get()?;
                return tools(msg).await;
            }
            if plugin_owned == "shikigami" {
                let worker = grant.worker?;
                return me.serve_shikigami(&worker, msg).await;
            }
            let spec = me.specs.get(&plugin_owned)?;
            let session =
                Local { state: &me.state, approvals: &approvals, who: &grant.who, worker: grant.worker.as_deref() };
            let (me_ref, plugin_ref, session_ref) = (&me, plugin_owned.as_str(), &session);
            crate::tools::serve(spec, msg, |tool, args| async move {
                me_ref.call(plugin_ref, &tool, &args, session_ref).await
            })
            .await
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

    /// What a linked plugin process gets: seimei's socket, its session's token and the state folder.
    fn link_env(&self, token: String) -> Value {
        json!({"SEIMEI_SOCKET": self.socket.display().to_string(), "SEIMEI_TOKEN": token,
            "SEIMEI_STATE": self.state.display().to_string()})
    }

    /// The tool names that need no permission card: the built-ins carry their own.
    pub fn allowed(&self, groups: Option<&[String]>) -> Vec<String> {
        self.wanted(groups).filter(|p| p.own).map(|p| format!("mcp__{}", p.name)).collect()
    }

    /// The prompt sections of the plugins in `groups` (all when None).
    pub fn prompt(&self, groups: Option<&[String]>) -> String {
        let parts: Vec<&str> = self.wanted(groups).map(|p| p.prompt.as_str()).filter(|p| !p.is_empty()).collect();
        parts.join("\n\n")
    }

    /// The lines each plugin adds to every shikigami's prompt.
    pub fn worker_notes(&self) -> String {
        let notes: Vec<&str> = self.list.iter().map(|p| p.worker_note.as_str()).filter(|n| !n.is_empty()).collect();
        notes.join("\n")
    }

    /// Environment for a session named name (seimei's own and each shikigami's).
    /// SEIMEI_SESSION tells `seimei mcp` it runs in one of seimei's own sessions, which have their own show_image.
    pub fn env(&self, name: &str) -> Vec<(String, String)> {
        let own = ("SEIMEI_SESSION".to_string(), name.to_string());
        std::iter::once(own).chain(self.made.iter().flat_map(|(_, b)| b.env(name))).collect()
    }

    /// How a session's own command runs when it is opened in a terminal (a release or a loan).
    pub fn wrap(&self, name: &str, argv: Vec<String>) -> Vec<String> {
        self.made.iter().fold(argv, |argv, (_, b)| b.wrap(name, argv))
    }

    /// Watch triggers the plugins add: (name, what fires it).
    pub fn triggers(&self) -> Vec<(&'static str, &'static str)> {
        self.made.iter().flat_map(|(_, b)| b.triggers().iter().copied()).collect()
    }

    /// Whether a watch rule's plugin trigger and target make sense; Err says why not.
    pub fn check_trigger(&self, trigger: &str, target: &str) -> Result<(), String> {
        let owner = self.made.iter().find(|(_, b)| b.triggers().iter().any(|(t, _)| *t == trigger));
        owner.map_or(Ok(()), |(_, b)| b.check_trigger(trigger, target))
    }

    /// Every watch tick: fire the plugin triggers some rule uses.
    pub async fn watch(&self, watches: &Watches) {
        let rules = watches.rules();
        let futs = self
            .made
            .iter()
            .filter(|(_, b)| rules.iter().any(|r| b.triggers().iter().any(|(t, _)| r["trigger"] == *t)))
            .map(|(_, b)| b.watch(watches, &self.state));
        futures_util::future::join_all(futs).await;
    }

    /// A hosted plugin's tool call.
    async fn call(&self, plugin: &str, tool: &str, args: &Value, session: &dyn Session) -> Value {
        match self.made.iter().find(|(n, _)| *n == plugin) {
            Some((_, b)) => b.call(tool, args, session).await,
            None => crate::tools::text(&format!("{plugin} is not on"), true),
        }
    }

    /// Dispatches an inbound HTTP webhook (`POST /hooks/<plugin>/<target>`) to the named built-in plugin.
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

    /// Collect declarative UI panels from all enabled built-in plugins.
    pub fn panels(&self) -> Vec<Panel> {
        self.made.iter().filter_map(|(_, b)| b.panel()).collect()
    }

    /// Dispatch a UI panel action to the owning plugin.
    pub async fn panel_action(&self, panel: &str, action: &str, id: &str, body: &Value) -> Option<Result<Value, String>> {
        let (_, b) = self.made.iter().find(|(n, b)| *n == panel || b.panel().is_some_and(|p| p.id == panel))?;
        Some(b.panel_action(action, id, body).await)
    }

    /// Binds the plugin Unix socket before spawning the accept loop, so sessions started next can connect immediately.
    /// Windows has no Unix peer credentials or `/proc` process trees for socket grants; built-in MCP runs over localhost `/_mcp/` instead.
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

    /// The socket plugins raise cards through and forward calls to: one JSON line in, one out. {token, op: "card", card} gets {outcome}; {token, op: "call", plugin, tool, args} runs a hosted plugin's tool and gets its result.
    /// The token must come from its session's process tree, and a call from a session given that plugin.
    pub async fn listen(self: Arc<Self>, approvals: Arc<Approvals>) {
        let Some(listener) = self.bind_socket() else {
            return;
        };
        self.listen_on(listener, approvals).await;
    }

    /// Serves plugin requests on an already-bound Unix socket.
    pub async fn listen_on(self: Arc<Self>, listener: seimei_proto::local::LocalListener, approvals: Arc<Approvals>) {
        while let Ok((sock, _)) = listener.accept().await {
            let (me, approvals) = (self.clone(), approvals.clone());
            #[cfg(unix)]
            let pid = sock.peer_cred().ok().and_then(|c| c.pid()).map(|p| p as u32);
            #[cfg(not(unix))]
            let pid: Option<u32> = None;
            tokio::spawn(async move {
                let (rd, mut wr) = sock.into_split();
                let mut rd = tokio::io::BufReader::new(rd);
                let mut line = String::new();
                if rd.read_line(&mut line).await.is_err() {
                    return;
                }
                let req: Value = serde_json::from_str(&line).unwrap_or_default();
                let grant = me.tokens.lock().unwrap().get(req["token"].as_str().unwrap_or("")).cloned();
                let mine = |g: &Grant| matches!((pid, &g.root), (Some(p), Some(r)) if r.holds(p));
                let reply = match (grant, req["op"].as_str()) {
                    // `seimei mcp` in one of the user's own sessions has no token: its process tree names the session.
                    (None, Some("call")) if req["plugin"] == "session" => {
                        let (tool, args) = (req["tool"].as_str().unwrap_or("").to_string(), req["args"].clone());
                        let me2 = me.clone();
                        let run = move || Some(me2.share.get()?(pid?, &tool, &args));
                        match tokio::task::spawn_blocking(run).await.ok().flatten() {
                            Some(r) => json!({"result": r}),
                            None => json!({"error": "seimei cannot tell which session this is"}),
                        }
                    }
                    (None, _) => json!({"error": "unknown session"}),
                    (Some(g), _) if !mine(&g) => json!({"error": "not this session's process"}),
                    (Some(g), Some("mcp")) => {
                        // Each own server's token only reaches its own tools: dispatcher -> seimei, worker -> shikigami.
                        if req["plugin"].as_str() == Some("shikigami") {
                            let Some(worker) =
                                g.worker.as_deref().filter(|_| g.plugins.iter().any(|p| p == "shikigami"))
                            else {
                                let _ = wr.write_all(b"{\"error\": \"this session has no shikigami tools\"}\n").await;
                                return;
                            };
                            tokio::select! {
                                r = me.serve_shikigami(worker, req["message"].clone()) => json!({"result": r}),
                                _ = rd.read_u8() => return,
                            }
                        } else {
                            let tools =
                                me.seimei.get().filter(|_| g.worker.is_none() && g.plugins.iter().any(|p| p == "seimei"));
                            let Some(tools) = tools else {
                                let _ = wr.write_all(b"{\"error\": \"this session has no seimei tools\"}\n").await;
                                return;
                            };
                            if matches!(req["message"]["method"].as_str(), Some("initialize" | "tools/list" | "tools/call")) {
                                me.record_seimei_mcp_attach();
                            }
                            // The call went away (cancelled, or its session ended): drop it, cards and all.
                            tokio::select! {
                                r = tools(req["message"].clone()) => json!({"result": r}),
                                _ = rd.read_u8() => return,
                            }
                        }
                    }
                    (Some(g), Some("call")) => {
                        let plugin = req["plugin"].as_str().unwrap_or("");
                        if !g.plugins.iter().any(|p| p == plugin) {
                            json!({"error": format!("this session has no {plugin} tools")})
                        } else if plugin == "shikigami" {
                            // Its own tools, as the in-process server runs them: only a shikigami has them.
                            let Some(w) = g.worker.as_deref() else {
                                let _ = wr.write_all(b"{\"error\": \"this session has no shikigami tools\"}\n").await;
                                return;
                            };
                            let (tool, args) = (req["tool"].as_str().unwrap_or(""), &req["args"]);
                            let fut = me.own.get().map(|f| f(w, tool, args));
                            let got = match fut {
                                Some(fut) => fut.await,
                                None => None,
                            };
                            match got {
                                Some(r) => json!({"result": r}),
                                None => json!({"error": "this session has no shikigami tools"}),
                            }
                        } else {
                            let session = Local {
                                state: &me.state,
                                approvals: &approvals,
                                who: &g.who,
                                worker: g.worker.as_deref(),
                            };
                            let (tool, args) = (req["tool"].as_str().unwrap_or(""), &req["args"]);
                            // The call went away (cancelled, or its session ended): drop it, cards and all.
                            tokio::select! {
                                r = me.call(plugin, tool, args, &session) => json!({"result": r}),
                                _ = rd.read_u8() => return,
                            }
                        }
                    }
                    (Some(Grant { who, worker, .. }), Some("card")) => {
                        // Only what a card shows: a plugin cannot make it a permission card or set its expiry.
                        let c = &req["card"];
                        let what = json!({"action": c["action"].as_str().unwrap_or("plugin"),
                            "target": c["target"].as_str().unwrap_or(""), "detail": c["detail"].as_str().unwrap_or("")});
                        // The plugin's call went away (cancelled, or its session ended): the card ends as cancelled.
                        tokio::select! {
                            outcome = approvals.hold(what, &who, worker.as_deref()) => json!({"outcome": outcome}),
                            _ = rd.read_u8() => return,
                        }
                    }
                    _ => json!({"error": "unknown op"}),
                };
                let _ = wr.write_all(format!("{reply}\n").as_bytes()).await;
            });
        }
    }
}

/// A boxed future, for the plugin traits' async methods.
pub type Fut<'a, T> = std::pin::Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// What a built-in's tools need from the session they serve: seimei's state folder, and the user's OK.
pub trait Session: Send + Sync {
    fn state(&self) -> &Path;
    /// Show an Approve/Deny card: approved, denied or expired; Err when seimei cannot be reached.
    fn card(&self, what: Value) -> Fut<'_, Result<String, String>>;
}

/// Parse an integer from a JSON number or trimmed integer string.
pub fn int(v: &Value) -> Result<i64, String> {
    match v {
        Value::Number(n) => n.as_i64().or(n.as_f64().map(|f| f as i64)).ok_or(format!("not an integer: {n}")),
        Value::String(s) => strip(s).parse().map_err(|_| format!("not an integer: {s}")),
        v => Err(format!("not an integer: {v}")),
    }
}

/// Unicode whitespace plus the four ASCII file/group/record/unit separators (\x1c to \x1f).
pub fn space(c: char) -> bool {
    c.is_whitespace() || ('\u{1c}'..='\u{1f}').contains(&c)
}

/// Trim Unicode whitespace and ASCII separators from both ends of `s`.
pub fn strip(s: &str) -> &str {
    s.trim_matches(space)
}

/// Shared MCP tool-argument parsing, reply formatting, and blocking dispatch for built-in plugins.
pub mod args {
    use serde_json::Value;

    use crate::tools::text;
    use crate::util::as_text;

    /// Required JSON argument `k`, or `"<k> is missing"`.
    pub fn req<'a>(a: &'a Value, k: &str) -> Result<&'a Value, String> {
        a.get(k).ok_or_else(|| format!("{k} is missing"))
    }

    /// Required string argument `k` (coerced with `as_text`).
    pub fn req_str(a: &Value, k: &str) -> Result<String, String> {
        req(a, k).map(as_text)
    }

    /// Optional non-empty string argument `k`.
    pub fn opt_str(a: &Value, k: &str) -> Option<String> {
        a.get(k).filter(|v| !v.is_null()).map(as_text).filter(|s| !s.is_empty())
    }

    /// Required integer argument `k` (accepts numbers and trimmed integer strings).
    pub fn req_i64(a: &Value, k: &str) -> Result<i64, String> {
        super::int(req(a, k)?)
    }

    /// Optional integer argument `k` (None when absent or null).
    pub fn opt_i64(a: &Value, k: &str) -> Result<Option<i64>, String> {
        match a.get(k) {
            Some(v) if !v.is_null() => super::int(v).map(Some),
            _ => Ok(None),
        }
    }

    /// Required finite float argument `k` (accepts numbers and trimmed float strings).
    pub fn req_f64(a: &Value, k: &str) -> Result<f64, String> {
        let n = match req(a, k)? {
            Value::Number(n) => n.as_f64(),
            Value::String(s) => super::strip(s).parse().ok(),
            _ => None,
        };
        n.ok_or_else(|| format!("{k} must be a number"))
    }

    /// Optional float argument `k`.
    pub fn opt_f64(a: &Value, k: &str) -> Option<f64> {
        a.get(k).and_then(Value::as_f64)
    }

    /// Wrap a `Result<String, String>` as an MCP text reply.
    pub fn mcp_result(r: Result<String, String>) -> Value {
        match r {
            Ok(t) => text(&t, false),
            Err(e) => text(&e, true),
        }
    }

    /// Wrap a `Result<Value, String>` as an MCP reply, turning `Err` into an error text reply.
    pub fn mcp_value(r: Result<Value, String>) -> Value {
        r.unwrap_or_else(|e| text(&e, true))
    }

    /// Run a blocking plugin task off the async runtime.
    pub async fn run_blocking<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> T {
        tokio::task::spawn_blocking(f).await.expect("a plugin blocking task")
    }
}

/// Defines a built-in plugin's `pub const PLUGIN: Factory` with standard `plugin.toml`, `prompt.md`, and `tools.json` includes.
#[macro_export]
macro_rules! builtin_factory {
    (
        name: $name:expr,
        what: $what:expr,
        needs: $needs:expr,
        found: $found:expr,
        hosted: $hosted:expr,
        $(prompt: $prompt:expr,)?
        $(spec: $spec:expr,)?
        make: $make:expr $(,)?
    ) => {
        pub const PLUGIN: $crate::plugins::Factory = $crate::plugins::Factory {
            name: $name,
            what: $what,
            needs: $needs,
            found: $found,
            manifest: include_str!("../plugin.toml"),
            prompt: $crate::builtin_factory!(@or $($prompt)? ; include_str!("../prompt.md")),
            spec: $crate::builtin_factory!(@or $($spec)? ; include_str!("../tools.json")),
            hosted: $hosted,
            make: $make,
        };
    };
    (@or $v:expr ; $def:expr) => { $v };
    (@or ; $def:expr) => { $def };
}

/// Screenshots shot_file keeps.
const SHOTS_KEPT: usize = 30;

/// Save a screenshot for a later Read; only the newest SHOTS_KEPT stay.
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

/// A byte count for people: 512 B, 3 KB, 1.5 MB.
pub fn size(n: i64) -> String {
    if n < 1024 {
        format!("{n} B")
    } else if n < 1 << 20 {
        format!("{} KB", n >> 10)
    } else {
        format!("{:.1} MB", n as f64 / (1u64 << 20) as f64)
    }
}

/// The session a plugin process serves, as its env tells it.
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
    /// One request on seimei's socket and its reply; None when seimei is not there to answer.
    async fn request(&self, req: Value) -> Option<Value> {
        let (rd, mut wr) = seimei_proto::local::LocalStream::connect(std::path::Path::new(&self.socket)).await.ok()?.into_split();
        wr.write_all(format!("{req}\n").as_bytes()).await.ok()?;
        let mut line = String::new();
        tokio::io::BufReader::new(rd).read_line(&mut line).await.ok()?;
        serde_json::from_str(&line).ok()
    }

    async fn ask(&self, what: Value) -> Result<String, String> {
        let reply = self.request(json!({"token": self.token, "op": "card", "card": what})).await;
        reply.and_then(|r| r["outcome"].as_str().map(String::from)).ok_or_else(|| LOST.into())
    }

    /// A hosted plugin's call, run by seimei.
    async fn forward(&self, tool: &str, args: &Value) -> Value {
        let req = json!({"token": self.token, "op": "call", "plugin": self.plugin, "tool": tool, "args": args});
        let reply = self.request(req).await.unwrap_or_default();
        match reply.get("result") {
            Some(r) => r.clone(),
            None => crate::tools::text(reply["error"].as_str().unwrap_or(LOST), true),
        }
    }
}

/// `seimei plugin <name>`: a built-in plugin as an MCP server on stdin and stdout, one JSON-RPC message per line.
/// A hosted one forwards each call to seimei; the others run their tools in this process.
pub async fn serve_stdio(name: &str, builtins: &[Factory]) -> Result<(), String> {
    let var = |k: &str| std::env::var(k).unwrap_or_default();
    if matches!(name, "seimei" | "shikigami") {
        return forward_stdio(Remote {
            plugin: name.into(),
            socket: var("SEIMEI_SOCKET"),
            token: var("SEIMEI_TOKEN"),
            state: var("SEIMEI_STATE").into(),
        })
        .await;
    }
    let factory = builtins.iter().find(|f| f.name == name);
    let mut spec = match (name, factory) {
        // seimei's own sessions have these tools already: there it lists none.
        ("session", _) if !var("SEIMEI_SESSION").is_empty() => {
            json!({"initialize": crate::tools::SERVER["session"]["initialize"], "tools": []})
        }
        ("session", _) => crate::tools::SERVER["session"].clone(),
        (_, Some(f)) => serde_json::from_str(f.spec).map_err(|e| format!("{name}'s tools: {e}"))?,
        _ => return Err(format!("no built-in plugin {name}")),
    };
    // Its own instance, from the same [plugins.<name>] table seimei read.
    let local = match factory.filter(|f| !f.hosted) {
        Some(f) => {
            let cfg: toml::Table =
                std::fs::read_to_string(config_file()).ok().and_then(|t| t.parse().ok()).unwrap_or_default();
            let own = cfg.get("plugins").and_then(|p| p.get(name)).and_then(|t| t.as_table()).cloned();
            Some((f.make)(&own.unwrap_or_default(), Path::new(&var("SEIMEI_STATE")))?)
        }
        None => None,
    };
    let variant = var("SEIMEI_VARIANT");
    if !variant.is_empty() {
        // One spec per variant (the desktop's window managers); seimei says which.
        spec = spec.get(&variant).cloned().ok_or(format!("{name} has no variant {variant:?}"))?;
    }
    // The user's own sessions start `seimei mcp` without seimei's env: the socket is in the default state folder.
    let socket = Some(var("SEIMEI_SOCKET"))
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| crate::util::data_dir().join("plugins.sock").display().to_string());
    let remote =
        Arc::new(Remote { plugin: name.into(), socket, token: var("SEIMEI_TOKEN"), state: var("SEIMEI_STATE").into() });
    let spec = Arc::new(spec);
    let out = Arc::new(tokio::sync::Mutex::new(tokio::io::stdout()));
    // The calls running, by request id, so the harness can cancel one.
    let running: Arc<Mutex<HashMap<String, tokio::task::AbortHandle>>> = Arc::default();
    let mut lines = tokio::io::BufReader::new(tokio::io::stdin()).lines();
    while let Ok(Some(line)) = lines.next_line().await {
        let Ok(msg) = serde_json::from_str::<Value>(&line) else { continue };
        if msg["method"] == "notifications/cancelled" {
            // Dropping the call drops its card request, and seimei ends the card as cancelled.
            if let Some(h) = running.lock().unwrap().remove(&msg["params"]["requestId"].to_string()) {
                h.abort();
            }
            continue;
        }
        let key = msg.get("id").map(|i| i.to_string());
        let (spec, remote, out, done, id) = (spec.clone(), remote.clone(), out.clone(), running.clone(), key.clone());
        let local = local.clone();
        let mut calls = running.lock().unwrap();
        // Each call on its own: a card that waits for the user does not hold up the other tools.
        let task = tokio::spawn(async move {
            let reply = crate::tools::serve(&spec, msg, |tool, args| async move {
                match &local {
                    Some(b) => b.call(&tool, &args, remote.as_ref()).await,
                    None => remote.forward(&tool, &args).await,
                }
            })
            .await;
            if let Some(r) = reply {
                let mut out = out.lock().await;
                let _ = out.write_all(format!("{r}\n").as_bytes()).await;
                let _ = out.flush().await;
            }
            if let Some(id) = id {
                done.lock().unwrap().remove(&id);
            }
        });
        if let Some(key) = key {
            calls.insert(key, task.abort_handle());
        }
    }
    Ok(())
}

/// `seimei plugin seimei`: the dispatcher's own tools, each JSON-RPC message answered by seimei through its socket.
/// Its tool list changes with config (agents, plugins), so seimei answers initialize and tools/list too.
async fn forward_stdio(remote: Remote) -> Result<(), String> {
    let remote = Arc::new(remote);
    let out = Arc::new(tokio::sync::Mutex::new(tokio::io::stdout()));
    let running: Arc<Mutex<HashMap<String, tokio::task::AbortHandle>>> = Arc::default();
    let mut lines = tokio::io::BufReader::new(tokio::io::stdin()).lines();
    while let Ok(Some(line)) = lines.next_line().await {
        let Ok(msg) = serde_json::from_str::<Value>(&line) else { continue };
        if msg["method"] == "notifications/cancelled" {
            // Dropping the call closes its connection, and seimei drops the call, cards and all.
            if let Some(h) = running.lock().unwrap().remove(&msg["params"]["requestId"].to_string()) {
                h.abort();
            }
            continue;
        }
        // Other notifications need no answer.
        let Some(id) = msg.get("id").cloned() else { continue };
        let (remote, out, done, key) = (remote.clone(), out.clone(), running.clone(), id.to_string());
        let mut calls = running.lock().unwrap();
        let task = tokio::spawn(async move {
            let req = json!({"token": remote.token, "op": "mcp", "plugin": remote.plugin, "message": msg});
            let reply = remote.request(req).await.unwrap_or_default();
            let r = match reply.get("result") {
                Some(Value::Null) | None => {
                    let why = reply["error"].as_str().unwrap_or(LOST);
                    json!({"jsonrpc": "2.0", "id": id, "error": {"code": -32603, "message": why}})
                }
                Some(r) => r.clone(),
            };
            let mut out = out.lock().await;
            let _ = out.write_all(format!("{r}\n").as_bytes()).await;
            let _ = out.flush().await;
            drop(out);
            done.lock().unwrap().remove(&id.to_string());
        });
        calls.insert(key, task.abort_handle());
    }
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

    #[cfg(unix)]
    #[test]
    fn a_root_is_its_process_not_its_pid() {
        let me = std::process::id();
        assert!(Root::of(me).holds(me));
        // The same pid, started at another time: a process that got the pid again.
        let reused = Root { pid: me, start: Some(1) };
        assert!(!reused.holds(me));
        assert!(!Root::of(u32::MAX).holds(me));
    }

    #[tokio::test]
    async fn http_mcp_serves_in_process_and_enforces_token_and_grants() {
        let dir = std::env::temp_dir().join(format!("seimei-http-mcp-{}", crate::util::uuid4()));
        std::fs::create_dir_all(&dir).unwrap();
        let cfg: toml::Table = "enabled = [\"dummy\"]\n".parse().unwrap();
        let plugins = Arc::new(Plugins::load_at(&cfg, &dir, "seimei", &[dummy_factory()]));
        plugins.set_http_base("http://127.0.0.1:8417".into());

        let servers = plugins.servers("seimei", None, None);
        assert_eq!(servers["dummy"]["type"], "http");
        assert_eq!(servers["dummy"]["url"], "http://127.0.0.1:8417/_mcp/dummy");
        let auth = servers["dummy"]["headers"]["Authorization"].as_str().unwrap();
        let token = auth.strip_prefix("Bearer ").unwrap();

        let stdio = plugins.stdio_servers("seimei", None, None);
        assert_eq!(stdio["dummy"]["command"], "seimei");
        assert_eq!(stdio["dummy"]["args"], json!(["plugin", "dummy"]));

        let events = Arc::new(EventLog::open(&dir.join("events.jsonl")).unwrap());
        let approvals = Arc::new(Approvals::new(events));

        // Bad token -> Unauthorized.
        let err = plugins.handle_http_mcp("dummy", "wrong", json!({"jsonrpc":"2.0","id":1,"method":"ping"}), &approvals).await;
        assert_eq!(err, Err(McpError::Unauthorized));

        // Ungranted plugin -> Forbidden.
        let err = plugins.handle_http_mcp("other", token, json!({"jsonrpc":"2.0","id":1,"method":"ping"}), &approvals).await;
        assert_eq!(err, Err(McpError::Forbidden));

        // initialize -> tools/list -> notifications/initialized -> tools/call -> ping.
        let init = plugins
            .handle_http_mcp("dummy", token, json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-03-26"}}), &approvals)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(init["result"]["protocolVersion"], "2025-03-26");

        let notif = plugins
            .handle_http_mcp("dummy", token, json!({"jsonrpc":"2.0","method":"notifications/initialized"}), &approvals)
            .await
            .unwrap();
        assert!(notif.is_none());

        let list = plugins
            .handle_http_mcp("dummy", token, json!({"jsonrpc":"2.0","id":2,"method":"tools/list"}), &approvals)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(list["result"]["tools"][0]["name"], "echo");

        let call = plugins
            .handle_http_mcp("dummy", token, json!({"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"echo","arguments":{"x":"hi"}}}), &approvals)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(call["result"]["content"][0]["text"], "echo:hi");

        let ping = plugins
            .handle_http_mcp("dummy", token, json!({"jsonrpc":"2.0","id":4,"method":"ping"}), &approvals)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(ping["result"], json!({}));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn http_mcp_cancels_inflight_cards_and_revokes_worker_tokens() {
        let dir = std::env::temp_dir().join(format!("seimei-http-mcp-cancel-{}", crate::util::uuid4()));
        std::fs::create_dir_all(&dir).unwrap();
        let cfg: toml::Table = "enabled = [\"dummy\"]\n".parse().unwrap();
        let plugins = Arc::new(Plugins::load_at(&cfg, &dir, "seimei", &[dummy_factory()]));
        plugins.set_http_base("http://127.0.0.1:8417".into());

        let servers = plugins.servers("worker", Some("w1"), None);
        let token = servers["dummy"]["headers"]["Authorization"]
            .as_str()
            .unwrap()
            .strip_prefix("Bearer ")
            .unwrap()
            .to_string();

        let events = Arc::new(EventLog::open(&dir.join("events.jsonl")).unwrap());
        let approvals = Arc::new(Approvals::new(events.clone()));

        // Start a tool call that blocks on an approval card.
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
        // Wait for the approval event to appear.
        for _ in 0..100 {
            if events.before(None, 20).iter().any(|e| e["type"] == "approval") {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        assert!(events.before(None, 20).iter().any(|e| e["type"] == "approval"));

        // Send notifications/cancelled on a separate POST: aborts the call and cancels the card via CardEnd Drop.
        let cancel = plugins
            .handle_http_mcp(
                "dummy",
                &token,
                json!({"jsonrpc":"2.0","method":"notifications/cancelled","params":{"requestId":9}}),
                &approvals,
            )
            .await;
        assert_eq!(cancel, Ok(None));
        let res = tokio::time::timeout(std::time::Duration::from_secs(2), call).await.unwrap().unwrap();
        assert_eq!(res, Ok(None));
        for _ in 0..50 {
            if events.before(None, 20).iter().any(|e| e["type"] == "approval_done" && e["outcome"] == "cancelled") {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        assert!(events.before(None, 20).iter().any(|e| e["type"] == "approval_done" && e["outcome"] == "cancelled"));

        // Revoking the worker's token invalidates it; re-issuing on resume grants a fresh valid token.
        plugins.forget("worker", Some("w1"));
        let err = plugins
            .handle_http_mcp("dummy", &token, json!({"jsonrpc":"2.0","id":10,"method":"ping"}), &approvals)
            .await;
        assert_eq!(err, Err(McpError::Unauthorized));

        let next = plugins.servers("worker", Some("w1"), None);
        let token2 = next["dummy"]["headers"]["Authorization"]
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

        // Invalid plugin names containing path traversal are ignored safely on load.
        let bad_cfg: toml::Table = "enabled = [\"../escape\", \"a/b\"]\n".parse().unwrap();
        let p_bad = Plugins::load_at(&bad_cfg, &dir, "seimei", &[]);
        assert!(p_bad.names().is_empty());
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
        // Without any MCP handshake, wait_seimei_mcp_attach times out and returns false.
        assert!(!plugins.wait_seimei_mcp_attach(before, std::time::Duration::from_millis(40)).await);

        let own = plugins.own_server("seimei", None);
        let token = own["headers"]["Authorization"].as_str().unwrap().strip_prefix("Bearer ").unwrap().to_string();
        let p2 = plugins.clone();
        let a2 = approvals.clone();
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
