//! Hot-reloaded topic cues from `<state>/triggers.toml` with per-compaction-epoch cooldown.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use serde::Deserialize;

pub const MAX_TRIGGERS: usize = 3;
pub const MAX_CHARS: usize = 1000;

#[derive(Debug, Clone, Deserialize)]
struct TriggerFile {
    #[serde(default)]
    trigger: Vec<Trigger>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Trigger {
    pub id: String,
    #[serde(default)]
    pub keywords: Vec<String>,
    #[serde(default)]
    pub path: Option<String>,
    pub text: String,
}

#[derive(Default)]
pub struct TriggerCache {
    path: Option<PathBuf>,
    stamp: Option<(u64, u64, i64, i64)>,
    triggers: Vec<Trigger>,
}

impl TriggerCache {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn load(&mut self, path: &Path) -> &[Trigger] {
        let meta = match std::fs::metadata(path) {
            Ok(m) => m,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                (self.path, self.stamp) = (Some(path.into()), None);
                self.triggers.clear();
                return &self.triggers;
            }
            Err(e) => {
                eprintln!("seimei: triggers: {}: {e}", path.display());
                return &self.triggers;
            }
        };
        let stamp = crate::util::file_sig(&meta);
        if self.path.as_deref() == Some(path) && self.stamp == Some(stamp) {
            return &self.triggers;
        }
        let Ok(raw) =
            std::fs::read_to_string(path).map_err(|e| eprintln!("seimei: triggers: read {}: {e}", path.display()))
        else {
            return &self.triggers;
        };
        (self.path, self.stamp) = (Some(path.into()), Some(stamp));
        match toml::from_str::<TriggerFile>(&raw) {
            Ok(f) => self.triggers = f.trigger,
            Err(e) => eprintln!("seimei: triggers: parse {}: {e}", path.display()),
        }
        &self.triggers
    }

    pub fn match_block(&mut self, state_dir: &Path, text: &str, fired: &mut HashSet<String>) -> Option<String> {
        format_matches(self.load(&state_dir.join("triggers.toml")), text, fired)
    }
}

fn word_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_'
}

fn matches_kw(hay: &[u8], kw: &[u8]) -> bool {
    if kw.is_empty() || kw.len() > hay.len() {
        return false;
    }
    let (nl, nr, mut start) = (word_byte(kw[0]), word_byte(kw[kw.len() - 1]), 0);
    while start + kw.len() <= hay.len() {
        let Some(rel) = memchr::memchr(kw[0], &hay[start..hay.len() - kw.len() + 1]) else { return false };
        let (pos, end) = (start + rel, start + rel + kw.len());
        if &hay[pos..end] == kw
            && (!nl || pos == 0 || !word_byte(hay[pos - 1]))
            && (!nr || end == hay.len() || !word_byte(hay[end]))
        {
            return true;
        }
        start = pos + 1;
    }
    false
}

pub fn format_matches(triggers: &[Trigger], text: &str, fired: &mut HashSet<String>) -> Option<String> {
    if triggers.is_empty() || text.trim().is_empty() {
        return None;
    }
    let hay = text.to_ascii_lowercase();
    let header = "[seimei] topic cues:";
    let (mut lines, mut used) = (vec![], header.chars().count());
    for t in triggers {
        if lines.len() >= MAX_TRIGGERS {
            break;
        }
        if t.id.trim().is_empty() || t.text.trim().is_empty() || fired.contains(&t.id) {
            continue;
        }
        if !t.keywords.iter().any(|k| {
            let k = k.trim().to_ascii_lowercase();
            !k.is_empty() && matches_kw(hay.as_bytes(), k.as_bytes())
        }) {
            continue;
        }
        let missing = t
            .path
            .as_deref()
            .map(str::trim)
            .filter(|p| !p.is_empty() && std::fs::metadata(crate::paths::expand(p)).is_err())
            .map(|p| format!("[MISSING: {p}] "))
            .unwrap_or_default();
        let line = format!("- [{}] {missing}{}", t.id, t.text.trim());
        let lch = line.chars().count() + 1;
        if !lines.is_empty() && used + lch > MAX_CHARS {
            break;
        }
        let clipped = if used + lch > MAX_CHARS {
            format!("{}...", line.chars().take(MAX_CHARS.saturating_sub(used + 5)).collect::<String>())
        } else {
            line
        };
        used += clipped.chars().count() + 1;
        lines.push(clipped);
        fired.insert(t.id.clone());
    }
    (!lines.is_empty()).then(|| format!("{header}\n{}", lines.join("\n")))
}
