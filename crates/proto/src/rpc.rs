//! Shared stdio JSON-line reader and JSON-RPC 2.0 request/inflight state for agent clients.

use std::collections::HashMap;
use std::future::Future;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncRead, BufReader};
use tokio::process::ChildStdout;
use tokio::sync::{mpsc, oneshot};
use tokio::task::AbortHandle;

use crate::acp::Error;

pub(crate) const MAX_LINE: usize = 16 << 20;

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

/// One line into `buf`, without its size growing past `max`: a longer line is drained and reported.
pub(crate) async fn read_line<R: AsyncRead + Unpin>(
    r: &mut BufReader<R>,
    buf: &mut Vec<u8>,
    max: usize,
) -> std::io::Result<Line> {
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
    Turn,
    Prompt,
}

/// JSON-RPC 2.0 transport state shared between a single-process agent client and its reader task.
pub(crate) struct Rpc {
    out: mpsc::UnboundedSender<String>,
    pub(crate) pending: Mutex<HashMap<u64, Waiter>>,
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

    pub(crate) fn call_raw(&self, id: u64, method: &str, params: Value) -> Result<(), Error> {
        self.send(json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}))
    }

    pub(crate) fn notify(&self, method: &str, params: Option<Value>) -> Result<(), Error> {
        match params {
            Some(p) => self.send(json!({"jsonrpc": "2.0", "method": method, "params": p})),
            None => self.send(json!({"jsonrpc": "2.0", "method": method})),
        }
    }

    pub(crate) fn reply(&self, id: Value, result: Value) -> Result<(), Error> {
        self.send(json!({"jsonrpc": "2.0", "id": id, "result": result}))
    }

    pub(crate) fn reply_err(&self, id: Value, code: i64, msg: impl Into<String>) -> Result<(), Error> {
        self.send(json!({"jsonrpc": "2.0", "id": id, "error": {"code": code, "message": msg.into()}}))
    }

    pub(crate) async fn request(&self, method: &str, params: Value, timeout: Duration) -> Result<Value, Error> {
        let n = self.id();
        let (tx, rx) = oneshot::channel();
        self.pending.lock().unwrap().insert(n, Waiter::Once(tx));
        if self.call_raw(n, method, params).is_err() {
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

    /// Spawn a task to answer an agent request; holds the lock across insert so cancellation never races.
    pub(crate) fn spawn_inflight<F>(self: &Arc<Self>, id: Value, cancel_result: Value, fut: F)
    where
        F: Future<Output = Value> + Send + 'static,
    {
        let key = id.to_string();
        let (rpc, id2, key2) = (self.clone(), id.clone(), key.clone());
        let mut inflight = self.inflight.lock().unwrap();
        let task = tokio::spawn(async move {
            let result = fut.await;
            if rpc.inflight.lock().unwrap().remove(&key2).is_some() {
                let _ = rpc.reply(id2, result);
            }
        });
        inflight.insert(key, (id, task.abort_handle(), cancel_result));
    }

    pub(crate) fn cancel_inflight(&self) {
        let open: Vec<_> = self.inflight.lock().unwrap().drain().map(|(_, v)| v).collect();
        for (id, task, answer) in open {
            task.abort();
            let _ = self.reply(id, answer);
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

pub(crate) fn short(s: &str, max: usize) -> String {
    let mut end = s.len().min(max);
    while !s.is_char_boundary(end) {
        end -= 1;
    }
    s[..end].to_string()
}

pub(crate) fn response_result(v: &Value) -> Result<Value, String> {
    match v.get("error").filter(|e| !e.is_null()) {
        Some(e) => {
            let m = e["message"].as_str().unwrap_or("unknown error");
            Err(match e.get("data").filter(|d| !d.is_null()) {
                Some(d) => format!("{m} ({})", d.as_str().map_or_else(|| d.to_string(), String::from)),
                None => m.to_string(),
            })
        }
        None => Ok(v.get("result").cloned().unwrap_or(Value::Null)),
    }
}
