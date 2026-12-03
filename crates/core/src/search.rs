//! History search: the messages of the chat, the side threads and the shikigami that hold every word of a query, newest first.

use crate::events::{Event, EventLog};
use serde_json::{Value, json};

/// The kinds of event a search reads: what was said, reports, notes and captions; tool calls and their output stay out.
const KINDS: [&str; 7] = ["user", "assistant", "voice", "worker", "system", "image", "file"];
/// A snippet's characters before its first match, and in all.
const BEFORE: usize = 40;
const WIDTH: usize = 180;
/// The longest query read, in characters.
const MAX_QUERY: usize = 200;

/// One log to search: the chat, a side thread or a shikigami.
pub struct Log {
    /// "chat", "thread" or "worker".
    pub kind: &'static str,
    /// Empty for the chat.
    pub id: String,
    pub name: String,
    pub events: Vec<Event>,
}

/// One event log searched directly from disk without loading all events into memory.
pub struct LogSource<'a> {
    /// "chat", "thread" or "worker".
    pub kind: &'static str,
    /// Empty for the chat.
    pub id: String,
    pub name: String,
    pub log: &'a EventLog,
}

#[derive(serde::Deserialize)]
struct SearchRow {
    id: Option<Value>,
    #[serde(default)]
    t: f64,
    #[serde(rename = "type")]
    kind: Option<String>,
    lane: Option<String>,
    text: Option<String>,
    caption: Option<String>,
    who: Option<Value>,
}

struct Hit {
    t: f64,
    source: usize,
    id: Value,
    kind: String,
    lane: String,
    parts: Vec<String>,
    who: Option<Value>,
}

/// ASCII case-insensitive substring check on raw bytes without allocating.
fn contains_ascii_ci(hay: &[u8], needle_lower: &[u8]) -> bool {
    let n = needle_lower.len();
    if n == 0 {
        return true;
    }
    if hay.len() < n {
        return false;
    }
    let first = needle_lower[0];
    let first_up = first.to_ascii_uppercase();
    let end = hay.len() - n + 1;
    let mut i = 0;
    while i < end {
        let off = if first == first_up {
            memchr::memchr(first, &hay[i..end])
        } else {
            memchr::memchr2(first, first_up, &hay[i..end])
        };
        let Some(rel) = off else { return false };
        let at = i + rel;
        if hay[at..at + n].eq_ignore_ascii_case(needle_lower) {
            return true;
        }
        i = at + 1;
    }
    false
}

/// True when `word` is pure printable ASCII without JSON-escaped chars (`"` or `\`).
fn is_plain_ascii(word: &str) -> bool {
    word.bytes().all(|b| (0x20..=0x7e).contains(&b) && b != b'"' && b != b'\\')
}

/// Matches every query word in `text`, avoiding a full `to_lowercase()` allocation when all words are ASCII.
fn matches_all(text: &str, words: &[String], all_ascii: bool) -> bool {
    if all_ascii {
        let bytes = text.as_bytes();
        words.iter().all(|w| contains_ascii_ci(bytes, w.as_bytes()))
    } else {
        let low = text.to_lowercase();
        words.iter().all(|w| low.contains(w.as_str()))
    }
}

/// Streams each log from disk, prefiltering raw bytes before JSON parsing, and returns up to `limit` hits newest first.
/// Keeps only the newest `limit` hits (plus timestamp ties at the boundary) in memory so common queries never buffer whole logs.
pub fn search_logs(sources: &[LogSource<'_>], query: &str, before: Option<f64>, limit: usize) -> (Vec<Value>, bool) {
    let words = words(query);
    if words.is_empty() || limit == 0 {
        return (vec![], false);
    }
    let all_ascii = words.iter().all(|w| w.is_ascii());
    // Plain ASCII words must appear case-insensitively in the raw JSON unless the line uses `\u` escapes.
    let raw_words: Vec<&[u8]> = words.iter().filter(|w| is_plain_ascii(w)).map(String::as_bytes).collect();
    // Bounded top-K buffer sorted newest-first once trimmed; `floor_t` is the oldest timestamp that can still make the page.
    let mut found: Vec<Hit> = Vec::with_capacity(limit.min(256) * 2);
    let mut floor_t: Option<f64> = None;
    let mut more = false;
    let trim_at = limit.saturating_mul(4).max(128);
    let compact = |found: &mut Vec<Hit>, floor_t: &mut Option<f64>, more: &mut bool| {
        found.sort_by(|a, b| b.t.total_cmp(&a.t));
        if found.len() > limit {
            let mut end = limit;
            while end > 0 && end < found.len() && found[end].t == found[end - 1].t {
                end += 1;
            }
            if end < found.len() {
                *more = true;
                found.truncate(end);
            }
            *floor_t = found.last().map(|h| h.t);
        }
    };
    for (s_idx, src) in sources.iter().enumerate() {
        src.log.for_each_line(|line| {
            if !raw_words.is_empty() && memchr::memmem::find(line, b"\\u").is_none() {
                for &w in &raw_words {
                    if !contains_ascii_ci(line, w) {
                        return;
                    }
                }
            }
            let Ok(row) = serde_json::from_slice::<SearchRow>(line) else { return };
            if before.is_some_and(|b| row.t >= b) {
                return;
            }
            if more && floor_t.is_some_and(|ft| row.t < ft) {
                return;
            }
            let Some(kind) = row.kind.filter(|k| KINDS.contains(&k.as_str())) else { return };
            let text = if kind == "image" || kind == "file" { row.caption } else { row.text };
            let Some(text) = text.filter(|s| !s.is_empty()) else { return };
            if matches_all(&text, &words, all_ascii) {
                if floor_t.is_some_and(|ft| row.t < ft) {
                    more = true;
                    return;
                }
                let snippet = parts(&text, &words);
                found.push(Hit {
                    t: row.t,
                    source: s_idx,
                    id: row.id.unwrap_or(Value::Null),
                    kind,
                    lane: row.lane.unwrap_or_else(|| "c".into()),
                    parts: snippet,
                    who: row.who,
                });
                if found.len() >= trim_at {
                    compact(&mut found, &mut floor_t, &mut more);
                }
            }
        });
    }
    found.sort_by(|a, b| b.t.total_cmp(&a.t));
    // A page ends after every hit with its last hit's time, so the next page (before that time) skips none and repeats none.
    let mut end = found.len().min(limit);
    while end > 0 && end < found.len() && found[end].t == found[end - 1].t {
        end += 1;
    }
    let has_more = more || end < found.len();
    let hits = found
        .into_iter()
        .take(end)
        .map(|h| {
            let src = &sources[h.source];
            let mut hit = json!({"in": src.kind, "log": src.id, "name": src.name, "id": h.id, "t": h.t,
                "type": h.kind, "lane": h.lane, "parts": h.parts});
            if h.kind == "voice" {
                hit["who"] = h.who.unwrap_or(Value::Null);
            }
            hit
        })
        .collect();
    (hits, has_more)
}

/// Up to `limit` hits from before time `before` (from the newest when None), newest first, and whether older ones are left.
/// A hit is `{in, log, name, id, t, type, lane, parts}`; `parts` alternate plain text and matched text, plain first.
pub fn search(logs: &[Log], query: &str, before: Option<f64>, limit: usize) -> (Vec<Value>, bool) {
    let words = words(query);
    if words.is_empty() {
        return (vec![], false);
    }
    let all_ascii = words.iter().all(|w| w.is_ascii());
    let mut found: Vec<(f64, usize, usize)> = vec![];
    for (l, log) in logs.iter().enumerate() {
        for (i, e) in log.events.iter().enumerate() {
            let t = e["t"].as_f64().unwrap_or(0.0);
            if before.is_some_and(|b| t >= b) {
                continue;
            }
            let Some(text) = said(e) else { continue };
            if matches_all(text, &words, all_ascii) {
                found.push((t, l, i));
            }
        }
    }
    found.sort_by(|a, b| b.0.total_cmp(&a.0));
    // A page ends after every hit with its last hit's time, so the next page (before that time) skips none and repeats none.
    let mut end = found.len().min(limit);
    while end > 0 && end < found.len() && found[end].0 == found[end - 1].0 {
        end += 1;
    }
    let hits = found[..end]
        .iter()
        .map(|&(t, l, i)| {
            let (log, e) = (&logs[l], &logs[l].events[i]);
            let mut hit = json!({"in": log.kind, "log": log.id, "name": log.name, "id": e["id"], "t": t,
                "type": e["type"], "lane": e["lane"].as_str().unwrap_or("c"),
                "parts": parts(said(e).unwrap_or(""), &words)});
            if e["type"] == "voice" {
                hit["who"] = e["who"].clone();
            }
            hit
        })
        .collect();
    (hits, end < found.len())
}

/// The query's words, lowercased.
fn words(query: &str) -> Vec<String> {
    let query: String = query.chars().take(MAX_QUERY).collect();
    let mut words: Vec<String> = query.to_lowercase().split_whitespace().map(String::from).collect();
    words.sort();
    words.dedup();
    words
}

/// The text a search reads in an event, if it is of a kind searched.
fn said(e: &Value) -> Option<&str> {
    let kind = e["type"].as_str().filter(|k| KINDS.contains(k))?;
    let field = if kind == "image" || kind == "file" { "caption" } else { "text" };
    e[field].as_str().filter(|s| !s.is_empty())
}

/// A snippet of `text` around its first match, split into plain and matched parts, plain first.
fn parts(text: &str, words: &[String]) -> Vec<String> {
    let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let (low, from) = folded(&text);
    // The matches as byte ranges of `text`, merged where they touch.
    let mut hits: Vec<(usize, usize)> = vec![];
    for w in words {
        for (a, m) in low.match_indices(w.as_str()) {
            let last = from[a + m.len() - 1];
            hits.push((from[a], last + text[last..].chars().next().map_or(1, char::len_utf8)));
        }
    }
    hits.sort();
    let mut merged: Vec<(usize, usize)> = vec![];
    for (a, b) in hits {
        match merged.last_mut() {
            Some(last) if a <= last.1 => last.1 = last.1.max(b),
            _ => merged.push((a, b)),
        }
    }
    let first = merged.first().map_or(0, |m| m.0);
    let start = text[..first].char_indices().rev().nth(BEFORE - 1).map_or(0, |(i, _)| i);
    let end = text[start..].char_indices().nth(WIDTH).map_or(text.len(), |(i, _)| start + i);
    let mut out = vec![if start > 0 { "...".to_string() } else { String::new() }];
    let mut at = start;
    for (a, b) in merged.into_iter().filter(|m| m.0 < end) {
        let b = b.min(end);
        out.last_mut().unwrap().push_str(&text[at..a]);
        out.push(text[a..b].to_string());
        out.push(String::new());
        at = b;
    }
    out.last_mut().unwrap().push_str(&text[at..end]);
    if end < text.len() {
        out.last_mut().unwrap().push_str("...");
    }
    out
}

/// The text lowercased, and for each byte of that the byte of `text` its character came from.
fn folded(text: &str) -> (String, Vec<usize>) {
    let mut low = String::with_capacity(text.len());
    let mut from = Vec::with_capacity(text.len());
    for (i, c) in text.char_indices() {
        low.extend(c.to_lowercase());
        from.resize(low.len(), i);
    }
    (low, from)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    fn log(kind: &'static str, id: &str, events: Vec<Value>) -> Log {
        Log { kind, id: id.into(), name: id.into(), events: events.into_iter().map(Arc::new).collect() }
    }

    fn ev(id: i64, t: f64, kind: &str, text: &str) -> Value {
        json!({"id": id, "t": t, "type": kind, "text": text})
    }

    fn ids(hits: &[Value]) -> Vec<(String, i64)> {
        hits.iter().map(|h| (h["in"].as_str().unwrap().to_string(), h["id"].as_i64().unwrap())).collect()
    }

    #[test]
    fn every_word_must_match_in_any_case() {
        let chat =
            log("chat", "", vec![ev(1, 1.0, "user", "Find me a ThinkPad X1"), ev(2, 2.0, "assistant", "a thinkpad")]);
        let (hits, more) = search(&[chat], "x1 THINKPAD", None, 50);
        assert_eq!(ids(&hits), [("chat".to_string(), 1)]);
        assert!(!more);
    }

    #[test]
    fn tool_calls_stay_out_and_captions_count() {
        let chat = log(
            "chat",
            "",
            vec![
                ev(1, 1.0, "tool", "grep deal"),
                ev(2, 2.0, "tool_result", "deal"),
                json!({"id": 3, "t": 3.0, "type": "image", "file": "a.png", "caption": "the deal"}),
            ],
        );
        assert_eq!(ids(&search(&[chat], "deal", None, 50).0), [("chat".to_string(), 3)]);
    }

    #[test]
    fn newest_first_across_logs_and_paged_by_time() {
        let chat = log("chat", "", vec![ev(1, 1.0, "user", "deal"), ev(2, 4.0, "user", "deal")]);
        let thread = log("thread", "t1", vec![ev(1, 3.0, "assistant", "deal")]);
        let worker = log("worker", "w1", vec![ev(5, 2.0, "assistant", "deal")]);
        let logs = [chat, thread, worker];
        let (page, more) = search(&logs, "deal", None, 2);
        assert_eq!(ids(&page), [("chat".to_string(), 2), ("thread".to_string(), 1)]);
        assert!(more);
        let (page, more) = search(&logs, "deal", page[1]["t"].as_f64(), 2);
        assert_eq!(ids(&page), [("worker".to_string(), 5), ("chat".to_string(), 1)]);
        assert!(!more);
    }

    #[test]
    fn a_page_keeps_every_hit_of_its_last_time() {
        let chat = log("chat", "", vec![ev(1, 1.0, "user", "deal"), ev(2, 2.0, "user", "deal")]);
        let thread = log("thread", "t1", vec![ev(1, 2.0, "user", "deal")]);
        let (page, more) = search(&[chat, thread], "deal", None, 1);
        assert_eq!(page.len(), 2);
        assert!(more);
    }

    #[test]
    fn an_empty_query_finds_nothing() {
        let chat = log("chat", "", vec![ev(1, 1.0, "user", "deal")]);
        assert!(search(&[chat], "  ", None, 50).0.is_empty());
    }

    #[test]
    fn snippets_mark_the_matches() {
        assert_eq!(parts("Buy the\n  ThinkPad now", &words("thinkpad buy")), ["", "Buy", " the ", "ThinkPad", " now"]);
    }

    #[test]
    fn long_text_is_cut_around_the_first_match() {
        let text = format!("{} deal {}", "a".repeat(100), "b".repeat(300));
        let p = parts(&text, &words("deal"));
        assert_eq!(p.len(), 3);
        assert!(p[0].starts_with("...") && p[0].ends_with(" "));
        assert_eq!(p[0].len(), 3 + BEFORE);
        assert_eq!(p[1], "deal");
        assert!(p[2].ends_with("..."));
    }

    #[test]
    fn case_folding_that_changes_length_keeps_the_marks_right() {
        // The Turkish dotted I lowercases to two characters.
        assert_eq!(parts("İstanbul deal", &words("deal")), ["İstanbul ", "deal", ""]);
        assert_eq!(parts("Grüße", &words("grü")), ["", "Grü", "ße"]);
    }
}
