//! Server configuration (`config.toml`): parsing, strict validation, secret-safe projection, and comment-preserving atomic saves.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use serde_json::{Map, Value, json};

use crate::permissions;
use crate::theme;
use crate::util;
use crate::workers::{CONTEXTS, EFFORTS, MODELS, harness};

/// Managed top-level sections exposed through the config API.
/// Unknown sections stay untouched on disk and are never returned.
pub const SECTIONS: [&str; 14] = [
    "server",
    "theme",
    "host",
    "sessions",
    "dispatcher",
    "models",
    "approvals",
    "workers",
    "agents",
    "usage",
    "locks",
    "plugins",
    "asr",
    "voice",
];

/// Sections whose updates apply live without a server restart.
pub const LIVE_SECTIONS: [&str; 1] = ["theme"];

/// Sections that require a server restart to take effect.
pub const RESTART_SECTIONS: [&str; 13] = [
    "server",
    "host",
    "sessions",
    "dispatcher",
    "models",
    "approvals",
    "workers",
    "agents",
    "usage",
    "locks",
    "plugins",
    "asr",
    "voice",
];

pub const BUILTIN_PLUGINS: [&str; 6] = ["desktop", "browser", "music", "queue", "watch", "peers"];
pub const ASR_MODES: [&str; 2] = ["transcribe", "voice_note"];
pub const VOICE_ENGINES: [&str; 2] = ["phonic", "direct"];
pub const VOICE_TURN_TAKING: [&str; 2] = ["eager", "patient"];
pub const VOICE_INTELLIGENCE: [&str; 2] = ["standard", "high"];
pub const VOICE_MULTILINGUAL: [&str; 3] = ["auto", "request", "initial"];
pub const AGENT_PROTOCOLS: [&str; 2] = ["acp", "codex"];

/// config.toml (docs/config.md). The sections other modules read stay tables and go to them as they are.
#[derive(serde::Deserialize, Default, Debug, Clone)]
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
    pub asr: Option<toml::Value>,
    pub voice: Option<toml::Value>,
    pub theme: Option<toml::Table>,
}

#[derive(serde::Deserialize, Debug, Clone)]
#[serde(default)]
pub struct Server {
    pub port: u16,
    pub origin: Option<String>,
    /// User-facing brand name shown in the web UI, apps and notifications.
    pub name: Option<String>,
    pub web: bool,
    /// The watch's adb relay on 127.0.0.1 (docs/watch-adb.md); 0 turns it off.
    pub adb: u16,
    /// Optional supervisor command to restart seimei cleanly outside its cgroup; unset exits with 75 for the supervisor.
    pub restart_command: Option<String>,
}

impl Default for Server {
    fn default() -> Self {
        Server { port: 8417, origin: None, name: None, web: true, adb: 5590, restart_command: None }
    }
}

#[derive(serde::Deserialize, Debug, Clone)]
#[serde(default)]
pub struct Host {
    pub about: String,
}

impl Default for Host {
    fn default() -> Self {
        Host { about: "computer".into() }
    }
}

#[derive(serde::Deserialize, Default, Debug, Clone)]
#[serde(default)]
pub struct Sessions {
    pub terminal: Option<String>,
}

/// Returns whether a key under `section` is treated as secret and must never leave the server or be overwritten via the API.
pub fn is_secret_key(section: &[&str], key: &str) -> bool {
    let low = key.to_ascii_lowercase();
    if matches!(section.first().copied(), Some("agents" | "plugins")) && matches!(low.as_str(), "env" | "headers") {
        return true;
    }
    if matches!(section.first().copied(), Some("asr" | "voice")) && low.ends_with("_file") {
        return true;
    }
    if matches!(
        low.as_str(),
        "key" | "key_file" | "auth" | "headers" | "vapid" | "passphrase" | "signing_key" | "private" | "credentials"
    ) {
        return true;
    }
    if low.ends_with("_key")
        || low.ends_with("_secret")
        || low.ends_with("_token")
        || low.ends_with("_password")
        || low.ends_with("_passwd")
        || low.ends_with("_auth")
        || low.ends_with("_key_file")
    {
        return true;
    }
    for needle in [
        "secret",
        "password",
        "passwd",
        "token",
        "api_key",
        "apikey",
        "private_key",
        "credential",
        "bearer",
        "cookie",
        "authorization",
    ] {
        if low.contains(needle) {
            return true;
        }
    }
    false
}

/// Whether a changed dotted key path applies live without restarting the server.
pub fn is_live_key(path: &str) -> bool {
    let top = path.split('.').next().unwrap_or("");
    LIVE_SECTIONS.contains(&top)
}

/// Strips secret keys and unmanaged sections from a parsed `config.toml`, collecting the redacted key paths (names only).
pub fn sanitize_table(raw: &toml::Table) -> (toml::Table, Vec<String>) {
    let mut out = toml::Table::new();
    let mut redacted = Vec::new();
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
                let mut path = vec![k.as_str()];
                let clean = sanitize_subtable(&mut path, sub, &mut redacted);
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

fn sanitize_subtable<'a>(path: &mut Vec<&'a str>, table: &'a toml::Table, redacted: &mut Vec<String>) -> toml::Table {
    let mut out = toml::Table::new();
    for (k, v) in table {
        if is_secret_key(path, k) {
            let mut full: Vec<&str> = path.clone();
            full.push(k.as_str());
            redacted.push(full.join("."));
            continue;
        }
        match v {
            toml::Value::Table(sub) => {
                path.push(k.as_str());
                let clean = sanitize_subtable(path, sub, redacted);
                path.pop();
                // Keep empty tables for named agents or explicit pronounce maps, skip empty wrappers caused by redaction.
                if !clean.is_empty() || path.first().copied() == Some("agents") || k == "pronounce" {
                    out.insert(k.clone(), toml::Value::Table(clean));
                }
            }
            other => {
                out.insert(k.clone(), other.clone());
            }
        }
    }
    out
}

/// Checks whether a candidate table attempts to set any secret key; returns their dotted paths.
fn find_secret_keys(table: &toml::Table) -> Vec<String> {
    let mut found = Vec::new();
    let mut path = Vec::new();
    find_secret_keys_rec(&mut path, table, &mut found);
    found.sort();
    found
}

fn find_secret_keys_rec<'a>(path: &mut Vec<&'a str>, table: &'a toml::Table, found: &mut Vec<String>) {
    for (k, v) in table {
        if is_secret_key(path, k) {
            let mut full = path.clone();
            full.push(k.as_str());
            found.push(full.join("."));
            continue;
        }
        path.push(k.as_str());
        find_secret_keys_in_value(path, v, found);
        path.pop();
    }
}

/// Builds the effective non-secret structured JSON view for the UI (defaults filled in where omitted on disk).
pub fn effective_json(sanitized: &toml::Table) -> Value {
    let cfg: Config = toml::Value::Table(sanitized.clone()).try_into().unwrap_or_default();
    let plan = crate::plan::from_config(cfg.models.as_ref());
    let asr = crate::asr::Config::from_toml(cfg.asr.as_ref());
    let voice = crate::voice::Config::from_toml(cfg.voice.as_ref());

    let str_opt = |t: Option<&toml::Table>, k: &str| -> String {
        t.and_then(|m| m.get(k)).and_then(|v| v.as_str()).unwrap_or("").to_string()
    };
    let str_vec = |t: Option<&toml::Table>, k: &str| -> Vec<String> {
        t.and_then(|m| m.get(k))
            .and_then(|v| v.as_array())
            .map(|a| a.iter().filter_map(|x| x.as_str().map(String::from)).collect())
            .unwrap_or_default()
    };

    let theme_tbl = cfg.theme.as_ref();
    let theme_side = |side: &str| -> Value {
        let mut out = Map::new();
        if let Some(sub) = theme_tbl.and_then(|t| t.get(side)).and_then(|v| v.as_table()) {
            for (k, v) in sub {
                if let Ok(jv) = serde_json::to_value(v) {
                    out.insert(k.clone(), jv);
                }
            }
        }
        Value::Object(out)
    };

    let mut agents_map = Map::new();
    if let Some(agents) = cfg.agents.as_ref() {
        for (name, val) in agents {
            let Some(sub) = val.as_table() else { continue };
            let mut obj = Map::new();
            obj.insert("command".into(), json!(str_opt(Some(sub), "command")));
            obj.insert("args".into(), json!(str_vec(Some(sub), "args")));
            obj.insert(
                "protocol".into(),
                json!(sub.get("protocol").and_then(|v| v.as_str()).unwrap_or("acp")),
            );
            obj.insert("model".into(), json!(str_opt(Some(sub), "model")));
            obj.insert("models".into(), json!(str_vec(Some(sub), "models")));
            obj.insert("usage".into(), json!(sub.get("usage").and_then(|v| v.as_bool()).unwrap_or(true)));
            if let Some(uc) = sub.get("usage_command").and_then(|v| serde_json::to_value(v).ok()) {
                obj.insert("usage_command".into(), uc);
            }
            if let Some(t) = sub.get("usage_timeout_secs").and_then(|v| v.as_integer()) {
                obj.insert("usage_timeout_secs".into(), json!(t));
            }
            if let Some(t) = sub.get("usage_ttl_secs").and_then(|v| v.as_integer()) {
                obj.insert("usage_ttl_secs".into(), json!(t));
            }
            agents_map.insert(name.clone(), Value::Object(obj));
        }
    }

    let mut plugin_settings = Map::new();
    for (k, v) in &cfg.plugins {
        if k == "enabled" {
            continue;
        }
        if let Ok(jv) = serde_json::to_value(v) {
            plugin_settings.insert(k.clone(), jv);
        }
    }

    let pronounce_map: Map<String, Value> =
        voice.pronounce.iter().map(|(k, v)| (k.clone(), json!(v))).collect();

    let voice_tbl = cfg.voice.as_ref().and_then(|v| v.as_table());
    let voice_raw_roots = str_vec(voice_tbl, "roots");
    let voice_raw_memory = str_opt(voice_tbl, "memory");

    let disp_compact = cfg
        .dispatcher
        .get("compact_window")
        .and_then(|v| v.as_integer())
        .unwrap_or(400_000);
    let disp_arrival_batch = cfg
        .dispatcher
        .get("arrival_batch_secs")
        .and_then(|v| v.as_integer())
        .unwrap_or(8);

    let asr_tbl = cfg.asr.as_ref().and_then(|v| v.as_table());
    let asr_raw_roots = str_vec(asr_tbl, "roots");
    let asr_json = json!({
        "mode": asr.mode,
        "url": asr.url,
        "model": asr.model,
        "fallback": asr.fallback,
        "google_model": asr.google_model,
        "google_url": asr.google_url,
        "language": asr.language,
        "vocab_max": asr.vocab_max,
        "zdr": asr.zdr,
        "deny": asr.deny,
        "roots": asr_raw_roots,
        "sources": {
            "chat": asr.sources.chat,
            "names": asr.sources.names,
            "board": asr.sources.board,
            "window": asr.sources.window,
            "draft": asr.sources.draft,
            "auto": asr.sources.auto,
        },
    });

    let mut voice_map = Map::new();
    voice_map.insert("on".into(), json!(voice.on));
    voice_map.insert("engine".into(), json!(voice.engine));
    voice_map.insert("native_audio".into(), json!(voice.native_audio));
    voice_map.insert("end_native_ms".into(), json!(voice.end_native_ms));
    voice_map.insert("url".into(), json!(voice.url));
    voice_map.insert("model".into(), json!(voice.model));
    voice_map.insert("voice".into(), json!(voice.voice));
    voice_map.insert("turn_taking".into(), json!(voice.turn_taking));
    voice_map.insert("intelligence_level".into(), json!(voice.intelligence_level));
    voice_map.insert("audio_speed".into(), json!(voice.audio_speed));
    voice_map.insert("default_language".into(), json!(voice.default_language));
    voice_map.insert("additional_languages".into(), json!(voice.additional_languages));
    voice_map.insert("multilingual_mode".into(), json!(voice.multilingual_mode));
    voice_map.insert("idle".into(), json!(voice.idle));
    voice_map.insert("sections".into(), json!(voice.sections));
    voice_map.insert("memory".into(), json!(voice_raw_memory));
    voice_map.insert("roots".into(), json!(voice_raw_roots));
    voice_map.insert("keywords".into(), json!(voice.keywords));
    voice_map.insert("pronounce".into(), Value::Object(pronounce_map));
    voice_map.insert("search_url".into(), json!(voice.search_url));
    voice_map.insert("search_model".into(), json!(voice.search_model));
    voice_map.insert("tts_model".into(), json!(voice.tts_model));
    voice_map.insert("tts_voice".into(), json!(voice.tts_voice));
    voice_map.insert("tts_instructions".into(), json!(voice.tts_instructions));
    voice_map.insert("google_tts_model".into(), json!(voice.google_tts_model));
    voice_map.insert("google_tts_voice".into(), json!(voice.google_tts_voice));
    voice_map.insert("google_tts_instructions".into(), json!(voice.google_tts_instructions));
    voice_map.insert("google_tts_url".into(), json!(voice.google_tts_url));
    voice_map.insert("heygen_voice".into(), json!(voice.heygen_voice));
    voice_map.insert("heygen_model".into(), json!(voice.heygen_model));
    voice_map.insert("heygen_url".into(), json!(voice.heygen_url));
    voice_map.insert("tts_fallback".into(), json!(voice.tts_fallback));
    voice_map.insert("end_finished_ms".into(), json!(voice.end_finished_ms));
    voice_map.insert("end_trailing_ms".into(), json!(voice.end_trailing_ms));
    voice_map.insert("near_db".into(), json!(voice.near_db));
    voice_map.insert("floor_db".into(), json!(voice.floor_db));

    let mut root = Map::new();
    root.insert(
        "server".into(),
        json!({
            "port": cfg.server.port,
            "origin": cfg.server.origin.clone().unwrap_or_else(|| format!("http://localhost:{}", cfg.server.port)),
            "name": cfg.server.name.clone().unwrap_or_default(),
            "web": cfg.server.web,
            "adb": cfg.server.adb,
            "restart_command": cfg.server.restart_command.clone().unwrap_or_default(),
        }),
    );
    root.insert(
        "theme".into(),
        json!({
            "preset": str_opt(theme_tbl, "preset").if_empty_or("catppuccin"),
            "mode": str_opt(theme_tbl, "mode").if_empty_or("system"),
            "accent": str_opt(theme_tbl, "accent"),
            "primary": str_opt(theme_tbl, "primary"),
            "seed": str_opt(theme_tbl, "seed"),
            "name": str_opt(theme_tbl, "name"),
            "dark": theme_side("dark"),
            "light": theme_side("light"),
        }),
    );
    root.insert("host".into(), json!({ "about": cfg.host.about }));
    root.insert("sessions".into(), json!({ "terminal": cfg.sessions.terminal.unwrap_or_default() }));
    root.insert(
        "dispatcher".into(),
        json!({
            "model": str_opt(Some(&cfg.dispatcher), "model"),
            "effort": str_opt(Some(&cfg.dispatcher), "effort"),
            "name": str_opt(Some(&cfg.dispatcher), "name"),
            "cwd": str_opt(Some(&cfg.dispatcher), "cwd").if_empty_or("~"),
            "compact_window": disp_compact,
            "arrival_batch_secs": disp_arrival_batch,
            "harness": str_opt(Some(&cfg.dispatcher), "harness"),
        }),
    );
    root.insert(
        "models".into(),
        json!({
            "work": plan.work,
            "routine": plan.routine,
            "quick": plan.quick,
            "context": context_label(plan.max_context),
            "fable": plan.fable,
        }),
    );
    root.insert(
        "approvals".into(),
        json!({
            "dispatcher": permissions::configured(&cfg.approvals, "dispatcher"),
            "shikigami": permissions::configured(&cfg.approvals, "shikigami"),
            "deny_paths": str_vec(Some(&cfg.approvals), "deny_paths"),
        }),
    );
    root.insert(
        "workers".into(),
        json!({
            "harness": str_opt(cfg.workers.as_ref(), "harness"),
            "brief_prefix": str_opt(cfg.workers.as_ref(), "brief_prefix"),
        }),
    );
    root.insert("agents".into(), Value::Object(agents_map));
    root.insert(
        "usage".into(),
        cfg.usage
            .as_ref()
            .and_then(|t| serde_json::to_value(t).ok())
            .unwrap_or_else(|| json!({})),
    );
    root.insert(
        "locks".into(),
        cfg.locks
            .as_ref()
            .and_then(|t| serde_json::to_value(t).ok())
            .unwrap_or_else(|| json!({})),
    );
    root.insert(
        "plugins".into(),
        json!({
            "enabled": str_vec(Some(&cfg.plugins), "enabled"),
            "settings": Value::Object(plugin_settings),
        }),
    );
    root.insert("asr".into(), asr_json);
    root.insert("voice".into(), Value::Object(voice_map));
    Value::Object(root)
}

trait StrExt {
    fn if_empty_or(self, fallback: &str) -> String;
}

impl StrExt for String {
    fn if_empty_or(self, fallback: &str) -> String {
        if self.is_empty() { fallback.into() } else { self }
    }
}

fn context_label(max_context: f64) -> &'static str {
    CONTEXTS.iter().find(|c| (c.1 - max_context).abs() < 1.0).map_or("1m", |c| c.0)
}

/// Validates a full candidate `config.toml` table before any write touches disk.
pub fn validate_table(table: &toml::Table) -> Result<Config, Vec<String>> {
    let mut errors = Vec::new();
    let parsed: Config = match toml::Value::Table(table.clone()).try_into() {
        Ok(c) => c,
        Err(e) => return Err(vec![format!("invalid config structure: {e}")]),
    };

    // [server]
    if parsed.server.port == 0 {
        errors.push("[server] port must be between 1 and 65535".into());
    }
    if let Some(origin) = parsed.server.origin.as_deref()
        && !origin.is_empty()
    {
        match url::Url::parse(origin) {
            Ok(u) if matches!(u.scheme(), "http" | "https") && u.host_str().is_some() => {
                if !matches!(u.path(), "" | "/") || u.query().is_some() || u.fragment().is_some() {
                    errors.push("[server] origin must be an http(s) origin without path or query".into());
                }
            }
            _ => errors.push(format!("[server] origin {origin:?} is not a valid http(s) URL")),
        }
    }
    if let Some(name) = parsed.server.name.as_deref() {
        if name.chars().any(|c| c.is_control()) {
            errors.push("[server] name must not contain control characters".into());
        } else if name.chars().count() > 60 {
            errors.push("[server] name must be 60 characters or fewer".into());
        }
    }

    // [theme]
    if let Some(t) = parsed.theme.as_ref() {
        validate_theme(t, &mut errors);
    }

    // [agents]
    let mut agent_names = BTreeSet::new();
    if let Some(agents) = parsed.agents.as_ref() {
        for (name, val) in agents {
            let Some(sub) = val.as_table() else {
                errors.push(format!("[agents.{name}] must be a table"));
                continue;
            };
            if name.trim().is_empty() || name.contains(':') || name.chars().any(|c| c.is_whitespace()) {
                errors.push(format!("[agents.{name}] name must not be empty or contain spaces or ':'"));
            }
            let cmd = sub.get("command").and_then(|v| v.as_str()).unwrap_or("").trim();
            if cmd.is_empty() {
                errors.push(format!("[agents.{name}] command is required"));
            } else {
                agent_names.insert(name.clone());
            }
            if let Some(v) = sub.get("args")
                && !is_string_array(v)
            {
                errors.push(format!("[agents.{name}] args must be a list of strings"));
            }
            if let Some(v) = sub.get("protocol") {
                match v.as_str() {
                    Some(p) if AGENT_PROTOCOLS.contains(&p) => {}
                    _ => errors.push(format!(
                        "[agents.{name}] protocol must be one of {}",
                        AGENT_PROTOCOLS.join(", ")
                    )),
                }
            }
            if let Some(v) = sub.get("model")
                && !v.is_str()
            {
                errors.push(format!("[agents.{name}] model must be a string"));
            }
            if let Some(v) = sub.get("models")
                && !is_string_array(v)
            {
                errors.push(format!("[agents.{name}] models must be a list of strings"));
            }
            if let Some(v) = sub.get("usage")
                && !v.is_bool()
            {
                errors.push(format!("[agents.{name}] usage must be a boolean"));
            }
            if let Some(v) = sub.get("usage_command")
                && let Err(e) = parse_command_argv(v)
            {
                errors.push(format!("[agents.{name}] usage_command: {e}"));
            }
            if let Some(v) = sub.get("usage_timeout_secs")
                && !matches!(v.as_integer(), Some(n) if (1..=120).contains(&n))
            {
                errors.push(format!("[agents.{name}] usage_timeout_secs must be between 1 and 120"));
            }
            if let Some(v) = sub.get("usage_ttl_secs")
                && !matches!(v.as_integer(), Some(n) if (5..=3600).contains(&n))
            {
                errors.push(format!("[agents.{name}] usage_ttl_secs must be between 5 and 3600"));
            }
        }
    }

    // [usage]
    if let Some(u) = parsed.usage.as_ref() {
        validate_usage(u, &mut errors);
    }

    // [locks]
    if let Some(l) = parsed.locks.as_ref() {
        validate_locks(l, &mut errors);
    }

    // [dispatcher]
    validate_harness(parsed.dispatcher.get("harness"), "[dispatcher] harness", &agent_names, &mut errors);
    if let Some(v) = parsed.dispatcher.get("effort") {
        match v.as_str() {
            Some("") => {}
            Some(e) if EFFORTS.contains(&e) => {}
            _ => errors.push(format!("[dispatcher] effort must be one of {}", EFFORTS.join(", "))),
        }
    }
    if let Some(v) = parsed.dispatcher.get("model")
        && !v.is_str()
    {
        errors.push("[dispatcher] model must be a string".into());
    }
    if let Some(v) = parsed.dispatcher.get("cwd")
        && v.as_str().map(str::trim).unwrap_or("").is_empty()
    {
        errors.push("[dispatcher] cwd must be a non-empty string".into());
    }
    if let Some(v) = parsed.dispatcher.get("compact_window") {
        match v.as_integer() {
            Some(n) if n >= 10_000 => {}
            _ => errors.push("[dispatcher] compact_window must be an integer >= 10000".into()),
        }
    }
    if let Some(v) = parsed.dispatcher.get("arrival_batch_secs") {
        match v.as_integer() {
            Some(n) if (0..=300).contains(&n) => {}
            _ => errors.push("[dispatcher] arrival_batch_secs must be an integer between 0 and 300".into()),
        }
    }

    // [workers]
    if let Some(w) = parsed.workers.as_ref() {
        validate_harness(w.get("harness"), "[workers] harness", &agent_names, &mut errors);
    }

    // [models]
    if let Some(m) = parsed.models.as_ref() {
        for key in ["work", "routine", "quick"] {
            if let Some(v) = m.get(key) {
                match v.as_str() {
                    Some(s) if MODELS.contains(&s) => {}
                    _ => errors.push(format!("[models] {key} must be one of {}", MODELS.join(", "))),
                }
            }
        }
        if let Some(v) = m.get("context") {
            let valid: Vec<&str> = CONTEXTS.iter().map(|c| c.0).collect();
            match v.as_str() {
                Some(s) if valid.contains(&s) => {}
                _ => errors.push(format!("[models] context must be one of {}", valid.join(", "))),
            }
        }
        if let Some(v) = m.get("fable")
            && v.as_str().map(str::trim).unwrap_or("").is_empty()
        {
            errors.push("[models] fable must be a non-empty string".into());
        }
    }

    // [approvals]
    for key in ["dispatcher", "shikigami"] {
        if let Some(v) = parsed.approvals.get(key) {
            match v.as_str() {
                Some(s) if permissions::MODES.contains(&s) => {}
                _ => errors.push(format!("[approvals] {key} must be one of {}", permissions::MODES.join(", "))),
            }
        }
    }
    if let Some(v) = parsed.approvals.get("deny_paths") {
        match v.as_array() {
            Some(arr) => {
                for item in arr {
                    match item.as_str() {
                        Some(p) if crate::paths::expand(p).starts_with('/') => {}
                        _ => errors.push(format!("[approvals] deny_paths entry {item} must be an absolute or ~/ path")),
                    }
                }
            }
            None => errors.push("[approvals] deny_paths must be a list of paths".into()),
        }
    }

    // [plugins]
    if let Some(v) = parsed.plugins.get("enabled") {
        match v.as_array() {
            Some(arr) => {
                for item in arr {
                    match item.as_str() {
                        Some(name)
                            if !name.is_empty()
                                && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_') => {}
                        _ => errors.push(format!(
                            "[plugins] enabled entry {item} must be a valid plugin name (alphanumeric, '-', '_')"
                        )),
                    }
                }
            }
            None => errors.push("[plugins] enabled must be a list of strings".into()),
        }
    }

    // [asr]
    if let Some(v) = parsed.asr.as_ref() {
        match v.as_table() {
            Some(t) => validate_asr(t, &mut errors),
            None => errors.push("[asr] must be a table".into()),
        }
    }

    // [voice]
    if let Some(v) = parsed.voice.as_ref() {
        match v.as_table() {
            Some(t) => validate_voice(t, &mut errors),
            None => errors.push("[voice] must be a table".into()),
        }
    }

    if errors.is_empty() { Ok(parsed) } else { Err(errors) }
}

fn is_string_array(v: &toml::Value) -> bool {
    v.as_array().is_some_and(|a| a.iter().all(|x| x.is_str()))
}

/// Parses a command configured as either a string (shlex-split) or a non-empty array of strings, expanding `~` on argv[0].
pub fn parse_command_argv(v: &toml::Value) -> Result<Vec<String>, String> {
    let mut parts = match v {
        toml::Value::String(s) => {
            let trimmed = s.trim();
            if trimmed.is_empty() {
                return Err("command must not be empty".into());
            }
            shlex::split(trimmed).ok_or_else(|| "unterminated quote in command".to_string())?
        }
        toml::Value::Array(arr) => {
            let mut out = Vec::with_capacity(arr.len());
            for item in arr {
                let s = item.as_str().ok_or_else(|| "command array must contain only strings".to_string())?;
                out.push(s.to_string());
            }
            out
        }
        _ => return Err("command must be a string or an array of strings".into()),
    };
    if parts.is_empty() || parts[0].trim().is_empty() {
        return Err("command must not be empty".into());
    }
    parts[0] = crate::paths::expand(&parts[0]);
    Ok(parts)
}

fn validate_usage(u: &toml::Table, errors: &mut Vec<String>) {
    if let Some(v) = u.get("harnesses")
        && !is_string_array(v)
    {
        errors.push("[usage] harnesses must be a list of strings".into());
    }
    if let Some(v) = u.get("timeout_secs")
        && !matches!(v.as_integer(), Some(n) if (1..=120).contains(&n))
    {
        errors.push("[usage] timeout_secs must be between 1 and 120".into());
    }
    if let Some(v) = u.get("ttl_secs")
        && !matches!(v.as_integer(), Some(n) if (5..=3600).contains(&n))
    {
        errors.push("[usage] ttl_secs must be between 5 and 3600".into());
    }
    if let Some(custom_val) = u.get("custom") {
        let Some(custom) = custom_val.as_table() else {
            errors.push("[usage.custom] must be a table".into());
            return;
        };
        for (name, val) in custom {
            let Some(sub) = val.as_table() else {
                errors.push(format!("[usage.custom.{name}] must be a table"));
                continue;
            };
            if name.trim().is_empty() || name.contains(':') || name.chars().any(|c| c.is_whitespace()) {
                errors.push(format!("[usage.custom.{name}] name must not be empty or contain spaces or ':'"));
            }
            match sub.get("usage_command").or_else(|| sub.get("command")) {
                Some(cmd) => {
                    if let Err(e) = parse_command_argv(cmd) {
                        errors.push(format!("[usage.custom.{name}] usage_command: {e}"));
                    }
                }
                None => errors.push(format!("[usage.custom.{name}] usage_command is required")),
            }
            if let Some(v) = sub.get("label")
                && !v.is_str()
            {
                errors.push(format!("[usage.custom.{name}] label must be a string"));
            }
            if let Some(v) = sub.get("usage").or_else(|| sub.get("enabled"))
                && !v.is_bool()
            {
                errors.push(format!("[usage.custom.{name}] usage must be a boolean"));
            }
            if let Some(v) = sub.get("timeout_secs")
                && !matches!(v.as_integer(), Some(n) if (1..=120).contains(&n))
            {
                errors.push(format!("[usage.custom.{name}] timeout_secs must be between 1 and 120"));
            }
            if let Some(v) = sub.get("ttl_secs")
                && !matches!(v.as_integer(), Some(n) if (5..=3600).contains(&n))
            {
                errors.push(format!("[usage.custom.{name}] ttl_secs must be between 5 and 3600"));
            }
        }
    }
}

fn validate_locks(l: &toml::Table, errors: &mut Vec<String>) {
    for (name, val) in l {
        let Some(sub) = val.as_table() else {
            errors.push(format!("[locks.{name}] must be a table"));
            continue;
        };
        if name.trim().is_empty() || name.chars().any(|c| c.is_control()) {
            errors.push(format!("[locks.{name}] name must not be empty or contain control characters"));
        }
        if let Some(cmd) = sub.get("check_command")
            && let Err(e) = parse_command_argv(cmd)
        {
            errors.push(format!("[locks.{name}] check_command: {e}"));
        }
        if let Some(v) = sub.get("timeout_secs")
            && !matches!(v.as_integer(), Some(n) if (1..=300).contains(&n))
        {
            errors.push(format!("[locks.{name}] timeout_secs must be between 1 and 300"));
        }
    }
}

fn validate_harness(val: Option<&toml::Value>, field: &str, agents: &BTreeSet<String>, errors: &mut Vec<String>) {
    let Some(v) = val else { return };
    let Some(h) = v.as_str() else {
        errors.push(format!("{field} must be a string"));
        return;
    };
    if h.is_empty() || h == harness::KIND {
        return;
    }
    if let Some(name) = h.strip_prefix("acp:") {
        if !agents.contains(name) {
            errors.push(format!("{field} references unknown agent {name:?} (define [agents.{name}] first)"));
        }
        return;
    }
    errors.push(format!("{field} must be {:?} or \"acp:<agent>\"", harness::KIND));
}

fn validate_theme(t: &toml::Table, errors: &mut Vec<String>) {
    if let Some(v) = t.get("preset") {
        match v.as_str() {
            Some("") => {}
            Some(p) if theme::PRESETS.contains(&p) => {}
            _ => errors.push(format!("[theme] preset must be one of {}", theme::PRESETS.join(", "))),
        }
    }
    if let Some(v) = t.get("mode") {
        match v.as_str() {
            Some("") => {}
            Some(m) if theme::MODES.contains(&m) => {}
            _ => errors.push(format!("[theme] mode must be one of {}", theme::MODES.join(", "))),
        }
    }
    if let Some(v) = t.get("accent") {
        match v.as_str() {
            Some("") => {}
            Some(a) if a.trim().starts_with('#') => {
                if theme::normalize_hex(a).is_none() {
                    errors.push(format!("[theme] accent {a:?} is not a valid #RGB or #RRGGBB hex color"));
                }
            }
            Some(a) if theme::CATPPUCCIN_ACCENTS.contains(&a) => {}
            _ => errors.push("[theme] accent must be a Catppuccin accent name or #RGB/#RRGGBB hex color".into()),
        }
    }
    for key in ["primary", "seed"] {
        if let Some(v) = t.get(key) {
            match v.as_str() {
                Some("") => {}
                Some(s) if theme::normalize_hex(s).is_some() => {}
                _ => errors.push(format!("[theme] {key} must be a valid #RGB or #RRGGBB hex color")),
            }
        }
    }
    if let Some(v) = t.get("name")
        && !v.is_str()
    {
        errors.push("[theme] name must be a string".into());
    }
    for side in ["dark", "light"] {
        if let Some(v) = t.get(side) {
            match v.as_table() {
                Some(sub) => validate_theme_side(side, sub, errors),
                None => errors.push(format!("[theme.{side}] must be a table")),
            }
        }
    }
}

fn validate_theme_side(side: &str, sub: &toml::Table, errors: &mut Vec<String>) {
    for (k, v) in sub {
        if k == "label" {
            if !v.is_str() {
                errors.push(format!("[theme.{side}] label must be a string"));
            }
            continue;
        }
        if k == "tints" {
            match v.as_array() {
                Some(arr) if arr.iter().all(|x| x.as_str().and_then(theme::normalize_hex).is_some()) => {}
                _ => errors.push(format!("[theme.{side}] tints must be a list of #RGB/#RRGGBB colors")),
            }
            continue;
        }
        if !theme::is_valid_token(k) {
            errors.push(format!("[theme.{side}] unknown color token {k:?}"));
            continue;
        }
        match v.as_str().and_then(theme::normalize_hex) {
            Some(_) => {}
            None => errors.push(format!("[theme.{side}] {k} must be a valid #RGB or #RRGGBB hex color")),
        }
    }
}

fn validate_asr(t: &toml::Table, errors: &mut Vec<String>) {
    if let Some(v) = t.get("mode") {
        match v.as_str() {
            Some(m) if ASR_MODES.contains(&m) => {}
            _ => errors.push(format!("[asr] mode must be one of {}", ASR_MODES.join(", "))),
        }
    }
    for key in ["url", "model", "fallback", "google_model", "google_url", "language"] {
        if let Some(v) = t.get(key)
            && !v.is_str()
        {
            errors.push(format!("[asr] {key} must be a string"));
        }
    }
    for key in ["url", "google_url"] {
        if let Some(v) = t.get(key).and_then(|v| v.as_str()).filter(|s| !s.is_empty())
            && url::Url::parse(v).is_err()
        {
            errors.push(format!("[asr] {key} {v:?} is not a valid URL"));
        }
    }
    if let Some(v) = t.get("vocab_max") {
        match v.as_integer() {
            Some(n) if (0..=1000).contains(&n) => {}
            _ => errors.push("[asr] vocab_max must be an integer between 0 and 1000".into()),
        }
    }
    if let Some(v) = t.get("zdr")
        && !v.is_bool()
    {
        errors.push("[asr] zdr must be a boolean".into());
    }
    for key in ["deny", "roots"] {
        if let Some(v) = t.get(key)
            && !is_string_array(v)
        {
            errors.push(format!("[asr] {key} must be a list of strings"));
        }
    }
    if let Some(v) = t.get("sources") {
        match v.as_table() {
            Some(src) => {
                for (k, val) in src {
                    if !matches!(k.as_str(), "chat" | "names" | "board" | "window" | "draft" | "auto") {
                        errors.push(format!("[asr.sources] unknown source {k:?}"));
                    } else if !val.is_bool() {
                        errors.push(format!("[asr.sources] {k} must be a boolean"));
                    }
                }
            }
            None => errors.push("[asr.sources] must be a table".into()),
        }
    }
}

fn validate_voice(t: &toml::Table, errors: &mut Vec<String>) {
    for key in ["on", "native_audio", "tts_fallback"] {
        if let Some(v) = t.get(key)
            && !v.is_bool()
        {
            errors.push(format!("[voice] {key} must be a boolean"));
        }
    }
    if let Some(v) = t.get("engine") {
        match v.as_str() {
            Some(e) if VOICE_ENGINES.contains(&e) => {}
            _ => errors.push(format!("[voice] engine must be one of {}", VOICE_ENGINES.join(", "))),
        }
    }
    if let Some(v) = t.get("turn_taking") {
        match v.as_str() {
            Some(s) if VOICE_TURN_TAKING.contains(&s) => {}
            _ => errors.push(format!("[voice] turn_taking must be one of {}", VOICE_TURN_TAKING.join(", "))),
        }
    }
    if let Some(v) = t.get("intelligence_level") {
        match v.as_str() {
            Some(s) if VOICE_INTELLIGENCE.contains(&s) => {}
            _ => errors.push(format!(
                "[voice] intelligence_level must be one of {}",
                VOICE_INTELLIGENCE.join(", ")
            )),
        }
    }
    if let Some(v) = t.get("multilingual_mode") {
        match v.as_str() {
            Some(s) if VOICE_MULTILINGUAL.contains(&s) => {}
            _ => errors.push(format!(
                "[voice] multilingual_mode must be one of {}",
                VOICE_MULTILINGUAL.join(", ")
            )),
        }
    }
    if let Some(v) = t.get("audio_speed") {
        match v.as_float().or_else(|| v.as_integer().map(|i| i as f64)) {
            Some(f) if (0.5..=1.5).contains(&f) => {}
            _ => errors.push("[voice] audio_speed must be between 0.5 and 1.5".into()),
        }
    }
    if let Some(v) = t.get("idle") {
        match v.as_integer() {
            Some(n) if (10..=3600).contains(&n) => {}
            _ => errors.push("[voice] idle must be between 10 and 3600 seconds".into()),
        }
    }
    for key in ["end_finished_ms", "end_trailing_ms", "end_native_ms"] {
        if let Some(v) = t.get(key) {
            match v.as_integer() {
                Some(n) if (300..=10_000).contains(&n) => {}
                _ => errors.push(format!("[voice] {key} must be between 300 and 10000")),
            }
        }
    }
    if let Some(v) = t.get("near_db") {
        match v.as_float().or_else(|| v.as_integer().map(|i| i as f64)) {
            Some(f) if (3.0..=40.0).contains(&f) => {}
            _ => errors.push("[voice] near_db must be between 3 and 40".into()),
        }
    }
    if let Some(v) = t.get("floor_db") {
        match v.as_float().or_else(|| v.as_integer().map(|i| i as f64)) {
            Some(f) if (-90.0..=-10.0).contains(&f) => {}
            _ => errors.push("[voice] floor_db must be between -90 and -10".into()),
        }
    }
    if let Some(v) = t.get("sections") {
        match v.as_array() {
            Some(arr) => {
                for item in arr {
                    match item.as_str() {
                        Some(s) if crate::voice::pack::SECTIONS.contains(&s) => {}
                        _ => errors.push(format!(
                            "[voice] sections entries must be in {}",
                            crate::voice::pack::SECTIONS.join(", ")
                        )),
                    }
                }
            }
            None => errors.push("[voice] sections must be a list of strings".into()),
        }
    }
    for key in ["additional_languages", "roots", "keywords"] {
        if let Some(v) = t.get(key)
            && !is_string_array(v)
        {
            errors.push(format!("[voice] {key} must be a list of strings"));
        }
    }
    if let Some(v) = t.get("pronounce") {
        match v.as_table() {
            Some(tbl) if tbl.values().all(|x| x.is_str()) => {}
            _ => errors.push("[voice] pronounce must be a table of strings".into()),
        }
    }
    for key in ["url", "search_url", "google_tts_url", "heygen_url"] {
        if let Some(v) = t.get(key) {
            match v.as_str() {
                Some("") => {}
                Some(u) if u.starts_with("https://") || u.starts_with("http://") => {}
                _ => errors.push(format!("[voice] {key} must be an http:// or https:// URL")),
            }
        }
    }
}

/// Read-only metadata returned alongside `GET` and `PUT /api/config`.
pub fn metadata(path: &Path, exists: bool, redacted: &[String]) -> Value {
    json!({
        "config_path": path.display().to_string(),
        "exists": exists,
        "live_sections": LIVE_SECTIONS,
        "restart_sections": RESTART_SECTIONS,
        "redacted": redacted,
        "options": {
            "theme_presets": theme::PRESETS,
            "theme_modes": theme::MODES,
            "catppuccin_accents": theme::CATPPUCCIN_ACCENTS,
            "permission_modes": permissions::MODES,
            "efforts": EFFORTS,
            "models": MODELS,
            "contexts": CONTEXTS.map(|c| c.0),
            "builtin_plugins": BUILTIN_PLUGINS,
            "agent_protocols": AGENT_PROTOCOLS,
            "default_harness": harness::KIND,
            "asr_modes": ASR_MODES,
            "voice_engines": VOICE_ENGINES,
            "voice_turn_taking": VOICE_TURN_TAKING,
            "voice_intelligence": VOICE_INTELLIGENCE,
            "voice_multilingual": VOICE_MULTILINGUAL,
            "voice_sections": crate::voice::pack::SECTIONS,
        }
    })
}

/// Reads and projects `path` for `GET /api/config`.
pub fn load_view(path: &Path) -> Result<Value, String> {
    let exists = path.exists();
    let raw_text = if exists {
        std::fs::read_to_string(path).map_err(|e| format!("could not read config: {e}"))?
    } else {
        String::new()
    };
    let table: toml::Table = if raw_text.trim().is_empty() {
        toml::Table::new()
    } else {
        toml::from_str(&raw_text).map_err(|e| format!("config.toml parse error: {e}"))?
    };
    Ok(view_from_table(path, exists, &table))
}

fn view_from_table(path: &Path, exists: bool, table: &toml::Table) -> Value {
    let (sanitized, redacted) = sanitize_table(table);
    let toml_text = toml::to_string_pretty(&sanitized).unwrap_or_default();
    json!({
        "config": effective_json(&sanitized),
        "toml": toml_text,
        "meta": metadata(path, exists, &redacted),
    })
}

/// Outcome of a validated, persisted `PUT /api/config`.
pub struct SaveResult {
    pub changed: Vec<String>,
    pub restart_required: bool,
    pub theme: theme::Config,
    pub view: Value,
}

/// Applies either a structured `{ "config": {...} }` or raw `{ "toml": "..." }` update to `path`.
/// Validates completely before touching disk, backs up the previous file to `.bak` (mode 0600), and writes atomically (mode 0600).
pub fn apply_update(path: &Path, payload: &Value) -> Result<SaveResult, Vec<String>> {
    let exists = path.exists();
    let existing_text = if exists {
        std::fs::read_to_string(path).map_err(|e| vec![format!("could not read config: {e}")])?
    } else {
        String::new()
    };
    let old_table: toml::Table = if existing_text.trim().is_empty() {
        toml::Table::new()
    } else {
        toml::from_str(&existing_text).map_err(|e| vec![format!("existing config.toml does not parse: {e}")])?
    };

    let new_table = if let Some(raw_toml) = payload.get("toml").and_then(|v| v.as_str()) {
        merge_raw_toml(&old_table, raw_toml)?
    } else if let Some(cfg_obj) = payload.get("config").and_then(|v| v.as_object()) {
        merge_structured(&old_table, cfg_obj)?
    } else {
        return Err(vec!["request body must contain a \"config\" object or a \"toml\" string".into()]);
    };

    let validated = validate_table(&new_table)?;
    let changed = diff_tables(&old_table, &new_table);

    if !changed.is_empty() {
        let patched = patch_toml(&existing_text, &old_table, &new_table);
        // Never write patched text unless it round-trips to the exact validated table.
        let final_text = match toml::from_str::<toml::Table>(&patched) {
            Ok(reparsed) if reparsed == new_table => patched,
            _ => toml::to_string_pretty(&new_table)
                .map_err(|e| vec![format!("could not serialize config: {e}")])?,
        };
        if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
            std::fs::create_dir_all(parent).map_err(|e| vec![format!("could not create config directory: {e}")])?;
        }
        if exists {
            let mut bak = path.as_os_str().to_owned();
            bak.push(".bak");
            util::write_file(Path::new(&bak), existing_text.as_bytes())
                .map_err(|e| vec![format!("could not write config backup: {e}")])?;
        }
        util::write_file(path, final_text.as_bytes())
            .map_err(|e| vec![format!("could not write config.toml: {e}")])?;
    }

    let restart_required = changed.iter().any(|k| !is_live_key(k));
    let theme_cfg = theme::Config::from_toml(validated.theme.as_ref());
    let view = view_from_table(path, exists || !changed.is_empty(), &new_table);
    Ok(SaveResult { changed, restart_required, theme: theme_cfg, view })
}

fn merge_raw_toml(old_table: &toml::Table, raw_toml: &str) -> Result<toml::Table, Vec<String>> {
    let submitted: toml::Table =
        toml::from_str(raw_toml).map_err(|e| vec![format!("TOML syntax error: {e}")])?;
    let secret_attempts = find_secret_keys(&submitted);
    if !secret_attempts.is_empty() {
        return Err(vec![format!(
            "secret fields cannot be modified through the config API: {}",
            secret_attempts.join(", ")
        )]);
    }
    for k in submitted.keys() {
        if !SECTIONS.contains(&k.as_str()) {
            return Err(vec![format!("unknown top-level section [{k}]")]);
        }
    }

    // Start from unmanaged sections in old_table, then overlay managed sections while preserving all secret keys from old_table.
    let mut merged = toml::Table::new();
    for (k, v) in old_table {
        if !SECTIONS.contains(&k.as_str()) {
            merged.insert(k.clone(), v.clone());
        }
    }
    for sec in SECTIONS {
        let old_sub = old_table.get(sec).and_then(|v| v.as_table());
        let new_sub = submitted.get(sec).and_then(|v| v.as_table());
        if let Some(sub_val) = submitted.get(sec)
            && !sub_val.is_table()
        {
            return Err(vec![format!("[{sec}] must be a table")]);
        }
        let mut path = vec![sec];
        let combined = merge_subtable_preserving_secrets(&mut path, old_sub, new_sub);
        if !combined.is_empty() {
            merged.insert(sec.into(), toml::Value::Table(combined));
        }
    }
    Ok(merged)
}

fn merge_subtable_preserving_secrets<'a>(
    path: &mut Vec<&'a str>,
    old_sub: Option<&'a toml::Table>,
    new_sub: Option<&'a toml::Table>,
) -> toml::Table {
    let mut out = toml::Table::new();
    if let Some(new_t) = new_sub {
        for (k, v) in new_t {
            match v {
                toml::Value::Table(child_new) => {
                    let child_old = old_sub.and_then(|o| o.get(k)).and_then(|x| x.as_table());
                    path.push(k.as_str());
                    let merged_child = merge_subtable_preserving_secrets(path, child_old, Some(child_new));
                    path.pop();
                    if !merged_child.is_empty() || path.first().copied() == Some("agents") || k == "pronounce" {
                        out.insert(k.clone(), toml::Value::Table(merged_child));
                    }
                }
                other => {
                    out.insert(k.clone(), other.clone());
                }
            }
        }
    }
    // Always restore any secret keys that existed on disk under this table.
    if let Some(old_t) = old_sub {
        for (k, v) in old_t {
            if is_secret_key(path, k) {
                out.insert(k.clone(), v.clone());
            } else if let toml::Value::Table(child_old) = v
                && !out.contains_key(k)
            {
                // Preserve secret keys nested inside a subtable even if the user omitted its non-secret fields.
                path.push(k.as_str());
                let kept_secrets = extract_secrets_only(path, child_old);
                path.pop();
                if !kept_secrets.is_empty() {
                    out.insert(k.clone(), toml::Value::Table(kept_secrets));
                }
            }
        }
    }
    out
}

fn extract_secrets_only<'a>(path: &mut Vec<&'a str>, table: &'a toml::Table) -> toml::Table {
    let mut out = toml::Table::new();
    for (k, v) in table {
        if is_secret_key(path, k) {
            out.insert(k.clone(), v.clone());
        } else if let toml::Value::Table(sub) = v {
            path.push(k.as_str());
            let nested = extract_secrets_only(path, sub);
            path.pop();
            if !nested.is_empty() {
                out.insert(k.clone(), toml::Value::Table(nested));
            }
        }
    }
    out
}

/// Merges a structured JSON `config` payload into `old_table`, touching only keys whose values actually changed from current effective values.
fn merge_structured(old_table: &toml::Table, input: &Map<String, Value>) -> Result<toml::Table, Vec<String>> {
    let (sanitized_old, _) = sanitize_table(old_table);
    let current = effective_json(&sanitized_old);
    let mut merged = old_table.clone();
    let mut errors = Vec::new();

    for (sec, val) in input {
        if !SECTIONS.contains(&sec.as_str()) {
            errors.push(format!("unknown section {sec:?}"));
            continue;
        }
        let Some(obj) = val.as_object() else {
            errors.push(format!("[{sec}] must be an object"));
            continue;
        };
        let cur_sec = current.get(sec).and_then(|v| v.as_object());

        if sec == "agents" {
            merge_agents_section(&mut merged, obj, &mut errors);
            continue;
        }
        if sec == "plugins" {
            merge_plugins_section(&mut merged, obj, cur_sec, &mut errors);
            continue;
        }
        if sec == "theme" {
            merge_theme_section(&mut merged, obj, cur_sec, &mut errors);
            continue;
        }

        let sec_tbl = ensure_table(&mut merged, sec);
        for (k, v) in obj {
            if is_secret_key(&[sec.as_str()], k) {
                errors.push(format!("secret field {sec}.{k} cannot be modified through the config API"));
                continue;
            }
            if cur_sec.and_then(|c| c.get(k)) == Some(v) {
                continue;
            }
            if sec == "asr" && k == "sources" {
                let Some(src_obj) = v.as_object() else {
                    errors.push("[asr.sources] must be an object".into());
                    continue;
                };
                let cur_src = cur_sec.and_then(|c| c.get("sources")).and_then(|x| x.as_object());
                let src_tbl = ensure_table(sec_tbl, "sources");
                for (sk, sv) in src_obj {
                    if cur_src.and_then(|c| c.get(sk)) == Some(sv) {
                        continue;
                    }
                    match json_to_toml(sv) {
                        Ok(tv) => {
                            src_tbl.insert(sk.clone(), tv);
                        }
                        Err(e) => errors.push(format!("[asr.sources] {sk}: {e}")),
                    }
                }
                if src_tbl.is_empty() {
                    sec_tbl.remove("sources");
                }
                continue;
            }
            if is_clearable_empty(sec, k, v) {
                sec_tbl.remove(k);
                continue;
            }
            match json_to_toml(v) {
                Ok(tv) => {
                    sec_tbl.insert(k.clone(), tv);
                }
                Err(e) => errors.push(format!("[{sec}] {k}: {e}")),
            }
        }
        if sec_tbl.is_empty() {
            merged.remove(sec);
        }
    }

    if errors.is_empty() { Ok(merged) } else { Err(errors) }
}

fn is_clearable_empty(sec: &str, key: &str, v: &Value) -> bool {
    let Some(s) = v.as_str() else { return false };
    if !s.is_empty() {
        return false;
    }
    matches!(
        (sec, key),
        ("server", "name" | "origin" | "restart_command")
            | ("sessions", "terminal")
            | ("dispatcher", "model" | "effort" | "name" | "harness")
            | ("workers", "harness" | "brief_prefix")
            | ("theme", "accent" | "primary" | "seed" | "name")
            | ("voice", "voice" | "memory" | "heygen_voice" | "tts_instructions" | "google_tts_instructions")
    )
}

fn merge_theme_section(
    merged: &mut toml::Table,
    obj: &Map<String, Value>,
    cur_sec: Option<&Map<String, Value>>,
    errors: &mut Vec<String>,
) {
    let sec_tbl = ensure_table(merged, "theme");
    for (k, v) in obj {
        if is_secret_key(&["theme"], k) {
            errors.push(format!("secret field theme.{k} cannot be modified"));
            continue;
        }
        if cur_sec.and_then(|c| c.get(k)) == Some(v) {
            continue;
        }
        if k == "dark" || k == "light" {
            let Some(side_obj) = v.as_object() else {
                errors.push(format!("[theme.{k}] must be an object"));
                continue;
            };
            let mut next = toml::Table::new();
            for (tk, tv) in side_obj {
                if tv.as_str().is_some_and(str::is_empty) {
                    continue;
                }
                match json_to_toml(tv) {
                    Ok(toml_v) => {
                        next.insert(tk.clone(), toml_v);
                    }
                    Err(e) => errors.push(format!("[theme.{k}] {tk}: {e}")),
                }
            }
            if next.is_empty() {
                sec_tbl.remove(k);
            } else {
                sec_tbl.insert(k.clone(), toml::Value::Table(next));
            }
            continue;
        }
        if is_clearable_empty("theme", k, v) {
            sec_tbl.remove(k);
            continue;
        }
        match json_to_toml(v) {
            Ok(tv) => {
                sec_tbl.insert(k.clone(), tv);
            }
            Err(e) => errors.push(format!("[theme] {k}: {e}")),
        }
    }
    if sec_tbl.is_empty() {
        merged.remove("theme");
    }
}

fn merge_plugins_section(
    merged: &mut toml::Table,
    obj: &Map<String, Value>,
    cur_sec: Option<&Map<String, Value>>,
    errors: &mut Vec<String>,
) {
    let sec_tbl = ensure_table(merged, "plugins");
    for k in obj.keys() {
        if is_secret_key(&["plugins"], k) {
            errors.push(format!("secret field plugins.{k} cannot be modified"));
        }
    }
    if let Some(enabled) = obj.get("enabled")
        && cur_sec.and_then(|c| c.get("enabled")) != Some(enabled)
    {
        match json_to_toml(enabled) {
            Ok(tv) => {
                sec_tbl.insert("enabled".into(), tv);
            }
            Err(e) => errors.push(format!("[plugins] enabled: {e}")),
        }
    }
    if let Some(settings) = obj.get("settings").and_then(|v| v.as_object()) {
        let cur_settings = cur_sec.and_then(|c| c.get("settings")).and_then(|v| v.as_object());
        for (name, val) in settings {
            if is_secret_key(&["plugins"], name) {
                errors.push(format!("secret field plugins.{name} cannot be modified"));
                continue;
            }
            if cur_settings.and_then(|c| c.get(name)) == Some(val) {
                continue;
            }
            let Some(sub_obj) = val.as_object() else {
                errors.push(format!("[plugins.{name}] must be an object"));
                continue;
            };
            let old_sub = sec_tbl.get(name).and_then(|v| v.as_table()).cloned();
            let mut path = vec!["plugins", name.as_str()];
            let next = merge_plugin_table(&mut path, old_sub.as_ref(), sub_obj, errors);
            if next.is_empty() {
                sec_tbl.remove(name);
            } else {
                sec_tbl.insert(name.clone(), toml::Value::Table(next));
            }
        }
    }
    if sec_tbl.is_empty() {
        merged.remove("plugins");
    }
}

fn merge_plugin_table<'a>(
    path: &mut Vec<&'a str>,
    old_sub: Option<&'a toml::Table>,
    new_obj: &'a Map<String, Value>,
    errors: &mut Vec<String>,
) -> toml::Table {
    let mut next = toml::Table::new();
    for (k, v) in new_obj {
        if is_secret_key(path, k) {
            let mut full = path.clone();
            full.push(k.as_str());
            errors.push(format!("secret field {} cannot be modified", full.join(".")));
            continue;
        }
        match v {
            Value::Object(child_obj) => {
                let child_old = old_sub.and_then(|o| o.get(k)).and_then(|x| x.as_table());
                path.push(k.as_str());
                let merged_child = merge_plugin_table(path, child_old, child_obj, errors);
                path.pop();
                if !merged_child.is_empty() {
                    next.insert(k.clone(), toml::Value::Table(merged_child));
                }
            }
            other => match json_to_toml(other) {
                Ok(tv) => {
                    let mut nested_secrets = Vec::new();
                    let mut vpath: Vec<&str> = path.clone();
                    vpath.push(k.as_str());
                    find_secret_keys_in_value(&mut vpath, &tv, &mut nested_secrets);
                    if !nested_secrets.is_empty() {
                        for s in nested_secrets {
                            errors.push(format!("secret field {s} cannot be modified"));
                        }
                        continue;
                    }
                    next.insert(k.clone(), tv);
                }
                Err(e) => errors.push(format!("[{}] {k}: {e}", path.join("."))),
            },
        }
    }
    // Preserve secret keys (env, headers, secret_file, etc.) at this depth and inside omitted subtables.
    if let Some(old_t) = old_sub {
        for (k, v) in old_t {
            if is_secret_key(path, k) {
                next.insert(k.clone(), v.clone());
            } else if let toml::Value::Table(child_old) = v
                && !next.contains_key(k)
            {
                path.push(k.as_str());
                let kept = extract_secrets_only(path, child_old);
                path.pop();
                if !kept.is_empty() {
                    next.insert(k.clone(), toml::Value::Table(kept));
                }
            }
        }
    }
    next
}

fn find_secret_keys_in_value<'a>(path: &mut Vec<&'a str>, val: &'a toml::Value, found: &mut Vec<String>) {
    match val {
        toml::Value::Table(sub) => find_secret_keys_rec(path, sub, found),
        toml::Value::Array(items) => {
            for item in items {
                find_secret_keys_in_value(path, item, found);
            }
        }
        _ => {}
    }
}

fn merge_agents_section(merged: &mut toml::Table, obj: &Map<String, Value>, errors: &mut Vec<String>) {
    let old_agents = merged.get("agents").and_then(|v| v.as_table()).cloned().unwrap_or_default();
    let mut next_agents = toml::Table::new();
    for (name, val) in obj {
        let Some(sub_obj) = val.as_object() else {
            errors.push(format!("[agents.{name}] must be an object"));
            continue;
        };
        let old_sub = old_agents.get(name).and_then(|v| v.as_table());
        let mut next = toml::Table::new();
        for (k, v) in sub_obj {
            if is_secret_key(&["agents", name.as_str()], k) {
                errors.push(format!("secret field agents.{name}.{k} cannot be modified"));
                continue;
            }
            if k == "model" && v.as_str().is_some_and(str::is_empty) {
                continue;
            }
            if matches!(k.as_str(), "args" | "models") && v.as_array().is_some_and(Vec::is_empty) {
                continue;
            }
            if k == "protocol" && v.as_str() == Some("acp") && old_sub.and_then(|o| o.get("protocol")).is_none() {
                continue;
            }
            match json_to_toml(v) {
                Ok(tv) => {
                    next.insert(k.clone(), tv);
                }
                Err(e) => errors.push(format!("[agents.{name}] {k}: {e}")),
            }
        }
        // Preserve any secret keys (such as env) on existing agents.
        if let Some(old_t) = old_sub {
            for (k, v) in old_t {
                if is_secret_key(&["agents", name.as_str()], k) {
                    next.insert(k.clone(), v.clone());
                }
            }
        }
        next_agents.insert(name.clone(), toml::Value::Table(next));
    }
    if next_agents.is_empty() {
        merged.remove("agents");
    } else {
        merged.insert("agents".into(), toml::Value::Table(next_agents));
    }
}

fn ensure_table<'a>(parent: &'a mut toml::Table, key: &str) -> &'a mut toml::Table {
    if !parent.get(key).is_some_and(|v| v.is_table()) {
        parent.insert(key.into(), toml::Value::Table(toml::Table::new()));
    }
    parent.get_mut(key).and_then(|v| v.as_table_mut()).expect("table inserted")
}

fn json_to_toml(v: &Value) -> Result<toml::Value, String> {
    match v {
        Value::Null => Err("null values are not supported in TOML".into()),
        Value::Bool(b) => Ok(toml::Value::Boolean(*b)),
        Value::Number(n) => {
            if let Some(i) = n.as_i64() {
                Ok(toml::Value::Integer(i))
            } else if let Some(u) = n.as_u64() {
                i64::try_from(u).map(toml::Value::Integer).map_err(|_| "integer out of range".into())
            } else if let Some(f) = n.as_f64() {
                if f.is_finite() { Ok(toml::Value::Float(f)) } else { Err("number must be finite".into()) }
            } else {
                Err("invalid number".into())
            }
        }
        Value::String(s) => Ok(toml::Value::String(s.clone())),
        Value::Array(arr) => {
            let mut out = Vec::with_capacity(arr.len());
            for item in arr {
                out.push(json_to_toml(item)?);
            }
            Ok(toml::Value::Array(out))
        }
        Value::Object(map) => {
            let mut tbl = toml::Table::new();
            for (k, val) in map {
                tbl.insert(k.clone(), json_to_toml(val)?);
            }
            Ok(toml::Value::Table(tbl))
        }
    }
}

/// Lists all dotted key paths whose values differ between `old` and `new`.
fn diff_tables(old: &toml::Table, new: &toml::Table) -> Vec<String> {
    let mut changed = Vec::new();
    let mut prefix = Vec::new();
    diff_rec(&mut prefix, old, new, &mut changed);
    changed.sort();
    changed
}

fn diff_rec<'a>(prefix: &mut Vec<&'a str>, old: &'a toml::Table, new: &'a toml::Table, out: &mut Vec<String>) {
    let mut keys: BTreeSet<&'a str> = BTreeSet::new();
    for k in old.keys() {
        keys.insert(k.as_str());
    }
    for k in new.keys() {
        keys.insert(k.as_str());
    }
    for k in keys {
        match (old.get(k), new.get(k)) {
            (Some(toml::Value::Table(a)), Some(toml::Value::Table(b))) => {
                prefix.push(k);
                diff_rec(prefix, a, b, out);
                prefix.pop();
            }
            (None, Some(toml::Value::Table(b))) if !b.is_empty() => {
                prefix.push(k);
                collect_leaf_paths(prefix, b, out);
                prefix.pop();
            }
            (Some(toml::Value::Table(a)), None) if !a.is_empty() => {
                prefix.push(k);
                collect_leaf_paths(prefix, a, out);
                prefix.pop();
            }
            (a, b) if a != b => {
                let mut full = prefix.clone();
                full.push(k);
                out.push(full.join("."));
            }
            _ => {}
        }
    }
}

fn collect_leaf_paths<'a>(prefix: &mut Vec<&'a str>, tbl: &'a toml::Table, out: &mut Vec<String>) {
    for (k, v) in tbl {
        match v {
            toml::Value::Table(sub) if !sub.is_empty() => {
                prefix.push(k.as_str());
                collect_leaf_paths(prefix, sub, out);
                prefix.pop();
            }
            _ => {
                let mut full = prefix.clone();
                full.push(k.as_str());
                out.push(full.join("."));
            }
        }
    }
}

// ---------- comment-preserving TOML patcher ----------

/// Flattens a `toml::Table` into section path -> (key -> non-table value, or inline table for leaf maps).
fn collect_sections(table: &toml::Table) -> BTreeMap<Vec<String>, BTreeMap<String, toml::Value>> {
    let mut sections: BTreeMap<Vec<String>, BTreeMap<String, toml::Value>> = BTreeMap::new();
    collect_rec(&[], table, &mut sections);
    sections
}

fn collect_rec(
    path: &[String],
    table: &toml::Table,
    sections: &mut BTreeMap<Vec<String>, BTreeMap<String, toml::Value>>,
) {
    let mut scalars = BTreeMap::new();
    for (k, v) in table {
        match v {
            toml::Value::Table(sub) if !is_inline_map(path, k) => {
                let mut next = path.to_vec();
                next.push(k.clone());
                collect_rec(&next, sub, sections);
            }
            other => {
                scalars.insert(k.clone(), other.clone());
            }
        }
    }
    if !scalars.is_empty() || path.first().map(String::as_str) == Some("agents") && path.len() == 2 {
        sections.insert(path.to_vec(), scalars);
    }
}

fn is_inline_map(path: &[String], key: &str) -> bool {
    (path.first().map(String::as_str) == Some("voice") && key == "pronounce")
        || (matches!(path.first().map(String::as_str), Some("agents" | "plugins")) && matches!(key, "env" | "headers"))
}

fn format_key(k: &str) -> String {
    if !k.is_empty() && k.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-') {
        k.to_string()
    } else {
        serde_json::to_string(k).unwrap_or_else(|_| format!("\"{k}\""))
    }
}

fn format_header(path: &[String]) -> String {
    format!("[{}]", path.iter().map(|s| format_key(s)).collect::<Vec<_>>().join("."))
}

fn format_kv(key: &str, val: &toml::Value) -> String {
    let mut t = toml::Table::new();
    t.insert(key.into(), val.clone());
    toml::to_string(&t).unwrap_or_else(|_| format!("{} = {val}\n", format_key(key))).trim_end().to_string()
}

/// Patches `existing` in place to match `new_table` while preserving untouched lines, comments, and secret fields.
pub fn patch_toml(existing: &str, old_table: &toml::Table, new_table: &toml::Table) -> String {
    let old_secs = collect_sections(old_table);
    let new_secs = collect_sections(new_table);

    if existing.trim().is_empty() {
        return toml::to_string_pretty(new_table).unwrap_or_default();
    }

    let lines: Vec<&str> = existing.lines().collect();
    let mut out: Vec<String> = Vec::with_capacity(lines.len() + 16);
    let mut cur_sec: Vec<String> = Vec::new();
    let mut seen_secs: BTreeSet<Vec<String>> = BTreeSet::new();
    let mut emitted_keys: BTreeMap<Vec<String>, BTreeSet<String>> = BTreeMap::new();
    let mut cur_dropped = false;

    let flush_additions = |sec: &Vec<String>,
                           out: &mut Vec<String>,
                           new_secs: &BTreeMap<Vec<String>, BTreeMap<String, toml::Value>>,
                           emitted: &mut BTreeMap<Vec<String>, BTreeSet<String>>| {
        let Some(new_map) = new_secs.get(sec) else { return };
        let done = emitted.entry(sec.clone()).or_default();
        let to_add: Vec<(&String, &toml::Value)> = new_map.iter().filter(|(k, _)| !done.contains(*k)).collect();
        if to_add.is_empty() {
            return;
        }
        // Insert new keys before trailing blank lines of the current section.
        let mut trailing_blanks = 0usize;
        while trailing_blanks < out.len() && out[out.len() - 1 - trailing_blanks].trim().is_empty() {
            trailing_blanks += 1;
        }
        let insert_at = out.len() - trailing_blanks;
        let mut added = Vec::with_capacity(to_add.len());
        for (k, v) in to_add {
            done.insert(k.clone());
            added.push(format_kv(k, v));
        }
        out.splice(insert_at..insert_at, added);
    };

    let mut i = 0usize;
    while i < lines.len() {
        let line = lines[i];
        let trimmed = line.trim();

        if trimmed.is_empty() || trimmed.starts_with('#') {
            if !cur_dropped {
                out.push(line.to_string());
            }
            i += 1;
            continue;
        }

        if let Some(sec_path) = parse_section_header(trimmed) {
            if !cur_dropped {
                flush_additions(&cur_sec, &mut out, &new_secs, &mut emitted_keys);
            }
            cur_sec = sec_path;
            seen_secs.insert(cur_sec.clone());
            // Keep the header if the section still exists directly OR has child subtables in new_secs.
            let still_alive = new_secs.contains_key(&cur_sec)
                || new_secs.keys().any(|p| p.len() > cur_sec.len() && p.starts_with(&cur_sec));
            cur_dropped = !still_alive;
            if !cur_dropped {
                out.push(line.to_string());
            }
            i += 1;
            continue;
        }

        // Key-value assignment (possibly multiline).
        let span_end = find_value_end(&lines, i);
        if cur_dropped {
            i = span_end + 1;
            continue;
        }
        if let Some(key) = parse_assignment_key(trimmed) {
            let old_val = old_secs.get(&cur_sec).and_then(|m| m.get(&key));
            let new_val = new_secs.get(&cur_sec).and_then(|m| m.get(&key));
            emitted_keys.entry(cur_sec.clone()).or_default().insert(key.clone());
            match (old_val, new_val) {
                (Some(a), Some(b)) if a == b => {
                    for l in &lines[i..=span_end] {
                        out.push((*l).to_string());
                    }
                }
                (_, Some(b)) => {
                    out.push(format_kv(&key, b));
                }
                (_, None) => {
                    // Key was removed.
                }
            }
        } else {
            for l in &lines[i..=span_end] {
                out.push((*l).to_string());
            }
        }
        i = span_end + 1;
    }

    if !cur_dropped {
        flush_additions(&cur_sec, &mut out, &new_secs, &mut emitted_keys);
    }

    // Append any newly added sections not present in the original file.
    for (sec, map) in &new_secs {
        if seen_secs.contains(sec) {
            continue;
        }
        if !out.is_empty() && !out.last().is_some_and(|l| l.trim().is_empty()) {
            out.push(String::new());
        }
        if !sec.is_empty() {
            out.push(format_header(sec));
        }
        for (k, v) in map {
            out.push(format_kv(k, v));
        }
    }

    let mut result = out.join("\n");
    if !result.ends_with('\n') {
        result.push('\n');
    }
    result
}

fn parse_section_header(trimmed: &str) -> Option<Vec<String>> {
    if !trimmed.starts_with('[') || trimmed.starts_with("[[") {
        return None;
    }
    let rest = &trimmed[1..];
    let mut in_dq = false;
    let mut in_sq = false;
    let mut esc = false;
    let mut close = None;
    for (idx, c) in rest.char_indices() {
        if in_dq {
            if esc {
                esc = false;
            } else if c == '\\' {
                esc = true;
            } else if c == '"' {
                in_dq = false;
            }
        } else if in_sq {
            if c == '\'' {
                in_sq = false;
            }
        } else {
            match c {
                '"' => in_dq = true,
                '\'' => in_sq = true,
                ']' => {
                    close = Some(idx);
                    break;
                }
                _ => {}
            }
        }
    }
    let close = close?;
    let after = rest[close + 1..].trim();
    if !after.is_empty() && !after.starts_with('#') {
        return None;
    }
    let inner = &rest[..close];
    parse_dotted_key(inner)
}

fn parse_assignment_key(trimmed: &str) -> Option<String> {
    let mut in_dq = false;
    let mut in_sq = false;
    let mut esc = false;
    let mut eq = None;
    for (idx, c) in trimmed.char_indices() {
        if in_dq {
            if esc {
                esc = false;
            } else if c == '\\' {
                esc = true;
            } else if c == '"' {
                in_dq = false;
            }
        } else if in_sq {
            if c == '\'' {
                in_sq = false;
            }
        } else {
            match c {
                '"' => in_dq = true,
                '\'' => in_sq = true,
                '=' => {
                    eq = Some(idx);
                    break;
                }
                '#' => return None,
                _ => {}
            }
        }
    }
    let eq = eq?;
    let parts = parse_dotted_key(trimmed[..eq].trim())?;
    (parts.len() == 1).then(|| parts.into_iter().next().unwrap())
}

fn parse_dotted_key(s: &str) -> Option<Vec<String>> {
    let mut parts = Vec::new();
    let mut cur = String::new();
    let mut chars = s.trim().chars().peekable();
    while let Some(&c) = chars.peek() {
        if c.is_whitespace() {
            chars.next();
            continue;
        }
        if c == '"' {
            chars.next();
            let mut esc = false;
            let mut closed = false;
            for ch in chars.by_ref() {
                if esc {
                    cur.push(ch);
                    esc = false;
                } else if ch == '\\' {
                    esc = true;
                } else if ch == '"' {
                    closed = true;
                    break;
                } else {
                    cur.push(ch);
                }
            }
            if !closed {
                return None;
            }
            parts.push(std::mem::take(&mut cur));
            while chars.peek().is_some_and(|x| x.is_whitespace()) {
                chars.next();
            }
            if chars.peek() == Some(&'.') {
                chars.next();
            } else if chars.peek().is_some() {
                return None;
            }
        } else if c == '\'' {
            chars.next();
            let mut closed = false;
            for ch in chars.by_ref() {
                if ch == '\'' {
                    closed = true;
                    break;
                }
                cur.push(ch);
            }
            if !closed {
                return None;
            }
            parts.push(std::mem::take(&mut cur));
            while chars.peek().is_some_and(|x| x.is_whitespace()) {
                chars.next();
            }
            if chars.peek() == Some(&'.') {
                chars.next();
            } else if chars.peek().is_some() {
                return None;
            }
        } else {
            while let Some(&ch) = chars.peek() {
                if ch == '.' || ch.is_whitespace() {
                    break;
                }
                cur.push(ch);
                chars.next();
            }
            if cur.is_empty() {
                return None;
            }
            parts.push(std::mem::take(&mut cur));
            while chars.peek().is_some_and(|x| x.is_whitespace()) {
                chars.next();
            }
            if chars.peek() == Some(&'.') {
                chars.next();
            } else if chars.peek().is_some() {
                return None;
            }
        }
    }
    (!parts.is_empty()).then_some(parts)
}

/// Finds the inclusive end line index of a TOML value starting on `start` (handles multiline strings, arrays, and inline tables).
fn find_value_end(lines: &[&str], start: usize) -> usize {
    let mut brackets = 0i32;
    let mut braces = 0i32;
    let mut triple_dq = false;
    let mut triple_sq = false;

    for (idx, line) in lines.iter().enumerate().skip(start) {
        let b = line.as_bytes();
        let mut j = if idx == start {
            match line.find('=') {
                Some(eq) => eq + 1,
                None => return start,
            }
        } else {
            0
        };
        let mut in_dq = false;
        let mut in_sq = false;
        let mut esc = false;
        while j < b.len() {
            if triple_dq {
                if esc {
                    esc = false;
                    j += 1;
                } else if b[j] == b'\\' {
                    esc = true;
                    j += 1;
                } else if b[j..].starts_with(b"\"\"\"") {
                    triple_dq = false;
                    j += 3;
                } else {
                    j += 1;
                }
                continue;
            }
            if triple_sq {
                if b[j..].starts_with(b"'''") {
                    triple_sq = false;
                    j += 3;
                } else {
                    j += 1;
                }
                continue;
            }
            if in_dq {
                if esc {
                    esc = false;
                } else if b[j] == b'\\' {
                    esc = true;
                } else if b[j] == b'"' {
                    in_dq = false;
                }
                j += 1;
                continue;
            }
            if in_sq {
                if b[j] == b'\'' {
                    in_sq = false;
                }
                j += 1;
                continue;
            }
            if b[j] == b'#' {
                break;
            }
            if b[j..].starts_with(b"\"\"\"") {
                triple_dq = true;
                j += 3;
                continue;
            }
            if b[j..].starts_with(b"'''") {
                triple_sq = true;
                j += 3;
                continue;
            }
            match b[j] {
                b'"' => in_dq = true,
                b'\'' => in_sq = true,
                b'[' => brackets += 1,
                b']' => brackets -= 1,
                b'{' => braces += 1,
                b'}' => braces -= 1,
                _ => {}
            }
            j += 1;
        }
        if !triple_dq && !triple_sq && brackets <= 0 && braces <= 0 {
            return idx;
        }
    }
    lines.len().saturating_sub(1)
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

        for leaked in [
            "openrouter-key",
            "api_key",
            "sk-live-secret",
            "top-secret",
            "secret-tok",
            "argon2-secret",
            "private_extra",
            "key_file",
            "headers",
        ] {
            assert!(!dumped.contains(leaked), "sanitized TOML leaked {leaked}: {dumped}");
            assert!(!view.contains(leaked), "effective JSON leaked {leaked}: {view}");
        }
        // Legitimate non-secret keys remain visible.
        assert!(dumped.contains("keywords"));
        assert!(view.contains("seimei"));
        assert!(redacted.contains(&"asr.key_file".to_string()));
        assert!(redacted.contains(&"agents.dsh.env".to_string()));
        assert!(redacted.contains(&"plugins.mytool.headers".to_string()));
    }

    #[test]
    fn validate_rejects_bad_values() {
        let cases = [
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
        ];
        for src in cases {
            let t: toml::Table = toml::from_str(src).unwrap();
            assert!(validate_table(&t).is_err(), "expected validation failure for:\n{src}");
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

        // Reject invalid edit without modifying disk or creating backup.
        let bad = json!({ "config": { "theme": { "primary": "not-a-color" } } });
        assert!(apply_update(&path, &bad).is_err());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), initial);

        // Reject attempt to write a secret key.
        let secret_edit = json!({ "toml": "[asr]\nkey_file = \"/etc/passwd\"\n" });
        assert!(apply_update(&path, &secret_edit).is_err());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), initial);

        // Valid structured edit updates only [server] name and preserves comments and secrets.
        let res = apply_update(&path, &json!({ "config": { "server": { "name": "kuro" } } })).unwrap();
        assert_eq!(res.changed, vec!["server.name"]);
        assert!(res.restart_required);

        let after = std::fs::read_to_string(&path).unwrap();
        assert!(after.contains("# Top comment stays"));
        assert!(after.contains("port = 8417 # keep port"));
        assert!(after.contains("name = \"kuro\""));
        assert!(after.contains("key_file = \"~/.config/seimei/openrouter-key\""));
        assert!(after.contains("TOKEN = \"super-secret\""));

        #[cfg(unix)]
        {
            let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600);
        }
        let bak = path.with_extension("toml.bak");
        assert_eq!(std::fs::read_to_string(&bak).unwrap(), initial);
        #[cfg(unix)]
        assert_eq!(std::fs::metadata(&bak).unwrap().permissions().mode() & 0o777, 0o600);

        // Theme-only change does not require a restart.
        let theme_res = apply_update(&path, &json!({ "config": { "theme": { "preset": "nord" } } })).unwrap();
        assert_eq!(theme_res.changed, vec!["theme.preset"]);
        assert!(!theme_res.restart_required);
        assert_eq!(theme_res.theme.preset.as_deref(), Some("nord"));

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

        // GET /api/config view redacts nested secret_file consistently.
        let view = load_view(&path).unwrap();
        assert!(!view.to_string().contains("peer-bob"), "GET view leaked secret_file: {view}");
        assert!(
            view["meta"]["redacted"].as_array().unwrap().iter().any(|v| v == "plugins.peers.bob.secret_file"),
            "{:?}",
            view["meta"]["redacted"]
        );

        // Structured PUT cannot overwrite existing nested secret_file.
        let overwrite = json!({
            "config": {
                "plugins": {
                    "enabled": ["peers"],
                    "settings": {
                        "peers": {
                            "self_name": "alice",
                            "bob": {
                                "url": "https://bob.example.com",
                                "secret_file": "/etc/passwd",
                                "max_hops": 2,
                                "description": "Bob"
                            }
                        }
                    }
                }
            }
        });
        assert!(apply_update(&path, &overwrite).is_err());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), initial);

        // Structured PUT cannot inject secret_file on a new nested peer either.
        let inject = json!({
            "config": {
                "plugins": {
                    "enabled": ["peers"],
                    "settings": {
                        "peers": {
                            "self_name": "alice",
                            "bob": {
                                "url": "https://bob.example.com",
                                "max_hops": 2,
                                "description": "Bob"
                            },
                            "carol": {
                                "url": "https://carol.example.com",
                                "secret_file": "/etc/shadow"
                            }
                        }
                    }
                }
            }
        });
        assert!(apply_update(&path, &inject).is_err());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), initial);

        // Editing a non-secret peer field via structured PUT preserves secret_file and comments on disk.
        let edit_hops = json!({
            "config": {
                "plugins": {
                    "enabled": ["peers"],
                    "settings": {
                        "peers": {
                            "self_name": "alice",
                            "bob": {
                                "url": "https://bob.example.com",
                                "max_hops": 5,
                                "description": "Bob"
                            }
                        }
                    }
                }
            }
        });
        let saved = apply_update(&path, &edit_hops).unwrap();
        assert_eq!(saved.changed, vec!["plugins.peers.bob.max_hops"]);
        let after = std::fs::read_to_string(&path).unwrap();
        assert!(after.contains("max_hops = 5"), "{after}");
        assert!(after.contains("secret_file = \"~/.local/share/seimei/secrets/peer-bob\" # keep secret"), "{after}");
        assert!(!saved.view.to_string().contains("peer-bob"));

        // Omitting the peer subtable in a partial structured update still preserves its secret_file.
        let partial = json!({
            "config": {
                "plugins": {
                    "enabled": ["peers"],
                    "settings": {
                        "peers": {
                            "self_name": "alice-2"
                        }
                    }
                }
            }
        });
        let saved2 = apply_update(&path, &partial).unwrap();
        assert!(saved2.changed.contains(&"plugins.peers.self_name".to_string()));
        let after2 = std::fs::read_to_string(&path).unwrap();
        assert!(after2.contains("self_name = \"alice-2\""), "{after2}");
        assert!(after2.contains("secret_file = \"~/.local/share/seimei/secrets/peer-bob\""), "{after2}");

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
        assert!(errs.iter().any(|e| e.contains("usage must be a boolean")), "{errs:?}");
        assert!(errs.iter().any(|e| e.contains("usage_command")), "{errs:?}");
        assert!(errs.iter().any(|e| e.contains("usage_timeout_secs")), "{errs:?}");
        assert!(errs.iter().any(|e| e.contains("[usage] harnesses")), "{errs:?}");
        assert!(errs.iter().any(|e| e.contains("[usage] ttl_secs")), "{errs:?}");
        assert!(errs.iter().any(|e| e.contains("[usage.custom.broken]")), "{errs:?}");
        assert!(errs.iter().any(|e| e.contains("[locks.deploy] check_command")), "{errs:?}");
        assert!(errs.iter().any(|e| e.contains("[locks.deploy] timeout_secs")), "{errs:?}");
    }
}
