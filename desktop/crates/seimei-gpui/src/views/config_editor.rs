//! Interactive Server Configuration modal sheet (Form + Raw TOML parity with web/config.js).

use std::cell::RefCell;
use std::collections::HashMap;

use gpui::prelude::*;
use gpui::{Context, Div, ElementId, Entity, FontWeight, SharedString, div, px};
use serde_json::{Map, Value, json};

use crate::app::SeimeiApp;
use crate::components::input::TextInput;
use crate::components::widgets::{
    connected_segmented_button, filled_pill, m3_switch, modal_sheet, text_btn, tonal_pill,
};
use crate::motion::{effects_fast, is_reduced_motion, spatial_fast};
use crate::shapes::animated_chevron;
use crate::theme::{M3Shape, mono_font, state_layer_hover, state_layer_press};

const BUILTIN_PLUGINS: [&str; 6] = ["desktop", "browser", "music", "queue", "watch", "peers"];
const THEME_PRESETS: [(&str, &str); 5] = [
    ("catppuccin", "Catppuccin"),
    ("rose-pine", "Rose Pine"),
    ("gruvbox", "Gruvbox"),
    ("nord", "Nord"),
    ("material-you", "Material You"),
];
const THEME_MODES: [(&str, &str); 3] = [("system", "System"), ("light", "Light"), ("dark", "Dark")];
const EFFORTS: [(&str, &str); 6] =
    [("", "Default"), ("low", "Low"), ("medium", "Medium"), ("high", "High"), ("xhigh", "Extra high"), ("max", "Max")];
const MODEL_TIERS: [(&str, &str); 4] = [("opus", "opus"), ("sonnet", "sonnet"), ("haiku", "haiku"), ("fable", "fable")];
const CONTEXT_SIZES: [(&str, &str); 4] = [("200k", "200k"), ("256k", "256k"), ("400k", "400k"), ("1m", "1m")];
const PERM_MODES: [(&str, &str); 6] = [
    ("default", "Ask first"),
    ("acceptEdits", "Allow edits"),
    ("plan", "Plan first"),
    ("auto", "Auto"),
    ("dontAsk", "Allowed only"),
    ("bypassPermissions", "Bypass"),
];
const PROTOCOLS: [(&str, &str); 2] = [("acp", "acp"), ("codex", "codex")];
const ASR_MODES: [(&str, &str); 2] = [("transcribe", "transcribe"), ("voice_note", "voice_note")];
const VOICE_ENGINES: [(&str, &str); 2] = [("phonic", "phonic"), ("direct", "direct")];
const TURN_TAKING: [(&str, &str); 2] = [("eager", "eager"), ("patient", "patient")];
const INTELLIGENCE: [(&str, &str); 2] = [("standard", "standard"), ("high", "high")];
const ASR_SOURCE_FIELDS: [(&str, &str, &str); 6] = [
    ("cfg-asr-src-chat", "Context: chat", "chat"),
    ("cfg-asr-src-names", "Context: names", "names"),
    ("cfg-asr-src-board", "Context: board", "board"),
    ("cfg-asr-src-win", "Context: window", "window"),
    ("cfg-asr-src-draft", "Context: draft", "draft"),
    ("cfg-asr-src-auto", "Context: auto", "auto"),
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

pub(crate) fn clear_form_input_cache() {
    CONFIG_FIELD_INPUTS.with(|m| m.borrow_mut().clear());
    CONFIG_CONFIRM_ACTION.with(|c| *c.borrow_mut() = None);
}

fn s_str<'a>(v: &'a Value, key: &str, default: &'a str) -> &'a str {
    v.get(key).and_then(Value::as_str).unwrap_or(default)
}

/// Joins args into a space-separated string, shell-quoting any arg that contains
/// spaces or special characters so the round-trip through `split_shell_args` is lossless.
fn join_shell_args(args: &[String]) -> String {
    args.iter()
        .map(|a| {
            if a.is_empty()
                || a.chars().any(|c| {
                    c.is_whitespace()
                        || matches!(
                            c,
                            '"' | '\'' | '\\' | '$' | '`' | '!' | '#' | '&' | ';' | '|' | '<' | '>' | '(' | ')'
                        )
                })
            {
                format!("'{}'", a.replace('\\', "\\\\").replace('\'', "\\'"))
            } else {
                a.clone()
            }
        })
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
        if in_single {
            has_content = true;
            if c == '\\' {
                if let Some(&next) = chars.peek()
                    && (next == '\\' || next == '\'')
                {
                    cur.push(next);
                    chars.next();
                    continue;
                }
                cur.push(c);
            } else if c == '\'' {
                in_single = false;
            } else {
                cur.push(c);
            }
        } else if in_double {
            has_content = true;
            if c == '\\' {
                if let Some(&next) = chars.peek()
                    && matches!(next, '"' | '\\' | '$' | '`')
                {
                    cur.push(next);
                    chars.next();
                    continue;
                }
                cur.push(c);
            } else if c == '"' {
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

fn s_or(v: &Value, key: &str, default: &str) -> String {
    s_str(v, key, default).to_string()
}

fn num_str(v: &Value, key: &str, default: &str) -> String {
    match v.get(key) {
        Some(Value::Number(n)) => n.to_string(),
        Some(Value::String(s)) if !s.trim().is_empty() => s.clone(),
        _ => default.to_string(),
    }
}

fn b_or(v: &Value, key: &str, default: bool) -> bool {
    v.get(key).and_then(Value::as_bool).unwrap_or(default)
}

/// Merges form-extracted keys over the original object, preserving unknown keys.
/// Used to keep unsupported/extra config keys (e.g. `models.fable`, `approvals.deny_paths`,
/// `theme.dark`, `theme.light`) intact across form round-trips.
fn merge_preserving_extra(original: &Value, form_keys: Value) -> Value {
    let mut result = original.clone();
    if let (Value::Object(orig_map), Value::Object(form_map)) = (&mut result, &form_keys) {
        for (k, v) in form_map {
            orig_map.insert(k.clone(), v.clone());
        }
    } else {
        result = form_keys;
    }
    result
}

/// Converts the server's `GET /api/config` JSON `config` object into the editable form draft (`makeDraft` in web/config.js).
pub(crate) fn make_form_draft(cfg: &Value) -> Value {
    let srv = &cfg["server"];
    let host = &cfg["host"];
    let sess = &cfg["sessions"];
    let th = &cfg["theme"];
    let disp = &cfg["dispatcher"];
    let models = &cfg["models"];
    let appr = &cfg["approvals"];
    let workers = &cfg["workers"];
    let plugins = &cfg["plugins"];
    let asr = &cfg["asr"];
    let asr_src = &asr["sources"];
    let voice = &cfg["voice"];

    let enabled_all: Vec<String> = plugins["enabled"]
        .as_array()
        .map(|a| a.iter().filter_map(Value::as_str).map(String::from).collect())
        .unwrap_or_default();
    let plugins_builtin: Vec<String> =
        enabled_all.iter().filter(|p| BUILTIN_PLUGINS.contains(&p.as_str())).cloned().collect();
    let extra_plugins =
        enabled_all.iter().filter(|p| !BUILTIN_PLUGINS.contains(&p.as_str())).cloned().collect::<Vec<_>>().join(", ");

    let mut agents = Vec::new();
    if let Some(obj) = cfg["agents"].as_object() {
        let mut names: Vec<&String> = obj.keys().collect();
        names.sort();
        for name in names {
            let a = &obj[name];
            let args = a["args"]
                .as_array()
                .map(|arr| {
                    let strs: Vec<String> = arr.iter().filter_map(Value::as_str).map(String::from).collect();
                    join_shell_args(&strs)
                })
                .unwrap_or_default();
            let models_csv = a["models"]
                .as_array()
                .map(|arr| arr.iter().filter_map(Value::as_str).collect::<Vec<_>>().join(", "))
                .unwrap_or_default();
            agents.push(json!({
                "name": name,
                "command": s_or(a, "command", ""),
                "args": args,
                "protocol": s_or(a, "protocol", "acp"),
                "model": s_or(a, "model", ""),
                "models": models_csv,
            }));
        }
    }

    json!({
        "server": {
            "name": s_or(srv, "name", ""),
            "port": num_str(srv, "port", "8417"),
            "origin": s_or(srv, "origin", ""),
            "adb": num_str(srv, "adb", "5590"),
            "web": b_or(srv, "web", true),
        },
        "host": { "about": s_or(host, "about", "computer") },
        "sessions": { "terminal": s_or(sess, "terminal", "") },
        "theme": merge_preserving_extra(th, json!({
            "preset": s_or(th, "preset", "catppuccin"),
            "mode": s_or(th, "mode", "system"),
            "accent": s_or(th, "accent", ""),
            "primary": s_or(th, "primary", ""),
            "seed": s_or(th, "seed", ""),
            "name": s_or(th, "name", ""),
        })),
        "dispatcher": {
            "harness": s_or(disp, "harness", ""),
            "model": s_or(disp, "model", ""),
            "effort": s_or(disp, "effort", ""),
            "cwd": s_or(disp, "cwd", "~"),
            "compact_window": num_str(disp, "compact_window", "400000"),
        },
        "models": merge_preserving_extra(models, json!({
            "work": s_or(models, "work", "opus"),
            "routine": s_or(models, "routine", "sonnet"),
            "quick": s_or(models, "quick", "haiku"),
            "context": s_or(models, "context", "1m"),
        })),
        "approvals": merge_preserving_extra(appr, json!({
            "dispatcher": s_or(appr, "dispatcher", "default"),
            "shikigami": s_or(appr, "shikigami", "default"),
        })),
        "workers": { "harness": s_or(workers, "harness", "") },
        "agents": agents,
        "plugins_builtin": plugins_builtin,
        "extra_plugins": extra_plugins,
        "asr": {
            "mode": s_or(asr, "mode", "transcribe"),
            "google_model": s_or(asr, "google_model", ""),
            "model": s_or(asr, "model", ""),
            "fallback": s_or(asr, "fallback", ""),
            "language": s_or(asr, "language", "en"),
            "vocab_max": num_str(asr, "vocab_max", "100"),
            "zdr": b_or(asr, "zdr", false),
            "sources": {
                "chat": b_or(asr_src, "chat", true),
                "names": b_or(asr_src, "names", true),
                "board": b_or(asr_src, "board", true),
                "window": b_or(asr_src, "window", true),
                "draft": b_or(asr_src, "draft", true),
                "auto": b_or(asr_src, "auto", true),
            },
        },
        "voice": {
            "on": b_or(voice, "on", false),
            "engine": s_or(voice, "engine", "phonic"),
            "native_audio": b_or(voice, "native_audio", false),
            "voice": s_or(voice, "voice", ""),
            "turn_taking": s_or(voice, "turn_taking", "eager"),
            "intelligence_level": s_or(voice, "intelligence_level", "standard"),
            "audio_speed": num_str(voice, "audio_speed", "1.0"),
            "default_language": s_or(voice, "default_language", "en"),
            "idle": num_str(voice, "idle", "300"),
            "google_tts_model": s_or(voice, "google_tts_model", ""),
            "google_tts_voice": s_or(voice, "google_tts_voice", ""),
            "google_tts_instructions": s_or(voice, "google_tts_instructions", ""),
            "tts_model": s_or(voice, "tts_model", ""),
            "tts_voice": s_or(voice, "tts_voice", ""),
            "tts_instructions": s_or(voice, "tts_instructions", ""),
            "heygen_voice": s_or(voice, "heygen_voice", ""),
            "tts_fallback": b_or(voice, "tts_fallback", true),
        },
    })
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

/// Validates and converts the form draft into the `PUT /api/config` JSON payload (`draftToPayload` in web/config.js).
pub(crate) fn draft_to_payload(d: &Value) -> Result<Value, String> {
    let mut agents = Map::new();
    if let Some(arr) = d["agents"].as_array() {
        for a in arr {
            let name = s_or(a, "name", "").trim().to_string();
            if name.is_empty() {
                return Err("Agent name is required".into());
            }
            let args: Vec<String> = split_shell_args(&s_or(a, "args", ""));
            let models: Vec<String> =
                s_or(a, "models", "").split(',').map(str::trim).filter(|s| !s.is_empty()).map(String::from).collect();
            let proto = s_or(a, "protocol", "acp");
            agents.insert(
                name,
                json!({
                    "command": s_or(a, "command", "").trim(),
                    "args": args,
                    "protocol": if proto.is_empty() { "acp" } else { proto.as_str() },
                    "model": s_or(a, "model", "").trim(),
                    "models": models,
                }),
            );
        }
    }

    let builtin_on: Vec<String> = d["plugins_builtin"]
        .as_array()
        .map(|a| a.iter().filter_map(Value::as_str).map(String::from).collect())
        .unwrap_or_default();
    let mut enabled: Vec<String> =
        BUILTIN_PLUGINS.iter().filter(|p| builtin_on.iter().any(|b| b == *p)).map(|s| (*s).to_string()).collect();
    for extra in s_or(d, "extra_plugins", "").split(',').map(str::trim).filter(|s| !s.is_empty()) {
        if !enabled.iter().any(|e| e == extra) {
            enabled.push(extra.to_string());
        }
    }

    let srv = &d["server"];
    let disp = &d["dispatcher"];
    let asr = &d["asr"];
    let voice = &d["voice"];

    Ok(json!({
        "config": {
            "server": {
                "name": s_or(srv, "name", "").trim(),
                "port": parse_int_field(&s_or(srv, "port", "8417"), "[server] port")?,
                "origin": s_or(srv, "origin", "").trim(),
                "adb": parse_int_field(&s_or(srv, "adb", "5590"), "[server] adb")?,
                "web": b_or(srv, "web", true),
            },
            "host": { "about": s_or(&d["host"], "about", "computer").trim() },
            "sessions": { "terminal": s_or(&d["sessions"], "terminal", "").trim() },
            "theme": merge_preserving_extra(&d["theme"], json!({
                "preset": s_or(&d["theme"], "preset", "catppuccin"),
                "mode": s_or(&d["theme"], "mode", "system"),
                "accent": s_or(&d["theme"], "accent", "").trim(),
                "primary": s_or(&d["theme"], "primary", "").trim(),
                "seed": s_or(&d["theme"], "seed", "").trim(),
                "name": s_or(&d["theme"], "name", "").trim(),
            })),
            "dispatcher": {
                "harness": s_or(disp, "harness", "").trim(),
                "model": s_or(disp, "model", "").trim(),
                "effort": s_or(disp, "effort", ""),
                "cwd": s_or(disp, "cwd", "~").trim(),
                "compact_window": parse_int_field(&s_or(disp, "compact_window", "400000"), "[dispatcher] compact_window")?,
            },
            "models": d["models"].clone(),
            "approvals": d["approvals"].clone(),
            "workers": { "harness": s_or(&d["workers"], "harness", "").trim() },
            "agents": Value::Object(agents),
            "plugins": { "enabled": enabled },
            "asr": {
                "mode": s_or(asr, "mode", "transcribe"),
                "google_model": s_or(asr, "google_model", "").trim(),
                "model": s_or(asr, "model", "").trim(),
                "fallback": s_or(asr, "fallback", "").trim(),
                "language": s_or(asr, "language", "en").trim(),
                "vocab_max": parse_int_field(&s_or(asr, "vocab_max", "100"), "[asr] vocab_max")?,
                "zdr": b_or(asr, "zdr", false),
                "sources": asr["sources"].clone(),
            },
            "voice": {
                "on": b_or(voice, "on", false),
                "engine": s_or(voice, "engine", "phonic"),
                "native_audio": b_or(voice, "native_audio", false),
                "voice": s_or(voice, "voice", "").trim(),
                "turn_taking": s_or(voice, "turn_taking", "eager"),
                "intelligence_level": s_or(voice, "intelligence_level", "standard"),
                "audio_speed": parse_float_field(&s_or(voice, "audio_speed", "1.0"), "[voice] audio_speed")?,
                "default_language": s_or(voice, "default_language", "en").trim(),
                "idle": parse_int_field(&s_or(voice, "idle", "300"), "[voice] idle")?,
                "google_tts_model": s_or(voice, "google_tts_model", "").trim(),
                "google_tts_voice": s_or(voice, "google_tts_voice", "").trim(),
                "google_tts_instructions": s_or(voice, "google_tts_instructions", "").trim(),
                "tts_model": s_or(voice, "tts_model", "").trim(),
                "tts_voice": s_or(voice, "tts_voice", "").trim(),
                "tts_instructions": s_or(voice, "tts_instructions", "").trim(),
                "heygen_voice": s_or(voice, "heygen_voice", "").trim(),
                "tts_fallback": b_or(voice, "tts_fallback", true),
            },
        }
    }))
}

/// Recursively filters a JSON config value for TOML serialization, dropping entries TOML
/// cannot represent or that the raw editor omits: nulls, empty strings, empty arrays, and
/// objects that become empty after filtering. Empty strings are dropped only as object field
/// values; empty strings inside arrays are preserved (e.g. `args: ["", "empty"]` round-trips).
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

/// Rewrites TOML datetimes deserialized into `serde_json::Value` (which serde represents as a
/// `{"$__toml_private_datetime": "..."}` single-key object) back into plain strings, matching the
/// previous hand-rolled `toml_value_to_json` datetime arm.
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

/// Converts the validated form draft to Raw TOML by serializing the payload `config` object
/// through `toml_edit`'s serde support (`ser::to_string_pretty`), which handles quoting of keys,
/// strings with `#`, arrays with commas, and nested `[section.sub]` tables correctly.
/// Empty strings/arrays and nulls are omitted via `filter_for_toml`, matching the previous
/// hand-rolled serializer; section order follows the payload (`server` .. `voice`), and
/// empty-gated sections (`sessions`, `workers`) drop out naturally when their fields are empty.
pub(crate) fn draft_to_toml(d: &Value) -> Result<String, String> {
    let payload = draft_to_payload(d)?;
    let filtered = filter_for_toml(&payload["config"]).unwrap_or(Value::Object(Map::new()));
    toml_edit::ser::to_string_pretty(&filtered).map_err(|e| e.to_string())
}

/// Parses Raw TOML back into a form draft by deserializing through `toml_edit`'s serde support
/// (`de::from_str`), which handles `#` inside quoted values, quoted keys with dots, quoted commas
/// in arrays, and all other TOML syntax correctly. Datetimes are normalized back to plain strings
/// via `fix_datetimes`, then merged over the fallback config (parsed wins for keys it defines).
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
    let existing = CONFIG_FIELD_INPUTS.with(|m| m.borrow().get(key).cloned());
    if let Some(inp) = existing {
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
                app.state.config_dirty = true;
                app.state.config_status_msg = None;
                cx.notify();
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
        let mut chip = div()
            .id(ElementId::Name(SharedString::from(format!("{id_prefix}-{idx}"))))
            .px(px(12.0))
            .py(px(6.0))
            .rounded(px(16.0))
            .bg(bg)
            .border_1()
            .border_color(border)
            .text_size(px(12.5))
            .font_weight(if selected { FontWeight::SEMIBOLD } else { FontWeight::MEDIUM })
            .text_color(fg)
            .cursor_pointer()
            .hover(move |s| s.bg(hover))
            .active(move |s| {
                let s = s.bg(press);
                if reduced { s } else { s.rounded(px(M3Shape::MD)) }
            })
            .on_click(cx.listener(move |app, _, _, cx| {
                cb(app, val_s.clone());
                app.state.config_dirty = true;
                app.state.config_status_msg = None;
                cx.notify();
            }))
            .child((*text).to_string());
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
                app.state.config_dirty = true;
                app.state.config_status_msg = None;
                cx.notify();
            },
        )))
}

fn render_section(
    app: &SeimeiApp,
    sec_id: &'static str,
    title: &'static str,
    build_body: impl FnOnce(&mut Context<SeimeiApp>) -> Div,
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
        box_el = box_el.child(div().px(px(14.0)).pb(px(14.0)).pt(px(2.0)).child(build_body(cx)));
    }
    box_el
}

pub fn render_server_config_sheet(app: &SeimeiApp, cx: &mut Context<SeimeiApp>) -> Div {
    let t = &app.theme;
    let resp = app.state.config_resp.as_ref();
    let saving = app.state.config_saving;
    let mode_raw = app.state.config_mode_raw;
    let current_toml = app.config_toml_input.read(cx).value();
    let raw_dirty = resp.is_some_and(|r| current_toml != r.toml);
    let is_dirty = app.state.config_dirty || raw_dirty;
    let pending_confirm = CONFIG_CONFIRM_ACTION.with(|c| *c.borrow());

    let config_path = resp.and_then(|r| r.meta["config_path"].as_str()).unwrap_or("");
    let redacted_count = resp
        .and_then(|r| {
            r.meta["redacted"].as_array().map(|a| a.len()).or_else(|| r.meta["redacted"].as_u64().map(|n| n as usize))
        })
        .unwrap_or(0);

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
        body =
            body.child(div().font(mono_font()).text_size(px(12.0)).text_color(t.text_3).child(config_path.to_string()));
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
        body = body.child(
            div()
                .w_full()
                .px(px(14.0))
                .py(px(10.0))
                .rounded(px(M3Shape::MD))
                .bg(bg)
                .text_size(px(13.0))
                .text_color(fg)
                .child(msg.clone()),
        );
    }

    if let Some(err) = &app.state.config_error {
        body = body.child(
            div()
                .w_full()
                .px(px(14.0))
                .py(px(10.0))
                .rounded(px(M3Shape::MD))
                .bg(t.error_container)
                .text_size(px(13.0))
                .text_color(t.on_error_container)
                .child(err.clone()),
        );
    }

    if let Some(act) = pending_confirm {
        let (prompt, confirm_lbl) = match act {
            PendingDiscardAction::Reload => ("Discard unsaved edits and reload from disk?", "Discard & reload"),
            PendingDiscardAction::Close => ("Discard unsaved edits to server config?", "Discard & close"),
        };
        body = body.child(
            div()
                .w_full()
                .px(px(14.0))
                .py(px(10.0))
                .rounded(px(M3Shape::MD))
                .bg(t.warn_container)
                .flex()
                .items_center()
                .justify_between()
                .gap(px(8.0))
                .child(div().flex_1().text_size(px(13.0)).text_color(t.on_warn_container).child(prompt))
                .child(
                    div()
                        .flex()
                        .gap(px(6.0))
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
            let d = &app.state.config_form_draft;
            let sections = div()
                .flex()
                .flex_col()
                .gap(px(8.0))
                // 1. Server & branding
                .child(render_section(
                    app,
                    "server",
                    "Server & branding",
                    |cx| {
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(10.0))
                            .child(render_text_field(
                                app,
                                "srv.name",
                                "Brand name",
                                "seimei",
                                s_str(&d["server"], "name", ""),
                                |app, v| {
                                    set_draft_path(&mut app.state.config_form_draft, &["server", "name"], json!(v))
                                },
                                cx,
                            ))
                            .child(render_text_field(
                                app,
                                "srv.port",
                                "Port",
                                "8417",
                                s_str(&d["server"], "port", "8417"),
                                |app, v| {
                                    set_draft_path(&mut app.state.config_form_draft, &["server", "port"], json!(v))
                                },
                                cx,
                            ))
                            .child(render_text_field(
                                app,
                                "srv.origin",
                                "Origin",
                                "https://...",
                                s_str(&d["server"], "origin", ""),
                                |app, v| {
                                    set_draft_path(&mut app.state.config_form_draft, &["server", "origin"], json!(v))
                                },
                                cx,
                            ))
                            .child(render_text_field(
                                app,
                                "srv.adb",
                                "Watch ADB port (0 to disable)",
                                "5590",
                                s_str(&d["server"], "adb", "5590"),
                                |app, v| set_draft_path(&mut app.state.config_form_draft, &["server", "adb"], json!(v)),
                                cx,
                            ))
                            .child(render_text_field(
                                app,
                                "host.about",
                                "Host description",
                                "computer",
                                s_str(&d["host"], "about", "computer"),
                                |app, v| set_draft_path(&mut app.state.config_form_draft, &["host", "about"], json!(v)),
                                cx,
                            ))
                            .child(render_text_field(
                                app,
                                "sess.terminal",
                                "Session terminal command",
                                "auto",
                                s_str(&d["sessions"], "terminal", ""),
                                |app, v| {
                                    set_draft_path(
                                        &mut app.state.config_form_draft,
                                        &["sessions", "terminal"],
                                        json!(v),
                                    )
                                },
                                cx,
                            ))
                            .child(render_toggle_field(
                                app,
                                "cfg-srv-web",
                                "Serve web & phone API",
                                b_or(&d["server"], "web", true),
                                |app, v| set_draft_path(&mut app.state.config_form_draft, &["server", "web"], json!(v)),
                                cx,
                            ))
                    },
                    cx,
                ))
                // 2. Theme (applies live)
                .child(render_section(
                    app,
                    "theme",
                    "Theme (applies live)",
                    |cx| {
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(10.0))
                            .child(render_choice_field(
                                app,
                                "cfg-th-preset",
                                "Preset",
                                s_str(&d["theme"], "preset", "catppuccin"),
                                &THEME_PRESETS,
                                |app, v| {
                                    set_draft_path(&mut app.state.config_form_draft, &["theme", "preset"], json!(v))
                                },
                                cx,
                            ))
                            .child(render_choice_field(
                                app,
                                "cfg-th-mode",
                                "Default mode",
                                s_str(&d["theme"], "mode", "system"),
                                &THEME_MODES,
                                |app, v| set_draft_path(&mut app.state.config_form_draft, &["theme", "mode"], json!(v)),
                                cx,
                            ))
                            .child(render_text_field(
                                app,
                                "th.accent",
                                "Accent (name or #RRGGBB)",
                                "mauve",
                                s_str(&d["theme"], "accent", ""),
                                |app, v| {
                                    set_draft_path(&mut app.state.config_form_draft, &["theme", "accent"], json!(v))
                                },
                                cx,
                            ))
                            .child(render_text_field(
                                app,
                                "th.primary",
                                "Primary hex (#RRGGBB)",
                                "#cba6f7",
                                s_str(&d["theme"], "primary", ""),
                                |app, v| {
                                    set_draft_path(&mut app.state.config_form_draft, &["theme", "primary"], json!(v))
                                },
                                cx,
                            ))
                            .child(render_text_field(
                                app,
                                "th.seed",
                                "Material You seed (#RRGGBB)",
                                "#6750a4",
                                s_str(&d["theme"], "seed", ""),
                                |app, v| set_draft_path(&mut app.state.config_form_draft, &["theme", "seed"], json!(v)),
                                cx,
                            ))
                            .child(render_text_field(
                                app,
                                "th.name",
                                "Custom theme name",
                                "Custom",
                                s_str(&d["theme"], "name", ""),
                                |app, v| set_draft_path(&mut app.state.config_form_draft, &["theme", "name"], json!(v)),
                                cx,
                            ))
                    },
                    cx,
                ))
                // 3. Dispatcher, models & permissions
                .child(render_section(
                    app,
                    "dispatcher",
                    "Dispatcher, models & permissions",
                    |cx| {
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(10.0))
                            .child(render_text_field(
                                app,
                                "disp.harness",
                                "Dispatcher harness",
                                "default or acp:<name>",
                                s_str(&d["dispatcher"], "harness", ""),
                                |app, v| {
                                    set_draft_path(
                                        &mut app.state.config_form_draft,
                                        &["dispatcher", "harness"],
                                        json!(v),
                                    )
                                },
                                cx,
                            ))
                            .child(render_text_field(
                                app,
                                "disp.model",
                                "Dispatcher model",
                                "uses work model",
                                s_str(&d["dispatcher"], "model", ""),
                                |app, v| {
                                    set_draft_path(&mut app.state.config_form_draft, &["dispatcher", "model"], json!(v))
                                },
                                cx,
                            ))
                            .child(render_choice_field(
                                app,
                                "cfg-disp-effort",
                                "Reasoning effort",
                                s_str(&d["dispatcher"], "effort", ""),
                                &EFFORTS,
                                |app, v| {
                                    set_draft_path(
                                        &mut app.state.config_form_draft,
                                        &["dispatcher", "effort"],
                                        json!(v),
                                    )
                                },
                                cx,
                            ))
                            .child(render_text_field(
                                app,
                                "disp.cwd",
                                "Working directory",
                                "~",
                                s_str(&d["dispatcher"], "cwd", "~"),
                                |app, v| {
                                    set_draft_path(&mut app.state.config_form_draft, &["dispatcher", "cwd"], json!(v))
                                },
                                cx,
                            ))
                            .child(render_text_field(
                                app,
                                "disp.compact",
                                "Compact window (tokens)",
                                "400000",
                                s_str(&d["dispatcher"], "compact_window", "400000"),
                                |app, v| {
                                    set_draft_path(
                                        &mut app.state.config_form_draft,
                                        &["dispatcher", "compact_window"],
                                        json!(v),
                                    )
                                },
                                cx,
                            ))
                            .child(render_choice_field(
                                app,
                                "cfg-mod-work",
                                "Work model",
                                s_str(&d["models"], "work", "opus"),
                                &MODEL_TIERS,
                                |app, v| {
                                    set_draft_path(&mut app.state.config_form_draft, &["models", "work"], json!(v))
                                },
                                cx,
                            ))
                            .child(render_choice_field(
                                app,
                                "cfg-mod-routine",
                                "Routine model",
                                s_str(&d["models"], "routine", "sonnet"),
                                &MODEL_TIERS,
                                |app, v| {
                                    set_draft_path(&mut app.state.config_form_draft, &["models", "routine"], json!(v))
                                },
                                cx,
                            ))
                            .child(render_choice_field(
                                app,
                                "cfg-mod-quick",
                                "Quick model",
                                s_str(&d["models"], "quick", "haiku"),
                                &MODEL_TIERS,
                                |app, v| {
                                    set_draft_path(&mut app.state.config_form_draft, &["models", "quick"], json!(v))
                                },
                                cx,
                            ))
                            .child(render_choice_field(
                                app,
                                "cfg-mod-ctx",
                                "Max context",
                                s_str(&d["models"], "context", "1m"),
                                &CONTEXT_SIZES,
                                |app, v| {
                                    set_draft_path(&mut app.state.config_form_draft, &["models", "context"], json!(v))
                                },
                                cx,
                            ))
                            .child(render_choice_field(
                                app,
                                "cfg-appr-disp",
                                "Dispatcher approvals",
                                s_str(&d["approvals"], "dispatcher", "default"),
                                &PERM_MODES,
                                |app, v| {
                                    set_draft_path(
                                        &mut app.state.config_form_draft,
                                        &["approvals", "dispatcher"],
                                        json!(v),
                                    )
                                },
                                cx,
                            ))
                            .child(render_choice_field(
                                app,
                                "cfg-appr-shiki",
                                "Shikigami ceiling",
                                s_str(&d["approvals"], "shikigami", "default"),
                                &PERM_MODES,
                                |app, v| {
                                    set_draft_path(
                                        &mut app.state.config_form_draft,
                                        &["approvals", "shikigami"],
                                        json!(v),
                                    )
                                },
                                cx,
                            ))
                    },
                    cx,
                ))
                // 4. Agents & workers (dynamic [agents.*] cards)
                .child(render_section(
                    app,
                    "agents",
                    "Agents & workers",
                    |cx| {
                        let mut box_el = div().flex().flex_col().gap(px(10.0)).child(render_text_field(
                            app,
                            "workers.harness",
                            "Default worker harness",
                            "default or acp:<name>",
                            s_str(&d["workers"], "harness", ""),
                            |app, v| {
                                set_draft_path(&mut app.state.config_form_draft, &["workers", "harness"], json!(v))
                            },
                            cx,
                        ));
                        let agents = d["agents"].as_array().map(Vec::as_slice).unwrap_or(&[]);
                        for (idx, a) in agents.iter().enumerate() {
                            let title = s_str(a, "name", "");
                            let card_title =
                                if title.trim().is_empty() { "New agent".to_string() } else { title.to_string() };
                            let card = div()
                                .w_full()
                                .p(px(12.0))
                                .rounded(px(M3Shape::MD))
                                .bg(t.container)
                                .border_1()
                                .border_color(t.outline_variant)
                                .flex()
                                .flex_col()
                                .gap(px(8.0))
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .justify_between()
                                        .child(
                                            div()
                                                .text_size(px(14.0))
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_color(t.text)
                                                .child(card_title),
                                        )
                                        .child(
                                            text_btn(
                                                ElementId::Name(SharedString::from(format!("cfg-ag-rm-{idx}"))),
                                                "Remove",
                                                true,
                                                t,
                                            )
                                            .h(px(32.0))
                                            .on_click(cx.listener(
                                                move |app, _, _, cx| {
                                                    if let Some(arr) =
                                                        app.state.config_form_draft["agents"].as_array_mut()
                                                        && idx < arr.len()
                                                    {
                                                        arr.remove(idx);
                                                        app.state.config_dirty = true;
                                                        app.state.config_status_msg = None;
                                                        clear_form_input_cache();
                                                        cx.notify();
                                                    }
                                                },
                                            )),
                                        ),
                                )
                                .child(render_text_field(
                                    app,
                                    &format!("ag.{idx}.name"),
                                    "Name",
                                    "agent",
                                    s_str(a, "name", ""),
                                    move |app, v| {
                                        if let Some(slot) = app.state.config_form_draft["agents"].get_mut(idx) {
                                            slot["name"] = json!(v);
                                        }
                                    },
                                    cx,
                                ))
                                .child(render_text_field(
                                    app,
                                    &format!("ag.{idx}.cmd"),
                                    "Command",
                                    "dsh",
                                    s_str(a, "command", ""),
                                    move |app, v| {
                                        if let Some(slot) = app.state.config_form_draft["agents"].get_mut(idx) {
                                            slot["command"] = json!(v);
                                        }
                                    },
                                    cx,
                                ))
                                .child(render_text_field(
                                    app,
                                    &format!("ag.{idx}.args"),
                                    "Arguments (space-separated)",
                                    "--profile acp",
                                    s_str(a, "args", ""),
                                    move |app, v| {
                                        if let Some(slot) = app.state.config_form_draft["agents"].get_mut(idx) {
                                            slot["args"] = json!(v);
                                        }
                                    },
                                    cx,
                                ))
                                .child(render_choice_field(
                                    app,
                                    &format!("cfg-ag-proto-{idx}"),
                                    "Protocol",
                                    s_str(a, "protocol", "acp"),
                                    &PROTOCOLS,
                                    move |app, v| {
                                        if let Some(slot) = app.state.config_form_draft["agents"].get_mut(idx) {
                                            slot["protocol"] = json!(v);
                                        }
                                    },
                                    cx,
                                ))
                                .child(render_text_field(
                                    app,
                                    &format!("ag.{idx}.model"),
                                    "Default model",
                                    "",
                                    s_str(a, "model", ""),
                                    move |app, v| {
                                        if let Some(slot) = app.state.config_form_draft["agents"].get_mut(idx) {
                                            slot["model"] = json!(v);
                                        }
                                    },
                                    cx,
                                ))
                                .child(render_text_field(
                                    app,
                                    &format!("ag.{idx}.models"),
                                    "Models (comma-separated)",
                                    "",
                                    s_str(a, "models", ""),
                                    move |app, v| {
                                        if let Some(slot) = app.state.config_form_draft["agents"].get_mut(idx) {
                                            slot["models"] = json!(v);
                                        }
                                    },
                                    cx,
                                ));
                            box_el = box_el.child(card);
                        }
                        box_el.child(tonal_pill("cfg-ag-add", "Add agent", t).h(px(38.0)).self_start().on_click(
                            cx.listener(|app, _, _, cx| {
                                if !app.state.config_form_draft["agents"].is_array() {
                                    app.state.config_form_draft["agents"] = json!([]);
                                }
                                if let Some(arr) = app.state.config_form_draft["agents"].as_array_mut() {
                                    arr.push(json!({
                                        "name": "",
                                        "command": "",
                                        "args": "",
                                        "protocol": "acp",
                                        "model": "",
                                        "models": "",
                                    }));
                                }
                                app.state.config_open_sections.insert("agents".into());
                                app.state.config_dirty = true;
                                app.state.config_status_msg = None;
                                cx.notify();
                            }),
                        ))
                    },
                    cx,
                ))
                // 5. Plugins
                .child(render_section(
                    app,
                    "plugins",
                    "Plugins",
                    |cx| {
                        let enabled_arr = d["plugins_builtin"].as_array().map(Vec::as_slice).unwrap_or(&[]);
                        let mut chips = div().w_full().flex().flex_wrap().gap(px(6.0));
                        for p in BUILTIN_PLUGINS {
                            let on = enabled_arr.iter().any(|x| x.as_str() == Some(p));
                            let bg = if on { t.primary_container } else { t.surface_lowest };
                            let fg = if on { t.on_primary_container } else { t.text_2 };
                            let border = if on { t.primary } else { t.outline_variant };
                            chips = chips.child(
                                div()
                                    .id(ElementId::Name(SharedString::from(format!("cfg-plug-{p}"))))
                                    .px(px(12.0))
                                    .py(px(6.0))
                                    .rounded_full()
                                    .bg(bg)
                                    .border_1()
                                    .border_color(border)
                                    .text_size(px(12.5))
                                    .font_weight(if on { FontWeight::SEMIBOLD } else { FontWeight::MEDIUM })
                                    .text_color(fg)
                                    .cursor_pointer()
                                    .on_click(cx.listener(move |app, _, _, cx| {
                                        if !app.state.config_form_draft["plugins_builtin"].is_array() {
                                            app.state.config_form_draft["plugins_builtin"] = json!([]);
                                        }
                                        if let Some(arr) = app.state.config_form_draft["plugins_builtin"].as_array_mut()
                                        {
                                            if let Some(pos) = arr.iter().position(|v| v.as_str() == Some(p)) {
                                                arr.remove(pos);
                                            } else {
                                                arr.push(json!(p));
                                            }
                                        }
                                        app.state.config_dirty = true;
                                        app.state.config_status_msg = None;
                                        cx.notify();
                                    }))
                                    .child(p),
                            );
                        }
                        div().flex().flex_col().gap(px(10.0)).child(chips).child(render_text_field(
                            app,
                            "plugins.extra",
                            "Extra external plugins (comma-separated)",
                            "",
                            s_str(d, "extra_plugins", ""),
                            |app, v| set_draft_path(&mut app.state.config_form_draft, &["extra_plugins"], json!(v)),
                            cx,
                        ))
                    },
                    cx,
                ))
                // 6. Dictation & Voice
                .child(render_section(
                    app,
                    "asr_voice",
                    "Dictation & Voice",
                    |cx| {
                        let asr = &d["asr"];
                        let src = &asr["sources"];
                        let voice = &d["voice"];
                        let mut sec = div()
                            .flex()
                            .flex_col()
                            .gap(px(10.0))
                            .child(
                                div()
                                    .text_size(px(13.0))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(t.text_2)
                                    .child("Dictation"),
                            )
                            .child(render_choice_field(
                                app,
                                "cfg-asr-mode",
                                "Mic mode",
                                s_str(asr, "mode", "transcribe"),
                                &ASR_MODES,
                                |app, v| set_draft_path(&mut app.state.config_form_draft, &["asr", "mode"], json!(v)),
                                cx,
                            ))
                            .child(render_text_field(
                                app,
                                "asr.gmodel",
                                "Google live model",
                                "",
                                s_str(asr, "google_model", ""),
                                |app, v| {
                                    set_draft_path(&mut app.state.config_form_draft, &["asr", "google_model"], json!(v))
                                },
                                cx,
                            ))
                            .child(render_text_field(
                                app,
                                "asr.model",
                                "Transcription model",
                                "",
                                s_str(asr, "model", ""),
                                |app, v| set_draft_path(&mut app.state.config_form_draft, &["asr", "model"], json!(v)),
                                cx,
                            ))
                            .child(render_text_field(
                                app,
                                "asr.fallback",
                                "Fallback model",
                                "",
                                s_str(asr, "fallback", ""),
                                |app, v| {
                                    set_draft_path(&mut app.state.config_form_draft, &["asr", "fallback"], json!(v))
                                },
                                cx,
                            ))
                            .child(render_text_field(
                                app,
                                "asr.lang",
                                "Language",
                                "en",
                                s_str(asr, "language", "en"),
                                |app, v| {
                                    set_draft_path(&mut app.state.config_form_draft, &["asr", "language"], json!(v))
                                },
                                cx,
                            ))
                            .child(render_text_field(
                                app,
                                "asr.vocab",
                                "Vocabulary limit (0-1000)",
                                "100",
                                s_str(asr, "vocab_max", "100"),
                                |app, v| {
                                    set_draft_path(&mut app.state.config_form_draft, &["asr", "vocab_max"], json!(v))
                                },
                                cx,
                            ))
                            .child(render_toggle_field(
                                app,
                                "cfg-asr-zdr",
                                "Zero-data-retention providers only",
                                b_or(asr, "zdr", false),
                                |app, v| set_draft_path(&mut app.state.config_form_draft, &["asr", "zdr"], json!(v)),
                                cx,
                            ));
                        for (id, label, key) in ASR_SOURCE_FIELDS {
                            sec = sec.child(render_toggle_field(
                                app,
                                id,
                                label,
                                b_or(src, key, true),
                                move |app, v| {
                                    set_draft_path(&mut app.state.config_form_draft, &["asr", "sources", key], json!(v))
                                },
                                cx,
                            ));
                        }
                        sec.child(
                            div()
                                .mt(px(6.0))
                                .text_size(px(13.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(t.text_2)
                                .child("Voice calls"),
                        )
                        .child(render_toggle_field(
                            app,
                            "cfg-voice-on",
                            "Enable voice mode",
                            b_or(voice, "on", false),
                            |app, v| set_draft_path(&mut app.state.config_form_draft, &["voice", "on"], json!(v)),
                            cx,
                        ))
                        .child(render_choice_field(
                            app,
                            "cfg-voice-eng",
                            "Engine",
                            s_str(voice, "engine", "phonic"),
                            &VOICE_ENGINES,
                            |app, v| set_draft_path(&mut app.state.config_form_draft, &["voice", "engine"], json!(v)),
                            cx,
                        ))
                        .child(render_toggle_field(
                            app,
                            "cfg-voice-native",
                            "Native audio (zero ASR)",
                            b_or(voice, "native_audio", false),
                            |app, v| {
                                set_draft_path(&mut app.state.config_form_draft, &["voice", "native_audio"], json!(v))
                            },
                            cx,
                        ))
                        .child(render_text_field(
                            app,
                            "voice.voice",
                            "Voice ID",
                            "",
                            s_str(voice, "voice", ""),
                            |app, v| set_draft_path(&mut app.state.config_form_draft, &["voice", "voice"], json!(v)),
                            cx,
                        ))
                        .child(render_choice_field(
                            app,
                            "cfg-voice-turn",
                            "Turn taking",
                            s_str(voice, "turn_taking", "eager"),
                            &TURN_TAKING,
                            |app, v| {
                                set_draft_path(&mut app.state.config_form_draft, &["voice", "turn_taking"], json!(v))
                            },
                            cx,
                        ))
                        .child(render_choice_field(
                            app,
                            "cfg-voice-intel",
                            "Intelligence",
                            s_str(voice, "intelligence_level", "standard"),
                            &INTELLIGENCE,
                            |app, v| {
                                set_draft_path(
                                    &mut app.state.config_form_draft,
                                    &["voice", "intelligence_level"],
                                    json!(v),
                                )
                            },
                            cx,
                        ))
                        .child(render_text_field(
                            app,
                            "voice.speed",
                            "Audio speed (0.5-1.5)",
                            "1.0",
                            s_str(voice, "audio_speed", "1.0"),
                            |app, v| {
                                set_draft_path(&mut app.state.config_form_draft, &["voice", "audio_speed"], json!(v))
                            },
                            cx,
                        ))
                        .child(render_text_field(
                            app,
                            "voice.lang",
                            "Default language",
                            "en",
                            s_str(voice, "default_language", "en"),
                            |app, v| {
                                set_draft_path(
                                    &mut app.state.config_form_draft,
                                    &["voice", "default_language"],
                                    json!(v),
                                )
                            },
                            cx,
                        ))
                        .child(render_text_field(
                            app,
                            "voice.idle",
                            "Idle timeout (s)",
                            "300",
                            s_str(voice, "idle", "300"),
                            |app, v| set_draft_path(&mut app.state.config_form_draft, &["voice", "idle"], json!(v)),
                            cx,
                        ))
                        .child(render_toggle_field(
                            app,
                            "cfg-voice-fb",
                            "TTS fallback on OpenRouter",
                            b_or(voice, "tts_fallback", true),
                            |app, v| {
                                set_draft_path(&mut app.state.config_form_draft, &["voice", "tts_fallback"], json!(v))
                            },
                            cx,
                        ))
                    },
                    cx,
                ));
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
                let raw_mod =
                    app.state.config_resp.as_ref().is_some_and(|r| app.config_toml_input.read(cx).value() != r.toml);
                if app.state.config_dirty || raw_mod {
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

    let actions = div().flex().items_center().justify_end().gap(px(8.0)).child(reload_btn).child(save_btn);
    body = body.child(actions);

    modal_sheet(
        "sec-sheet-scrim",
        720.0,
        t,
        cx.listener(|app, _, _, cx| {
            let raw_mod =
                app.state.config_resp.as_ref().is_some_and(|r| app.config_toml_input.read(cx).value() != r.toml);
            if app.state.config_dirty || raw_mod {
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
            "plugins": { "enabled": ["desktop", "watch", "custom-plug"] },
            "agents": { "codex": { "command": "codex", "args": ["--fast"], "protocol": "codex", "models": ["o3", "o4"] } },
            "voice": { "on": true, "audio_speed": 1.15, "idle": 120 }
        });
        let draft = make_form_draft(&cfg);
        assert_eq!(draft["server"]["name"], "kuro");
        assert_eq!(draft["extra_plugins"], "custom-plug");
        assert_eq!(draft["agents"].as_array().unwrap().len(), 1);

        let payload = draft_to_payload(&draft).expect("valid payload");
        assert_eq!(payload["config"]["server"]["port"], 8417);
        assert_eq!(payload["config"]["plugins"]["enabled"], json!(["desktop", "watch", "custom-plug"]));
        assert_eq!(payload["config"]["agents"]["codex"]["args"], json!(["--fast"]));
        assert_eq!(payload["config"]["agents"]["codex"]["models"], json!(["o3", "o4"]));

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
        // `#` inside quoted values must not be stripped as comments.
        let cfg = json!({
            "theme": { "preset": "catppuccin", "primary": "#cba6f7", "accent": "#89b4fa" },
        });
        let draft = make_form_draft(&cfg);
        let toml_text = draft_to_toml(&draft).expect("draft_to_toml");
        // The hex color must appear quoted in the TOML output.
        assert!(toml_text.contains("\"#cba6f7\""), "TOML output: {toml_text}");

        let parsed = toml_to_draft(&toml_text, &cfg);
        assert_eq!(parsed["theme"]["primary"], "#cba6f7");
        assert_eq!(parsed["theme"]["accent"], "#89b4fa");
    }

    #[test]
    fn toml_roundtrip_preserves_args_with_spaces() {
        // agent args with spaces must round-trip losslessly.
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

        // Also verify TOML round-trip.
        let toml_text = draft_to_toml(&draft).expect("draft_to_toml");
        let parsed = toml_to_draft(&toml_text, &cfg);
        let payload2 = draft_to_payload(&parsed).expect("valid payload after round-trip");
        assert_eq!(
            payload2["config"]["agents"]["myagent"]["args"],
            json!(["--name", "two words", "--flag", "value with \"quotes\""])
        );
    }

    #[test]
    fn toml_roundtrip_preserves_supported_server_keys() {
        // form->raw serialization must not delete supported keys like
        // models.fable, approvals.deny_paths, theme.dark/light, plugin/asr fields.
        let cfg = json!({
            "models": { "work": "opus", "routine": "sonnet", "quick": "haiku", "fable": "fable-1", "context": "1m" },
            "approvals": { "dispatcher": "default", "deny_paths": ["/etc", "/root"] },
            "theme": { "preset": "nord", "dark": { "primary": "#88c0d0" }, "light": { "primary": "#5e81ac" } },
            "asr": { "mode": "transcribe", "language": "en", "google_model": "latest_long" },
        });
        let draft = make_form_draft(&cfg);

        // Verify extra keys are preserved in the draft itself.
        assert_eq!(draft["models"]["fable"], "fable-1", "draft must preserve models.fable");
        assert_eq!(
            draft["approvals"]["deny_paths"],
            json!(["/etc", "/root"]),
            "draft must preserve approvals.deny_paths"
        );
        assert_eq!(draft["theme"]["dark"]["primary"], "#88c0d0", "draft must preserve theme.dark.primary");
        assert_eq!(draft["theme"]["light"]["primary"], "#5e81ac", "draft must preserve theme.light.primary");

        let toml_text = draft_to_toml(&draft).expect("draft_to_toml");
        let parsed = toml_to_draft(&toml_text, &cfg);
        let payload = draft_to_payload(&parsed).expect("valid payload");

        // These keys should survive the full round-trip (form -> toml -> form -> payload).
        assert_eq!(payload["config"]["models"]["work"], "opus");
        assert_eq!(payload["config"]["models"]["fable"], "fable-1", "payload must preserve models.fable");
        assert_eq!(payload["config"]["approvals"]["dispatcher"], "default");
        assert_eq!(
            payload["config"]["approvals"]["deny_paths"],
            json!(["/etc", "/root"]),
            "payload must preserve approvals.deny_paths"
        );
        assert_eq!(payload["config"]["theme"]["preset"], "nord");
        assert_eq!(
            payload["config"]["theme"]["dark"]["primary"], "#88c0d0",
            "payload must preserve theme.dark.primary"
        );
        assert_eq!(
            payload["config"]["theme"]["light"]["primary"], "#5e81ac",
            "payload must preserve theme.light.primary"
        );
        assert_eq!(payload["config"]["asr"]["mode"], "transcribe");
        assert_eq!(payload["config"]["asr"]["language"], "en");
        assert_eq!(payload["config"]["asr"]["google_model"], "latest_long");
    }

    #[test]
    fn toml_roundtrip_handles_quoted_keys_and_commas() {
        // unquoted agent names, quoted commas in arrays, dots inside quoted
        // key segments must all round-trip via real TOML serialization.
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
enabled = ["desktop", "my,plugin", "watch"]
"##;
        let fallback = json!({});
        let draft = toml_to_draft(toml_input, &fallback);

        // The `#` in the hex color must be preserved.
        assert_eq!(draft["theme"]["primary"], "#cba6f7");
        // Agent name with dot must be parsed correctly.
        let agents = draft["agents"].as_array().unwrap();
        assert!(!agents.is_empty(), "agents: {draft}");

        // Round-trip back to TOML and re-parse.
        let toml_text = draft_to_toml(&draft).expect("draft_to_toml");
        let parsed2 = toml_to_draft(&toml_text, &fallback);
        assert_eq!(parsed2["theme"]["primary"], "#cba6f7");
        assert_eq!(parsed2["server"]["name"], "test server");
    }

    #[test]
    fn shell_args_roundtrip_lossless() {
        // Unit test for the shell-quote/parse helpers used for agent args.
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
}
