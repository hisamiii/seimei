//! Append-only topic-triggered micro-injection loaded from `<state_dir>/triggers.toml` (hot-reloaded by mtime).
//! Matched cues are appended to the incoming user message with per-compaction-epoch cooldown so prefix caches stay intact.

use std::collections::HashSet;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

use serde::Deserialize;

pub const MAX_TRIGGERS: usize = 3;
/// Conservative ~250-token cap (about 4 chars per token).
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
    stamp: Option<(u64, i64, i64, u64)>,
    triggers: Vec<Trigger>,
}

impl TriggerCache {
    pub fn new() -> TriggerCache {
        TriggerCache::default()
    }

    pub fn load(&mut self, path: &Path) -> &[Trigger] {
        let meta = match std::fs::metadata(path) {
            Ok(m) => m,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                self.path = Some(path.to_path_buf());
                self.stamp = None;
                self.triggers.clear();
                return &self.triggers;
            }
            Err(e) => {
                eprintln!("seimei: triggers: {}: {e}", path.display());
                return &self.triggers;
            }
        };
        let stamp = (meta.ino(), meta.mtime(), meta.mtime_nsec(), meta.len());
        if self.path.as_deref() == Some(path) && self.stamp == Some(stamp) {
            return &self.triggers;
        }
        let raw = match std::fs::read_to_string(path) {
            Ok(s) => s,
            Err(e) => {
                eprintln!("seimei: triggers: read {}: {e}", path.display());
                return &self.triggers;
            }
        };
        self.path = Some(path.to_path_buf());
        self.stamp = Some(stamp);
        match toml::from_str::<TriggerFile>(&raw) {
            Ok(f) => self.triggers = f.trigger,
            Err(e) => {
                // Keep the last valid triggers on a syntax typo so one bad edit does not silence all cues.
                eprintln!("seimei: triggers: parse {}: {e}", path.display());
            }
        }
        &self.triggers
    }

    /// Match incoming user text against hot-reloaded triggers and format an append-only cue block.
    pub fn match_block(&mut self, state_dir: &Path, text: &str, fired: &mut HashSet<String>) -> Option<String> {
        let triggers = self.load(&state_dir.join("triggers.toml"));
        format_matches(triggers, text, fired)
    }
}

fn is_word_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_'
}

fn matches_keyword(hay_low: &[u8], kw_low: &[u8]) -> bool {
    if kw_low.is_empty() || kw_low.len() > hay_low.len() {
        return false;
    }
    let need_left = is_word_byte(kw_low[0]);
    let need_right = is_word_byte(kw_low[kw_low.len() - 1]);
    let mut start = 0;
    while start + kw_low.len() <= hay_low.len() {
        let Some(rel) = memchr::memchr(kw_low[0], &hay_low[start..hay_low.len() - kw_low.len() + 1]) else {
            return false;
        };
        let pos = start + rel;
        let end = pos + kw_low.len();
        if &hay_low[pos..end] == kw_low {
            let left_ok = !need_left || pos == 0 || !is_word_byte(hay_low[pos - 1]);
            let right_ok = !need_right || end == hay_low.len() || !is_word_byte(hay_low[end]);
            if left_ok && right_ok {
                return true;
            }
        }
        start = pos + 1;
    }
    false
}

fn trigger_matches(trigger: &Trigger, hay_low: &[u8]) -> bool {
    trigger.keywords.iter().any(|kw| {
        let k = kw.trim().to_ascii_lowercase();
        !k.is_empty() && matches_keyword(hay_low, k.as_bytes())
    })
}

fn render_line(trigger: &Trigger) -> String {
    let body = trigger.text.trim();
    let missing = trigger
        .path
        .as_deref()
        .map(str::trim)
        .filter(|p| !p.is_empty() && std::fs::metadata(crate::paths::expand(p)).is_err())
        .map(|p| format!("[MISSING: {p}] "));
    format!("- [{}] {}{}", trigger.id, missing.unwrap_or_default(), body)
}

pub fn format_matches(triggers: &[Trigger], text: &str, fired: &mut HashSet<String>) -> Option<String> {
    if triggers.is_empty() || text.trim().is_empty() {
        return None;
    }
    let hay_low = text.to_ascii_lowercase();
    let hay_bytes = hay_low.as_bytes();
    let header = "[seimei] topic cues:";
    let mut lines: Vec<String> = vec![];
    let mut used_chars = header.chars().count();

    for t in triggers {
        if lines.len() >= MAX_TRIGGERS {
            break;
        }
        if t.id.trim().is_empty() || t.text.trim().is_empty() || fired.contains(&t.id) {
            continue;
        }
        if !trigger_matches(t, hay_bytes) {
            continue;
        }
        let line = render_line(t);
        let line_chars = line.chars().count() + 1;
        if !lines.is_empty() && used_chars + line_chars > MAX_CHARS {
            break;
        }
        let clipped = if used_chars + line_chars > MAX_CHARS {
            let room = MAX_CHARS.saturating_sub(used_chars + 5);
            let mut s: String = line.chars().take(room).collect();
            s.push_str("...");
            s
        } else {
            line
        };
        used_chars += clipped.chars().count() + 1;
        lines.push(clipped);
        fired.insert(t.id.clone());
    }

    (!lines.is_empty()).then(|| format!("{header}\n{}", lines.join("\n")))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mk(id: &str, keywords: &[&str], path: Option<&str>, text: &str) -> Trigger {
        Trigger {
            id: id.into(),
            keywords: keywords.iter().map(|s| s.to_string()).collect(),
            path: path.map(str::to_string),
            text: text.into(),
        }
    }

    #[test]
    fn word_boundary_cooldown_and_missing_path() {
        let missing = "/nonexistent/seimei-trigger-check-xyz";
        let triggers = vec![
            mk("a", &["vibe", "/tmp"], Some(missing), "check vibe rules"),
            mk("b", &["eigen eval"], None, "use real suite"),
            mk("c", &["g4"], None, "g4 note"),
            mk("d", &["nvme"], None, "nvme note"),
        ];
        let mut fired = HashSet::new();

        // Substring inside a larger word must not match.
        assert!(format_matches(&triggers, "survive vibrant fig4", &mut fired).is_none());

        // Word-boundary match fires and flags missing path.
        let hit = format_matches(&triggers, "check vibe and eigen eval", &mut fired).unwrap();
        assert!(hit.contains("[a] [MISSING: /nonexistent/seimei-trigger-check-xyz] check vibe rules"), "{hit}");
        assert!(hit.contains("[b] use real suite"), "{hit}");

        // Cooldown prevents re-firing in the same epoch.
        assert!(format_matches(&triggers, "vibe again", &mut fired).is_none());

        // Resetting the epoch allows firing again.
        fired.clear();
        let slash = format_matches(&triggers, "check /tmp usage", &mut fired).unwrap();
        assert!(slash.contains("[a]"), "{slash}");
    }

    #[test]
    fn enforces_max_triggers_and_char_budget() {
        let long = "x".repeat(450);
        let triggers = vec![
            mk("t1", &["k1"], None, &long),
            mk("t2", &["k2"], None, &long),
            mk("t3", &["k3"], None, &long),
            mk("t4", &["k4"], None, "short"),
        ];
        let mut fired = HashSet::new();
        let out = format_matches(&triggers, "k1 k2 k3 k4", &mut fired).unwrap();
        assert!(out.chars().count() <= MAX_CHARS, "len={} > {MAX_CHARS}", out.chars().count());
        assert_eq!(fired.len(), 2, "char budget should cap before third 450-char cue");

        let short_triggers = vec![
            mk("s1", &["s1"], None, "one"),
            mk("s2", &["s2"], None, "two"),
            mk("s3", &["s3"], None, "three"),
            mk("s4", &["s4"], None, "four"),
        ];
        let mut fired2 = HashSet::new();
        let out2 = format_matches(&short_triggers, "s1 s2 s3 s4", &mut fired2).unwrap();
        assert_eq!(fired2.len(), MAX_TRIGGERS);
        assert!(out2.contains("[s1]") && out2.contains("[s3]") && !out2.contains("[s4]"), "{out2}");
    }

    #[test]
    fn hot_reloads_on_file_change() {
        let dir = std::env::temp_dir().join(format!("seimei-triggers-{}", crate::util::uuid4()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("triggers.toml");
        std::fs::write(&path, "[[trigger]]\nid = \"one\"\nkeywords = [\"alpha\"]\ntext = \"first cue\"\n").unwrap();

        let mut cache = TriggerCache::new();
        let mut fired = HashSet::new();
        let first = cache.match_block(&dir, "alpha", &mut fired).unwrap();
        assert!(first.contains("first cue"), "{first}");

        std::thread::sleep(std::time::Duration::from_millis(20));
        std::fs::write(&path, "[[trigger]]\nid = \"two\"\nkeywords = [\"beta\"]\ntext = \"second cue\"\n").unwrap();
        let second = cache.match_block(&dir, "beta", &mut fired).unwrap();
        assert!(second.contains("second cue"), "{second}");

        // Invalid TOML keeps previously loaded triggers active instead of wiping them.
        std::thread::sleep(std::time::Duration::from_millis(20));
        std::fs::write(&path, "[[trigger]\nbroken = [").unwrap();
        fired.clear();
        let kept = cache.match_block(&dir, "beta", &mut fired).unwrap();
        assert!(kept.contains("second cue"), "parse error must preserve last valid triggers: {kept}");

        // Tilde paths expand before checking existence.
        let home_trigger = mk("h", &["homecheck"], Some("~"), "home exists");
        let mut fired3 = HashSet::new();
        let home_out = format_matches(&[home_trigger], "homecheck", &mut fired3).unwrap();
        assert!(!home_out.contains("[MISSING:"), "tilde path should expand: {home_out}");

        let _ = std::fs::remove_dir_all(&dir);
    }
}
