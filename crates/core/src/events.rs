//! Append-only event log: drives the live stream, scrollback and replay after reconnects.

use std::collections::VecDeque;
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
        let (mut reader, mut pos, mut found) = (BufReader::with_capacity(8192, &mut *file), mid, None);
        if mid > 0 {
            buf.clear();
            let n = reader.read_until(b'\n', &mut buf)?;
            if n == 0 {
                break;
            }
            pos += n as u64;
        }
        while pos < hi {
            buf.clear();
            let (ls, n) = (pos, reader.read_until(b'\n', &mut buf)?);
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

/// Walks lines backwards from `end` down to `floor`, stopping when `visit` returns false.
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
    let (mut reader, mut buf) = (BufReader::with_capacity(64 * 1024, file), Vec::new());
    loop {
        buf.clear();
        if reader.read_until(b'\n', &mut buf).unwrap_or(0) == 0 {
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
    eprintln!(
        "seimei: {}: {bad} broken line(s) left out; the file as it was is in {}",
        path.display(),
        Path::new(&aside).display()
    );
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
    pub fn open(path: &Path) -> std::io::Result<EventLog> {
        Self::open_with(path, CACHE)
    }
    pub fn open_cold(path: &Path) -> std::io::Result<EventLog> {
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

    fn open_with(path: &Path, cache_cap: usize) -> std::io::Result<EventLog> {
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
                            last_id = id(&ev);
                            has_older = true;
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
        Ok(EventLog {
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
            g.cache_bytes = 0;
            g.file = None;
            g.write_buf = Vec::new();
        }
    }

    /// Persist an event and fan it out. A failed append publishes nothing, caches nothing and advances no id.
    pub fn add(&self, ev: Value) -> Result<Event, String> {
        let mut g = self.inner.lock().unwrap();
        let Value::Object(mut ev) = ev else { panic!("an event is an object") };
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
        // Hold inner across fanout (strict inner -> subs lock order) so concurrent adds deliver rising ids.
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
        let (mut done, mut open, mut seen) = (std::collections::HashSet::new(), vec![], 0usize);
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
        if want <= 0 {
            return None;
        }
        let mut found = None;
        self.visit_after(want - 1, Some(want), None, |ev| {
            found = Some(ev);
            false
        });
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
            if e["type"] == "user" { out.push(json!({"type": "user", "t": e["t"].as_f64().unwrap_or(0.0), "text": e["text"].as_str().unwrap_or("")})); }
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
            return (
                g.events.range(if reset { g.events.len() - limit } else { start }..).map(|(e, _)| e.clone()).collect(),
                reset,
                head,
            );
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

#[cfg(test)]
mod tests {
    use super::*;

    struct TempLog {
        l: EventLog,
        p: std::path::PathBuf,
    }
    impl TempLog {
        fn new(name: &str) -> Self {
            let p = std::env::temp_dir().join(format!("seimei-events-{}-{name}.jsonl", std::process::id()));
            let _ = std::fs::remove_file(&p);
            Self { l: EventLog::open(&p).unwrap(), p }
        }
        fn seed(&self, n: i64) {
            for i in 1..=n {
                let _ = self.l.add(json!({"type": "user", "text": format!("m{i}")})).unwrap();
            }
        }
    }
    impl Drop for TempLog {
        fn drop(&mut self) {
            let _ = std::fs::remove_file(&self.p);
            let mut bad = self.p.as_os_str().to_owned();
            bad.push(".bad");
            let _ = std::fs::remove_file(&bad);
        }
    }

    #[test]
    fn broken_lines_are_left_out_and_replay_spans_the_gap() {
        let tl = TempLog::new("broken");
        tl.seed(4);
        let text = std::fs::read_to_string(&tl.p).unwrap();
        let lines: Vec<&str> = text.lines().collect();
        let mut cut = format!("{}\n{}{}\n{}\n", lines[0], &lines[1][..10], lines[2], lines[3]).into_bytes();
        cut.extend_from_slice(&"{\"type\": \"user\", \"text\": \"\u{e9}".as_bytes()[..27]);
        std::fs::write(&tl.p, &cut).unwrap();
        let l = EventLog::open(&tl.p).unwrap();
        assert_eq!(l.after(0).iter().map(|e| id(e)).collect::<Vec<_>>(), [1, 4]);
        assert_eq!((l.after(1).len(), l.after(2).len(), l.before(Some(4), 10).len()), (1, 1, 1));
        assert!(l.get(2).is_none() && l.get(4).unwrap()["text"] == "m4");
        assert_eq!(l.add(json!({"type": "user", "text": "next"})).unwrap()["id"], 5);
        drop(l);
        let mut aside = tl.p.as_os_str().to_owned();
        aside.push(".bad");
        assert!(std::fs::read(&aside).unwrap() == cut && EventLog::open(&tl.p).unwrap().after(0).len() == 3);
    }

    #[test]
    fn ids_lanes_and_replay() {
        let tl = TempLog::new("lanes");
        let l = &tl.l;
        let _ = l.add(json!({"type": "user", "text": "hi"})).unwrap();
        l.set_turn(Map::from_iter([("lane".into(), json!("c")), ("re".into(), json!(1))]));
        let a = l.add(json!({"type": "assistant", "text": "yo"})).unwrap();
        assert_eq!((a["id"].as_i64(), &a["lane"], &a["re"]), (Some(2), &json!("c"), &json!(1)));
        assert!(l.add(json!({"type": "tool", "tool_id": "x"})).unwrap().get("re").is_none());
        assert_eq!(l.add(json!({"type": "worker", "event": "done"})).unwrap()["lane"], "t");
        assert!(l.add(json!({"type": "worker", "event": "asking"})).unwrap().get("lane").is_none());
        assert_eq!(l.add(json!({"type": "rate_limit", "status": "allowed"})).unwrap()["lane"], "t");
        l.set_turn(Map::from_iter([
            ("lane".into(), json!("t")),
            ("turn".into(), json!(9)),
            ("why".into(), json!("w")),
        ]));
        assert_eq!(l.add(json!({"type": "image", "file": "a.png"})).unwrap()["from"], 9);
        assert_eq!((l.after(5).len(), l.before(Some(3), 10).len(), l.close_open_tools("cut")), (2, 2, 1));
        let again = EventLog::open(&tl.p).unwrap();
        assert_eq!((again.last_id(), &again.after(7)[0]["tool_id"]), (8, &json!("x")));
    }

    #[test]
    fn a_log_that_starts_later() {
        let tl = TempLog::new("later");
        std::fs::write(&tl.p, "{\"id\":14282,\"type\":\"system\",\"text\":\"cleared\",\"lane\":\"t\"}\n").unwrap();
        let l = EventLog::open(&tl.p).unwrap();
        assert_eq!(l.add(json!({"type": "user", "text": "hi"})).unwrap()["id"], 14283);
        let _ = l.add(json!({"type": "assistant", "text": "yo"})).unwrap();
        assert_eq!(
            (l.after(14282).len(), &l.after(14283)[0]["text"], l.after(0).len(), l.after(14284).is_empty()),
            (2, &json!("yo"), 3, true)
        );
        assert!(l.get(14283).unwrap()["text"] == "hi" && l.get(14281).is_none() && l.get(1).is_none());
        assert_eq!((l.before(Some(14284), 10).len(), l.before(None, 10).len()), (2, 3));
    }

    #[test]
    fn times_read_back_exactly() {
        let tl = TempLog::new("times");
        let t = "1795962462.4995747";
        std::fs::write(&tl.p, format!("{{\"id\":1,\"type\":\"user\",\"text\":\"hi\",\"t\":{t}}}\n")).unwrap();
        assert_eq!(EventLog::open(&tl.p).unwrap().get(1).unwrap()["t"].as_f64(), t.parse().ok());
    }

    #[tokio::test]
    async fn subscribers_get_events_and_flashes() {
        let tl = TempLog::new("subs");
        let mut rx = tl.l.subscribe();
        let _ = tl.l.add(json!({"type": "user", "text": "a"})).unwrap();
        tl.l.flash(json!({"type": "state"}));
        assert_eq!((&rx.recv().await.unwrap()["id"], &rx.recv().await.unwrap()["type"]), (&json!(1), &json!("state")));
        tl.l.close();
        assert!(rx.recv().await.is_none());
    }

    fn cached_len(l: &EventLog) -> usize {
        l.inner.lock().unwrap().events.len()
    }
    fn has_older(l: &EventLog) -> bool {
        l.inner.lock().unwrap().has_older
    }
    fn has_fd(l: &EventLog) -> bool {
        l.inner.lock().unwrap().file.is_some()
    }

    #[test]
    fn cache_eviction_falls_back_to_disk() {
        let tl = TempLog::new("evict");
        let n = (CACHE as i64) + 30;
        tl.seed(n);
        let l = &tl.l;
        assert_eq!((cached_len(l), l.last_id()), (CACHE, n));
        assert_eq!((&l.get(1).unwrap()["text"], &l.get(n).unwrap()["text"]), (&json!("m1"), &json!(format!("m{n}"))));
        assert_eq!((l.after(0).len(), l.after(n - 5).len(), l.before(None, 80).len()), (n as usize, 5, 80));
        assert_eq!(l.before(Some(10), 5).iter().map(|e| id(e)).collect::<Vec<_>>(), vec![5, 6, 7, 8, 9]);
        let reopened = EventLog::open(&tl.p).unwrap();
        assert_eq!(
            (cached_len(&reopened), reopened.last_id(), &reopened.get(1).unwrap()["text"]),
            (CACHE, n, &json!("m1"))
        );
    }

    #[test]
    fn cold_log_serves_from_disk_without_caching() {
        let tl = TempLog::new("cold");
        tl.seed(5);
        tl.l.set_cache(0);
        assert_eq!(
            (cached_len(&tl.l), tl.l.last_id(), &tl.l.get(3).unwrap()["text"], tl.l.after(2).len()),
            (0, 5, &json!("m3"), 3)
        );
        assert_eq!(tl.l.before(Some(4), 2).iter().map(|e| id(e)).collect::<Vec<_>>(), vec![2, 3]);
        assert_eq!(
            (&tl.l.add(json!({"type": "user", "text": "m6"})).unwrap()["id"], cached_len(&tl.l)),
            (&json!(6), 0)
        );
        let cold = EventLog::open_cold(&tl.p).unwrap();
        assert_eq!(
            (
                cached_len(&cold),
                cold.last_id(),
                &cold.get(1).unwrap()["text"],
                &cold.get(6).unwrap()["text"],
                cold.after(4).len()
            ),
            (0, 6, &json!("m1"), &json!("m6"), 2)
        );
        assert_eq!(cold.before(None, 3).iter().map(|e| id(e)).collect::<Vec<_>>(), vec![4, 5, 6]);
    }

    #[test]
    fn streaming_scans_filter_without_loading_other_events() {
        let tl = TempLog::new("stream");
        for ev in [
            json!({"type": "user", "text": "first"}),
            json!({"type": "tool_result", "text": "contains \"type\":\"user\" in output"}),
            json!({"type": "worker", "worker": "w1", "event": "done", "text": "big report"}),
            json!({"type": "user", "text": "second"}),
        ] {
            let _ = tl.l.add(ev).unwrap();
        }
        let texts = |l: &EventLog| {
            l.scan_user_events().iter().map(|e| e["text"].as_str().unwrap().to_string()).collect::<Vec<_>>()
        };
        assert_eq!(texts(&tl.l), vec!["first", "second"]);
        let cold = EventLog::open_cold(&tl.p).unwrap();
        assert_eq!(texts(&cold), vec!["first", "second"]);
        let mut workers = vec![];
        cold.for_each_matching(0, Some(3), Some(b"\"worker\""), |e| {
            if e["type"] == "worker" {
                workers.push(id(&e));
            }
        });
        assert_eq!(workers, vec![3]);
    }

    #[test]
    fn open_cold_tail_seek_and_lazy_fd() {
        let base = std::env::temp_dir().join(format!("seimei-events-cold-tail-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();

        let missing = base.join("missing.jsonl");
        let l = EventLog::open_cold(&missing).unwrap();
        assert!(l.last_id() == 0 && !has_older(&l) && !has_fd(&l) && !missing.exists());
        assert_eq!(l.add(json!({"type": "user", "text": "a"})).unwrap()["id"], 1);
        assert!(has_fd(&l) && missing.exists());

        let empty = base.join("empty.jsonl");
        std::fs::write(&empty, "").unwrap();
        let l = EventLog::open_cold(&empty).unwrap();
        assert!(l.last_id() == 0 && !has_older(&l) && !has_fd(&l));

        let long = base.join("long.jsonl");
        let big = "x".repeat(20_000);
        let mut raw: String =
            (1..=20).map(|i| format!("{{\"id\":{i},\"type\":\"user\",\"text\":\"m{i}\"}}\n")).collect();
        raw.push_str(&format!("{{\"id\":21,\"type\":\"assistant\",\"text\":\"{big}\"}}\n\n   \n\n"));
        std::fs::write(&long, raw).unwrap();
        let l = EventLog::open_cold(&long).unwrap();
        assert!(l.last_id() == 21 && has_older(&l) && !has_fd(&l) && l.get(21).unwrap()["text"] == big);
        assert_eq!(l.add(json!({"type": "user", "text": "after"})).unwrap()["id"], 22);
        assert!(has_fd(&l));
        l.set_cache(0);
        assert!(!has_fd(&l));
        l.set_cache(CACHE);
        assert_eq!(l.add(json!({"type": "user", "text": "warm"})).unwrap()["id"], 23);
        assert!(cached_len(&l) == 1 && l.get(23).unwrap()["text"] == "warm");

        let broken = base.join("broken.jsonl");
        std::fs::write(
            &broken,
            "{\"id\":1,\"type\":\"user\",\"text\":\"ok\"}\n{\"id\":2,\"type\":\"user\",\"text\":\"cut",
        )
        .unwrap();
        let l = EventLog::open_cold(&broken).unwrap();
        assert!(l.last_id() == 1 && has_older(&l) && !has_fd(&l) && base.join("broken.jsonl.bad").exists());
        assert_eq!(l.add(json!({"type": "user", "text": "next"})).unwrap()["id"], 2);
        assert_eq!(EventLog::open_cold(&broken).unwrap().last_id(), 2);
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn before_with_usize_max_does_not_overflow_when_has_older() {
        let tl = TempLog::new("max");
        let n = (CACHE as i64) + 10;
        tl.seed(n);
        assert!(has_older(&tl.l));
        let all = tl.l.before(None, usize::MAX);
        assert_eq!((all.len(), id(&all[0]), id(all.last().unwrap())), (n as usize, 1, n));
    }

    #[tokio::test]
    async fn internal_subscribers_do_not_count_as_ui_clients() {
        let tl = TempLog::new("clients");
        let l = Arc::new(EventLog::open(&tl.p).unwrap());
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
        let _ = l.add(json!({"type": "user", "text": "hi"})).unwrap();
        assert_eq!(client.recv().await.unwrap()["text"], "hi");
        drop(client);
        assert!(!l.has_subscribers());
    }

    #[test]
    fn parse_id_returns_none_when_missing() {
        assert_eq!((parse_id(br#"{"type":"user"}"#), parse_id(br#"{"id":42,"type":"user"}"#)), (None, Some(42)));
    }

    #[tokio::test]
    async fn concurrent_adds_fan_out_in_strict_id_order() {
        let tl = TempLog::new("order");
        let l = Arc::new(EventLog::open(&tl.p).unwrap());
        let mut rx = l.subscribe();
        let handles: Vec<_> = (0..4)
            .map(|t| {
                let l = l.clone();
                std::thread::spawn(move || {
                    for i in 0..50 {
                        let _ = l.add(json!({"type": "user", "text": format!("{t}-{i}")})).unwrap();
                    }
                })
            })
            .collect();
        for h in handles {
            h.join().unwrap();
        }
        for want in 1..=200 {
            assert_eq!(id(&rx.recv().await.unwrap()), want);
        }
    }

    #[test]
    fn before_with_last_and_after_bounded_detect_gaps_and_resets() {
        let tl = TempLog::new("bounded");
        tl.seed(15);
        let l = &tl.l;
        let ids = |v: &[Event]| v.iter().map(|e| id(e)).collect::<Vec<_>>();
        let (snap, last) = l.before_with_last(None, 5);
        assert_eq!((last, ids(&snap)), (15, vec![11, 12, 13, 14, 15]));
        let (empty, head) = l.before_with_last(None, 0);
        assert!(empty.is_empty() && head == 15);
        for (after, limit, want_reset, want_ids) in [
            (10, 5, false, vec![11, 12, 13, 14, 15]),
            (5, 4, true, vec![12, 13, 14, 15]),
            (99, 3, true, vec![13, 14, 15]),
        ] {
            let (evs, reset, h) = l.after_bounded(after, limit);
            assert_eq!((reset, h, ids(&evs)), (want_reset, 15, want_ids));
        }
        l.set_cache(2);
        let (evs, reset, _) = l.after_bounded(10, 5);
        assert!(!reset && ids(&evs) == vec![11, 12, 13, 14, 15]);
        let (evs, reset, _) = l.after_bounded(5, 4);
        assert!(reset && ids(&evs) == vec![12, 13, 14, 15]);
    }

    #[test]
    fn a_failed_append_publishes_nothing_caches_nothing_and_advances_no_id() {
        let tl = TempLog::new("append-fail");
        tl.seed(1);
        let mut rx = tl.l.subscribe();
        tl.l.set_cache(0);
        std::fs::remove_file(&tl.p).unwrap();
        std::fs::create_dir(&tl.p).unwrap();
        assert!(tl.l.add(json!({"type": "user", "text": "m2"})).unwrap_err().contains("events"));
        assert!(tl.l.last_id() == 1 && rx.try_recv().is_err());
        std::fs::remove_dir(&tl.p).unwrap();
        assert_eq!(tl.l.add(json!({"type": "user", "text": "m2"})).unwrap()["id"], 2);
        assert_eq!(rx.try_recv().unwrap()["id"], 2);
    }

    #[cfg(unix)]
    #[test]
    fn a_failed_write_appends_nothing_and_keeps_the_cache_and_id() {
        let tl = TempLog::new("write-fail");
        tl.seed(1);
        tl.l.set_cache(0);
        std::fs::remove_file(&tl.p).unwrap();
        std::os::unix::fs::symlink("/dev/full", &tl.p).unwrap();
        let mut rx = tl.l.subscribe();
        let cached = cached_len(&tl.l);
        assert!(!tl.l.add(json!({"type": "user", "text": "m2"})).unwrap_err().is_empty());
        assert!(tl.l.last_id() == 1 && cached_len(&tl.l) == cached && rx.try_recv().is_err());
    }
}
