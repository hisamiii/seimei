//! Audit log of every tool call and peer message, with 64 MiB rotation and repeated-failure alerts.

use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

use serde_json::{Value, json};

use crate::util::{OpenOptionsExt, as_text, chars, now};

const AUDIT_ROTATE: u64 = 64 << 20;
const REPEATS: u32 = 3;

pub type Tell = Box<dyn Fn(&str, &str, bool, Option<&str>) + Send + Sync>;

fn brief(inp: &Value) -> String {
    struct Cap {
        buf: Vec<u8>,
        hit: bool,
    }
    impl Write for Cap {
        fn write(&mut self, data: &[u8]) -> std::io::Result<usize> {
            let room = (1501usize * 4).saturating_sub(self.buf.len());
            if data.len() <= room {
                self.buf.extend_from_slice(data);
                Ok(data.len())
            } else {
                self.buf.extend_from_slice(&data[..room]);
                self.hit = true;
                Err(std::io::Error::other("cap"))
            }
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    let mut w = Cap { buf: Vec::with_capacity(256), hit: false };
    let _ = serde_json::to_writer(&mut w, inp);
    let mut end = w.buf.len();
    while end > 0 && std::str::from_utf8(&w.buf[..end]).is_err() {
        end -= 1;
    }
    w.buf.truncate(end);
    let text = String::from_utf8(w.buf).unwrap_or_default();
    if !w.hit && text.chars().count() <= 1500 { text } else { format!("{}…", chars(&text, 1500)) }
}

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
    writer: Mutex<(Option<File>, u64, Vec<u8>)>,
}

impl Audit {
    pub fn new(state: &Path) -> Self {
        Self {
            path: state.join("audit.jsonl"),
            tell: OnceLock::new(),
            fails: Mutex::default(),
            writer: Mutex::new((None, 0, Vec::with_capacity(512))),
        }
    }

    fn write(&self, mut rec: Value) {
        rec["t"] = json!((now() * 1000.0).round() / 1000.0);
        let mut g = self.writer.lock().unwrap();
        let over = if g.0.is_some() {
            g.1 > AUDIT_ROTATE
        } else {
            std::fs::metadata(&self.path).is_ok_and(|m| m.len() > AUDIT_ROTATE)
        };
        if over {
            (g.0, g.1) = (None, 0);
            let stamp = chrono::Local::now().format("%Y%m%d-%H%M%S");
            let _ = std::fs::rename(&self.path, self.path.with_file_name(format!("audit-{stamp}.jsonl")));
        }
        if g.0.is_none()
            && let Ok(f) = std::fs::OpenOptions::new().create(true).append(true).mode(0o600).open(&self.path)
        {
            g.1 = f.metadata().map(|m| m.len()).unwrap_or(0);
            g.0 = Some(f);
        }
        let (file, len, buf) = &mut *g;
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

    pub fn message(&self, from: &str, to: &str, text: &str) {
        self.write(json!({"event": "message", "who": from, "session": to, "text": chars(text, 2000)}));
    }

    pub fn call(&self, c: Call) {
        self.write(json!({"event": "call", "who": c.who, "worker": c.worker, "session": c.session,
            "agent": c.agent, "id": c.id, "tool": c.tool, "input": brief(c.input)}));
    }

    pub fn failed(&self, worker: Option<&str>, inp: &Value, tool_use_id: Option<&str>) -> Value {
        let error = chars(&as_text(&inp["error"]), 300);
        self.write(json!({"event": "failed", "id": tool_use_id, "error": error}));
        if let (Some(w), Some(tell)) = (worker, self.tell.get()) {
            let tool = inp["tool_name"].as_str().unwrap_or("?").to_string();
            let n = {
                let mut fails = self.fails.lock().unwrap();
                if fails.len() >= 256 {
                    fails.clear();
                }
                let n = fails.entry((w.into(), tool.clone())).or_default();
                *n += 1;
                *n
            };
            if n == REPEATS {
                let last = chars(&error.split_whitespace().collect::<Vec<_>>().join(" "), 200);
                tell(w, &format!("{tool} failed {n} times in a row, last: {last}"), false, None);
            }
        }
        json!({})
    }

    pub fn done(&self, worker: Option<&str>, inp: &Value) -> Value {
        self.fails
            .lock()
            .unwrap()
            .remove(&(worker.unwrap_or("").into(), inp["tool_name"].as_str().unwrap_or("?").into()));
        json!({})
    }
}

pub fn tail(path: &Path, limit: usize) -> Vec<Value> {
    if limit == 0 {
        return vec![];
    }
    let Ok(mut file) = File::open(path) else { return vec![] };
    let Ok(len) = file.metadata().map(|m| m.len()) else { return vec![] };
    if len == 0 {
        return vec![];
    }
    let (mut out, mut failed) = (Vec::with_capacity(limit.min(512)), HashSet::new());
    let _ = crate::events::visit_lines_rev(&mut file, len.saturating_sub(2 << 20), len, |tr| {
        if !crate::util::has_bytes(tr, b"\"failed\"") && !crate::util::has_bytes(tr, b"\"call\"") {
            return true;
        }
        let Ok(mut r) = serde_json::from_slice::<Value>(tr) else { return true };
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
    });
    out
}
