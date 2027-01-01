//! Persistent SSE stream reader for `GET /api/stream?after=<id>`.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use futures_util::StreamExt;
use serde_json::Value;
use tokio::sync::{Notify, mpsc};
use tokio::time::{sleep, timeout};

use crate::api::SeimeiClient;
use crate::format::now_ms;
use crate::models::{
    DispatcherState, EventRecord, StreamEvent, StreamStatus, ThemeSeedRecord, WorkerInfo, quick_stream_re,
};

/// Server pings every 15s; 40s of silence marks the connection away and reconnects.
const SILENT_TIMEOUT: Duration = Duration::from_secs(40);
const MIN_RETRY: Duration = Duration::from_secs(2);
const MAX_RETRY: Duration = Duration::from_secs(60);

/// Applies `0.8..1.2x` reconnect jitter to `base` from a unit random value in `[0.0, 1.0]`.
pub fn jittered_delay(base: Duration, unit_rand: f64) -> Duration {
    let factor = 0.8 + 0.4 * unit_rand.clamp(0.0, 1.0);
    Duration::from_secs_f64((base.as_secs_f64() * factor).max(0.05))
}

fn next_unit_rand() -> f64 {
    static STATE: AtomicU64 = AtomicU64::new(0);
    let seed = now_ms() ^ 0x9e37_79b9_7f4a_7c15;
    let mut x = STATE.fetch_add(0x9e37_79b9_7f4a_7c15, Ordering::Relaxed).wrapping_add(seed);
    // SplitMix64 mixing for independent jitter across concurrent reconnects.
    x = (x ^ (x >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    x = (x ^ (x >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    x ^= x >> 31;
    ((x >> 11) as f64) / ((1u64 << 53) as f64)
}

/// Buffers raw SSE stream bytes and decodes UTF-8 only on complete `\n`-delimited lines.
/// Splitting raw bytes before UTF-8 decoding prevents corruption when a multi-byte sequence spans TCP chunks.
#[derive(Default)]
pub struct SseLineDecoder {
    buf: Vec<u8>,
    cursor: usize,
}

impl SseLineDecoder {
    pub fn push(&mut self, chunk: &[u8]) -> Vec<String> {
        self.buf.extend_from_slice(chunk);
        let mut lines = Vec::new();
        while let Some(rel) = self.buf[self.cursor..].iter().position(|&b| b == b'\n') {
            let end = self.cursor + rel;
            let raw = self.buf[self.cursor..end].strip_suffix(b"\r").unwrap_or(&self.buf[self.cursor..end]);
            lines.push(String::from_utf8_lossy(raw).into_owned());
            self.cursor = end + 1;
        }
        if self.cursor == self.buf.len() {
            self.buf.clear();
            self.cursor = 0;
        } else if self.cursor >= 4096 {
            self.buf.drain(..self.cursor);
            self.cursor = 0;
        }
        lines
    }
}

fn decode_list<T: serde::de::DeserializeOwned>(v: &Value) -> Vec<T> {
    v["list"].as_array().map(|arr| arr.iter().filter_map(|x| T::deserialize(x).ok()).collect()).unwrap_or_default()
}

/// Parses one JSON payload from an SSE `data:` frame into a `StreamEvent`.
pub fn parse_sse_payload(payload: &str) -> Option<StreamEvent> {
    let v: Value = serde_json::from_str(payload).ok()?;
    let ty = v["type"].as_str().unwrap_or("");
    if ty == "ping" {
        return None;
    }
    if v["id"].as_u64().is_some_and(|id| id > 0) {
        return EventRecord::from_value(v).map(StreamEvent::Stored);
    }
    match ty {
        "state" => serde_json::from_value::<DispatcherState>(v).ok().map(StreamEvent::State),
        "delta" => {
            let stream = v["stream"].as_str().unwrap_or("main").to_string();
            let re = v["re"]
                .as_u64()
                .or_else(|| v["re"].as_str().and_then(|s| s.parse().ok()))
                .or_else(|| quick_stream_re(&stream));
            Some(StreamEvent::Delta {
                text: v["text"].as_str().unwrap_or_default().to_string(),
                lane: v["lane"].as_str().map(String::from),
                stream,
                re,
            })
        }
        "workers" => {
            // Decode item-by-item so one unexpected entry never discards the whole list.
            let list: Vec<WorkerInfo> = decode_list(&v);
            let total = v["total"].as_u64().map(|n| n as usize).unwrap_or(list.len());
            Some(StreamEvent::Workers { list, total })
        }
        "w" => Some(StreamEvent::WorkerEvent(v)),
        "w_delta" => Some(StreamEvent::WorkerDelta {
            worker: v["worker"].as_str().unwrap_or_default().to_string(),
            text: v["text"].as_str().unwrap_or_default().to_string(),
        }),
        "s" => Some(StreamEvent::SessionEvent(v)),
        "sessions" => Some(StreamEvent::Sessions(decode_list(&v))),
        "threads" => Some(StreamEvent::Threads(v)),
        "tasks" => Some(StreamEvent::Tasks(v)),
        "usage" => Some(StreamEvent::Usage(v)),
        "theme" => serde_json::from_value::<ThemeSeedRecord>(v).ok().map(StreamEvent::Theme),
        "notify" => Some(StreamEvent::Notify {
            title: v["title"].as_str().unwrap_or_default().to_string(),
            body: v["body"].as_str().unwrap_or_default().to_string(),
        }),
        "reset" => Some(StreamEvent::Reset),
        _ => None,
    }
}

/// Runs the reconnecting SSE loop with `wake` support and a shared `last_error` slot for `421`/`403` diagnostics.
pub async fn run_stream_full(
    client: SeimeiClient,
    last_id: Arc<AtomicU64>,
    tx: mpsc::UnboundedSender<StreamEvent>,
    wake: Arc<Notify>,
    last_error: Option<Arc<Mutex<Option<String>>>>,
) {
    let http = reqwest::Client::builder()
        .user_agent(crate::device::AGENT)
        .connect_timeout(Duration::from_secs(15))
        .build()
        .expect("sse reqwest client builds");

    let mut retry = MIN_RETRY;
    let mut away_since: Option<u64> = None;
    let mut away_announced = false;
    let mut retried_401 = false;
    let mut reported_error: Option<String> = None;

    let set_error = |slot: &Option<Arc<Mutex<Option<String>>>>, val: Option<String>| {
        if let Some(m) = slot {
            *m.lock().unwrap() = val;
        }
    };

    loop {
        if tx.is_closed() {
            return;
        }
        let after = last_id.load(Ordering::Acquire);
        let url = client.url(&format!("api/stream?after={after}"));
        let hdr = match client.auth().auth_header().await {
            Ok(h) => h,
            Err(crate::device::Error::Unpaired) => {
                let _ = tx.send(StreamEvent::Status(StreamStatus::Unauthorized));
                return;
            }
            Err(_) => {
                let since = *away_since.get_or_insert_with(now_ms);
                if !away_announced {
                    away_announced = true;
                    let _ = tx.send(StreamEvent::Status(StreamStatus::Away { since_ms: since }));
                }
                wait_or_wake(jittered_delay(retry, next_unit_rand()), &wake, &mut retry).await;
                continue;
            }
        };

        let mut req = http.get(&url).header("Accept", "text/event-stream");
        if after > 0 {
            req = req.header("Last-Event-ID", after.to_string());
        }
        if let Some((k, v)) = &hdr {
            req = req.header(*k, v);
        }

        let mut fatal_wait = false;
        match req.send().await {
            Ok(resp) if resp.status().is_success() => {
                retry = MIN_RETRY;
                away_since = None;
                away_announced = false;
                retried_401 = false;
                reported_error = None;
                set_error(&last_error, None);
                let _ = tx.send(StreamEvent::Status(StreamStatus::Online));
                let mut stream = resp.bytes_stream();
                let mut decoder = SseLineDecoder::default();
                while let Ok(Some(Ok(chunk))) = timeout(SILENT_TIMEOUT, stream.next()).await {
                    for line in decoder.push(&chunk) {
                        if let Some(id_raw) = line.strip_prefix("id:") {
                            if let Ok(n) = id_raw.trim().parse::<u64>() {
                                if n == 0 {
                                    last_id.store(0, Ordering::Release);
                                } else {
                                    last_id.fetch_max(n, Ordering::AcqRel);
                                }
                            }
                            continue;
                        }
                        if let Some(rest) = line.strip_prefix("data:") {
                            let payload = rest.trim();
                            if let Some(ev) = parse_sse_payload(payload) {
                                match &ev {
                                    StreamEvent::Stored(rec) => {
                                        last_id.fetch_max(rec.id, Ordering::AcqRel);
                                    }
                                    StreamEvent::Reset => {
                                        last_id.store(0, Ordering::Release);
                                    }
                                    _ => {}
                                }
                                if tx.send(ev).is_err() {
                                    return;
                                }
                            }
                        }
                    }
                }
            }
            Ok(resp) if resp.status().as_u16() == 401 => {
                client.auth().on_unauthorized(hdr.as_ref().map(|(_, v)| v.as_str())).await;
                if !matches!(client.auth(), crate::auth::AuthMode::Device(_)) {
                    let _ = tx.send(StreamEvent::Status(StreamStatus::Unauthorized));
                    return;
                }
                // Retry immediately once after refreshing an expired device token.
                if !retried_401 {
                    retried_401 = true;
                    continue;
                }
            }
            Ok(resp) if matches!(resp.status().as_u16(), 403 | 421) => {
                let code = resp.status().as_u16();
                let body = resp.bytes().await.unwrap_or_default();
                let msg = if code == 421 {
                    crate::api::ApiError::WrongHost.to_string()
                } else {
                    serde_json::from_slice::<Value>(&body)
                        .ok()
                        .and_then(|v| v["error"].as_str().map(String::from))
                        .filter(|s| !s.is_empty())
                        .unwrap_or_else(|| "Access denied (HTTP 403).".into())
                };
                set_error(&last_error, Some(msg.clone()));
                if reported_error.as_deref() != Some(msg.as_str()) {
                    reported_error = Some(msg.clone());
                    let _ = tx.send(StreamEvent::Notify { title: "Connection error".into(), body: msg });
                }
                fatal_wait = true;
            }
            _ => {}
        }

        let since = *away_since.get_or_insert_with(now_ms);
        if !away_announced {
            away_announced = true;
            let _ = tx.send(StreamEvent::Status(StreamStatus::Away { since_ms: since }));
        }
        let delay = if fatal_wait { MAX_RETRY } else { jittered_delay(retry, next_unit_rand()) };
        wait_or_wake(delay, &wake, &mut retry).await;
    }
}

async fn wait_or_wake(delay: Duration, wake: &Notify, retry: &mut Duration) {
    tokio::select! {
        _ = sleep(delay) => {
            *retry = (*retry * 2).min(MAX_RETRY);
        }
        _ = wake.notified() => {
            *retry = MIN_RETRY;
        }
    }
}

#[cfg(test)]
mod tests {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    use super::*;
    use crate::auth::AuthMode;
    use crate::models::is_quick_stream;

    #[test]
    fn parses_sse_variants() {
        assert!(parse_sse_payload(r#"{"type":"ping"}"#).is_none());
        let stored = parse_sse_payload(r#"{"id":42,"type":"assistant","text":"hi","t":1000}"#).unwrap();
        assert!(matches!(stored, StreamEvent::Stored(r) if r.id == 42 && r.text.as_deref() == Some("hi")));
        let delta = parse_sse_payload(r#"{"type":"delta","text":"hel","stream":"main","lane":"c"}"#).unwrap();
        assert!(matches!(
            delta,
            StreamEvent::Delta { text, stream, lane, re }
                if text == "hel" && stream == "main" && lane.as_deref() == Some("c") && re.is_none()
        ));
        let state = parse_sse_payload(r#"{"type":"state","connected":true,"busy":true}"#).unwrap();
        assert!(matches!(state, StreamEvent::State(s) if s.connected && s.busy));
        let wdelta = parse_sse_payload(r#"{"type":"w_delta","worker":"abc","text":"tok"}"#).unwrap();
        assert!(matches!(wdelta, StreamEvent::WorkerDelta { worker, text } if worker == "abc" && text == "tok"));
    }

    #[test]
    fn parses_quick_stream_delta_with_re_and_lane() {
        let q = parse_sse_payload(r#"{"type":"delta","text":"fast","stream":"q:42","lane":"c"}"#).unwrap();
        match q {
            StreamEvent::Delta { text, lane, stream, re } => {
                assert_eq!(text, "fast");
                assert_eq!(lane.as_deref(), Some("c"));
                assert_eq!(stream, "q:42");
                assert!(is_quick_stream(&stream));
                assert_eq!(re, Some(42));
            }
            other => panic!("expected Delta, got {other:?}"),
        }

        let explicit_re =
            parse_sse_payload(r#"{"type":"delta","text":"traj","stream":"q:99","lane":"t","re":77}"#).unwrap();
        assert!(matches!(
            explicit_re,
            StreamEvent::Delta { lane, stream, re, .. }
                if lane.as_deref() == Some("t") && stream == "q:99" && re == Some(77)
        ));
    }

    #[test]
    fn sse_line_decoder_reassembles_split_multibyte_utf8() {
        let frame = "data: {\"type\":\"delta\",\"text\":\"日本語 🎉 café\",\"stream\":\"main\"}\r\n\n";
        let bytes = frame.as_bytes();
        let mut decoder = SseLineDecoder::default();
        let mut lines = Vec::new();
        // Feed one byte at a time so every multi-byte UTF-8 sequence is split across chunks.
        for b in bytes {
            lines.extend(decoder.push(std::slice::from_ref(b)));
        }
        assert_eq!(lines.len(), 2);
        let payload = lines[0].strip_prefix("data:").unwrap().trim();
        let ev = parse_sse_payload(payload).expect("utf8 json decodes cleanly");
        assert!(matches!(ev, StreamEvent::Delta { text, .. } if text == "日本語 🎉 café"));
    }

    #[test]
    fn workers_and_sessions_decode_item_by_item() {
        let w =
            parse_sse_payload(r#"{"type":"workers","total":2,"list":[{"id":"w1","name":"ok"},{"bad":true}]}"#).unwrap();
        assert!(matches!(w, StreamEvent::Workers { list, total } if list.len() == 1 && total == 2));

        let s =
            parse_sse_payload(r#"{"type":"sessions","list":[{"pid":42,"name":"ok","updated":null},{"pid":"bad"}]}"#)
                .unwrap();
        assert!(matches!(s, StreamEvent::Sessions(list) if list.len() == 1 && list[0].pid == 42));
    }

    #[test]
    fn jitter_stays_within_0_8_to_1_2x() {
        let base = Duration::from_secs(10);
        assert_eq!(jittered_delay(base, 0.0), Duration::from_secs(8));
        assert_eq!(jittered_delay(base, 0.5), Duration::from_secs(10));
        assert_eq!(jittered_delay(base, 1.0), Duration::from_secs(12));
    }

    #[tokio::test]
    async fn stream_sends_last_event_id_records_421_and_wakes_immediately() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();

        let srv = tokio::spawn(async move {
            // Request 1: return 421 Misdirected Request.
            let (mut s1, _) = listener.accept().await.unwrap();
            let mut buf = vec![0u8; 4096];
            let n1 = s1.read(&mut buf).await.unwrap_or(0);
            let req1 = String::from_utf8_lossy(&buf[..n1]).into_owned();
            let _ = s1
                .write_all(b"HTTP/1.1 421 Misdirected Request\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
                .await;
            drop(s1);

            // Request 2 (after manual wake): succeed with one SSE event.
            let (mut s2, _) = listener.accept().await.unwrap();
            let n2 = s2.read(&mut buf).await.unwrap_or(0);
            let req2 = String::from_utf8_lossy(&buf[..n2]).into_owned();
            let body = "id: 77\ndata: {\"id\":77,\"type\":\"assistant\",\"text\":\"ok\",\"t\":10}\n\n";
            let resp = format!("HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n{body}");
            let _ = s2.write_all(resp.as_bytes()).await;
            drop(s2);
            (req1, req2)
        });

        let client = SeimeiClient::new(format!("http://{addr}"), AuthMode::none());
        let last_id = Arc::new(AtomicU64::new(42));
        let (tx, mut rx) = mpsc::unbounded_channel();
        let wake = Arc::new(Notify::new());
        let last_err = Arc::new(Mutex::new(None));

        let task = tokio::spawn(run_stream_full(client, last_id.clone(), tx, wake.clone(), Some(last_err.clone())));

        // Expect Notify error then Away from the 421 response.
        let ev1 = timeout(Duration::from_secs(2), rx.recv()).await.unwrap().unwrap();
        assert!(matches!(ev1, StreamEvent::Notify { .. }));
        let ev2 = timeout(Duration::from_secs(2), rx.recv()).await.unwrap().unwrap();
        assert!(matches!(ev2, StreamEvent::Status(StreamStatus::Away { .. })));
        assert_eq!(last_err.lock().unwrap().as_deref(), Some("The server's config names another origin."));

        // Waking breaks out of the 60s backoff immediately.
        wake.notify_one();
        let ev3 = timeout(Duration::from_secs(2), rx.recv()).await.unwrap().unwrap();
        assert!(matches!(ev3, StreamEvent::Status(StreamStatus::Online)));
        assert_eq!(*last_err.lock().unwrap(), None);
        let ev4 = timeout(Duration::from_secs(2), rx.recv()).await.unwrap().unwrap();
        assert!(matches!(ev4, StreamEvent::Stored(r) if r.id == 77));
        assert_eq!(last_id.load(Ordering::SeqCst), 77);

        drop(rx);
        task.abort();
        let (req1, req2) = srv.await.unwrap();
        assert!(req1.starts_with("GET /api/stream?after=42 HTTP/1.1"), "req1: {req1}");
        assert!(req1.to_ascii_lowercase().contains("last-event-id: 42\r\n"), "req1: {req1}");
        assert!(req2.starts_with("GET /api/stream?after=42 HTTP/1.1"), "req2: {req2}");
    }

    #[test]
    fn parses_reset_event() {
        let ev = parse_sse_payload(r#"{"type":"reset"}"#).unwrap();
        assert!(matches!(ev, StreamEvent::Reset));
        // Ping still returns None.
        assert!(parse_sse_payload(r#"{"type":"ping"}"#).is_none());
    }
}
