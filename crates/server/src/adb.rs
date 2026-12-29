//! Watch adb relay: `adb connect 127.0.0.1:5590` tunnels to the watch's adbd over `/api/adb/ws`.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade, rejection::WebSocketUpgradeRejection};
use axum::extract::{Query, State};
use axum::http::StatusCode;
use axum::response::IntoResponse;
use serde_json::json;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::oneshot;
use tokio::time::Instant;

use crate::{ApiError, ApiResult, App, PhoneDevice, QueryExt, ok_true};

const ANSWER: Duration = Duration::from_secs(30);
const IDLE: Duration = Duration::from_secs(600);
const MARK: &str = "adb";

#[derive(Default)]
pub struct Relay {
    next: AtomicU64,
    waiting: Mutex<HashMap<u64, oneshot::Sender<WebSocket>>>,
}

impl Relay {
    fn open(&self) -> (u64, oneshot::Receiver<WebSocket>) {
        let id = self.next.fetch_add(1, Ordering::Relaxed) + 1;
        let (tx, rx) = oneshot::channel();
        self.waiting.lock().unwrap().insert(id, tx);
        (id, rx)
    }
    fn take(&self, id: u64) -> Option<oneshot::Sender<WebSocket>> {
        self.waiting.lock().unwrap().remove(&id)
    }
    pub(crate) fn close_waiting(&self) {
        self.waiting.lock().unwrap().clear();
    }
}

pub async fn listen(app: Arc<App>, port: u16) {
    let Ok(l) = TcpListener::bind(("127.0.0.1", port)).await else {
        return eprintln!("seimei: adb relay: port {port}: bind failed");
    };
    while let Ok((tcp, _)) = l.accept().await {
        tokio::spawn(serve(app.clone(), tcp, port));
    }
}

async fn serve(app: Arc<App>, tcp: TcpStream, port: u16) {
    let Some(auth) = app.auth.clone() else { return };
    let (id, rx) = app.adb.open();
    if app.push.to(&auth.marked(MARK), json!({"kind": "adb", "tag": "adb", "id": id.to_string()}), ANSWER.as_secs())
        == 0
    {
        app.adb.take(id);
        return eprintln!("seimei: adb relay: no watch with the relay can get a push");
    }
    let sock = tokio::time::timeout(ANSWER, rx).await;
    app.adb.take(id);
    let Ok(Ok(mut sock)) = sock else {
        return eprintln!("seimei: adb relay: no watch answered in {} s", ANSWER.as_secs());
    };
    eprintln!("seimei: adb relay: the watch connected");
    let (mut rd, mut wr) = tcp.into_split();
    let (mut buf, mut last, mut shut) = (vec![0u8; 64 * 1024], Instant::now(), app.shutdown_rx());
    let end = loop {
        tokio::select! {
            _ = crate::wait_shutdown(&mut shut) => break "shutdown".to_string(),
            n = rd.read(&mut buf) => match n {
                Ok(n) if n > 0 => {
                    last = Instant::now();
                    if sock.send(Message::Binary(buf[..n].to_vec().into())).await.is_err() { break "closed".into(); }
                }
                _ => break "closed".into(),
            },
            m = sock.recv() => match m {
                Some(Ok(Message::Binary(b))) => {
                    last = Instant::now();
                    if wr.write_all(&b).await.is_err() { break "closed".into(); }
                }
                Some(Ok(Message::Close(Some(f)))) if !f.reason.is_empty() => break f.reason.to_string(),
                Some(Ok(Message::Close(_))) | None | Some(Err(_)) => break "closed".into(),
                Some(Ok(_)) => {}
            },
            _ = tokio::time::sleep_until(last + IDLE) => break "idle".into(),
        }
    };
    let _ = sock.send(Message::Close(None)).await;
    eprintln!("seimei: adb relay: closed ({end})");
    if end == "idle" {
        let _ = tokio::process::Command::new("adb")
            .args(["disconnect", &format!("127.0.0.1:{port}")])
            .kill_on_drop(true)
            .output()
            .await;
    }
}

pub(crate) async fn ready(State(app): State<Arc<App>>, PhoneDevice(dev): PhoneDevice) -> ApiResult {
    app.auth.as_ref().unwrap().mark(&dev, MARK);
    ok_true()
}

pub(crate) async fn ws(
    State(app): State<Arc<App>>,
    PhoneDevice(dev): PhoneDevice,
    Query(q): Query<HashMap<String, String>>,
    ws: Result<WebSocketUpgrade, WebSocketUpgradeRejection>,
) -> ApiResult {
    if !app.auth.as_ref().is_some_and(|a| a.marked(MARK).contains(&dev)) {
        return Err(ApiError::forbidden("only the watch app relays adb"));
    }
    let tx = q
        .q_u64("id")
        .and_then(|id| app.adb.take(id))
        .ok_or_else(|| ApiError::status(StatusCode::GONE, "that connection is over"))?;
    let ws = ws.map_err(|e| ApiError::Raw(Box::new(e.into_response())))?;
    Ok(ws.on_upgrade(move |sock| async move {
        let _ = tx.send(sock);
    }))
}
