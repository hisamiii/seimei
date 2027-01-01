//! Interactive Server Configuration modal sheet (Form + Raw TOML parity with web/config.js).

use std::cell::RefCell;
use std::collections::HashMap;

use gpui::prelude::*;
use gpui::{Context, Div, ElementId, Entity, Focusable, FontWeight, SharedString, div, px};
use seimei_client::models::canonical_harness_id;
use serde_json::{Map, Value, json};

use crate::app::SeimeiApp;
use crate::assets::{Icon, icon};
use crate::components::harness_picker::{PickerValues, effective_entries, effort_chip_label, render_harness_picker};
use crate::components::input::TextInput;
use crate::components::widgets::{
    StyledExt, connected_segmented_button, filled_pill, m3_switch, modal_sheet, text_btn, tonal_pill,
};
use crate::motion::{effects_fast, is_reduced_motion, spatial_fast};
use crate::shapes::animated_chevron;
use crate::theme::{M3Shape, M3Type, SeimeiTheme, mono_font, state_layer_hover, state_layer_press};

const BUILTIN_PLUGINS: [&str; 6] = ["desktop", "browser", "music", "queue", "watch", "peers"];
static THEME_PRESET_OPTS: [(&str, &str); 7] = [
    ("catppuccin", "Catppuccin"),
    ("rose-pine", "Rose Pine"),
    ("gruvbox", "Gruvbox"),
    ("nord", "Nord"),
    ("material-you", "Material You"),
    ("oled", "OLED"),
    ("", "Default"),
];
static THEME_MODE_OPTS: [(&str, &str); 3] = [("system", "System"), ("light", "Light"), ("dark", "Dark")];
static EFFORT_OPTS: [(&str, &str); 6] =
    [("", "Default"), ("low", "Low"), ("medium", "Medium"), ("high", "High"), ("xhigh", "Extra high"), ("max", "Max")];
static MODEL_OPTS: [(&str, &str); 4] = [("opus", "opus"), ("sonnet", "sonnet"), ("haiku", "haiku"), ("fable", "fable")];
static CONTEXT_OPTS: [(&str, &str); 4] = [("200k", "200k"), ("256k", "256k"), ("400k", "400k"), ("1m", "1m")];
static PERM_OPTS: [(&str, &str); 6] = [
    ("default", "Ask first"),
    ("acceptEdits", "Allow edits"),
    ("plan", "Plan first"),
    ("auto", "Auto"),
    ("dontAsk", "Allowed only"),
    ("bypassPermissions", "Bypass"),
];
static WORKER_PERM_OPTS: [(&str, &str); 3] = [("auto", "Auto"), ("bypass", "Bypass"), ("ask", "Ask first")];
static PROTOCOL_OPTS: [(&str, &str); 2] = [("acp", "acp"), ("codex", "codex")];
static ASR_MODES: [(&str, &str); 2] = [("transcribe", "transcribe"), ("voice_note", "voice_note")];
static ASR_SOURCE_FIELDS: [(&str, &str, &str); 6] = [
    ("cfg-asr-src-chat", "Context: chat", "chat"),
    ("cfg-asr-src-names", "Context: names", "names"),
    ("cfg-asr-src-board", "Context: board", "board"),
    ("cfg-asr-src-win", "Context: window", "window"),
    ("cfg-asr-src-draft", "Context: draft", "draft"),
    ("cfg-asr-src-auto", "Context: auto", "auto"),
];

#[derive(Clone, Copy)]
enum Kind {
    Str,
    Int,
    Num,
    Bool,
    List,
    Args,
    Enum(&'static [(&'static str, &'static str)]),
}

#[derive(Clone, Copy)]
struct Field {
    key: &'static str,
    label: &'static str,
    kind: Kind,
    default: &'static str,
    placeholder: &'static str,
}

const fn txt(key: &'static str, label: &'static str, placeholder: &'static str) -> Field {
    Field { key, label, kind: Kind::Str, default: "", placeholder }
}
const fn txt_def(key: &'static str, label: &'static str, default: &'static str, placeholder: &'static str) -> Field {
    Field { key, label, kind: Kind::Str, default, placeholder }
}
const fn intf(key: &'static str, label: &'static str, default: &'static str) -> Field {
    Field { key, label, kind: Kind::Int, default, placeholder: default }
}
const fn numf(key: &'static str, label: &'static str, default: &'static str) -> Field {
    Field { key, label, kind: Kind::Num, default, placeholder: default }
}
const fn boolf(key: &'static str, label: &'static str, default: &'static str) -> Field {
    Field { key, label, kind: Kind::Bool, default, placeholder: "" }
}
const fn listf(key: &'static str, label: &'static str, placeholder: &'static str) -> Field {
    Field { key, label, kind: Kind::List, default: "", placeholder }
}
const fn argsf(key: &'static str, label: &'static str, placeholder: &'static str) -> Field {
    Field { key, label, kind: Kind::Args, default: "", placeholder }
}
const fn enumf(
    key: &'static str,
    label: &'static str,
    opts: &'static [(&'static str, &'static str)],
    default: &'static str,
) -> Field {
    Field { key, label, kind: Kind::Enum(opts), default, placeholder: "" }
}

static AGENT_FIELDS: &[Field] = &[
    txt("label", "Label", "Codex"),
    txt("command", "Command", "dsh"),
    argsf("args", "Arguments (space-separated)", "--profile acp"),
    enumf("protocol", "Protocol", &PROTOCOL_OPTS, ""),
    txt("model", "Default model", ""),
    listf("models", "Models (comma-separated)", ""),
    listf("efforts", "Efforts (comma-separated)", ""),
    txt("default_effort", "Default effort", ""),
    boolf("usage", "Include in Usage tab", "true"),
    intf("usage_timeout_secs", "Usage timeout (s)", "20"),
    intf("usage_ttl_secs", "Usage cache TTL (s)", "120"),
];

static ASR_FIELDS: &[Field] = &[
    enumf("mode", "Mic mode", &ASR_MODES, "transcribe"),
    txt_def("url", "OpenRouter URL", "https://openrouter.ai/api/v1", "https://..."),
    txt_def("model", "Transcription model", "microsoft/mai-transcribe-2", ""),
    txt_def("fallback", "Fallback model", "mistralai/voxtral-mini-transcribe-3-0", ""),
    txt_def("google_model", "Google live model", "gemini-transcribe-live-1", ""),
    txt_def("google_url", "Google live URL", "https://generativelanguage.googleapis.com", "https://..."),
    txt_def("language", "Language", "en", "en"),
    intf("vocab_max", "Vocabulary limit (0-1000)", "100"),
    boolf("zdr", "Zero-data-retention providers only", "false"),
    listf("deny", "Denied words (comma-separated)", ""),
    listf("roots", "Extra context roots (comma-separated)", ""),
];

static VOICE_FIELDS: &[Field] = &[
    boolf("on", "Enable voice mode", "false"),
    boolf("native_audio", "Native audio (zero ASR)", "false"),
    numf("audio_speed", "Audio speed (0.5-1.5)", "1.0"),
    txt_def("default_language", "Default language", "en", "en"),
    listf("additional_languages", "Additional languages (comma-separated)", ""),
    listf("keywords", "Keywords (comma-separated)", ""),
    txt_def("google_tts_model", "TTS model", "gemini-3.8-flash-lite-tts", ""),
    txt_def("google_tts_voice", "TTS voice", "Zephyr", ""),
    txt("google_tts_instructions", "TTS instructions", ""),
    intf("end_finished_ms", "Silence that ends a finished turn (ms)", "1200"),
    intf("end_trailing_ms", "Silence that ends a trailing turn (ms)", "2500"),
    intf("end_native_ms", "Silence that ends a native-audio turn (ms)", "1400"),
    numf("near_db", "Near speech threshold (dB)", "15"),
    numf("floor_db", "Floor threshold (dBFS)", "-60"),
];

static SECTIONS: &[(&str, &str, &[Field])] = &[
    (
        "server",
        "Server & branding",
        &[
            txt("name", "Brand name", "seimei"),
            intf("port", "Port", "8417"),
            txt("origin", "Origin", "https://..."),
            intf("adb", "Watch ADB port (0 to disable)", "5590"),
            txt("restart_command", "Restart command", ""),
            boolf("web", "Serve web & phone API", "true"),
        ],
    ),
    (
        "theme",
        "Theme (applies live)",
        &[
            enumf("preset", "Preset", &THEME_PRESET_OPTS, "catppuccin"),
            enumf("mode", "Default mode", &THEME_MODE_OPTS, "system"),
            txt("accent", "Accent (name or #RRGGBB)", "mauve"),
            txt("primary", "Primary hex (#RRGGBB)", "#cba6f7"),
            txt("seed", "Material You seed (#RRGGBB)", "#6750a4"),
            txt("name", "Custom theme name", "Custom"),
        ],
    ),
    ("host", "Host", &[txt_def("about", "Host description", "computer", "computer")]),
    ("sessions", "Sessions", &[txt("terminal", "Session terminal command", "auto")]),
    (
        "dispatcher",
        "Dispatcher, models & permissions",
        &[
            txt("harness", "Dispatcher harness", "default or agent name"),
            txt("model", "Dispatcher model", "uses work model"),
            enumf("effort", "Reasoning effort", &EFFORT_OPTS, ""),
            txt("name", "Dispatcher name", ""),
            txt_def("cwd", "Working directory", "~", "~"),
            intf("compact_window", "Compact window (tokens)", "400000"),
            intf("arrival_batch_secs", "Arrival batch (seconds)", "8"),
        ],
    ),
    (
        "models",
        "Models",
        &[
            enumf("work", "Work model", &MODEL_OPTS, "opus"),
            enumf("routine", "Routine model", &MODEL_OPTS, "sonnet"),
            enumf("quick", "Quick model", &MODEL_OPTS, "haiku"),
            enumf("context", "Max context", &CONTEXT_OPTS, "1m"),
            txt_def("fable", "Fable model", "claude-fable-5-2", ""),
        ],
    ),
    (
        "approvals",
        "Approvals",
        &[
            enumf("dispatcher", "Dispatcher approvals", &PERM_OPTS, "default"),
            enumf("shikigami", "Shikigami ceiling", &PERM_OPTS, "default"),
            listf("deny_paths", "Denied paths (comma-separated)", ""),
        ],
    ),
    (
        "workers",
        "Workers",
        &[
            txt("harness", "Default worker harness", "default or agent name"),
            enumf("permissions", "Worker permissions", &WORKER_PERM_OPTS, "auto"),
            txt("brief_prefix", "Brief prefix", ""),
        ],
    ),
    ("plugins", "Plugins", &[]),
    ("agents", "Agents", &[]),
    ("asr", "Dictation", ASR_FIELDS),
    ("voice", "Voice calls", VOICE_FIELDS),
];

thread_local! {
    static CONFIG_FIELD_INPUTS: RefCell<HashMap<String, Entity<TextInput>>> = RefCell::new(HashMap::new());
    static CONFIG_CONFIRM_ACTION: RefCell<Option<PendingDiscardAction>> = const { RefCell::new(None) };
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PendingDiscardAction {
    Reload,
    Close,
}

/// Returns true when the focused handle belongs to a cached server config form field.
pub(crate) fn config_field_input_focused(focused: &gpui::FocusHandle, cx: &gpui::App) -> bool {
    CONFIG_FIELD_INPUTS.with(|m| m.borrow().values().any(|inp| &inp.read(cx).focus_handle(cx) == focused))
}

pub(crate) fn clear_form_input_cache() {
    CONFIG_FIELD_INPUTS.with(|m| m.borrow_mut().clear());
    CONFIG_CONFIRM_ACTION.with(|c| *c.borrow_mut() = None);
}

fn mark_config_dirty(app: &mut SeimeiApp, cx: &mut Context<SeimeiApp>) {
    app.state.config_dirty = true;
    app.state.config_status_msg = None;
    cx.notify();
}

fn join_shell_args(args: &[String]) -> String {
    let needs_quote = |a: &str| {
        a.is_empty()
            || a.chars().any(|c| {
                c.is_whitespace()
                    || matches!(c, '"' | '\'' | '\\' | '$' | '`' | '!' | '#' | '&' | ';' | '|' | '<' | '>' | '(' | ')')
            })
    };
    args.iter()
        .map(|a| if needs_quote(a) { format!("'{}'", a.replace('\\', "\\\\").replace('\'', "\\'")) } else { a.clone() })
        .collect::<Vec<_>>()
        .join(" ")
}

/// Splits a shell-style quoted string into args, handling single/double quotes and
/// backslash escapes. Inverse of `join_shell_args`.
fn split_shell_args(s: &str) -> Vec<String> {
    let mut args = Vec::new();
    let mut cur = String::new();
    let mut chars = s.chars().peekable();
    let mut in_single = false;
    let mut in_double = false;
    let mut has_content = false;
    while let Some(c) = chars.next() {
        if in_single || in_double {
            has_content = true;
            if c == '\\' {
                let escaped = chars.peek().is_some_and(|&next| {
                    (in_single && matches!(next, '\\' | '\'')) || (!in_single && matches!(next, '"' | '\\' | '$' | '`'))
                });
                if escaped {
                    let next = chars.next().unwrap();
                    cur.push(next);
                    continue;
                }
                cur.push(c);
            } else if (in_single && c == '\'') || (in_double && c == '"') {
                in_single = false;
                in_double = false;
            } else {
                cur.push(c);
            }
        } else if c == '\'' {
            in_single = true;
            has_content = true;
        } else if c == '"' {
            in_double = true;
            has_content = true;
        } else if c == '\\' {
            has_content = true;
            if let Some(&next) = chars.peek() {
                cur.push(next);
                chars.next();
            }
        } else if c.is_whitespace() {
            if has_content || !cur.is_empty() {
                args.push(std::mem::take(&mut cur));
                has_content = false;
            }
        } else {
            has_content = true;
            cur.push(c);
        }
    }
    if has_content || !cur.is_empty() {
        args.push(cur);
    }
    args
}

fn draft_str(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Number(n) => n.to_string(),
        Value::Bool(b) => b.to_string(),
        Value::Array(a) => a.iter().filter_map(Value::as_str).collect::<Vec<_>>().join(", "),
        _ => String::new(),
    }
}

fn csv_list(raw: &str) -> Vec<String> {
    raw.split(',').map(str::trim).filter(|s| !s.is_empty()).map(String::from).collect()
}

fn parse_int_field(raw: &str, label: &str) -> Result<i64, String> {
    raw.trim().parse::<i64>().map_err(|_| format!("{label} must be an integer"))
}

fn parse_float_field(raw: &str, label: &str) -> Result<f64, String> {
    let n = raw.trim().parse::<f64>().map_err(|_| format!("{label} must be a number"))?;
    if !n.is_finite() {
        return Err(format!("{label} must be a number"));
    }
    Ok(n)
}

fn field_form_value(f: &Field, raw: Option<&Value>) -> Value {
    match f.kind {
        Kind::Bool => json!(raw.and_then(Value::as_bool).unwrap_or(f.default == "true")),
        Kind::List => json!(
            raw.and_then(Value::as_array)
                .map(|a| a.iter().filter_map(Value::as_str).collect::<Vec<_>>().join(", "))
                .unwrap_or_default()
        ),
        Kind::Args => json!(
            raw.and_then(Value::as_array)
                .map(|a| join_shell_args(&a.iter().filter_map(Value::as_str).map(String::from).collect::<Vec<_>>()))
                .unwrap_or_default()
        ),
        Kind::Int | Kind::Num => json!(
            raw.map(|v| match v {
                Value::Number(n) => n.to_string(),
                Value::String(s) if !s.trim().is_empty() => s.clone(),
                _ => f.default.to_string(),
            })
            .unwrap_or_else(|| f.default.to_string())
        ),
        Kind::Str | Kind::Enum(_) => json!(
            raw.and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .map(String::from)
                .unwrap_or_else(|| f.default.to_string())
        ),
    }
}

fn keep_agent_extras(src: &Map<String, Value>, dst: &mut Map<String, Value>) {
    for (k, v) in src {
        if k != "name" && !k.starts_with("__") && !AGENT_FIELDS.iter().any(|f| f.key == k) {
            dst.insert(k.clone(), v.clone());
        }
    }
}

/// Renders a command config value (string or argv array) as an editable text line.
fn command_display(raw: Option<&Value>) -> String {
    match raw {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Array(a)) => {
            join_shell_args(&a.iter().filter_map(Value::as_str).map(String::from).collect::<Vec<_>>())
        }
        _ => String::new(),
    }
}

/// Converts the server's `GET /api/config` effective JSON into the editable form draft.
pub(crate) fn make_form_draft(cfg: &Value) -> Value {
    let mut d = cfg.clone();
    if !d.is_object() {
        d = json!({});
    }
    for (sec_id, _, fields) in SECTIONS {
        if *sec_id == "agents" || *sec_id == "plugins" {
            continue;
        }
        let mut obj = d.get(*sec_id).and_then(Value::as_object).cloned().unwrap_or_default();
        for f in *fields {
            obj.insert(f.key.to_string(), field_form_value(f, cfg[*sec_id].get(f.key)));
        }
        if (*sec_id == "dispatcher" || *sec_id == "workers")
            && let Some(h) = obj.get("harness").and_then(Value::as_str)
        {
            obj.insert("harness".into(), json!(canonical_harness_id(h)));
        }
        d[*sec_id] = Value::Object(obj);
    }
    let mut agents = Vec::new();
    if let Some(obj) = cfg["agents"].as_object() {
        let mut names: Vec<&String> = obj.keys().collect();
        names.sort();
        for name in names {
            let src = &obj[name];
            let mut a = Map::new();
            a.insert("name".into(), json!(name));
            for f in AGENT_FIELDS {
                a.insert(f.key.to_string(), field_form_value(f, src.get(f.key)));
            }
            if let Some(src) = src.as_object() {
                keep_agent_extras(src, &mut a);
            }
            for key in ["account_command", "usage_command"] {
                a.insert(format!("__{key}"), json!(command_display(src.get(key))));
            }
            agents.push(Value::Object(a));
        }
    }
    d["agents"] = Value::Array(agents);
    if !d["plugins"].is_object() {
        d["plugins"] = json!({});
    }
    if !d["plugins"]["enabled"].is_array() {
        d["plugins"]["enabled"] = json!(cfg["plugins"]["enabled"].as_array().cloned().unwrap_or_default());
    }
    d
}

fn parse_field(f: &Field, raw: &Value, section: &str) -> Result<Value, String> {
    let label = format!("[{section}] {}", f.key);
    Ok(match f.kind {
        Kind::Bool => json!(raw.as_bool().unwrap_or_else(|| raw.as_str() == Some("true"))),
        Kind::Int => json!(parse_int_field(&draft_str(raw), &label)?),
        Kind::Num => json!(parse_float_field(&draft_str(raw), &label)?),
        Kind::List => json!(csv_list(&draft_str(raw))),
        Kind::Args => json!(split_shell_args(&draft_str(raw))),
        Kind::Str | Kind::Enum(_) => Value::String(draft_str(raw).trim().to_string()),
    })
}

/// Validates and converts the form draft into the `PUT /api/config` JSON payload.
pub(crate) fn draft_to_payload(d: &Value) -> Result<Value, String> {
    let mut cfg = d.clone();
    if !cfg.is_object() {
        cfg = json!({});
    }
    for (sec_id, _, fields) in SECTIONS {
        if *sec_id == "agents" || *sec_id == "plugins" {
            continue;
        }
        if !cfg[*sec_id].is_object() {
            cfg[*sec_id] = json!({});
        }
        for f in *fields {
            let val = parse_field(f, &d[*sec_id][f.key], sec_id)?;
            if let Some(obj) = cfg[*sec_id].as_object_mut() {
                obj.insert(f.key.to_string(), val);
            }
        }
    }
    let mut agents = Map::new();
    if let Some(arr) = d["agents"].as_array() {
        for a in arr {
            let name = draft_str(&a["name"]);
            let name = name.trim();
            if name.is_empty() {
                return Err("Agent name is required".into());
            }
            let mut obj = Map::new();
            for f in AGENT_FIELDS {
                let val = parse_field(f, &a[f.key], &format!("agents.{name}"))?;
                let empty_str = val.as_str().is_some_and(|s| s.is_empty());
                let empty_arr = val.as_array().is_some_and(|v| v.is_empty());
                if empty_str || empty_arr {
                    continue;
                }
                obj.insert(f.key.to_string(), val);
            }
            if let Some(src) = a.as_object() {
                keep_agent_extras(src, &mut obj);
            }
            for key in ["account_command", "usage_command"] {
                let display = draft_str(a.get(format!("__{key}").as_str()).unwrap_or(&Value::Null)).trim().to_string();
                let original = command_display(a.get(key)).trim().to_string();
                if display == original {
                    continue;
                }
                if display.is_empty() {
                    obj.remove(key);
                } else {
                    obj.insert(key.to_string(), json!(display));
                }
            }
            agents.insert(name.to_string(), Value::Object(obj));
        }
    }
    cfg["agents"] = Value::Object(agents);
    if !cfg["plugins"].is_object() {
        cfg["plugins"] = json!({});
    }
    let enabled = d["plugins"]["enabled"].as_array().cloned().unwrap_or_default();
    if let Some(obj) = cfg["plugins"].as_object_mut() {
        obj.insert("enabled".into(), Value::Array(enabled));
    }
    Ok(json!({ "config": cfg }))
}

/// Drops nulls, empty strings and empty containers for TOML; empty strings inside arrays are kept.
fn filter_for_toml(v: &Value) -> Option<Value> {
    filter_for_toml_inner(v, false)
}

fn filter_for_toml_inner(v: &Value, in_array: bool) -> Option<Value> {
    match v {
        Value::Null => None,
        Value::String(s) if s.is_empty() && !in_array => None,
        Value::Array(arr) => {
            let items: Vec<Value> = arr.iter().filter_map(|item| filter_for_toml_inner(item, true)).collect();
            if items.is_empty() { None } else { Some(Value::Array(items)) }
        }
        Value::Object(map) => {
            let mut out = Map::new();
            for (k, val) in map {
                if let Some(fv) = filter_for_toml_inner(val, false) {
                    out.insert(k.clone(), fv);
                }
            }
            if out.is_empty() { None } else { Some(Value::Object(out)) }
        }
        other => Some(other.clone()),
    }
}

/// Rewrites TOML datetime wrapper objects back into plain strings.
fn fix_datetimes(v: &Value) -> Value {
    match v {
        Value::Object(map) => {
            if map.len() == 1
                && let Some(Value::String(s)) = map.get("$__toml_private_datetime")
            {
                return Value::String(s.clone());
            }
            Value::Object(map.iter().map(|(k, val)| (k.clone(), fix_datetimes(val))).collect())
        }
        Value::Array(arr) => Value::Array(arr.iter().map(fix_datetimes).collect()),
        other => other.clone(),
    }
}

/// Converts the validated form draft to Raw TOML through `toml_edit`, dropping empty values.
pub(crate) fn draft_to_toml(d: &Value) -> Result<String, String> {
    let payload = draft_to_payload(d)?;
    let filtered = filter_for_toml(&payload["config"]).unwrap_or(Value::Object(Map::new()));
    toml_edit::ser::to_string_pretty(&filtered).map_err(|e| e.to_string())
}

/// Parses Raw TOML back into a form draft, merged over the fallback config.
pub(crate) fn toml_to_draft(text: &str, fallback_cfg: &Value) -> Value {
    let mut cfg = if fallback_cfg.is_object() { fallback_cfg.clone() } else { json!({}) };

    let Ok(parsed) = toml_edit::de::from_str::<Value>(text) else {
        return make_form_draft(&cfg);
    };

    // Merge parsed values over the fallback config (parsed wins for keys it defines).
    merge_json(&mut cfg, &fix_datetimes(&parsed));

    make_form_draft(&cfg)
}

/// Recursively merges `src` into `dst` (src wins on conflicts).
fn merge_json(dst: &mut Value, src: &Value) {
    match (dst, src) {
        (Value::Object(d), Value::Object(s)) => {
            for (k, v) in s {
                match d.get_mut(k) {
                    Some(existing) => merge_json(existing, v),
                    None => {
                        d.insert(k.clone(), v.clone());
                    }
                }
            }
        }
        (d, s) => *d = s.clone(),
    }
}

fn set_draft_path(draft: &mut Value, path: &[&str], value: Value) {
    if path.is_empty() {
        return;
    }
    let mut cur = draft;
    for seg in &path[..path.len() - 1] {
        if !cur.is_object() {
            *cur = json!({});
        }
        cur = cur.as_object_mut().unwrap().entry((*seg).to_string()).or_insert_with(|| json!({}));
    }
    if !cur.is_object() {
        *cur = json!({});
    }
    cur.as_object_mut().unwrap().insert(path[path.len() - 1].to_string(), value);
}

fn get_or_create_input(
    app: &SeimeiApp,
    key: &str,
    placeholder: &str,
    initial: &str,
    on_edit: impl Fn(&mut SeimeiApp, String) + 'static,
    cx: &mut Context<SeimeiApp>,
) -> Entity<TextInput> {
    if let Some(inp) = CONFIG_FIELD_INPUTS.with(|m| m.borrow().get(key).cloned()) {
        return inp;
    }
    let weak = cx.entity().downgrade();
    let placeholder_s = placeholder.to_string();
    let initial_s = initial.to_string();
    let (tc, pc, pr) = (app.theme.text, app.theme.text_3, app.theme.primary);
    let inp = cx.new(|cx| {
        let mut i = TextInput::new(placeholder_s, cx).font_size(13.5, 20.0).on_change(move |v, _, cx| {
            let next = v.to_string();
            let _ = weak.update(cx, |app, cx| {
                on_edit(app, next);
                mark_config_dirty(app, cx);
            });
        });
        i.set_colors(tc, pc, pr);
        i.set_value(initial_s, cx);
        i
    });
    CONFIG_FIELD_INPUTS.with(|m| {
        m.borrow_mut().insert(key.to_string(), inp.clone());
    });
    inp
}

fn render_text_field(
    app: &SeimeiApp,
    key: &str,
    label: &str,
    placeholder: &str,
    initial: &str,
    on_edit: impl Fn(&mut SeimeiApp, String) + 'static,
    cx: &mut Context<SeimeiApp>,
) -> Div {
    let t = &app.theme;
    let inp = get_or_create_input(app, key, placeholder, initial, on_edit, cx);
    div()
        .w_full()
        .flex()
        .flex_col()
        .gap(px(4.0))
        .child(div().text_size(px(12.0)).font_weight(FontWeight::MEDIUM).text_color(t.text_3).child(label.to_string()))
        .child(
            div()
                .w_full()
                .min_h(px(40.0))
                .px(px(12.0))
                .rounded(px(M3Shape::MD))
                .bg(t.surface_lowest)
                .border_1()
                .border_color(t.outline_variant)
                .flex()
                .items_center()
                .child(inp),
        )
}

fn config_chip(
    id: String,
    label: &str,
    bg: gpui::Hsla,
    fg: gpui::Hsla,
    selected: bool,
    full: bool,
) -> gpui::Stateful<Div> {
    let base = div()
        .id(ElementId::Name(SharedString::from(id)))
        .px(px(12.0))
        .py(px(6.0))
        .bg(bg)
        .text_size(px(12.5))
        .font_weight(if selected { FontWeight::SEMIBOLD } else { FontWeight::MEDIUM })
        .text_color(fg)
        .cursor_pointer();
    let base = if full { base.rounded_full() } else { base.rounded(px(16.0)) };
    base.child(label.to_string())
}

fn render_choice_field(
    app: &SeimeiApp,
    id_prefix: &str,
    label: &str,
    current: &str,
    options: &[(&str, &str)],
    on_pick: impl Fn(&mut SeimeiApp, String) + Clone + 'static,
    cx: &mut Context<SeimeiApp>,
) -> Div {
    let t = &app.theme;
    let reduced = is_reduced_motion();
    let mut row = div().w_full().flex().flex_wrap().gap(px(6.0));
    for (idx, (val, text)) in options.iter().enumerate() {
        let selected = *val == current;
        let val_s = (*val).to_string();
        let cb = on_pick.clone();
        let bg = if selected { t.primary_container } else { t.surface_lowest };
        let fg = if selected { t.on_primary_container } else { t.text_2 };
        let border = if selected { t.primary } else { t.outline_variant };
        let hover = state_layer_hover(fg, bg);
        let press = state_layer_press(fg, bg);
        let mut chip = config_chip(format!("{id_prefix}-{idx}"), text, bg, fg, selected, false)
            .border_1()
            .border_color(border)
            .hover(move |s| s.bg(hover))
            .active(move |s| {
                let s = s.bg(press);
                if reduced { s } else { s.rounded(px(M3Shape::MD)) }
            })
            .on_click(cx.listener(move |app, _, _, cx| {
                cb(app, val_s.clone());
                mark_config_dirty(app, cx);
            }));
        if !reduced {
            chip = chip.transitions(|tr| tr.rounded(spatial_fast()).bg(effects_fast()).border_color(effects_fast()));
        }
        row = row.child(chip);
    }
    div()
        .w_full()
        .flex()
        .flex_col()
        .gap(px(5.0))
        .child(div().text_size(px(12.0)).font_weight(FontWeight::MEDIUM).text_color(t.text_3).child(label.to_string()))
        .child(row)
}

fn render_toggle_field(
    app: &SeimeiApp,
    id: &str,
    label: &str,
    checked: bool,
    on_toggle: impl Fn(&mut SeimeiApp, bool) + 'static,
    cx: &mut Context<SeimeiApp>,
) -> Div {
    let t = &app.theme;
    div()
        .w_full()
        .min_h(px(40.0))
        .flex()
        .items_center()
        .justify_between()
        .gap(px(12.0))
        .child(div().flex_1().text_size(px(13.5)).text_color(t.text).child(label.to_string()))
        .child(m3_switch(ElementId::Name(SharedString::from(id.to_string())), checked, t).on_click(cx.listener(
            move |app, _, _, cx| {
                on_toggle(app, !checked);
                mark_config_dirty(app, cx);
            },
        )))
}

fn render_section(
    app: &SeimeiApp,
    sec_id: &'static str,
    title: &'static str,
    fields: &'static [Field],
    cx: &mut Context<SeimeiApp>,
) -> Div {
    let t = &app.theme;
    let is_open = app.state.config_open_sections.contains(sec_id);
    let hover = state_layer_hover(t.text, t.container_high);
    let reduced = is_reduced_motion();
    let mut hdr_btn = div()
        .id(ElementId::Name(SharedString::from(format!("cfg-sec-{sec_id}"))))
        .w_full()
        .min_h(px(48.0))
        .px(px(14.0))
        .py(px(10.0))
        .rounded_t(px(M3Shape::LG))
        .when(!is_open, |el| el.rounded_b(px(M3Shape::LG)))
        .bg(t.container_high)
        .flex()
        .items_center()
        .justify_between()
        .cursor_pointer()
        .hover(move |s| s.bg(hover))
        .on_click(cx.listener(move |app, _, _, cx| {
            if !app.state.config_open_sections.remove(sec_id) {
                app.state.config_open_sections.insert(sec_id.to_string());
            }
            cx.notify();
        }))
        .child(div().text_size(px(14.5)).font_weight(FontWeight::SEMIBOLD).text_color(t.text).child(title))
        .child(animated_chevron(format!("cfg-chev-{sec_id}"), is_open, 18.0, t.text_3, app.freeze_motion));
    if !reduced {
        hdr_btn = hdr_btn.transitions(|tr| tr.bg(effects_fast()));
    }
    let mut box_el =
        div().w_full().rounded(px(M3Shape::LG)).bg(t.container_high).overflow_hidden().flex().flex_col().child(hdr_btn);
    if is_open {
        box_el = box_el
            .child(div().px(px(14.0)).pb(px(14.0)).pt(px(2.0)).child(render_section_body(app, sec_id, fields, cx)));
    }
    box_el
}

fn set_agent_field(draft: &mut Value, idx: usize, key: &'static str, value: Value) {
    if let Some(obj) = draft
        .as_object_mut()
        .and_then(|o| o.get_mut("agents"))
        .and_then(Value::as_array_mut)
        .and_then(|a| a.get_mut(idx))
        .and_then(Value::as_object_mut)
    {
        obj.insert(key.to_string(), value);
    }
}

fn set_agent_draft_key(draft: &mut Value, idx: usize, key: &str, value: Value) {
    if let Some(obj) = draft
        .as_object_mut()
        .and_then(|o| o.get_mut("agents"))
        .and_then(Value::as_array_mut)
        .and_then(|a| a.get_mut(idx))
        .and_then(Value::as_object_mut)
    {
        obj.insert(key.to_string(), value);
    }
}

fn render_config_field(
    app: &SeimeiApp,
    f: &'static Field,
    cur: &Value,
    toggle_id: String,
    input_key: String,
    on_change: impl Fn(&mut SeimeiApp, Value) + Clone + 'static,
    cx: &mut Context<SeimeiApp>,
) -> Div {
    match f.kind {
        Kind::Bool => {
            let checked = cur.as_bool().unwrap_or(f.default == "true");
            render_toggle_field(app, &toggle_id, f.label, checked, move |app, v| on_change(app, json!(v)), cx)
        }
        Kind::Enum(opts) => {
            let cur_s = draft_str(cur);
            render_choice_field(app, &toggle_id, f.label, &cur_s, opts, move |app, v| on_change(app, json!(v)), cx)
        }
        _ => {
            let initial = draft_str(cur);
            render_text_field(
                app,
                &input_key,
                f.label,
                f.placeholder,
                &initial,
                move |app, v| on_change(app, json!(v)),
                cx,
            )
        }
    }
}

fn render_field(app: &SeimeiApp, sec_id: &'static str, f: &'static Field, cx: &mut Context<SeimeiApp>) -> Div {
    let cur = &app.state.config_form_draft[sec_id][f.key];
    render_config_field(
        app,
        f,
        cur,
        format!("cfg-{sec_id}-{}", f.key),
        format!("{sec_id}.{}", f.key),
        move |app, v| set_draft_path(&mut app.state.config_form_draft, &[sec_id, f.key], v),
        cx,
    )
}

fn agent_field(key: &'static str) -> &'static Field {
    AGENT_FIELDS.iter().find(|f| f.key == key).expect("known agent field")
}

fn render_agent_chips(
    app: &SeimeiApp,
    idx: usize,
    field_key: &'static str,
    options: &[String],
    current: &str,
    cx: &mut Context<SeimeiApp>,
) -> Div {
    let t = &app.theme;
    let mut row = div().w_full().flex().flex_wrap().gap(px(6.0));
    for (ci, value) in options.iter().enumerate() {
        let on = value == current;
        let bg = if on { t.primary } else { t.container };
        let fg = if on { t.on_primary } else { t.text_2 };
        let label = if field_key == "default_effort" { effort_chip_label(value) } else { value.clone() };
        let id = format!("cfg-ag-{idx}-{field_key}-{ci}");
        let pick = value.clone();
        row = row.child(config_chip(id, &label, bg, fg, on, true).on_click(cx.listener(move |app, _, _, cx| {
            set_agent_field(&mut app.state.config_form_draft, idx, field_key, json!(pick));
            mark_config_dirty(app, cx);
        })));
    }
    row
}

fn render_config_fold(
    app: &SeimeiApp,
    fold_key: String,
    title: &str,
    cx: &mut Context<SeimeiApp>,
    body: impl FnOnce(&mut Context<SeimeiApp>) -> Div,
) -> Div {
    let t = &app.theme;
    let open = app.state.config_folds.contains(&fold_key);
    let id = format!("cfg-fold-{fold_key}");
    let key_toggle = fold_key.clone();
    let mut header = div()
        .id(ElementId::Name(SharedString::from(id)))
        .w_full()
        .min_h(px(44.0))
        .row(6.0)
        .cursor_pointer()
        .on_click(cx.listener(move |app, _, _, cx| {
            if !app.state.config_folds.remove(&key_toggle) {
                app.state.config_folds.insert(key_toggle.clone());
            }
            cx.notify();
        }))
        .child(icon(if open { Icon::ChevronDown } else { Icon::ChevronRight }, 16.0, t.text_3))
        .child(M3Type::LABEL_LG.apply(div().text_color(t.text_2)).child(title.to_string()));
    if open {
        header = header.child(div().flex_1());
    }
    let mut wrap = div().w_full().flex().flex_col().rounded(px(M3Shape::MD)).bg(t.container).child(header);
    if open {
        wrap = wrap.child(div().w_full().px(px(12.0)).pb(px(12.0)).flex().flex_col().gap(px(8.0)).child(body(cx)));
    }
    wrap
}

fn blank_agent_draft() -> Value {
    let mut a = Map::new();
    a.insert("name".into(), json!(""));
    for f in AGENT_FIELDS {
        a.insert(f.key.to_string(), field_form_value(f, None));
    }
    a.insert("__account_command".into(), json!(""));
    a.insert("__usage_command".into(), json!(""));
    Value::Object(a)
}

fn render_agent_card(app: &SeimeiApp, idx: usize, a: &Value, cx: &mut Context<SeimeiApp>) -> Div {
    let t = &app.theme;
    let title = draft_str(&a["name"]);
    let label_raw = draft_str(&a["label"]);
    let clean_label = canonical_harness_id(&label_raw);
    let card_title = if !clean_label.is_empty() {
        clean_label
    } else if title.trim().is_empty() {
        "New agent".to_string()
    } else {
        canonical_harness_id(&title)
    };
    let models = csv_list(&draft_str(&a["models"]));
    let efforts = csv_list(&draft_str(&a["efforts"]));
    let account_raw = draft_str(&a["__account_command"]);
    let account_trimmed = account_raw.trim().to_string();
    let mut card =
        div().w_full().p(px(12.0)).rounded(px(M3Shape::MD)).bg(t.container_high).flex().flex_col().gap(px(8.0)).child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .child(
                    div()
                        .row(8.0)
                        .min_w_0()
                        .child(
                            div()
                                .text_size(px(14.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(t.text)
                                .truncate()
                                .child(card_title),
                        )
                        .child(
                            div()
                                .flex_none()
                                .px(px(8.0))
                                .py(px(1.0))
                                .rounded_full()
                                .bg(t.container)
                                .text_size(px(11.0))
                                .line_height(px(16.0))
                                .text_color(t.text_3)
                                .child(title.clone()),
                        ),
                )
                .child(
                    text_btn(ElementId::Name(SharedString::from(format!("cfg-ag-rm-{idx}"))), "Remove", true, t)
                        .h(px(32.0))
                        .on_click(cx.listener(move |app, _, _, cx| {
                            if let Some(arr) = app.state.config_form_draft["agents"].as_array_mut()
                                && idx < arr.len()
                            {
                                arr.remove(idx);
                                clear_form_input_cache();
                                mark_config_dirty(app, cx);
                            }
                        })),
                ),
        );
    let name_raw = draft_str(&a["name"]);
    let name_key = format!("ag.{idx}.name");
    card = card.child(render_text_field(
        app,
        &name_key,
        "Name",
        "agent name",
        &name_raw,
        move |app, v| {
            set_agent_draft_key(&mut app.state.config_form_draft, idx, "name", json!(v));
        },
        cx,
    ));
    let field = |f: &'static Field, card: Div, cx: &mut Context<SeimeiApp>| -> Div {
        let cur = &a[f.key];
        card.child(render_config_field(
            app,
            f,
            cur,
            format!("cfg-ag-{idx}-{}", f.key),
            format!("ag.{idx}.{}", f.key),
            move |app, v| set_agent_field(&mut app.state.config_form_draft, idx, f.key, v),
            cx,
        ))
    };
    card = field(agent_field("label"), card, cx);
    if !models.is_empty() {
        let current = draft_str(&a["model"]);
        let chips = render_agent_chips(app, idx, "model", &models, &current, cx);
        card = card.child(
            div()
                .w_full()
                .flex()
                .flex_col()
                .gap(px(4.0))
                .child(div().text_size(px(12.0)).font_weight(FontWeight::MEDIUM).text_color(t.text_3).child("Model"))
                .child(chips),
        );
    } else {
        card = field(agent_field("model"), card, cx);
    }
    card = field(agent_field("models"), card, cx);
    if !efforts.is_empty() {
        let current = draft_str(&a["default_effort"]);
        let chips = render_agent_chips(app, idx, "default_effort", &efforts, &current, cx);
        card = card.child(
            div()
                .w_full()
                .flex()
                .flex_col()
                .gap(px(4.0))
                .child(div().text_size(px(12.0)).font_weight(FontWeight::MEDIUM).text_color(t.text_3).child("Effort"))
                .child(chips),
        );
    } else {
        card = field(agent_field("default_effort"), card, cx);
    }
    card = field(agent_field("efforts"), card, cx);
    let account_key = format!("ag.{idx}.__account_command");
    card = card.child(render_text_field(
        app,
        &account_key,
        "Account helper",
        "optional account helper path",
        &account_raw,
        move |app, v| {
            set_agent_draft_key(&mut app.state.config_form_draft, idx, "__account_command", json!(v));
        },
        cx,
    ));
    if !account_trimmed.is_empty() {
        card = card.child(
            div()
                .row(8.0)
                .child(
                    div()
                        .flex_none()
                        .px(px(8.0))
                        .py(px(1.0))
                        .rounded_full()
                        .bg(t.primary_container)
                        .text_size(px(11.0))
                        .line_height(px(16.0))
                        .text_color(t.on_primary_container)
                        .child("Account cascade"),
                )
                .child(
                    div()
                        .text_size(px(12.0))
                        .line_height(px(16.0))
                        .text_color(t.text_3)
                        .child("Auto (best quota) or a named account from account_command"),
                ),
        );
    }
    let transport_body = |cx: &mut Context<SeimeiApp>| {
        let current_protocol = draft_str(&a["protocol"]);
        let protocol = render_choice_field(
            app,
            &format!("cfg-ag-{idx}-protocol"),
            "Protocol",
            &current_protocol,
            &PROTOCOL_OPTS,
            move |app, v| set_agent_field(&mut app.state.config_form_draft, idx, "protocol", json!(v)),
            cx,
        );
        let command = render_config_field(
            app,
            agent_field("command"),
            &a["command"],
            format!("cfg-ag-{idx}-command"),
            format!("ag.{idx}.command"),
            move |app, v| set_agent_field(&mut app.state.config_form_draft, idx, "command", v),
            cx,
        );
        let args = render_config_field(
            app,
            agent_field("args"),
            &a["args"],
            format!("cfg-ag-{idx}-args"),
            format!("ag.{idx}.args"),
            move |app, v| set_agent_field(&mut app.state.config_form_draft, idx, "args", v),
            cx,
        );
        div().w_full().flex().flex_col().gap(px(8.0)).child(protocol).child(command).child(args)
    };
    card = card.child(render_config_fold(app, format!("agent:{idx}:transport"), "Transport", cx, transport_body));
    let usage_body = |cx: &mut Context<SeimeiApp>| {
        let usage_cur = render_config_field(
            app,
            agent_field("usage"),
            &a["usage"],
            format!("cfg-ag-{idx}-usage"),
            format!("ag.{idx}.usage"),
            move |app, v| set_agent_field(&mut app.state.config_form_draft, idx, "usage", v),
            cx,
        );
        let usage_cmd_key = format!("ag.{idx}.__usage_command");
        let usage_cmd = render_text_field(
            app,
            &usage_cmd_key,
            "Usage command",
            "usage helper --json",
            &draft_str(&a["__usage_command"]),
            move |app, v| {
                set_agent_draft_key(&mut app.state.config_form_draft, idx, "__usage_command", json!(v));
            },
            cx,
        );
        let timeout = render_config_field(
            app,
            agent_field("usage_timeout_secs"),
            &a["usage_timeout_secs"],
            format!("cfg-ag-{idx}-usage_timeout"),
            format!("ag.{idx}.usage_timeout_secs"),
            move |app, v| set_agent_field(&mut app.state.config_form_draft, idx, "usage_timeout_secs", v),
            cx,
        );
        let ttl = render_config_field(
            app,
            agent_field("usage_ttl_secs"),
            &a["usage_ttl_secs"],
            format!("cfg-ag-{idx}-usage_ttl"),
            format!("ag.{idx}.usage_ttl_secs"),
            move |app, v| set_agent_field(&mut app.state.config_form_draft, idx, "usage_ttl_secs", v),
            cx,
        );
        div().w_full().flex().flex_col().gap(px(8.0)).child(usage_cur).child(usage_cmd).child(timeout).child(ttl)
    };
    card = card.child(render_config_fold(app, format!("agent:{idx}:usage"), "Usage hook", cx, usage_body));
    card
}

fn render_section_body(
    app: &SeimeiApp,
    sec_id: &'static str,
    fields: &'static [Field],
    cx: &mut Context<SeimeiApp>,
) -> Div {
    let t = &app.theme;
    if sec_id == "plugins" {
        let enabled = app.state.config_form_draft["plugins"]["enabled"].as_array().cloned().unwrap_or_default();
        let mut chips = div().w_full().flex().flex_wrap().gap(px(6.0));
        for p in BUILTIN_PLUGINS {
            let on = enabled.iter().any(|x| x.as_str() == Some(p));
            let bg = if on { t.primary_container } else { t.surface_lowest };
            let fg = if on { t.on_primary_container } else { t.text_2 };
            chips = chips.child(config_chip(format!("cfg-plug-{p}"), p, bg, fg, on, true).on_click(cx.listener(
                move |app, _, _, cx| {
                    if !app.state.config_form_draft["plugins"]["enabled"].is_array() {
                        app.state.config_form_draft["plugins"]["enabled"] = json!([]);
                    }
                    if let Some(arr) = app.state.config_form_draft["plugins"]["enabled"].as_array_mut() {
                        if let Some(pos) = arr.iter().position(|v| v.as_str() == Some(p)) {
                            arr.remove(pos);
                        } else {
                            arr.push(json!(p));
                        }
                    }
                    mark_config_dirty(app, cx);
                },
            )));
        }
        return div().flex().flex_col().gap(px(10.0)).child(chips);
    }
    if sec_id == "agents" {
        let mut col = div().flex().flex_col().gap(px(10.0));
        let agents = app.state.config_form_draft["agents"].as_array().cloned().unwrap_or_default();
        for (idx, a) in agents.iter().enumerate() {
            col = col.child(render_agent_card(app, idx, a, cx));
        }
        return col.child(tonal_pill("cfg-ag-add", "Add agent", t).h(px(38.0)).self_start().on_click(cx.listener(
            |app, _, _, cx| {
                if !app.state.config_form_draft["agents"].is_array() {
                    app.state.config_form_draft["agents"] = json!([]);
                }
                if let Some(arr) = app.state.config_form_draft["agents"].as_array_mut() {
                    arr.push(blank_agent_draft());
                }
                app.state.config_open_sections.insert("agents".into());
                mark_config_dirty(app, cx);
            },
        )));
    }
    let mut col = div().flex().flex_col().gap(px(10.0));
    for f in fields {
        if sec_id == "dispatcher" && matches!(f.key, "model" | "effort") {
            continue;
        }
        if (sec_id == "dispatcher" && f.key == "harness") || (sec_id == "workers" && f.key == "harness") {
            let is_dispatcher = sec_id == "dispatcher";
            let entries = effective_entries(&app.state);
            let draft = &app.state.config_form_draft[sec_id];
            let values = PickerValues {
                harness: draft["harness"].as_str().unwrap_or("").to_string(),
                model: if is_dispatcher { draft["model"].as_str().unwrap_or("").to_string() } else { String::new() },
                effort: if is_dispatcher { draft["effort"].as_str().unwrap_or("").to_string() } else { String::new() },
                account: "auto".into(),
            };
            let picker = render_harness_picker(
                app,
                &entries,
                &values,
                is_dispatcher,
                false,
                if is_dispatcher { "cfg-dispatcher" } else { "cfg-workers" },
                f.label,
                cx,
                move |app, action, cx| {
                    if is_dispatcher {
                        app.apply_config_dispatcher_picker(action, cx);
                    } else {
                        app.apply_config_workers_picker(action, cx);
                    }
                },
            );
            col = col.child(render_text_label_block(f.label, picker, t));
            continue;
        }
        col = col.child(render_field(app, sec_id, f, cx));
    }
    if sec_id == "asr" {
        let src = &app.state.config_form_draft["asr"]["sources"];
        for (id, label, key) in ASR_SOURCE_FIELDS {
            col = col.child(render_toggle_field(
                app,
                id,
                label,
                src.get(key).and_then(Value::as_bool).unwrap_or(true),
                move |app, v| set_draft_path(&mut app.state.config_form_draft, &["asr", "sources", key], json!(v)),
                cx,
            ));
        }
    }
    col
}

fn render_text_label_block(label: &str, field: Div, t: &SeimeiTheme) -> Div {
    div()
        .w_full()
        .flex()
        .flex_col()
        .gap(px(4.0))
        .child(div().text_size(px(12.0)).font_weight(FontWeight::MEDIUM).text_color(t.text_3).child(label.to_string()))
        .child(field)
}

fn mask_config_path(path: &str) -> String {
    let p = path.trim();
    if p.is_empty() {
        return String::new();
    }
    if p.starts_with("/tmp/") || p.starts_with("/private/") || p.contains("/tmp/") {
        return "~/.config/seimei/config.toml".into();
    }
    if let Some(rest) = p.strip_prefix("/home/").or_else(|| p.strip_prefix("/Users/"))
        && let Some((_, tail)) = rest.split_once('/')
    {
        return format!("~/{tail}");
    }
    p.to_string()
}

fn config_raw_dirty(app: &SeimeiApp, cx: &gpui::App) -> bool {
    app.state.config_resp.as_ref().is_some_and(|r| app.config_toml_input.read(cx).value() != r.toml)
}

fn config_banner(bg: gpui::Hsla, fg: gpui::Hsla) -> Div {
    div().w_full().px(px(14.0)).py(px(10.0)).rounded(px(M3Shape::MD)).bg(bg).text_size(px(13.0)).text_color(fg)
}

pub fn render_server_config_sheet(app: &SeimeiApp, cx: &mut Context<SeimeiApp>) -> Div {
    let t = &app.theme;
    let resp = app.state.config_resp.as_ref();
    let saving = app.state.config_saving;
    let mode_raw = app.state.config_mode_raw;
    let raw_dirty = config_raw_dirty(app, cx);
    let is_dirty = app.state.config_dirty || raw_dirty;
    let pending_confirm = CONFIG_CONFIRM_ACTION.with(|c| *c.borrow());

    let config_path = resp.and_then(|r| r.meta["config_path"].as_str()).unwrap_or("");
    let redacted = resp.map(|r| &r.meta["redacted"]);
    let redacted_count =
        redacted.and_then(|v| v.as_array().map(Vec::len).or_else(|| v.as_u64().map(|n| n as usize))).unwrap_or(0);

    let header = div()
        .flex()
        .items_center()
        .justify_between()
        .gap(px(8.0))
        .child(div().text_size(px(22.0)).font_weight(FontWeight::MEDIUM).text_color(t.text).child("Server config"))
        .when(is_dirty, |el| {
            el.child(
                div()
                    .px(px(10.0))
                    .py(px(4.0))
                    .rounded_full()
                    .bg(t.warn_container)
                    .text_size(px(12.0))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(t.on_warn_container)
                    .child("Unsaved changes"),
            )
        });

    let mut body = div().flex().flex_col().gap(px(12.0)).child(header);

    if !config_path.is_empty() {
        body = body.child(
            div().font(mono_font()).text_size(px(12.0)).text_color(t.text_3).child(mask_config_path(config_path)),
        );
    }
    let redacted_note = if redacted_count > 0 {
        let noun = if redacted_count == 1 { "field remains" } else { "fields remain" };
        let verb = if redacted_count == 1 { "is" } else { "are" };
        format!("{redacted_count} secret {noun} on disk and {verb} never shown or modified here.")
    } else {
        "Secret files and keys are never shown or modified here.".to_string()
    };
    body = body.child(div().text_size(px(12.5)).text_color(t.text_3).child(redacted_note));

    if let Some((msg, is_restart)) = &app.state.config_status_msg {
        let (bg, fg) =
            if *is_restart { (t.warn_container, t.on_warn_container) } else { (t.ok_container, t.on_ok_container) };
        body = body.child(config_banner(bg, fg).child(msg.clone()));
    }

    if let Some(err) = &app.state.config_error {
        body = body.child(config_banner(t.error_container, t.on_error_container).child(err.clone()));
    }

    if let Some(act) = pending_confirm {
        let (prompt, confirm_lbl) = match act {
            PendingDiscardAction::Reload => ("Discard unsaved edits and reload from disk?", "Discard & reload"),
            PendingDiscardAction::Close => ("Discard unsaved edits to server config?", "Discard & close"),
        };
        body = body.child(
            config_banner(t.warn_container, t.on_warn_container)
                .flex()
                .items_center()
                .justify_between()
                .gap(px(8.0))
                .child(div().flex_1().text_size(px(13.0)).text_color(t.on_warn_container).child(prompt))
                .child(
                    div()
                        .flex()
                        .gap(px(2.0))
                        .child(text_btn("cfg-keep", "Keep editing", false, t).h(px(34.0)).on_click(cx.listener(
                            |_, _, _, cx| {
                                CONFIG_CONFIRM_ACTION.with(|c| *c.borrow_mut() = None);
                                cx.notify();
                            },
                        )))
                        .child(text_btn("cfg-discard", confirm_lbl, true, t).h(px(34.0)).on_click(cx.listener(
                            move |app, _, _, cx| {
                                CONFIG_CONFIRM_ACTION.with(|c| *c.borrow_mut() = None);
                                match act {
                                    PendingDiscardAction::Reload => app.load_server_config(cx),
                                    PendingDiscardAction::Close => {
                                        app.state.config_dirty = false;
                                        app.close_secondary_sheet(cx);
                                    }
                                }
                            },
                        ))),
                ),
        );
    }

    if resp.is_some() {
        let mode_switch = div()
            .w_full()
            .flex()
            .gap(px(2.0))
            .child(
                connected_segmented_button("cfg-mode-form", "Form", 0, 2, !mode_raw, true, t.container_high, t)
                    .on_click(cx.listener(|app, _, _, cx| app.switch_config_mode(false, cx))),
            )
            .child(
                connected_segmented_button("cfg-mode-toml", "Raw TOML", 1, 2, mode_raw, true, t.container_high, t)
                    .on_click(cx.listener(|app, _, _, cx| app.switch_config_mode(true, cx))),
            );
        body = body.child(mode_switch);

        if mode_raw {
            body = body
                .child(
                    div()
                        .text_size(px(12.0))
                        .text_color(t.text_3)
                        .child("Non-secret sections only. Comments and secret fields on disk are preserved."),
                )
                .child(
                    div()
                        .w_full()
                        .min_h(px(220.0))
                        .p(px(14.0))
                        .rounded(px(M3Shape::MD))
                        .bg(t.surface_lowest)
                        .border_1()
                        .border_color(t.outline_variant)
                        .child(app.config_toml_input.clone()),
                );
        } else {
            let mut sections = div().flex().flex_col().gap(px(8.0));
            for &(sec_id, title, fields) in SECTIONS {
                sections = sections.child(render_section(app, sec_id, title, fields, cx));
            }
            body = body.child(sections);
        }
    } else if app.state.config_error.is_none() {
        body = body.child(
            div()
                .w_full()
                .p(px(16.0))
                .rounded(px(M3Shape::MD))
                .bg(t.surface_lowest)
                .font(mono_font())
                .text_size(px(12.5))
                .text_color(t.text_3)
                .child("Loading config..."),
        );
    }

    let reload_btn = text_btn("cfg-reload", "Reload", false, t)
        .h(px(40.0))
        .when(saving, |el| el.opacity(0.45).cursor_default())
        .when(!saving, |el| {
            el.on_click(cx.listener(move |app, _, _, cx| {
                if app.state.config_dirty || config_raw_dirty(app, cx) {
                    CONFIG_CONFIRM_ACTION.with(|c| *c.borrow_mut() = Some(PendingDiscardAction::Reload));
                    cx.notify();
                } else {
                    app.load_server_config(cx);
                }
            }))
        });

    let save_disabled = saving || resp.is_none();
    let save_btn = filled_pill("cfg-save", if saving { "Saving..." } else { "Save" }, t)
        .h(px(40.0))
        .when(save_disabled, |el| el.opacity(0.45).cursor_default())
        .when(!save_disabled, |el| el.on_click(cx.listener(|app, _, _, cx| app.save_server_config(cx))));

    let actions = div().flex().items_center().justify_end().gap(px(2.0)).child(reload_btn).child(save_btn);
    body = body.child(actions);

    modal_sheet(
        "sec-sheet-scrim",
        720.0,
        t,
        cx.listener(|app, _, _, cx| {
            if app.state.config_dirty || config_raw_dirty(app, cx) {
                CONFIG_CONFIRM_ACTION.with(|c| *c.borrow_mut() = Some(PendingDiscardAction::Close));
                app.show_snack("Unsaved config changes. Save or discard before closing.".into(), None, cx);
                cx.notify();
            } else {
                app.close_secondary_sheet(cx);
            }
        }),
        body.into_any_element(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn form_draft_roundtrips_to_payload_and_validates_fields() {
        let cfg = json!({
            "server": { "name": "kuro", "port": 8417, "origin": "https://k.example", "adb": 5590, "web": true },
            "theme": { "preset": "nord", "mode": "dark" },
            "plugins": { "enabled": ["desktop", "watch"] },
            "workers": { "permissions": "auto", "harness": "codex" },
            "agents": { "codex": { "command": "codex", "args": ["--fast"], "protocol": "codex", "models": ["o3", "o4"] } },
            "voice": { "on": true, "audio_speed": 1.15, "end_finished_ms": 900, "floor_db": -55.0 }
        });
        let draft = make_form_draft(&cfg);
        assert_eq!(draft["server"]["name"], "kuro");
        assert_eq!(draft["plugins"]["enabled"], json!(["desktop", "watch"]));
        assert_eq!(draft["workers"]["permissions"], "auto");
        assert_eq!(draft["agents"].as_array().unwrap().len(), 1);
        let payload = draft_to_payload(&draft).expect("valid payload");
        assert_eq!(payload["config"]["server"]["port"], 8417);
        assert_eq!(payload["config"]["plugins"]["enabled"], json!(["desktop", "watch"]));
        assert_eq!(payload["config"]["agents"]["codex"]["args"], json!(["--fast"]));
        assert_eq!(payload["config"]["agents"]["codex"]["models"], json!(["o3", "o4"]));
        assert_eq!(payload["config"]["voice"]["audio_speed"], 1.15);
        assert_eq!(payload["config"]["voice"]["end_finished_ms"], 900);
        assert_eq!(payload["config"]["workers"]["permissions"], "auto");
        let mut bad_port = draft.clone();
        bad_port["server"]["port"] = json!("abc");
        assert!(draft_to_payload(&bad_port).unwrap_err().contains("integer"));
        let mut bad_agent = draft.clone();
        bad_agent["agents"][0]["name"] = json!("   ");
        assert!(draft_to_payload(&bad_agent).unwrap_err().contains("Agent name"));
    }

    #[test]
    fn toml_sync_roundtrips_sections_and_agents() {
        let cfg = json!({
            "server": { "name": "kuro", "port": 8420, "web": false },
            "plugins": { "enabled": ["desktop", "music"] },
            "agents": { "dsh": { "command": "dsh", "args": ["--acp"], "protocol": "acp", "models": ["m1"] } }
        });
        let draft = make_form_draft(&cfg);
        let toml_text = draft_to_toml(&draft).expect("draft_to_toml");
        assert!(toml_text.contains("[server]"));
        assert!(toml_text.contains("port = 8420"));
        assert!(toml_text.contains("[agents.dsh]"));
        let parsed = toml_to_draft(&toml_text, &cfg);
        assert_eq!(parsed["server"]["port"], "8420");
        assert_eq!(parsed["server"]["web"], false);
        assert_eq!(parsed["agents"][0]["name"], "dsh");
    }

    #[test]
    fn toml_roundtrip_preserves_hash_in_quoted_values() {
        let cfg = json!({
            "theme": { "preset": "catppuccin", "primary": "#cba6f7", "accent": "#89b4fa" },
        });
        let draft = make_form_draft(&cfg);
        let toml_text = draft_to_toml(&draft).expect("draft_to_toml");
        assert!(toml_text.contains("\"#cba6f7\""), "TOML output: {toml_text}");
        let parsed = toml_to_draft(&toml_text, &cfg);
        assert_eq!(parsed["theme"]["primary"], "#cba6f7");
        assert_eq!(parsed["theme"]["accent"], "#89b4fa");
    }

    #[test]
    fn toml_roundtrip_preserves_args_with_spaces() {
        let cfg = json!({
            "agents": {
                "myagent": {
                    "command": "mycmd",
                    "args": ["--name", "two words", "--flag", "value with \"quotes\""],
                    "protocol": "acp",
                }
            }
        });
        let draft = make_form_draft(&cfg);
        let payload = draft_to_payload(&draft).expect("valid payload");
        assert_eq!(
            payload["config"]["agents"]["myagent"]["args"],
            json!(["--name", "two words", "--flag", "value with \"quotes\""])
        );
        let toml_text = draft_to_toml(&draft).expect("draft_to_toml");
        let parsed = toml_to_draft(&toml_text, &cfg);
        let payload2 = draft_to_payload(&parsed).expect("valid payload after round-trip");
        assert_eq!(
            payload2["config"]["agents"]["myagent"]["args"],
            json!(["--name", "two words", "--flag", "value with \"quotes\""])
        );
    }

    #[test]
    fn toml_roundtrip_preserves_v1_sections_and_extra_keys() {
        let cfg = json!({
            "models": { "work": "opus", "routine": "sonnet", "quick": "haiku", "fable": "fable-1", "context": "1m" },
            "approvals": { "dispatcher": "default", "deny_paths": ["/etc", "/root"] },
            "workers": { "permissions": "bypass", "brief_prefix": "be brief" },
            "theme": { "preset": "nord", "dark": { "primary": "#88c0d0" }, "light": { "primary": "#5e81ac" } },
            "asr": { "mode": "transcribe", "language": "en", "google_model": "latest_long" },
            "notify": { "slack": { "type": "webhook", "url": "https://hooks.example/x" } },
            "hooks": { "approval": { "command": ["/bin/true"] } },
            "voice": { "on": true, "google_tts_model": "gemini-3.8-flash-lite-tts" }
        });
        let draft = make_form_draft(&cfg);
        assert_eq!(draft["workers"]["permissions"], "bypass");
        assert_eq!(draft["approvals"]["deny_paths"], "/etc, /root");
        assert_eq!(draft["notify"]["slack"]["url"], "https://hooks.example/x");
        let toml_text = draft_to_toml(&draft).expect("draft_to_toml");
        let parsed = toml_to_draft(&toml_text, &cfg);
        let payload = draft_to_payload(&parsed).expect("valid payload");
        assert_eq!(payload["config"]["models"]["fable"], "fable-1");
        assert_eq!(payload["config"]["workers"]["permissions"], "bypass");
        assert_eq!(payload["config"]["approvals"]["deny_paths"], json!(["/etc", "/root"]));
        assert_eq!(payload["config"]["theme"]["dark"]["primary"], "#88c0d0");
        assert_eq!(payload["config"]["notify"]["slack"]["type"], "webhook");
        assert_eq!(payload["config"]["hooks"]["approval"]["command"], json!(["/bin/true"]));
        assert_eq!(payload["config"]["voice"]["google_tts_model"], "gemini-3.8-flash-lite-tts");
    }

    #[test]
    fn toml_roundtrip_handles_quoted_keys_and_commas() {
        let toml_input = r##"
[server]
name = "test server"
port = 8420

[theme]
preset = "catppuccin"
primary = "#cba6f7"

[agents."my.agent"]
command = "mycmd"
args = ["--opt", "value,with,commas", "two words"]

[plugins]
enabled = ["desktop", "watch"]
"##;
        let fallback = json!({});
        let draft = toml_to_draft(toml_input, &fallback);
        assert_eq!(draft["theme"]["primary"], "#cba6f7");
        assert!(!draft["agents"].as_array().unwrap().is_empty());
        let toml_text = draft_to_toml(&draft).expect("draft_to_toml");
        let parsed2 = toml_to_draft(&toml_text, &fallback);
        assert_eq!(parsed2["theme"]["primary"], "#cba6f7");
        assert_eq!(parsed2["server"]["name"], "test server");
    }

    #[test]
    fn shell_args_roundtrip_lossless() {
        let cases: Vec<Vec<String>> = vec![
            vec!["--fast".into()],
            vec!["--name".into(), "two words".into()],
            vec!["--msg".into(), "hello \"world\"".into()],
            vec!["--path".into(), "/foo/bar'bass".into()],
            vec!["simple".into(), "args".into(), "here".into()],
            vec!["".into(), "empty".into()],
            vec!["--regex".into(), "\\d+\\w+".into()],
            vec!["--path".into(), "C:\\temp".into()],
            vec!["--path".into(), "C:\\temp\\new folder".into()],
            vec!["back\\slash".into()],
            vec!["--opt".into(), "a\\b\\c".into(), "plain".into()],
            vec!["quote\\'backslash\\\\".into()],
        ];
        for args in cases {
            let joined = join_shell_args(&args);
            let parsed = split_shell_args(&joined);
            assert_eq!(parsed, args, "round-trip failed for {args:?} via {joined:?}");
        }
    }

    #[test]
    fn filter_for_toml_preserves_empty_strings_in_arrays() {
        let input = json!({
            "agents": { "codex": { "command": "codex", "args": ["", "empty", "--fast"] } },
            "server": { "name": "", "port": 8417 }
        });
        let filtered = filter_for_toml(&input).unwrap();
        assert_eq!(filtered["agents"]["codex"]["args"], json!(["", "empty", "--fast"]));
        assert!(filtered["server"].get("name").is_none());
        assert_eq!(filtered["server"]["port"], 8417);
        let toml_str = toml_edit::ser::to_string_pretty(&filtered).unwrap();
        let parsed: Value = toml_edit::de::from_str(&toml_str).unwrap();
        assert_eq!(parsed["agents"]["codex"]["args"], json!(["", "empty", "--fast"]));
    }

    #[test]
    fn agent_hidden_cmd_fields_are_preserved_without_empty_strings() {
        let cfg = json!({
            "agents": {
                "custom": {
                    "command": "dsh",
                    "args": ["--acp"],
                    "protocol": "acp",
                    "account_command": ["/bin/account", "--json"],
                    "usage_command": ["/bin/usage", "--json"]
                },
                "plain": { "command": "dsh", "args": ["--acp"], "protocol": "acp" }
            }
        });
        let draft = make_form_draft(&cfg);
        let payload = draft_to_payload(&draft).expect("valid payload");
        let agents = payload["config"]["agents"].as_object().unwrap();
        assert_eq!(agents["custom"]["account_command"], json!(["/bin/account", "--json"]));
        assert_eq!(agents["custom"]["usage_command"], json!(["/bin/usage", "--json"]));
        assert!(agents["plain"].get("account_command").is_none());
        assert!(agents["plain"].get("usage_command").is_none());
        let valid_cmd = |v: &Value| match v {
            Value::String(s) => !s.trim().is_empty(),
            Value::Array(a) => !a.is_empty() && a.iter().all(|x| x.as_str().is_some_and(|s| !s.is_empty())),
            _ => false,
        };
        for agent in agents.values() {
            for key in ["account_command", "usage_command"] {
                if let Some(v) = agent.get(key) {
                    assert!(valid_cmd(v), "{key} must be a non-empty string or array");
                }
            }
        }
        let toml_text = draft_to_toml(&draft).expect("draft_to_toml");
        let parsed = toml_to_draft(&toml_text, &cfg);
        assert_eq!(
            draft_to_payload(&parsed).unwrap()["config"]["agents"]["custom"]["usage_command"],
            json!(["/bin/usage", "--json"])
        );
    }

    #[test]
    fn agent_card_fold_roundtrip_preserves_unknown_and_array_fields_without_empty_commands() {
        let cfg = json!({
            "dispatcher": { "harness": "acp:codex", "model": "m2", "effort": "high" },
            "workers": { "harness": "acp:codex" },
            "agents": {
                "codex": {
                    "label": "Codex",
                    "command": "/usr/bin/codex",
                    "args": ["--fast", "", "two words"],
                    "protocol": "codex",
                    "models": ["m1", "m2"],
                    "efforts": ["low", "high"],
                    "model": "m2",
                    "default_effort": "high",
                    "account_command": ["/bin/account", "--json"],
                    "usage_command": "/bin/usage --json",
                    "env": ["A=1", "B=2"],
                    "unknown_table": { "keep": true }
                }
            }
        });
        let mut draft = make_form_draft(&cfg);
        assert_eq!(draft["dispatcher"]["harness"], "codex");
        assert_eq!(draft["workers"]["harness"], "codex");
        assert_eq!(draft["agents"][0]["__account_command"], "/bin/account --json");
        assert_eq!(draft["agents"][0]["__usage_command"], "/bin/usage --json");
        let payload = draft_to_payload(&draft).expect("valid payload");
        let agent = &payload["config"]["agents"]["codex"];
        assert_eq!(agent["label"], "Codex");
        assert_eq!(agent["command"], "/usr/bin/codex");
        assert_eq!(agent["args"], json!(["--fast", "", "two words"]));
        assert_eq!(agent["protocol"], "codex");
        assert_eq!(agent["models"], json!(["m1", "m2"]));
        assert_eq!(agent["efforts"], json!(["low", "high"]));
        assert_eq!(agent["model"], "m2");
        assert_eq!(agent["default_effort"], "high");
        assert_eq!(agent["account_command"], json!(["/bin/account", "--json"]));
        assert_eq!(agent["usage_command"], json!("/bin/usage --json"));
        assert_eq!(agent["env"], json!(["A=1", "B=2"]));
        assert_eq!(agent["unknown_table"], json!({"keep": true}));

        draft["agents"][0]["__account_command"] = json!("/bin/account --labelled");
        let payload = draft_to_payload(&draft).expect("valid payload");
        assert_eq!(payload["config"]["agents"]["codex"]["account_command"], json!("/bin/account --labelled"));
        draft["agents"][0]["__account_command"] = json!("   ");
        let payload = draft_to_payload(&draft).expect("valid payload");
        assert!(payload["config"]["agents"]["codex"].get("account_command").is_none());

        let mut plain = cfg.clone();
        plain["agents"]["plain"] = json!({
            "command": "", "args": [], "protocol": "", "label": "", "model": "", "models": [], "efforts": []
        });
        let draft = make_form_draft(&plain);
        let payload = draft_to_payload(&draft).expect("valid payload");
        let plain_payload = &payload["config"]["agents"]["plain"];
        for key in
            ["command", "args", "protocol", "label", "model", "models", "efforts", "account_command", "usage_command"]
        {
            assert!(plain_payload.get(key).is_none(), "empty {key} must not be emitted");
        }
    }

    #[test]
    fn add_agent_card_name_edit_and_save_roundtrip() {
        let cfg = json!({ "agents": {} });
        let mut draft = make_form_draft(&cfg);
        draft["agents"] = json!([blank_agent_draft()]);
        assert_eq!(draft["agents"][0]["name"], "");
        assert!(draft_to_payload(&draft).unwrap_err().contains("Agent name"));
        set_agent_draft_key(&mut draft, 0, "name", json!("alpha"));
        set_agent_field(&mut draft, 0, "command", json!("alpha-acp"));
        let payload = draft_to_payload(&draft).expect("named agent saves");
        let agent = &payload["config"]["agents"]["alpha"];
        assert_eq!(agent["command"], "alpha-acp");
        assert!(agent.get("account_command").is_none());
        assert!(agent.get("usage_command").is_none());
        let toml_text = draft_to_toml(&draft).expect("draft_to_toml");
        assert!(toml_text.contains("[agents.alpha]"));
        let parsed = toml_to_draft(&toml_text, &cfg);
        assert_eq!(parsed["agents"][0]["name"], "alpha");
        assert_eq!(draft_to_payload(&parsed).unwrap()["config"]["agents"]["alpha"]["command"], "alpha-acp");
    }

    #[test]
    fn config_path_masks_temp_and_home() {
        assert_eq!(mask_config_path("/tmp/seimei-test/config.toml"), "~/.config/seimei/config.toml");
        assert_eq!(mask_config_path("/private/var/folders/x/config.toml"), "~/.config/seimei/config.toml");
        assert_eq!(mask_config_path("/home/alice/.config/seimei/config.toml"), "~/.config/seimei/config.toml");
        assert_eq!(mask_config_path("/etc/seimei/config.toml"), "/etc/seimei/config.toml");
    }
}
