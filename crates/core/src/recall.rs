//! What the dispatcher must not lose to a compaction: the checklist its PreCompact hook hands the compactor, and the block seimei puts back on the first message after one (notes, open board items, running shikigami, the user's last words).
//! Compaction is lossy and the built-in re-attachment goes by recency, so the must-keep state comes back deterministically.

use std::collections::HashSet;
use std::path::Path;
use std::sync::LazyLock;

use chrono::{Local, NaiveDate};
use regex::Regex;
use serde_json::Value;

use crate::events::Event;
use crate::util::{chars, local_time, now};

/// The compaction hook prints this; the harness appends it to the compactor's instructions.
const CHECKLIST: &str = include_str!("checklist.md");
/// Compact core dispatcher rules and top MCP tool signatures re-injected after compaction so compaction never wipes them.
const CORE_RULES: &str = "\
## Core dispatcher rules
- Replies go to a phone: answer first, keep short, avoid wide tables, follow [style].
- Markers at start of a reply (removed, any order): `chat:` sends to chat, `trajectory:` keeps in trajectory, first line `re: <5-60 exact words>` quotes a user message.
- Delegate multi-step coding, research or >5 tool calls to a shikigami via mcp__seimei__summon (worktree for concurrent edits, ask user before >5 running). Answer opinion questions yourself.
- Worker reports already reach the user as cards: add only what the card lacks or what is next.
- Never paste secrets in chat: use mcp__seimei__secret and pass only the file path.
- Never stop, close, attach, delete or resume the user's own sessions without asking first.

## Top MCP tool signatures (mcp__seimei__*)
- summon(name*, task*, cwd*, model*, [effort, context, role=build|gate, worktree, task_id, project, mode, tools, harness, quiet, ephemeral, timeout_mins, handoff_from, confirmed])
- message(worker*, text*, [task_id, rotate])
- peek(worker*, [count=30, full=false])
- tasks(action*=list|add|update|done|remove|order|project, [id, ids, title, project, owner, state, worker, note, numbered, name, paused, color, q])
- send_file(path*, [caption])
- show_image(path*, [caption])
- workers([archived, metrics, worker])
- watch(action*=list|add|remove|after_restart, [trigger, target, title, body, level, key, reply, hours, repeat, note, bundle, every, session, message, id])
- recall(q*, [scope, limit])";
const RULES_MAX: usize = 8000;
const STATE_MAX: usize = 8000;
const ASSETS_MAX: usize = 4000;
const NOTES_MAX: usize = 8000;
const AGY_RECALL_HINT: &str = "note: compaction summary may drop unpromoted details; call mcp__seimei__recall(q) before claiming an asset/design does not exist.";
const USER_LAST: usize = 5;
/// The user's last messages together, chars (about 1.5k tokens).
const USER_MAX: usize = 6000;
const USER_ONE: usize = 2000;
/// Sections in state.md older than this many days get a concise stale-state hint.
pub const STATE_STALE_DAYS: i64 = 10;
static DATE_RE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\b(\d{4}-\d{2}-\d{2})\b").unwrap());

/// The dispatcher's own settings: the deny rules, and a compaction hook that prints the checklist, which no shikigami and none of the user's sessions get.
pub fn settings(path: &Path, deny: &[String]) -> String {
    let _ = std::fs::write(path, CHECKLIST);
    crate::workers::harness::settings(deny, Some(path))
}

fn clip(text: &str, n: usize, more: &str) -> String {
    if text.chars().count() <= n { text.into() } else { format!("{}\n[... {more}]", chars(text, n).trim_end()) }
}

fn heading_text(line: &str) -> Option<&str> {
    let trimmed = line.trim();
    let hashes = trimmed.bytes().take_while(|&b| b == b'#').count();
    if (1..=6).contains(&hashes) && trimmed.as_bytes().get(hashes).is_some_and(|b| b.is_ascii_whitespace()) {
        let rest = trimmed[hashes..].trim();
        (!rest.is_empty()).then_some(rest)
    } else {
        None
    }
}

fn section_label(heading: &str, date: &str) -> String {
    let stripped = heading
        .replace(&format!("({date})"), "")
        .replace(&format!("[{date}]"), "")
        .replace(date, "");
    stripped
        .trim()
        .trim_end_matches(['-', ':', '|', ','])
        .trim()
        .to_string()
}

/// Parses `state.md` sections carrying `YYYY-MM-DD` dates and returns `(section, date)` pairs older than `STATE_STALE_DAYS`.
pub fn stale_state_sections(text: &str, today: NaiveDate) -> Vec<(String, String)> {
    let mut out = vec![];
    let mut seen = HashSet::new();
    let mut pending: Option<String> = None;
    let mut record = |name: String, date_str: &str| {
        if name.is_empty() {
            return;
        }
        let Ok(date) = NaiveDate::parse_from_str(date_str, "%Y-%m-%d") else { return };
        if (today - date).num_days() > STATE_STALE_DAYS && seen.insert(name.clone()) {
            out.push((name, date_str.to_string()));
        }
    };
    for line in text.lines() {
        let trimmed = line.trim();
        if let Some(h) = heading_text(trimmed) {
            if let Some(m) = DATE_RE.find(h) {
                let d = m.as_str();
                record(section_label(h, d), d);
                pending = None;
            } else {
                pending = Some(h.to_string());
            }
            continue;
        }
        if trimmed.is_empty() {
            continue;
        }
        if let Some(name) = pending.take()
            && let Some(m) = DATE_RE.find(trimmed)
        {
            record(name, m.as_str());
        }
    }
    out
}

/// One concise stale-state hint line for `state.md` sections older than `STATE_STALE_DAYS`, or None.
pub fn stale_state_hint(text: &str, today: NaiveDate) -> Option<String> {
    let stale = stale_state_sections(text, today);
    if stale.is_empty() {
        return None;
    }
    let items: Vec<String> = stale.into_iter().map(|(name, d)| format!("{name} ({d})")).collect();
    Some(format!("stale state (>{STATE_STALE_DAYS}d): {}", items.join(", ")))
}

/// The user's last messages, verbatim, oldest first, within USER_MAX (the newest are kept).
fn user_lines(events: &[Event]) -> Vec<String> {
    let said: Vec<&Value> = events
        .iter()
        .map(|e| &**e)
        .filter(|e| e["type"] == "user" && e["text"].as_str().is_some_and(|t| !t.trim().is_empty()))
        .collect();
    let (mut out, mut size) = (vec![], 0);
    for e in said.iter().rev().take(USER_LAST) {
        let t = e["t"].as_f64().unwrap_or_else(now);
        let text = clip(e["text"].as_str().unwrap_or("").trim(), USER_ONE, "cut here");
        let line = format!("[{}] {text}", local_time(t, "%a %H:%M"));
        if !out.is_empty() && size + line.chars().count() > USER_MAX {
            break;
        }
        size += line.chars().count();
        out.push(line);
    }
    out.reverse();
    out
}

fn read_trimmed(path: &Path) -> String {
    std::fs::read(path).map(|b| String::from_utf8_lossy(&b).trim().to_string()).unwrap_or_default()
}

fn bounded_section(path: &Path, text: &str, cap: usize) -> (String, Option<String>) {
    let count = text.chars().count();
    if count <= cap {
        return (format!("## {}\n{text}", path.display()), None);
    }
    let dropped = count - cap;
    let warn = format!(
        "WARNING: {} overflow ({count} > {cap} chars, {dropped} clipped) - trim or archive it.",
        path.display()
    );
    let shown = clip(text, cap, &format!("OVERFLOW {count}/{cap} chars; {dropped} clipped in {}", path.display()));
    (format!("## {}\n{shown}\n{warn}", path.display()), Some(warn))
}

fn paused_items_from_disk(dir: &Path) -> Option<String> {
    let bytes = std::fs::read(dir.join("tasks.json")).ok()?;
    let val = serde_json::from_slice::<Value>(&bytes).ok()?;
    let mut held: Vec<&str> = vec![];
    if let Some(projects) = val["projects"].as_array() {
        for p in projects {
            if p["paused"].as_bool() == Some(true)
                && let Some(name) = p["name"].as_str()
            {
                held.push(name);
            }
        }
    }
    let mut items: Vec<String> = vec![];
    if let Some(tasks) = val["tasks"].as_array() {
        for t in tasks {
            if t["state"].as_str() == Some("paused") {
                let id = t["id"].as_str().unwrap_or("");
                let project = t["project"].as_str().unwrap_or("");
                items.push(format!("{id} ({project})"));
            }
        }
    }
    for name in held {
        items.push(format!("project:{name}"));
    }
    (!items.is_empty()).then(|| items.join(", "))
}

/// The [seimei] After compaction: block. state: the open board items and the running shikigami.
pub fn block(notes: &Path, events: &[Event], state: &str) -> String {
    block_at_for(notes, events, state, Local::now().date_naive(), false)
}

/// Like `block`, with an explicit `today` date for deterministic stale-state detection.
pub fn block_at(notes: &Path, events: &[Event], state: &str, today: NaiveDate) -> String {
    block_at_for(notes, events, state, today, false)
}

/// Like `block_at`, with an optional 1-line post-compaction recall reminder when hooks do not run pre-compact.
pub fn block_at_for(notes: &Path, events: &[Event], state: &str, today: NaiveDate, agy_hint: bool) -> String {
    let dir = notes.parent().unwrap_or(Path::new("."));
    let rules_path = dir.join("rules.md");
    let state_path = dir.join("state.md");
    let assets_path = dir.join("assets.md");
    let has_split = rules_path.is_file() || state_path.is_file() || assets_path.is_file();
    let notes_text = read_trimmed(notes);
    let mut warnings: Vec<String> = vec![];
    let mut body_parts: Vec<String> = vec![];
    if !has_split {
        if notes_text.is_empty() {
            body_parts.push(format!("## {}\n(empty)", notes.display()));
        } else {
            let (sec, warn) = bounded_section(notes, &notes_text, NOTES_MAX);
            body_parts.push(sec);
            warnings.extend(warn);
        }
    } else {
        let rules_text = if rules_path.is_file() { read_trimmed(&rules_path) } else { String::new() };
        let state_text = if state_path.is_file() { read_trimmed(&state_path) } else { String::new() };
        let assets_text = if assets_path.is_file() { read_trimmed(&assets_path) } else { String::new() };
        let mut added = false;
        if !rules_text.is_empty() {
            let (sec, warn) = bounded_section(&rules_path, &rules_text, RULES_MAX);
            body_parts.push(sec);
            warnings.extend(warn);
            added = true;
        }
        if !state_text.is_empty() {
            let (mut sec, warn) = bounded_section(&state_path, &state_text, STATE_MAX);
            if let Some(hint) = stale_state_hint(&state_text, today) {
                sec.push_str(&format!("\n\n{hint}"));
            }
            body_parts.push(sec);
            warnings.extend(warn);
            added = true;
        }
        if !assets_text.is_empty() {
            let (sec, warn) = bounded_section(&assets_path, &assets_text, ASSETS_MAX);
            body_parts.push(sec);
            warnings.extend(warn);
            added = true;
        }
        if !notes_text.is_empty() && notes_text != rules_text && notes_text != state_text && notes_text != assets_text {
            let (sec, warn) = bounded_section(notes, &notes_text, NOTES_MAX);
            body_parts.push(sec);
            warnings.extend(warn);
            added = true;
        }
        if !added {
            body_parts.push(format!("## {}\n(empty)", notes.display()));
        }
    }
    let mut parts = vec![
        "[seimei] After compaction: what must survive it, put back by seimei (no need to re-read these now)."
            .to_string(),
    ];
    if agy_hint {
        parts.push(AGY_RECALL_HINT.to_string());
    }
    if !warnings.is_empty() {
        parts.push(warnings.join("\n"));
    }
    parts.push(CORE_RULES.to_string());
    parts.extend(body_parts);
    if !state.is_empty() {
        parts.push(state.into());
    }
    if !state.contains("## Paused board items")
        && let Some(paused) = paused_items_from_disk(dir)
    {
        parts.push(format!("## Paused board items\n{paused}"));
    }
    let lines = user_lines(events);
    if !lines.is_empty() {
        parts.push(format!("## The user's last messages, verbatim, oldest first\n{}", lines.join("\n\n")));
    }
    parts.join("\n\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ymd(y: i32, m: u32, d: u32) -> NaiveDate {
        NaiveDate::from_ymd_opt(y, m, d).unwrap()
    }

    #[test]
    fn notes_only_stays_backwards_compatible() {
        let dir = std::env::temp_dir().join(format!("seimei-recall-legacy-{}", crate::util::uuid4()));
        std::fs::create_dir_all(&dir).unwrap();
        let notes = dir.join("notes.md");

        let empty = block_at(&notes, &[], "", ymd(2026, 12, 10));
        assert!(empty.contains(&format!("## {}\n(empty)", notes.display())), "{empty}");

        std::fs::write(&notes, "Keep replies short.\n").unwrap();
        let full = block_at(&notes, &[], "## Open board items\n#1 open", ymd(2026, 12, 10));
        assert!(full.contains(&format!("## {}\nKeep replies short.", notes.display())), "{full}");
        assert!(full.contains("## Open board items\n#1 open"), "{full}");
        assert!(!full.contains("stale state"), "{full}");

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn rules_and_state_split_injects_in_order_and_flags_stale_sections() {
        let dir = std::env::temp_dir().join(format!("seimei-recall-split-{}", crate::util::uuid4()));
        std::fs::create_dir_all(&dir).unwrap();
        let notes = dir.join("notes.md");
        let rules = dir.join("rules.md");
        let state = dir.join("state.md");

        std::fs::write(&rules, "- Always verify before reporting.\n").unwrap();
        std::fs::write(
            &state,
            "## seimei (2026-12-10)\nActive branch.\n\n\
             ## boundary [2026-11-30]\nExactly 10 days old, still fresh.\n\n\
             ## yah (2026-11-23)\nWaiting on upstream.\n\n\
             ### dsh-web [2026-11-23]\nParked.\n\n\
             ## legacy-section\nupdated: 2026-11-20\nOld body.\n",
        )
        .unwrap();

        let out = block_at(&notes, &[], "", ymd(2026, 12, 10));
        let r_pos = out.find(&format!("## {}", rules.display())).expect("rules section");
        let s_pos = out.find(&format!("## {}", state.display())).expect("state section");
        assert!(r_pos < s_pos, "rules must precede state:\n{out}");
        assert!(!out.contains(&format!("## {}", notes.display())), "empty notes omitted when split exists:\n{out}");
        assert!(
            out.contains("stale state (>10d): yah (2026-11-23), dsh-web (2026-11-23), legacy-section (2026-11-20)"),
            "{out}"
        );
        assert!(!out.contains("boundary (2026-11-30)"), "10d exact is not >10d:\n{out}");
        assert!(!out.contains("seimei (2026-12-10),"), "{out}");

        // When notes.md also exists with distinct content, all three appear in order without duplication.
        std::fs::write(&notes, "Extra scratch notes.\n").unwrap();
        let with_notes = block_at(&notes, &[], "", ymd(2026, 12, 10));
        let n_pos = with_notes.find(&format!("## {}", notes.display())).expect("notes section");
        assert!(s_pos < n_pos, "state must precede notes:\n{with_notes}");

        // Identical content in notes.md is not duplicated.
        std::fs::write(&notes, "- Always verify before reporting.\n").unwrap();
        let dedup = block_at(&notes, &[], "", ymd(2026, 12, 10));
        assert!(!dedup.contains(&format!("## {}", notes.display())), "{dedup}");

        // Core dispatcher rules and top MCP signatures are always re-injected after compaction.
        assert!(dedup.contains("## Core dispatcher rules"), "{dedup}");
        for tool in [
            "summon(",
            "message(",
            "peek(",
            "tasks(",
            "send_file(",
            "show_image(",
            "workers(",
            "watch(",
            "recall(",
        ] {
            assert!(dedup.contains(tool), "missing {tool} in recall block:\n{dedup}");
        }

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn assets_overflow_warning_paused_items_and_agy_hint() {
        let dir = std::env::temp_dir().join(format!("seimei-recall-tier2-{}", crate::util::uuid4()));
        std::fs::create_dir_all(&dir).unwrap();
        let notes = dir.join("notes.md");
        std::fs::write(dir.join("rules.md"), "- rule one\n").unwrap();
        let big_assets = "a".repeat(ASSETS_MAX + 37);
        std::fs::write(dir.join("assets.md"), &big_assets).unwrap();
        std::fs::write(
            dir.join("tasks.json"),
            r##"{"tasks":[{"id":"#42","project":"demo","state":"paused"}],"projects":[{"name":"parked-proj","paused":true}]}"##,
        )
        .unwrap();

        let out = block_at_for(&notes, &[], "", ymd(2026, 12, 24), true);
        assert!(out.contains(AGY_RECALL_HINT), "{out}");
        assert!(
            out.contains(&format!("overflow ({} > {ASSETS_MAX} chars, 37 clipped)", ASSETS_MAX + 37)),
            "{out}"
        );
        assert!(out.contains("## Paused board items\n#42 (demo), project:parked-proj"), "{out}");

        let _ = std::fs::remove_dir_all(&dir);
    }
}
