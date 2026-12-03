//! The audit log of every tool call of the dispatcher and the shikigami, written from the tool-call events seimei receives, and the runs of failures that reach the dispatcher.

use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::io::Write;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

use serde_json::{Value, json};

/// The audit log is rotated by renaming past this size, never trimmed.
const AUDIT_ROTATE: u64 = 64 << 20;
/// A shikigami tool failing this many times in a row is worth the dispatcher's attention.
const REPEATS: u32 = 3;

/// What a shikigami's calls ran into, for the dispatcher: (worker id, line, urgent, key).
pub type Tell = Box<dyn Fn(&str, &str, bool, Option<&str>) + Send + Sync>;

/// Writer that stops accepting JSON bytes once it has collected enough UTF-8 chars for `brief`.
struct CapWriter {
    buf: Vec<u8>,
    max_bytes: usize,
    truncated: bool,
}

impl Write for CapWriter {
    fn write(&mut self, data: &[u8]) -> std::io::Result<usize> {
        let room = self.max_bytes.saturating_sub(self.buf.len());
        if data.len() <= room {
            self.buf.extend_from_slice(data);
            Ok(data.len())
        } else {
            self.buf.extend_from_slice(&data[..room]);
            self.truncated = true;
            Err(std::io::Error::other("cap"))
        }
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

fn brief(inp: &Value) -> String {
    // At most 4 UTF-8 bytes per char plus one extra char to detect overflow past 1500 chars.
    let mut w = CapWriter { buf: Vec::with_capacity(256), max_bytes: 1501 * 4, truncated: false };
    let _ = serde_json::to_writer(&mut w, inp);
    let mut end = w.buf.len();
    while end > 0 && std::str::from_utf8(&w.buf[..end]).is_err() {
        end -= 1;
    }
    w.buf.truncate(end);
    // SAFETY: truncated at a valid UTF-8 boundary above.
    let text = String::from_utf8(w.buf).unwrap_or_default();
    if !w.truncated && text.chars().count() <= 1500 {
        text
    } else {
        format!("{}…", crate::util::chars(&text, 1500))
    }
}

struct LogFile {
    file: Option<File>,
    len: u64,
    buf: Vec<u8>,
}

/// One tool call as the log keeps it. who: "seimei" or the shikigami's name; agent: the subagent that made it.
pub struct Call<'a> {
    pub who: &'a str,
    pub worker: Option<&'a str>,
    pub session: &'a str,
    pub agent: Option<&'a str>,
    pub id: &'a str,
    pub tool: &'a str,
    pub input: &'a Value,
}

pub struct Audit {
    path: PathBuf,
    pub tell: OnceLock<Tell>,
    fails: Mutex<HashMap<(String, String), u32>>,
    writer: Mutex<LogFile>,
}

impl Audit {
    pub fn new(state: &Path) -> Audit {
        Audit {
            path: state.join("audit.jsonl"),
            tell: OnceLock::new(),
            fails: Mutex::default(),
            writer: Mutex::new(LogFile { file: None, len: 0, buf: Vec::with_capacity(512) }),
        }
    }

    /// Append one line (created 600).
    fn write(&self, mut rec: Value) {
        rec["t"] = json!((crate::util::now() * 1000.0).round() / 1000.0);
        let mut g = self.writer.lock().unwrap();
        if g.file.is_some() && g.len > AUDIT_ROTATE {
            g.file = None;
            g.len = 0;
            let stamp = chrono::Local::now().format("%Y%m%d-%H%M%S");
            let _ = std::fs::rename(&self.path, self.path.with_file_name(format!("audit-{stamp}.jsonl")));
        } else if g.file.is_none() && std::fs::metadata(&self.path).is_ok_and(|m| m.len() > AUDIT_ROTATE) {
            let stamp = chrono::Local::now().format("%Y%m%d-%H%M%S");
            let _ = std::fs::rename(&self.path, self.path.with_file_name(format!("audit-{stamp}.jsonl")));
        }
        if g.file.is_none()
            && let Ok(f) = std::fs::OpenOptions::new().create(true).append(true).mode(0o600).open(&self.path)
        {
            g.len = f.metadata().map(|m| m.len()).unwrap_or(0);
            g.file = Some(f);
        }
        let LogFile { file, len, buf } = &mut *g;
        if let Some(f) = file.as_mut() {
            buf.clear();
            let _ = serde_json::to_writer(&mut *buf, &rec);
            buf.push(b'\n');
            if f.write_all(buf).is_ok() {
                *len += buf.len() as u64;
            } else {
                *file = None;
            }
            if buf.capacity() > 64 * 1024 {
                buf.shrink_to(1024);
            }
        }
    }

    /// A message one agent sent another past the dispatcher.
    pub fn message(&self, from: &str, to: &str, text: &str) {
        self.write(json!({"event": "message", "who": from, "session": to, "text": crate::util::chars(text, 2000)}));
    }

    /// A tool call the agent made.
    pub fn call(&self, c: Call) {
        self.write(json!({"event": "call", "who": c.who, "worker": c.worker, "session": c.session, "agent": c.agent,
            "id": c.id, "tool": c.tool, "input": brief(c.input)}));
    }

    /// PostToolUseFailure: the outcome goes into the audit log; repeated failures reach the dispatcher.
    pub fn failed(&self, worker: Option<&str>, inp: &Value, tool_use_id: Option<&str>) -> Value {
        let error = crate::util::chars(&crate::util::as_text(&inp["error"]), 300);
        self.write(json!({"event": "failed", "id": tool_use_id, "error": error}));
        if let (Some(w), Some(tell)) = (worker, self.tell.get()) {
            let tool = inp["tool_name"].as_str().unwrap_or("?").to_string();
            let n = {
                let mut fails = self.fails.lock().unwrap();
                if fails.len() >= 256 {
                    fails.clear();
                }
                let n = fails.entry((w.to_string(), tool.clone())).or_default();
                *n += 1;
                *n
            };
            if n == REPEATS {
                let last = crate::util::chars(&error.split_whitespace().collect::<Vec<_>>().join(" "), 200);
                tell(w, &format!("{tool} failed {n} times in a row, last: {last}"), false, None);
            }
        }
        json!({})
    }

    /// PostToolUse (shikigami only): a success ends a run of failures.
    pub fn done(&self, worker: Option<&str>, inp: &Value) -> Value {
        let tool = inp["tool_name"].as_str().unwrap_or("?").to_string();
        self.fails.lock().unwrap().remove(&(worker.unwrap_or("").to_string(), tool));
        json!({})
    }
}

/// Recent tool calls from the audit log, newest first, each marked when it failed.
/// Streams backwards in chunks from EOF within a 2 MiB window and stops as soon as `limit` calls are collected.
pub fn tail(path: &Path, limit: usize) -> Vec<Value> {
    use std::io::{Read, Seek, SeekFrom};
    if limit == 0 {
        return vec![];
    }
    let Ok(mut file) = File::open(path) else { return vec![] };
    let Ok(len) = file.metadata().map(|m| m.len()) else { return vec![] };
    if len == 0 {
        return vec![];
    }
    const WINDOW: u64 = 2 << 20;
    const CHUNK: u64 = 64 * 1024;
    let floor = len.saturating_sub(WINDOW);
    let mut end = len;
    let mut carry: Vec<u8> = Vec::new();
    let mut chunk: Vec<u8> = Vec::new();
    let mut out: Vec<Value> = Vec::with_capacity(limit.min(512));
    let mut failed: HashSet<String> = HashSet::new();

    let mut visit = |line: &[u8]| -> bool {
        let trimmed = line.trim_ascii();
        if trimmed.is_empty() {
            return true;
        }
        let is_failed = memchr::memmem::find(trimmed, b"\"failed\"").is_some();
        let is_call = memchr::memmem::find(trimmed, b"\"call\"").is_some();
        if !is_failed && !is_call {
            return true;
        }
        let Ok(mut r) = serde_json::from_slice::<Value>(trimmed) else { return true };
        match r["event"].as_str() {
            Some("failed") => {
                failed.insert(r["id"].to_string());
            }
            Some("call") => {
                if failed.contains(&r["id"].to_string()) {
                    r["failed"] = true.into();
                }
                out.push(r);
                if out.len() >= limit {
                    return false;
                }
            }
            _ => {}
        }
        true
    };

    while end > floor {
        let start = end.saturating_sub(CHUNK).max(floor);
        let take = (end - start) as usize;
        chunk.resize(take, 0);
        if file.seek(SeekFrom::Start(start)).is_err() || file.read_exact(&mut chunk).is_err() {
            break;
        }
        end = start;
        let mut slice = &chunk[..];
        if !carry.is_empty() {
            if let Some(nl) = memchr::memrchr(b'\n', slice) {
                let mut combined = Vec::with_capacity((slice.len() - (nl + 1)) + carry.len());
                combined.extend_from_slice(&slice[nl + 1..]);
                combined.extend_from_slice(&carry);
                carry.clear();
                if !visit(&combined) {
                    return out;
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
            if !visit(&slice[nl + 1..]) {
                return out;
            }
            slice = &slice[..nl];
        }
        if !slice.is_empty() {
            carry.extend_from_slice(slice);
        }
    }
    // Only process the leading carry if we reached offset 0; at floor > 0 it is a cut mid-line.
    if floor == 0 && !carry.is_empty() {
        visit(&carry);
    }
    out
}
