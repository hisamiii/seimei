//! History search: the messages of the chat, the side threads and the shikigami that hold every word of a query, newest first.
//! The logs are in memory already, so this reads them all on each search: no index to keep in step.

use crate::events::Event;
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

/// Up to `limit` hits from before time `before` (from the newest when None), newest first, and whether older ones are left.
/// A hit is `{in, log, name, id, t, type, lane, parts}`; `parts` alternate plain text and matched text, plain first.
pub fn search(logs: &[Log], query: &str, before: Option<f64>, limit: usize) -> (Vec<Value>, bool) {
    let words = words(query);
    if words.is_empty() {
        return (vec![], false);
    }
    let mut found: Vec<(f64, usize, usize)> = vec![];
    for (l, log) in logs.iter().enumerate() {
        for (i, e) in log.events.iter().enumerate() {
            let t = e["t"].as_f64().unwrap_or(0.0);
            if before.is_some_and(|b| t >= b) {
                continue;
            }
            let Some(text) = said(e) else { continue };
            let low = text.to_lowercase();
            if words.iter().all(|w| low.contains(w.as_str())) {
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
