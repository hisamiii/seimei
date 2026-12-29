//! Append-only JSONL event log driving SSE streaming, scrollback, and reconnect replay.

use std::collections::{HashSet, VecDeque};
use std::fs::File;
use std::io::{BufRead, BufReader, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use serde_json::{Map, Value, json};
use tokio::sync::{Notify, mpsc};

use crate::util::{OpenOptionsExt, has_bytes, now};

pub type Event = Arc<Value>;
const TURN: [&str; 7] = ["assistant", "update", "tool", "tool_result", "image", "file", "artifact"];
const QUEUE: usize = 1024;
pub const CACHE: usize = 64;
const CACHE_BYTES: usize = 256 * 1024;
const REV_CHUNK: u64 = 64 * 1024;
const SEEK_WINDOW: u64 = 16 * 1024;

pub struct EventLog {
    inner: Mutex<Inner>,
    subs: Mutex<Vec<mpsc::Sender<Event>>>,
    path: PathBuf,
    clients: Arc<AtomicUsize>,
    sub_wake: Notify,
}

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
    turn: Map<String, Value>,
}

#[derive(serde::Deserialize)]
struct IdOnly {
    id: Option<i64>,
}

fn open_append(path: &Path) -> std::io::Result<File> {
    std::fs::OpenOptions::new().create(true).append(true).mode(0o600).open(path)
}
fn id(ev: &Value) -> i64 {
    ev["id"].as_i64().unwrap_or(0)
}
fn parse_id(line: &[u8]) -> Option<i64> {
    serde_json::from_slice::<IdOnly>(line).ok()?.id
}

fn seek_to_id(file: &mut File, len: u64, target: i64) -> std::io::Result<(u64, u64)> {
    if len <= SEEK_WINDOW * 2 {
        return Ok((0, len));
    }
    let (mut lo, mut hi, mut buf) = (0u64, len, Vec::with_capacity(8192));
    while hi - lo > SEEK_WINDOW {
        let mid = lo + (hi - lo) / 2;
        file.seek(SeekFrom::Start(mid))?;
        let (mut r, mut pos, mut found) = (BufReader::with_capacity(8192, &mut *file), mid, None);
        if mid > 0 {
            buf.clear();
            let n = r.read_until(b'\n', &mut buf)?;
            if n == 0 {
                break;
            }
            pos += n as u64;
        }
        while pos < hi {
            buf.clear();
            let (ls, n) = (pos, r.read_until(b'\n', &mut buf)?);
            if n == 0 {
                break;
            }
            pos += n as u64;
            let tr = buf.trim_ascii();
            if !tr.is_empty()
                && let Some(eid) = parse_id(tr)
            {
                found = Some((ls, pos, eid));
                break;
            }
        }
        let Some((ls, le, eid)) = found else { break };
        if eid < target {
            lo = le;
        } else {
            hi = ls;
        }
    }
    Ok((lo, hi))
}

pub(crate) fn visit_lines_rev(
    file: &mut File,
    floor: u64,
    mut end: u64,
    mut visit: impl FnMut(&[u8]) -> bool,
) -> std::io::Result<()> {
    let (mut carry, mut chunk) = (Vec::new(), Vec::new());
    while end > floor {
        let start = end.saturating_sub(REV_CHUNK).max(floor);
        chunk.resize((end - start) as usize, 0);
        file.seek(SeekFrom::Start(start))?;
        file.read_exact(&mut chunk)?;
        end = start;
        chunk.extend_from_slice(&carry);
        carry.clear();
        let mut slice = &chunk[..];
        while let Some(nl) = memchr::memrchr(b'\n', slice) {
            let line = slice[nl + 1..].trim_ascii();
            if !line.is_empty() && !visit(line) {
                return Ok(());
            }
            slice = &slice[..nl];
        }
        carry.extend_from_slice(slice);
    }
    if floor == 0 {
        let tr = carry.trim_ascii();
        if !tr.is_empty() {
            visit(tr);
        }
    }
    Ok(())
}

fn scan_disk_from(path: &Path, seek_id: Option<i64>, mut visit: impl FnMut(&[u8]) -> bool) {
    let Ok(mut file) = File::open(path) else { return };
    if let Some(target) = seek_id.filter(|&t| t > 0)
        && let Ok(len) = file.metadata().map(|m| m.len())
        && let Ok((lo, _)) = seek_to_id(&mut file, len, target)
        && file.seek(SeekFrom::Start(lo)).is_err()
    {
        return;
    }
    let (mut r, mut buf) = (BufReader::with_capacity(64 * 1024, file), Vec::new());
    loop {
        buf.clear();
        if r.read_until(b'\n', &mut buf).unwrap_or(0) == 0 {
            break;
        }
        let tr = buf.trim_ascii();
        if !tr.is_empty() && !visit(tr) {
            break;
        }
    }
}

fn repair_file(path: &Path, bad: usize) -> std::io::Result<()> {
    let mut aside = path.as_os_str().to_owned();
    aside.push(".bad");
    eprintln!("seimei: {}: {bad} broken line(s) left out; backup in {}", path.display(), Path::new(&aside).display());
    std::fs::copy(path, &aside)?;
    let tmp = path.with_extension("jsonl.tmp");
    let mut out = std::io::BufWriter::with_capacity(
        64 * 1024,
        std::fs::OpenOptions::new().write(true).create(true).truncate(true).mode(0o600).open(&tmp)?,
    );
    let mut err = None;
    scan_disk_from(path, None, |line| {
        if serde_json::from_slice::<serde::de::IgnoredAny>(line).is_ok()
            && let Err(e) = out.write_all(line).and_then(|_| out.write_all(b"\n"))
        {
            err = Some(e);
            return false;
        }
        true
    });
    if let Some(e) = err {
        return Err(e);
    }
    out.flush()?;
    drop(out);
    std::fs::rename(&tmp, path)
}

impl EventLog {
    pub fn open(path: &Path) -> std::io::Result<Self> {
        Self::open_with(path, CACHE)
    }
    pub fn open_cold(path: &Path) -> std::io::Result<Self> {
        Self::open_with(path, 0)
    }
    pub fn path(&self) -> &Path {
        &self.path
    }
    pub fn last_id(&self) -> i64 {
        self.inner.lock().unwrap().last_id
    }
    pub fn flash(&self, ev: Value) {
        self.fanout(&Arc::new(ev));
    }
    pub fn close(&self) {
        self.subs.lock().unwrap().clear();
    }
    pub fn turn(&self) -> Map<String, Value> {
        self.inner.lock().unwrap().turn.clone()
    }
    pub fn set_turn(&self, turn: Map<String, Value>) {
        self.inner.lock().unwrap().turn = turn;
    }
    pub fn to_chat(&self) {
        self.inner.lock().unwrap().turn_to_chat();
    }
    pub fn has_subscribers(&self) -> bool {
        self.clients.load(Ordering::Acquire) > 0
    }
    pub fn before(&self, first: Option<i64>, limit: usize) -> Vec<Event> {
        self.before_with_last(first, limit).0
    }
    pub fn for_each_line(&self, mut visit: impl FnMut(&[u8])) {
        scan_disk_from(&self.path, None, |t| {
            visit(t);
            true
        });
    }

    fn fanout(&self, ev: &Event) {
        self.subs.lock().unwrap().retain(|q| q.try_send(ev.clone()).is_ok());
    }

    fn open_with(path: &Path, cache_cap: usize) -> std::io::Result<Self> {
        let (mut events, mut cache_bytes, mut last_id, mut has_older) = (VecDeque::new(), 0usize, 0i64, false);
        match File::open(path) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(e),
            Ok(mut file) => {
                let len = file.metadata()?.len();
                if len > 0 {
                    let mut lb = [0u8; 1];
                    file.seek(SeekFrom::Start(len - 1))?;
                    file.read_exact(&mut lb)?;
                    let (mut rev, mut rev_bytes, mut bad) =
                        (Vec::with_capacity(cache_cap.min(CACHE) + 1), 0usize, 0usize);
                    visit_lines_rev(&mut file, 0, len, |line| match serde_json::from_slice::<Value>(line) {
                        Ok(ev) if cache_cap == 0 => {
                            (last_id, has_older) = (id(&ev), true);
                            false
                        }
                        Ok(ev) => {
                            let sz = line.len();
                            if rev.len() < cache_cap && (rev.is_empty() || rev_bytes + sz <= CACHE_BYTES) {
                                rev.push((Arc::new(ev), sz));
                                rev_bytes += sz;
                                true
                            } else {
                                has_older = true;
                                false
                            }
                        }
                        Err(_) => {
                            bad += 1;
                            true
                        }
                    })?;
                    drop(file);
                    if let Some((e, _)) = rev.first() {
                        last_id = id(e);
                    }
                    for (ev, sz) in rev.into_iter().rev() {
                        cache_bytes += sz;
                        events.push_back((ev, sz));
                    }
                    if bad > 0 || lb[0] != b'\n' {
                        repair_file(path, bad)?;
                    }
                }
            }
        }
        let (file, file_len, write_buf) = if cache_cap > 0 {
            let f = open_append(path)?;
            let len = f.metadata().map(|m| m.len()).unwrap_or(0);
            (Some(f), len, Vec::with_capacity(1024))
        } else {
            (None, 0, Vec::new())
        };
        Ok(Self {
            inner: Mutex::new(Inner {
                events,
                cache_cap,
                cache_bytes,
                last_id,
                has_older,
                file,
                file_len,
                write_buf,
                turn: Map::new(),
            }),
            subs: Mutex::new(vec![]),
            path: path.into(),
            clients: Arc::new(AtomicUsize::new(0)),
            sub_wake: Notify::new(),
        })
    }

    pub fn set_cache(&self, cap: usize) {
        let mut g = self.inner.lock().unwrap();
        g.cache_cap = cap;
        g.evict(cap, 0);
        g.events.shrink_to_fit();
        if cap == 0 {
            (g.cache_bytes, g.file, g.write_buf) = (0, None, Vec::new());
        }
    }

    pub fn add(&self, ev: Value) -> Result<Event, String> {
        let mut g = self.inner.lock().unwrap();
        let Value::Object(mut ev) = ev else { panic!("event must be object") };
        g.apply_lane(&mut ev);
        let next = g.last_id + 1;
        ev.insert("id".into(), json!(next));
        ev.insert("t".into(), json!(now()));
        let ev = Arc::new(Value::Object(ev));
        if g.file.is_none() {
            let f = open_append(&self.path).map_err(|e| format!("{}: {e}", self.path.display()))?;
            g.file_len = f.metadata().map(|m| m.len()).unwrap_or(0);
            g.file = Some(f);
        }
        let ev_bytes = {
            let Inner { file, file_len, write_buf, .. } = &mut *g;
            let file = file.as_mut().ok_or_else(|| format!("{}: no open log file", self.path.display()))?;
            write_buf.clear();
            let _ = serde_json::to_writer(&mut *write_buf, &*ev);
            let ev_bytes = write_buf.len();
            write_buf.push(b'\n');
            let prev = *file_len;
            let res = file.write_all(write_buf);
            if res.is_err() {
                let _ = file.set_len(prev);
            } else {
                *file_len = prev + write_buf.len() as u64;
            }
            if write_buf.capacity() > 64 * 1024 {
                write_buf.shrink_to(4096);
            }
            res.map_err(|e| format!("{}: {e}", self.path.display()))?;
            ev_bytes
        };
        g.last_id = next;
        if g.cache_cap == 0 {
            g.has_older = true;
        } else {
            let cap = g.cache_cap - 1;
            g.evict(cap, ev_bytes);
            g.cache_bytes += ev_bytes;
            g.events.push_back((ev.clone(), ev_bytes));
        }
        // Hold inner across fanout (inner -> subs lock order) so concurrent adds deliver monotonic ids.
        self.fanout(&ev);
        Ok(ev)
    }

    pub fn subscribe(&self) -> mpsc::Receiver<Event> {
        let (tx, rx) = mpsc::channel(QUEUE);
        self.subs.lock().unwrap().push(tx);
        rx
    }

    pub fn subscribe_client(&self) -> ClientSub {
        let rx = self.subscribe();
        self.clients.fetch_add(1, Ordering::AcqRel);
        self.sub_wake.notify_waiters();
        ClientSub { rx, clients: self.clients.clone() }
    }

    pub async fn wait_subscriber(&self) {
        loop {
            let n = self.sub_wake.notified();
            if self.has_subscribers() {
                return;
            }
            n.await;
        }
    }

    pub fn close_open_tools(&self, why: &str) -> usize {
        #[derive(serde::Deserialize)]
        struct ToolLine {
            #[serde(rename = "type")]
            kind: Option<String>,
            tool_id: Option<Value>,
        }
        let (mut done, mut open, mut seen) = (HashSet::new(), vec![], 0usize);
        self.for_each_line_rev(|line| {
            seen += 1;
            if seen > 2000 {
                return false;
            }
            if has_bytes(line, b"\"tool")
                && let Ok(tl) = serde_json::from_slice::<ToolLine>(line)
            {
                let tid = tl.tool_id.unwrap_or(Value::Null);
                match tl.kind.as_deref() {
                    Some("tool_result") => {
                        done.insert(tid.to_string());
                    }
                    Some("tool") if !done.contains(&tid.to_string()) => open.push(tid),
                    _ => {}
                }
            }
            true
        });
        open.iter()
            .rev()
            .filter(|tid| self.add(json!({"type": "tool_result", "tool_id": tid, "error": true, "text": why})).is_ok())
            .count()
    }

    fn visit_after(&self, after: i64, upto: Option<i64>, needle: Option<&[u8]>, mut visit: impl FnMut(Event) -> bool) {
        let g = self.inner.lock().unwrap();
        if after >= g.last_id || upto.is_some_and(|u| u <= after) {
            return;
        }
        if !g.has_older || g.events.front().is_some_and(|(e, _)| id(e) <= after) {
            let start = g.events.partition_point(|(e, _)| id(e) <= after);
            let cached: Vec<_> = g
                .events
                .range(start..)
                .take_while(|(e, _)| upto.is_none_or(|u| id(e) <= u))
                .map(|(e, _)| e.clone())
                .collect();
            drop(g);
            for ev in cached {
                if !visit(ev) {
                    break;
                }
            }
            return;
        }
        drop(g);
        scan_disk_from(&self.path, (after > 0).then(|| after.saturating_add(1)), |tr| {
            if needle.is_some_and(|n| !has_bytes(tr, n)) {
                return true;
            }
            if let Some(u) = upto
                && let Some(eid) = parse_id(tr)
            {
                if eid <= after {
                    return true;
                }
                if eid > u {
                    return false;
                }
            }
            let Ok(ev) = serde_json::from_slice::<Value>(tr) else { return true };
            let eid = id(&ev);
            if eid <= after {
                return true;
            }
            if upto.is_some_and(|u| eid > u) {
                return false;
            }
            visit(Arc::new(ev))
        });
    }

    pub fn get(&self, want: i64) -> Option<Event> {
        let mut found = None;
        if want > 0 {
            self.visit_after(want - 1, Some(want), None, |ev| {
                found = Some(ev);
                false
            });
        }
        found
    }

    pub fn after(&self, last: i64) -> Vec<Event> {
        let mut out = vec![];
        self.visit_after(last, None, None, |e| {
            out.push(e);
            true
        });
        out
    }

    pub fn for_each_matching(
        &self,
        after: i64,
        upto: Option<i64>,
        needle: Option<&[u8]>,
        mut visit: impl FnMut(Value),
    ) {
        self.visit_after(after, upto, needle, |ev| {
            visit((*ev).clone());
            true
        });
    }

    pub fn for_each_line_rev(&self, visit: impl FnMut(&[u8]) -> bool) {
        if let Ok(mut f) = File::open(&self.path)
            && let Ok(len) = f.metadata().map(|m| m.len())
            && len > 0
        {
            let _ = visit_lines_rev(&mut f, 0, len, visit);
        }
    }

    pub fn scan_user_events(&self) -> Vec<Value> {
        let mut out = Vec::new();
        self.visit_after(0, None, Some(b"\"user\""), |e| {
            if e["type"] == "user" {
                out.push(json!({"type": "user", "t": e["t"].as_f64().unwrap_or(0.0), "text": e["text"].as_str().unwrap_or("")}));
            }
            true
        });
        out
    }

    pub fn before_with_last(&self, first: Option<i64>, limit: usize) -> (Vec<Event>, i64) {
        let g = self.inner.lock().unwrap();
        let snap_last = g.last_id;
        if limit == 0 {
            return (vec![], snap_last);
        }
        let end = first.map_or(g.events.len(), |f| g.events.partition_point(|(e, _)| id(e) < f));
        if !g.has_older || end >= limit {
            return (g.events.range(end.saturating_sub(limit)..end).map(|(e, _)| e.clone()).collect(), snap_last);
        }
        drop(g);
        let Ok(mut file) = File::open(&self.path) else { return (vec![], snap_last) };
        let Ok(len) = file.metadata().map(|m| m.len()) else { return (vec![], snap_last) };
        if len == 0 {
            return (vec![], snap_last);
        }
        let upper = first.map_or(snap_last.saturating_add(1), |f| f.min(snap_last.saturating_add(1)));
        if limit >= 100_000 {
            let mut out = Vec::new();
            scan_disk_from(&self.path, None, |tr| {
                let Ok(ev) = serde_json::from_slice::<Value>(tr) else { return true };
                if id(&ev) >= upper {
                    return false;
                }
                out.push(Arc::new(ev));
                true
            });
            if out.len() > limit {
                out.drain(..out.len() - limit);
            }
            return (out, snap_last);
        }
        let stop_at = first.map_or(len, |f| seek_to_id(&mut file, len, f).map_or(len, |(_, hi)| hi));
        let mut rev = Vec::with_capacity(limit.min(4096));
        let _ = visit_lines_rev(&mut file, 0, stop_at, |line| {
            if let Ok(ev) = serde_json::from_slice::<Value>(line)
                && id(&ev) < upper
            {
                rev.push(Arc::new(ev));
                return rev.len() < limit;
            }
            true
        });
        rev.reverse();
        (rev, snap_last)
    }

    pub fn after_bounded(&self, last: i64, limit: usize) -> (Vec<Event>, bool, i64) {
        let g = self.inner.lock().unwrap();
        let head = g.last_id;
        if last > head || last <= 0 {
            drop(g);
            let (evs, snap_last) = self.before_with_last(None, limit);
            return (evs, last > head, snap_last);
        }
        if last == head {
            return (vec![], false, head);
        }
        if !g.has_older || g.events.front().is_some_and(|(e, _)| id(e) <= last) {
            let start = g.events.partition_point(|(e, _)| id(e) <= last);
            let reset = g.events.len().saturating_sub(start) > limit;
            let from = if reset { g.events.len() - limit } else { start };
            return (g.events.range(from..).map(|(e, _)| e.clone()).collect(), reset, head);
        }
        drop(g);
        let (mut tail, snap_last) = self.before_with_last(None, limit.saturating_add(1));
        tail.retain(|e| id(e) > last);
        let reset = tail.len() > limit;
        if reset {
            tail.drain(..tail.len() - limit);
        }
        (tail, reset, snap_last)
    }
}

impl Inner {
    fn evict(&mut self, max_len: usize, extra_bytes: usize) {
        while self.events.len() > max_len
            || (!self.events.is_empty() && extra_bytes > 0 && self.cache_bytes + extra_bytes > CACHE_BYTES)
        {
            if let Some((_, sz)) = self.events.pop_front() {
                self.cache_bytes = self.cache_bytes.saturating_sub(sz);
            }
            self.has_older = true;
        }
    }

    fn turn_to_chat(&mut self) {
        if self.turn.get("lane").and_then(Value::as_str) == Some("t") {
            let (why, from) = (
                self.turn.get("why").cloned().unwrap_or(json!("")),
                self.turn.get("turn").cloned().unwrap_or(Value::Null),
            );
            self.turn = Map::from_iter([("lane".into(), json!("c")), ("from".into(), from), ("why".into(), why)]);
        }
    }

    fn apply_lane(&mut self, ev: &mut Map<String, Value>) {
        if ev.contains_key("lane") {
            return;
        }
        let (kind, what) =
            (ev.get("type").and_then(Value::as_str).unwrap_or(""), ev.get("event").and_then(Value::as_str));
        if matches!(kind, "image" | "file" | "artifact") {
            self.turn_to_chat();
        }
        if TURN.contains(&kind) || (kind == "worker" && what == Some("summoned")) {
            let keep_re = kind == "assistant" && !ev.contains_key("re");
            for (k, v) in &self.turn {
                if k != "re" || keep_re {
                    ev.insert(k.clone(), v.clone());
                }
            }
            return;
        }
        let traj = (kind == "worker" && !matches!(what, Some("asking" | "replied" | "settled")))
            || matches!(kind, "system" | "peer_message")
            || (kind == "rate_limit" && ev.get("status").and_then(Value::as_str) != Some("rejected"));
        if traj {
            ev.insert("lane".into(), json!("t"));
        }
    }
}
