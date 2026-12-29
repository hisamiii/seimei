//! Server configuration (`config.toml`): parsing, strict validation, secret-safe projection, declarative schema, and comment-preserving atomic saves.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

use crate::workers::{CONTEXTS, EFFORTS, MODELS, harness};
use crate::{permissions, theme, util};

pub const SECTIONS: [&str; 16] = [
    "server", "theme", "host", "sessions", "dispatcher", "models", "approvals", "workers", "agents", "usage", "locks",
    "notify", "hooks", "plugins", "asr", "voice",
];
pub const LIVE_SECTIONS: [&str; 1] = ["theme"];
pub const RESTART_SECTIONS: [&str; 15] = [
    "server", "host", "sessions", "dispatcher", "models", "approvals", "workers", "agents", "usage", "locks", "notify",
    "hooks", "plugins", "asr", "voice",
];
pub const BUILTIN_PLUGINS: [&str; 6] = ["desktop", "browser", "music", "queue", "watch", "peers"];
pub const ASR_MODES: [&str; 2] = ["transcribe", "voice_note"];
pub const AGENT_PROTOCOLS: [&str; 2] = ["acp", "codex"];

/// config.toml (docs/config.md). The sections other modules read stay tables and go to them as they are.
#[derive(Deserialize, Default, Debug, Clone)]
#[serde(default)]
pub struct Config {
    pub server: Server,
    pub host: Host,
    pub sessions: Sessions,
    pub dispatcher: toml::Table,
    pub workers: Option<toml::Table>,
    pub approvals: toml::Table,
    pub plugins: toml::Table,
    pub models: Option<toml::Table>,
    pub agents: Option<toml::Table>,
    pub usage: Option<toml::Table>,
    pub locks: Option<toml::Table>,
    pub notify: Option<toml::Table>,
    pub hooks: Option<toml::Table>,
    pub asr: Option<toml::Value>,
    pub voice: Option<toml::Value>,
    pub theme: Option<toml::Table>,
}

#[derive(Deserialize, Debug, Clone)]
#[serde(default)]
pub struct Server {
    pub port: u16,
    pub origin: Option<String>,
    pub name: Option<String>,
    pub web: bool,
    pub adb: u16,
    pub restart_command: Option<String>,
}

impl Default for Server {
    fn default() -> Self {
        Self { port: 8417, origin: None, name: None, web: true, adb: 5590, restart_command: None }
    }
}

#[derive(Deserialize, Debug, Clone)]
#[serde(default)]
pub struct Host {
    pub about: String,
}

impl Default for Host {
    fn default() -> Self {
        Self { about: "computer".into() }
    }
}

#[derive(Deserialize, Default, Debug, Clone)]
#[serde(default)]
pub struct Sessions {
    pub terminal: Option<String>,
}

fn d_str(s: &str) -> String {
    s.into()
}
fn d_true() -> bool {
    true
}
fn d_compact() -> i64 {
    400_000
}
fn d_batch() -> i64 {
    8
}
fn d_preset() -> String {
    d_str("catppuccin")
}
fn d_mode() -> String {
    d_str("system")
}
fn d_tilde() -> String {
    d_str("~")
}
fn d_acp() -> String {
    d_str("acp")
}

#[derive(Serialize, Deserialize)]
#[serde(default)]
struct ThemeView {
    #[serde(default = "d_preset")]
    preset: String,
    #[serde(default = "d_mode")]
    mode: String,
    accent: String,
    primary: String,
    seed: String,
    name: String,
    dark: Map<String, Value>,
    light: Map<String, Value>,
}
impl Default for ThemeView {
    fn default() -> Self {
        Self { preset: d_preset(), mode: d_mode(), accent: "".into(), primary: "".into(), seed: "".into(), name: "".into(), dark: Map::new(), light: Map::new() }
    }
}

#[derive(Serialize, Deserialize)]
#[serde(default)]
struct DispatcherView {
    model: String,
    effort: String,
    name: String,
    #[serde(default = "d_tilde")]
    cwd: String,
    #[serde(default = "d_compact")]
    compact_window: i64,
    #[serde(default = "d_batch")]
    arrival_batch_secs: i64,
    harness: String,
}
impl Default for DispatcherView {
    fn default() -> Self {
        Self { model: "".into(), effort: "".into(), name: "".into(), cwd: d_tilde(), compact_window: d_compact(), arrival_batch_secs: d_batch(), harness: "".into() }
    }
}

#[derive(Serialize, Deserialize)]
#[serde(default)]
struct AgentView {
    label: String,
    command: String,
    args: Vec<String>,
    #[serde(default = "d_acp")]
    protocol: String,
    model: String,
    models: Vec<String>,
    efforts: Vec<String>,
    default_effort: String,
    #[serde(default = "d_true")]
    usage: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    usage_command: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    usage_timeout_secs: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    usage_ttl_secs: Option<i64>,
}
impl Default for AgentView {
    fn default() -> Self {
        Self { label: "".into(), command: "".into(), args: vec![], protocol: d_acp(), model: "".into(), models: vec![], efforts: vec![], default_effort: "".into(), usage: true, usage_command: None, usage_timeout_secs: None, usage_ttl_secs: None }
    }
}

/// Returns whether a key under `section` is treated as secret and must never leave the server or be overwritten via the API.
pub fn is_secret_key(section: &[&str], key: &str) -> bool {
    let low = key.to_ascii_lowercase();
    (matches!(section.first().copied(), Some("agents" | "plugins" | "notify" | "hooks")) && matches!(low.as_str(), "env" | "headers"))
        || (matches!(section.first().copied(), Some("asr" | "voice")) && low.ends_with("_file"))
        || matches!(low.as_str(), "key" | "key_file" | "auth" | "headers" | "vapid" | "passphrase" | "signing_key" | "private" | "credentials")
        || ["_key", "_secret", "_token", "_password", "_passwd", "_auth", "_key_file"].iter().any(|s| low.ends_with(s))
        || ["secret", "password", "passwd", "token", "api_key", "apikey", "private_key", "credential", "bearer", "cookie", "authorization"].iter().any(|n| low.contains(n))
}

pub fn is_live_key(path: &str) -> bool {
    LIVE_SECTIONS.contains(&path.split('.').next().unwrap_or(""))
}

/// Strips secret keys and unmanaged sections from a parsed `config.toml`, collecting the redacted key paths (names only).
pub fn sanitize_table(raw: &toml::Table) -> (toml::Table, Vec<String>) {
    let (mut out, mut redacted) = (toml::Table::new(), Vec::new());
    for (k, v) in raw {
        if !SECTIONS.contains(&k.as_str()) {
            continue;
        }
        if is_secret_key(&[], k) {
            redacted.push(k.clone());
            continue;
        }
        match v {
            toml::Value::Table(sub) => {
                let clean = sanitize_sub(&mut vec![k.as_str()], sub, &mut redacted);
                if !clean.is_empty() {
                    out.insert(k.clone(), toml::Value::Table(clean));
                }
            }
            other => {
                out.insert(k.clone(), other.clone());
            }
        }
    }
    redacted.sort();
    (out, redacted)
}

fn sanitize_sub<'a>(path: &mut Vec<&'a str>, table: &'a toml::Table, redacted: &mut Vec<String>) -> toml::Table {
    let mut out = toml::Table::new();
    for (k, v) in table {
        if is_secret_key(path, k) {
            redacted.push(format!("{}.{k}", path.join(".")));
        } else if let toml::Value::Table(sub) = v {
            path.push(k.as_str());
            let clean = sanitize_sub(path, sub, redacted);
            path.pop();
            if !clean.is_empty() || path.first().copied() == Some("agents") {
                out.insert(k.clone(), toml::Value::Table(clean));
            }
        } else {
            out.insert(k.clone(), v.clone());
        }
    }
    out
}

fn find_secrets<'a>(path: &mut Vec<&'a str>, val: &'a toml::Value, found: &mut Vec<String>) {
    match val {
        toml::Value::Table(sub) => {
            for (k, v) in sub {
                if is_secret_key(path, k) {
                    let p = if path.is_empty() { String::new() } else { format!("{}.", path.join(".")) };
                    found.push(format!("{p}{k}"));
                } else {
                    path.push(k.as_str());
                    find_secrets(path, v, found);
                    path.pop();
                }
            }
        }
        toml::Value::Array(items) => items.iter().for_each(|i| find_secrets(path, i, found)),
        _ => {}
    }
}

fn str_opt(t: Option<&toml::Table>, k: &str) -> String {
    t.and_then(|m| m.get(k)).and_then(|v| v.as_str()).unwrap_or("").into()
}

fn str_vec(t: Option<&toml::Table>, k: &str) -> Vec<String> {
    t.and_then(|m| m.get(k)).and_then(|v| v.as_array()).map(|a| a.iter().filter_map(|x| x.as_str().map(String::from)).collect()).unwrap_or_default()
}

fn tbl_json(t: Option<&toml::Table>) -> Value {
    t.and_then(|m| serde_json::to_value(m).ok()).unwrap_or_else(|| json!({}))
}

/// Builds the effective non-secret structured JSON view for the UI (defaults filled in where omitted on disk).
pub fn effective_json(sanitized: &toml::Table) -> Value {
    let cfg: Config = toml::Value::Table(sanitized.clone()).try_into().unwrap_or_default();
    let plan = crate::plan::from_config(cfg.models.as_ref());
    let asr = crate::asr::Config::from_toml(cfg.asr.as_ref());
    let voice = crate::voice::Config::from_toml(cfg.voice.as_ref());

    let mut tv: ThemeView = cfg.theme.as_ref().and_then(|t| toml::Value::Table(t.clone()).try_into().ok()).unwrap_or_default();
    if tv.preset.is_empty() {
        tv.preset = d_preset();
    }
    if tv.mode.is_empty() {
        tv.mode = d_mode();
    }
    let mut dv: DispatcherView = toml::Value::Table(cfg.dispatcher.clone()).try_into().unwrap_or_default();
    if dv.cwd.is_empty() {
        dv.cwd = d_tilde();
    }
    let agents: BTreeMap<String, AgentView> = cfg
        .agents
        .as_ref()
        .into_iter()
        .flatten()
        .filter_map(|(k, v)| v.is_table().then(|| v.clone().try_into().ok().map(|av| (k.clone(), av))).flatten())
        .collect();
    let plugin_settings: Map<String, Value> = cfg
        .plugins
        .iter()
        .filter(|(k, _)| k.as_str() != "enabled")
        .filter_map(|(k, v)| serde_json::to_value(v).ok().map(|jv| (k.clone(), jv)))
        .collect();
    let mut asr_json = serde_json::to_value(&asr).unwrap_or_else(|_| json!({}));
    if let Some(obj) = asr_json.as_object_mut() {
        obj.insert("roots".into(), json!(str_vec(cfg.asr.as_ref().and_then(|v| v.as_table()), "roots")));
    }
    let ctx = CONTEXTS.iter().find(|c| (c.1 - plan.max_context).abs() < 1.0).map_or("1m", |c| c.0);
    json!({
        "server": {
            "port": cfg.server.port,
            "origin": cfg.server.origin.unwrap_or_else(|| format!("http://localhost:{}", cfg.server.port)),
            "name": cfg.server.name.unwrap_or_default(),
            "web": cfg.server.web,
            "adb": cfg.server.adb,
            "restart_command": cfg.server.restart_command.unwrap_or_default(),
        },
        "theme": tv,
        "host": { "about": cfg.host.about },
        "sessions": { "terminal": cfg.sessions.terminal.unwrap_or_default() },
        "dispatcher": dv,
        "models": { "work": plan.work, "routine": plan.routine, "quick": plan.quick, "context": ctx, "fable": plan.fable },
        "approvals": {
            "dispatcher": permissions::configured(&cfg.approvals, "dispatcher"),
            "shikigami": permissions::configured(&cfg.approvals, "shikigami"),
            "deny_paths": str_vec(Some(&cfg.approvals), "deny_paths"),
        },
        "workers": {
            "harness": str_opt(cfg.workers.as_ref(), "harness"),
            "permissions": permissions::worker_permission_label(cfg.workers.as_ref(), &cfg.approvals),
            "brief_prefix": str_opt(cfg.workers.as_ref(), "brief_prefix"),
        },
        "agents": agents,
        "usage": tbl_json(cfg.usage.as_ref()),
        "locks": tbl_json(cfg.locks.as_ref()),
        "notify": tbl_json(cfg.notify.as_ref()),
        "hooks": tbl_json(cfg.hooks.as_ref()),
        "plugins": { "enabled": str_vec(Some(&cfg.plugins), "enabled"), "settings": plugin_settings },
        "asr": asr_json,
        "voice": voice,
    })
}

fn is_str_arr(v: &toml::Value) -> bool {
    v.as_array().is_some_and(|a| a.iter().all(|x| x.is_str()))
}

fn check_enum(t: &toml::Table, sec: &str, key: &str, allowed: &[&str], allow_empty: bool, errs: &mut Vec<String>) {
    if let Some(v) = t.get(key)
        && !matches!(v.as_str(), Some(s) if (allow_empty && s.is_empty()) || allowed.contains(&s))
    {
        errs.push(format!("[{sec}] {key} must be one of {}", allowed.join(", ")));
    }
}

fn check_int(t: &toml::Table, sec: &str, key: &str, min: i64, max: i64, errs: &mut Vec<String>) {
    if let Some(v) = t.get(key)
        && !matches!(v.as_integer(), Some(n) if (min..=max).contains(&n))
    {
        errs.push(format!("[{sec}] {key} must be between {min} and {max}"));
    }
}

fn check_num(t: &toml::Table, sec: &str, key: &str, min: f64, max: f64, errs: &mut Vec<String>) {
    if let Some(v) = t.get(key)
        && !matches!(v.as_float().or_else(|| v.as_integer().map(|i| i as f64)), Some(f) if (min..=max).contains(&f))
    {
        errs.push(format!("[{sec}] {key} must be between {min} and {max}"));
    }
}

fn check_types(t: &toml::Table, sec: &str, strs: &[&str], bools: &[&str], lists: &[&str], errs: &mut Vec<String>) {
    for &k in strs {
        if t.get(k).is_some_and(|v| !v.is_str()) {
            errs.push(format!("[{sec}] {k} must be a string"));
        }
    }
    for &k in bools {
        if t.get(k).is_some_and(|v| !v.is_bool()) {
            errs.push(format!("[{sec}] {k} must be a boolean"));
        }
    }
    for &k in lists {
        if t.get(k).is_some_and(|v| !is_str_arr(v)) {
            errs.push(format!("[{sec}] {k} must be a list of strings"));
        }
    }
}

/// Parses a command configured as either a string (shlex-split) or a non-empty array of strings, expanding `~` on argv[0].
pub fn parse_command_argv(v: &toml::Value) -> Result<Vec<String>, String> {
    let mut parts = match v {
        toml::Value::String(s) if !s.trim().is_empty() => shlex::split(s.trim()).ok_or("unterminated quote in command")?,
        toml::Value::String(_) => return Err("command must not be empty".into()),
        toml::Value::Array(arr) => arr
            .iter()
            .map(|x| x.as_str().map(String::from).ok_or_else(|| "command array must contain only strings".to_string()))
            .collect::<Result<Vec<_>, _>>()?,
        _ => return Err("command must be a string or an array of strings".into()),
    };
    if parts.is_empty() || parts[0].trim().is_empty() {
        return Err("command must not be empty".into());
    }
    parts[0] = crate::paths::expand(&parts[0]);
    Ok(parts)
}

/// Validates a full candidate `config.toml` table before any write touches disk.
pub fn validate_table(table: &toml::Table) -> Result<Config, Vec<String>> {
    let mut errs = Vec::new();
    let parsed: Config = toml::Value::Table(table.clone()).try_into().map_err(|e| vec![format!("invalid config structure: {e}")])?;

    if parsed.server.port == 0 {
        errs.push("[server] port must be between 1 and 65535".into());
    }
    if let Some(origin) = parsed.server.origin.as_deref().filter(|s| !s.is_empty()) {
        match url::Url::parse(origin) {
            Ok(u) if matches!(u.scheme(), "http" | "https") && u.host_str().is_some() => {
                if !matches!(u.path(), "" | "/") || u.query().is_some() || u.fragment().is_some() {
                    errs.push("[server] origin must be an http(s) origin without path or query".into());
                }
            }
            _ => errs.push(format!("[server] origin {origin:?} is not a valid http(s) URL")),
        }
    }
    if let Some(name) = parsed.server.name.as_deref() {
        if name.chars().any(|c| c.is_control()) {
            errs.push("[server] name must not contain control characters".into());
        } else if name.chars().count() > 60 {
            errs.push("[server] name must be 60 characters or fewer".into());
        }
    }
    if let Some(t) = parsed.theme.as_ref() {
        validate_theme(t, &mut errs);
    }

    let mut agents = BTreeSet::new();
    for (name, val) in parsed.agents.as_ref().into_iter().flatten() {
        let sec = format!("agents.{name}");
        let Some(sub) = val.as_table() else {
            errs.push(format!("[{sec}] must be a table"));
            continue;
        };
        if name.trim().is_empty() || name.contains(':') || name.chars().any(|c| c.is_whitespace()) {
            errs.push(format!("[{sec}] name must not be empty or contain spaces or ':'"));
        }
        if sub.get("command").and_then(|v| v.as_str()).unwrap_or("").trim().is_empty() {
            errs.push(format!("[{sec}] command is required"));
        } else {
            agents.insert(name.clone());
        }
        check_types(sub, &sec, &["model", "label", "default_effort"], &["usage"], &["args", "models", "efforts"], &mut errs);
        check_enum(sub, &sec, "protocol", &AGENT_PROTOCOLS, false, &mut errs);
        if let Some(v) = sub.get("usage_command") && let Err(e) = parse_command_argv(v) {
            errs.push(format!("[{sec}] usage_command: {e}"));
        }
        check_int(sub, &sec, "usage_timeout_secs", 1, 120, &mut errs);
        check_int(sub, &sec, "usage_ttl_secs", 5, 3600, &mut errs);
    }

    if let Some(u) = parsed.usage.as_ref() {
        check_types(u, "usage", &[], &[], &["harnesses"], &mut errs);
        check_int(u, "usage", "timeout_secs", 1, 120, &mut errs);
        check_int(u, "usage", "ttl_secs", 5, 3600, &mut errs);
        if let Some(cv) = u.get("custom") {
            match cv.as_table() {
                Some(custom) => for (name, val) in custom {
                    let sec = format!("usage.custom.{name}");
                    let Some(sub) = val.as_table() else {
                        errs.push(format!("[{sec}] must be a table"));
                        continue;
                    };
                    if name.trim().is_empty() || name.contains(':') || name.chars().any(|c| c.is_whitespace()) {
                        errs.push(format!("[{sec}] name must not be empty or contain spaces or ':'"));
                    }
                    match sub.get("usage_command").or_else(|| sub.get("command")) {
                        Some(cmd) => if let Err(e) = parse_command_argv(cmd) { errs.push(format!("[{sec}] usage_command: {e}")); },
                        None => errs.push(format!("[{sec}] usage_command is required")),
                    }
                    check_types(sub, &sec, &["label"], &[], &[], &mut errs);
                    if sub.get("usage").or_else(|| sub.get("enabled")).is_some_and(|v| !v.is_bool()) {
                        errs.push(format!("[{sec}] usage must be a boolean"));
                    }
                    check_int(sub, &sec, "timeout_secs", 1, 120, &mut errs);
                    check_int(sub, &sec, "ttl_secs", 5, 3600, &mut errs);
                },
                None => errs.push("[usage.custom] must be a table".into()),
            }
        }
    }
    for (name, val) in parsed.locks.as_ref().into_iter().flatten() {
        let sec = format!("locks.{name}");
        let Some(sub) = val.as_table() else {
            errs.push(format!("[{sec}] must be a table"));
            continue;
        };
        if name.trim().is_empty() || name.chars().any(|c| c.is_control()) {
            errs.push(format!("[{sec}] name must not be empty or contain control characters"));
        }
        if let Some(cmd) = sub.get("check_command") && let Err(e) = parse_command_argv(cmd) {
            errs.push(format!("[{sec}] check_command: {e}"));
        }
        check_int(sub, &sec, "timeout_secs", 1, 300, &mut errs);
    }
    crate::hooks::validate(parsed.notify.as_ref(), parsed.hooks.as_ref(), &mut errs);

    validate_harness(parsed.dispatcher.get("harness"), "[dispatcher] harness", &agents, &mut errs);
    check_enum(&parsed.dispatcher, "dispatcher", "effort", &EFFORTS, true, &mut errs);
    check_types(&parsed.dispatcher, "dispatcher", &["model"], &[], &[], &mut errs);
    if parsed.dispatcher.get("cwd").is_some_and(|v| v.as_str().map(str::trim).unwrap_or("").is_empty()) {
        errs.push("[dispatcher] cwd must be a non-empty string".into());
    }
    if parsed.dispatcher.get("compact_window").is_some_and(|v| !matches!(v.as_integer(), Some(n) if n >= 10_000)) {
        errs.push("[dispatcher] compact_window must be an integer >= 10000".into());
    }
    check_int(&parsed.dispatcher, "dispatcher", "arrival_batch_secs", 0, 300, &mut errs);

    if let Some(w) = parsed.workers.as_ref() {
        validate_harness(w.get("harness"), "[workers] harness", &agents, &mut errs);
        check_enum(w, "workers", "permissions", &permissions::WORKER_PERMISSIONS, true, &mut errs);
    }
    if let Some(m) = parsed.models.as_ref() {
        for key in ["work", "routine", "quick"] {
            check_enum(m, "models", key, &MODELS, false, &mut errs);
        }
        check_enum(m, "models", "context", &CONTEXTS.map(|c| c.0), false, &mut errs);
        if m.get("fable").is_some_and(|v| v.as_str().map(str::trim).unwrap_or("").is_empty()) {
            errs.push("[models] fable must be a non-empty string".into());
        }
    }
    for key in ["dispatcher", "shikigami"] {
        check_enum(&parsed.approvals, "approvals", key, &permissions::MODES, false, &mut errs);
    }
    if let Some(v) = parsed.approvals.get("deny_paths") {
        match v.as_array() {
            Some(arr) => for item in arr {
                if !item.as_str().is_some_and(|p| crate::paths::expand(p).starts_with('/')) {
                    errs.push(format!("[approvals] deny_paths entry {item} must be an absolute or ~/ path"));
                }
            },
            None => errs.push("[approvals] deny_paths must be a list of paths".into()),
        }
    }
    if let Some(v) = parsed.plugins.get("enabled") {
        match v.as_array() {
            Some(arr) => for item in arr {
                if !item.as_str().is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')) {
                    errs.push(format!("[plugins] enabled entry {item} must be a valid plugin name (alphanumeric, '-', '_')"));
                }
            },
            None => errs.push("[plugins] enabled must be a list of strings".into()),
        }
    }
    if let Some(v) = parsed.asr.as_ref() {
        match v.as_table() {
            Some(t) => validate_asr(t, &mut errs),
            None => errs.push("[asr] must be a table".into()),
        }
    }
    if let Some(v) = parsed.voice.as_ref() {
        match v.as_table() {
            Some(t) => validate_voice(t, &mut errs),
            None => errs.push("[voice] must be a table".into()),
        }
    }
    if errs.is_empty() { Ok(parsed) } else { Err(errs) }
}

fn validate_harness(val: Option<&toml::Value>, field: &str, agents: &BTreeSet<String>, errs: &mut Vec<String>) {
    let Some(v) = val else { return };
    let Some(h) = v.as_str() else {
        errs.push(format!("{field} must be a string"));
        return;
    };
    let id = crate::harness::canonical_id(h);
    if id.is_empty() || id == harness::KIND || agents.contains(id) {
        return;
    }
    if h.starts_with("acp:") || agents.is_empty() {
        errs.push(format!("{field} references unknown agent {id:?} (define [agents.{id}] first)"));
    } else {
        let known: Vec<&str> = std::iter::once(harness::KIND).chain(agents.iter().map(String::as_str)).collect();
        errs.push(format!("{field} must be one of {} (define [agents.{id}] first)", known.join(", ")));
    }
}

fn validate_theme(t: &toml::Table, errs: &mut Vec<String>) {
    check_enum(t, "theme", "preset", &theme::PRESETS, true, errs);
    check_enum(t, "theme", "mode", &theme::MODES, true, errs);
    check_types(t, "theme", &["name"], &[], &[], errs);
    if let Some(v) = t.get("accent") {
        let ok = match v.as_str() {
            Some("") => true,
            Some(a) if a.trim().starts_with('#') => theme::normalize_hex(a).is_some(),
            Some(a) => theme::CATPPUCCIN_ACCENTS.contains(&a),
            None => false,
        };
        if !ok {
            errs.push("[theme] accent must be a Catppuccin accent name or #RGB/#RRGGBB hex color".into());
        }
    }
    for key in ["primary", "seed"] {
        if t.get(key).is_some_and(|v| !v.as_str().is_some_and(|s| s.is_empty() || theme::normalize_hex(s).is_some())) {
            errs.push(format!("[theme] {key} must be a valid #RGB or #RRGGBB hex color"));
        }
    }
    for side in ["dark", "light"] {
        let Some(v) = t.get(side) else { continue };
        let Some(sub) = v.as_table() else {
            errs.push(format!("[theme.{side}] must be a table"));
            continue;
        };
        for (k, val) in sub {
            if k == "label" {
                if !val.is_str() { errs.push(format!("[theme.{side}] label must be a string")); }
            } else if k == "tints" {
                if !val.as_array().is_some_and(|a| a.iter().all(|x| x.as_str().and_then(theme::normalize_hex).is_some())) {
                    errs.push(format!("[theme.{side}] tints must be a list of #RGB/#RRGGBB colors"));
                }
            } else if !theme::is_valid_token(k) {
                errs.push(format!("[theme.{side}] unknown color token {k:?}"));
            } else if val.as_str().and_then(theme::normalize_hex).is_none() {
                errs.push(format!("[theme.{side}] {k} must be a valid #RGB or #RRGGBB hex color"));
            }
        }
    }
}

fn validate_asr(t: &toml::Table, errs: &mut Vec<String>) {
    check_enum(t, "asr", "mode", &ASR_MODES, false, errs);
    check_types(t, "asr", &["url", "model", "fallback", "google_model", "google_url", "language"], &["zdr"], &["deny", "roots"], errs);
    for key in ["url", "google_url"] {
        if let Some(u) = t.get(key).and_then(|v| v.as_str()).filter(|s| !s.is_empty()) && url::Url::parse(u).is_err() {
            errs.push(format!("[asr] {key} {u:?} is not a valid URL"));
        }
    }
    check_int(t, "asr", "vocab_max", 0, 1000, errs);
    if let Some(v) = t.get("sources") {
        match v.as_table() {
            Some(src) => for (k, val) in src {
                if !matches!(k.as_str(), "chat" | "names" | "board" | "window" | "draft" | "auto") {
                    errs.push(format!("[asr.sources] unknown source {k:?}"));
                } else if !val.is_bool() {
                    errs.push(format!("[asr.sources] {k} must be a boolean"));
                }
            },
            None => errs.push("[asr.sources] must be a table".into()),
        }
    }
}

fn validate_voice(t: &toml::Table, errs: &mut Vec<String>) {
    check_types(t, "voice", &[], &["on", "native_audio"], &["additional_languages", "keywords"], errs);
    check_num(t, "voice", "audio_speed", 0.5, 1.5, errs);
    for key in ["end_finished_ms", "end_trailing_ms", "end_native_ms"] {
        check_int(t, "voice", key, 300, 10_000, errs);
    }
    check_num(t, "voice", "near_db", 3.0, 40.0, errs);
    check_num(t, "voice", "floor_db", -90.0, -10.0, errs);
    if let Some(v) = t.get("asr") {
        match v.as_table() {
            Some(sub) => validate_asr(sub, errs),
            None => errs.push("[voice.asr] must be a table".into()),
        }
    }
    if t.get("tts").is_some_and(|v| !v.is_table()) {
        errs.push("[voice.tts] must be a table".into());
    }
    if t.get("google_tts_url").is_some_and(|v| !v.as_str().is_some_and(|u| u.is_empty() || u.starts_with("https://") || u.starts_with("http://"))) {
        errs.push("[voice] google_tts_url must be an http:// or https:// URL".into());
    }
}

/// Declarative config field schema served on `GET /api/config` so clients render forms without hardcoding schemas.
pub fn field_schema() -> Value {
    let f = |key: &str, ty: &str| json!({"key": key, "type": ty});
    let fe = |key: &str, opts: &[&str]| json!({"key": key, "type": "enum", "options": opts});
    json!([
        {"section": "server", "live": false, "fields": [f("port", "int"), f("origin", "url"), f("name", "string"), f("web", "bool"), f("adb", "int"), f("restart_command", "string")]},
        {"section": "theme", "live": true, "fields": [fe("preset", &theme::PRESETS), fe("mode", &theme::MODES), fe("accent", &theme::CATPPUCCIN_ACCENTS), f("primary", "color"), f("seed", "color"), f("name", "string")]},
        {"section": "host", "live": false, "fields": [f("about", "string")]},
        {"section": "sessions", "live": false, "fields": [f("terminal", "string")]},
        {"section": "dispatcher", "live": false, "fields": [f("harness", "harness"), f("model", "string"), fe("effort", &EFFORTS), f("name", "string"), f("cwd", "string"), f("compact_window", "int"), f("arrival_batch_secs", "int")]},
        {"section": "models", "live": false, "fields": [fe("work", &MODELS), fe("routine", &MODELS), fe("quick", &MODELS), fe("context", &CONTEXTS.map(|c| c.0)), f("fable", "string")]},
        {"section": "approvals", "live": false, "fields": [fe("dispatcher", &permissions::MODES), fe("shikigami", &permissions::MODES), f("deny_paths", "list")]},
        {"section": "workers", "live": false, "fields": [f("harness", "harness"), fe("permissions", &permissions::WORKER_PERMISSIONS), f("brief_prefix", "string")]},
        {"section": "plugins", "live": false, "fields": [fe("enabled", &BUILTIN_PLUGINS), f("settings", "map")]},
        {"section": "agents", "live": false, "kind": "map", "fields": [f("label", "string"), f("command", "string"), f("args", "list"), fe("protocol", &AGENT_PROTOCOLS), f("model", "string"), f("models", "list"), f("efforts", "list"), f("default_effort", "string"), f("usage", "bool")]},
        {"section": "asr", "live": false, "fields": [fe("mode", &ASR_MODES), f("url", "url"), f("model", "string"), f("fallback", "string"), f("google_model", "string"), f("google_url", "url"), f("language", "string"), f("vocab_max", "int"), f("zdr", "bool"), f("deny", "list"), f("roots", "list")]},
        {"section": "voice", "live": false, "fields": [f("on", "bool"), f("native_audio", "bool"), f("audio_speed", "number"), f("default_language", "string"), f("additional_languages", "list"), f("keywords", "list"), f("google_tts_model", "string"), f("google_tts_voice", "string"), f("google_tts_instructions", "string"), f("end_finished_ms", "int"), f("end_trailing_ms", "int"), f("end_native_ms", "int"), f("near_db", "number"), f("floor_db", "number")]},
    ])
}

pub fn metadata(path: &Path, exists: bool, redacted: &[String]) -> Value {
    json!({
        "config_path": path.display().to_string(),
        "exists": exists,
        "live_sections": LIVE_SECTIONS,
        "restart_sections": RESTART_SECTIONS,
        "redacted": redacted,
        "options": {
            "theme_presets": theme::PRESETS, "theme_modes": theme::MODES, "catppuccin_accents": theme::CATPPUCCIN_ACCENTS,
            "permission_modes": permissions::MODES, "worker_permissions": permissions::WORKER_PERMISSIONS,
            "efforts": EFFORTS, "models": MODELS, "contexts": CONTEXTS.map(|c| c.0),
            "builtin_plugins": BUILTIN_PLUGINS, "agent_protocols": AGENT_PROTOCOLS,
            "default_harness": harness::KIND, "asr_modes": ASR_MODES,
        }
    })
}

pub fn load_view(path: &Path) -> Result<Value, String> {
    let exists = path.exists();
    let raw = if exists { std::fs::read_to_string(path).map_err(|e| format!("could not read config: {e}"))? } else { String::new() };
    let table: toml::Table = if raw.trim().is_empty() { toml::Table::new() } else { toml::from_str(&raw).map_err(|e| format!("config.toml parse error: {e}"))? };
    Ok(view_from_table(path, exists, &table))
}

fn view_from_table(path: &Path, exists: bool, table: &toml::Table) -> Value {
    let (sanitized, redacted) = sanitize_table(table);
    json!({
        "config": effective_json(&sanitized),
        "toml": toml::to_string_pretty(&sanitized).unwrap_or_default(),
        "meta": metadata(path, exists, &redacted),
        "schema": field_schema(),
    })
}

pub struct SaveResult {
    pub changed: Vec<String>,
    pub restart_required: bool,
    pub theme: theme::Config,
    pub view: Value,
}

/// Applies either a structured `{ "config": {...} }` or raw `{ "toml": "..." }` update to `path`.
pub fn apply_update(path: &Path, payload: &Value) -> Result<SaveResult, Vec<String>> {
    let exists = path.exists();
    let existing = if exists { std::fs::read_to_string(path).map_err(|e| vec![format!("could not read config: {e}")])? } else { String::new() };
    let old: toml::Table = if existing.trim().is_empty() { toml::Table::new() } else { toml::from_str(&existing).map_err(|e| vec![format!("existing config.toml does not parse: {e}")])? };

    let new_table = if let Some(raw) = payload.get("toml").and_then(|v| v.as_str()) {
        merge_raw_toml(&old, raw)?
    } else if let Some(obj) = payload.get("config").and_then(|v| v.as_object()) {
        merge_structured(&old, obj)?
    } else {
        return Err(vec!["request body must contain a \"config\" object or a \"toml\" string".into()]);
    };

    let validated = validate_table(&new_table)?;
    let changed = diff_tables(&old, &new_table);
    if !changed.is_empty() {
        let patched = patch_toml(&existing, &old, &new_table);
        let final_text = match toml::from_str::<toml::Table>(&patched) {
            Ok(reparsed) if reparsed == new_table => patched,
            _ => toml::to_string_pretty(&new_table).map_err(|e| vec![format!("could not serialize config: {e}")])?,
        };
        if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
            std::fs::create_dir_all(parent).map_err(|e| vec![format!("could not create config directory: {e}")])?;
        }
        if exists {
            let mut bak = path.as_os_str().to_owned();
            bak.push(".bak");
            util::write_file(Path::new(&bak), existing.as_bytes()).map_err(|e| vec![format!("could not write config backup: {e}")])?;
        }
        util::write_file(path, final_text.as_bytes()).map_err(|e| vec![format!("could not write config.toml: {e}")])?;
    }

    Ok(SaveResult {
        restart_required: changed.iter().any(|k| !is_live_key(k)),
        changed,
        theme: theme::Config::from_toml(validated.theme.as_ref()),
        view: view_from_table(path, exists || !existing.is_empty() || path.exists(), &new_table),
    })
}

fn merge_raw_toml(old: &toml::Table, raw: &str) -> Result<toml::Table, Vec<String>> {
    let sub: toml::Table = toml::from_str(raw).map_err(|e| vec![format!("TOML syntax error: {e}")])?;
    let mut secrets = Vec::new();
    find_secrets(&mut Vec::new(), &toml::Value::Table(sub.clone()), &mut secrets);
    secrets.sort();
    if !secrets.is_empty() {
        return Err(vec![format!("secret fields cannot be modified through the config API: {}", secrets.join(", "))]);
    }
    for k in sub.keys() {
        if !SECTIONS.contains(&k.as_str()) {
            return Err(vec![format!("unknown top-level section [{k}]")]);
        }
    }
    let mut merged: toml::Table = old.iter().filter(|(k, _)| !SECTIONS.contains(&k.as_str())).map(|(k, v)| (k.clone(), v.clone())).collect();
    for sec in SECTIONS {
        if sub.get(sec).is_some_and(|v| !v.is_table()) {
            return Err(vec![format!("[{sec}] must be a table")]);
        }
        let combined = merge_toml_preserving(&mut vec![sec], old.get(sec).and_then(|v| v.as_table()), sub.get(sec).and_then(|v| v.as_table()));
        if !combined.is_empty() {
            merged.insert(sec.into(), toml::Value::Table(combined));
        }
    }
    Ok(merged)
}

fn merge_toml_preserving<'a>(path: &mut Vec<&'a str>, old: Option<&'a toml::Table>, new: Option<&'a toml::Table>) -> toml::Table {
    let mut out = toml::Table::new();
    for (k, v) in new.into_iter().flatten() {
        if let toml::Value::Table(cn) = v {
            path.push(k.as_str());
            let m = merge_toml_preserving(path, old.and_then(|o| o.get(k)).and_then(|x| x.as_table()), Some(cn));
            path.pop();
            if !m.is_empty() || path.first().copied() == Some("agents") {
                out.insert(k.clone(), toml::Value::Table(m));
            }
        } else {
            out.insert(k.clone(), v.clone());
        }
    }
    restore_secrets(path, old, &mut out);
    out
}

fn restore_secrets<'a>(path: &mut Vec<&'a str>, old: Option<&'a toml::Table>, out: &mut toml::Table) {
    for (k, v) in old.into_iter().flatten() {
        if is_secret_key(path, k) {
            out.insert(k.clone(), v.clone());
        } else if let toml::Value::Table(child) = v && !out.contains_key(k) {
            path.push(k.as_str());
            let mut kept = toml::Table::new();
            restore_secrets(path, Some(child), &mut kept);
            path.pop();
            if !kept.is_empty() {
                out.insert(k.clone(), toml::Value::Table(kept));
            }
        }
    }
}

fn is_clearable(sec: &str, key: &str, v: &Value) -> bool {
    v.as_str().is_some_and(str::is_empty)
        && matches!(
            (sec, key),
            ("server", "name" | "origin" | "restart_command")
                | ("sessions", "terminal")
                | ("dispatcher", "model" | "effort" | "name" | "harness")
                | ("workers", "harness" | "brief_prefix")
                | ("theme", "accent" | "primary" | "seed" | "name")
                | ("voice", "google_tts_instructions")
        )
}

fn merge_structured(old: &toml::Table, input: &Map<String, Value>) -> Result<toml::Table, Vec<String>> {
    let current = effective_json(&sanitize_table(old).0);
    let (mut merged, mut errs) = (old.clone(), Vec::new());

    for (sec, val) in input {
        if !SECTIONS.contains(&sec.as_str()) {
            errs.push(format!("unknown section {sec:?}"));
            continue;
        }
        let Some(obj) = val.as_object() else {
            errs.push(format!("[{sec}] must be an object"));
            continue;
        };
        let cur_sec = current.get(sec).and_then(|v| v.as_object());
        if sec == "agents" {
            let old_agents = merged.get("agents").and_then(|v| v.as_table()).cloned().unwrap_or_default();
            let mut next_agents = toml::Table::new();
            for (name, av) in obj {
                let Some(sub_obj) = av.as_object() else {
                    errs.push(format!("[agents.{name}] must be an object"));
                    continue;
                };
                let old_sub = old_agents.get(name).and_then(|v| v.as_table());
                let mut next = toml::Table::new();
                for (k, v) in sub_obj {
                    if is_secret_key(&["agents", name.as_str()], k) {
                        errs.push(format!("secret field agents.{name}.{k} cannot be modified"));
                    } else if (k == "model" && v.as_str().is_some_and(str::is_empty))
                        || (matches!(k.as_str(), "args" | "models" | "efforts") && v.as_array().is_some_and(Vec::is_empty))
                        || (k == "protocol" && v.as_str() == Some("acp") && old_sub.and_then(|o| o.get("protocol")).is_none())
                    {
                        continue;
                    } else {
                        insert_json(&mut next, &["agents", name.as_str()], k, v, &mut errs);
                    }
                }
                restore_secrets(&mut vec!["agents", name.as_str()], old_sub, &mut next);
                next_agents.insert(name.clone(), toml::Value::Table(next));
            }
            if next_agents.is_empty() { merged.remove("agents"); } else { merged.insert("agents".into(), toml::Value::Table(next_agents)); }
            continue;
        }

        let sec_tbl = ensure_table(&mut merged, sec);
        for (k, v) in obj {
            if is_secret_key(&[sec.as_str()], k) {
                errs.push(format!("secret field {sec}.{k} cannot be modified through the config API"));
                continue;
            }
            if cur_sec.and_then(|c| c.get(k)) == Some(v) {
                continue;
            }
            match (sec.as_str(), k.as_str()) {
                ("plugins", "settings") => if let Some(settings) = v.as_object() {
                    let cur_s = cur_sec.and_then(|c| c.get("settings")).and_then(|x| x.as_object());
                    for (name, pv) in settings {
                        if is_secret_key(&["plugins"], name) {
                            errs.push(format!("secret field plugins.{name} cannot be modified"));
                        } else if cur_s.and_then(|c| c.get(name)) == Some(pv) {
                            continue;
                        } else if let Some(sub_obj) = pv.as_object() {
                            let old_sub = sec_tbl.get(name).and_then(|x| x.as_table()).cloned();
                            let next = merge_json_tbl(&mut vec!["plugins", name.as_str()], old_sub.as_ref(), sub_obj, false, &mut errs);
                            if next.is_empty() { sec_tbl.remove(name); } else { sec_tbl.insert(name.clone(), toml::Value::Table(next)); }
                        } else {
                            errs.push(format!("[plugins.{name}] must be an object"));
                        }
                    }
                },
                ("theme", "dark" | "light") => match v.as_object() {
                    Some(side) => {
                        let next = merge_json_tbl(&mut vec!["theme", k.as_str()], None, side, true, &mut errs);
                        if next.is_empty() { sec_tbl.remove(k); } else { sec_tbl.insert(k.clone(), toml::Value::Table(next)); }
                    }
                    None => errs.push(format!("[theme.{k}] must be an object")),
                },
                ("asr", "sources") => match v.as_object() {
                    Some(src_obj) => {
                        let cur_src = cur_sec.and_then(|c| c.get("sources")).and_then(|x| x.as_object());
                        let src_tbl = ensure_table(sec_tbl, "sources");
                        for (sk, sv) in src_obj {
                            if cur_src.and_then(|c| c.get(sk)) != Some(sv) {
                                insert_json(src_tbl, &["asr", "sources"], sk, sv, &mut errs);
                            }
                        }
                        if src_tbl.is_empty() { sec_tbl.remove("sources"); }
                    }
                    None => errs.push("[asr.sources] must be an object".into()),
                },
                _ if is_clearable(sec, k, v) => { sec_tbl.remove(k); }
                _ => insert_json(sec_tbl, &[sec.as_str()], k, v, &mut errs),
            }
        }
        if sec_tbl.is_empty() {
            merged.remove(sec);
        }
    }
    if errs.is_empty() { Ok(merged) } else { Err(errs) }
}

fn merge_json_tbl<'a>(
    path: &mut Vec<&'a str>,
    old: Option<&'a toml::Table>,
    new: &'a Map<String, Value>,
    skip_empty: bool,
    errs: &mut Vec<String>,
) -> toml::Table {
    let mut next = toml::Table::new();
    for (k, v) in new {
        if is_secret_key(path, k) {
            errs.push(format!("secret field {}.{k} cannot be modified", path.join(".")));
        } else if skip_empty && v.as_str().is_some_and(str::is_empty) {
            continue;
        } else if let Value::Object(child) = v {
            path.push(k.as_str());
            let m = merge_json_tbl(path, old.and_then(|o| o.get(k)).and_then(|x| x.as_table()), child, skip_empty, errs);
            path.pop();
            if !m.is_empty() {
                next.insert(k.clone(), toml::Value::Table(m));
            }
        } else {
            insert_json(&mut next, path, k, v, errs);
        }
    }
    restore_secrets(path, old, &mut next);
    next
}

fn insert_json(tbl: &mut toml::Table, path: &[&str], k: &str, v: &Value, errs: &mut Vec<String>) {
    match toml::Value::deserialize(v) {
        Ok(tv) => {
            let (mut nested, mut vp) = (Vec::new(), path.to_vec());
            vp.push(k);
            find_secrets(&mut vp, &tv, &mut nested);
            if nested.is_empty() {
                tbl.insert(k.to_string(), tv);
            } else {
                nested.into_iter().for_each(|s| errs.push(format!("secret field {s} cannot be modified")));
            }
        }
        Err(e) => errs.push(format!("[{}] {k}: {e}", path.join("."))),
    }
}

fn ensure_table<'a>(parent: &'a mut toml::Table, key: &str) -> &'a mut toml::Table {
    if !parent.get(key).is_some_and(|v| v.is_table()) {
        parent.insert(key.into(), toml::Value::Table(toml::Table::new()));
    }
    parent.get_mut(key).and_then(|v| v.as_table_mut()).expect("table inserted")
}

fn diff_tables(old: &toml::Table, new: &toml::Table) -> Vec<String> {
    let mut changed = Vec::new();
    diff_rec(&mut Vec::new(), old, new, &mut changed);
    changed.sort();
    changed
}

fn diff_rec<'a>(prefix: &mut Vec<&'a str>, old: &'a toml::Table, new: &'a toml::Table, out: &mut Vec<String>) {
    for k in old.keys().chain(new.keys()).map(String::as_str).collect::<BTreeSet<_>>() {
        match (old.get(k), new.get(k)) {
            (Some(toml::Value::Table(a)), Some(toml::Value::Table(b))) => {
                prefix.push(k);
                diff_rec(prefix, a, b, out);
                prefix.pop();
            }
            (None, Some(toml::Value::Table(t))) | (Some(toml::Value::Table(t)), None) if !t.is_empty() => {
                prefix.push(k);
                collect_leaves(prefix, t, out);
                prefix.pop();
            }
            (a, b) if a != b => {
                let p = if prefix.is_empty() { String::new() } else { format!("{}.", prefix.join(".")) };
                out.push(format!("{p}{k}"));
            }
            _ => {}
        }
    }
}

fn collect_leaves<'a>(prefix: &mut Vec<&'a str>, tbl: &'a toml::Table, out: &mut Vec<String>) {
    for (k, v) in tbl {
        if let toml::Value::Table(sub) = v && !sub.is_empty() {
            prefix.push(k.as_str());
            collect_leaves(prefix, sub, out);
            prefix.pop();
        } else {
            out.push(format!("{}.{k}", prefix.join(".")));
        }
    }
}

/// Patches `existing` in place via `toml_edit` to match `new_table` while preserving untouched lines, comments, and secret fields.
pub fn patch_toml(existing: &str, old_table: &toml::Table, new_table: &toml::Table) -> String {
    if existing.trim().is_empty() {
        return toml::to_string_pretty(new_table).unwrap_or_default();
    }
    let Ok(mut doc) = existing.parse::<toml_edit::DocumentMut>() else {
        return toml::to_string_pretty(new_table).unwrap_or_default();
    };
    sync_edit_table(doc.as_table_mut(), old_table, new_table);
    let mut s = doc.to_string();
    if !s.ends_with('\n') {
        s.push('\n');
    }
    s
}

fn sync_edit_table(edit: &mut toml_edit::Table, old: &toml::Table, new: &toml::Table) {
    for k in old.keys().filter(|k| !new.contains_key(*k)).cloned().collect::<Vec<_>>() {
        edit.remove(&k);
    }
    for (k, nv) in new {
        if old.get(k) == Some(nv) {
            continue;
        }
        if let (Some(toml::Value::Table(os)), toml::Value::Table(ns)) = (old.get(k), nv)
            && let Some(et) = edit.get_mut(k).and_then(|i| i.as_table_mut())
        {
            sync_edit_table(et, os, ns);
        } else if let Some(ev) = edit.get_mut(k).and_then(|i| i.as_value_mut())
            && !nv.is_table()
        {
            let mut next = toml_to_edit_val(nv);
            *next.decor_mut() = ev.decor().clone();
            *ev = next;
        } else {
            edit.insert(k, toml_to_edit_item(nv));
        }
    }
}

fn toml_to_edit_item(v: &toml::Value) -> toml_edit::Item {
    match v {
        toml::Value::Table(t) => {
            let mut out = toml_edit::Table::new();
            out.set_implicit(t.values().all(|x| x.is_table()) && !t.is_empty());
            for (k, val) in t {
                out.insert(k, toml_to_edit_item(val));
            }
            toml_edit::Item::Table(out)
        }
        other => toml_edit::Item::Value(toml_to_edit_val(other)),
    }
}

fn toml_to_edit_val(v: &toml::Value) -> toml_edit::Value {
    match v {
        toml::Value::String(s) => toml_edit::Value::from(s.as_str()),
        toml::Value::Integer(i) => toml_edit::Value::from(*i),
        toml::Value::Float(f) => toml_edit::Value::from(*f),
        toml::Value::Boolean(b) => toml_edit::Value::from(*b),
        toml::Value::Datetime(d) => toml_edit::Value::from(*d),
        toml::Value::Array(arr) => arr.iter().map(toml_to_edit_val).collect(),
        toml::Value::Table(t) => t.iter().map(|(k, val)| (k.as_str(), toml_to_edit_val(val))).collect(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(unix)]
    use std::os::unix::fs::PermissionsExt;

    fn tmp_path(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("seimei-cfg-test-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir.join("config.toml")
    }

    #[test]
    fn sanitize_never_leaks_secret_fields_or_unmanaged_sections() {
        let raw: toml::Table = toml::from_str(
            r#"
[server]
port = 8417
name = "kuro"
[asr]
key_file = "~/.config/seimei/openrouter-key"
model = "microsoft/mai-transcribe-2"
[voice]
on = true
key_file = "~/.config/phonic/api_key"
search_key_file = "~/.config/seimei/openrouter-key"
heygen_key_file = "~/.config/heygen/api_key"
keywords = ["seimei", "rust"]
[agents.dsh]
command = "dsh"
args = ["--profile", "acp"]
env = { API_KEY = "sk-live-secret", OTHER = "hidden" }
[plugins]
enabled = ["mytool"]
[plugins.mytool]
command = "mytool-mcp"
headers = { Authorization = "Bearer top-secret" }
env = { TOKEN = "secret-tok" }
[private_extra]
password_hash = "argon2-secret"
"#,
        )
        .unwrap();

        let (clean, redacted) = sanitize_table(&raw);
        let dumped = toml::to_string_pretty(&clean).unwrap();
        let view = effective_json(&clean).to_string();
        for leaked in ["openrouter-key", "api_key", "sk-live-secret", "top-secret", "secret-tok", "argon2-secret", "private_extra", "key_file", "headers"] {
            assert!(!dumped.contains(leaked) && !view.contains(leaked), "leaked {leaked}");
        }
        assert!(dumped.contains("keywords") && view.contains("seimei"));
        for k in ["asr.key_file", "agents.dsh.env", "plugins.mytool.headers"] {
            assert!(redacted.contains(&k.to_string()));
        }
    }

    #[test]
    fn validate_rejects_bad_values() {
        for src in [
            "[server]\nport = 0\n",
            "[server]\norigin = \"ftp://bad\"\n",
            "[theme]\npreset = \"nope\"\n",
            "[theme]\nprimary = \"not-hex\"\n",
            "[theme.dark]\nsurface = \"#12345\"\n",
            "[theme.dark]\nnot_a_token = \"#112233\"\n",
            "[dispatcher]\neffort = \"turbo\"\n",
            "[dispatcher]\nharness = \"acp:missing\"\n",
            "[approvals]\ndispatcher = \"yolo\"\n",
            "[asr]\nvocab_max = 1500\n",
            "[voice]\naudio_speed = 9.0\n",
            "[agents.bad]\nargs = [\"--x\"]\n",
        ] {
            let t: toml::Table = toml::from_str(src).unwrap();
            assert!(validate_table(&t).is_err(), "expected failure for:\n{src}");
        }
    }

    #[test]
    fn atomic_save_preserves_comments_secrets_and_mode_600() {
        let path = tmp_path("preserve");
        let initial = r#"# Top comment stays
[server]
port = 8417 # keep port
origin = "https://example.com"

[asr]
key_file = "~/.config/seimei/openrouter-key"
model = "microsoft/mai-transcribe-2"

[agents.dsh]
command = "dsh"
env = { TOKEN = "super-secret" }
"#;
        std::fs::write(&path, initial).unwrap();
        assert!(load_view(&path).unwrap()["schema"].as_array().is_some_and(|a| a.len() >= 10));
        assert!(apply_update(&path, &json!({ "config": { "theme": { "primary": "not-a-color" } } })).is_err());
        assert!(apply_update(&path, &json!({ "toml": "[asr]\nkey_file = \"/etc/passwd\"\n" })).is_err());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), initial);

        let res = apply_update(&path, &json!({ "config": { "server": { "name": "kuro" } } })).unwrap();
        assert_eq!(res.changed, vec!["server.name"]);
        assert!(res.restart_required);
        let after = std::fs::read_to_string(&path).unwrap();
        for s in ["# Top comment stays", "port = 8417 # keep port", "name = \"kuro\"", "openrouter-key", "TOKEN = \"super-secret\""] {
            assert!(after.contains(s), "missing {s} in:\n{after}");
        }
        #[cfg(unix)]
        assert_eq!(std::fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o600);
        let bak = path.with_extension("toml.bak");
        assert_eq!(std::fs::read_to_string(&bak).unwrap(), initial);
        #[cfg(unix)]
        assert_eq!(std::fs::metadata(&bak).unwrap().permissions().mode() & 0o777, 0o600);

        let theme_res = apply_update(&path, &json!({ "config": { "theme": { "preset": "nord" } } })).unwrap();
        assert_eq!((theme_res.changed, theme_res.restart_required, theme_res.theme.preset.as_deref()), (vec!["theme.preset".into()], false, Some("nord")));
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn structured_plugin_update_preserves_and_guards_nested_secret_file() {
        let path = tmp_path("nested-plugin-secret");
        let initial = r#"# Peer config
[plugins]
enabled = ["peers"]

[plugins.peers]
self_name = "alice"

[plugins.peers.bob]
url = "https://bob.example.com"
secret_file = "~/.local/share/seimei/secrets/peer-bob" # keep secret
max_hops = 2
description = "Bob"
"#;
        std::fs::write(&path, initial).unwrap();
        let view = load_view(&path).unwrap();
        assert!(!view.to_string().contains("peer-bob"));
        assert!(view["meta"]["redacted"].as_array().unwrap().iter().any(|v| v == "plugins.peers.bob.secret_file"));

        let mk = |peers: Value| json!({ "config": { "plugins": { "enabled": ["peers"], "settings": { "peers": peers } } } });
        assert!(apply_update(&path, &mk(json!({"self_name": "alice", "bob": {"url": "https://bob.example.com", "secret_file": "/etc/passwd", "max_hops": 2}}))).is_err());
        assert!(apply_update(&path, &mk(json!({"self_name": "alice", "carol": {"url": "https://carol.example.com", "secret_file": "/etc/shadow"}}))).is_err());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), initial);

        let saved = apply_update(&path, &mk(json!({"self_name": "alice", "bob": {"url": "https://bob.example.com", "max_hops": 5, "description": "Bob"}}))).unwrap();
        assert_eq!(saved.changed, vec!["plugins.peers.bob.max_hops"]);
        let after = std::fs::read_to_string(&path).unwrap();
        assert!(after.contains("max_hops = 5") && after.contains("secret_file = \"~/.local/share/seimei/secrets/peer-bob\" # keep secret"));
        assert!(!saved.view.to_string().contains("peer-bob"));

        let saved2 = apply_update(&path, &mk(json!({"self_name": "alice-2"}))).unwrap();
        assert!(saved2.changed.contains(&"plugins.peers.self_name".to_string()));
        let after2 = std::fs::read_to_string(&path).unwrap();
        assert!(after2.contains("self_name = \"alice-2\"") && after2.contains("peer-bob"));
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn validate_usage_and_locks_tables() {
        let good: toml::Table = toml::from_str(
            r#"
[agents.helper]
command = "helper-acp"
usage = false
usage_command = ["/usr/local/bin/helper-usage", "--json"]
usage_timeout_secs = 15
usage_ttl_secs = 90
[usage]
harnesses = ["claude", "billing"]
timeout_secs = 20
ttl_secs = 120
[usage.custom.billing]
label = "API Budget"
usage_command = "/usr/local/bin/budget-usage --json"
timeout_secs = 10
ttl_secs = 60
[locks.deploy]
check_command = ["/usr/local/bin/check-deploy.sh"]
timeout_secs = 45
"#,
        )
        .unwrap();
        assert!(validate_table(&good).is_ok(), "{:?}", validate_table(&good));

        let bad: toml::Table = toml::from_str(
            r#"
[agents.helper]
command = "helper-acp"
usage = "nope"
usage_command = ""
usage_timeout_secs = 999
[usage]
harnesses = "not-an-array"
ttl_secs = 1
[usage.custom.broken]
label = "Missing command"
[locks.deploy]
check_command = []
timeout_secs = 0
"#,
        )
        .unwrap();
        let errs = validate_table(&bad).unwrap_err();
        for needle in ["usage must be a boolean", "usage_command", "usage_timeout_secs", "[usage] harnesses", "[usage] ttl_secs", "[usage.custom.broken]", "[locks.deploy] check_command", "[locks.deploy] timeout_secs"] {
            assert!(errs.iter().any(|e| e.contains(needle)), "missing {needle} in {errs:?}");
        }
    }
}
