//! Single-file SQLite FTS5 BM25 memory index (`memory.db`) over rules, state, assets, archives, research, tasks, and conversational events.
//! The database is a rebuildable derived cache; markdown files and `events.jsonl` remain canonical.

use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::io::{BufRead, BufReader, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::{LazyLock, Mutex};

use chrono::NaiveDate;
use regex::Regex;
use serde::Deserialize;
use serde_json::Value;

use crate::sqlite::{Conn, Param, SQLITE, SQLITE_CORRUPT, SQLITE_NOTADB, SqlErr, Stmt};
use crate::util::local_time;

pub const SCOPES: [&str; 8] = ["rules", "state", "assets", "archive", "research", "memory", "tasks", "events"];
pub const DEFAULT_LIMIT: usize = 8;
pub const MAX_LIMIT: usize = 25;
const MAX_QUERY_TOKENS: usize = 32;
const SCHEMA_VERSION: &str = "1";
const DB_BUSY_TIMEOUT_MS: i32 = 2000;
const CHUNK_MAX_CHARS: usize = 4000;
const EVENT_KINDS: [&str; 7] = ["user", "assistant", "voice", "worker", "system", "image", "file"];
const SCHEMA_SQL: &str = "\
CREATE TABLE IF NOT EXISTS meta (key TEXT PRIMARY KEY, value TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS file_state (path TEXT PRIMARY KEY, mtime_ns INTEGER NOT NULL, size INTEGER NOT NULL, source TEXT NOT NULL);
CREATE VIRTUAL TABLE IF NOT EXISTS chunks_fts USING fts5(source, path, heading, body, line UNINDEXED, date UNINDEXED, tokenize='unicode61 tokenchars ''-_#/''');";

static SYNC_LOCK: LazyLock<Mutex<()>> = LazyLock::new(Mutex::default);
static DATE_RE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\b(\d{4}-\d{2}-\d{2})\b").unwrap());

#[derive(Debug, Clone, PartialEq)]
pub struct Hit {
    pub source: String,
    pub path: String,
    pub heading: String,
    pub line: usize,
    pub date: String,
    pub excerpt: String,
    pub score: f64,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct SyncStats {
    pub files_indexed: usize,
    pub files_removed: usize,
    pub events_indexed: usize,
    pub rebuilt: bool,
}

#[derive(Deserialize)]
struct EventRow {
    id: Option<Value>,
    #[serde(default)]
    t: f64,
    #[serde(rename = "type")]
    kind: Option<String>,
    text: Option<String>,
    caption: Option<String>,
    who: Option<Value>,
}

struct EventsCursor {
    path: PathBuf,
    saved_offset: u64,
    saved_ino: u64,
    dirty: bool,
}

pub fn db_path(state_dir: &Path) -> PathBuf {
    state_dir.join("memory.db")
}
fn first_date(text: &str) -> String {
    DATE_RE.find(text).map(|m| m.as_str().to_string()).unwrap_or_default()
}
fn meta_get(c: &Conn, k: &str) -> Result<Option<String>, SqlErr> {
    c.query("SELECT value FROM meta WHERE key = ?1", &[Param::Str(k)], |st| st.text(0)).map(|mut v| v.pop())
}
fn meta_set(c: &Conn, k: &str, v: &str) -> Result<(), SqlErr> {
    c.exec("INSERT OR REPLACE INTO meta (key, value) VALUES (?1, ?2)", &[Param::Str(k), Param::Str(v)])
}

fn memory_files_dir() -> Option<PathBuf> {
    let home = crate::paths::home();
    let encoded: String = home.to_str()?.chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '-' }).collect();
    let base = std::env::var("CLAUDE_CONFIG_DIR")
        .ok()
        .filter(|s| !s.is_empty()) // lint: allow scoped-name
        .map(|s| PathBuf::from(crate::paths::expand(&s)))
        .unwrap_or_else(|| home.join(".claude")); // lint: allow scoped-name
    let dir = base.join("projects").join(encoded).join("memory");
    dir.is_dir().then_some(dir)
}

fn is_corrupt_err(rc: i32, msg: &str) -> bool {
    rc == SQLITE_CORRUPT || rc == SQLITE_NOTADB || {
        let low = msg.to_ascii_lowercase();
        ["malformed", "not a database", "corrupt", "disk image", "no such table"].iter().any(|k| low.contains(k))
    }
}

fn remove_db_files(path: &Path) {
    let _ = std::fs::remove_file(path);
    for suf in ["-wal", "-shm"] {
        let mut s = path.as_os_str().to_os_string();
        s.push(suf);
        let _ = std::fs::remove_file(PathBuf::from(s));
    }
}

fn collect_md_dir(dir: &Path, source: &'static str, out: &mut Vec<(&'static str, PathBuf)>) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    let mut paths: Vec<PathBuf> = entries
        .filter_map(Result::ok)
        .map(|e| e.path())
        .filter(|p| p.is_file() && p.extension().and_then(|s| s.to_str()) == Some("md"))
        .collect();
    paths.sort();
    out.extend(paths.into_iter().map(|p| (source, p)));
}

fn collect_sources(state_dir: &Path, extra_memory_dir: Option<&Path>) -> Vec<(&'static str, PathBuf)> {
    let mut out: Vec<_> = [("rules", "rules.md"), ("state", "state.md"), ("assets", "assets.md")]
        .into_iter()
        .map(|(s, n)| (s, state_dir.join(n)))
        .filter(|(_, p)| p.is_file())
        .collect();
    if out.is_empty() && state_dir.join("notes.md").is_file() {
        out.push(("state", state_dir.join("notes.md")));
    }
    collect_md_dir(&state_dir.join("notes-archive"), "archive", &mut out);
    collect_md_dir(&state_dir.join("research"), "research", &mut out);
    if let Some(dir) = extra_memory_dir {
        collect_md_dir(dir, "memory", &mut out);
    }
    out.extend(
        ["tasks.json", "tasks-archive.json"]
            .into_iter()
            .map(|n| ("tasks", state_dir.join(n)))
            .filter(|(_, p)| p.is_file()),
    );
    out
}

fn chunk_markdown(path: &Path, text: &str) -> Vec<(String, usize, String, String)> {
    let fname = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
    let fallback = first_date(fname);
    let (mut chunks, mut heading, mut start, mut body, mut chars) =
        (vec![], fname.to_string(), 1usize, String::new(), 0usize);
    let mut flush = |h: &str, st: usize, b: &mut String, ch: &mut usize| {
        let t = b.trim();
        if !t.is_empty() {
            let date = [first_date(h), first_date(t), fallback.clone()]
                .into_iter()
                .find(|d| !d.is_empty())
                .unwrap_or_default();
            chunks.push((h.to_string(), st, date, t.to_string()));
        }
        b.clear();
        *ch = 0;
    };
    for (idx, line) in text.lines().enumerate() {
        let (line_no, tr) = (idx + 1, line.trim_start());
        let hashes = tr.bytes().take_while(|&b| b == b'#').count();
        if (1..=6).contains(&hashes) && tr.as_bytes().get(hashes).is_some_and(u8::is_ascii_whitespace) {
            flush(&heading, start, &mut body, &mut chars);
            (heading, start) = (tr[hashes..].trim().into(), line_no);
        } else {
            let add = line.chars().count() + 1;
            if chars > 0 && chars + add > CHUNK_MAX_CHARS {
                flush(&heading, start, &mut body, &mut chars);
                start = line_no;
            }
            if body.is_empty() {
                start = line_no;
            }
        }
        body.push_str(line);
        body.push('\n');
        chars += line.chars().count() + 1;
    }
    flush(&heading, start, &mut body, &mut chars);
    chunks
}

fn insert_chunk(
    st: &mut Stmt<'_>,
    source: &str,
    path: &str,
    heading: &str,
    body: &str,
    line: usize,
    date: &str,
) -> Result<(), SqlErr> {
    st.run(&[
        Param::Str(source),
        Param::Str(path),
        Param::Str(heading),
        Param::Str(body),
        Param::I64(line as i64),
        Param::Str(date),
    ])
}

fn index_tasks_file(conn: &Conn, ins: &mut Stmt<'_>, path: &Path) -> Result<bool, SqlErr> {
    let fname = path.file_name().and_then(|n| n.to_str()).unwrap_or("tasks.json");
    let Ok(val) = std::fs::read(path).ok().and_then(|b| serde_json::from_slice::<Value>(&b).ok()).ok_or(()) else {
        return Ok(false);
    };
    let Some(arr) = val.as_array().or_else(|| val["tasks"].as_array()) else { return Ok(false) };
    conn.exec(
        "DELETE FROM chunks_fts WHERE source = 'tasks' AND heading LIKE ?1",
        &[Param::Str(&format!("{fname}:%"))],
    )?;
    for (idx, t) in arr.iter().enumerate() {
        let s = |k: &str| t[k].as_str().unwrap_or("");
        let heading = format!("{fname}: {} / {} / {}", s("project"), s("state"), s("owner"));
        let body = if s("note").is_empty() { s("title").into() } else { format!("{}\n{}", s("title"), s("note")) };
        let date = ["done_at", "updated", "since", "created"]
            .into_iter()
            .find_map(|k| t[k].as_f64().filter(|&v| v > 0.0).map(|ts| local_time(ts, "%Y-%m-%d")))
            .unwrap_or_default();
        insert_chunk(ins, "tasks", s("id"), &heading, &body, idx + 1, &date)?;
    }
    Ok(true)
}

fn index_events(conn: &Conn, ins: &mut Stmt<'_>, cur: &EventsCursor) -> Result<usize, SqlErr> {
    let mut file = match File::open(&cur.path) {
        Ok(f) => f,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            conn.exec_sql("DELETE FROM chunks_fts WHERE source = 'events'")?;
            for k in ["events_offset", "events_ino", "events_line"] {
                meta_set(conn, k, "0")?;
            }
            return Ok(0);
        }
        Err(_) => return Ok(0),
    };
    // fstat the opened handle so inode and size match the file being read.
    let Ok(meta) = file.metadata() else { return Ok(0) };
    let (size, ino) = (meta.len(), crate::util::dev_ino(&meta).1);
    let saved_line = meta_get(conn, "events_line")?.and_then(|s| s.parse::<usize>().ok()).unwrap_or(0);
    let (mut offset, mut line_no) = if cur.saved_ino != ino || size < cur.saved_offset {
        conn.exec_sql("DELETE FROM chunks_fts WHERE source = 'events'")?;
        (0, 0)
    } else if size == cur.saved_offset {
        return Ok(0);
    } else {
        (cur.saved_offset, saved_line)
    };
    if offset > 0 && file.seek(SeekFrom::Start(offset)).is_err() {
        conn.exec_sql("DELETE FROM chunks_fts WHERE source = 'events'")?;
        (offset, line_no) = (0, 0);
        let _ = file.seek(SeekFrom::Start(0));
    }
    let (mut reader, mut buf, mut indexed) =
        (BufReader::with_capacity(256 * 1024, file), Vec::with_capacity(4096), 0usize);
    loop {
        buf.clear();
        let Ok(n) = reader.read_until(b'\n', &mut buf) else { break };
        if n == 0 || !buf.ends_with(b"\n") {
            break;
        }
        offset += n as u64;
        line_no += 1;
        let tr = buf.trim_ascii();
        if tr.is_empty()
            || [
                b"{\"type\":\"tool\"".as_slice(),
                b"{\"type\":\"tool_result\"",
                b"{\"type\": \"tool\"",
                b"{\"type\": \"tool_result\"",
            ]
            .iter()
            .any(|p| tr.starts_with(p))
        {
            continue;
        }
        let Ok(row) = serde_json::from_slice::<EventRow>(tr) else { continue };
        let Some(kind) = row.kind.as_deref().filter(|k| EVENT_KINDS.contains(k)) else { continue };
        let parts: Vec<&str> = [row.text.as_deref(), row.caption.as_deref()]
            .into_iter()
            .flatten()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .collect();
        if parts.is_empty() {
            continue;
        }
        let eid = match row.id.as_ref() {
            Some(Value::Number(n)) => format!("event#{n}"),
            Some(Value::String(s)) if !s.is_empty() => format!("event#{s}"),
            _ => format!("events.jsonl:{line_no}"),
        };
        let who = row.who.as_ref().and_then(Value::as_str).unwrap_or("");
        let heading = if who.is_empty() { kind.into() } else { format!("{kind} ({who})") };
        let date = if row.t > 0.0 { local_time(row.t, "%Y-%m-%d") } else { String::new() };
        insert_chunk(ins, "events", &eid, &heading, &parts.join("\n"), line_no, &date)?;
        indexed += 1;
    }
    for (k, v) in
        [("events_offset", offset.to_string()), ("events_ino", ino.to_string()), ("events_line", line_no.to_string())]
    {
        meta_set(conn, k, &v)?;
    }
    Ok(indexed)
}

fn sync_inner(path: &Path, state_dir: &Path, extra_memory_dir: Option<&Path>) -> Result<SyncStats, SqlErr> {
    let conn = Conn::open(path, false, DB_BUSY_TIMEOUT_MS)?;
    conn.exec_sql(SCHEMA_SQL)?;
    let mut stats = SyncStats::default();
    if meta_get(&conn, "schema_version")?.as_deref() != Some(SCHEMA_VERSION) {
        conn.exec_sql("DELETE FROM chunks_fts; DELETE FROM file_state; DELETE FROM meta;")?;
        meta_set(&conn, "schema_version", SCHEMA_VERSION)?;
        stats.rebuilt = true;
    }
    let existing: HashMap<String, (i64, i64, String)> = conn
        .query("SELECT path, mtime_ns, size, source FROM file_state", &[], |st| {
            (st.text(0), (st.i64(1), st.i64(2), st.text(3)))
        })?
        .into_iter()
        .collect();
    let (mut dirty, mut seen) = (Vec::new(), HashSet::new());
    for (source, fpath) in collect_sources(state_dir, extra_memory_dir) {
        let key = fpath.to_string_lossy().into_owned();
        seen.insert(key.clone());
        let Ok(meta) = std::fs::metadata(&fpath) else { continue };
        let (_, _, secs, nsec) = crate::util::file_sig(&meta);
        let (mtime_ns, size) = (secs.saturating_mul(1_000_000_000).saturating_add(nsec), meta.len() as i64);
        if !existing.get(&key).is_some_and(|&(m, s, _)| m == mtime_ns && s == size) {
            dirty.push((source, fpath, key, mtime_ns, size));
        }
    }
    let removed: Vec<_> =
        existing.into_iter().filter(|(p, _)| !seen.contains(p)).map(|(p, (_, _, s))| (p, s)).collect();
    let ev_cur = {
        let ev_path = state_dir.join("events.jsonl");
        let saved_offset = meta_get(&conn, "events_offset")?.and_then(|s| s.parse::<u64>().ok()).unwrap_or(0);
        let saved_ino = meta_get(&conn, "events_ino")?.and_then(|s| s.parse::<u64>().ok()).unwrap_or(0);
        let dirty = match std::fs::metadata(&ev_path) {
            Ok(m) => m.len() != saved_offset || crate::util::dev_ino(&m).1 != saved_ino,
            Err(_) => saved_offset > 0 || saved_ino > 0,
        };
        EventsCursor { path: ev_path, saved_offset, saved_ino, dirty }
    };
    // Pre-check before BEGIN IMMEDIATE so unchanged syncs open no write transaction.
    if !stats.rebuilt && dirty.is_empty() && removed.is_empty() && !ev_cur.dirty {
        return Ok(stats);
    }
    conn.exec_sql("BEGIN IMMEDIATE")?;
    let res = (|| -> Result<(), SqlErr> {
        let mut ins = conn.prepare(
            "INSERT INTO chunks_fts (source, path, heading, body, line, date) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
        )?;
        for (source, fpath, key, mtime_ns, size) in dirty {
            if source == "tasks" {
                if !index_tasks_file(&conn, &mut ins, &fpath)? {
                    continue;
                }
            } else {
                let Ok(bytes) = std::fs::read(&fpath) else { continue };
                conn.exec("DELETE FROM chunks_fts WHERE path = ?1", &[Param::Str(&key)])?;
                for (h, line, date, body) in chunk_markdown(&fpath, &String::from_utf8_lossy(&bytes)) {
                    insert_chunk(&mut ins, source, &key, &h, &body, line, &date)?;
                }
            }
            conn.exec(
                "INSERT OR REPLACE INTO file_state (path, mtime_ns, size, source) VALUES (?1, ?2, ?3, ?4)",
                &[Param::Str(&key), Param::I64(mtime_ns), Param::I64(size), Param::Str(source)],
            )?;
            stats.files_indexed += 1;
        }
        for (old_path, old_source) in removed {
            if old_source == "tasks" {
                if let Some(fname) = Path::new(&old_path).file_name().and_then(|n| n.to_str()).filter(|s| !s.is_empty())
                {
                    conn.exec(
                        "DELETE FROM chunks_fts WHERE source = 'tasks' AND heading LIKE ?1",
                        &[Param::Str(&format!("{fname}:%"))],
                    )?;
                }
            } else {
                conn.exec("DELETE FROM chunks_fts WHERE path = ?1", &[Param::Str(&old_path)])?;
            }
            conn.exec("DELETE FROM file_state WHERE path = ?1", &[Param::Str(&old_path)])?;
            stats.files_removed += 1;
        }
        if ev_cur.dirty {
            stats.events_indexed = index_events(&conn, &mut ins, &ev_cur)?;
        }
        Ok(())
    })();
    match res {
        Ok(()) => {
            conn.exec_sql("COMMIT")?;
            Ok(stats)
        }
        Err(e) => {
            let _ = conn.exec_sql("ROLLBACK");
            Err(e)
        }
    }
}

fn with_recovery<T>(
    state_dir: &Path,
    extra: Option<&Path>,
    label: &str,
    lock: bool,
    mut op: impl FnMut(&Path) -> Result<T, SqlErr>,
    on_rebuild: impl FnOnce(&mut T),
) -> Result<T, String> {
    if SQLITE.is_none() {
        return Err("libsqlite3.so.0 is not available".into());
    }
    let path = db_path(state_dir);
    let _g = lock.then(|| SYNC_LOCK.lock().unwrap());
    match op(&path) {
        Ok(v) => Ok(v),
        Err((rc, msg)) if is_corrupt_err(rc, &msg) => {
            let _g2 = (!lock).then(|| SYNC_LOCK.lock().unwrap());
            remove_db_files(&path);
            if !lock {
                sync_inner(&path, state_dir, extra)
                    .map_err(|(r, m)| format!("memory index rebuild failed ({r}): {m}"))?;
                drop(_g2);
            }
            let mut out = op(&path).map_err(|(r, m)| format!("memory {label} failed ({r}): {m}"))?;
            on_rebuild(&mut out);
            Ok(out)
        }
        Err((rc, msg)) => Err(format!("memory {label} failed ({rc}): {msg}")),
    }
}

pub fn sync(state_dir: &Path) -> Result<SyncStats, String> {
    sync_with_memory_dir(state_dir, memory_files_dir().as_deref())
}
pub fn sync_with_memory_dir(state_dir: &Path, extra: Option<&Path>) -> Result<SyncStats, String> {
    with_recovery(state_dir, extra, "index sync", true, |p| sync_inner(p, state_dir, extra), |s| s.rebuilt = true)
}

fn query_tokens(query: &str) -> Vec<String> {
    let mut seen = HashSet::new();
    query
        .split(|c: char| !(c.is_alphanumeric() || matches!(c, '-' | '_' | '#' | '/')))
        .filter(|t| !t.is_empty() && seen.insert(t.to_ascii_lowercase()))
        .take(MAX_QUERY_TOKENS)
        .map(String::from)
        .collect()
}

fn fts_match_expr(tokens: &[String], use_or: bool) -> String {
    tokens.iter().map(|t| format!("\"{}\"", t.replace('"', "\"\""))).collect::<Vec<_>>().join(if use_or {
        " OR "
    } else {
        " "
    })
}

fn parse_scopes(scope: Option<&str>) -> Result<Vec<&'static str>, String> {
    let raw = scope.unwrap_or("").trim().to_ascii_lowercase();
    if raw.is_empty() || raw == "all" {
        return Ok(vec![]);
    }
    let mut out = vec![];
    for part in raw.split(',').map(str::trim).filter(|s| !s.is_empty()) {
        let Some(&k) = SCOPES.iter().find(|&&s| s == part) else {
            return Err(format!("unknown scope '{part}'; expected all or one of: {}", SCOPES.join(", ")));
        };
        if !out.contains(&k) {
            out.push(k);
        }
    }
    Ok(out)
}

fn excerpt_around(body: &str, tokens: &[String]) -> String {
    let collapsed = body.split_whitespace().collect::<Vec<_>>().join(" ");
    let total = collapsed.chars().count();
    if total <= 220 {
        return collapsed;
    }
    let low = collapsed.to_ascii_lowercase();
    let mb = tokens.iter().filter_map(|t| low.find(&t.to_ascii_lowercase())).min().unwrap_or(0);
    let start = collapsed[..mb.min(collapsed.len())].chars().count().saturating_sub(60);
    let end = (start + 220).min(total);
    let mid: String = collapsed.chars().skip(start).take(end - start).collect();
    format!("{}{mid}{}", if start > 0 { "..." } else { "" }, if end < total { "..." } else { "" })
}

fn run_query(
    path: &Path,
    match_expr: &str,
    scopes: &[&'static str],
    limit: usize,
    tokens: &[String],
) -> Result<Vec<Hit>, SqlErr> {
    let conn = Conn::open(path, true, DB_BUSY_TIMEOUT_MS)?;
    let clause = if scopes.is_empty() {
        String::new()
    } else {
        format!(" AND source IN ({})", (0..scopes.len()).map(|i| format!("?{}", i + 2)).collect::<Vec<_>>().join(", "))
    };
    let sql = format!(
        "SELECT source, path, heading, body, line, date, bm25(chunks_fts) AS score FROM chunks_fts WHERE chunks_fts MATCH ?1{clause} ORDER BY score LIMIT ?{}",
        scopes.len() + 2
    );
    let mut params = Vec::with_capacity(scopes.len() + 2);
    params.push(Param::Str(match_expr));
    params.extend(scopes.iter().map(|&sc| Param::Str(sc)));
    params.push(Param::I64(limit as i64));
    conn.query(&sql, &params, |st| Hit {
        source: st.text(0),
        path: st.text(1),
        heading: st.text(2),
        line: st.i64(4).max(1) as usize,
        date: st.text(5),
        excerpt: excerpt_around(&st.text(3), tokens),
        score: st.f64(6),
    })
}

pub fn search(state_dir: &Path, query: &str, scope: Option<&str>, limit: usize) -> Result<Vec<Hit>, String> {
    search_with_memory_dir(state_dir, memory_files_dir().as_deref(), query, scope, limit)
}

pub fn search_with_memory_dir(
    state_dir: &Path,
    extra: Option<&Path>,
    query: &str,
    scope: Option<&str>,
    limit: usize,
) -> Result<Vec<Hit>, String> {
    let tokens = query_tokens(query);
    if tokens.is_empty() {
        return Ok(vec![]);
    }
    let (scopes, lim) = (parse_scopes(scope)?, limit.clamp(1, MAX_LIMIT));
    sync_with_memory_dir(state_dir, extra)?;
    let and_expr = fts_match_expr(&tokens, false);
    let mut hits =
        with_recovery(state_dir, extra, "query", false, |p| run_query(p, &and_expr, &scopes, lim, &tokens), |_| {})?;
    if hits.is_empty() && tokens.len() > 1 {
        hits = run_query(&db_path(state_dir), &fts_match_expr(&tokens, true), &scopes, lim, &tokens)
            .map_err(|(r, m)| format!("memory query failed ({r}): {m}"))?;
    }
    Ok(hits)
}

pub fn format_hits(hits: &[Hit]) -> String {
    if hits.is_empty() {
        return "No matches.".into();
    }
    let today = NaiveDate::parse_from_str(&local_time(crate::util::now(), "%Y-%m-%d"), "%Y-%m-%d").ok();
    hits.iter()
        .enumerate()
        .map(|(i, h)| {
            let loc = if matches!(h.source.as_str(), "tasks" | "events") {
                h.path.clone()
            } else {
                format!("{}:{}", h.path, h.line)
            };
            let stale = h.source == "state"
                && today
                    .zip(NaiveDate::parse_from_str(&h.date, "%Y-%m-%d").ok())
                    .is_some_and(|(t, d)| (t - d).num_days() > crate::recall::STATE_STALE_DAYS);
            let date = if h.date.is_empty() {
                String::new()
            } else {
                format!(" ({}{})", h.date, if stale { " stale" } else { "" })
            };
            format!("{}. [{}] {loc}{date} | {}", i + 1, h.source, h.excerpt)
        })
        .collect::<Vec<_>>()
        .join("\n")
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::io::Write;

    fn temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("seimei-memory-{tag}-{}", crate::util::uuid4()));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn fts5_indexes_all_corpora_and_preserves_special_tokens() {
        let dir = temp_dir("index");
        let mem = temp_dir("extmem");
        std::fs::create_dir_all(dir.join("research")).unwrap();
        std::fs::create_dir_all(dir.join("notes-archive")).unwrap();
        std::fs::write(dir.join("rules.md"), "# Rules\n- Keep replies concise.\n").unwrap();
        std::fs::write(dir.join("state.md"), "# alpha (2026-12-24)\nWorking on suite-alpha-v2.\n").unwrap();
        std::fs::write(
            dir.join("assets.md"),
            "eval-suite-x | /srv/eval-suite-x | real eval suite | rotating OIDC token rule | 2026-12-24\n",
        )
        .unwrap();
        std::fs::write(dir.join("research/notes.md"), "# Hardware\nTarget chip devnode-42 runs fast.\n").unwrap();
        std::fs::write(dir.join("notes-archive/2026-11.md"), "# Old\nArchived widget note.\n").unwrap();
        std::fs::write(mem.join("index-gpu.md"), "# GPU\nCheck driver flags for devnode-42.\n").unwrap();
        std::fs::write(
            dir.join("tasks.json"),
            r##"{"tasks":[{"id":"#101","title":"Verify eval-suite-x","project":"proj","owner":"seimei","state":"done","note":"passed 10/10"}]}"##,
        )
        .unwrap();
        std::fs::write(
            dir.join("events.jsonl"),
            concat!(
                "{\"id\":1,\"t\":1766500000,\"type\":\"tool\",\"text\":\"ignored tool noise devnode-42\"}\n",
                "{\"id\":2,\"t\":1766500001,\"type\":\"tool_result\",\"text\":\"ignored result devnode-42\"}\n",
                "{\"id\":3,\"t\":1766500002,\"type\":\"user\",\"text\":\"remember eval-suite-x and #101\"}\n"
            ),
        )
        .unwrap();

        let first = sync_with_memory_dir(&dir, Some(&mem)).unwrap();
        assert!(first.rebuilt);
        assert_eq!(first.events_indexed, 1, "tool/tool_result rows must be skipped");

        let hits = search_with_memory_dir(&dir, Some(&mem), "eval-suite-x", None, 8).unwrap();
        assert!(hits.iter().any(|h| h.source == "assets"), "{hits:?}");
        assert!(hits.iter().any(|h| h.source == "tasks" && h.path == "#101"), "{hits:?}");
        assert!(hits.iter().any(|h| h.source == "events" && h.path == "event#3"), "{hits:?}");

        let id_hits = search_with_memory_dir(&dir, Some(&mem), "#101", Some("tasks"), 5).unwrap();
        assert_eq!(id_hits.len(), 1, "{id_hits:?}");
        assert_eq!(id_hits[0].path, "#101");

        let oidc_hits = search_with_memory_dir(&dir, Some(&mem), "OIDC", Some("assets"), 5).unwrap();
        assert_eq!(oidc_hits.len(), 1, "{oidc_hits:?}");

        let hw_hits = search_with_memory_dir(&dir, Some(&mem), "devnode-42", None, 10).unwrap();
        assert!(hw_hits.iter().all(|h| h.source != "events"), "tool noise must not index: {hw_hits:?}");
        assert!(hw_hits.iter().any(|h| h.source == "research"));
        assert!(hw_hits.iter().any(|h| h.source == "memory"));

        let second = sync_with_memory_dir(&dir, Some(&mem)).unwrap();
        assert!(!second.rebuilt);
        assert_eq!(second.files_indexed, 0);
        assert_eq!(second.events_indexed, 0);

        let mut f = std::fs::OpenOptions::new().append(true).open(dir.join("events.jsonl")).unwrap();
        writeln!(f, "{{\"id\":4,\"t\":1766500010,\"type\":\"assistant\",\"text\":\"fresh append token xyz99\"}}")
            .unwrap();
        let third = sync_with_memory_dir(&dir, Some(&mem)).unwrap();
        assert_eq!(third.events_indexed, 1);
        let app_hits = search_with_memory_dir(&dir, Some(&mem), "xyz99", Some("events"), 5).unwrap();
        assert_eq!(app_hits.len(), 1);
        assert_eq!(app_hits[0].path, "event#4");

        std::fs::remove_file(dir.join("notes-archive/2026-11.md")).unwrap();
        let fourth = sync_with_memory_dir(&dir, Some(&mem)).unwrap();
        assert_eq!(fourth.files_removed, 1);
        assert!(search_with_memory_dir(&dir, Some(&mem), "widget", Some("archive"), 5).unwrap().is_empty());

        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::remove_dir_all(&mem);
    }

    #[test]
    fn corrupt_db_rebuilds_cleanly() {
        let dir = temp_dir("corrupt");
        std::fs::write(dir.join("assets.md"), "alpha-asset | /tmp | test | ok | 2026-12-24\n").unwrap();
        let first = sync_with_memory_dir(&dir, None).unwrap();
        assert!(first.rebuilt);

        std::fs::write(db_path(&dir), b"not a valid sqlite database file at all!").unwrap();
        let hits = search_with_memory_dir(&dir, None, "alpha-asset", None, 5).unwrap();
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].source, "assets");

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn reserved_fts_words_and_invalid_scope_are_safe() {
        let dir = temp_dir("syntax");
        std::fs::write(dir.join("rules.md"), "# Rules\nUse OR and NOT carefully.\n").unwrap();
        let hits = search_with_memory_dir(&dir, None, "OR \"NOT\" NEAR:*", None, 5).unwrap();
        assert!(!hits.is_empty());
        assert!(search_with_memory_dir(&dir, None, "rules", Some("bogus"), 5).is_err());

        let huge = (0..500).map(|i| format!("tok{i}")).collect::<Vec<_>>().join(" ") + " OR rules";
        assert_eq!(query_tokens(&huge).len(), MAX_QUERY_TOKENS);
        assert!(search_with_memory_dir(&dir, None, &huge, None, 5).is_ok());
        assert!(search_with_memory_dir(&dir, None, "\"\" () * : ^ ' --- ### ///", None, 5).is_ok());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn legacy_notes_indexed_and_bad_tasks_json_preserves_index() {
        let dir = temp_dir("legacy-and-tasks");
        std::fs::write(dir.join("notes.md"), "# Legacy\nUnique legacy token zephyr77.\n").unwrap();
        std::fs::write(
            dir.join("tasks.json"),
            r##"{"tasks":[{"id":"#55","title":"Keep tasks safe","project":"demo","owner":"seimei","state":"open"}]}"##,
        )
        .unwrap();
        let hits = search_with_memory_dir(&dir, None, "zephyr77", Some("state"), 5).unwrap();
        assert_eq!(hits.len(), 1);
        let thits = search_with_memory_dir(&dir, None, "#55", Some("tasks"), 5).unwrap();
        assert_eq!(thits.len(), 1);

        std::thread::sleep(std::time::Duration::from_millis(15));
        std::fs::write(dir.join("tasks.json"), b"{not valid json").unwrap();
        let still = search_with_memory_dir(&dir, None, "#55", Some("tasks"), 5).unwrap();
        assert_eq!(still.len(), 1, "transient parse failure must preserve indexed tasks");

        std::thread::sleep(std::time::Duration::from_millis(15));
        std::fs::write(
            dir.join("tasks.json"),
            r##"{"tasks":[{"id":"#56","title":"Recovered task","project":"demo","owner":"seimei","state":"open"}]}"##,
        )
        .unwrap();
        let rec = search_with_memory_dir(&dir, None, "#56", Some("tasks"), 5).unwrap();
        assert_eq!(rec.len(), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    #[ignore = "reads SEIMEI_RECALL_DIR for live index verification"]
    fn live_recall_smoke() {
        let dir = PathBuf::from(std::env::var("SEIMEI_RECALL_DIR").expect("SEIMEI_RECALL_DIR"));
        let queries = std::env::var("SEIMEI_RECALL_Q").unwrap_or_default();
        let t0 = std::time::Instant::now();
        let stats = sync(&dir).unwrap();
        let sync_ms = t0.elapsed().as_secs_f64() * 1000.0;
        let db_size = std::fs::metadata(db_path(&dir)).map(|m| m.len()).unwrap_or(0);
        println!(
            "sync: {sync_ms:.1} ms | db={db_size} B ({:.2} MiB) | files={} removed={} events={} rebuilt={}",
            db_size as f64 / (1024.0 * 1024.0),
            stats.files_indexed,
            stats.files_removed,
            stats.events_indexed,
            stats.rebuilt
        );
        let t1 = std::time::Instant::now();
        let noop = sync(&dir).unwrap();
        println!(
            "noop sync: {:.1} ms | files={} events={}",
            t1.elapsed().as_secs_f64() * 1000.0,
            noop.files_indexed,
            noop.events_indexed
        );
        for q in queries.split('|').map(str::trim).filter(|s| !s.is_empty()) {
            let qt = std::time::Instant::now();
            let hits = search(&dir, q, None, 5).unwrap();
            let q_ms = qt.elapsed().as_secs_f64() * 1000.0;
            println!("\nquery={q:?} ({q_ms:.2} ms, {} hits):\n{}", hits.len(), format_hits(&hits));
        }
    }
}
