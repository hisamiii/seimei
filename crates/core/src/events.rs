//! Append-only event log: drives the live stream, scrollback and replay after reconnects.

use std::collections::VecDeque;
use std::fs::File;
use std::io::{BufRead, BufReader, Read, Seek, SeekFrom, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use serde_json::{Map, Value, json};
use tokio::sync::{Notify, mpsc};

use crate::util::now;

pub type Event = Arc<Value>;

/// Events the dispatcher's own turn produces: they go where the turn goes.
const TURN: [&str; 6] = ["assistant", "update", "tool", "tool_result", "image", "file"];
/// A stalled client loses its stream past this many queued events; it reconnects and replays from its last id.
const QUEUE: usize = 1024;
/// Recent events kept parsed in memory per log; older history is read from disk on demand.
pub const CACHE: usize = 64;
/// Byte cap for cached events per log so oversized tool outputs do not pin megabytes in RAM.
const CACHE_BYTES: usize = 256 * 1024;
/// Initial tail window when reading a cold log's last id from EOF.
const TAIL_CHUNK: u64 = 8192;
/// Chunk size for reverse disk reads (`before` and `for_each_line_rev`).
const REV_CHUNK: u64 = 64 * 1024;
/// Binary search stops once the byte window is at or below this size.
const SEEK_WINDOW: u64 = 16 * 1024;

/// The append-only event log (events.jsonl): everything the pages show, with rising ids.
/// They start at 1, or where a cleared log took over the old one's last id, so clients that resume from that id miss nothing.
/// Only the recent tail stays parsed in memory; older scrollback and replays read from the file.
pub struct EventLog {
    inner: Mutex<Inner>,
    subs: Mutex<Vec<mpsc::Sender<Event>>>,
    path: PathBuf,
    clients: Arc<AtomicUsize>,
    sub_wake: Notify,
}

/// An external UI client's event stream handle; decrements the live client count when dropped.
pub struct ClientSub {
    rx: mpsc::Receiver<Event>,
    clients: Arc<AtomicUsize>,
}

impl ClientSub {
    pub async fn recv(&mut self) -> Option<Event> {
        self.rx.recv().await
    }
}

impl Drop for ClientSub {
    fn drop(&mut self) {
        self.clients.fetch_sub(1, Ordering::AcqRel);
    }
}

struct Inner {
    events: VecDeque<(Event, usize)>,
    cache_cap: usize,
    cache_bytes: usize,
    last_id: i64,
    has_older: bool,
    file: Option<File>,
    file_len: u64,
    write_buf: Vec<u8>,
    /// The running dispatcher turn: {"lane": "c", "re": id of the user message it answers} or {"lane": "t", "turn":
    /// id, "why": what started it}; {} between turns. The dispatcher sets it.
    turn: Map<String, Value>,
}

fn open_append(path: &Path) -> std::io::Result<File> {
    std::fs::OpenOptions::new().create(true).append(true).mode(0o600).open(path)
}

fn id(ev: &Value) -> i64 {
    ev["id"].as_i64().unwrap_or(0)
}

#[derive(serde::Deserialize)]
struct IdOnly {
    id: Option<i64>,
}

fn parse_id(line: &[u8]) -> Option<i64> {
    serde_json::from_slice::<IdOnly>(line).ok()?.id
}

fn has_bytes(hay: &[u8], needle: &[u8]) -> bool {
    needle.is_empty() || memchr::memmem::find(hay, needle).is_some()
}

/// Binary searches an append-only JSONL file with rising ids for `target`.
/// Returns `(lo, hi)` line-aligned byte offsets where every line before `lo` has `id < target` and every line at or after `hi` has `id >= target`.
fn seek_to_id(file: &mut File, len: u64, target: i64) -> std::io::Result<(u64, u64)> {
    if len <= SEEK_WINDOW * 2 {
        return Ok((0, len));
    }
    let mut lo = 0u64;
    let mut hi = len;
    let mut buf = Vec::with_capacity(8192);
    while hi - lo > SEEK_WINDOW {
        let mid = lo + (hi - lo) / 2;
        file.seek(SeekFrom::Start(mid))?;
        let mut reader = BufReader::with_capacity(8192, &mut *file);
        let mut pos = mid;
        // Skip the partial line starting at `mid` unless at offset 0.
        if mid > 0 {
            buf.clear();
            let n = reader.read_until(b'\n', &mut buf)?;
            if n == 0 {
                break;
            }
            pos += n as u64;
        }
        let mut found = None;
        while pos < hi {
            buf.clear();
            let line_start = pos;
            let n = reader.read_until(b'\n', &mut buf)?;
            if n == 0 {
                break;
            }
            pos += n as u64;
            let trimmed = buf.trim_ascii();
            if trimmed.is_empty() {
                continue;
            }
            if let Some(eid) = parse_id(trimmed) {
                found = Some((line_start, pos, eid));
                break;
            }
        }
        let Some((line_start, line_end, eid)) = found else {
            break;
        };
        if eid < target {
            lo = line_end;
        } else {
            hi = line_start;
        }
    }
    Ok((lo, hi))
}

/// Walks lines backwards from byte offset `end` down to 0 in chunks, stopping when `visit` returns false.
fn visit_lines_rev(file: &mut File, mut end: u64, mut visit: impl FnMut(&[u8]) -> bool) -> std::io::Result<()> {
    let mut carry: Vec<u8> = Vec::new();
    let mut chunk: Vec<u8> = Vec::new();
    while end > 0 {
        let start = end.saturating_sub(REV_CHUNK);
        let take = (end - start) as usize;
        chunk.resize(take, 0);
        file.seek(SeekFrom::Start(start))?;
        file.read_exact(&mut chunk)?;
        end = start;

        let mut slice = &chunk[..];
        if !carry.is_empty() {
            if let Some(nl) = memchr::memrchr(b'\n', slice) {
                let mut combined = Vec::with_capacity((slice.len() - (nl + 1)) + carry.len());
                combined.extend_from_slice(&slice[nl + 1..]);
                combined.extend_from_slice(&carry);
                carry.clear();
                let trimmed = combined.trim_ascii();
                if !trimmed.is_empty() && !visit(trimmed) {
                    return Ok(());
                }
                slice = &slice[..nl];
            } else {
                let mut next = Vec::with_capacity(slice.len() + carry.len());
                next.extend_from_slice(slice);
                next.extend_from_slice(&carry);
                carry = next;
                continue;
            }
        }

        while let Some(nl) = memchr::memrchr(b'\n', slice) {
            let line = slice[nl + 1..].trim_ascii();
            if !line.is_empty() && !visit(line) {
                return Ok(());
            }
            slice = &slice[..nl];
        }
        if !slice.is_empty() {
            carry.extend_from_slice(slice);
        }
    }
    let trimmed = carry.trim_ascii();
    if !trimmed.is_empty() {
        visit(trimmed);
    }
    Ok(())
}

#[derive(serde::Deserialize)]
struct UserLine {
    #[serde(rename = "type")]
    kind: Option<String>,
    t: Option<f64>,
    text: Option<String>,
}

fn repair_file(path: &Path, bad: usize) -> std::io::Result<()> {
    let mut aside = path.as_os_str().to_owned();
    aside.push(".bad");
    eprintln!(
        "seimei: {}: {bad} broken line(s) left out; the file as it was is in {}",
        path.display(),
        Path::new(&aside).display()
    );
    std::fs::copy(path, &aside)?;
    let tmp = path.with_extension("jsonl.tmp");
    let src = File::open(path)?;
    let mut reader = BufReader::with_capacity(64 * 1024, src);
    let mut out = std::io::BufWriter::with_capacity(
        64 * 1024,
        std::fs::OpenOptions::new().write(true).create(true).truncate(true).mode(0o600).open(&tmp)?,
    );
    let mut buf = Vec::new();
    loop {
        buf.clear();
        let n = reader.read_until(b'\n', &mut buf)?;
        if n == 0 {
            break;
        }
        let line = buf.trim_ascii();
        if !line.is_empty() && serde_json::from_slice::<serde::de::IgnoredAny>(line).is_ok() {
            out.write_all(line)?;
            out.write_all(b"\n")?;
        }
    }
    out.flush()?;
    drop(out);
    std::fs::rename(&tmp, path)
}

impl EventLog {
    /// Loads the log from its tail window. Corrupted lines in the scanned tail (a write cut short by a full disk) are repaired: the original goes to <name>.bad and the log is rewritten without broken lines.
    pub fn open(path: &Path) -> std::io::Result<EventLog> {
        Self::open_with_cache(path, CACHE)
    }

    /// Loads the log without keeping parsed events or an open append FD in memory; seeks from EOF for `last_id`.
    pub fn open_cold(path: &Path) -> std::io::Result<EventLog> {
        let mut last_id = 0;
        let mut has_older = false;
        match File::open(path) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(e),
            Ok(mut file) => {
                let len = file.metadata()?.len();
                if len > 0 {
                    let mut window = TAIL_CHUNK.min(len);
                    let mut buf = Vec::new();
                    let (missing_nl, bad) = loop {
                        let start = len.saturating_sub(window);
                        file.seek(SeekFrom::Start(start))?;
                        buf.clear();
                        file.read_to_end(&mut buf)?;
                        let missing_nl = buf.last() != Some(&b'\n');
                        let mut bad = 0usize;
                        // When start > 0, bytes before the first newline may be a cut line; scan only complete lines.
                        let trusted = if start == 0 {
                            &buf[..]
                        } else {
                            match buf.iter().position(|&b| b == b'\n') {
                                Some(pos) => &buf[pos + 1..],
                                None => &[],
                            }
                        };
                        let mut found = None;
                        for line in trusted.rsplit(|&b| b == b'\n') {
                            let trimmed = line.trim_ascii();
                            if trimmed.is_empty() {
                                continue;
                            }
                            match serde_json::from_slice::<Value>(trimmed) {
                                Ok(ev) => {
                                    found = Some(id(&ev));
                                    break;
                                }
                                Err(_) => bad += 1,
                            }
                        }
                        if let Some(last) = found {
                            last_id = last;
                            has_older = true;
                            break (missing_nl, bad);
                        }
                        if start == 0 {
                            break (missing_nl, bad);
                        }
                        window = window.saturating_mul(2).min(len);
                    };
                    drop(file);
                    if bad > 0 || missing_nl {
                        repair_file(path, bad)?;
                    }
                }
            }
        }
        let inner = Mutex::new(Inner {
            events: VecDeque::new(),
            cache_cap: 0,
            cache_bytes: 0,
            last_id,
            has_older,
            file: None,
            file_len: 0,
            write_buf: Vec::new(),
            turn: Map::new(),
        });
        Ok(EventLog {
            inner,
            subs: Mutex::new(vec![]),
            path: path.into(),
            clients: Arc::new(AtomicUsize::new(0)),
            sub_wake: Notify::new(),
        })
    }

    fn open_with_cache(path: &Path, cache_cap: usize) -> std::io::Result<EventLog> {
        let mut events: VecDeque<(Event, usize)> = VecDeque::new();
        let mut cache_bytes = 0usize;
        let mut last_id = 0;
        let mut has_older = false;
        match File::open(path) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(e),
            Ok(mut file) => {
                let len = file.metadata()?.len();
                if len > 0 {
                    let want = cache_cap.saturating_add(1);
                    let mut window = REV_CHUNK.min(len);
                    let mut buf = Vec::new();
                    let (collected, more, missing_nl, bad) = loop {
                        let start = len.saturating_sub(window);
                        file.seek(SeekFrom::Start(start))?;
                        buf.clear();
                        file.read_to_end(&mut buf)?;
                        let missing_nl = buf.last() != Some(&b'\n');
                        let trusted = if start == 0 {
                            &buf[..]
                        } else {
                            match memchr::memchr(b'\n', &buf) {
                                Some(pos) => &buf[pos + 1..],
                                None => &[],
                            }
                        };
                        let mut rev: Vec<(Event, usize)> = Vec::with_capacity(want.min(1024));
                        let mut rev_bytes = 0usize;
                        let mut bad = 0usize;
                        let mut extra = false;
                        for line in trusted.rsplit(|&b| b == b'\n') {
                            let trimmed = line.trim_ascii();
                            if trimmed.is_empty() {
                                continue;
                            }
                            match serde_json::from_slice::<Value>(trimmed) {
                                Ok(ev) => {
                                    let sz = trimmed.len();
                                    if rev.len() < cache_cap && (rev.is_empty() || rev_bytes + sz <= CACHE_BYTES) {
                                        rev.push((Arc::new(ev), sz));
                                        rev_bytes += sz;
                                    } else {
                                        if rev.is_empty() {
                                            // cache_cap == 0: track newest id without keeping it in cache.
                                            rev.push((Arc::new(ev), sz));
                                        }
                                        extra = true;
                                        if start > 0 {
                                            break;
                                        }
                                    }
                                }
                                Err(_) => bad += 1,
                            }
                        }
                        if extra || start == 0 {
                            break (rev, extra || start > 0, missing_nl, bad);
                        }
                        window = window.saturating_mul(2).min(len);
                    };
                    drop(file);
                    if let Some((newest, _)) = collected.first() {
                        last_id = id(newest);
                    }
                    if cache_cap == 0 {
                        has_older = !collected.is_empty() || more;
                    } else {
                        has_older = more;
                        for (ev, sz) in collected.into_iter().rev() {
                            cache_bytes += sz;
                            events.push_back((ev, sz));
                        }
                    }
                    if bad > 0 || missing_nl {
                        repair_file(path, bad)?;
                    }
                }
            }
        }
        let file = open_append(path)?;
        let file_len = file.metadata().map(|m| m.len()).unwrap_or(0);
        let inner = Mutex::new(Inner {
            events,
            cache_cap,
            cache_bytes,
            last_id,
            has_older,
            file: Some(file),
            file_len,
            write_buf: Vec::with_capacity(1024),
            turn: Map::new(),
        });
        Ok(EventLog {
            inner,
            subs: Mutex::new(vec![]),
            path: path.into(),
            clients: Arc::new(AtomicUsize::new(0)),
            sub_wake: Notify::new(),
        })
    }

    /// Adjust the in-memory cache cap, evicting older entries when lowered.
    pub fn set_cache(&self, cap: usize) {
        let mut g = self.inner.lock().unwrap();
        g.cache_cap = cap;
        while g.events.len() > cap {
            if let Some((_, sz)) = g.events.pop_front() {
                g.cache_bytes = g.cache_bytes.saturating_sub(sz);
            }
            g.has_older = true;
        }
        g.events.shrink_to_fit();
        if cap == 0 {
            g.cache_bytes = 0;
            g.file = None;
            g.write_buf = Vec::new();
        }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn last_id(&self) -> i64 {
        self.inner.lock().unwrap().last_id
    }

    fn fanout(&self, ev: &Event) {
        // A full queue drops that client's stream: it ends after what is queued and replays from its last id.
        let mut subs = self.subs.lock().unwrap();
        subs.retain(|q| q.try_send(ev.clone()).is_ok());
    }

    /// Persist an event and send it to every client.
    pub fn add(&self, ev: Value) -> Event {
        let mut g = self.inner.lock().unwrap();
        let Value::Object(mut ev) = ev else { panic!("an event is an object") };
        g.apply_lane(&mut ev);
        let next = g.last_id + 1;
        ev.insert("id".into(), json!(next));
        ev.insert("t".into(), json!(now()));
        let ev = Arc::new(Value::Object(ev));
        if g.file.is_none() {
            match open_append(&self.path) {
                Ok(f) => {
                    g.file_len = f.metadata().map(|m| m.len()).unwrap_or(0);
                    g.file = Some(f);
                }
                Err(e) => eprintln!("seimei: {}: {e}", self.path.display()),
            }
        }
        let Inner { file, file_len, write_buf, .. } = &mut *g;
        let mut ev_bytes = 0usize;
        if let Some(file) = file.as_mut() {
            write_buf.clear();
            let _ = serde_json::to_writer(&mut *write_buf, &*ev);
            ev_bytes = write_buf.len();
            write_buf.push(b'\n');
            let prev = *file_len;
            if let Err(e) = file.write_all(write_buf) {
                eprintln!("seimei: {}: {e}", self.path.display());
                // No half line: the next event must start on a line of its own.
                let _ = file.set_len(prev);
            } else {
                *file_len = prev + write_buf.len() as u64;
            }
            if write_buf.capacity() > 64 * 1024 {
                write_buf.shrink_to(4096);
            }
        }
        g.last_id = next;
        if g.cache_cap == 0 {
            g.has_older = true;
        } else {
            while g.events.len() >= g.cache_cap
                || (!g.events.is_empty() && g.cache_bytes + ev_bytes > CACHE_BYTES)
            {
                if let Some((_, sz)) = g.events.pop_front() {
                    g.cache_bytes = g.cache_bytes.saturating_sub(sz);
                }
                g.has_older = true;
            }
            g.cache_bytes += ev_bytes;
            g.events.push_back((ev.clone(), ev_bytes));
        }
        // Hold inner across fanout (strict inner -> subs lock order) so concurrent adds deliver rising ids.
        self.fanout(&ev);
        ev
    }

    /// Send a transient event (text deltas, state) that is never stored or replayed.
    pub fn flash(&self, ev: Value) {
        self.fanout(&Arc::new(ev));
    }

    /// Live events from now on, stored and flashed, for internal listeners. A subscriber that falls QUEUE events behind is dropped.
    pub fn subscribe(&self) -> mpsc::Receiver<Event> {
        let (tx, rx) = mpsc::channel(QUEUE);
        self.subs.lock().unwrap().push(tx);
        rx
    }

    /// Live events for an external UI stream; tracked separately so internal listeners do not defeat idle gating.
    pub fn subscribe_client(&self) -> ClientSub {
        let rx = self.subscribe();
        self.clients.fetch_add(1, Ordering::AcqRel);
        self.sub_wake.notify_waiters();
        ClientSub { rx, clients: self.clients.clone() }
    }

    /// True while at least one external UI client stream is attached.
    pub fn has_subscribers(&self) -> bool {
        self.clients.load(Ordering::Acquire) > 0
    }

    /// Waits until an external UI client stream attaches.
    pub async fn wait_subscriber(&self) {
        loop {
            let notified = self.sub_wake.notified();
            if self.has_subscribers() {
                return;
            }
            notified.await;
        }
    }

    /// End every open stream, so clients notice a shutdown at once.
    pub fn close(&self) {
        self.subs.lock().unwrap().clear();
    }

    /// The running dispatcher turn, stamped on the events it produces (see Inner::turn).
    pub fn turn(&self) -> Map<String, Value> {
        self.inner.lock().unwrap().turn.clone()
    }

    pub fn set_turn(&self, turn: Map<String, Value>) {
        self.inner.lock().unwrap().turn = turn;
    }

    /// An event turn has something for the user: the rest of it shows in the chat, saying what started it.
    pub fn to_chat(&self) {
        self.inner.lock().unwrap().turn_to_chat();
    }

    /// Tool calls a restart cut off never get a result; give them one, so they stop looking busy.
    pub fn close_open_tools(&self, why: &str) -> usize {
        #[derive(serde::Deserialize)]
        struct ToolLine {
            #[serde(rename = "type")]
            kind: Option<String>,
            tool_id: Option<Value>,
        }
        let mut done = std::collections::HashSet::new();
        let mut open = vec![];
        let mut seen = 0usize;
        self.for_each_line_rev(|line| {
            seen += 1;
            if seen > 2000 {
                return false;
            }
            if !has_bytes(line, b"\"tool") {
                return true;
            }
            let Ok(tl) = serde_json::from_slice::<ToolLine>(line) else { return true };
            let tid = tl.tool_id.unwrap_or(Value::Null);
            match tl.kind.as_deref() {
                Some("tool_result") => {
                    done.insert(tid.to_string());
                }
                Some("tool") if !done.contains(&tid.to_string()) => open.push(tid),
                _ => {}
            }
            true
        });
        for tid in open.iter().rev() {
            self.add(json!({"type": "tool_result", "tool_id": tid, "error": true, "text": why}));
        }
        open.len()
    }

    /// The event with this id.
    pub fn get(&self, want: i64) -> Option<Event> {
        let g = self.inner.lock().unwrap();
        if want <= 0 || want > g.last_id {
            return None;
        }
        if !g.has_older || g.events.front().is_some_and(|(e, _)| id(e) <= want) {
            let i = g.events.partition_point(|(e, _)| id(e) < want);
            return g.events.get(i).filter(|(e, _)| id(e) == want).map(|(e, _)| e.clone());
        }
        drop(g);
        let mut file = File::open(&self.path).ok()?;
        let len = file.metadata().ok()?.len();
        let (lo, _hi) = seek_to_id(&mut file, len, want).ok()?;
        file.seek(SeekFrom::Start(lo)).ok()?;
        let mut reader = BufReader::new(file);
        let mut buf = Vec::new();
        loop {
            buf.clear();
            let n = reader.read_until(b'\n', &mut buf).ok()?;
            if n == 0 {
                return None;
            }
            let trimmed = buf.trim_ascii();
            if trimmed.is_empty() {
                continue;
            }
            let Some(eid) = parse_id(trimmed) else { continue };
            if eid == want {
                return serde_json::from_slice::<Value>(trimmed).ok().map(Arc::new);
            }
            if eid > want {
                return None;
            }
        }
    }

    /// Ids rise but may have gaps (a line lost to a full disk), so this searches rather than counts.
    pub fn after(&self, last: i64) -> Vec<Event> {
        let g = self.inner.lock().unwrap();
        if last >= g.last_id {
            return vec![];
        }
        if !g.has_older || g.events.front().is_some_and(|(e, _)| id(e) <= last) {
            let start = g.events.partition_point(|(e, _)| id(e) <= last);
            return g.events.range(start..).map(|(e, _)| e.clone()).collect();
        }
        drop(g);
        let mut out = vec![];
        let Ok(mut file) = File::open(&self.path) else { return out };
        let Ok(len) = file.metadata().map(|m| m.len()) else { return out };
        let lo = if last <= 0 {
            0
        } else {
            seek_to_id(&mut file, len, last.saturating_add(1)).map_or(0, |(lo, _)| lo)
        };
        if file.seek(SeekFrom::Start(lo)).is_err() {
            return out;
        }
        let mut reader = BufReader::new(file);
        let mut buf = Vec::new();
        loop {
            buf.clear();
            let Ok(n) = reader.read_until(b'\n', &mut buf) else { break };
            if n == 0 {
                break;
            }
            let trimmed = buf.trim_ascii();
            if trimmed.is_empty() {
                continue;
            }
            if last > 0 && parse_id(trimmed).is_some_and(|eid| eid <= last) {
                continue;
            }
            if let Ok(ev) = serde_json::from_slice::<Value>(trimmed)
                && id(&ev) > last
            {
                out.push(Arc::new(ev));
            }
        }
        out
    }

    /// Streams events with id > `after` (and <= `upto` when given); `needle` prefilters raw disk lines before JSON parsing.
    pub fn for_each_matching(&self, after: i64, upto: Option<i64>, needle: Option<&[u8]>, mut visit: impl FnMut(Value)) {
        let g = self.inner.lock().unwrap();
        if after >= g.last_id {
            return;
        }
        if !g.has_older || g.events.front().is_some_and(|(e, _)| id(e) <= after) {
            let start = g.events.partition_point(|(e, _)| id(e) <= after);
            let cached: Vec<Event> = g
                .events
                .range(start..)
                .take_while(|(e, _)| upto.is_none_or(|u| id(e) <= u))
                .map(|(e, _)| e.clone())
                .collect();
            drop(g);
            for ev in cached {
                visit((*ev).clone());
            }
            return;
        }
        drop(g);
        let Ok(mut file) = File::open(&self.path) else { return };
        if after > 0
            && let Ok(len) = file.metadata().map(|m| m.len())
            && let Ok((lo, _)) = seek_to_id(&mut file, len, after.saturating_add(1))
        {
            let _ = file.seek(SeekFrom::Start(lo));
        }
        let mut reader = BufReader::new(file);
        let mut buf = Vec::new();
        loop {
            buf.clear();
            let Ok(n) = reader.read_until(b'\n', &mut buf) else { break };
            if n == 0 {
                break;
            }
            let trimmed = buf.trim_ascii();
            if trimmed.is_empty() || needle.is_some_and(|n| !has_bytes(trimmed, n)) {
                continue;
            }
            let Ok(ev) = serde_json::from_slice::<Value>(trimmed) else { continue };
            let eid = id(&ev);
            if eid <= after {
                continue;
            }
            if upto.is_some_and(|u| eid > u) {
                break;
            }
            visit(ev);
        }
    }

    /// Streams raw JSONL lines from disk from oldest to newest without parsing them into `Value`.
    pub fn for_each_line(&self, mut visit: impl FnMut(&[u8])) {
        let Ok(file) = File::open(&self.path) else { return };
        let mut reader = BufReader::with_capacity(64 * 1024, file);
        let mut buf = Vec::new();
        loop {
            buf.clear();
            let Ok(n) = reader.read_until(b'\n', &mut buf) else { break };
            if n == 0 {
                break;
            }
            let trimmed = buf.trim_ascii();
            if !trimmed.is_empty() {
                visit(trimmed);
            }
        }
    }

    /// Streams raw JSONL lines from disk from newest to oldest, stopping when `visit` returns false.
    pub fn for_each_line_rev(&self, visit: impl FnMut(&[u8]) -> bool) {
        let Ok(mut file) = File::open(&self.path) else { return };
        let Ok(len) = file.metadata().map(|m| m.len()) else { return };
        if len == 0 {
            return;
        }
        let _ = visit_lines_rev(&mut file, len, visit);
    }

    /// Streams only `type == "user"` events (`t` and `text`) without materializing the rest of a worker log.
    pub fn scan_user_events(&self) -> Vec<Value> {
        let g = self.inner.lock().unwrap();
        if !g.has_older {
            return g
                .events
                .iter()
                .filter(|(e, _)| e["type"] == "user")
                .map(|(e, _)| json!({"type": "user", "t": e["t"], "text": e["text"]}))
                .collect();
        }
        drop(g);
        let Ok(file) = File::open(&self.path) else { return vec![] };
        let mut reader = BufReader::new(file);
        let mut buf = Vec::new();
        let mut out = Vec::new();
        loop {
            buf.clear();
            let Ok(n) = reader.read_until(b'\n', &mut buf) else { break };
            if n == 0 {
                break;
            }
            let trimmed = buf.trim_ascii();
            if trimmed.is_empty()
                || (!has_bytes(trimmed, b"\"type\":\"user\"") && !has_bytes(trimmed, b"\"type\": \"user\""))
            {
                continue;
            }
            let Ok(u) = serde_json::from_slice::<UserLine>(trimmed) else { continue };
            if u.kind.as_deref() == Some("user") {
                out.push(json!({"type": "user", "t": u.t.unwrap_or(0.0), "text": u.text.unwrap_or_default()}));
            }
        }
        out
    }

    /// Up to `limit` stored events before id `first` (the newest when None), oldest first: the page's scrollback.
    pub fn before(&self, first: Option<i64>, limit: usize) -> Vec<Event> {
        if limit == 0 {
            return vec![];
        }
        let g = self.inner.lock().unwrap();
        let end = match first {
            None => g.events.len(),
            Some(f) => g.events.partition_point(|(e, _)| id(e) < f),
        };
        if !g.has_older || end >= limit {
            return g.events.range(end.saturating_sub(limit)..end).map(|(e, _)| e.clone()).collect();
        }
        drop(g);
        let Ok(mut file) = File::open(&self.path) else { return vec![] };
        let Ok(len) = file.metadata().map(|m| m.len()) else { return vec![] };
        if len == 0 {
            return vec![];
        }
        // Full-log reads (`usize::MAX`) scan forward once instead of reversing the whole file.
        if limit >= 100_000 {
            let mut out = Vec::new();
            let mut reader = BufReader::with_capacity(64 * 1024, file);
            let mut buf = Vec::new();
            loop {
                buf.clear();
                let Ok(n) = reader.read_until(b'\n', &mut buf) else { break };
                if n == 0 {
                    break;
                }
                let trimmed = buf.trim_ascii();
                if trimmed.is_empty() {
                    continue;
                }
                let Ok(ev) = serde_json::from_slice::<Value>(trimmed) else { continue };
                if let Some(f) = first
                    && id(&ev) >= f
                {
                    break;
                }
                out.push(Arc::new(ev));
            }
            if out.len() > limit {
                out.drain(..out.len() - limit);
            }
            return out;
        }
        let stop_at = match first {
            None => len,
            Some(f) => seek_to_id(&mut file, len, f).map_or(len, |(_, hi)| hi),
        };
        let mut rev = Vec::with_capacity(limit.min(4096));
        let _ = visit_lines_rev(&mut file, stop_at, |line| {
            if let Some(f) = first
                && parse_id(line).is_some_and(|eid| eid >= f)
            {
                return true;
            }
            if let Ok(ev) = serde_json::from_slice::<Value>(line) {
                if let Some(f) = first
                    && id(&ev) >= f
                {
                    return true;
                }
                rev.push(Arc::new(ev));
                if rev.len() >= limit {
                    return false;
                }
            }
            true
        });
        rev.reverse();
        rev
    }
}

impl Inner {
    fn turn_to_chat(&mut self) {
        if self.turn.get("lane").and_then(Value::as_str) == Some("t") {
            let why = self.turn.get("why").cloned().unwrap_or(json!(""));
            let from = self.turn.get("turn").cloned().unwrap_or(Value::Null);
            self.turn = Map::from_iter([("lane".into(), json!("c")), ("from".into(), from), ("why".into(), why)]);
        }
    }

    /// Where an event shows: lane "t" is the trajectory (what happened on its own: shikigami reports, restarts, notes, and dispatcher turns an event started); the rest is the chat.
    /// Old events have no lane: chat.
    fn apply_lane(&mut self, ev: &mut Map<String, Value>) {
        if ev.contains_key("lane") {
            return;
        }
        let kind = ev.get("type").and_then(Value::as_str).unwrap_or("");
        let is_img_or_file = kind == "image" || kind == "file";
        if is_img_or_file {
            self.turn_to_chat();
        }
        let kind = ev.get("type").and_then(Value::as_str).unwrap_or("");
        let what = ev.get("event").and_then(Value::as_str);
        if TURN.contains(&kind) || (kind == "worker" && what == Some("summoned")) {
            // The answered message only matters on the reply text.
            let keep_re = kind == "assistant" && !ev.contains_key("re");
            for (k, v) in &self.turn {
                if k != "re" || keep_re {
                    ev.insert(k.clone(), v.clone());
                }
            }
            return;
        }
        let trajectory = (kind == "worker" && !matches!(what, Some("asking" | "replied" | "settled")))
            || kind == "system"
            || (kind == "rate_limit" && ev.get("status").and_then(Value::as_str) != Some("rejected"));
        if trajectory {
            ev.insert("lane".into(), json!("t"));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn log(name: &str) -> (EventLog, std::path::PathBuf) {
        let p = std::env::temp_dir().join(format!("seimei-events-{}-{name}.jsonl", std::process::id()));
        let _ = std::fs::remove_file(&p);
        (EventLog::open(&p).unwrap(), p)
    }

    #[test]
    fn broken_lines_are_left_out_and_replay_spans_the_gap() {
        let (l, p) = log("broken");
        for n in 0..4 {
            l.add(json!({"type": "user", "text": format!("m{n}")}));
        }
        drop(l);
        // Event 2 lost its end to a full disk, and the last write stopped mid-character.
        let text = std::fs::read_to_string(&p).unwrap();
        let lines: Vec<&str> = text.lines().collect();
        let mut cut = format!("{}\n{}{}\n{}\n", lines[0], &lines[1][..10], lines[2], lines[3]).into_bytes();
        cut.extend_from_slice(&"{\"type\": \"user\", \"text\": \"\u{e9}".as_bytes()[..27]);
        std::fs::write(&p, &cut).unwrap();
        let l = EventLog::open(&p).unwrap();
        let ids: Vec<i64> = l.after(0).iter().map(|e| id(e)).collect();
        assert_eq!(ids, [1, 4]);
        assert_eq!(l.after(1).len(), 1);
        assert_eq!(l.after(2).len(), 1);
        assert!(l.get(2).is_none());
        assert_eq!(l.get(4).unwrap()["text"], "m3");
        assert_eq!(l.before(Some(4), 10).len(), 1);
        assert_eq!(l.add(json!({"type": "user", "text": "next"}))["id"], 5);
        drop(l);
        let mut aside = p.as_os_str().to_owned();
        aside.push(".bad");
        assert_eq!(std::fs::read(&aside).unwrap(), cut);
        assert_eq!(EventLog::open(&p).unwrap().after(0).len(), 3);
        let _ = std::fs::remove_file(&aside);
        let _ = std::fs::remove_file(&p);
    }

    #[test]
    fn ids_lanes_and_replay() {
        let (l, p) = log("lanes");
        l.add(json!({"type": "user", "text": "hi"}));
        l.set_turn(Map::from_iter([("lane".into(), json!("c")), ("re".into(), json!(1))]));
        let a = l.add(json!({"type": "assistant", "text": "yo"}));
        assert_eq!((a["id"].as_i64(), &a["lane"], &a["re"]), (Some(2), &json!("c"), &json!(1)));
        let t = l.add(json!({"type": "tool", "tool_id": "x"}));
        assert!(t.get("re").is_none());
        assert_eq!(l.add(json!({"type": "worker", "event": "done"}))["lane"], "t");
        assert!(l.add(json!({"type": "worker", "event": "asking"})).get("lane").is_none());
        assert_eq!(l.add(json!({"type": "rate_limit", "status": "allowed"}))["lane"], "t");
        l.set_turn(Map::from_iter([
            ("lane".into(), json!("t")),
            ("turn".into(), json!(9)),
            ("why".into(), json!("w")),
        ]));
        assert_eq!(l.add(json!({"type": "image", "file": "a.png"}))["from"], 9);
        assert_eq!(l.after(5).len(), 2);
        assert_eq!(l.before(Some(3), 10).len(), 2);
        assert_eq!(l.close_open_tools("cut"), 1);
        drop(l);
        let again = EventLog::open(&p).unwrap();
        assert_eq!(again.last_id(), 8);
        assert_eq!(again.after(7)[0]["tool_id"], "x");
        std::fs::remove_file(&p).unwrap();
    }

    /// A cleared log goes on from the old one's last id: replay, lookup and scrollback count from there.
    #[test]
    fn a_log_that_starts_later() {
        let (_, p) = log("later");
        std::fs::write(&p, "{\"id\":14282,\"type\":\"system\",\"text\":\"cleared\",\"lane\":\"t\"}\n").unwrap();
        let l = EventLog::open(&p).unwrap();
        assert_eq!(l.add(json!({"type": "user", "text": "hi"}))["id"], 14283);
        l.add(json!({"type": "assistant", "text": "yo"}));
        assert_eq!(l.after(14282).len(), 2);
        assert_eq!(l.after(14283)[0]["text"], "yo");
        assert_eq!(l.after(0).len(), 3);
        assert!(l.after(14284).is_empty());
        assert_eq!(l.get(14283).unwrap()["text"], "hi");
        assert!(l.get(14281).is_none() && l.get(1).is_none());
        assert_eq!(l.before(Some(14284), 10).len(), 2);
        assert_eq!(l.before(None, 10).len(), 3);
        std::fs::remove_file(&p).unwrap();
    }

    /// A time reads back exactly as it was written: a search's `before=<t>` cursor is compared with it.
    /// serde_json without float_roundtrip reads this one 1 ULP high.
    #[test]
    fn times_read_back_exactly() {
        let (_, p) = log("times");
        let t = "1795962462.4995747";
        std::fs::write(&p, format!("{{\"id\":1,\"type\":\"user\",\"text\":\"hi\",\"t\":{t}}}\n")).unwrap();
        let l = EventLog::open(&p).unwrap();
        assert_eq!(l.get(1).unwrap()["t"].as_f64(), t.parse().ok());
        std::fs::remove_file(&p).unwrap();
    }

    #[tokio::test]
    async fn subscribers_get_events_and_flashes() {
        let (l, p) = log("subs");
        let mut rx = l.subscribe();
        l.add(json!({"type": "user", "text": "a"}));
        l.flash(json!({"type": "state"}));
        assert_eq!(rx.recv().await.unwrap()["id"], 1);
        assert_eq!(rx.recv().await.unwrap()["type"], "state");
        l.close();
        assert!(rx.recv().await.is_none());
        std::fs::remove_file(&p).unwrap();
    }

    #[test]
    fn cache_eviction_falls_back_to_disk() {
        let (l, p) = log("evict");
        let n = (CACHE as i64) + 30;
        for i in 1..=n {
            l.add(json!({"type": "user", "text": format!("m{i}")}));
        }
        assert_eq!(l.inner.lock().unwrap().events.len(), CACHE);
        assert_eq!(l.last_id(), n);
        assert_eq!(l.get(1).unwrap()["text"], "m1");
        assert_eq!(l.get(n).unwrap()["text"], format!("m{n}"));
        assert_eq!(l.after(0).len(), n as usize);
        assert_eq!(l.after(n - 5).len(), 5);
        assert_eq!(l.before(Some(10), 5).iter().map(|e| e["id"].as_i64().unwrap()).collect::<Vec<_>>(), vec![5, 6, 7, 8, 9]);
        assert_eq!(l.before(None, 80).len(), 80);
        let reopened = EventLog::open(&p).unwrap();
        assert_eq!(reopened.inner.lock().unwrap().events.len(), CACHE);
        assert_eq!(reopened.last_id(), n);
        assert_eq!(reopened.get(1).unwrap()["text"], "m1");
        std::fs::remove_file(&p).unwrap();
    }

    #[test]
    fn cold_log_serves_from_disk_without_caching() {
        let (l, p) = log("cold");
        for i in 1..=5 {
            l.add(json!({"type": "user", "text": format!("m{i}")}));
        }
        l.set_cache(0);
        assert_eq!(l.inner.lock().unwrap().events.len(), 0);
        assert_eq!(l.last_id(), 5);
        assert_eq!(l.get(3).unwrap()["text"], "m3");
        assert_eq!(l.after(2).len(), 3);
        assert_eq!(l.before(Some(4), 2).iter().map(|e| id(e)).collect::<Vec<_>>(), vec![2, 3]);
        assert_eq!(l.add(json!({"type": "user", "text": "m6"}))["id"], 6);
        assert_eq!(l.inner.lock().unwrap().events.len(), 0);
        drop(l);
        let cold = EventLog::open_cold(&p).unwrap();
        assert_eq!(cold.inner.lock().unwrap().events.len(), 0);
        assert_eq!(cold.last_id(), 6);
        assert_eq!(cold.get(1).unwrap()["text"], "m1");
        assert_eq!(cold.get(6).unwrap()["text"], "m6");
        assert_eq!(cold.after(4).len(), 2);
        assert_eq!(cold.before(None, 3).iter().map(|e| id(e)).collect::<Vec<_>>(), vec![4, 5, 6]);
        std::fs::remove_file(&p).unwrap();
    }

    #[test]
    fn streaming_scans_filter_without_loading_other_events() {
        let (l, p) = log("stream");
        l.add(json!({"type": "user", "text": "first"}));
        l.add(json!({"type": "tool_result", "text": "contains \"type\":\"user\" in output"}));
        l.add(json!({"type": "worker", "worker": "w1", "event": "done", "text": "big report"}));
        l.add(json!({"type": "user", "text": "second"}));
        let hot: Vec<String> = l.scan_user_events().iter().map(|e| e["text"].as_str().unwrap().into()).collect();
        assert_eq!(hot, vec!["first", "second"]);
        drop(l);

        let cold = EventLog::open_cold(&p).unwrap();
        let cold_users: Vec<String> =
            cold.scan_user_events().iter().map(|e| e["text"].as_str().unwrap().into()).collect();
        assert_eq!(cold_users, vec!["first", "second"]);

        let mut workers = vec![];
        cold.for_each_matching(0, Some(3), Some(b"\"worker\""), |e| {
            if e["type"] == "worker" {
                workers.push(id(&e));
            }
        });
        assert_eq!(workers, vec![3]);
        std::fs::remove_file(&p).unwrap();
    }

    #[test]
    fn open_cold_tail_seek_and_lazy_fd() {
        let base = std::env::temp_dir().join(format!("seimei-events-cold-tail-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();

        // Missing file: last_id 0, no open FD, file not created until add().
        let missing = base.join("missing.jsonl");
        let l = EventLog::open_cold(&missing).unwrap();
        assert_eq!(l.last_id(), 0);
        assert!(!l.inner.lock().unwrap().has_older);
        assert!(l.inner.lock().unwrap().file.is_none());
        assert!(!missing.exists());
        assert_eq!(l.add(json!({"type": "user", "text": "a"}))["id"], 1);
        assert!(l.inner.lock().unwrap().file.is_some());
        assert!(missing.exists());

        // Empty file: last_id 0, no older events, no open FD.
        let empty = base.join("empty.jsonl");
        std::fs::write(&empty, "").unwrap();
        let l = EventLog::open_cold(&empty).unwrap();
        assert_eq!(l.last_id(), 0);
        assert!(!l.inner.lock().unwrap().has_older);
        assert!(l.inner.lock().unwrap().file.is_none());

        // Multi-line file with a long last line (> TAIL_CHUNK) and trailing blank lines.
        let long = base.join("long.jsonl");
        let big = "x".repeat(20_000);
        let mut raw = String::new();
        for i in 1..=20 {
            raw.push_str(&format!("{{\"id\":{i},\"type\":\"user\",\"text\":\"m{i}\"}}\n"));
        }
        raw.push_str(&format!("{{\"id\":21,\"type\":\"assistant\",\"text\":\"{big}\"}}\n\n   \n\n"));
        std::fs::write(&long, raw).unwrap();
        let l = EventLog::open_cold(&long).unwrap();
        assert_eq!(l.last_id(), 21);
        assert!(l.inner.lock().unwrap().has_older);
        assert!(l.inner.lock().unwrap().file.is_none());
        assert_eq!(l.get(21).unwrap()["text"], big);
        assert_eq!(l.add(json!({"type": "user", "text": "after"}))["id"], 22);
        assert!(l.inner.lock().unwrap().file.is_some());
        l.set_cache(0);
        assert!(l.inner.lock().unwrap().file.is_none());
        // Restoring the cache cap lets resumed/unarchived logs cache new events again.
        l.set_cache(CACHE);
        assert_eq!(l.add(json!({"type": "user", "text": "warm"}))["id"], 23);
        assert_eq!(l.inner.lock().unwrap().events.len(), 1);
        assert_eq!(l.get(23).unwrap()["text"], "warm");

        // Corrupt tail with missing trailing newline: repairs file and recovers last valid id.
        let broken = base.join("broken.jsonl");
        let broken_raw = "{\"id\":1,\"type\":\"user\",\"text\":\"ok\"}\n{\"id\":2,\"type\":\"user\",\"text\":\"cut";
        std::fs::write(&broken, broken_raw).unwrap();
        let l = EventLog::open_cold(&broken).unwrap();
        assert_eq!(l.last_id(), 1);
        assert!(l.inner.lock().unwrap().has_older);
        assert!(l.inner.lock().unwrap().file.is_none());
        assert!(base.join("broken.jsonl.bad").exists());
        assert_eq!(l.add(json!({"type": "user", "text": "next"}))["id"], 2);
        assert_eq!(EventLog::open_cold(&broken).unwrap().last_id(), 2);

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn before_with_usize_max_does_not_overflow_when_has_older() {
        let (l, p) = log("max");
        let n = (CACHE as i64) + 10;
        for i in 1..=n {
            l.add(json!({"type": "user", "text": format!("m{i}")}));
        }
        assert!(l.inner.lock().unwrap().has_older);
        let all = l.before(None, usize::MAX);
        assert_eq!(all.len(), n as usize);
        assert_eq!(id(&all[0]), 1);
        assert_eq!(id(all.last().unwrap()), n);
        let _ = std::fs::remove_file(&p);
    }

    #[tokio::test]
    async fn internal_subscribers_do_not_count_as_ui_clients() {
        let (l, p) = log("clients");
        let l = Arc::new(l);
        let _internal = l.subscribe();
        assert!(!l.has_subscribers());

        let waiter = tokio::spawn({
            let l = l.clone();
            async move { l.wait_subscriber().await }
        });
        tokio::task::yield_now().await;
        assert!(!waiter.is_finished());

        let mut client = l.subscribe_client();
        assert!(l.has_subscribers());
        waiter.await.unwrap();
        l.add(json!({"type": "user", "text": "hi"}));
        assert_eq!(client.recv().await.unwrap()["text"], "hi");
        drop(client);
        assert!(!l.has_subscribers());
        let _ = std::fs::remove_file(&p);
    }

    #[test]
    fn parse_id_returns_none_when_missing() {
        assert_eq!(parse_id(br#"{"type":"user"}"#), None);
        assert_eq!(parse_id(br#"{"id":42,"type":"user"}"#), Some(42));
    }

    #[tokio::test]
    async fn concurrent_adds_fan_out_in_strict_id_order() {
        let (l, p) = log("order");
        let l = Arc::new(l);
        let mut rx = l.subscribe();
        let handles: Vec<_> = (0..4)
            .map(|t| {
                let l = l.clone();
                std::thread::spawn(move || {
                    for i in 0..50 {
                        l.add(json!({"type": "user", "text": format!("{t}-{i}")}));
                    }
                })
            })
            .collect();
        for h in handles {
            h.join().unwrap();
        }
        let mut prev = 0;
        for _ in 0..200 {
            let ev = rx.recv().await.unwrap();
            let cur = id(&ev);
            assert_eq!(cur, prev + 1);
            prev = cur;
        }
        let _ = std::fs::remove_file(&p);
    }
}
