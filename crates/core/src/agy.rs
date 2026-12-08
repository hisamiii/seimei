//! The user's sessions in Antigravity CLI (`agy`): found by the presence locks its processes hold, read from its transcript on disk.
//! seimei never writes there: a message goes into the session's terminal window instead.

use std::collections::{BTreeMap, HashMap, VecDeque};
use std::ffi::{CStr, CString, c_char, c_int, c_void};
use std::io::{BufRead, BufReader, Seek, SeekFrom};
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, LazyLock, Mutex};
use std::time::{Duration, Instant};

use seimei_proto::BoxFuture;
use serde_json::{Map, Value, json};

use crate::cost::Spend;
use crate::sessions::{self, Live, OpenCall, Own, Pending, SendOutcome, SessionSource};
use crate::transcripts::summary;
use crate::util::{as_text, chars, mtime, now};
use crate::workers::Agent;

/// The kind its rows carry in the session list.
pub const KIND: &str = "agy";
/// Synthetic PID key band for Antigravity CLI sessions.
const BAND: i64 = 3;
/// The name the Usage tab shows for its quota and tokens.
pub const TITLE: &str = "Antigravity";
/// Antigravity's question tool: an open call is a question waiting for the user.
const ASK: &str = "ask_question";
/// A tool result on the page, at most.
const RESULT: usize = 16000;
/// Maximum characters kept per user prompt, thought, and assistant reply on the page.
const USER_CHARS: usize = 16000;
const THOUGHT_CHARS: usize = 30000;
const ASSISTANT_CHARS: usize = 40000;
/// Tail read from a transcript for peeks and pages.
const TAIL: u64 = 16 << 20;
/// Tail read from a transcript for list rows and briefs.
const BRIEF_TAIL: u64 = 512 << 10;
/// Maximum timeline events returned per session page response (matching `sessions::timeline` and client `PAGE_KEEP`).
const PAGE_EVENTS: usize = 400;
/// Maximum entries kept in the per-path brief cache.
const BRIEF_CACHE_CAP: usize = 32;
/// Maximum entries kept in the parsed tail-step cache for active views.
const STEPS_CACHE_CAP: usize = 2;
/// Maximum entries kept in the live SQLite tail cache.
const DB_TAIL_CACHE_CAP: usize = 16;
/// Maximum entries kept in the incremental transcript cursor cache.
const CURSOR_CACHE_CAP: usize = 64;
/// Maximum recent `PLANNER_RESPONSE` steps retained per cursor for incremental cache checks.
const CURSOR_STEPS_CAP: usize = 32;
/// Maximum unflushed steps read from SQLite in one tail query.
const DB_TAIL_LIMIT: i64 = 128;
/// SQLite busy timeout in milliseconds for read-only WAL queries.
const DB_BUSY_TIMEOUT_MS: c_int = 200;
/// Drop cached full-tail steps after two idle minutes so inactive views return heap memory.
const STEPS_CACHE_IDLE: Duration = Duration::from_secs(120);

/// Cached list-row summary derived from a transcript and its live SQLite WAL tail.
#[derive(Clone)]
struct CachedBrief {
    tr_stamp: u64,
    db_stamp: u64,
    wal_stamp: u64,
    len: u64,
    used: Instant,
    base_tail: Vec<Value>,
    base_line: String,
    base_model: Option<String>,
    base_last_t: Option<f64>,
    last_t: Option<f64>,
    status: String,
    brief: Value,
    model: Option<String>,
}

impl CachedBrief {
    fn empty() -> CachedBrief {
        CachedBrief {
            tr_stamp: 0,
            db_stamp: 0,
            wal_stamp: 0,
            len: 0,
            used: Instant::now(),
            base_tail: vec![],
            base_line: String::new(),
            base_model: None,
            base_last_t: None,
            last_t: None,
            status: "idle".into(),
            brief: brief(&[]),
            model: None,
        }
    }
}

struct CachedSteps {
    stamp: u64,
    used: Instant,
    steps: Arc<Vec<Value>>,
}

struct CachedDbTail {
    db_stamp: u64,
    wal_stamp: u64,
    after_idx: i64,
    used: Instant,
    steps: Arc<Vec<Value>>,
}

#[derive(Clone)]
struct TranscriptCursor {
    dev: u64,
    ino: u64,
    byte_offset: u64,
    checkpoints: usize,
    context_used: i64,
    totals: BTreeMap<String, [i64; 3]>,
    last_step_index: Option<u64>,
    recent_steps: VecDeque<StepUsage>,
    recent_truncated: bool,
    used: Instant,
}

impl TranscriptCursor {
    fn new(dev: u64, ino: u64) -> TranscriptCursor {
        TranscriptCursor {
            dev,
            ino,
            byte_offset: 0,
            checkpoints: 0,
            context_used: 0,
            totals: BTreeMap::new(),
            last_step_index: None,
            recent_steps: VecDeque::new(),
            recent_truncated: false,
            used: Instant::now(),
        }
    }
}

static BRIEF_CACHE: LazyLock<Mutex<HashMap<PathBuf, CachedBrief>>> = LazyLock::new(Default::default);
static STEPS_CACHE: LazyLock<Mutex<HashMap<PathBuf, CachedSteps>>> = LazyLock::new(Default::default);
static DB_TAIL_CACHE: LazyLock<Mutex<HashMap<PathBuf, CachedDbTail>>> = LazyLock::new(Default::default);
static CURSOR_CACHE: LazyLock<Mutex<HashMap<PathBuf, TranscriptCursor>>> = LazyLock::new(Default::default);

#[cfg(test)]
static BRIEF_READS: LazyLock<Mutex<HashMap<PathBuf, usize>>> = LazyLock::new(Default::default);
#[cfg(test)]
static STEPS_READS: LazyLock<Mutex<HashMap<PathBuf, usize>>> = LazyLock::new(Default::default);
#[cfg(test)]
static DB_READS: LazyLock<Mutex<HashMap<PathBuf, usize>>> = LazyLock::new(Default::default);
#[cfg(test)]
static CURSOR_BYTES_READ: LazyLock<Mutex<HashMap<PathBuf, u64>>> = LazyLock::new(Default::default);

/// Drop stale parsed transcript, brief, and SQLite tails so inactive session views return heap memory.
pub fn evict_idle() {
    let mut steps = STEPS_CACHE.lock().unwrap();
    steps.retain(|_, v| v.used.elapsed() < STEPS_CACHE_IDLE);
    steps.shrink_to_fit();
    drop(steps);
    let mut db = DB_TAIL_CACHE.lock().unwrap();
    db.retain(|_, v| v.used.elapsed() < STEPS_CACHE_IDLE);
    db.shrink_to_fit();
    drop(db);
    let mut briefs = BRIEF_CACHE.lock().unwrap();
    briefs.retain(|_, v| v.used.elapsed() < STEPS_CACHE_IDLE);
    briefs.shrink_to_fit();
    drop(briefs);
    for c in CURSOR_CACHE.lock().unwrap().values_mut() {
        if c.used.elapsed() >= STEPS_CACHE_IDLE && c.recent_steps.len() > 1 {
            let keep = c.recent_steps.pop_back();
            c.recent_steps.clear();
            c.recent_steps.shrink_to_fit();
            if let Some(last) = keep {
                c.recent_steps.push_back(last);
            }
            c.recent_truncated = true;
        }
    }
}

/// SessionSource implementation for Antigravity CLI.
pub struct Source;
pub static SOURCE: Source = Source;
/// Subcommands of `agy` that are not interactive TUI sessions.
const SUBCOMMANDS: [&str; 14] = [
    "acp",
    "agent",
    "agents",
    "changelog",
    "conversations",
    "help",
    "install",
    "mcp",
    "mic-serve",
    "models",
    "plugin",
    "plugins",
    "remote-control",
    "update",
];

/// A session a running `agy` TUI process holds open.
pub struct Held {
    pub pid: i64,
    /// Antigravity's app data dir (default `~/.gemini/antigravity-cli`).
    pub root: PathBuf,
    pub sid: String,
}

/// An interactive `agy` command line: the `agy` binary without a non-interactive subcommand like `acp`.
fn is_agy(args: &[String]) -> bool {
    let first = args.first().and_then(|a| Path::new(a.trim()).file_name()).and_then(|n| n.to_str()).unwrap_or("");
    if first != "agy" {
        return false;
    }
    !args.get(1).is_some_and(|a| SUBCOMMANDS.contains(&a.as_str()))
}

/// The app data dir and conversation id of an open file, when it is a presence lock: `<root>/presence/<id>.lock`.
fn presence_session(path: &Path) -> Option<(PathBuf, String)> {
    let sid = path.file_name()?.to_str()?.strip_suffix(".lock")?;
    let presence = path.parent()?;
    if presence.file_name()? != "presence"
        || sid.is_empty()
        || !sid.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
    {
        return None;
    }
    Some((presence.parent()?.to_path_buf(), sid.to_string()))
}

/// Every interactive session a running `agy` process holds the presence lock of.
pub fn held() -> Vec<Held> {
    sessions::scan_proc_fds(is_agy, |pid, links, out| {
        for link in links {
            if let Some((root, sid)) = presence_session(&link) {
                out.push(Held { pid, root, sid });
            }
        }
    })
}

/// Whether a session list key is an `agy` session's.
pub fn is_key(pid: i64) -> bool {
    sessions::in_key_band(BAND, pid)
}

/// The key an `agy` session's row has in the session list: above real pids, dsh keys and Vibe keys, stable across scans.
pub fn key(sid: &str) -> i64 {
    sessions::synthetic_key(BAND, sid)
}

/// Path to the conversation's compact transcript JSONL.
fn transcript_path(root: &Path, sid: &str) -> PathBuf {
    root.join("brain").join(sid).join(".system_generated/logs/transcript.jsonl")
}

/// Path to the conversation's full (untruncated) transcript JSONL.
fn full_transcript_path(root: &Path, sid: &str) -> PathBuf {
    root.join("brain").join(sid).join(".system_generated/logs/transcript_full.jsonl")
}

/// Prefer `transcript_full.jsonl` for viewing, falling back to `transcript.jsonl`.
fn view_transcript_path(root: &Path, sid: &str) -> PathBuf {
    let full = full_transcript_path(root, sid);
    if full.exists() { full } else { transcript_path(root, sid) }
}

/// Path to the conversation's live SQLite database (`<root>/conversations/<sid>.db`).
fn db_path(root: &Path, sid: &str) -> PathBuf {
    root.join("conversations").join(format!("{sid}.db"))
}

/// Path to the SQLite WAL file next to `db`.
fn wal_path(db: &Path) -> PathBuf {
    let mut s = db.as_os_str().to_os_string();
    s.push("-wal");
    PathBuf::from(s)
}

/// File stamps for `<sid>.db` and `<sid>.db-wal`.
fn db_stamps(db: &Path) -> (u64, u64) {
    (sessions::file_stamp(db), sessions::file_stamp(&wal_path(db)))
}

/// Derive the conversation SQLite path from a session row's metadata or transcript path.
fn db_of(row: &Live) -> Option<PathBuf> {
    if let Some(p) = row.rec["agy"]["db"].as_str().filter(|s| !s.is_empty()) {
        return Some(PathBuf::from(p));
    }
    let tr = row.rec["agy"]["transcript"].as_str().map(Path::new)?;
    let logs = tr.parent()?;
    if logs.file_name()? != "logs" {
        return None;
    }
    let sys = logs.parent()?;
    if sys.file_name()? != ".system_generated" {
        return None;
    }
    let sid_dir = sys.parent()?;
    let sid = sid_dir.file_name()?.to_str()?;
    let brain = sid_dir.parent()?;
    if brain.file_name()? != "brain" {
        return None;
    }
    Some(db_path(brain.parent()?, sid))
}

/// Read-only `libsqlite3.so.0` C API loaded dynamically so the binary carries no extra link dependency.
struct SqliteApi {
    open_v2: unsafe extern "C" fn(*const c_char, *mut *mut c_void, c_int, *const c_char) -> c_int,
    close_v2: unsafe extern "C" fn(*mut c_void) -> c_int,
    busy_timeout: unsafe extern "C" fn(*mut c_void, c_int) -> c_int,
    prepare_v2: unsafe extern "C" fn(*mut c_void, *const c_char, c_int, *mut *mut c_void, *mut *const c_char) -> c_int,
    bind_int64: unsafe extern "C" fn(*mut c_void, c_int, i64) -> c_int,
    step: unsafe extern "C" fn(*mut c_void) -> c_int,
    column_int64: unsafe extern "C" fn(*mut c_void, c_int) -> i64,
    column_blob: unsafe extern "C" fn(*mut c_void, c_int) -> *const c_void,
    column_bytes: unsafe extern "C" fn(*mut c_void, c_int) -> c_int,
    finalize: unsafe extern "C" fn(*mut c_void) -> c_int,
}

const SQLITE_OK: c_int = 0;
const SQLITE_ROW: c_int = 100;
const SQLITE_OPEN_READONLY: c_int = 0x0000_0001;
const SQLITE_OPEN_URI: c_int = 0x0000_0040;

static SQLITE: LazyLock<Option<SqliteApi>> = LazyLock::new(SqliteApi::load);

impl SqliteApi {
    fn load() -> Option<SqliteApi> {
        unsafe fn sym<T: Copy>(handle: *mut c_void, name: &CStr) -> Option<T> {
            let p = unsafe { libc::dlsym(handle, name.as_ptr()) };
            if p.is_null() { None } else { Some(unsafe { std::mem::transmute_copy(&p) }) }
        }
        let handle = [c"libsqlite3.so.0", c"libsqlite3.so"].into_iter().find_map(|name| {
            let h = unsafe { libc::dlopen(name.as_ptr(), libc::RTLD_LAZY | libc::RTLD_LOCAL) };
            (!h.is_null()).then_some(h)
        })?;
        // Keep the shared library loaded for the process lifetime.
        unsafe {
            Some(SqliteApi {
                open_v2: sym(handle, c"sqlite3_open_v2")?,
                close_v2: sym(handle, c"sqlite3_close_v2")?,
                busy_timeout: sym(handle, c"sqlite3_busy_timeout")?,
                prepare_v2: sym(handle, c"sqlite3_prepare_v2")?,
                bind_int64: sym(handle, c"sqlite3_bind_int64")?,
                step: sym(handle, c"sqlite3_step")?,
                column_int64: sym(handle, c"sqlite3_column_int64")?,
                column_blob: sym(handle, c"sqlite3_column_blob")?,
                column_bytes: sym(handle, c"sqlite3_column_bytes")?,
                finalize: sym(handle, c"sqlite3_finalize")?,
            })
        }
    }

    /// Query `steps` rows with `idx > after_idx` in ascending index order, strictly read-only.
    fn query_steps_after(&self, path: &Path, after_idx: i64) -> Option<Vec<Value>> {
        let uri = sqlite_ro_uri(path)?;
        let mut raw_db: *mut c_void = std::ptr::null_mut();
        let rc = unsafe {
            (self.open_v2)(uri.as_ptr(), &mut raw_db, SQLITE_OPEN_READONLY | SQLITE_OPEN_URI, std::ptr::null())
        };
        let conn = SqliteConn { api: self, db: raw_db };
        if rc != SQLITE_OK || conn.db.is_null() {
            return None;
        }
        unsafe { (self.busy_timeout)(conn.db, DB_BUSY_TIMEOUT_MS) };
        let sql = c"SELECT idx, step_type, status, step_payload FROM steps WHERE idx > ?1 ORDER BY idx DESC LIMIT ?2";
        let mut raw_stmt: *mut c_void = std::ptr::null_mut();
        let rc = unsafe { (self.prepare_v2)(conn.db, sql.as_ptr(), -1, &mut raw_stmt, std::ptr::null_mut()) };
        let stmt = SqliteStmt { api: self, stmt: raw_stmt };
        if rc != SQLITE_OK || stmt.stmt.is_null() {
            return None;
        }
        if unsafe { (self.bind_int64)(stmt.stmt, 1, after_idx) } != SQLITE_OK
            || unsafe { (self.bind_int64)(stmt.stmt, 2, DB_TAIL_LIMIT) } != SQLITE_OK
        {
            return None;
        }
        let mut out = vec![];
        while unsafe { (self.step)(stmt.stmt) } == SQLITE_ROW {
            let idx = unsafe { (self.column_int64)(stmt.stmt, 0) };
            let step_type = unsafe { (self.column_int64)(stmt.stmt, 1) };
            let status = unsafe { (self.column_int64)(stmt.stmt, 2) };
            let ptr = unsafe { (self.column_blob)(stmt.stmt, 3) };
            let len = unsafe { (self.column_bytes)(stmt.stmt, 3) };
            let payload = if !ptr.is_null() && len > 0 {
                unsafe { std::slice::from_raw_parts(ptr.cast::<u8>(), len as usize) }
            } else {
                &[]
            };
            if idx >= 0
                && let Some(step) = decode_db_step(idx as u64, step_type, status, payload)
            {
                out.push(step);
            }
        }
        out.reverse();
        Some(out)
    }
}

struct SqliteConn<'a> {
    api: &'a SqliteApi,
    db: *mut c_void,
}

impl Drop for SqliteConn<'_> {
    fn drop(&mut self) {
        if !self.db.is_null() {
            unsafe { (self.api.close_v2)(self.db) };
        }
    }
}

struct SqliteStmt<'a> {
    api: &'a SqliteApi,
    stmt: *mut c_void,
}

impl Drop for SqliteStmt<'_> {
    fn drop(&mut self) {
        if !self.stmt.is_null() {
            unsafe { (self.api.finalize)(self.stmt) };
        }
    }
}

/// Build a read-only SQLite URI (`file:<encoded>?mode=ro`) for `path`.
fn sqlite_ro_uri(path: &Path) -> Option<CString> {
    let raw = path.to_str()?;
    let mut uri = String::with_capacity(raw.len() + 16);
    uri.push_str("file:");
    for b in raw.bytes() {
        match b {
            b'%' => uri.push_str("%25"),
            b'?' => uri.push_str("%3f"),
            b'#' => uri.push_str("%23"),
            0 => return None,
            _ => uri.push(b as char),
        }
    }
    uri.push_str("?mode=ro");
    CString::new(uri).ok()
}

/// Minimal protobuf wire-format value for decoding `steps.step_payload` without extra crates.
enum WireVal<'a> {
    Varint(u64),
    Bytes(&'a [u8]),
    Fixed,
}

fn decode_varint(buf: &[u8], pos: &mut usize) -> Option<u64> {
    let mut out = 0u64;
    let mut shift = 0u32;
    while *pos < buf.len() {
        let b = buf[*pos];
        *pos += 1;
        out |= u64::from(b & 0x7f) << shift;
        if b & 0x80 == 0 {
            return Some(out);
        }
        shift += 7;
        if shift >= 64 {
            return None;
        }
    }
    None
}

struct PbIter<'a> {
    buf: &'a [u8],
    pos: usize,
}

impl<'a> PbIter<'a> {
    fn new(buf: &'a [u8]) -> PbIter<'a> {
        PbIter { buf, pos: 0 }
    }
}

impl<'a> Iterator for PbIter<'a> {
    type Item = (u32, WireVal<'a>);

    fn next(&mut self) -> Option<Self::Item> {
        if self.pos >= self.buf.len() {
            return None;
        }
        let tag = decode_varint(self.buf, &mut self.pos)?;
        let field = (tag >> 3) as u32;
        if field == 0 {
            self.pos = self.buf.len();
            return None;
        }
        let val = match tag & 7 {
            0 => WireVal::Varint(decode_varint(self.buf, &mut self.pos)?),
            1 => {
                if self.pos + 8 > self.buf.len() {
                    self.pos = self.buf.len();
                    return None;
                }
                self.pos += 8;
                WireVal::Fixed
            }
            2 => {
                let len = usize::try_from(decode_varint(self.buf, &mut self.pos)?).ok()?;
                let end = self.pos.checked_add(len)?;
                if end > self.buf.len() {
                    self.pos = self.buf.len();
                    return None;
                }
                let slice = &self.buf[self.pos..end];
                self.pos = end;
                WireVal::Bytes(slice)
            }
            5 => {
                if self.pos + 4 > self.buf.len() {
                    self.pos = self.buf.len();
                    return None;
                }
                self.pos += 4;
                WireVal::Fixed
            }
            _ => {
                self.pos = self.buf.len();
                return None;
            }
        };
        Some((field, val))
    }
}

fn pb_string(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

fn pb_timestamp(bytes: &[u8]) -> Option<String> {
    let (mut secs, mut nanos) = (0i64, 0u32);
    let mut saw_secs = false;
    for (f, v) in PbIter::new(bytes) {
        if let WireVal::Varint(n) = v {
            match f {
                1 => {
                    secs = n as i64;
                    saw_secs = true;
                }
                2 => nanos = (n as u32).min(999_999_999),
                _ => {}
            }
        }
    }
    if !saw_secs || secs <= 0 {
        return None;
    }
    chrono::DateTime::from_timestamp(secs, nanos).map(|dt| dt.to_rfc3339_opts(chrono::SecondsFormat::Secs, true))
}

fn pb_first_str(bytes: &[u8], fields: &[u32]) -> String {
    for want in fields {
        for (f, v) in PbIter::new(bytes) {
            if f == *want
                && let WireVal::Bytes(b) = v
                && !b.is_empty()
            {
                return pb_string(b);
            }
        }
    }
    String::new()
}

fn db_step_type(code: i64) -> Option<&'static str> {
    match code {
        14 => Some("USER_INPUT"),
        15 => Some("PLANNER_RESPONSE"),
        17 => Some("ERROR_MESSAGE"),
        23 => Some("CHECKPOINT"),
        101 => Some("SYSTEM_MESSAGE"),
        132 => Some("GENERIC"),
        _ => None,
    }
}

fn db_status(code: i64) -> &'static str {
    match code {
        1 => "PENDING",
        2 => "RUNNING",
        3 | 5 => "DONE",
        4 => "INVALID",
        6 => "CANCELLED",
        7 => "ERROR",
        8 => "GENERATING",
        9 => "WAITING",
        _ => "",
    }
}

/// Decode one SQLite `steps` row into the same JSON step shape `transcript_full.jsonl` uses.
fn decode_db_step(idx: u64, step_type: i64, status: i64, payload: &[u8]) -> Option<Value> {
    let kind = db_step_type(step_type)?;
    let mut created_at: Option<String> = None;
    let mut error_text = String::new();
    let mut content = String::new();
    let mut thinking = String::new();
    let mut tool_calls: Vec<Value> = vec![];
    let mut media: Vec<Value> = vec![];

    for (f, v) in PbIter::new(payload) {
        let WireVal::Bytes(b) = v else { continue };
        match f {
            5 => {
                for (mf, mv) in PbIter::new(b) {
                    if mf == 1
                        && let WireVal::Bytes(tb) = mv
                    {
                        created_at = pb_timestamp(tb);
                    }
                }
            }
            31 => {
                error_text = pb_first_str(b, &[2, 3]);
            }
            19 if step_type == 14 => {
                content = pb_first_str(b, &[2]);
                if content.is_empty() {
                    for (uf, uv) in PbIter::new(b) {
                        if uf == 3
                            && let WireVal::Bytes(ub) = uv
                        {
                            content = pb_first_str(ub, &[1]);
                            if !content.is_empty() {
                                break;
                            }
                        }
                    }
                }
                // Field 9 is one attached file: its mime type (1) and path (5); its bytes (2) stay out.
                for (uf, uv) in PbIter::new(b) {
                    if uf == 9
                        && let WireVal::Bytes(mb) = uv
                    {
                        let uri = pb_first_str(mb, &[5]);
                        if !uri.is_empty() {
                            media.push(json!({"mime_type": pb_first_str(mb, &[1]), "uri": uri}));
                        }
                    }
                }
            }
            20 if step_type == 15 => {
                let mut modified = String::new();
                for (pf, pv) in PbIter::new(b) {
                    let WireVal::Bytes(pb) = pv else { continue };
                    match pf {
                        1 => content = pb_string(pb),
                        3 => thinking = pb_string(pb),
                        8 => modified = pb_string(pb),
                        7 => {
                            let (mut name, mut args_raw) = (String::new(), String::new());
                            for (tf, tv) in PbIter::new(pb) {
                                let WireVal::Bytes(tb) = tv else { continue };
                                match tf {
                                    2 => name = pb_string(tb),
                                    3 => args_raw = pb_string(tb),
                                    _ => {}
                                }
                            }
                            if !name.is_empty() {
                                let args = serde_json::from_str::<Value>(&args_raw).unwrap_or_else(|_| json!({}));
                                tool_calls.push(json!({"name": name, "args": args}));
                            }
                        }
                        _ => {}
                    }
                }
                if content.is_empty() && !modified.is_empty() {
                    content = modified;
                }
            }
            24 if step_type == 17 => {
                for (ef, ev) in PbIter::new(b) {
                    if ef == 3
                        && let WireVal::Bytes(eb) = ev
                    {
                        content = pb_first_str(eb, &[2, 3, 1]);
                    }
                }
            }
            114 if step_type == 101 => {
                content = pb_first_str(b, &[1]);
            }
            140 if step_type == 132 => {
                for (gf, gv) in PbIter::new(b) {
                    if gf == 2
                        && let WireVal::Bytes(gb) = gv
                    {
                        content = pb_first_str(gb, &[1]);
                    }
                }
            }
            _ => {}
        }
    }

    if content.is_empty() && !error_text.is_empty() {
        content = error_text;
    }

    let mut obj = Map::new();
    obj.insert("step_index".into(), json!(idx));
    obj.insert("type".into(), json!(kind));
    let st = db_status(status);
    if !st.is_empty() {
        obj.insert("status".into(), json!(st));
    }
    if let Some(ts) = created_at {
        obj.insert("created_at".into(), json!(ts));
    }
    if !content.is_empty() {
        obj.insert("content".into(), json!(content));
    }
    if !thinking.is_empty() {
        obj.insert("thinking".into(), json!(thinking));
    }
    if !tool_calls.is_empty() {
        obj.insert("tool_calls".into(), Value::Array(tool_calls));
    }
    if !media.is_empty() {
        obj.insert("media".into(), Value::Array(media));
    }
    Some(Value::Object(obj))
}

/// Highest flushed step index to skip when querying SQLite, stepping back before any open step in the latest turn.
fn overlay_watermark(base: &[Value]) -> i64 {
    if base.is_empty() {
        return -1;
    }
    let last_turn = base
        .iter()
        .rev()
        .find(|s| matches!(s["type"].as_str(), Some("PLANNER_RESPONSE" | "USER_INPUT")))
        .and_then(|s| s["step_index"].as_u64())
        .unwrap_or(0);
    let first_open = base
        .iter()
        .filter(|s| !is_terminal(s))
        .filter_map(|s| s["step_index"].as_u64())
        .filter(|&idx| idx >= last_turn)
        .min();
    if let Some(open) = first_open {
        return (open as i64) - 1;
    }
    base.iter().filter_map(|s| s["step_index"].as_u64()).max().map_or(-1, |n| n as i64)
}

/// Merge live SQLite tail steps onto flushed transcript steps, updating matching indices in place.
fn merge_steps(base: &[Value], overlay: &[Value]) -> Vec<Value> {
    if overlay.is_empty() {
        return base.to_vec();
    }
    if base.is_empty() {
        return overlay.to_vec();
    }
    let mut out = base.to_vec();
    for step in overlay {
        let mut next = step.clone();
        if let Some(idx) = next["step_index"].as_u64()
            && let Some(pos) = out.iter().rposition(|s| s["step_index"].as_u64() == Some(idx))
        {
            // Keep the transcript's model name when SQLite updates an open step without one.
            if next.get("model").is_none()
                && let Some(m) = out[pos].get("model").cloned()
            {
                next["model"] = m;
            }
            out[pos] = next;
        } else {
            out.push(next);
        }
    }
    out
}

/// Read and cache live SQLite rows after `after_idx`, keyed by `(db_stamp, wal_stamp, after_idx)`.
fn read_db_tail_cached(db: &Path, after_idx: i64) -> Arc<Vec<Value>> {
    let (db_stamp, wal_stamp) = db_stamps(db);
    if db_stamp == 0 && wal_stamp == 0 {
        DB_TAIL_CACHE.lock().unwrap().remove(db);
        return Arc::new(vec![]);
    }
    {
        let mut cache = DB_TAIL_CACHE.lock().unwrap();
        if let Some(hit) = cache.get_mut(db)
            && hit.db_stamp == db_stamp
            && hit.wal_stamp == wal_stamp
            && hit.after_idx == after_idx
        {
            hit.used = Instant::now();
            return hit.steps.clone();
        }
    }
    let Some(api) = SQLITE.as_ref() else {
        return Arc::new(vec![]);
    };
    #[cfg(test)]
    {
        *DB_READS.lock().unwrap().entry(db.to_path_buf()).or_default() += 1;
    }
    let steps = Arc::new(api.query_steps_after(db, after_idx).unwrap_or_default());
    let mut cache = DB_TAIL_CACHE.lock().unwrap();
    if cache.len() >= DB_TAIL_CACHE_CAP
        && !cache.contains_key(db)
        && let Some(oldest) = cache.iter().min_by_key(|(_, v)| v.used).map(|(k, _)| k.clone())
    {
        cache.remove(&oldest);
    }
    cache.insert(
        db.to_path_buf(),
        CachedDbTail { db_stamp, wal_stamp, after_idx, used: Instant::now(), steps: steps.clone() },
    );
    steps
}

/// Keep only the active-turn suffix of transcript steps for brief overlays, stripping bulky text and thinking payloads.
fn brief_tail_slice(steps: &[Value]) -> Vec<Value> {
    let start =
        steps.iter().rposition(|s| matches!(s["type"].as_str(), Some("PLANNER_RESPONSE" | "USER_INPUT"))).unwrap_or(0);
    steps[start..]
        .iter()
        .map(|s| {
            let mut trimmed = s.clone();
            if let Some(obj) = trimmed.as_object_mut() {
                obj.shift_remove("thinking");
                if let Some(c) = obj.get("content").and_then(Value::as_str)
                    && c.len() > 300
                {
                    obj.insert("content".into(), json!(chars(c, 300)));
                }
            }
            trimmed
        })
        .collect()
}

/// Conversation title from `<root>/annotations/<sid>.pbtxt` (`title:"..."`).
pub fn annotation_title(root: &Path, sid: &str) -> Option<String> {
    let raw = std::fs::read_to_string(root.join("annotations").join(format!("{sid}.pbtxt"))).ok()?;
    parse_pbtxt_title(&raw)
}

fn parse_pbtxt_title(raw: &str) -> Option<String> {
    let at = raw.find("title:")?;
    let rest = raw[at + "title:".len()..].trim_start();
    let rest = rest.strip_prefix('"')?;
    let mut out = String::new();
    let mut esc = false;
    for c in rest.chars() {
        if esc {
            out.push(match c {
                'n' => '\n',
                't' => '\t',
                other => other,
            });
            esc = false;
        } else if c == '\\' {
            esc = true;
        } else if c == '"' {
            break;
        } else {
            out.push(c);
        }
    }
    let trimmed = out.trim().to_string();
    (!trimmed.is_empty()).then_some(trimmed)
}

/// Steps from the last `tail` bytes of a transcript JSONL, deduplicating by `step_index` as lines stream in.
fn read_steps_tail(path: &Path, tail: u64) -> Result<Vec<Value>, String> {
    let mut file = std::fs::File::open(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let len = file.metadata().map_err(|e| format!("{}: {e}", path.display()))?.len();
    let partial = len > tail;
    if partial {
        file.seek(SeekFrom::Start(len - tail)).map_err(|e| format!("{}: {e}", path.display()))?;
    }
    let mut reader = BufReader::new(file);
    let mut buf = Vec::new();
    if partial {
        let _ = reader.read_until(b'\n', &mut buf);
    }
    let mut out: Vec<Value> = Vec::new();
    let mut by_index: HashMap<u64, usize> = HashMap::new();
    loop {
        buf.clear();
        let n = reader.read_until(b'\n', &mut buf).map_err(|e| format!("{}: {e}", path.display()))?;
        if n == 0 {
            break;
        }
        let trimmed = buf.trim_ascii();
        if trimmed.is_empty() {
            continue;
        }
        let Ok(step) = serde_json::from_slice::<Value>(trimmed) else { continue };
        if let Some(idx) = step["step_index"].as_u64() {
            if let Some(&pos) = by_index.get(&idx) {
                out[pos] = step;
            } else {
                by_index.insert(idx, out.len());
                out.push(step);
            }
        } else {
            out.push(step);
        }
    }
    Ok(out)
}

/// Read and cache the parsed `TAIL` steps of `path`, overlaid with live unflushed SQLite rows when available.
fn read_steps_cached(path: &Path, db: Option<&Path>) -> Result<Arc<Vec<Value>>, String> {
    let stamp = sessions::file_stamp(path);
    let base = if stamp == 0 {
        STEPS_CACHE.lock().unwrap().remove(path);
        Arc::new(vec![])
    } else {
        let cached = {
            let mut cache = STEPS_CACHE.lock().unwrap();
            if let Some(hit) = cache.get_mut(path)
                && hit.stamp == stamp
            {
                hit.used = Instant::now();
                Some(hit.steps.clone())
            } else {
                None
            }
        };
        if let Some(hit) = cached {
            hit
        } else {
            #[cfg(test)]
            {
                *STEPS_READS.lock().unwrap().entry(path.to_path_buf()).or_default() += 1;
            }
            let steps = match read_steps_tail(path, TAIL) {
                Ok(s) => Arc::new(s),
                Err(_) if !path.exists() => {
                    STEPS_CACHE.lock().unwrap().remove(path);
                    Arc::new(vec![])
                }
                Err(e) => return Err(e),
            };
            let mut cache = STEPS_CACHE.lock().unwrap();
            if cache.len() >= STEPS_CACHE_CAP
                && !cache.contains_key(path)
                && let Some(oldest) = cache.iter().min_by_key(|(_, v)| v.used).map(|(k, _)| k.clone())
            {
                cache.remove(&oldest);
            }
            cache.insert(path.to_path_buf(), CachedSteps { stamp, used: Instant::now(), steps: steps.clone() });
            steps
        }
    };
    let Some(db_path) = db else {
        return Ok(base);
    };
    let overlay = read_db_tail_cached(db_path, overlay_watermark(&base));
    if overlay.is_empty() {
        return Ok(base);
    }
    Ok(Arc::new(merge_steps(&base, &overlay)))
}

/// Read and cache a session's list-row summary from its transcript and live SQLite WAL tail.
fn read_brief(path: &Path, db: Option<&Path>) -> Result<CachedBrief, String> {
    let tr_stamp = sessions::file_stamp(path);
    let (db_stamp, wal_stamp) = db.map(db_stamps).unwrap_or((0, 0));
    if tr_stamp == 0 && db_stamp == 0 && wal_stamp == 0 {
        BRIEF_CACHE.lock().unwrap().remove(path);
        return Ok(CachedBrief::empty());
    }
    let prev = {
        let mut cache = BRIEF_CACHE.lock().unwrap();
        if let Some(hit) = cache.get_mut(path) {
            hit.used = Instant::now();
            if hit.tr_stamp == tr_stamp && hit.db_stamp == db_stamp && hit.wal_stamp == wal_stamp {
                return Ok(hit.clone());
            }
            Some(hit.clone())
        } else {
            None
        }
    };
    let (len, base_tail, base_line, base_model, base_last_t) = if tr_stamp == 0 {
        (0, vec![], String::new(), None, None)
    } else if let Some(p) = prev.as_ref()
        && p.tr_stamp == tr_stamp
    {
        // Only the SQLite WAL changed: reuse the cached transcript base without re-reading JSONL.
        (p.len, p.base_tail.clone(), p.base_line.clone(), p.base_model.clone(), p.base_last_t)
    } else {
        #[cfg(test)]
        {
            *BRIEF_READS.lock().unwrap().entry(path.to_path_buf()).or_default() += 1;
        }
        let len = std::fs::metadata(path).map(|m| m.len()).unwrap_or(0);
        let mut steps = read_steps_tail(path, BRIEF_TAIL)?;
        let has_planner = steps.iter().any(|s| s["type"] == "PLANNER_RESPONSE");
        // A single giant tool result can fill BRIEF_TAIL without any planner step; widen to TAIL for status and open calls.
        if len > BRIEF_TAIL && (steps.is_empty() || !has_planner) {
            steps = read_steps_tail(path, TAIL)?;
        }
        let base_last_t = steps.last().map(|s| secs(&s["created_at"])).filter(|t| *t > 0.0);
        let mut base_line = as_text(&brief(&steps)["line"]);
        let mut base_model =
            steps.iter().rev().find_map(|s| s["model"].as_str().filter(|m| !m.is_empty()).map(String::from));
        // Preserve last seen line and model across monotonic growth when the latest tail only carries tool steps.
        if let Some(p) = prev.as_ref()
            && len >= p.len
        {
            if base_line.is_empty() && !p.base_line.is_empty() {
                base_line = p.base_line.clone();
            }
            if base_model.is_none() {
                base_model = p.base_model.clone();
            }
        }
        (len, brief_tail_slice(&steps), base_line, base_model, base_last_t)
    };

    let overlay = db.map(|p| read_db_tail_cached(p, overlay_watermark(&base_tail))).unwrap_or_default();
    let merged = merge_steps(&base_tail, &overlay);
    let last_t = merged.last().map(|s| secs(&s["created_at"])).filter(|t| *t > 0.0).or(base_last_t);
    let st = status(&merged);
    let mut b = brief(&merged);
    if b["line"].as_str().unwrap_or("").is_empty() && !base_line.is_empty() {
        b["line"] = json!(base_line);
    }
    let model = merged
        .iter()
        .rev()
        .find_map(|s| s["model"].as_str().filter(|m| !m.is_empty()).map(String::from))
        .or_else(|| base_model.clone());
    let entry = CachedBrief {
        tr_stamp,
        db_stamp,
        wal_stamp,
        len,
        used: Instant::now(),
        base_tail,
        base_line,
        base_model,
        base_last_t,
        last_t,
        status: st,
        brief: b,
        model,
    };
    let mut cache = BRIEF_CACHE.lock().unwrap();
    if cache.len() >= BRIEF_CACHE_CAP && !cache.contains_key(path) {
        cache.clear();
    }
    cache.insert(path.to_path_buf(), entry.clone());
    Ok(entry)
}

/// Whether a step has reached a terminal state (or carries no status field).
fn is_terminal(step: &Value) -> bool {
    matches!(
        step["status"].as_str().unwrap_or(""),
        "" | "DONE" | "ERROR" | "FAILED" | "CANCELLED" | "CANCELED" | "SKIPPED" | "INVALID"
    )
}

/// Extract the user's words from a `USER_INPUT` step's `<USER_REQUEST>...</USER_REQUEST>` wrapper.
fn user_text(raw: &str) -> String {
    if let Some(a) = raw.find("<USER_REQUEST>") {
        let after = &raw[a + "<USER_REQUEST>".len()..];
        let body = match after.find("</USER_REQUEST>") {
            Some(b) => &after[..b],
            None => after,
        };
        return body.trim().to_string();
    }
    let body = match raw.find("<ADDITIONAL_METADATA>") {
        Some(a) => &raw[..a],
        None => raw,
    };
    body.trim().to_string()
}

/// A media URI as a local path: a plain path as is, a `file://` URI with its %XX escapes decoded.
fn media_path(uri: &str) -> String {
    let Some(rest) = uri.strip_prefix("file://") else { return uri.to_string() };
    let b = rest.as_bytes();
    let (mut out, mut i) = (Vec::with_capacity(b.len()), 0);
    while i < b.len() {
        let hex = b.get(i + 1..i + 3).and_then(|h| std::str::from_utf8(h).ok());
        match hex.and_then(|h| u8::from_str_radix(h, 16).ok()) {
            Some(c) if b[i] == b'%' => {
                out.push(c);
                i += 3;
            }
            _ => {
                out.push(b[i]);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// The files a `USER_INPUT` step attaches: path, name, mime, size when the file is there, and a kind.
/// Kind "image" is kept for the formats a page draws inline; other files get the icon kind of their name.
fn media_attachments(step: &Value) -> Vec<Value> {
    let mut out = vec![];
    for m in step["media"].as_array().into_iter().flatten() {
        let path = media_path(&as_text(&m["uri"]));
        if !path.starts_with('/') {
            continue;
        }
        let name = Path::new(&path).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let mime = as_text(&m["mime_type"]);
        let ext = name.rsplit_once('.').map(|(_, e)| e.to_ascii_lowercase()).unwrap_or_default();
        let drawn = match mime.as_str() {
            "" => matches!(ext.as_str(), "png" | "jpg" | "jpeg" | "webp" | "gif"),
            m => matches!(m, "image/png" | "image/jpeg" | "image/webp" | "image/gif"),
        };
        let kind = match crate::uploads::kind(&name) {
            _ if drawn => "image",
            "image" => "file",
            "file" if mime.starts_with("audio/") => "audio",
            "file" if mime.starts_with("video/") => "video",
            "file" if mime == "application/pdf" => "pdf",
            k => k,
        };
        let mut a = json!({"path": path, "name": name, "kind": kind, "mime": mime});
        if let Ok(meta) = std::fs::metadata(&path) {
            a["size"] = json!(meta.len());
        }
        out.push(a);
    }
    out
}

/// Unwrap the inner `<SYSTEM_MESSAGE>...</SYSTEM_MESSAGE>` payload.
fn unwrap_system(raw: &str) -> &str {
    let body = match raw.find("</SYSTEM_MESSAGE>") {
        Some(end) => {
            let head = &raw[..end];
            match head.rfind("<SYSTEM_MESSAGE>") {
                Some(start) => &head[start + "<SYSTEM_MESSAGE>".len()..],
                None => head,
            }
        }
        None => match raw.rfind("<SYSTEM_MESSAGE>") {
            Some(start) => &raw[start + "<SYSTEM_MESSAGE>".len()..],
            None => raw,
        },
    };
    body.trim()
}

/// Extract a meaningful system notice from a `SYSTEM_MESSAGE` step, dropping boilerplate reminders and internal `[Message]` traffic.
fn system_text(raw: &str) -> Option<String> {
    let trimmed = unwrap_system(raw);
    if trimmed.is_empty() || trimmed.starts_with("Reminder: work efficiently.") || trimmed.starts_with("[Message]") {
        return None;
    }
    Some(chars(trimmed, 4000))
}

/// Parse an internal `[Message]` background-task completion into `(summary, text, error)` so it folds into collapsible tool groups.
fn task_message(raw: &str) -> Option<(String, String, bool)> {
    let body = unwrap_system(raw);
    if !body.starts_with("[Message]") {
        return None;
    }
    let sender = body.split_whitespace().find_map(|tok| tok.strip_prefix("sender="))?;
    let task = sender.rsplit('/').next().filter(|s| s.starts_with("task-"))?;
    let content = body.split_once("content=").map(|(_, c)| c.trim()).unwrap_or("");
    if content.is_empty() {
        return None;
    }
    let error = content.contains("Command exited with code ") && !content.contains("Command exited with code 0.");
    let summary = match content.split("Command exited with code ").nth(1).and_then(|s| s.split('.').next()) {
        Some(code) => format!("{task} exited {code}"),
        None => format!("{task} finished"),
    };
    let text = if content.chars().count() <= RESULT {
        content.to_string()
    } else {
        format!("{}\n[...]", chars(content, RESULT))
    };
    Some((summary, text, error))
}

/// Decode JSON-encoded string values in a transcript tool call's `args` map so summaries and questions read cleanly.
fn decode_args(args: &Value) -> Value {
    let Some(obj) = args.as_object() else {
        return args.clone();
    };
    let mut out = Map::new();
    for (k, v) in obj {
        let decoded = match v.as_str() {
            Some(s) if s.starts_with('"') || s.starts_with('{') || s.starts_with('[') => {
                serde_json::from_str::<Value>(s).unwrap_or_else(|_| v.clone())
            }
            _ => v.clone(),
        };
        out.insert(k.clone(), decoded);
    }
    Value::Object(out)
}

/// Tool call summary, also recognizing Antigravity's PascalCase parameter keys (`CommandLine`, `Path`).
fn call_summary(args: &Value) -> String {
    for k in [
        "CommandLine",
        "Path",
        "TargetFile",
        "AbsolutePath",
        "Url",
        "Query",
        "DirectoryPath",
        "SearchPath",
        "Prompt",
        "Role",
        "Description",
        "Message",
        "Recipient",
        "toolSummary",
    ] {
        if let Some(v) = args[k].as_str().map(str::trim).filter(|s| !s.is_empty()) {
            return chars(v.lines().next().unwrap_or(""), 160);
        }
    }
    summary(args)
}

/// Parse an RFC 3339 timestamp (`2026-11-28T12:16:43Z`) to Unix seconds.
fn secs(v: &Value) -> f64 {
    v.as_str()
        .and_then(|s| chrono::DateTime::parse_from_rfc3339(s).ok())
        .map_or(0.0, |dt| dt.timestamp_millis() as f64 / 1000.0)
}

/// Tool calls still awaiting a matching completed result step at the end of `steps`.
fn open_calls(steps: &[Value]) -> Vec<OpenCall> {
    // Only the last USER_INPUT or PLANNER_RESPONSE can leave tool calls open; everything before it is cleared.
    let start = steps
        .iter()
        .rposition(|s| matches!(s["type"].as_str(), Some("USER_INPUT" | "PLANNER_RESPONSE")))
        .unwrap_or(steps.len());
    let mut open: VecDeque<OpenCall> = VecDeque::new();
    for step in &steps[start..] {
        match step["type"].as_str().unwrap_or("") {
            "USER_INPUT" => open.clear(),
            "PLANNER_RESPONSE" => {
                open.clear();
                let idx = step["step_index"].as_u64().unwrap_or(0);
                let ts = as_text(&step["created_at"]);
                let since = secs(&step["created_at"]);
                for (i, tc) in step["tool_calls"].as_array().into_iter().flatten().enumerate() {
                    let name = as_text(&tc["name"]);
                    let input = decode_args(&tc["args"]);
                    let what = call_summary(&input);
                    open.push_back(OpenCall {
                        id: format!("c{idx}:{i}"),
                        since,
                        ts: ts.clone(),
                        is_ask: name == ASK,
                        name,
                        input,
                        what,
                    });
                }
            }
            "GENERIC" if is_terminal(step) => {
                let _ = open.pop_front();
            }
            _ => {}
        }
    }
    open.into_iter().collect()
}

/// Session status from its transcript steps: waiting on the user, busy, failed or idle.
fn status(steps: &[Value]) -> String {
    let open = open_calls(steps);
    if open.iter().any(|c| c.is_ask) {
        return "waiting: question".into();
    }
    let Some(last) = steps.last() else {
        return "idle".into();
    };
    let st = last["status"].as_str().unwrap_or("");
    if st.contains("WAIT") {
        return "waiting: approval".into();
    }
    if st == "ERROR" || st == "FAILED" || matches!(last["type"].as_str(), Some("ERROR" | "ERROR_MESSAGE")) {
        let msg = chars(&as_text(&last["content"]), 160);
        return if msg.is_empty() { "failed".into() } else { format!("failed: {msg}") };
    }
    if matches!(st, "CANCELLED" | "CANCELED") {
        return "idle".into();
    }
    if !open.is_empty() || !is_terminal(last) || last["type"] == "USER_INPUT" || last["type"] == "GENERIC" {
        return "busy".into();
    }
    "idle".into()
}

fn assistant_text(step: &Value) -> Option<String> {
    if step["type"] != "PLANNER_RESPONSE" {
        return None;
    }
    let t = step["content"].as_str().unwrap_or("").trim();
    (!t.is_empty()).then(|| t.to_string())
}

/// What the lists show of a session's history, in the shape of a transcript's brief: last line, running call and open question.
fn brief(steps: &[Value]) -> Value {
    let last = steps.iter().rev().find_map(assistant_text).unwrap_or_default();
    sessions::outside_brief(&last, &open_calls(steps))
}

fn row(h: &Held) -> Option<Live> {
    let path = view_transcript_path(&h.root, &h.sid);
    let db = db_path(&h.root, &h.sid);
    let (cached, fault) = match read_brief(&path, Some(&db)) {
        Ok(c) => (c, None),
        Err(_) if !path.exists() => (CachedBrief::empty(), None),
        Err(e) => (CachedBrief::empty(), Some(e)),
    };
    let made = [mtime(&path), mtime(&db), mtime(&wal_path(&db))].into_iter().fold(0.0_f64, f64::max);
    let made = if made > 0.0 { made } else { now() };
    let active = cached.last_t.map_or(made, |t| t.max(made));
    let st = fault.as_ref().map_or(cached.status, |e| format!("unreadable: {e}"));
    let title = annotation_title(&h.root, &h.sid);
    let mut rec = cached.brief;
    let scr = crate::terminal::screen_of(h.pid);
    rec["agy"] = json!({
        "transcript": path,
        "db": db,
        "holder": h.pid,
        "screen": scr,
        "inbox": sessions::inbox_path(KIND, &h.sid),
    });
    rec["reach"] = json!(crate::terminal::reachable(scr));
    if let Some(m) = cached.model {
        rec["model"] = json!(m);
    }
    Some(Live {
        name: title.unwrap_or_else(|| format!("agy {}", chars(&h.sid, 8))),
        pid: key(&h.sid),
        session_id: h.sid.clone(),
        status: st,
        since: cached.last_t.unwrap_or(active),
        active,
        cwd: std::fs::read_link(format!("/proc/{}/cwd", h.pid)).map(|p| p.display().to_string()).unwrap_or_default(),
        kind: KIND.into(),
        rec,
        origin: String::new(),
        origin_pid: 0,
        view_pid: 0,
    })
}

/// Bare rows for running `agy` sessions so inbox sockets work without reading transcripts.
fn held_rows(own: &Own) -> Vec<Live> {
    held()
        .into_iter()
        .filter(|h| !own.contains_key(&h.sid))
        .map(|h| {
            let scr = crate::terminal::screen_of(h.pid);
            Live {
                name: h.sid.clone(),
                pid: key(&h.sid),
                session_id: h.sid.clone(),
                status: String::new(),
                since: 0.0,
                active: 0.0,
                cwd: String::new(),
                kind: KIND.into(),
                rec: json!({"agy": {"holder": h.pid, "screen": scr, "inbox": sessions::inbox_path(KIND, &h.sid)}}),
                origin: String::new(),
                origin_pid: 0,
                view_pid: 0,
            }
        })
        .collect()
}

/// The user's sessions open in Antigravity CLI, newest activity first; seimei's own are left out.
pub fn live(own: &Own) -> Vec<Live> {
    let mut out: Vec<Live> = held().iter().filter(|h| !own.contains_key(&h.sid)).filter_map(row).collect();
    out.sort_by(|a, b| b.active.total_cmp(&a.active));
    out
}

fn transcript_of(row: &Live) -> Result<PathBuf, String> {
    let path = row.rec["agy"]["transcript"].as_str().map(PathBuf::from).ok_or("not an agy session")?;
    if path.file_name().and_then(|n| n.to_str()) == Some("transcript.jsonl") {
        let full = path.with_file_name("transcript_full.jsonl");
        if full.exists() {
            return Ok(full);
        }
    }
    Ok(path)
}

/// Type the user's message into the session's terminal window and send it.
pub async fn send(row: &Live, text: &str) -> Result<(), String> {
    let pid = row.rec["agy"]["screen"].as_i64().ok_or("not an agy session")?;
    crate::terminal::type_plain(pid, text, &[]).await
}

/// Press Escape in the session's terminal window to interrupt its active turn.
pub async fn stop(row: &Live) -> Result<(), String> {
    let pid = row.rec["agy"]["screen"].as_i64().ok_or("not an agy session")?;
    crate::terminal::interrupt(pid, None).await
}

/// Last prompts and assistant texts, open questions and tool calls still running, in the shape of `sessions::peek`.
pub fn peek(row: &Live, count: usize) -> Result<Value, String> {
    let path = transcript_of(row)?;
    let db = db_of(row);
    let steps = read_steps_cached(&path, db.as_deref())?;
    Ok(read(&steps, count))
}

fn read(steps: &[Value], count: usize) -> Value {
    let (mut users, mut texts) = (vec![], vec![]);
    for step in steps {
        let t = as_text(&step["created_at"]);
        if step["type"] == "USER_INPUT" {
            let txt = user_text(&as_text(&step["content"]));
            if !txt.is_empty() && !txt.starts_with("Reminder: work efficiently.") {
                users.push((t, txt));
            }
        } else if let Some(x) = assistant_text(step) {
            texts.push((t, x));
        }
    }
    let pending: Vec<Pending> = open_calls(steps).into_iter().map(|c| (c.id, c.ts, c.name, c.input)).collect();
    sessions::peek_value(&users, &texts, pending, ASK, count)
}

/// The transcript as the page draws one: prompts, reasoning, texts, tool calls and their results.
fn page_events(steps: &[Value], from: Option<u64>) -> Vec<Value> {
    let mut out = vec![];
    let mut open: VecDeque<String> = VecDeque::new();
    for step in steps {
        let idx = step["step_index"].as_u64().unwrap_or(0);
        let t = secs(&step["created_at"]);
        let emit = from.is_none_or(|f| idx >= f);
        let done = is_terminal(step);
        match step["type"].as_str().unwrap_or("") {
            "USER_INPUT" => {
                open.clear();
                let txt = user_text(&as_text(&step["content"]));
                let files = if emit { media_attachments(step) } else { vec![] };
                if emit && (!txt.is_empty() || !files.is_empty()) && !txt.starts_with("Reminder: work efficiently.") {
                    let mut ev =
                        json!({"id": format!("u{idx}"), "type": "user", "text": chars(&txt, USER_CHARS), "t": t});
                    if !files.is_empty() {
                        ev["attachments"] = json!(files);
                    }
                    out.push(ev);
                }
            }
            "PLANNER_RESPONSE" => {
                open.clear();
                let thought = step["thinking"].as_str().unwrap_or("").trim();
                if emit && !thought.is_empty() {
                    out.push(
                        json!({"id": format!("t{idx}"), "type": "reasoning", "text": chars(thought, THOUGHT_CHARS), "t": t}),
                    );
                }
                if let Some(x) = assistant_text(step)
                    && emit
                {
                    out.push(json!({"id": format!("a{idx}"), "type": "assistant", "text": chars(&x, ASSISTANT_CHARS), "t": t}));
                }
                for (i, tc) in step["tool_calls"].as_array().into_iter().flatten().enumerate() {
                    let tid = format!("c{idx}:{i}");
                    open.push_back(tid.clone());
                    if emit {
                        let args = decode_args(&tc["args"]);
                        let sum = call_summary(&args);
                        let mut ev = json!({"id": tid, "type": "tool", "name": tc["name"], "tool_id": tid,
                            "summary": sum, "t": t});
                        if let Some(cmd) = crate::transcripts::full_command(&args, &sum) {
                            ev["command"] = json!(cmd);
                        }
                        out.push(ev);
                    }
                }
            }
            "GENERIC" if done => {
                let paired = open.pop_front();
                if emit {
                    let text = as_text(&step["content"]);
                    let text =
                        if text.chars().count() <= RESULT { text } else { format!("{}\n[...]", chars(&text, RESULT)) };
                    let error = matches!(step["status"].as_str(), Some("ERROR" | "INVALID"))
                        || text.contains("Command exited with code ") && !text.contains("Command exited with code 0.");
                    let tid = match paired {
                        Some(id) => id,
                        None => {
                            let id = format!("g{idx}");
                            let sum = text.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or("");
                            out.push(json!({"id": id, "type": "tool", "name": "output", "tool_id": id,
                                "summary": chars(sum, 160), "t": t}));
                            id
                        }
                    };
                    out.push(json!({"id": format!("r:{tid}"), "type": "tool_result", "tool_id": tid,
                        "error": error, "text": text, "t": t}));
                }
            }
            "CHECKPOINT" if emit => {
                out.push(json!({"id": format!("k{idx}"), "type": "system", "text": "Context compacted", "t": t}));
            }
            "SYSTEM_MESSAGE" if emit => {
                let raw = as_text(&step["content"]);
                if let Some((sum, text, error)) = task_message(&raw) {
                    let id = format!("m{idx}");
                    out.push(json!({"id": id, "type": "tool", "name": "output", "tool_id": id, "summary": sum, "t": t}));
                    out.push(json!({"id": format!("r:{id}"), "type": "tool_result", "tool_id": id, "error": error, "text": text, "t": t}));
                } else if let Some(txt) = system_text(&raw) {
                    out.push(json!({"id": format!("s{idx}"), "type": "system", "text": txt, "t": t}));
                }
            }
            "ERROR" | "ERROR_MESSAGE" if emit => {
                let why = format!("Failed: {}", chars(&as_text(&step["content"]), 300));
                out.push(json!({"id": format!("e{idx}"), "type": "system", "text": why, "t": t}));
            }
            _ => {}
        }
    }
    out
}

/// The session's page from step `from` on, else its tail: {events, next, reset}.
pub fn timeline(row: &Live, from: Option<u64>) -> Result<Value, String> {
    let path = transcript_of(row)?;
    let db = db_of(row);
    let steps = read_steps_cached(&path, db.as_deref())?;
    Ok(timeline_from_steps(&steps, from))
}

fn timeline_from_steps(steps: &[Value], from: Option<u64>) -> Value {
    let last_turn = steps
        .iter()
        .rev()
        .find(|s| matches!(s["type"].as_str(), Some("PLANNER_RESPONSE" | "USER_INPUT")))
        .and_then(|s| s["step_index"].as_u64())
        .unwrap_or(0);
    let first_open = steps
        .iter()
        .filter(|s| !is_terminal(s))
        .filter_map(|s| s["step_index"].as_u64())
        .filter(|&idx| idx >= last_turn)
        .min();
    let end = steps.iter().filter_map(|s| s["step_index"].as_u64()).max().map_or(0, |n| n + 1);
    // Hold `next` at the earliest non-terminal step in the active turn so live steps re-emit as they grow, without letting stale RUNNING steps from earlier turns pin `next` in the past.
    let next = first_open.unwrap_or(end).max(from.unwrap_or(0));
    let mut reset =
        from.is_some_and(|f| steps.first().and_then(|s| s["step_index"].as_u64()).is_some_and(|first| first > f));
    let mut events = page_events(steps, if reset { None } else { from });
    if events.len() > PAGE_EVENTS {
        let drop = events.len() - PAGE_EVENTS;
        events.drain(..drop);
        reset = true;
    }
    json!({"events": events, "next": next, "reset": reset})
}

/// The open question and running call, read now: what the session's page shows under its events.
pub fn now_open(row: &Live) -> Result<Value, String> {
    let path = transcript_of(row)?;
    let db = db_of(row);
    let steps = read_steps_cached(&path, db.as_deref())?;
    Ok(brief(&steps))
}

impl SessionSource for Source {
    fn kind(&self) -> &'static str {
        KIND
    }

    fn app(&self) -> &'static str {
        "Antigravity"
    }

    fn key_band(&self) -> i64 {
        BAND
    }

    fn scan(&self, own: &Own) -> Vec<Live> {
        live(own)
    }

    fn inbox_rows(&self, own: &Own) -> Vec<Live> {
        held_rows(own)
    }

    fn holder_pid(&self, row: &Live) -> Option<i64> {
        row.rec["agy"]["holder"].as_i64()
    }

    fn pid_text(&self, row: &Live) -> String {
        format!("agy pid {}", as_text(&row.rec["agy"]["holder"]))
    }

    fn peek(&self, row: &Live, count: usize) -> Result<Value, String> {
        peek(row, count)
    }

    fn page(&self, row: &Live, from: Option<u64>) -> Result<(Value, Value), String> {
        let path = transcript_of(row)?;
        let db = db_of(row);
        let steps = read_steps_cached(&path, db.as_deref())?;
        Ok((timeline_from_steps(&steps, from), brief(&steps)))
    }

    fn send(&self, row: &Live, text: &str) -> BoxFuture<Result<SendOutcome, String>> {
        let row = row.clone();
        let text = text.to_string();
        Box::pin(async move {
            send(&row, &text).await?;
            Ok(SendOutcome { via: None, note: None })
        })
    }

    fn stop(&self, row: &Live) -> BoxFuture<Result<(), String>> {
        let row = row.clone();
        Box::pin(async move { stop(&row).await })
    }

    fn fingerprint(&self, row: &Live, _tick: u64) -> Option<u64> {
        let base = row.rec["agy"]["transcript"].as_str().map(Path::new)?;
        let compact = base.with_file_name("transcript.jsonl");
        let full = base.with_file_name("transcript_full.jsonl");
        let (db_s, wal_s) = db_of(row).as_deref().map(db_stamps).unwrap_or((0, 0));
        Some(sessions::mix_stamps(&[sessions::file_stamp(&compact), sessions::file_stamp(&full), db_s, wal_s]))
    }

    fn agent(&self, agents: &BTreeMap<String, Agent>) -> Result<String, String> {
        agent_name(agents)
            .ok_or_else(|| "no ACP agent in config [agents] runs agy, so it cannot go on as a shikigami".into())
    }
}

/// The first [agents] entry that runs `agy` over ACP: an adopted `agy` session goes on under it.
fn agent_name(agents: &BTreeMap<String, Agent>) -> Option<String> {
    agents.iter().find(|(_, a)| a.protocol == "acp" && is_binary(Path::new(&a.command))).map(|(n, _)| n.clone())
}

/// The command that resumes a conversation in a terminal, for an agent that runs `agy`: `agy --conversation <id>`.
pub fn resume_argv(agent: &Agent, sid: &str) -> Option<Vec<String>> {
    is_binary(Path::new(&agent.command)).then(|| vec![agent.command.clone(), "--conversation".into(), sid.into()])
}

/// Timeout for one `agy -p /usage --output-format json` quota query.
const QUOTA_TIMEOUT: Duration = Duration::from_secs(20);

/// How to query Antigravity's quota windows via its CLI.
#[derive(Clone, Debug)]
pub struct QuotaPoll {
    pub command: PathBuf,
    pub env: Vec<(String, String)>,
    pub primary_model: String,
}

/// Whether a command path runs the `agy` binary.
pub fn is_binary(program: &Path) -> bool {
    program.file_name().and_then(|n| n.to_str()) == Some("agy")
}

/// Default Antigravity app data directory (`~/.gemini/antigravity-cli`).
pub fn default_root() -> PathBuf {
    if let Ok(dir) = std::env::var("ANTIGRAVITY_APP_DATA_DIR")
        && !dir.is_empty()
    {
        return PathBuf::from(crate::paths::expand(&dir));
    }
    PathBuf::from(crate::paths::expand("~/.gemini/antigravity-cli"))
}

/// Resolve Antigravity quota polling when the configured dispatcher or default worker harness uses `agy`.
pub fn quota_config(
    disp_harness: &str,
    disp_model: &str,
    worker_harness: Option<&str>,
    agents: &BTreeMap<String, Agent>,
) -> Option<QuotaPoll> {
    for h in [Some(disp_harness), worker_harness].into_iter().flatten() {
        let Some(name) = h.strip_prefix("acp:") else { continue };
        let Some(agent) = agents.get(name) else { continue };
        let command = PathBuf::from(&agent.command);
        if is_binary(&command) {
            let primary_model =
                if !disp_model.is_empty() { disp_model.to_string() } else { agent.model.clone().unwrap_or_default() };
            return Some(QuotaPoll { command, env: agent.env.clone(), primary_model });
        }
    }
    None
}

/// Short group label from Antigravity's group name, e.g. "Gemini Models" -> "Gemini".
fn short_group(name: &str) -> String {
    let t = name.trim();
    let stripped = t.strip_suffix(" Models").or_else(|| t.strip_suffix(" models")).unwrap_or(t);
    stripped.replace(" and ", " & ")
}

fn window_order(win: &str) -> u8 {
    match win {
        "5h" => 0,
        "weekly" => 1,
        _ => 2,
    }
}

fn window_title(win: &str, fallback: &str) -> String {
    match win {
        "5h" => "5-hour".into(),
        "weekly" => "Weekly".into(),
        _ if !fallback.is_empty() => fallback.into(),
        _ => win.into(),
    }
}

/// Whether a quota group matches the configured primary model (Gemini by default, third-party otherwise).
fn is_primary_group(group: &Value, primary_model: &str) -> bool {
    let want_gemini = primary_model.is_empty() || primary_model.to_ascii_lowercase().starts_with("gemini");
    let has_gemini = group["buckets"]
        .as_array()
        .into_iter()
        .flatten()
        .any(|b| b["id"].as_str().is_some_and(|id| id.starts_with("gemini-")))
        || group["name"].as_str().is_some_and(|n| n.to_ascii_lowercase().contains("gemini"));
    has_gemini == want_gemini
}

/// Parse `agy -p /usage --output-format json` into seimei's `windows` map and overall status.
/// Primary group buckets map to `five_hour` and `seven_day` so the drawer ring and clients keep working.
pub fn parse_quota(raw: &Value, primary_model: &str) -> Option<(Map<String, Value>, String)> {
    let groups = raw["command"]["data"]["groups"].as_array()?;
    if groups.is_empty() {
        return None;
    }
    let primary_idx = groups.iter().position(|g| is_primary_group(g, primary_model)).unwrap_or(0);
    let mut order: Vec<usize> = Vec::with_capacity(groups.len());
    order.push(primary_idx);
    for i in 0..groups.len() {
        if i != primary_idx {
            order.push(i);
        }
    }
    let mut windows = Map::new();
    let mut rejected = false;
    for idx in order {
        let g = &groups[idx];
        let gname = g["name"].as_str().unwrap_or("").trim();
        let short = short_group(gname);
        let is_primary = idx == primary_idx;
        let mut buckets: Vec<&Value> = g["buckets"].as_array().into_iter().flatten().collect();
        buckets.sort_by_key(|b| window_order(b["window"].as_str().unwrap_or("")));
        for b in buckets {
            let Some(rem) = b["remaining_fraction"].as_f64() else { continue };
            let remaining = rem.clamp(0.0, 1.0);
            let utilization = (1.0 - remaining).clamp(0.0, 1.0);
            let win = b["window"].as_str().unwrap_or("");
            let id = b["id"].as_str().unwrap_or("");
            let key = if is_primary {
                match win {
                    "5h" => "five_hour".to_string(),
                    "weekly" => "seven_day".to_string(),
                    _ if !id.is_empty() => id.to_string(),
                    _ => format!("{short}-{win}"),
                }
            } else if !id.is_empty() {
                id.to_string()
            } else {
                format!("{short}-{win}")
            };
            let wtitle = window_title(win, b["name"].as_str().unwrap_or(""));
            let label = if short.is_empty() { wtitle } else { format!("{short} {wtitle}") };
            let resets_at = b["reset_time"]
                .as_str()
                .and_then(|s| chrono::DateTime::parse_from_rfc3339(s).ok())
                .map(|dt| dt.timestamp_millis() as f64 / 1000.0)
                .filter(|&t| t > 0.0);
            if is_primary && remaining <= 0.0 {
                rejected = true;
            }
            windows.insert(
                key,
                json!({
                    "label": label,
                    "group": gname,
                    "window": win,
                    "utilization": utilization,
                    "remaining": remaining,
                    "resets_at": resets_at,
                }),
            );
        }
    }
    if windows.is_empty() {
        return None;
    }
    Some((windows, if rejected { "rejected".into() } else { "allowed".into() }))
}

/// Query Antigravity's live quota via `agy -p /usage --output-format json`.
pub async fn fetch_quota(cfg: &QuotaPoll) -> Result<(Map<String, Value>, String), String> {
    let mut cmd = tokio::process::Command::new(&cfg.command);
    cmd.args(["-p", "/usage", "--output-format", "json"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    for (k, v) in &cfg.env {
        cmd.env(k, v);
    }
    let out = tokio::time::timeout(QUOTA_TIMEOUT, cmd.output())
        .await
        .map_err(|_| "agy /usage timed out".to_string())?
        .map_err(|e| format!("could not run {}: {e}", cfg.command.display()))?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr);
        let msg = err.trim().lines().last().unwrap_or("non-zero exit");
        return Err(format!("agy /usage failed: {msg}"));
    }
    let stdout = String::from_utf8_lossy(&out.stdout);
    let parsed = serde_json::from_str::<Value>(stdout.trim()).or_else(|_| {
        stdout
            .lines()
            .rev()
            .find_map(|l| serde_json::from_str::<Value>(l.trim()).ok())
            .ok_or_else(|| "agy /usage returned no JSON".to_string())
    })?;
    parse_quota(&parsed, &cfg.primary_model).ok_or_else(|| "agy /usage returned no quota groups".into())
}

#[derive(serde::Deserialize)]
struct CursorLine<'a> {
    #[serde(rename = "type", default)]
    kind: Option<&'a str>,
    #[serde(default)]
    step_index: Option<u64>,
    #[serde(default)]
    model: Option<String>,
    #[serde(default)]
    created_at: Option<String>,
    #[serde(default)]
    input_tokens: Option<i64>,
    #[serde(default)]
    output_tokens: Option<i64>,
    #[serde(default)]
    cache_read_tokens: Option<i64>,
}

fn has_bytes(haystack: &[u8], needle: &[u8]) -> bool {
    haystack.windows(needle.len()).any(|w| w == needle)
}

impl TranscriptCursor {
    fn ingest_line(&mut self, line: &[u8]) {
        let is_planner = has_bytes(line, b"\"PLANNER_RESPONSE\"");
        let is_ckpt = !is_planner && has_bytes(line, b"\"CHECKPOINT\"");
        if !is_planner && !is_ckpt {
            return;
        }
        let Ok(v) = serde_json::from_slice::<CursorLine>(line.trim_ascii()) else { return };
        match v.kind {
            Some("CHECKPOINT") => {
                self.checkpoints += 1;
                self.context_used = 0;
            }
            Some("PLANNER_RESPONSE") => {
                let inp = v.input_tokens.unwrap_or(0);
                let out = v.output_tokens.unwrap_or(0);
                let cache = v.cache_read_tokens.unwrap_or(0);
                if inp == 0 && out == 0 && cache == 0 {
                    return;
                }
                let model_key = v.model.as_deref().filter(|m| !m.is_empty()).unwrap_or("agy");
                let e = self.totals.entry(model_key.to_string()).or_insert([0; 3]);
                e[0] += inp;
                e[1] += out;
                e[2] += cache;
                if inp + cache > 0 {
                    self.context_used = inp + cache;
                }
                if let Some(step_index) = v.step_index {
                    self.last_step_index = Some(self.last_step_index.map_or(step_index, |prev| prev.max(step_index)));
                    let step = StepUsage {
                        step_index,
                        input_tokens: inp.max(0) as u64,
                        cache_read_tokens: cache.max(0) as u64,
                        model: v.model.unwrap_or_default(),
                        created_at: v.created_at.unwrap_or_default(),
                    };
                    if self.recent_steps.back().is_some_and(|prev| prev.step_index == step_index) {
                        *self.recent_steps.back_mut().unwrap() = step;
                    } else {
                        if self.recent_steps.len() >= CURSOR_STEPS_CAP {
                            self.recent_steps.pop_front();
                            self.recent_truncated = true;
                        }
                        self.recent_steps.push_back(step);
                    }
                }
            }
            _ => {}
        }
    }
}

/// Advance the cached incremental cursor for `path`, seeking past already-parsed bytes.
fn cursor_update(path: &Path) -> Option<TranscriptCursor> {
    let meta = std::fs::metadata(path).ok()?;
    let (dev, ino, len) = (meta.dev(), meta.ino(), meta.len());
    let (mut cursor, mut reset) = {
        let mut cache = CURSOR_CACHE.lock().unwrap();
        if let Some(hit) = cache.get_mut(path)
            && hit.dev == dev
            && hit.ino == ino
        {
            if len == hit.byte_offset {
                hit.used = Instant::now();
                return Some(hit.clone());
            }
            if len > hit.byte_offset {
                (hit.clone(), false)
            } else {
                (TranscriptCursor::new(dev, ino), true)
            }
        } else {
            (TranscriptCursor::new(dev, ino), true)
        }
    };

    let mut file = std::fs::File::open(path).ok()?;
    if let Ok(fmeta) = file.metadata()
        && (fmeta.dev(), fmeta.ino()) != (cursor.dev, cursor.ino)
    {
        cursor = TranscriptCursor::new(fmeta.dev(), fmeta.ino());
        reset = true;
    }
    if cursor.byte_offset > 0 && file.seek(SeekFrom::Start(cursor.byte_offset)).is_err() {
        cursor = TranscriptCursor::new(cursor.dev, cursor.ino);
        reset = true;
        file.seek(SeekFrom::Start(0)).ok()?;
    }

    let mut reader = BufReader::new(file);
    let mut buf = Vec::new();
    let mut bytes_read = 0u64;
    loop {
        buf.clear();
        let Ok(n) = reader.read_until(b'\n', &mut buf) else { break };
        if n == 0 {
            break;
        }
        bytes_read += n as u64;
        if !buf.ends_with(b"\n") {
            // Incomplete trailing line: keep byte_offset before it so the next pass parses it once complete.
            break;
        }
        cursor.byte_offset += n as u64;
        cursor.ingest_line(&buf);
    }
    #[cfg(test)]
    {
        *CURSOR_BYTES_READ.lock().unwrap().entry(path.to_path_buf()).or_default() += bytes_read;
    }
    #[cfg(not(test))]
    let _ = bytes_read;

    cursor.used = Instant::now();
    let mut cache = CURSOR_CACHE.lock().unwrap();
    if !reset
        && let Some(existing) = cache.get(path)
        && existing.dev == cursor.dev
        && existing.ino == cursor.ino
        && existing.byte_offset > cursor.byte_offset
    {
        return Some(existing.clone());
    }
    if cache.len() >= CURSOR_CACHE_CAP
        && !cache.contains_key(path)
        && let Some(oldest) = cache.iter().min_by_key(|(_, v)| v.used).map(|(k, _)| k.clone())
    {
        cache.remove(&oldest);
    }
    cache.insert(path.to_path_buf(), cursor.clone());
    Some(cursor)
}

fn cursor_for(root: Option<&Path>, sid: &str) -> Option<TranscriptCursor> {
    if sid.is_empty() {
        return None;
    }
    let base = root.map(Path::to_path_buf).unwrap_or_else(default_root);
    cursor_update(&transcript_path(&base, sid))
}

/// Number of `CHECKPOINT` compaction steps recorded in an Antigravity transcript.
pub fn checkpoint_count(root: Option<&Path>, sid: &str) -> usize {
    cursor_for(root, sid).map_or(0, |c| c.checkpoints)
}

/// Active context token count (`input_tokens + cache_read_tokens`) of the latest `PLANNER_RESPONSE` since the last `CHECKPOINT`.
pub fn context_used(root: Option<&Path>, sid: &str) -> i64 {
    cursor_for(root, sid).map_or(0, |c| c.context_used)
}

/// Latest `PLANNER_RESPONSE` token snapshot from an Antigravity transcript.
pub fn last_step_usage(root: Option<&Path>, sid: &str) -> Option<StepUsage> {
    cursor_for(root, sid).and_then(|c| c.recent_steps.back().cloned())
}

/// Cumulative token totals per model from an Antigravity transcript, in the shape `Usage::turn` takes.
pub fn session_usage(root: Option<&Path>, sid: &str) -> Option<Value> {
    let c = cursor_for(root, sid)?;
    if c.totals.is_empty() {
        return None;
    }
    let mut out = Map::new();
    for (model, [inp, output, cache]) in c.totals {
        out.insert(
            model,
            json!({
                "inputTokens": inp,
                "outputTokens": output,
                "cacheReadInputTokens": cache,
                "cacheCreationInputTokens": 0,
            }),
        );
    }
    Some(Value::Object(out))
}

/// One `PLANNER_RESPONSE` step's token and model snapshot for prompt cache tracking.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct StepUsage {
    pub step_index: u64,
    pub input_tokens: u64,
    pub cache_read_tokens: u64,
    #[serde(default)]
    pub model: String,
    #[serde(default)]
    pub created_at: String,
}

/// Read `PLANNER_RESPONSE` token snapshots from an Antigravity transcript, optionally after `after_step`.
pub fn read_step_usage(root: Option<&Path>, sid: &str, after_step: Option<u64>) -> Vec<StepUsage> {
    let Some(c) = cursor_for(root, sid) else { return vec![] };
    if c.recent_steps.is_empty() {
        return vec![];
    }
    if let Some(after) = after_step {
        if c.last_step_index.is_none_or(|last| last <= after) {
            return vec![];
        }
        if !c.recent_truncated || c.recent_steps.front().is_some_and(|first| first.step_index <= after) {
            return c.recent_steps.into_iter().filter(|s| s.step_index > after).collect();
        }
    } else if !c.recent_truncated {
        return c.recent_steps.into_iter().collect();
    }
    let base = root.map(Path::to_path_buf).unwrap_or_else(default_root);
    let path = transcript_path(&base, sid);
    let Ok(file) = std::fs::File::open(&path) else { return vec![] };
    let mut reader = BufReader::new(file);
    let mut buf = Vec::new();
    let mut out: Vec<StepUsage> = vec![];
    loop {
        buf.clear();
        let Ok(n) = reader.read_until(b'\n', &mut buf) else { break };
        if n == 0 || !buf.ends_with(b"\n") {
            break;
        }
        if !has_bytes(&buf, b"\"PLANNER_RESPONSE\"") {
            continue;
        }
        let Ok(v) = serde_json::from_slice::<CursorLine>(buf.trim_ascii()) else { continue };
        if v.kind != Some("PLANNER_RESPONSE") {
            continue;
        }
        let Some(step_index) = v.step_index else { continue };
        if after_step.is_some_and(|last| step_index <= last) {
            continue;
        }
        let input_tokens = v.input_tokens.unwrap_or(0).max(0) as u64;
        let cache_read_tokens = v.cache_read_tokens.unwrap_or(0).max(0) as u64;
        let output_tokens = v.output_tokens.unwrap_or(0).max(0) as u64;
        if input_tokens == 0 && cache_read_tokens == 0 && output_tokens == 0 {
            continue;
        }
        let step = StepUsage {
            step_index,
            input_tokens,
            cache_read_tokens,
            model: v.model.unwrap_or_default(),
            created_at: v.created_at.unwrap_or_default(),
        };
        if out.last().is_some_and(|prev| prev.step_index == step_index) {
            *out.last_mut().unwrap() = step;
        } else {
            out.push(step);
        }
    }
    out
}

/// Per session, the tokens its transcript's steps used since a start time, for the Usage tab's sessions today.
/// A transcript whose size and time did not change since the last read is not read again.
#[derive(Default)]
pub struct Tally {
    files: HashMap<PathBuf, (u64, f64, f64, Spend)>,
}

impl Tally {
    /// Every session under `root` with steps since `start`, by session id. Blocking: it reads files.
    pub fn since(&mut self, root: &Path, start: f64) -> Vec<(String, Spend)> {
        let mut out = vec![];
        let mut seen = HashMap::new();
        for e in std::fs::read_dir(root.join("brain")).into_iter().flatten().flatten() {
            let sid = e.file_name().to_string_lossy().into_owned();
            let path = transcript_path(root, &sid);
            let Ok(meta) = std::fs::metadata(&path) else { continue };
            let changed = mtime(&path);
            if changed < start {
                continue;
            }
            let spend = match self.files.remove(&path) {
                Some(c) if (c.0, c.1, c.2) == (meta.len(), changed, start) => c.3,
                _ => steps_since(&path, start),
            };
            if spend.calls > 0 {
                out.push((sid, spend.clone()));
            }
            seen.insert(path, (meta.len(), changed, start, spend));
        }
        self.files = seen;
        out
    }
}

/// The tokens of a transcript's `PLANNER_RESPONSE` steps made at or after `start`, each step counted once.
fn steps_since(path: &Path, start: f64) -> Spend {
    let Ok(file) = std::fs::File::open(path) else { return Spend::default() };
    let mut steps: BTreeMap<u64, [u64; 3]> = BTreeMap::new();
    for (i, line) in BufReader::new(file).lines().map_while(Result::ok).enumerate() {
        if !line.contains("\"PLANNER_RESPONSE\"") {
            continue;
        }
        let Ok(v) = serde_json::from_str::<Value>(&line) else { continue };
        if v["type"] != "PLANNER_RESPONSE" {
            continue;
        }
        let t = v["created_at"].as_str().and_then(|s| chrono::DateTime::parse_from_rfc3339(s).ok());
        if t.is_none_or(|t| (t.timestamp_millis() as f64 / 1000.0) < start) {
            continue;
        }
        let n = |k: &str| v[k].as_u64().unwrap_or(0);
        let tokens = [n("input_tokens"), n("output_tokens"), n("cache_read_tokens")];
        if tokens == [0; 3] {
            continue;
        }
        // A step written twice keeps its last line; a step without an index counts on its own.
        steps.insert(v["step_index"].as_u64().unwrap_or(u64::MAX - i as u64), tokens);
    }
    let mut s = Spend::default();
    for [input, output, cache_read] in steps.into_values() {
        s.calls += 1;
        s.input += input;
        s.output += output;
        s.cache_read += cache_read;
        s.context += input + cache_read;
    }
    s
}

fn format_gap(sec: f64) -> String {
    let sec = sec.round().max(0.0) as i64;
    if sec >= 3600 {
        format!("{} h {:02} min", sec / 3600, (sec % 3600) / 60)
    } else if sec >= 60 {
        format!("{} min", sec / 60)
    } else {
        format!("{sec} s")
    }
}

/// Detect a prompt cache invalidation between consecutive `PLANNER_RESPONSE` steps, ignoring compactions and block rounding.
/// The notice reads `<prev prompt> -> <cached now>`: the whole prompt of the last step is the prefix the cache should hold, whatever of it was cached then.
/// Labels idle expiries (`>= 300s`), non-compaction prefix shrinks, and short-gap 1-step upstream misses that rebuild on the next step.
pub fn cache_invalidation_notice(prev: &StepUsage, cur: &StepUsage, next: Option<&StepUsage>) -> Option<String> {
    let prev_total = prev.input_tokens + prev.cache_read_tokens;
    let cur_total = cur.input_tokens + cur.cache_read_tokens;
    // Compactions drop total context by >50%; do not report them as cache invalidations.
    if cur_total * 2 < prev_total {
        return None;
    }
    if prev_total <= 15_000
        || prev_total.saturating_sub(cur.cache_read_tokens) <= 2049
        || cur.cache_read_tokens >= (prev_total as f64 * 0.75) as u64
        || cur.input_tokens <= 10_000
    {
        return None;
    }
    let mut details = vec![format!("{} uncached", crate::usage::k(cur.input_tokens as f64))];
    let t_prev = secs(&Value::String(prev.created_at.clone()));
    let t_cur = secs(&Value::String(cur.created_at.clone()));
    let gap = (t_prev > 0.0 && t_cur >= t_prev).then_some(t_cur - t_prev);
    if let Some(g) = gap {
        details.push(format!("{} gap", format_gap(g)));
    }
    let model_changed = !prev.model.is_empty() && !cur.model.is_empty() && prev.model != cur.model;
    if model_changed {
        details.push(format!("model {} -> {}", prev.model, cur.model));
    }
    let prefix_shrank = !model_changed && cur_total.saturating_add(2049) < prev_total;
    if prefix_shrank {
        details.push("prefix shrank".into());
    } else if !model_changed && gap.is_some_and(|g| g >= 300.0) {
        details.push("idle expiry".into());
    }
    let upstream_miss = !model_changed
        && !prefix_shrank
        && gap.is_some_and(|g| g < 300.0)
        && next.is_some_and(|n| {
            let same_model = cur.model.is_empty() || n.model.is_empty() || cur.model == n.model;
            same_model && n.cache_read_tokens >= prev_total.saturating_sub(2049)
        });
    let suffix = if upstream_miss { " (1-step upstream miss, rebuilt)" } else { "" };
    Some(format!(
        "cache invalidated: {} -> {} cached ({}){suffix}",
        crate::usage::k(prev_total as f64),
        crate::usage::k(cur.cache_read_tokens as f64),
        details.join(", ")
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_agy_process_is_the_cli_without_a_subcommand() {
        let args = |a: &[&str]| a.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert!(is_agy(&args(&["agy"])));
        assert!(is_agy(&args(&["/home/u/.local/bin/agy", "--continue"])));
        assert!(is_agy(&args(&["/home/u/.local/bin/agy", "-r", "abc"])));
        assert!(!is_agy(&args(&["/home/u/.local/bin/agy", "acp"])));
        assert!(!is_agy(&args(&["agy", "models"])));
        assert!(!is_agy(&args(&["vim", "agy"])));
    }

    #[test]
    fn an_adopted_session_goes_on_under_the_acp_agent_that_runs_agy() {
        let agent = |command: &str, protocol: &str| Agent {
            command: command.into(),
            protocol: protocol.into(),
            ..Agent::default()
        };
        let mut agents = BTreeMap::from([("codex".to_string(), agent("codex", "codex"))]);
        assert!(SOURCE.agent(&agents).is_err_and(|e| e.contains("no ACP agent in config [agents] runs agy")));
        agents.insert("gem".into(), agent("/home/u/.local/bin/agy", "acp"));
        assert_eq!(SOURCE.agent(&agents), Ok("gem".into()));
        let argv = resume_argv(&agents["gem"], "c0ffee").unwrap();
        assert_eq!(argv, ["/home/u/.local/bin/agy", "--conversation", "c0ffee"]);
        assert!(resume_argv(&agents["codex"], "c0ffee").is_none());
    }

    #[test]
    fn a_presence_lock_names_the_root_and_the_session() {
        let lock = Path::new("/h/.gemini/antigravity-cli/presence/b09262f6-c555.lock");
        assert_eq!(presence_session(lock), Some((PathBuf::from("/h/.gemini/antigravity-cli"), "b09262f6-c555".into())));
        assert_eq!(presence_session(Path::new("/h/.gemini/antigravity-cli/other/b09262f6.lock")), None);
        assert_eq!(presence_session(Path::new("/h/.gemini/antigravity-cli/presence/b09262f6.db")), None);
    }

    #[test]
    fn a_key_is_above_every_pid_dsh_and_vibe_key() {
        let k = key("b09262f6-c555-4097-9504-82052424fd98");
        assert!(is_key(k) && !crate::dsh_web::is_key(k) && !crate::vibe::is_key(k));
        assert!(!is_key(crate::vibe::key("b09262f6-c555-4097-9504-82052424fd98")));
        assert_eq!(k, key("b09262f6-c555-4097-9504-82052424fd98"));
    }

    #[test]
    fn title_and_user_request_unwrap_cleanly() {
        assert_eq!(parse_pbtxt_title("title:\"Casual Greeting\""), Some("Casual Greeting".into()));
        assert_eq!(parse_pbtxt_title("title:\"Say \\\"hi\\\"\""), Some("Say \"hi\"".into()));
        assert_eq!(
            user_text(
                "<USER_REQUEST>\nhello world\n</USER_REQUEST>\n<ADDITIONAL_METADATA>\nnow\n</ADDITIONAL_METADATA>"
            ),
            "hello world"
        );
    }

    #[test]
    fn peek_brief_and_page_read_transcript_steps() {
        let steps = vec![
            json!({"step_index": 0, "source": "USER_EXPLICIT", "type": "USER_INPUT", "status": "DONE",
                "created_at": "2026-11-28T12:00:00Z", "content": "<USER_REQUEST>\nhi\n</USER_REQUEST>"}),
            json!({"step_index": 1, "source": "MODEL", "type": "PLANNER_RESPONSE", "status": "DONE",
                "created_at": "2026-11-28T12:00:01Z", "thinking": "checking files",
                "tool_calls": [{"name": "run_command", "args": {"CommandLine": "\"echo ok\""}}]}),
            json!({"step_index": 2, "source": "MODEL", "type": "GENERIC", "status": "DONE",
                "created_at": "2026-11-28T12:00:02Z", "content": "Command exited with code 0.\n\nCommand output:\nok"}),
            json!({"step_index": 3, "source": "MODEL", "type": "PLANNER_RESPONSE", "status": "DONE",
                "created_at": "2026-11-28T12:00:03Z", "content": "## All set\nDone."}),
        ];
        assert_eq!(status(&steps), "idle");
        let p = read(&steps, 3);
        assert_eq!(p["user"], json!([["2026-11-28T12:00:00Z", "hi"]]));
        assert_eq!(p["assistant"], json!([["2026-11-28T12:00:03Z", "## All set\nDone."]]));
        assert_eq!(brief(&steps)["line"], "All set");
        let kinds: Vec<String> = page_events(&steps, None).iter().map(|e| as_text(&e["type"])).collect();
        assert_eq!(kinds, ["user", "reasoning", "tool", "tool_result", "assistant"]);
        // Incremental poll from step 2 still pairs tool_result with step 1's call id.
        let tail = page_events(&steps, Some(2));
        assert_eq!(tail[0]["type"], "tool_result");
        assert_eq!(tail[0]["tool_id"], "c1:0");
        assert_eq!(tail[1]["type"], "assistant");
    }

    #[test]
    fn open_ask_question_marks_session_waiting_for_question() {
        let steps = vec![json!({
            "step_index": 0, "source": "MODEL", "type": "PLANNER_RESPONSE", "status": "DONE",
            "created_at": "2026-11-28T12:00:00Z",
            "tool_calls": [{"name": "ask_question", "args": {"questions": "[{\"question\":\"Tea?\",\"options\":[\"Green\"]}]"}}]
        })];
        assert_eq!(status(&steps), "waiting: question");
        let b = brief(&steps);
        assert_eq!(b["ask"]["answerable"], false);
        assert_eq!(b["ask"]["questions"][0]["question"], "Tea?");
    }

    #[test]
    fn quota_json_maps_primary_group_to_five_hour_and_weekly_with_full_precision() {
        let raw = json!({
            "status": "SUCCESS",
            "command": {
                "name": "usage",
                "data": {
                    "groups": [
                        {
                            "name": "Gemini Models",
                            "buckets": [
                                {"id": "gemini-weekly", "name": "Weekly Limit Remaining", "window": "weekly",
                                 "remaining_fraction": 0.9844682812690735, "reset_time": "2026-12-05T12:16:44Z"},
                                {"id": "gemini-5h", "name": "Five Hour Limit Remaining", "window": "5h",
                                 "remaining_fraction": 0.943609893321991, "reset_time": "2026-11-28T17:16:44Z"}
                            ]
                        },
                        {
                            "name": "Third-party and GPT models",
                            "buckets": [
                                {"id": "3p-weekly", "name": "Weekly Limit Remaining", "window": "weekly",
                                 "remaining_fraction": 1, "reset_time": "1970-01-01T00:00:00Z"},
                                {"id": "3p-5h", "name": "Five Hour Limit Remaining", "window": "5h",
                                 "remaining_fraction": 1, "reset_time": "1970-01-01T00:00:00Z"}
                            ]
                        }
                    ]
                }
            }
        });
        let (windows, status) = parse_quota(&raw, "gemini-4-neon-high").unwrap();
        assert_eq!(status, "allowed");
        let keys: Vec<&String> = windows.keys().collect();
        assert_eq!(keys, ["five_hour", "seven_day", "3p-5h", "3p-weekly"]);
        assert_eq!(windows["five_hour"]["label"], "Gemini 5-hour");
        assert!((windows["five_hour"]["utilization"].as_f64().unwrap() - 0.056390106678009).abs() < 1e-12);
        assert!(windows["five_hour"]["resets_at"].as_f64().unwrap() > 1.7e9);
        assert_eq!(windows["seven_day"]["label"], "Gemini Weekly");
        assert!((windows["seven_day"]["utilization"].as_f64().unwrap() - 0.0155317187309265).abs() < 1e-12);
        assert_eq!(windows["3p-5h"]["label"], "Third-party & GPT 5-hour");
        assert_eq!(windows["3p-5h"]["utilization"], 0.0);
        assert!(windows["3p-5h"]["resets_at"].is_null());

        // Switching primary model to a non-Gemini model promotes the secondary group to five_hour/seven_day.
        let (other, _) = parse_quota(&raw, "gpt-oss-120b-medium").unwrap();
        let okeys: Vec<&String> = other.keys().collect();
        assert_eq!(okeys, ["five_hour", "seven_day", "gemini-5h", "gemini-weekly"]);
        assert_eq!(other["five_hour"]["label"], "Third-party & GPT 5-hour");
    }

    #[test]
    fn session_usage_sums_planner_response_tokens() {
        let dir = std::env::temp_dir().join(format!("seimei-agy-usage-{}", std::process::id()));
        let sid = "test-session-1";
        let path = transcript_path(&dir, sid);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let lines = [
            json!({"step_index": 0, "type": "USER_INPUT", "content": "hi"}).to_string(),
            json!({"step_index": 1, "type": "PLANNER_RESPONSE", "model": "gemini-4-neon-high",
                "input_tokens": 1000, "cache_read_tokens": 500, "output_tokens": 120})
            .to_string(),
            json!({"step_index": 2, "type": "GENERIC", "content": "ok"}).to_string(),
            json!({"step_index": 3, "type": "PLANNER_RESPONSE", "model": "gemini-4-neon-high",
                "input_tokens": 250, "cache_read_tokens": 1500, "output_tokens": 80})
            .to_string(),
        ];
        std::fs::write(&path, lines.join("\n") + "\n").unwrap();
        let u = session_usage(Some(&dir), sid).unwrap();
        assert_eq!(u["gemini-4-neon-high"]["inputTokens"], 1250);
        assert_eq!(u["gemini-4-neon-high"]["outputTokens"], 200);
        assert_eq!(u["gemini-4-neon-high"]["cacheReadInputTokens"], 2000);
        assert_eq!(u["gemini-4-neon-high"]["cacheCreationInputTokens"], 0);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    #[ignore = "runs the local agy binary for a read-only quota check"]
    async fn live_quota_fetch_and_report() {
        let bin = PathBuf::from(crate::paths::expand("~/.local/bin/agy"));
        let cfg = QuotaPoll { command: bin, env: vec![], primary_model: "gemini-4-neon-high".into() };
        let (windows, status) = fetch_quota(&cfg).await.expect("live agy /usage succeeded");
        assert!(windows.contains_key("five_hour"), "missing five_hour: {windows:?}");
        let dir = std::env::temp_dir().join(format!("seimei-agy-live-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let u = crate::usage::Usage::new(&dir, None);
        u.set_windows("agy", windows, &status, "agy");
        let report = u.report(None, &std::collections::HashMap::new());
        println!(
            "STATUS: {status}\nREPORT:\n{report}\nSNAPSHOT:\n{}",
            serde_json::to_string_pretty(&u.snapshot()).unwrap()
        );
        assert!(report.contains("% used"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn cache_invalidation_detects_busts_and_ignores_normal_growth_rounding_and_compaction() {
        let step = |idx, inp, cache, model: &str, ts: &str| StepUsage {
            step_index: idx,
            input_tokens: inp,
            cache_read_tokens: cache,
            model: model.into(),
            created_at: ts.into(),
        };
        // Normal growth: no notice.
        let p = step(1, 10_000, 90_000, "gemini-4-neon-high", "2026-11-28T12:00:00Z");
        let c = step(2, 1_000, 100_000, "gemini-4-neon-high", "2026-11-28T12:00:10Z");
        assert_eq!(cache_invalidation_notice(&p, &c, None), None);

        // 2049-token block rounding: no notice.
        let p = step(2, 2_000, 98_000, "gemini-4-neon-high", "2026-11-28T12:00:10Z");
        let c = step(3, 4_500, 95_951, "gemini-4-neon-high", "2026-11-28T12:00:20Z");
        assert_eq!(cache_invalidation_notice(&p, &c, None), None);

        // Compaction (>50% drop in total context): no notice.
        let p = step(3, 1_000, 109_000, "gemini-4-neon-high", "2026-11-28T12:00:20Z");
        let c = step(4, 20_000, 0, "gemini-4-neon-high", "2026-11-28T12:00:30Z");
        assert_eq!(cache_invalidation_notice(&p, &c, None), None);

        // Full bust (a 110k prompt -> 0 cached, 7 min gap -> idle expiry).
        let p = step(4, 1_000, 109_000, "gemini-4-neon-high", "2026-11-28T12:00:00Z");
        let c = step(5, 110_000, 0, "gemini-4-neon-high", "2026-11-28T12:07:00Z");
        assert_eq!(
            cache_invalidation_notice(&p, &c, None).as_deref(),
            Some("cache invalidated: 110k -> 0 cached (110k uncached, 7 min gap, idle expiry)")
        );

        // Partial bust (a 78k prompt -> 54k cached, 45 s gap).
        let p = step(5, 2_000, 76_000, "gemini-4-neon-high", "2026-11-28T12:07:00Z");
        let c = step(6, 25_000, 54_000, "gemini-4-neon-high", "2026-11-28T12:07:45Z");
        assert_eq!(
            cache_invalidation_notice(&p, &c, None).as_deref(),
            Some("cache invalidated: 78k -> 54k cached (25k uncached, 45 s gap)")
        );

        // Model switch (an 81k prompt -> 0 cached, 12 s gap), not marked transient even if next step caches.
        let p = step(6, 1_000, 80_000, "gemini-4-neon-high", "2026-11-28T12:07:45Z");
        let c = step(7, 82_000, 0, "gemini-4-hydrogen-medium", "2026-11-28T12:07:57Z");
        let n = step(8, 2_000, 82_000, "gemini-4-hydrogen-medium", "2026-11-28T12:08:05Z");
        assert_eq!(
            cache_invalidation_notice(&p, &c, Some(&n)).as_deref(),
            Some(
                "cache invalidated: 81k -> 0 cached (82k uncached, 12 s gap, model gemini-4-neon-high -> \
                 gemini-4-hydrogen-medium)"
            )
        );

        // A second miss in a row: the last step's whole prompt, not the part of it that was cached.
        let p = step(8, 267_000, 120_000, "gemini-4-neon-high", "2026-11-28T12:10:00Z");
        let c = step(9, 294_000, 120_000, "gemini-4-neon-high", "2026-11-28T12:13:00Z");
        assert_eq!(
            cache_invalidation_notice(&p, &c, None).as_deref(),
            Some("cache invalidated: 387k -> 120k cached (294k uncached, 3 min gap)")
        );

        // A step with nothing cached before: its whole prompt still.
        let p = step(9, 40_000, 0, "gemini-4-neon-high", "2026-11-28T12:13:00Z");
        let c = step(10, 41_000, 0, "gemini-4-neon-high", "2026-11-28T12:13:30Z");
        assert_eq!(
            cache_invalidation_notice(&p, &c, None).as_deref(),
            Some("cache invalidated: 40k -> 0 cached (41k uncached, 30 s gap)")
        );

        // Short-gap 1-step upstream miss: next step immediately rebounds after cur rebuilds the cache.
        let p = step(10, 2_000, 108_000, "gemini-4-neon-high", "2026-11-28T12:14:00Z");
        let c = step(11, 111_000, 0, "gemini-4-neon-high", "2026-11-28T12:14:10Z");
        let n = step(12, 2_000, 108_500, "gemini-4-neon-high", "2026-11-28T12:14:20Z");
        assert_eq!(
            cache_invalidation_notice(&p, &c, Some(&n)).as_deref(),
            Some(
                "cache invalidated: 110k -> 0 cached (111k uncached, 10 s gap) \
                 (1-step upstream miss, rebuilt)"
            )
        );

        // Next step stays uncached: genuine invalidation, not a 1-step miss.
        let n_miss = step(12, 113_000, 0, "gemini-4-neon-high", "2026-11-28T12:14:20Z");
        assert_eq!(
            cache_invalidation_notice(&p, &c, Some(&n_miss)).as_deref(),
            Some("cache invalidated: 110k -> 0 cached (111k uncached, 10 s gap)")
        );
    }

    #[test]
    fn cache_invalidation_separates_idle_expiry_prefix_shrink_and_short_gap_rebuilds() {
        let step = |idx, inp, cache, model: &str, ts: &str| StepUsage {
            step_index: idx,
            input_tokens: inp,
            cache_read_tokens: cache,
            model: model.into(),
            created_at: ts.into(),
        };

        // >= 300s idle LRU expiry stays labeled `idle expiry` even when the next step hits the rebuilt cache.
        let p = step(1, 2_000, 451_000, "gemini-4-neon-high", "2026-11-28T12:00:00Z");
        let c_boundary = step(2, 458_000, 0, "gemini-4-neon-high", "2026-11-28T12:05:00Z");
        let n = step(3, 1_500, 458_000, "gemini-4-neon-high", "2026-11-28T12:05:10Z");
        let msg = cache_invalidation_notice(&p, &c_boundary, Some(&n)).unwrap();
        assert_eq!(msg, "cache invalidated: 453k -> 0 cached (458k uncached, 5 min gap, idle expiry)");
        assert!(!msg.contains("1-step upstream miss"));

        // Overnight gap with static system prompt still cached is also `idle expiry`.
        let c_long = step(2, 444_000, 9_400, "gemini-4-neon-high", "2026-11-28T21:25:00Z");
        let n_long = step(3, 1_500, 453_400, "gemini-4-neon-high", "2026-11-28T21:25:15Z");
        assert_eq!(
            cache_invalidation_notice(&p, &c_long, Some(&n_long)).as_deref(),
            Some("cache invalidated: 453k -> 9k cached (444k uncached, 9 h 25 min gap, idle expiry)")
        );

        // < 300s (299 s) partial stale-replica miss that rebuilds on the next step is labeled `(1-step upstream miss, rebuilt)`.
        let p_short = step(10, 2_000, 108_000, "gemini-4-neon-high", "2026-11-28T12:00:00Z");
        let c_short = step(11, 101_000, 49_000, "gemini-4-neon-high", "2026-11-28T12:04:59Z");
        let n_short = step(12, 1_000, 150_000, "gemini-4-neon-high", "2026-11-28T12:05:10Z");
        assert_eq!(
            cache_invalidation_notice(&p_short, &c_short, Some(&n_short)).as_deref(),
            Some("cache invalidated: 110k -> 49k cached (101k uncached, 4 min gap) (1-step upstream miss, rebuilt)")
        );

        // Non-compaction prompt shrink (`cur_total + 2049 < prev_total`) is labeled `prefix shrank` and never `1-step upstream miss`.
        let p_shrink = step(20, 1_273, 48_000, "gemini-4-neon-high", "2026-11-28T07:52:20Z");
        let c_shrink = step(21, 33_136, 0, "gemini-4-neon-high", "2026-11-28T07:57:14Z");
        let n_shrink = step(22, 2_000, 31_087, "gemini-4-neon-high", "2026-11-28T07:57:30Z");
        assert_eq!(
            cache_invalidation_notice(&p_shrink, &c_shrink, Some(&n_shrink)).as_deref(),
            Some("cache invalidated: 49k -> 0 cached (33k uncached, 4 min gap, prefix shrank)")
        );

        // Shrink after a >= 300s gap still reports `prefix shrank` rather than hiding under `idle expiry`.
        let c_shrink_idle = step(21, 33_136, 0, "gemini-4-neon-high", "2026-11-28T08:02:20Z");
        assert_eq!(
            cache_invalidation_notice(&p_shrink, &c_shrink_idle, Some(&n_shrink)).as_deref(),
            Some("cache invalidated: 49k -> 0 cached (33k uncached, 10 min gap, prefix shrank)")
        );

        // Boundary: `cur_total + 2049 == prev_total` is within block rounding and not flagged as `prefix shrank`.
        let p_edge = step(30, 0, 50_000, "gemini-4-neon-high", "2026-11-28T12:00:00Z");
        let c_edge = step(31, 47_951, 0, "gemini-4-neon-high", "2026-11-28T12:00:30Z");
        assert_eq!(
            cache_invalidation_notice(&p_edge, &c_edge, None).as_deref(),
            Some("cache invalidated: 50k -> 0 cached (48k uncached, 30 s gap)")
        );
    }

    #[test]
    fn view_transcript_prefers_full_and_falls_back_to_compact() {
        let dir = std::env::temp_dir().join(format!("seimei-agy-full-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let sid = "s-full-1";
        let compact = transcript_path(&dir, sid);
        let full = full_transcript_path(&dir, sid);
        std::fs::create_dir_all(compact.parent().unwrap()).unwrap();
        std::fs::write(&compact, "{}\n").unwrap();
        assert_eq!(view_transcript_path(&dir, sid), compact);
        std::fs::write(&full, "{}\n").unwrap();
        assert_eq!(view_transcript_path(&dir, sid), full);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn page_events_keeps_long_text_and_surfaces_checkpoint_system_and_unpaired_results() {
        let long_reply = "r".repeat(25_000);
        let long_result = "x".repeat(10_000);
        let steps = vec![
            json!({"step_index": 0, "source": "USER_AUTO", "type": "USER_INPUT", "status": "DONE",
                "created_at": "2026-11-28T12:00:00Z", "content": "<USER_REQUEST>\nqueued note\n</USER_REQUEST>"}),
            json!({"step_index": 1, "source": "SYSTEM", "type": "SYSTEM_MESSAGE", "status": "DONE",
                "created_at": "2026-11-28T12:00:01Z",
                "content": "The following is a <SYSTEM_MESSAGE> not actually sent by the user.\n\n<SYSTEM_MESSAGE>\nReminder: work efficiently. In this turn, issue in parallel...\n</SYSTEM_MESSAGE>"}),
            json!({"step_index": 2, "source": "SYSTEM", "type": "SYSTEM_MESSAGE", "status": "DONE",
                "created_at": "2026-11-28T12:00:02Z",
                "content": "The following is a <SYSTEM_MESSAGE> not actually sent by the user.\n\n<SYSTEM_MESSAGE>\n[Message] sender=system content=[Notice] Server restarted.\n</SYSTEM_MESSAGE>"}),
            json!({"step_index": 20, "source": "SYSTEM", "type": "SYSTEM_MESSAGE", "status": "DONE",
                "created_at": "2026-11-28T12:00:02Z",
                "content": "<SYSTEM_MESSAGE>\n[Message] timestamp=2026-11-28T12:00:02Z sender=sid/task-42 priority=HIGH content=Task id \"sid/task-42\" finished with result:\nCommand exited with code 0.\nhello\n</SYSTEM_MESSAGE>"}),
            json!({"step_index": 21, "source": "SYSTEM", "type": "SYSTEM_MESSAGE", "status": "DONE",
                "created_at": "2026-11-28T12:00:02Z",
                "content": "<SYSTEM_MESSAGE>\nCustom system alert.\n</SYSTEM_MESSAGE>"}),
            json!({"step_index": 3, "type": "CHECKPOINT", "created_at": "2026-11-28T12:00:03Z"}),
            json!({"step_index": 4, "source": "MODEL", "type": "GENERIC", "status": "DONE",
                "created_at": "2026-11-28T12:00:04Z", "content": long_result}),
            json!({"step_index": 5, "source": "MODEL", "type": "PLANNER_RESPONSE", "status": "DONE",
                "created_at": "2026-11-28T12:00:05Z", "content": long_reply,
                "tool_calls": [{"name": "grep_search", "args": {"Query": "foo", "SearchPath": "src/"}}]}),
        ];
        let evs = page_events(&steps, None);
        assert_eq!(evs[0]["type"], "user");
        assert_eq!(evs[0]["text"], "queued note");
        // Step 1 reminder and step 2 internal [Message] notice are filtered; step 20 folds into tool+tool_result; step 21 surfaces as system.
        assert_eq!((evs[1]["type"].as_str(), evs[1]["tool_id"].as_str(), evs[1]["summary"].as_str()), (Some("tool"), Some("m20"), Some("task-42 exited 0")));
        assert_eq!((evs[2]["type"].as_str(), evs[2]["tool_id"].as_str(), evs[2]["error"].as_bool()), (Some("tool_result"), Some("m20"), Some(false)));
        assert_eq!(evs[3]["type"], "system");
        assert_eq!(evs[3]["text"], "Custom system alert.");
        assert_eq!(evs[4]["type"], "system");
        assert_eq!(evs[4]["text"], "Context compacted");
        // Unpaired GENERIC emits a synthetic tool + tool_result pair with >4k chars intact.
        assert_eq!(evs[5]["type"], "tool");
        assert_eq!(evs[5]["tool_id"], "g4");
        assert_eq!(evs[6]["type"], "tool_result");
        assert_eq!(evs[6]["tool_id"], "g4");
        assert_eq!(evs[6]["text"].as_str().unwrap().len(), 10_000);
        // Long reply (>20k) is not truncated and tool summary reads PascalCase Query.
        assert_eq!(evs[7]["type"], "assistant");
        assert_eq!(evs[7]["text"].as_str().unwrap().len(), 25_000);
        assert_eq!(evs[8]["type"], "tool");
        assert_eq!(evs[8]["summary"], "foo");
        assert!(evs[8].get("command").is_none());
        // Multi-line CommandLine keeps a one-line summary and attaches the full command.
        let run = page_events(
            &[json!({"step_index": 6, "source": "MODEL", "type": "PLANNER_RESPONSE", "status": "DONE",
                "created_at": "2026-11-28T12:00:06Z",
                "tool_calls": [{"name": "run_command", "args": {"CommandLine": "\"echo one\\necho two\""}}]})],
            None,
        );
        assert_eq!(
            (run[0]["summary"].as_str(), run[0]["command"].as_str()),
            (Some("echo one"), Some("echo one\necho two"))
        );
    }

    #[test]
    fn timeline_streams_in_progress_step_and_holds_cursor_until_done() {
        let dir = std::env::temp_dir().join(format!("seimei-agy-prog-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("transcript.jsonl");
        let row = Live {
            pid: key("s-prog"),
            session_id: "s-prog".into(),
            cwd: "/tmp".into(),
            name: "agy".into(),
            status: "busy".into(),
            since: 0.0,
            active: 0.0,
            kind: "agy".into(),
            origin: String::new(),
            origin_pid: 0,
            view_pid: 0,
            rec: json!({"agy": {"transcript": path}}),
        };
        // Step 0 is done; step 1 streams immediately while holding `next` at 1 so later chunks update it in place.
        let initial = [
            json!({"step_index": 0, "type": "USER_INPUT", "status": "DONE",
                "created_at": "2026-11-28T12:00:00Z", "content": "hi"}),
            json!({"step_index": 1, "type": "PLANNER_RESPONSE", "status": "RUNNING",
                "created_at": "2026-11-28T12:00:01Z", "thinking": "drafting", "content": "partial"}),
        ];
        std::fs::write(&path, initial.iter().map(|v| v.to_string() + "\n").collect::<String>()).unwrap();
        let tl1 = timeline(&row, None).unwrap();
        let ev1 = tl1["events"].as_array().unwrap();
        assert_eq!(ev1.len(), 3);
        assert_eq!(ev1[0]["type"], "user");
        assert_eq!(
            (ev1[1]["id"].as_str(), ev1[1]["type"].as_str(), ev1[1]["text"].as_str()),
            (Some("t1"), Some("reasoning"), Some("drafting"))
        );
        assert_eq!(
            (ev1[2]["id"].as_str(), ev1[2]["type"].as_str(), ev1[2]["text"].as_str()),
            (Some("a1"), Some("assistant"), Some("partial"))
        );
        assert_eq!(tl1["next"], json!(1), "cursor stays at the in-progress step");

        // Later, step 1 completes with a newer line at the same step_index and re-emits the same stable ids.
        let mut all = initial.to_vec();
        all.push(json!({"step_index": 1, "type": "PLANNER_RESPONSE", "status": "DONE",
            "created_at": "2026-11-28T12:00:02Z", "thinking": "drafting done", "content": "finished answer"}));
        std::fs::write(&path, all.iter().map(|v| v.to_string() + "\n").collect::<String>()).unwrap();
        let tl2 = timeline(&row, tl1["next"].as_u64()).unwrap();
        assert_eq!(tl2["reset"], json!(false));
        let ev2 = tl2["events"].as_array().unwrap();
        assert_eq!(ev2.len(), 2);
        assert_eq!((ev2[0]["id"].as_str(), ev2[0]["text"].as_str()), (Some("t1"), Some("drafting done")));
        assert_eq!((ev2[1]["id"].as_str(), ev2[1]["text"].as_str()), (Some("a1"), Some("finished answer")));
        assert_eq!(tl2["next"], json!(2));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn brief_cache_avoids_rereading_and_invalidates_on_growth() {
        let dir = std::env::temp_dir().join(format!("seimei-agy-bcache-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("transcript.jsonl");
        let reads = |p: &Path| *BRIEF_READS.lock().unwrap().get(p).unwrap_or(&0);

        let lines1 = [
            json!({"step_index": 0, "type": "USER_INPUT", "status": "DONE",
                "created_at": "2026-11-28T12:00:00Z", "content": "hi"}),
            json!({"step_index": 1, "type": "PLANNER_RESPONSE", "status": "DONE", "model": "gemini-4-neon-high",
                "created_at": "2026-11-28T12:00:01Z", "content": "First answer."}),
        ];
        std::fs::write(&path, lines1.iter().map(|v| v.to_string() + "\n").collect::<String>()).unwrap();
        let b1 = read_brief(&path, None).unwrap();
        assert_eq!(reads(&path), 1);
        assert_eq!(b1.status, "idle");
        assert_eq!(b1.brief["line"], "First answer.");
        assert_eq!(b1.model.as_deref(), Some("gemini-4-neon-high"));

        // Second call on unchanged file hits cache with zero disk reads.
        let b2 = read_brief(&path, None).unwrap();
        assert_eq!(reads(&path), 1);
        assert_eq!(b2.status, b1.status);
        assert_eq!(b2.brief, b1.brief);
        assert_eq!(b2.model, b1.model);

        // Appending a new open tool call invalidates the cache and preserves prior line/model.
        let mut lines2 = lines1.to_vec();
        lines2.push(json!({"step_index": 2, "type": "PLANNER_RESPONSE", "status": "DONE",
            "created_at": "2026-11-28T12:00:02Z",
            "tool_calls": [{"name": "run_command", "args": {"CommandLine": "\"ls\""}}]}));
        std::fs::write(&path, lines2.iter().map(|v| v.to_string() + "\n").collect::<String>()).unwrap();
        let b3 = read_brief(&path, None).unwrap();
        assert_eq!(reads(&path), 2);
        assert_eq!(b3.status, "busy");
        assert_eq!(b3.brief["doing"]["tool"], "run_command");
        assert_eq!(b3.brief["line"], "First answer.");
        assert_eq!(b3.model.as_deref(), Some("gemini-4-neon-high"));

        // A giant >512 KB tool output at the tail widens past BRIEF_TAIL so open calls and model stay accurate.
        let mut lines3 = lines2;
        lines3.push(json!({"step_index": 3, "type": "GENERIC", "status": "DONE",
            "created_at": "2026-11-28T12:00:03Z", "content": "x".repeat(600_000)}));
        std::fs::write(&path, lines3.iter().map(|v| v.to_string() + "\n").collect::<String>()).unwrap();
        BRIEF_CACHE.lock().unwrap().remove(&path);
        let b4 = read_brief(&path, None).unwrap();
        assert_eq!(reads(&path), 3);
        assert_eq!(b4.status, "busy");
        assert!(b4.brief["doing"].is_null());
        assert_eq!(b4.model.as_deref(), Some("gemini-4-neon-high"));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn page_reads_once_and_caches_unchanged_transcript() {
        let dir = std::env::temp_dir().join(format!("seimei-agy-pcache-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("transcript_full.jsonl");
        let reads = |p: &Path| *STEPS_READS.lock().unwrap().get(p).unwrap_or(&0);
        let row = Live {
            pid: key("s-pcache"),
            session_id: "s-pcache".into(),
            cwd: "/tmp".into(),
            name: "agy".into(),
            status: "busy".into(),
            since: 0.0,
            active: 0.0,
            kind: "agy".into(),
            origin: String::new(),
            origin_pid: 0,
            view_pid: 0,
            rec: json!({"agy": {"transcript": path}}),
        };
        let initial = [
            json!({"step_index": 0, "type": "USER_INPUT", "status": "DONE",
                "created_at": "2026-11-28T12:00:00Z", "content": "hi"}),
            json!({"step_index": 1, "type": "PLANNER_RESPONSE", "status": "DONE",
                "created_at": "2026-11-28T12:00:01Z", "content": "working",
                "tool_calls": [{"name": "run_command", "args": {"CommandLine": "\"cargo test\""}}]}),
        ];
        std::fs::write(&path, initial.iter().map(|v| v.to_string() + "\n").collect::<String>()).unwrap();

        // Single page() call computes both timeline and brief from one file read.
        let (tl1, open1) = SOURCE.page(&row, None).unwrap();
        assert_eq!(reads(&path), 1);
        assert_eq!(tl1["events"].as_array().unwrap().len(), 3);
        assert_eq!(open1["doing"]["tool"], "run_command");

        // Repeated page() and peek() on unchanged file hit the step cache with zero disk reads.
        let (tl2, open2) = SOURCE.page(&row, tl1["next"].as_u64()).unwrap();
        let _ = SOURCE.peek(&row, 3).unwrap();
        assert_eq!(reads(&path), 1);
        assert_eq!(tl2["events"].as_array().unwrap().len(), 0);
        assert_eq!(open2, open1);

        // Appending a result invalidates the step cache and emits the new event.
        let mut updated = initial.to_vec();
        updated.push(json!({"step_index": 2, "type": "GENERIC", "status": "DONE",
            "created_at": "2026-11-28T12:00:02Z", "content": "Command exited with code 0."}));
        std::fs::write(&path, updated.iter().map(|v| v.to_string() + "\n").collect::<String>()).unwrap();
        let (tl3, open3) = SOURCE.page(&row, tl1["next"].as_u64()).unwrap();
        assert_eq!(reads(&path), 2);
        assert_eq!(tl3["events"].as_array().unwrap().len(), 1);
        assert_eq!(tl3["events"][0]["type"], "tool_result");
        assert!(open3["doing"].is_null());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn timeline_ignores_stale_running_steps_before_latest_turn() {
        let steps = vec![
            json!({"step_index": 10, "type": "GENERIC", "status": "RUNNING", "content": "bg task"}),
            json!({"step_index": 20, "type": "PLANNER_RESPONSE", "status": "DONE", "content": "moved on"}),
        ];
        let tl = timeline_from_steps(&steps, None);
        assert_eq!(tl["next"], 21);
        let poll = timeline_from_steps(&steps, Some(21));
        assert_eq!(poll["events"].as_array().unwrap().len(), 0);
        assert_eq!(poll["next"], 21);

        let mut live = steps;
        live.push(json!({"step_index": 21, "type": "GENERIC", "status": "RUNNING", "content": "active"}));
        let tl_live = timeline_from_steps(&live, Some(21));
        assert_eq!(tl_live["next"], 21);

        // More than PAGE_EVENTS caps to the newest PAGE_EVENTS and flags reset=true so clients drop stale history.
        let many: Vec<Value> = (0..(PAGE_EVENTS as u64 + 50))
            .map(|i| json!({"step_index": i, "type": "PLANNER_RESPONSE", "status": "DONE", "content": format!("m{i}")}))
            .collect();
        let capped = timeline_from_steps(&many, Some(0));
        assert_eq!(capped["events"].as_array().unwrap().len(), PAGE_EVENTS);
        assert_eq!(capped["reset"], true);
        assert_eq!(capped["events"].as_array().unwrap().last().unwrap()["text"], format!("m{}", PAGE_EVENTS + 49));
    }

    fn pb_varint(out: &mut Vec<u8>, mut v: u64) {
        loop {
            let mut b = (v & 0x7f) as u8;
            v >>= 7;
            if v != 0 {
                b |= 0x80;
            }
            out.push(b);
            if v == 0 {
                break;
            }
        }
    }

    fn pb_tag(out: &mut Vec<u8>, field: u32, wt: u8) {
        pb_varint(out, (u64::from(field) << 3) | u64::from(wt));
    }

    fn pb_field_varint(out: &mut Vec<u8>, field: u32, v: u64) {
        pb_tag(out, field, 0);
        pb_varint(out, v);
    }

    fn pb_field_bytes(out: &mut Vec<u8>, field: u32, data: &[u8]) {
        pb_tag(out, field, 2);
        pb_varint(out, data.len() as u64);
        out.extend_from_slice(data);
    }

    fn pb_meta(secs: i64) -> Vec<u8> {
        let mut ts = vec![];
        pb_field_varint(&mut ts, 1, secs as u64);
        let mut meta = vec![];
        pb_field_bytes(&mut meta, 1, &ts);
        meta
    }

    fn pb_planner(secs: i64, thinking: &str, text: &str, calls: &[(&str, &str)]) -> Vec<u8> {
        let mut pr = vec![];
        if !text.is_empty() {
            pb_field_bytes(&mut pr, 1, text.as_bytes());
        }
        if !thinking.is_empty() {
            pb_field_bytes(&mut pr, 3, thinking.as_bytes());
        }
        for (name, args_json) in calls {
            let mut tc = vec![];
            pb_field_bytes(&mut tc, 2, name.as_bytes());
            pb_field_bytes(&mut tc, 3, args_json.as_bytes());
            pb_field_bytes(&mut pr, 7, &tc);
        }
        let mut step = vec![];
        pb_field_varint(&mut step, 1, 15);
        pb_field_varint(&mut step, 4, 8);
        pb_field_bytes(&mut step, 5, &pb_meta(secs));
        pb_field_bytes(&mut step, 20, &pr);
        step
    }

    fn pb_generic(secs: i64, output: &str, err: &str) -> Vec<u8> {
        let mut step = vec![];
        pb_field_varint(&mut step, 1, 132);
        pb_field_bytes(&mut step, 5, &pb_meta(secs));
        if !err.is_empty() {
            let mut ed = vec![];
            pb_field_bytes(&mut ed, 2, err.as_bytes());
            pb_field_bytes(&mut step, 31, &ed);
        }
        if !output.is_empty() {
            let mut res = vec![];
            pb_field_bytes(&mut res, 1, output.as_bytes());
            let mut body = vec![];
            pb_field_bytes(&mut body, 2, &res);
            pb_field_bytes(&mut step, 140, &body);
        }
        step
    }

    #[test]
    fn protobuf_decoder_parses_all_step_types_and_tolerates_truncation() {
        // USER_INPUT (14)
        let mut ui = vec![];
        pb_field_bytes(&mut ui, 2, b"hello agent");
        let mut s_ui = vec![];
        pb_field_bytes(&mut s_ui, 5, &pb_meta(1_795_987_948));
        pb_field_bytes(&mut s_ui, 19, &ui);
        let v = decode_db_step(0, 14, 3, &s_ui).unwrap();
        assert_eq!(
            (v["type"].as_str(), v["status"].as_str(), v["content"].as_str()),
            (Some("USER_INPUT"), Some("DONE"), Some("hello agent"))
        );
        assert_eq!(v["created_at"], "2026-11-29T21:32:28Z");

        // PLANNER_RESPONSE (15, status=8 GENERATING) with thinking, text and tool call.
        let s_pr = pb_planner(
            1_795_987_949,
            "checking tests",
            "Running now",
            &[("run_command", r#"{"CommandLine":"cargo test"}"#)],
        );
        let v = decode_db_step(1, 15, 8, &s_pr).unwrap();
        assert_eq!(v["type"], "PLANNER_RESPONSE");
        assert_eq!(v["status"], "GENERATING");
        assert_eq!(v["thinking"], "checking tests");
        assert_eq!(v["content"], "Running now");
        assert_eq!(v["tool_calls"][0]["name"], "run_command");
        assert_eq!(v["tool_calls"][0]["args"]["CommandLine"], "cargo test");

        // GENERIC (132, status=7 ERROR with error_details fallback and status=9 WAITING).
        let s_err = pb_generic(1_795_987_950, "", "file does not exist");
        let v = decode_db_step(2, 132, 7, &s_err).unwrap();
        assert_eq!(
            (v["type"].as_str(), v["status"].as_str(), v["content"].as_str()),
            (Some("GENERIC"), Some("ERROR"), Some("file does not exist"))
        );
        let v_wait = decode_db_step(3, 132, 9, &[]).unwrap();
        assert_eq!(status(&[v_wait]), "waiting: approval");

        // ERROR_MESSAGE (17), CHECKPOINT (23), SYSTEM_MESSAGE (101).
        let mut em_inner = vec![];
        pb_field_bytes(&mut em_inner, 2, b"bad output");
        let mut em = vec![];
        pb_field_bytes(&mut em, 3, &em_inner);
        let mut s_em = vec![];
        pb_field_bytes(&mut s_em, 24, &em);
        let v = decode_db_step(4, 17, 3, &s_em).unwrap();
        assert_eq!((v["type"].as_str(), v["content"].as_str()), (Some("ERROR_MESSAGE"), Some("bad output")));

        let v = decode_db_step(5, 23, 3, &[]).unwrap();
        assert_eq!(v["type"], "CHECKPOINT");

        let mut sm = vec![];
        pb_field_bytes(&mut sm, 1, b"notice");
        let mut s_sm = vec![];
        pb_field_bytes(&mut s_sm, 114, &sm);
        let v = decode_db_step(6, 101, 3, &s_sm).unwrap();
        assert_eq!((v["type"].as_str(), v["content"].as_str()), (Some("SYSTEM_MESSAGE"), Some("notice")));

        // Unknown step type returns None; truncated wire bytes do not panic.
        assert!(decode_db_step(7, 999, 3, &[]).is_none());
        let trunc = decode_db_step(8, 15, 8, &[0x0a, 0xff, 0x01]).unwrap();
        assert_eq!(trunc["status"], "GENERATING");
    }

    struct TestDb {
        handle: *mut c_void,
        db: *mut c_void,
        exec: unsafe extern "C" fn(*mut c_void, *const c_char, *const c_void, *mut c_void, *mut *mut c_char) -> c_int,
        prepare: unsafe extern "C" fn(*mut c_void, *const c_char, c_int, *mut *mut c_void, *mut *const c_char) -> c_int,
        bind_i64: unsafe extern "C" fn(*mut c_void, c_int, i64) -> c_int,
        bind_blob: unsafe extern "C" fn(*mut c_void, c_int, *const c_void, c_int, isize) -> c_int,
        step: unsafe extern "C" fn(*mut c_void) -> c_int,
        finalize: unsafe extern "C" fn(*mut c_void) -> c_int,
        close: unsafe extern "C" fn(*mut c_void) -> c_int,
    }

    impl TestDb {
        fn open(path: &Path) -> Option<TestDb> {
            unsafe fn sym<T: Copy>(h: *mut c_void, name: &CStr) -> Option<T> {
                let p = unsafe { libc::dlsym(h, name.as_ptr()) };
                if p.is_null() { None } else { Some(unsafe { std::mem::transmute_copy(&p) }) }
            }
            let handle = unsafe { libc::dlopen(c"libsqlite3.so.0".as_ptr(), libc::RTLD_LAZY | libc::RTLD_LOCAL) };
            if handle.is_null() {
                return None;
            }
            unsafe {
                let open_v2: unsafe extern "C" fn(*const c_char, *mut *mut c_void, c_int, *const c_char) -> c_int =
                    sym(handle, c"sqlite3_open_v2")?;
                let exec: unsafe extern "C" fn(
                    *mut c_void,
                    *const c_char,
                    *const c_void,
                    *mut c_void,
                    *mut *mut c_char,
                ) -> c_int = sym(handle, c"sqlite3_exec")?;
                let prepare = sym(handle, c"sqlite3_prepare_v2")?;
                let bind_i64 = sym(handle, c"sqlite3_bind_int64")?;
                let bind_blob = sym(handle, c"sqlite3_bind_blob")?;
                let step = sym(handle, c"sqlite3_step")?;
                let finalize = sym(handle, c"sqlite3_finalize")?;
                let close = sym(handle, c"sqlite3_close_v2")?;
                let cpath = CString::new(path.to_str()?).ok()?;
                let mut db: *mut c_void = std::ptr::null_mut();
                // SQLITE_OPEN_READWRITE | SQLITE_OPEN_CREATE = 0x06.
                assert_eq!(open_v2(cpath.as_ptr(), &mut db, 0x06, std::ptr::null()), SQLITE_OK);
                let init = c"PRAGMA journal_mode=WAL; CREATE TABLE steps (idx INTEGER PRIMARY KEY, step_type INTEGER NOT NULL, status INTEGER NOT NULL, step_payload BLOB);";
                assert_eq!(
                    exec(db, init.as_ptr(), std::ptr::null(), std::ptr::null_mut(), std::ptr::null_mut()),
                    SQLITE_OK
                );
                Some(TestDb { handle, db, exec, prepare, bind_i64, bind_blob, step, finalize, close })
            }
        }

        fn upsert(&self, idx: i64, step_type: i64, status: i64, payload: &[u8]) {
            let sql = c"INSERT OR REPLACE INTO steps (idx, step_type, status, step_payload) VALUES (?1, ?2, ?3, ?4)";
            unsafe {
                let mut stmt: *mut c_void = std::ptr::null_mut();
                assert_eq!((self.prepare)(self.db, sql.as_ptr(), -1, &mut stmt, std::ptr::null_mut()), SQLITE_OK);
                assert_eq!((self.bind_i64)(stmt, 1, idx), SQLITE_OK);
                assert_eq!((self.bind_i64)(stmt, 2, step_type), SQLITE_OK);
                assert_eq!((self.bind_i64)(stmt, 3, status), SQLITE_OK);
                // SQLITE_TRANSIENT = -1.
                assert_eq!((self.bind_blob)(stmt, 4, payload.as_ptr().cast(), payload.len() as c_int, -1), SQLITE_OK);
                let _ = (self.step)(stmt);
                let _ = (self.finalize)(stmt);
            }
        }
    }

    impl Drop for TestDb {
        fn drop(&mut self) {
            unsafe {
                let _ = (self.close)(self.db);
                let _ = self.handle;
                let _ = self.exec;
            }
        }
    }

    #[test]
    fn live_sqlite_wal_overlays_streaming_steps_with_zero_idle_queries() {
        let dir = std::env::temp_dir().join(format!("seimei-agy-db-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let sid = "live-wal-1";
        let tr = full_transcript_path(&dir, sid);
        let db = db_path(&dir, sid);
        std::fs::create_dir_all(tr.parent().unwrap()).unwrap();
        std::fs::create_dir_all(db.parent().unwrap()).unwrap();

        let Some(writer) = TestDb::open(&db) else {
            let _ = std::fs::remove_dir_all(&dir);
            return;
        };
        let initial = [
            json!({"step_index": 0, "type": "USER_INPUT", "status": "DONE",
                "created_at": "2026-11-29T21:00:00Z", "content": "check build"}),
            json!({"step_index": 1, "type": "PLANNER_RESPONSE", "status": "DONE", "model": "gemini-4-neon-high",
                "created_at": "2026-11-29T21:00:01Z", "content": "Starting now."}),
        ];
        std::fs::write(&tr, initial.iter().map(|v| v.to_string() + "\n").collect::<String>()).unwrap();
        writer.upsert(0, 14, 3, &[]);
        writer.upsert(1, 15, 3, &pb_planner(1_795_986_001, "", "Starting now.", &[]));

        let row = Live {
            pid: key(sid),
            session_id: sid.into(),
            cwd: "/tmp".into(),
            name: "agy".into(),
            status: "idle".into(),
            since: 0.0,
            active: 0.0,
            kind: "agy".into(),
            origin: String::new(),
            origin_pid: 0,
            view_pid: 0,
            rec: json!({"agy": {"transcript": tr, "db": db}}),
        };
        let db_reads = || *DB_READS.lock().unwrap().get(&db).unwrap_or(&0);
        let tr_reads = || *STEPS_READS.lock().unwrap().get(&tr).unwrap_or(&0);
        let br_reads = || *BRIEF_READS.lock().unwrap().get(&tr).unwrap_or(&0);

        // Idle session: first read populates caches; repeated polls do zero JSONL and zero SQLite queries.
        let b0 = read_brief(&tr, Some(&db)).unwrap();
        assert_eq!(b0.status, "idle");
        assert_eq!(b0.model.as_deref(), Some("gemini-4-neon-high"));
        let (tl0, _) = SOURCE.page(&row, None).unwrap();
        let fp0 = SOURCE.fingerprint(&row, 0).unwrap();
        let (d0, t0, br0) = (db_reads(), tr_reads(), br_reads());
        assert_eq!(d0, 1, "brief and page share one cached SQLite tail query");
        let _ = read_brief(&tr, Some(&db)).unwrap();
        let _ = SOURCE.page(&row, tl0["next"].as_u64()).unwrap();
        assert_eq!((db_reads(), tr_reads(), br_reads()), (d0, t0, br0), "idle polls perform zero disk or SQLite I/O");

        // An unflushed PLANNER_RESPONSE (status=8) lands in SQLite WAL while transcript_full.jsonl stays stale.
        writer.upsert(2, 15, 8, &pb_planner(1_795_986_010, "reading logs", "Found issue", &[]));
        let fp1 = SOURCE.fingerprint(&row, 1).unwrap();
        assert_ne!(fp1, fp0, "fingerprint changes when SQLite WAL grows");

        let b1 = read_brief(&tr, Some(&db)).unwrap();
        assert_eq!(b1.status, "busy");
        assert_eq!(b1.brief["line"], "Found issue");
        assert_eq!(b1.model.as_deref(), Some("gemini-4-neon-high"));
        assert_eq!(br_reads(), br0, "WAL update reuses cached transcript base without re-reading JSONL");

        let (tl1, _) = SOURCE.page(&row, tl0["next"].as_u64()).unwrap();
        assert_eq!(tr_reads(), t0, "WAL update does not re-read transcript_full.jsonl");
        assert_eq!(db_reads(), d0 + 1, "one SQLite query shared across brief and page");
        assert_eq!(tl1["next"], json!(2));
        let ev1 = tl1["events"].as_array().unwrap();
        assert_eq!(ev1.len(), 2);
        assert_eq!((ev1[0]["id"].as_str(), ev1[0]["text"].as_str()), (Some("t2"), Some("reading logs")));
        assert_eq!((ev1[1]["id"].as_str(), ev1[1]["text"].as_str()), (Some("a2"), Some("Found issue")));

        // Next streaming chunk adds more text and a tool call; cursor stays at 2 with stable ids.
        writer.upsert(
            2,
            15,
            8,
            &pb_planner(
                1_795_986_011,
                "reading logs",
                "Found issue, running fix",
                &[("run_command", r#"{"CommandLine":"cargo test"}"#)],
            ),
        );
        let (tl2, open2) = SOURCE.page(&row, tl1["next"].as_u64()).unwrap();
        assert_eq!(tl2["next"], json!(2));
        assert_eq!(open2["doing"]["tool"], "run_command");
        let ev2 = tl2["events"].as_array().unwrap();
        assert_eq!(ev2.len(), 3);
        assert_eq!((ev2[1]["id"].as_str(), ev2[1]["text"].as_str()), (Some("a2"), Some("Found issue, running fix")));
        assert_eq!((ev2[2]["id"].as_str(), ev2[2]["name"].as_str()), (Some("c2:0"), Some("run_command")));
        assert_eq!(SOURCE.peek(&row, 2).unwrap()["assistant"][1][1], "Found issue, running fix");

        // Step 2 completes (status=3) and step 3 (GENERIC) starts running (status=2): cursor advances to 3.
        writer.upsert(
            2,
            15,
            3,
            &pb_planner(
                1_795_986_012,
                "reading logs",
                "Found issue, running fix",
                &[("run_command", r#"{"CommandLine":"cargo test"}"#)],
            ),
        );
        writer.upsert(3, 132, 2, &pb_generic(1_795_986_012, "", ""));
        let (tl3, open3) = SOURCE.page(&row, tl2["next"].as_u64()).unwrap();
        assert_eq!(tl3["next"], json!(3));
        assert_eq!(open3["doing"]["tool"], "run_command");
        assert_eq!(read_brief(&tr, Some(&db)).unwrap().status, "busy");

        // Step 3 completes (status=3): tool_result emits paired with c2:0 and cursor advances to 4.
        writer.upsert(3, 132, 3, &pb_generic(1_795_986_015, "Command exited with code 0.", ""));
        let (tl4, open4) = SOURCE.page(&row, tl3["next"].as_u64()).unwrap();
        assert_eq!(tl4["next"], json!(4));
        assert!(open4["doing"].is_null());
        let ev4 = tl4["events"].as_array().unwrap();
        assert_eq!(ev4.len(), 1);
        assert_eq!(
            (ev4[0]["type"].as_str(), ev4[0]["tool_id"].as_str(), ev4[0]["error"].as_bool()),
            (Some("tool_result"), Some("c2:0"), Some(false))
        );

        drop(writer);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn sqlite_only_session_and_missing_db_fallback_both_work() {
        let dir = std::env::temp_dir().join(format!("seimei-agy-dbonly-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let sid = "db-only-1";
        let tr = full_transcript_path(&dir, sid);
        let db = db_path(&dir, sid);
        std::fs::create_dir_all(db.parent().unwrap()).unwrap();

        let Some(writer) = TestDb::open(&db) else {
            let _ = std::fs::remove_dir_all(&dir);
            return;
        };
        let mut ui = vec![];
        pb_field_bytes(&mut ui, 2, b"first prompt");
        let mut s_ui = vec![];
        pb_field_bytes(&mut s_ui, 5, &pb_meta(1_795_986_100));
        pb_field_bytes(&mut s_ui, 19, &ui);
        writer.upsert(0, 14, 3, &s_ui);
        writer.upsert(1, 15, 8, &pb_planner(1_795_986_101, "planning", "Hello", &[]));

        let row = Live {
            pid: key(sid),
            session_id: sid.into(),
            cwd: "/tmp".into(),
            name: "agy".into(),
            status: "busy".into(),
            since: 0.0,
            active: 0.0,
            kind: "agy".into(),
            origin: String::new(),
            origin_pid: 0,
            view_pid: 0,
            rec: json!({"agy": {"transcript": tr}}),
        };
        // No transcript file exists yet: brief and page read live steps straight from derived `<root>/conversations/<sid>.db`.
        let b = read_brief(&tr, Some(&db)).unwrap();
        assert_eq!(b.status, "busy");
        assert_eq!(b.brief["line"], "Hello");
        let (tl, _) = SOURCE.page(&row, None).unwrap();
        assert_eq!(tl["next"], json!(1));
        assert_eq!(tl["events"].as_array().unwrap().len(), 3);

        // Cancelled generation (status=6) transitions status back to idle.
        writer.upsert(1, 15, 6, &pb_planner(1_795_986_102, "planning", "Hello", &[]));
        assert_eq!(read_brief(&tr, Some(&db)).unwrap().status, "idle");

        // Removing the database falls back cleanly to transcript-only without errors.
        drop(writer);
        let _ = std::fs::remove_file(&db);
        let _ = std::fs::remove_file(wal_path(&db));
        std::fs::create_dir_all(tr.parent().unwrap()).unwrap();
        std::fs::write(
            &tr,
            json!({"step_index": 0, "type": "PLANNER_RESPONSE", "status": "DONE",
                "created_at": "2026-11-29T21:00:00Z", "content": "Fallback ok"})
            .to_string()
                + "\n",
        )
        .unwrap();
        let b_fb = read_brief(&tr, Some(&db)).unwrap();
        assert_eq!(b_fb.status, "idle");
        assert_eq!(b_fb.brief["line"], "Fallback ok");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn page_events_show_prompt_media_as_attachments() {
        let dir = std::env::temp_dir().join(format!("seimei-agy-media-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let pic = dir.join("uploaded_media_1.jpg");
        let doc = dir.join("my notes.pdf");
        std::fs::write(&pic, b"jpeg").unwrap();
        std::fs::write(&doc, b"pdf!!").unwrap();
        let doc_uri = format!("file://{}", doc.display()).replace(' ', "%20");
        let steps = [
            json!({"step_index": 0, "type": "USER_INPUT", "status": "DONE", "created_at": "2026-12-06T18:57:58Z",
                "content": "<USER_REQUEST>\nlook\n</USER_REQUEST>\n<ADDITIONAL_METADATA>\nThe user has uploaded 1 image(s)\n</ADDITIONAL_METADATA>",
                "media": [{"mime_type": "image/jpeg", "uri": pic}]}),
            // An image-only prompt has no words but still shows.
            json!({"step_index": 1, "type": "USER_INPUT", "status": "DONE",
                "content": "<USER_REQUEST>\n</USER_REQUEST>",
                "media": [{"mime_type": "application/pdf", "uri": doc_uri}, {"mime_type": "image/png", "uri": "/gone/x.png"},
                    {"mime_type": "image/png", "uri": "relative.png"}]}),
            json!({"step_index": 2, "type": "USER_INPUT", "status": "DONE", "content": "<USER_REQUEST>\n</USER_REQUEST>"}),
        ];
        let evs = page_events(&steps, None);
        assert_eq!(evs.len(), 2, "a prompt with neither words nor media stays hidden");
        assert_eq!((evs[0]["id"].as_str(), evs[0]["text"].as_str()), (Some("u0"), Some("look")));
        assert_eq!(
            evs[0]["attachments"],
            json!([{"path": pic, "name": "uploaded_media_1.jpg", "kind": "image", "mime": "image/jpeg", "size": 4}])
        );
        assert_eq!((evs[1]["id"].as_str(), evs[1]["text"].as_str()), (Some("u1"), Some("")));
        assert_eq!(
            evs[1]["attachments"],
            json!([
                {"path": doc, "name": "my notes.pdf", "kind": "pdf", "mime": "application/pdf", "size": 5},
                {"path": "/gone/x.png", "name": "x.png", "kind": "image", "mime": "image/png"},
            ])
        );
        assert!(page_events(&steps, Some(1))[0]["id"] == "u1", "the cursor skips earlier prompts");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn live_sqlite_prompt_keeps_media_paths_without_bytes() {
        let dir = std::env::temp_dir().join(format!("seimei-agy-dbmedia-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let sid = "db-media-1";
        let tr = full_transcript_path(&dir, sid);
        let db = db_path(&dir, sid);
        std::fs::create_dir_all(db.parent().unwrap()).unwrap();
        let Some(writer) = TestDb::open(&db) else {
            let _ = std::fs::remove_dir_all(&dir);
            return;
        };
        // Field 19.9 as agy writes it: mime (1), the raw bytes (2), a source (4) and the path (5).
        let mut media = vec![];
        pb_field_bytes(&mut media, 1, b"image/jpeg");
        pb_field_bytes(&mut media, 2, &[0xff, 0xd8, 0xff, 0xdb]);
        pb_field_bytes(&mut media, 4, b"clipboard");
        pb_field_bytes(&mut media, 5, b"/brain/s/.user_uploaded/uploaded_media_2.jpg");
        let mut ui = vec![];
        pb_field_bytes(&mut ui, 9, &media);
        let mut s_ui = vec![];
        pb_field_bytes(&mut s_ui, 5, &pb_meta(1_795_986_100));
        pb_field_bytes(&mut s_ui, 19, &ui);
        let step = decode_db_step(0, 14, 3, &s_ui).unwrap();
        assert_eq!(
            step["media"],
            json!([{"mime_type": "image/jpeg", "uri": "/brain/s/.user_uploaded/uploaded_media_2.jpg"}])
        );
        writer.upsert(0, 14, 3, &s_ui);

        let row = Live {
            pid: key(sid),
            session_id: sid.into(),
            cwd: "/tmp".into(),
            name: "agy".into(),
            status: "busy".into(),
            since: 0.0,
            active: 0.0,
            kind: "agy".into(),
            origin: String::new(),
            origin_pid: 0,
            view_pid: 0,
            rec: json!({"agy": {"transcript": tr}}),
        };
        let (tl, _) = SOURCE.page(&row, None).unwrap();
        let evs = tl["events"].as_array().unwrap();
        assert_eq!(evs.len(), 1);
        assert_eq!((evs[0]["type"].as_str(), evs[0]["text"].as_str()), (Some("user"), Some("")));
        assert_eq!(evs[0]["attachments"][0]["name"], "uploaded_media_2.jpg");
        assert_eq!(evs[0]["attachments"][0]["kind"], "image");
        drop(writer);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn context_used_and_checkpoint_count_track_compaction() {
        let dir = std::env::temp_dir().join(format!("seimei-agy-ctx-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let sid = "s-ctx";
        let path = transcript_path(&dir, sid);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let rows = [
            json!({"step_index": 0, "type": "PLANNER_RESPONSE", "input_tokens": 5000, "cache_read_tokens": 160000}),
            json!({"step_index": 1, "type": "CHECKPOINT"}),
        ];
        std::fs::write(&path, rows[..1].iter().map(|v| v.to_string() + "\n").collect::<String>()).unwrap();
        assert_eq!(context_used(Some(&dir), sid), 165_000);
        assert_eq!(checkpoint_count(Some(&dir), sid), 0);

        std::fs::write(&path, rows.iter().map(|v| v.to_string() + "\n").collect::<String>()).unwrap();
        assert_eq!(context_used(Some(&dir), sid), 0);
        assert_eq!(checkpoint_count(Some(&dir), sid), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn incremental_cursor_matches_full_parse_and_seeks_appends() {
        use std::io::Write;
        let dir = std::env::temp_dir().join(format!("seimei-agy-cursor-inc-{}", crate::util::uuid4()));
        let sid = "cursor-inc";
        let path = transcript_path(&dir, sid);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();

        let l1 = json!({"step_index": 1, "type": "PLANNER_RESPONSE", "model": "gemini-4-neon-high",
            "created_at": "2026-11-30T10:00:00Z", "input_tokens": 1000, "cache_read_tokens": 500, "output_tokens": 100})
            .to_string()
            + "\n";
        let l2 = json!({"step_index": 2, "type": "GENERIC", "content": "tool output"}).to_string() + "\n";
        let l3 = json!({"step_index": 3, "type": "PLANNER_RESPONSE", "model": "gemini-4-neon-high",
            "created_at": "2026-11-30T10:00:10Z", "input_tokens": 200, "cache_read_tokens": 1500, "output_tokens": 50})
            .to_string()
            + "\n";
        let l4 = json!({"step_index": 4, "type": "PLANNER_RESPONSE", "model": "gemini-4-hydrogen-medium",
            "created_at": "2026-11-30T10:00:20Z", "input_tokens": 300, "cache_read_tokens": 1700, "output_tokens": 75})
            .to_string()
            + "\n";

        std::fs::write(&path, format!("{l1}{l2}")).unwrap();
        let u1 = session_usage(Some(&dir), sid).unwrap();
        assert_eq!(u1["gemini-4-neon-high"]["inputTokens"], 1000);
        assert_eq!(context_used(Some(&dir), sid), 1500);
        assert_eq!(read_step_usage(Some(&dir), sid, None).len(), 1);
        let bytes_after_first = *CURSOR_BYTES_READ.lock().unwrap().get(&path).unwrap_or(&0);
        assert_eq!(bytes_after_first, (l1.len() + l2.len()) as u64);

        // Second call with no file growth reads zero additional bytes.
        assert_eq!(session_usage(Some(&dir), sid).unwrap(), u1);
        assert_eq!(*CURSOR_BYTES_READ.lock().unwrap().get(&path).unwrap_or(&0), bytes_after_first);

        // Append l3 plus a partial (no-newline) prefix of l4: only l3 is consumed.
        let split = l4.len() / 2;
        {
            let mut f = std::fs::OpenOptions::new().append(true).open(&path).unwrap();
            f.write_all(l3.as_bytes()).unwrap();
            f.write_all(&l4.as_bytes()[..split]).unwrap();
        }
        let u2 = session_usage(Some(&dir), sid).unwrap();
        assert_eq!(u2["gemini-4-neon-high"]["inputTokens"], 1200);
        assert_eq!(u2["gemini-4-neon-high"]["cacheReadInputTokens"], 2000);
        assert_eq!(u2["gemini-4-neon-high"]["outputTokens"], 150);
        assert!(u2.get("gemini-4-hydrogen-medium").is_none());
        assert_eq!(context_used(Some(&dir), sid), 1700);
        assert_eq!(read_step_usage(Some(&dir), sid, Some(1)).len(), 1);

        // Finish writing l4: incremental result matches a fresh full-file parse bit-for-bit.
        {
            let mut f = std::fs::OpenOptions::new().append(true).open(&path).unwrap();
            f.write_all(&l4.as_bytes()[split..]).unwrap();
        }
        let u_inc = session_usage(Some(&dir), sid).unwrap();
        let steps_inc = read_step_usage(Some(&dir), sid, None);
        let ctx_inc = context_used(Some(&dir), sid);
        let ckpt_inc = checkpoint_count(Some(&dir), sid);

        CURSOR_CACHE.lock().unwrap().remove(&path);
        let u_full = session_usage(Some(&dir), sid).unwrap();
        let steps_full = read_step_usage(Some(&dir), sid, None);
        let ctx_full = context_used(Some(&dir), sid);
        let ckpt_full = checkpoint_count(Some(&dir), sid);

        assert_eq!(u_inc, u_full);
        assert_eq!(steps_inc, steps_full);
        assert_eq!(ctx_inc, ctx_full);
        assert_eq!(ckpt_inc, ckpt_full);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn incremental_cursor_tracks_checkpoints_and_resets_context() {
        use std::io::Write;
        let dir = std::env::temp_dir().join(format!("seimei-agy-cursor-ckpt-{}", crate::util::uuid4()));
        let sid = "cursor-ckpt";
        let path = transcript_path(&dir, sid);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();

        let p1 = json!({"step_index": 1, "type": "PLANNER_RESPONSE", "model": "gemini-4-neon-high",
            "input_tokens": 5000, "cache_read_tokens": 95000, "output_tokens": 200})
            .to_string()
            + "\n";
        let ckpt = json!({"step_index": 2, "type": "CHECKPOINT"}).to_string() + "\n";
        let p2 = json!({"step_index": 3, "type": "PLANNER_RESPONSE", "model": "gemini-4-neon-high",
            "input_tokens": 12000, "cache_read_tokens": 0, "output_tokens": 100})
            .to_string()
            + "\n";

        std::fs::write(&path, &p1).unwrap();
        assert_eq!(checkpoint_count(Some(&dir), sid), 0);
        assert_eq!(context_used(Some(&dir), sid), 100_000);

        // Appending CHECKPOINT increments checkpoint_count and resets context_used to 0.
        std::fs::OpenOptions::new().append(true).open(&path).unwrap().write_all(ckpt.as_bytes()).unwrap();
        assert_eq!(checkpoint_count(Some(&dir), sid), 1);
        assert_eq!(context_used(Some(&dir), sid), 0);

        // Next PLANNER_RESPONSE updates context_used while preserving checkpoint_count.
        std::fs::OpenOptions::new().append(true).open(&path).unwrap().write_all(p2.as_bytes()).unwrap();
        assert_eq!(checkpoint_count(Some(&dir), sid), 1);
        assert_eq!(context_used(Some(&dir), sid), 12_000);

        // Fresh full-file parse yields identical values.
        CURSOR_CACHE.lock().unwrap().remove(&path);
        assert_eq!(checkpoint_count(Some(&dir), sid), 1);
        assert_eq!(context_used(Some(&dir), sid), 12_000);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn incremental_cursor_resets_on_truncation_and_replacement() {
        let dir = std::env::temp_dir().join(format!("seimei-agy-cursor-reset-{}", crate::util::uuid4()));
        let sid = "cursor-reset";
        let path = transcript_path(&dir, sid);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();

        let big = (1..=5)
            .map(|i| {
                json!({"step_index": i, "type": "PLANNER_RESPONSE", "model": "gemini-4-neon-high",
                    "input_tokens": 1000, "cache_read_tokens": 2000, "output_tokens": 100})
                .to_string()
            })
            .collect::<Vec<_>>()
            .join("\n")
            + "\n";
        std::fs::write(&path, &big).unwrap();
        assert_eq!(session_usage(Some(&dir), sid).unwrap()["gemini-4-neon-high"]["inputTokens"], 5000);

        // Truncate in place to a shorter file: cursor resets to 0 and rescans cleanly.
        let small = json!({"step_index": 1, "type": "PLANNER_RESPONSE", "model": "gemini-4-neon-high",
            "input_tokens": 700, "cache_read_tokens": 300, "output_tokens": 40})
            .to_string()
            + "\n";
        std::fs::write(&path, &small).unwrap();
        assert_eq!(session_usage(Some(&dir), sid).unwrap()["gemini-4-neon-high"]["inputTokens"], 700);
        assert_eq!(context_used(Some(&dir), sid), 1000);

        // Atomic replacement via rename (new inode, longer file): cursor resets to 0 and rescans cleanly.
        let tmp = path.with_extension("tmp");
        let replaced = json!({"step_index": 1, "type": "PLANNER_RESPONSE", "model": "gemini-4-neon-high",
            "input_tokens": 9000, "cache_read_tokens": 1000, "output_tokens": 500, "content": "padding to exceed prior len"})
            .to_string()
            + "\n";
        std::fs::write(&tmp, &replaced).unwrap();
        std::fs::rename(&tmp, &path).unwrap();
        assert_eq!(session_usage(Some(&dir), sid).unwrap()["gemini-4-neon-high"]["inputTokens"], 9000);
        assert_eq!(context_used(Some(&dir), sid), 10_000);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn incremental_cursor_cache_stays_bounded() {
        let dir = std::env::temp_dir().join(format!("seimei-agy-cursor-cap-{}", crate::util::uuid4()));
        let line = json!({"step_index": 1, "type": "PLANNER_RESPONSE", "model": "gemini-4-neon-high",
            "input_tokens": 100, "cache_read_tokens": 0, "output_tokens": 10})
            .to_string()
            + "\n";
        for i in 0..(CURSOR_CACHE_CAP + 16) {
            let sid = format!("cap-{i}");
            let path = transcript_path(&dir, &sid);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(&path, &line).unwrap();
            assert!(session_usage(Some(&dir), &sid).is_some());
        }
        assert!(CURSOR_CACHE.lock().unwrap().len() <= CURSOR_CACHE_CAP);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
