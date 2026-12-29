//! Streaming history search across chat, threads, and worker event logs.

use serde_json::{Value, json};

use crate::events::EventLog;

const KINDS: [&str; 7] = ["user", "assistant", "voice", "worker", "system", "image", "file"];
const BEFORE: usize = 40;
const WIDTH: usize = 180;

pub struct LogSource<'a> {
    pub kind: &'static str,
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

fn contains_ascii_ci(hay: &[u8], needle: &[u8]) -> bool {
    let n = needle.len();
    if n == 0 {
        return true;
    }
    if hay.len() < n {
        return false;
    }
    let (f, fu, end, mut i) = (needle[0], needle[0].to_ascii_uppercase(), hay.len() - n + 1, 0);
    while i < end {
        let off = if f == fu { memchr::memchr(f, &hay[i..end]) } else { memchr::memchr2(f, fu, &hay[i..end]) };
        let Some(rel) = off else { return false };
        let at = i + rel;
        if hay[at..at + n].eq_ignore_ascii_case(needle) {
            return true;
        }
        i = at + 1;
    }
    false
}

pub fn search_logs(sources: &[LogSource<'_>], query: &str, before: Option<f64>, limit: usize) -> (Vec<Value>, bool) {
    let mut words: Vec<String> =
        query.chars().take(200).collect::<String>().to_lowercase().split_whitespace().map(String::from).collect();
    words.sort();
    words.dedup();
    if words.is_empty() || limit == 0 {
        return (vec![], false);
    }
    let all_ascii = words.iter().all(|w| w.is_ascii());
    let raw_words: Vec<&[u8]> = words
        .iter()
        .filter(|w| w.bytes().all(|b| (0x20..=0x7e).contains(&b) && b != b'"' && b != b'\\'))
        .map(String::as_bytes)
        .collect();
    let (mut found, mut floor_t, mut more, trim_at) =
        (Vec::<Hit>::with_capacity(limit.min(256) * 2), None::<f64>, false, limit.saturating_mul(4).max(128));
    for (s_idx, src) in sources.iter().enumerate() {
        src.log.for_each_line(|line| {
            if !raw_words.is_empty()
                && memchr::memmem::find(line, b"\\u").is_none()
                && raw_words.iter().any(|w| !contains_ascii_ci(line, w))
            {
                return;
            }
            let Ok(row) = serde_json::from_slice::<SearchRow>(line) else { return };
            if before.is_some_and(|b| row.t >= b) || (more && floor_t.is_some_and(|ft| row.t < ft)) {
                return;
            }
            let Some(kind) = row.kind.filter(|k| KINDS.contains(&k.as_str())) else { return };
            let text = if kind == "image" || kind == "file" { row.caption } else { row.text };
            let Some(text) = text.filter(|s| !s.is_empty()) else { return };
            let ok = if all_ascii {
                words.iter().all(|w| contains_ascii_ci(text.as_bytes(), w.as_bytes()))
            } else {
                let low = text.to_lowercase();
                words.iter().all(|w| low.contains(w.as_str()))
            };
            if ok {
                if floor_t.is_some_and(|ft| row.t < ft) {
                    more = true;
                    return;
                }
                found.push(Hit {
                    t: row.t,
                    source: s_idx,
                    id: row.id.unwrap_or(Value::Null),
                    kind,
                    lane: row.lane.unwrap_or_else(|| "c".into()),
                    parts: snippet_parts(&text, &words),
                    who: row.who,
                });
                if found.len() >= trim_at {
                    found.sort_by(|a, b| b.t.total_cmp(&a.t));
                    if found.len() > limit {
                        let mut end = limit;
                        while end < found.len() && found[end].t == found[end - 1].t {
                            end += 1;
                        }
                        if end < found.len() {
                            more = true;
                            found.truncate(end);
                        }
                        floor_t = found.last().map(|h| h.t);
                    }
                }
            }
        });
    }
    found.sort_by(|a, b| b.t.total_cmp(&a.t));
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
            let mut hit = json!({"in": src.kind, "log": src.id, "name": src.name, "id": h.id, "t": h.t, "type": h.kind, "lane": h.lane, "parts": h.parts});
            if h.kind == "voice" {
                hit["who"] = h.who.unwrap_or(Value::Null);
            }
            hit
        })
        .collect();
    (hits, has_more)
}

fn snippet_parts(text: &str, words: &[String]) -> Vec<String> {
    let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let (mut low, mut from) = (String::with_capacity(text.len()), Vec::with_capacity(text.len()));
    for (i, c) in text.char_indices() {
        low.extend(c.to_lowercase());
        from.resize(low.len(), i);
    }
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
            Some(l) if a <= l.1 => l.1 = l.1.max(b),
            _ => merged.push((a, b)),
        }
    }
    let first = merged.first().map_or(0, |m| m.0);
    let start = text[..first].char_indices().rev().nth(BEFORE - 1).map_or(0, |(i, _)| i);
    let end = text[start..].char_indices().nth(WIDTH).map_or(text.len(), |(i, _)| start + i);
    let (mut out, mut at) = (vec![if start > 0 { "...".into() } else { String::new() }], start);
    for (a, b) in merged.into_iter().filter(|m| m.0 < end) {
        let b = b.min(end);
        out.last_mut().unwrap().push_str(&text[at..a]);
        out.push(text[a..b].into());
        out.push(String::new());
        at = b;
    }
    out.last_mut().unwrap().push_str(&text[at..end]);
    if end < text.len() {
        out.last_mut().unwrap().push_str("...");
    }
    out
}
