//! The watch's adb relay (docs/watch-adb.md): `adb connect 127.0.0.1:5590` reaches the watch's adbd over `/api/adb/ws`.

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
    let sent =
        app.push.to(&auth.marked(MARK), json!({"kind": "adb", "tag": "adb", "id": id.to_string()}), ANSWER.as_secs());
    if sent == 0 {
        app.adb.take(id);
        return eprintln!("seimei: adb relay: no watch with the relay can get a push");
    }
    let sock = tokio::time::timeout(ANSWER, rx).await;
    app.adb.take(id);
    let Ok(Ok(sock)) = sock else {
        return eprintln!("seimei: adb relay: no watch answered in {} s", ANSWER.as_secs());
    };
    eprintln!("seimei: adb relay: the watch connected");
    let end = pipe(tcp, sock, IDLE, app.shutdown_rx()).await;
    eprintln!("seimei: adb relay: closed ({end})");
    if end == "idle" {
        let _ = tokio::process::Command::new("adb")
            .args(["disconnect", &format!("127.0.0.1:{port}")])
            .kill_on_drop(true)
            .output()
            .await;
    }
}

async fn pipe(
    tcp: TcpStream,
    mut sock: WebSocket,
    idle: Duration,
    mut shut: tokio::sync::watch::Receiver<bool>,
) -> String {
    let (mut rd, mut wr) = tcp.into_split();
    let (mut buf, mut last) = (vec![0u8; 64 * 1024], Instant::now());
    let end = loop {
        tokio::select! {
            _ = crate::wait_shutdown(&mut shut) => break "shutdown".into(),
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
                Some(Ok(Message::Close(Some(f)))) if !f.reason.is_empty() => return f.reason.to_string(),
                Some(Ok(Message::Close(_))) | None | Some(Err(_)) => return "closed".into(),
                Some(Ok(_)) => {}
            },
            _ = tokio::time::sleep_until(last + idle) => break "idle".into(),
        }
    };
    let _ = sock.send(Message::Close(None)).await;
    end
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

#[cfg(test)]
mod tests {
    use super::*;
    use futures_util::{SinkExt, StreamExt};
    use tokio_tungstenite::tungstenite::Message as T;

    type WsClient = tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<TcpStream>>;

    async fn setup_pipe(
        idle: Duration,
    ) -> (Arc<Relay>, u64, TcpStream, WsClient, tokio::sync::watch::Sender<bool>, tokio::task::JoinHandle<String>) {
        let relay = Arc::new(Relay::default());
        let r = relay.clone();
        let router = axum::Router::new().route(
            "/ws",
            axum::routing::get(move |Query(q): Query<HashMap<String, String>>, ws: WebSocketUpgrade| async move {
                let tx = r.take(q["id"].parse().unwrap()).unwrap();
                ws.on_upgrade(move |s| async move {
                    let _ = tx.send(s);
                })
            }),
        );
        let web = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let web_addr = web.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(web, router).await.unwrap() });
        let adb = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let client = TcpStream::connect(adb.local_addr().unwrap()).await.unwrap();
        let (tcp, _) = adb.accept().await.unwrap();
        let (id, rx) = relay.open();
        let (watch, _) = tokio_tungstenite::connect_async(format!("ws://{web_addr}/ws?id={id}")).await.unwrap();
        let (shut_tx, shut_rx) = tokio::sync::watch::channel(false);
        let piped = tokio::spawn(pipe(tcp, rx.await.unwrap(), idle, shut_rx));
        (relay, id, client, watch, shut_tx, piped)
    }

    #[tokio::test]
    async fn pipes_both_ways_and_closes_when_idle() {
        let (relay, id, mut client, mut watch, _shut, piped) = setup_pipe(Duration::from_millis(300)).await;
        client.write_all(b"CNXN").await.unwrap();
        let got = watch.next().await.unwrap().unwrap();
        assert_eq!(got.into_data().as_ref(), b"CNXN");
        watch.send(T::Binary(b"AUTH".to_vec().into())).await.unwrap();
        let mut back = [0u8; 4];
        client.read_exact(&mut back).await.unwrap();
        assert_eq!(&back, b"AUTH");
        watch.send(T::Ping(vec![].into())).await.unwrap();
        assert_eq!(piped.await.unwrap(), "idle");
        assert_eq!(client.read(&mut back).await.unwrap(), 0);
        assert!(relay.take(id).is_none());
    }

    #[tokio::test]
    async fn the_watch_says_why_it_closed() {
        let (_relay, _id, _client, mut watch, _shut, piped) = setup_pipe(IDLE).await;
        let reason = "adbd is not listening on 5555";
        let frame = tokio_tungstenite::tungstenite::protocol::CloseFrame { code: 1011.into(), reason: reason.into() };
        watch.send(T::Close(Some(frame))).await.unwrap();
        assert_eq!(piped.await.unwrap(), reason);
    }

    #[tokio::test]
    async fn pipe_exits_promptly_on_shutdown_signal() {
        let (_relay, _id, _client, _watch, shut_tx, piped) = setup_pipe(IDLE).await;
        let _ = shut_tx.send(true);
        assert_eq!(piped.await.unwrap(), "shutdown");
    }
}
