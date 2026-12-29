//! Shared stdio JSON-line reader and JSON-RPC 2.0 request/inflight state for ACP, Codex, and Claude Code clients.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::process::ChildStdout;
use tokio::sync::{mpsc, oneshot};
use tokio::task::AbortHandle;

use crate::acp::Error;

pub(crate) enum Line {
    Data,
    TooLong(usize),
    Eof,
}

pub(crate) enum Frame<'a> {
    Json(Value, &'a str),
    Unreadable(String, String),
    TooLong(usize),
}

/// One line into `buf`, without its size growing past `max`: a longer line is consumed and reported.
pub(crate) async fn read_line(r: &mut BufReader<ChildStdout>, buf: &mut Vec<u8>, max: usize) -> std::io::Result<Line> {
    buf.clear();
    let mut seen = 0usize;
    loop {
        let avail = r.fill_buf().await?;
        if avail.is_empty() {
            return Ok(match seen {
                0 => Line::Eof,
                n if n > max => Line::TooLong(n),
                _ => Line::Data,
            });
        }
        let (n, done) = match avail.iter().position(|&b| b == b'\n') {
            Some(i) => (i + 1, true),
            None => (avail.len(), false),
        };
        seen += n;
        if seen <= max {
            buf.extend_from_slice(&avail[..n]);
        } else {
            buf.clear();
        }
        r.consume(n);
        if done {
            return Ok(if seen > max { Line::TooLong(seen) } else { Line::Data });
        }
    }
}

/// Read newline-delimited JSON objects from `stdout` until EOF, trimming idle buffer growth above 256 KiB.
pub(crate) async fn read_json_lines(stdout: ChildStdout, max_line: usize, mut on_frame: impl FnMut(Frame<'_>)) {
    let mut r = BufReader::with_capacity(1 << 16, stdout);
    let mut buf = Vec::new();
    loop {
        match read_line(&mut r, &mut buf, max_line).await {
            Ok(Line::Eof) | Err(_) => break,
            Ok(Line::TooLong(n)) => on_frame(Frame::TooLong(n)),
            Ok(Line::Data) => {
                let text = String::from_utf8_lossy(&buf);
                let t = text.trim();
                if !t.is_empty() {
                    match serde_json::from_str::<Value>(t) {
                        Ok(v) => on_frame(Frame::Json(v, t)),
                        Err(e) => on_frame(Frame::Unreadable(e.to_string(), t.to_string())),
                    }
                }
            }
        }
        if buf.capacity() > 256 * 1024 {
            buf = Vec::new();
        }
    }
}

pub(crate) enum Waiter {
    Once(oneshot::Sender<Result<Value, String>>),
    /// A Codex turn (`turn/start`).
    Turn,
    /// An ACP `session/prompt`.
    Prompt,
}

/// JSON-RPC 2.0 transport state shared between a single-process [`crate::acp::Client`] and its reader task.
pub(crate) struct Rpc {
    out: mpsc::UnboundedSender<String>,
    pub(crate) pending: Mutex<HashMap<u64, Waiter>>,
    /// Open requests from the agent: request key -> (JSON-RPC id, abort handle, cancel result).
    pub(crate) inflight: Mutex<HashMap<String, (Value, AbortHandle, Value)>>,
    next: AtomicU64,
}

impl Rpc {
    pub(crate) fn new(out: mpsc::UnboundedSender<String>) -> Arc<Self> {
        Arc::new(Self { out, pending: Mutex::default(), inflight: Mutex::default(), next: AtomicU64::new(0) })
    }

    pub(crate) fn send(&self, msg: Value) -> Result<(), Error> {
        self.out.send(msg.to_string()).map_err(|_| Error::Closed)
    }

    pub(crate) fn id(&self) -> u64 {
        self.next.fetch_add(1, Ordering::Relaxed) + 1
    }

    pub(crate) async fn request(&self, method: &str, params: Value, timeout: Duration) -> Result<Value, Error> {
        let n = self.id();
        let (tx, rx) = oneshot::channel();
        self.pending.lock().unwrap().insert(n, Waiter::Once(tx));
        if self.send(json!({"jsonrpc": "2.0", "id": n, "method": method, "params": params})).is_err() {
            self.pending.lock().unwrap().remove(&n);
            return Err(Error::Closed);
        }
        match tokio::time::timeout(timeout, rx).await {
            Ok(Ok(Ok(v))) => Ok(v),
            Ok(Ok(Err(e))) => Err(Error::Refused(e)),
            Ok(Err(_)) => Err(Error::Closed),
            Err(_) => {
                self.pending.lock().unwrap().remove(&n);
                Err(Error::Timeout(method.into()))
            }
        }
    }

    pub(crate) fn cancel_inflight(&self) {
        let open: Vec<_> = self.inflight.lock().unwrap().drain().map(|(_, v)| v).collect();
        for (id, task, answer) in open {
            task.abort();
            let _ = self.send(json!({"jsonrpc": "2.0", "id": id, "result": answer}));
        }
    }

    pub(crate) fn abort_inflight(&self) {
        for (_, (_, task, _)) in self.inflight.lock().unwrap().drain() {
            task.abort();
        }
    }

    #[cfg(test)]
    pub(crate) fn detached() -> (Arc<Self>, mpsc::UnboundedReceiver<String>) {
        let (out, rx) = mpsc::unbounded_channel();
        (Self::new(out), rx)
    }
}

pub(crate) fn s(v: &Value) -> String {
    v.as_str().unwrap_or("").to_string()
}

pub(crate) fn error_text(e: &Value) -> String {
    let m = e["message"].as_str().unwrap_or("unknown error");
    match e.get("data").filter(|d| !d.is_null()) {
        Some(d) => format!("{m} ({})", d.as_str().map_or_else(|| d.to_string(), String::from)),
        None => m.to_string(),
    }
}

pub(crate) fn response_result(v: &Value) -> Result<Value, String> {
    match v.get("error").filter(|e| !e.is_null()) {
        Some(e) => Err(error_text(e)),
        None => Ok(v.get("result").cloned().unwrap_or(Value::Null)),
    }
}
