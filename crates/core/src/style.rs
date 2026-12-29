//! User writing style (`style.md`) cached by `(mtime, len)` and injected into prompts and periodic tool reminders.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{LazyLock, Mutex};
use std::time::SystemTime;

use serde_json::{Value, json};

use crate::util::chars;

pub const MAX: usize = 1000;
pub const EVERY: u64 = 10;

pub fn text(state: &Path) -> String {
    type StyleCache = HashMap<PathBuf, (Option<(SystemTime, u64)>, String)>;
    static CACHE: LazyLock<Mutex<StyleCache>> = LazyLock::new(Default::default);
    let path = state.join("style.md");
    let sig = std::fs::metadata(&path).ok().and_then(|m| Some((m.modified().ok()?, m.len())));
    if let Some((prev, val)) = CACHE.lock().unwrap().get(&path)
        && *prev == sig
    {
        return val.clone();
    }
    let raw = sig.and_then(|_| std::fs::read_to_string(&path).ok()).unwrap_or_default();
    let t = raw.trim();
    let val = if t.chars().count() > MAX {
        eprintln!("seimei: style.md is {} chars; only the first {MAX} are sent", t.chars().count());
        chars(t, MAX)
    } else {
        t.into()
    };
    let mut cache = CACHE.lock().unwrap();
    if cache.len() >= 16 {
        cache.clear();
    }
    cache.insert(path, (sig, val.clone()));
    val
}

pub fn with(text: &str, style: &str) -> String {
    if style.is_empty() { text.into() } else { format!("{text}\n\n[style]\n{style}") }
}

pub fn reminder(calls: u64, state: &Path) -> Value {
    if calls == 0 || !calls.is_multiple_of(EVERY) {
        return json!({});
    }
    let s = text(state);
    if s.is_empty() { json!({}) } else { crate::workers::harness::after_tool_context(&format!("[style]\n{s}")) }
}
