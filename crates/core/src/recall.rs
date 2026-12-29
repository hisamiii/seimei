//! Post-compaction recall block and PreCompact checklist settings for the dispatcher.

use std::collections::HashSet;
use std::path::Path;
use std::sync::LazyLock;

use chrono::{Local, NaiveDate};
use regex::Regex;
use serde_json::Value;

use crate::events::Event;
use crate::util::{chars, local_time, now};

const CHECKLIST: &str = include_str!("checklist.md");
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
const AGY_RECALL_HINT: &str = "note: compaction summary may drop unpromoted details; call mcp__seimei__recall(q) before claiming an asset/design does not exist.";
pub const STATE_STALE_DAYS: i64 = 10;
static DATE_RE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\b(\d{4}-\d{2}-\d{2})\b").unwrap());

pub fn settings(path: &Path, deny: &[String]) -> String {
    let _ = std::fs::write(path, CHECKLIST);
    crate::workers::harness::settings(deny, Some(path))
}

fn clip(text: &str, n: usize, more: &str) -> String {
    if text.chars().count() <= n { text.into() } else { format!("{}\n[... {more}]", chars(text, n).trim_end()) }
}

pub fn stale_state_sections(text: &str, today: NaiveDate) -> Vec<(String, String)> {
    let (mut out, mut seen, mut pending) = (vec![], HashSet::new(), None::<String>);
    let mut record = |name: String, d: &str| {
        if !name.is_empty()
            && let Ok(date) = NaiveDate::parse_from_str(d, "%Y-%m-%d")
            && (today - date).num_days() > STATE_STALE_DAYS
            && seen.insert(name.clone())
        {
            out.push((name, d.into()));
        }
    };
    for line in text.lines() {
        let tr = line.trim();
        let hashes = tr.bytes().take_while(|&b| b == b'#').count();
        if (1..=6).contains(&hashes) && tr.as_bytes().get(hashes).is_some_and(u8::is_ascii_whitespace) {
            let h = tr[hashes..].trim();
            if !h.is_empty() {
                if let Some(m) = DATE_RE.find(h) {
                    let d = m.as_str();
                    let lbl = h.replace(&format!("({d})"), "").replace(&format!("[{d}]"), "").replace(d, "");
                    record(lbl.trim().trim_end_matches(['-', ':', '|', ',']).trim().into(), d);
                    pending = None;
                } else {
                    pending = Some(h.into());
                }
            }
            continue;
        }
        if !tr.is_empty()
            && let Some(name) = pending.take()
            && let Some(m) = DATE_RE.find(tr)
        {
            record(name, m.as_str());
        }
    }
    out
}

pub fn stale_state_hint(text: &str, today: NaiveDate) -> Option<String> {
    let stale = stale_state_sections(text, today);
    (!stale.is_empty()).then(|| {
        format!(
            "stale state (>{STATE_STALE_DAYS}d): {}",
            stale.into_iter().map(|(n, d)| format!("{n} ({d})")).collect::<Vec<_>>().join(", ")
        )
    })
}

fn bounded(path: &Path, text: &str, cap: usize) -> (String, Option<String>) {
    let count = text.chars().count();
    if count <= cap {
        return (format!("## {}\n{text}", path.display()), None);
    }
    let drop_n = count - cap;
    let warn =
        format!("WARNING: {} overflow ({count} > {cap} chars, {drop_n} clipped) - trim or archive it.", path.display());
    let shown = clip(text, cap, &format!("OVERFLOW {count}/{cap} chars; {drop_n} clipped in {}", path.display()));
    (format!("## {}\n{shown}\n{warn}", path.display()), Some(warn))
}

fn read_trimmed(p: &Path) -> String {
    std::fs::read(p).map(|b| String::from_utf8_lossy(&b).trim().into()).unwrap_or_default()
}

pub fn block(notes: &Path, events: &[Event], state: &str) -> String {
    block_at_for(notes, events, state, Local::now().date_naive(), false)
}

pub fn block_at_for(notes: &Path, events: &[Event], state: &str, today: NaiveDate, agy_hint: bool) -> String {
    let dir = notes.parent().unwrap_or(Path::new("."));
    let (rp, sp, ap) = (dir.join("rules.md"), dir.join("state.md"), dir.join("assets.md"));
    let (notes_txt, mut warns, mut body) = (read_trimmed(notes), vec![], vec![]);
    if !(rp.is_file() || sp.is_file() || ap.is_file()) {
        if notes_txt.is_empty() {
            body.push(format!("## {}\n(empty)", notes.display()));
        } else {
            let (s, w) = bounded(notes, &notes_txt, 8000);
            body.push(s);
            warns.extend(w);
        }
    } else {
        let (rt, st, at) = (read_trimmed(&rp), read_trimmed(&sp), read_trimmed(&ap));
        for (p, txt, cap, is_state) in [(&rp, &rt, 8000, false), (&sp, &st, 8000, true), (&ap, &at, 4000, false)] {
            if !txt.is_empty() {
                let (mut s, w) = bounded(p, txt, cap);
                if is_state && let Some(h) = stale_state_hint(txt, today) {
                    s.push_str(&format!("\n\n{h}"));
                }
                body.push(s);
                warns.extend(w);
            }
        }
        if !notes_txt.is_empty() && notes_txt != rt && notes_txt != st && notes_txt != at {
            let (s, w) = bounded(notes, &notes_txt, 8000);
            body.push(s);
            warns.extend(w);
        }
        if body.is_empty() {
            body.push(format!("## {}\n(empty)", notes.display()));
        }
    }
    let mut parts = vec![
        "[seimei] After compaction: what must survive it, put back by seimei (no need to re-read these now)."
            .to_string(),
    ];
    if agy_hint {
        parts.push(AGY_RECALL_HINT.into());
    }
    if !warns.is_empty() {
        parts.push(warns.join("\n"));
    }
    parts.push(CORE_RULES.into());
    parts.extend(body);
    if !state.is_empty() {
        parts.push(state.into());
    }
    if !state.contains("## Paused board items")
        && let Some(val) =
            std::fs::read(dir.join("tasks.json")).ok().and_then(|b| serde_json::from_slice::<Value>(&b).ok())
    {
        let mut items: Vec<String> = val["tasks"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|t| t["state"] == "paused")
            .map(|t| format!("{} ({})", t["id"].as_str().unwrap_or(""), t["project"].as_str().unwrap_or("")))
            .collect();
        items.extend(
            val["projects"]
                .as_array()
                .into_iter()
                .flatten()
                .filter(|p| p["paused"] == true)
                .filter_map(|p| p["name"].as_str().map(|n| format!("project:{n}"))),
        );
        if !items.is_empty() {
            parts.push(format!("## Paused board items\n{}", items.join(", ")));
        }
    }
    let mut user_lines = vec![];
    let mut sz = 0usize;
    for e in events
        .iter()
        .map(|e| &**e)
        .filter(|e| e["type"] == "user" && e["text"].as_str().is_some_and(|t| !t.trim().is_empty()))
        .rev()
        .take(5)
    {
        let line = format!(
            "[{}] {}",
            local_time(e["t"].as_f64().unwrap_or_else(now), "%a %H:%M"),
            clip(e["text"].as_str().unwrap_or("").trim(), 2000, "cut here")
        );
        if !user_lines.is_empty() && sz + line.chars().count() > 6000 {
            break;
        }
        sz += line.chars().count();
        user_lines.push(line);
    }
    if !user_lines.is_empty() {
        user_lines.reverse();
        parts.push(format!("## The user's last messages, verbatim, oldest first\n{}", user_lines.join("\n\n")));
    }
    parts.join("\n\n")
}
