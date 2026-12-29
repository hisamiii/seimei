//! Server configuration (`config.toml`): parsing, schema-driven validation, secret-safe projection, and comment-preserving atomic saves.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use serde::Deserialize;
use serde_json::{Map, Value, json};

use crate::workers::{CONTEXTS, EFFORTS, MODELS, harness};
use crate::{permissions, theme, util};

pub const SECTIONS: [&str; 16] = [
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
    "notify",
    "hooks",
    "plugins",
    "asr",
    "voice",
];
pub const LIVE_SECTIONS: [&str; 1] = ["theme"];
pub const RESTART_SECTIONS: [&str; 15] = [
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
    "notify",
    "hooks",
    "plugins",
    "asr",
    "voice",
];
pub const BUILTIN_PLUGINS: [&str; 6] = ["desktop", "browser", "music", "queue", "watch", "peers"];
pub const ASR_MODES: [&str; 2] = ["transcribe", "voice_note"];
pub const AGENT_PROTOCOLS: [&str; 2] = ["acp", "codex"];
const CONTEXT_NAMES: [&str; 4] = [CONTEXTS[0].0, CONTEXTS[1].0, CONTEXTS[2].0, CONTEXTS[3].0];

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

#[derive(Clone, Copy)]
enum Kind {
    Str,
    NonEmptyStr,
    Bool,
    StrList,
    Map,
    Url,
    HttpOrigin,
    Color,
    Accent,
    Harness,
    Command,
    Int(i64, i64),
    Num(f64, f64),
    Enum { opts: &'static [&'static str], allow_empty: bool, is_list: bool },
}
struct FieldSpec {
    key: &'static str,
    kind: Kind,
    clearable: bool,
    visible: bool,
}
struct SectionSpec {
    name: &'static str,
    live: bool,
    is_map: bool,
    visible: bool,
    fields: &'static [FieldSpec],
}

const fn f(key: &'static str, kind: Kind) -> FieldSpec {
    FieldSpec { key, kind, clearable: false, visible: true }
}
const fn fc(key: &'static str, kind: Kind) -> FieldSpec {
    FieldSpec { key, kind, clearable: true, visible: true }
}
const fn fh(key: &'static str, kind: Kind) -> FieldSpec {
    FieldSpec { key, kind, clearable: false, visible: false }
}
const fn fe(key: &'static str, opts: &'static [&'static str], allow_empty: bool, clearable: bool) -> FieldSpec {
    FieldSpec { key, kind: Kind::Enum { opts, allow_empty, is_list: false }, clearable, visible: true }
}
const fn sec(name: &'static str, fields: &'static [FieldSpec]) -> SectionSpec {
    SectionSpec { name, live: false, is_map: false, visible: true, fields }
}

const ASR_FIELDS: &[FieldSpec] = &[
    fe("mode", &ASR_MODES, false, false),
    f("url", Kind::Url),
    f("model", Kind::Str),
    f("fallback", Kind::Str),
    f("google_model", Kind::Str),
    f("google_url", Kind::Url),
    f("language", Kind::Str),
    f("vocab_max", Kind::Int(0, 1000)),
    f("zdr", Kind::Bool),
    f("deny", Kind::StrList),
    f("roots", Kind::StrList),
];

const SCHEMA: &[SectionSpec] = &[
    sec(
        "server",
        &[
            f("port", Kind::Int(1, 65535)),
            fc("origin", Kind::HttpOrigin),
            fc("name", Kind::Str),
            f("web", Kind::Bool),
            f("adb", Kind::Int(0, 65535)),
            fc("restart_command", Kind::Str),
        ],
    ),
    SectionSpec {
        live: true,
        ..sec(
            "theme",
            &[
                fe("preset", &theme::PRESETS, true, false),
                fe("mode", &theme::MODES, true, false),
                fc("accent", Kind::Accent),
                fc("primary", Kind::Color),
                fc("seed", Kind::Color),
                fc("name", Kind::Str),
            ],
        )
    },
    sec("host", &[f("about", Kind::Str)]),
    sec("sessions", &[fc("terminal", Kind::Str)]),
    sec(
        "dispatcher",
        &[
            fc("harness", Kind::Harness),
            fc("model", Kind::Str),
            fe("effort", &EFFORTS, true, true),
            fc("name", Kind::Str),
            f("cwd", Kind::NonEmptyStr),
            f("compact_window", Kind::Int(10_000, i64::MAX)),
            f("arrival_batch_secs", Kind::Int(0, 300)),
        ],
    ),
    sec(
        "models",
        &[
            fe("work", &MODELS, false, false),
            fe("routine", &MODELS, false, false),
            fe("quick", &MODELS, false, false),
            fe("context", &CONTEXT_NAMES, false, false),
            f("fable", Kind::NonEmptyStr),
        ],
    ),
    sec(
        "approvals",
        &[
            fe("dispatcher", &permissions::MODES, false, false),
            fe("shikigami", &permissions::MODES, false, false),
            f("deny_paths", Kind::StrList),
        ],
    ),
    sec(
        "workers",
        &[
            fc("harness", Kind::Harness),
            fe("permissions", &permissions::WORKER_PERMISSIONS, true, false),
            fc("brief_prefix", Kind::Str),
        ],
    ),
    sec(
        "plugins",
        &[
            f("enabled", Kind::Enum { opts: &BUILTIN_PLUGINS, allow_empty: false, is_list: true }),
            f("settings", Kind::Map),
        ],
    ),
    SectionSpec {
        is_map: true,
        ..sec(
            "agents",
            &[
                f("label", Kind::Str),
                f("command", Kind::Str),
                f("args", Kind::StrList),
                fe("protocol", &AGENT_PROTOCOLS, false, false),
                f("model", Kind::Str),
                f("models", Kind::StrList),
                f("efforts", Kind::StrList),
                f("default_effort", Kind::Str),
                f("usage", Kind::Bool),
                fh("account_command", Kind::Command),
                fh("usage_command", Kind::Command),
                fh("usage_timeout_secs", Kind::Int(1, 120)),
                fh("usage_ttl_secs", Kind::Int(5, 3600)),
            ],
        )
    },
    sec("asr", ASR_FIELDS),
    sec(
        "voice",
        &[
            f("on", Kind::Bool),
            f("native_audio", Kind::Bool),
            f("audio_speed", Kind::Num(0.5, 1.5)),
            f("default_language", Kind::Str),
            f("additional_languages", Kind::StrList),
            f("keywords", Kind::StrList),
            f("google_tts_model", Kind::Str),
            f("google_tts_voice", Kind::Str),
            fc("google_tts_instructions", Kind::Str),
            f("end_finished_ms", Kind::Int(300, 10_000)),
            f("end_trailing_ms", Kind::Int(300, 10_000)),
            f("end_native_ms", Kind::Int(300, 10_000)),
            f("near_db", Kind::Num(3.0, 40.0)),
            f("floor_db", Kind::Num(-90.0, -10.0)),
        ],
    ),
    SectionSpec {
        visible: false,
        ..sec(
            "usage",
            &[
                fh("harnesses", Kind::StrList),
                fh("timeout_secs", Kind::Int(1, 120)),
                fh("ttl_secs", Kind::Int(5, 3600)),
            ],
        )
    },
];

pub fn is_secret_key(section: &[&str], key: &str) -> bool {
    let low = key.to_ascii_lowercase();
    (matches!(section.first().copied(), Some("agents" | "plugins" | "notify" | "hooks"))
        && matches!(low.as_str(), "env" | "headers"))
        || (matches!(section.first().copied(), Some("asr" | "voice")) && low.ends_with("_file"))
        || matches!(
            low.as_str(),
            "key"
                | "key_file"
                | "auth"
                | "headers"
                | "vapid"
                | "passphrase"
                | "signing_key"
                | "private"
                | "credentials"
        )
        || ["_key", "_secret", "_token", "_password", "_passwd", "_auth", "_key_file"].iter().any(|s| low.ends_with(s))
        || [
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
        ]
        .iter()
        .any(|n| low.contains(n))
}
pub fn is_live_key(path: &str) -> bool {
    SCHEMA.iter().any(|s| s.name == path.split('.').next().unwrap_or("") && s.live)
}

pub fn sanitize_table(raw: &toml::Table) -> (toml::Table, Vec<String>) {
    let (mut out, mut redacted) = (toml::Table::new(), Vec::new());
    for (k, v) in raw.iter().filter(|(k, _)| SECTIONS.contains(&k.as_str())) {
        if is_secret_key(&[], k) {
            redacted.push(k.clone());
        } else if let toml::Value::Table(sub) = v {
            let clean = sanitize_sub(&mut vec![k.as_str()], sub, &mut redacted);
            if !clean.is_empty() {
                out.insert(k.clone(), toml::Value::Table(clean));
            }
        } else {
            out.insert(k.clone(), v.clone());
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
                    found.push(if path.is_empty() { k.clone() } else { format!("{}.{k}", path.join(".")) });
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

fn overlay(raw: Option<&toml::Table>, mut base: Value) -> Value {
    if let (Some(t), Some(dst)) = (raw, base.as_object_mut()) {
        for (k, v) in t {
            if let Ok(jv) = serde_json::to_value(v)
                && !(jv.as_str() == Some("") && dst.get(k).and_then(Value::as_str).is_some_and(|s| !s.is_empty()))
            {
                dst.insert(k.clone(), jv);
            }
        }
    }
    base
}
fn str_vec(t: Option<&toml::Table>, k: &str) -> Vec<String> {
    t.and_then(|m| m.get(k))
        .and_then(|v| v.as_array())
        .map(|a| a.iter().filter_map(|x| x.as_str().map(String::from)).collect())
        .unwrap_or_default()
}
fn tbl_json(t: Option<&toml::Table>) -> Value {
    t.and_then(|m| serde_json::to_value(m).ok()).unwrap_or_else(|| json!({}))
}

pub fn effective_json(sanitized: &toml::Table) -> Value {
    fn str_opt<'a>(t: Option<&'a toml::Table>, k: &str) -> &'a str {
        t.and_then(|m| m.get(k)).and_then(|v| v.as_str()).unwrap_or("")
    }
    let cfg: Config = toml::Value::Table(sanitized.clone()).try_into().unwrap_or_default();
    let plan = crate::plan::from_config(cfg.models.as_ref());
    let agents: BTreeMap<String, Value> = cfg.agents.as_ref().into_iter().flatten().filter_map(|(k, v)| {
        v.as_table().map(|t| (k.clone(), overlay(Some(t), json!({"label":"","command":"","args":[],"protocol":"acp","model":"","models":[],"efforts":[],"default_effort":"","usage":true}))))
    }).collect();
    let plugin_settings: Map<String, Value> = cfg
        .plugins
        .iter()
        .filter(|(k, _)| k.as_str() != "enabled")
        .filter_map(|(k, v)| serde_json::to_value(v).ok().map(|jv| (k.clone(), jv)))
        .collect();
    let mut asr_json =
        serde_json::to_value(crate::asr::Config::from_toml(cfg.asr.as_ref())).unwrap_or_else(|_| json!({}));
    if let Some(o) = asr_json.as_object_mut() {
        o.insert("roots".into(), json!(str_vec(cfg.asr.as_ref().and_then(|v| v.as_table()), "roots")));
    }
    let ctx = CONTEXTS.iter().find(|c| (c.1 - plan.max_context).abs() < 1.0).map_or("1m", |c| c.0);
    json!({
        "server": {"port": cfg.server.port, "origin": cfg.server.origin.unwrap_or_else(|| format!("http://localhost:{}", cfg.server.port)), "name": cfg.server.name.unwrap_or_default(), "web": cfg.server.web, "adb": cfg.server.adb, "restart_command": cfg.server.restart_command.unwrap_or_default()},
        "theme": overlay(cfg.theme.as_ref(), json!({"preset":"catppuccin","mode":"system","accent":"","primary":"","seed":"","name":"","dark":{},"light":{}})),
        "host": {"about": cfg.host.about}, "sessions": {"terminal": cfg.sessions.terminal.unwrap_or_default()},
        "dispatcher": overlay(Some(&cfg.dispatcher), json!({"model":"","effort":"","name":"","cwd":"~","compact_window":400_000,"arrival_batch_secs":8,"harness":""})),
        "models": {"work": plan.work, "routine": plan.routine, "quick": plan.quick, "context": ctx, "fable": plan.fable},
        "approvals": {"dispatcher": permissions::configured(&cfg.approvals, "dispatcher"), "shikigami": permissions::configured(&cfg.approvals, "shikigami"), "deny_paths": str_vec(Some(&cfg.approvals), "deny_paths")},
        "workers": {"harness": str_opt(cfg.workers.as_ref(), "harness"), "permissions": permissions::worker_permission_label(cfg.workers.as_ref(), &cfg.approvals), "brief_prefix": str_opt(cfg.workers.as_ref(), "brief_prefix")},
        "agents": agents, "usage": tbl_json(cfg.usage.as_ref()), "locks": tbl_json(cfg.locks.as_ref()), "notify": tbl_json(cfg.notify.as_ref()), "hooks": tbl_json(cfg.hooks.as_ref()),
        "plugins": {"enabled": str_vec(Some(&cfg.plugins), "enabled"), "settings": plugin_settings},
        "asr": asr_json, "voice": crate::voice::Config::from_toml(cfg.voice.as_ref()),
    })
}

pub fn parse_command_argv(v: &toml::Value) -> Result<Vec<String>, String> {
    let mut parts = match v {
        toml::Value::String(s) if !s.trim().is_empty() => {
            shlex::split(s.trim()).ok_or("unterminated quote in command")?
        }
        toml::Value::String(_) => return Err("command must not be empty".into()),
        toml::Value::Array(arr) => arr
            .iter()
            .map(|x| x.as_str().map(String::from).ok_or_else(|| "command array must contain only strings".to_string()))
            .collect::<Result<Vec<_>, String>>()?,
        _ => return Err("command must be a string or an array of strings".into()),
    };
    if parts.is_empty() || parts[0].trim().is_empty() {
        return Err("command must not be empty".into());
    }
    parts[0] = crate::paths::expand(&parts[0]);
    Ok(parts)
}

fn validate_fields(
    t: &toml::Table,
    sec: &str,
    fields: &[FieldSpec],
    agents: &BTreeSet<String>,
    errs: &mut Vec<String>,
) {
    for fs in fields {
        let Some(v) = t.get(fs.key) else { continue };
        let k = fs.key;
        let msg: Option<String> = match fs.kind {
            Kind::Str if !v.is_str() => Some("must be a string".into()),
            Kind::NonEmptyStr if v.as_str().map(str::trim).unwrap_or("").is_empty() => {
                Some("must be a non-empty string".into())
            }
            Kind::Bool if !v.is_bool() => Some("must be a boolean".into()),
            Kind::StrList if !v.as_array().is_some_and(|a| a.iter().all(|x| x.is_str())) => {
                Some("must be a list of strings".into())
            }
            Kind::Int(lo, hi) if !matches!(v.as_integer(), Some(n) if (lo..=hi).contains(&n)) => {
                Some(if hi == i64::MAX {
                    format!("must be an integer >= {lo}")
                } else {
                    format!("must be between {lo} and {hi}")
                })
            }
            Kind::Num(lo, hi) if !matches!(v.as_float().or_else(|| v.as_integer().map(|i| i as f64)), Some(n) if (lo..=hi).contains(&n)) => {
                Some(format!("must be between {lo} and {hi}"))
            }
            Kind::Enum { opts, allow_empty, is_list: false } if !matches!(v.as_str(), Some(s) if (allow_empty && s.is_empty()) || opts.contains(&s)) => {
                Some(format!("must be one of {}", opts.join(", ")))
            }
            Kind::Url => match v.as_str() {
                None => Some("must be a string".into()),
                Some(u) if !u.is_empty() && url::Url::parse(u).is_err() => Some(format!("{u:?} is not a valid URL")),
                _ => None,
            },
            Kind::HttpOrigin => v.as_str().filter(|s| !s.is_empty()).and_then(|o| match url::Url::parse(o) {
                Ok(u) if matches!(u.scheme(), "http" | "https") && u.host_str().is_some() => {
                    (!matches!(u.path(), "" | "/") || u.query().is_some() || u.fragment().is_some())
                        .then(|| "must be an http(s) origin without path or query".into())
                }
                _ => Some(format!("{o:?} is not a valid http(s) URL")),
            }),
            Kind::Color if !v.as_str().is_some_and(|s| s.is_empty() || theme::normalize_hex(s).is_some()) => {
                Some("must be a valid #RGB or #RRGGBB hex color".into())
            }
            Kind::Accent
                if !match v.as_str() {
                    Some("") => true,
                    Some(a) if a.trim().starts_with('#') => theme::normalize_hex(a).is_some(),
                    Some(a) => theme::CATPPUCCIN_ACCENTS.contains(&a),
                    None => false,
                } =>
            {
                Some("must be a Catppuccin accent name or #RGB/#RRGGBB hex color".into())
            }
            Kind::Harness => match v.as_str() {
                None => Some("must be a string".into()),
                Some(h) => {
                    let id = crate::harness::canonical_id(h);
                    if !id.is_empty() && id != harness::KIND && !agents.contains(id) {
                        if h.starts_with("acp:") || agents.is_empty() {
                            Some(format!("references unknown agent {id:?} (define [agents.{id}] first)"))
                        } else {
                            let known: Vec<&str> =
                                std::iter::once(harness::KIND).chain(agents.iter().map(String::as_str)).collect();
                            Some(format!("must be one of {} (define [agents.{id}] first)", known.join(", ")))
                        }
                    } else {
                        None
                    }
                }
            },
            Kind::Command => parse_command_argv(v).err().map(|e| format!(": {e}")),
            _ => None,
        };
        if let Some(m) = msg {
            errs.push(if m.starts_with(':') { format!("[{sec}] {k}{m}") } else { format!("[{sec}] {k} {m}") });
        }
    }
}

fn validate_named_tables(
    tbl: Option<&toml::Table>,
    prefix: &str,
    bad_name: fn(&str) -> bool,
    name_err: &str,
    errs: &mut Vec<String>,
    mut check: impl FnMut(&str, &str, &toml::Table, &mut Vec<String>),
) {
    for (name, val) in tbl.into_iter().flatten() {
        let sec = format!("{prefix}.{name}");
        let Some(sub) = val.as_table() else {
            errs.push(format!("[{sec}] must be a table"));
            continue;
        };
        if bad_name(name) {
            errs.push(format!("[{sec}] {name_err}"));
        }
        check(name, &sec, sub, errs);
    }
}

fn validate_asr_sub(t: &toml::Table, agents: &BTreeSet<String>, errs: &mut Vec<String>) {
    validate_fields(t, "asr", ASR_FIELDS, agents, errs);
    if let Some(v) = t.get("sources") {
        let Some(src) = v.as_table() else {
            errs.push("[asr.sources] must be a table".into());
            return;
        };
        for (k, val) in src {
            if !matches!(k.as_str(), "chat" | "names" | "board" | "window" | "draft" | "auto") {
                errs.push(format!("[asr.sources] unknown source {k:?}"));
            } else if !val.is_bool() {
                errs.push(format!("[asr.sources] {k} must be a boolean"));
            }
        }
    }
}

pub fn validate_table(table: &toml::Table) -> Result<Config, Vec<String>> {
    let mut errs = Vec::new();
    let parsed: Config =
        toml::Value::Table(table.clone()).try_into().map_err(|e| vec![format!("invalid config structure: {e}")])?;
    if parsed.server.port == 0 {
        errs.push("[server] port must be between 1 and 65535".into());
    }
    if let Some(name) = parsed.server.name.as_deref() {
        if name.chars().any(char::is_control) {
            errs.push("[server] name must not contain control characters".into());
        } else if name.chars().count() > 60 {
            errs.push("[server] name must be 60 characters or fewer".into());
        }
    }
    let bad_id = |n: &str| n.trim().is_empty() || n.contains(':') || n.chars().any(char::is_whitespace);
    let mut agents = BTreeSet::new();
    let agent_fields = SCHEMA.iter().find(|s| s.name == "agents").unwrap().fields;
    validate_named_tables(
        parsed.agents.as_ref(),
        "agents",
        bad_id,
        "name must not be empty or contain spaces or ':'",
        &mut errs,
        |name, sec, sub, errs| {
            if sub.get("command").and_then(|v| v.as_str()).unwrap_or("").trim().is_empty() {
                errs.push(format!("[{sec}] command is required"));
            } else {
                agents.insert(name.into());
            }
            validate_fields(sub, sec, agent_fields, &agents, errs);
        },
    );
    for spec in SCHEMA.iter().filter(|s| !s.is_map && s.name != "asr") {
        if let Some(t) = table.get(spec.name).and_then(|v| v.as_table()) {
            validate_fields(t, spec.name, spec.fields, &agents, &mut errs);
        }
    }
    if let Some(t) = parsed.theme.as_ref() {
        for side in ["dark", "light"] {
            let Some(v) = t.get(side) else { continue };
            let Some(sub) = v.as_table() else {
                errs.push(format!("[theme.{side}] must be a table"));
                continue;
            };
            for (k, val) in sub {
                let err = match k.as_str() {
                    "label" if !val.is_str() => Some("label must be a string".into()),
                    "tints"
                        if !val
                            .as_array()
                            .is_some_and(|a| a.iter().all(|x| x.as_str().and_then(theme::normalize_hex).is_some())) =>
                    {
                        Some("tints must be a list of #RGB/#RRGGBB colors".into())
                    }
                    "label" | "tints" => None,
                    _ if !theme::is_valid_token(k) => Some(format!("unknown color token {k:?}")),
                    _ if val.as_str().and_then(theme::normalize_hex).is_none() => {
                        Some(format!("{k} must be a valid #RGB or #RRGGBB hex color"))
                    }
                    _ => None,
                };
                if let Some(m) = err {
                    errs.push(format!("[theme.{side}] {m}"));
                }
            }
        }
    }
    if let Some(cv) = parsed.usage.as_ref().and_then(|u| u.get("custom")) {
        match cv.as_table() {
            Some(custom) => validate_named_tables(
                Some(custom),
                "usage.custom",
                bad_id,
                "name must not be empty or contain spaces or ':'",
                &mut errs,
                |_, sec, sub, errs| {
                    match sub.get("usage_command").or_else(|| sub.get("command")) {
                        Some(cmd) => {
                            if let Err(e) = parse_command_argv(cmd) {
                                errs.push(format!("[{sec}] usage_command: {e}"));
                            }
                        }
                        None => errs.push(format!("[{sec}] usage_command is required")),
                    }
                    if sub.get("usage").or_else(|| sub.get("enabled")).is_some_and(|v| !v.is_bool()) {
                        errs.push(format!("[{sec}] usage must be a boolean"));
                    }
                    validate_fields(
                        sub,
                        sec,
                        &[
                            fh("label", Kind::Str),
                            fh("timeout_secs", Kind::Int(1, 120)),
                            fh("ttl_secs", Kind::Int(5, 3600)),
                        ],
                        &agents,
                        errs,
                    );
                },
            ),
            None => errs.push("[usage.custom] must be a table".into()),
        }
    }
    validate_named_tables(
        parsed.locks.as_ref(),
        "locks",
        |n| n.trim().is_empty() || n.chars().any(char::is_control),
        "name must not be empty or contain control characters",
        &mut errs,
        |_, sec, sub, errs| {
            validate_fields(
                sub,
                sec,
                &[fh("check_command", Kind::Command), fh("timeout_secs", Kind::Int(1, 300))],
                &agents,
                errs,
            );
        },
    );
    crate::hooks::validate(parsed.notify.as_ref(), parsed.hooks.as_ref(), &mut errs);
    for item in parsed.approvals.get("deny_paths").and_then(|v| v.as_array()).into_iter().flatten() {
        if !item.as_str().is_some_and(|p| crate::paths::expand(p).starts_with('/')) {
            errs.push(format!("[approvals] deny_paths entry {item} must be an absolute or ~/ path"));
        }
    }
    if let Some(v) = parsed.plugins.get("enabled") {
        match v.as_array() {
            Some(arr) => {
                for item in arr {
                    if !item.as_str().is_some_and(|n| {
                        !n.is_empty() && n.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
                    }) {
                        errs.push(format!(
                            "[plugins] enabled entry {item} must be a valid plugin name (alphanumeric, '-', '_')"
                        ));
                    }
                }
            }
            None => errs.push("[plugins] enabled must be a list of strings".into()),
        }
    }
    if let Some(v) = parsed.asr.as_ref() {
        match v.as_table() {
            Some(t) => validate_asr_sub(t, &agents, &mut errs),
            None => errs.push("[asr] must be a table".into()),
        }
    }
    if let Some(v) = parsed.voice.as_ref() {
        match v.as_table() {
            Some(t) => {
                if let Some(sub) = t.get("asr") {
                    match sub.as_table() {
                        Some(a) => validate_asr_sub(a, &agents, &mut errs),
                        None => errs.push("[voice.asr] must be a table".into()),
                    }
                }
                if t.get("tts").is_some_and(|v| !v.is_table()) {
                    errs.push("[voice.tts] must be a table".into());
                }
                if t.get("google_tts_url").is_some_and(|v| {
                    !v.as_str().is_some_and(|u| u.is_empty() || u.starts_with("https://") || u.starts_with("http://"))
                }) {
                    errs.push("[voice] google_tts_url must be an http:// or https:// URL".into());
                }
            }
            None => errs.push("[voice] must be a table".into()),
        }
    }
    if errs.is_empty() { Ok(parsed) } else { Err(errs) }
}

pub fn field_schema() -> Value {
    let field_json = |fs: &FieldSpec| match fs.kind {
        Kind::Enum { opts, .. } => json!({"key": fs.key, "type": "enum", "options": opts}),
        Kind::Accent => json!({"key": fs.key, "type": "enum", "options": theme::CATPPUCCIN_ACCENTS}),
        Kind::Int(..) => json!({"key": fs.key, "type": "int"}),
        Kind::Num(..) => json!({"key": fs.key, "type": "number"}),
        Kind::Bool => json!({"key": fs.key, "type": "bool"}),
        Kind::StrList => json!({"key": fs.key, "type": "list"}),
        Kind::Map => json!({"key": fs.key, "type": "map"}),
        Kind::Url | Kind::HttpOrigin => json!({"key": fs.key, "type": "url"}),
        Kind::Color => json!({"key": fs.key, "type": "color"}),
        Kind::Harness => json!({"key": fs.key, "type": "harness"}),
        Kind::Str | Kind::NonEmptyStr | Kind::Command => json!({"key": fs.key, "type": "string"}),
    };
    Value::Array(SCHEMA.iter().filter(|s| s.visible).map(|s| {
        let mut o = json!({"section": s.name, "live": s.live, "fields": s.fields.iter().filter(|f| f.visible).map(field_json).collect::<Vec<_>>()});
        if s.is_map { o["kind"] = json!("map"); }
        o
    }).collect())
}

pub fn metadata(path: &Path, exists: bool, redacted: &[String]) -> Value {
    json!({
        "config_path": path.display().to_string(), "exists": exists, "live_sections": LIVE_SECTIONS, "restart_sections": RESTART_SECTIONS, "redacted": redacted,
        "options": { "theme_presets": theme::PRESETS, "theme_modes": theme::MODES, "catppuccin_accents": theme::CATPPUCCIN_ACCENTS, "permission_modes": permissions::MODES, "worker_permissions": permissions::WORKER_PERMISSIONS, "efforts": EFFORTS, "models": MODELS, "contexts": CONTEXT_NAMES, "builtin_plugins": BUILTIN_PLUGINS, "agent_protocols": AGENT_PROTOCOLS, "default_harness": harness::KIND, "asr_modes": ASR_MODES }
    })
}

pub fn load_view(path: &Path) -> Result<Value, String> {
    let exists = path.exists();
    let raw = if exists {
        std::fs::read_to_string(path).map_err(|e| format!("could not read config: {e}"))?
    } else {
        String::new()
    };
    let table: toml::Table = if raw.trim().is_empty() {
        toml::Table::new()
    } else {
        toml::from_str(&raw).map_err(|e| format!("config.toml parse error: {e}"))?
    };
    Ok(view_from_table(path, exists, &table))
}
fn view_from_table(path: &Path, exists: bool, table: &toml::Table) -> Value {
    let (sanitized, redacted) = sanitize_table(table);
    json!({"config": effective_json(&sanitized), "toml": toml::to_string_pretty(&sanitized).unwrap_or_default(), "meta": metadata(path, exists, &redacted), "schema": field_schema()})
}

pub struct SaveResult {
    pub changed: Vec<String>,
    pub restart_required: bool,
    pub theme: theme::Config,
    pub view: Value,
}

pub fn apply_update(path: &Path, payload: &Value) -> Result<SaveResult, Vec<String>> {
    let exists = path.exists();
    let existing = if exists {
        std::fs::read_to_string(path).map_err(|e| vec![format!("could not read config: {e}")])?
    } else {
        String::new()
    };
    let old: toml::Table = if existing.trim().is_empty() {
        toml::Table::new()
    } else {
        toml::from_str(&existing).map_err(|e| vec![format!("existing config.toml does not parse: {e}")])?
    };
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
        if let Some(p) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
            std::fs::create_dir_all(p).map_err(|e| vec![format!("could not create config directory: {e}")])?;
        }
        if exists {
            let mut bak = path.as_os_str().to_owned();
            bak.push(".bak");
            util::write_file(Path::new(&bak), existing.as_bytes())
                .map_err(|e| vec![format!("could not write config backup: {e}")])?;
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
    if let Some(k) = sub.keys().find(|k| !SECTIONS.contains(&k.as_str())) {
        return Err(vec![format!("unknown top-level section [{k}]")]);
    }
    let mut merged: toml::Table =
        old.iter().filter(|(k, _)| !SECTIONS.contains(&k.as_str())).map(|(k, v)| (k.clone(), v.clone())).collect();
    for sec in SECTIONS {
        if sub.get(sec).is_some_and(|v| !v.is_table()) {
            return Err(vec![format!("[{sec}] must be a table")]);
        }
        let combined = merge_toml_preserving(
            &mut vec![sec],
            old.get(sec).and_then(|v| v.as_table()),
            sub.get(sec).and_then(|v| v.as_table()),
        );
        if !combined.is_empty() {
            merged.insert(sec.into(), toml::Value::Table(combined));
        }
    }
    Ok(merged)
}

fn merge_toml_preserving<'a>(
    path: &mut Vec<&'a str>,
    old: Option<&'a toml::Table>,
    new: Option<&'a toml::Table>,
) -> toml::Table {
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
        } else if let toml::Value::Table(child) = v
            && !out.contains_key(k)
        {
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
    v.as_str() == Some("")
        && SCHEMA.iter().find(|s| s.name == sec).is_some_and(|s| s.fields.iter().any(|f| f.key == key && f.clearable))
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
                let next = merge_json_tbl(
                    &mut vec!["agents", name.as_str()],
                    old_sub,
                    sub_obj,
                    &|k, v| {
                        (k == "model" && v.as_str() == Some(""))
                            || (matches!(k, "args" | "models" | "efforts") && v.as_array().is_some_and(Vec::is_empty))
                            || (k == "protocol"
                                && v.as_str() == Some("acp")
                                && old_sub.and_then(|o| o.get("protocol")).is_none())
                    },
                    &mut errs,
                );
                next_agents.insert(name.clone(), toml::Value::Table(next));
            }
            set_or_remove(&mut merged, "agents", next_agents);
            continue;
        }
        let sec_tbl = ensure_table(&mut merged, sec);
        for (k, v) in obj {
            if is_secret_key(&[sec.as_str()], k) {
                errs.push(format!("secret field {sec}.{k} cannot be modified through the config API"));
            } else if cur_sec.and_then(|c| c.get(k)) == Some(v) {
                continue;
            } else {
                match (sec.as_str(), k.as_str()) {
                    ("plugins", "settings") => {
                        let cur_s = cur_sec.and_then(|c| c.get("settings")).and_then(|x| x.as_object());
                        for (name, pv) in v.as_object().into_iter().flatten() {
                            if is_secret_key(&["plugins"], name) {
                                errs.push(format!("secret field plugins.{name} cannot be modified"));
                            } else if cur_s.and_then(|c| c.get(name)) == Some(pv) {
                                continue;
                            } else if let Some(sub_obj) = pv.as_object() {
                                let old_sub = sec_tbl.get(name).and_then(|x| x.as_table()).cloned();
                                let next = merge_json_tbl(
                                    &mut vec!["plugins", name.as_str()],
                                    old_sub.as_ref(),
                                    sub_obj,
                                    &|_, _| false,
                                    &mut errs,
                                );
                                set_or_remove(sec_tbl, name, next);
                            } else {
                                errs.push(format!("[plugins.{name}] must be an object"));
                            }
                        }
                    }
                    ("theme", "dark" | "light") => match v.as_object() {
                        Some(side) => {
                            let next = merge_json_tbl(
                                &mut vec!["theme", k.as_str()],
                                None,
                                side,
                                &|_, v| v.as_str() == Some(""),
                                &mut errs,
                            );
                            set_or_remove(sec_tbl, k, next);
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
                            if src_tbl.is_empty() {
                                sec_tbl.remove("sources");
                            }
                        }
                        None => errs.push("[asr.sources] must be an object".into()),
                    },
                    _ if is_clearable(sec, k, v) => {
                        sec_tbl.remove(k);
                    }
                    _ => insert_json(sec_tbl, &[sec.as_str()], k, v, &mut errs),
                }
            }
        }
        if sec_tbl.is_empty() {
            merged.remove(sec);
        }
    }
    if errs.is_empty() { Ok(merged) } else { Err(errs) }
}

fn set_or_remove(tbl: &mut toml::Table, k: &str, val: toml::Table) {
    if val.is_empty() {
        tbl.remove(k);
    } else {
        tbl.insert(k.into(), toml::Value::Table(val));
    }
}

fn merge_json_tbl<'a>(
    path: &mut Vec<&'a str>,
    old: Option<&'a toml::Table>,
    new: &'a Map<String, Value>,
    skip: &dyn Fn(&str, &Value) -> bool,
    errs: &mut Vec<String>,
) -> toml::Table {
    let mut next = toml::Table::new();
    for (k, v) in new {
        if is_secret_key(path, k) {
            errs.push(format!("secret field {}.{k} cannot be modified", path.join(".")));
        } else if skip(k, v) {
            continue;
        } else if let Value::Object(child) = v {
            path.push(k.as_str());
            let m = merge_json_tbl(path, old.and_then(|o| o.get(k)).and_then(|x| x.as_table()), child, skip, errs);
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
    static EMPTY: std::sync::LazyLock<toml::Table> = std::sync::LazyLock::new(toml::Table::new);
    for k in old.keys().chain(new.keys()).map(String::as_str).collect::<BTreeSet<_>>() {
        match (old.get(k), new.get(k)) {
            (Some(toml::Value::Table(a)), Some(toml::Value::Table(b))) => {
                prefix.push(k);
                diff_rec(prefix, a, b, out);
                prefix.pop();
            }
            (None, Some(toml::Value::Table(t))) | (Some(toml::Value::Table(t)), None) if !t.is_empty() => {
                prefix.push(k);
                diff_rec(prefix, t, &EMPTY, out);
                prefix.pop();
            }
            (a, b) if a != b => {
                out.push(if prefix.is_empty() { k.into() } else { format!("{}.{k}", prefix.join(".")) })
            }
            _ => {}
        }
    }
}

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
        for s in [
            "# Top comment stays",
            "port = 8417 # keep port",
            "name = \"kuro\"",
            "openrouter-key",
            "TOKEN = \"super-secret\"",
        ] {
            assert!(after.contains(s), "missing {s} in:\n{after}");
        }
        #[cfg(unix)]
        assert_eq!(std::fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o600);
        let bak = path.with_extension("toml.bak");
        assert_eq!(std::fs::read_to_string(&bak).unwrap(), initial);
        #[cfg(unix)]
        assert_eq!(std::fs::metadata(&bak).unwrap().permissions().mode() & 0o777, 0o600);

        let theme_res = apply_update(&path, &json!({ "config": { "theme": { "preset": "nord" } } })).unwrap();
        assert_eq!(
            (theme_res.changed, theme_res.restart_required, theme_res.theme.preset.as_deref()),
            (vec!["theme.preset".into()], false, Some("nord"))
        );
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

        let mk =
            |peers: Value| json!({ "config": { "plugins": { "enabled": ["peers"], "settings": { "peers": peers } } } });
        assert!(apply_update(&path, &mk(json!({"self_name": "alice", "bob": {"url": "https://bob.example.com", "secret_file": "/etc/passwd", "max_hops": 2}}))).is_err());
        assert!(apply_update(&path, &mk(json!({"self_name": "alice", "carol": {"url": "https://carol.example.com", "secret_file": "/etc/shadow"}}))).is_err());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), initial);

        let saved = apply_update(&path, &mk(json!({"self_name": "alice", "bob": {"url": "https://bob.example.com", "max_hops": 5, "description": "Bob"}}))).unwrap();
        assert_eq!(saved.changed, vec!["plugins.peers.bob.max_hops"]);
        let after = std::fs::read_to_string(&path).unwrap();
        assert!(
            after.contains("max_hops = 5")
                && after.contains("secret_file = \"~/.local/share/seimei/secrets/peer-bob\" # keep secret")
        );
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
        for needle in [
            "usage must be a boolean",
            "usage_command",
            "usage_timeout_secs",
            "[usage] harnesses",
            "[usage] ttl_secs",
            "[usage.custom.broken]",
            "[locks.deploy] check_command",
            "[locks.deploy] timeout_secs",
        ] {
            assert!(errs.iter().any(|e| e.contains(needle)), "missing {needle} in {errs:?}");
        }
    }
}
