//! Push integration tests: ntfy delivery, dedup, deep links, PC-turn suppression, and anonymous presence.

use std::collections::HashSet;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::Router;
use axum::http::{HeaderMap, StatusCode};
use axum::routing::post;
use seimei_core::dispatcher;
use seimei_core::events::EventLog;
use seimei_core::plugins::Plugins;
use seimei_core::push::{Fcm, Ntfy, NtfyConfig, Push, WebPush};
use seimei_server::{App, Setup, router};
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

const ORIGIN: &str = "https://seimei.example.test";
const HOST: &str = "seimei.example.test";

#[derive(Default)]
struct Fake {
    ntfy: Mutex<Vec<(String, HeaderMap, String)>>,
}

async fn ntfy_route(
    axum::extract::State(f): axum::extract::State<Arc<Fake>>,
    axum::extract::Path(topic): axum::extract::Path<String>,
    headers: HeaderMap,
    body: String,
) -> StatusCode {
    f.ntfy.lock().unwrap().push((topic, headers, body));
    StatusCode::OK
}

async fn fake_ntfy() -> (Arc<Fake>, SocketAddr) {
    let f = Arc::new(Fake::default());
    let app = Router::new().route("/ntfy/{topic}", post(ntfy_route)).with_state(f.clone());
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = l.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(l, app).await.unwrap() });
    (f, addr)
}

fn dir(tag: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("seimei-push-{tag}-{}", seimei_core::util::uuid4()));
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn ntfy_cfg(addr: SocketAddr, topic: &str, click_url: Option<&str>) -> Ntfy {
    Ntfy::new(NtfyConfig {
        url: format!("http://{addr}/ntfy"),
        topic: topic.into(),
        token_file: None,
        click_url: click_url.map(String::from),
        enabled: true,
    })
}

async fn settle() {
    tokio::time::sleep(Duration::from_millis(150)).await;
}

struct Fx {
    dir: PathBuf,
    events: Arc<EventLog>,
    push: Arc<Push>,
    app: Arc<App>,
    addr: SocketAddr,
    srv: tokio::task::JoinHandle<()>,
}

impl Fx {
    async fn new(tag: &str, ntfy: Ntfy) -> Self {
        let d = dir(tag);
        let events = Arc::new(EventLog::open(&d.join("events.jsonl")).unwrap());
        let push = Push::with_ntfy(
            events.clone(),
            None,
            Fcm::new(d.join("fcm.json")),
            WebPush::new(d.join("vapid.pem"), ORIGIN),
            ntfy,
            "kuro",
        );
        let plugins = Arc::new(Plugins::load(&Default::default(), &d, &[]));
        let app = Arc::new(
            App::new(Setup {
                events: events.clone(),
                auth: None,
                origins: HashSet::from([ORIGIN.into()]),
                web: None,
                state: d.clone(),
                push: push.clone(),
                dispatcher: dispatcher::Config::new(&Default::default(), "default", "box", false),
                shikigami: "default".into(),
                terminal: "terminal".into(),
                plugins,
                asr: None,
                voice: Default::default(),
                theme: Default::default(),
            })
            .unwrap()
            .with_config_path(d.join("config.toml")),
        );
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = l.local_addr().unwrap();
        let r = router(app.clone());
        let srv = tokio::spawn(async move { axum::serve(l, r).await.unwrap() });
        Self { dir: d, events, push, app, addr, srv }
    }
}

impl Drop for Fx {
    fn drop(&mut self) {
        self.app.shutdown_streams();
        self.srv.abort();
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

async fn raw_req(addr: SocketAddr, method: &str, path: &str, headers: &[(&str, &str)], body: &str) -> (u16, String) {
    let mut s = TcpStream::connect(addr).await.unwrap();
    let mut req =
        format!("{method} {path} HTTP/1.1\r\nHost: {HOST}\r\nConnection: close\r\nContent-Length: {}\r\n", body.len());
    for (k, v) in headers {
        req.push_str(&format!("{k}: {v}\r\n"));
    }
    req.push_str("\r\n");
    req.push_str(body);
    s.write_all(req.as_bytes()).await.unwrap();
    let mut raw = Vec::new();
    s.read_to_end(&mut raw).await.unwrap();
    let text = String::from_utf8_lossy(&raw).into_owned();
    let (head, rest) = text.split_once("\r\n\r\n").unwrap_or((&text, ""));
    let status: u16 = head.lines().next().unwrap().split_whitespace().nth(1).unwrap().parse().unwrap();
    (status, rest.to_string())
}

#[tokio::test(flavor = "multi_thread")]
async fn thread_notify_suppresses_duplicate_reply_push_and_exact_dups_are_dropped() {
    let (f, addr) = fake_ntfy().await;
    let fx = Fx::new("ntfy-dedup", ntfy_cfg(addr, "ios-dedup", Some("seimei://chat"))).await;
    let p = fx.push.clone();

    // A project thread pushes once during a user turn; the closing reply does not double-push.
    p.begin_thread_turn("t1");
    assert_eq!(p.ping_for(Some("t1"), "alpha", "build finished", "normal", None, true), 1);
    settle().await;
    let got = f.ntfy.lock().unwrap().clone();
    assert_eq!(got.len(), 1);
    assert_eq!(got[0].1.get("click").unwrap().to_str().unwrap(), "seimei://chat?thread=t1");
    assert_eq!(p.thread("t1", "alpha", "build finished on deploy"), 0);
    settle().await;
    assert_eq!(f.ntfy.lock().unwrap().len(), 1, "auto-push is skipped after notify in same turn");

    // A fresh user turn clears the per-turn guard; only the first reply block pushes.
    p.begin_thread_turn("t1");
    assert_eq!(p.thread("t1", "alpha", "first block"), 1);
    settle().await;
    assert_eq!(f.ntfy.lock().unwrap().len(), 2);
    assert_eq!(p.thread("t1", "alpha", "second replaced block"), 0);
    settle().await;
    assert_eq!(f.ntfy.lock().unwrap().len(), 2);

    // Main chat click URL stays the app root without a thread target.
    assert_eq!(p.ping("done", "all green", "normal", None, false), 1);
    settle().await;
    let got = f.ntfy.lock().unwrap().clone();
    assert_eq!(got.len(), 3);
    assert_eq!(got[2].1.get("click").unwrap().to_str().unwrap(), "seimei://chat");

    // Back-to-back identical non-approval pushes within the dedup window are dropped.
    assert_eq!(p.ping("same reply", "exact body", "normal", None, true), 1);
    settle().await;
    assert_eq!(f.ntfy.lock().unwrap().len(), 4);
    assert_eq!(p.ping("same reply", "exact body", "normal", None, true), 0);
    settle().await;
    assert_eq!(f.ntfy.lock().unwrap().len(), 4, "identical back-to-back reply ping is dropped");
    assert_eq!(p.ping("same reply", "different body", "normal", None, true), 1);
    settle().await;
    assert_eq!(f.ntfy.lock().unwrap().len(), 5);
}

#[tokio::test(flavor = "multi_thread")]
async fn ntfy_emits_seimei_app_click_header_with_thread_target() {
    let (f, addr) = fake_ntfy().await;
    let fx = Fx::new("ntfy-click", ntfy_cfg(addr, "ios-deep", Some("seimei://chat"))).await;
    let ntfy = &fx.push.ntfy;

    let main_ping = json!({"kind": "ping", "alert": "1", "title": "done", "body": "all green", "tab": "chat"})
        .as_object()
        .unwrap()
        .clone();
    assert_eq!(ntfy.send(&main_ping, "kuro").await, "ok");
    let got = f.ntfy.lock().unwrap().clone();
    assert_eq!(got.len(), 1);
    assert_eq!(got[0].1.get("click").unwrap().to_str().unwrap(), "seimei://chat");

    let thread_ping = json!({"kind": "ping", "alert": "1", "title": "alpha", "body": "done",
                             "thread": "t-demo1", "tab": "chat"})
    .as_object()
    .unwrap()
    .clone();
    assert_eq!(ntfy.send(&thread_ping, "kuro").await, "ok");
    let got = f.ntfy.lock().unwrap().clone();
    assert_eq!(got.len(), 2);
    assert_eq!(got[1].1.get("click").unwrap().to_str().unwrap(), "seimei://chat?thread=t-demo1");
}

#[tokio::test(flavor = "multi_thread")]
async fn pc_originated_turns_suppress_reply_and_thread_pushes_while_alerts_work() {
    let (f, addr) = fake_ntfy().await;
    let fx = Fx::new("pc-origin", ntfy_cfg(addr, "pc-origin-topic", Some("https://seimei.example"))).await;
    let p = fx.push.clone();
    tokio::spawn(p.clone().run());
    settle().await;

    // Simulate a PC-originated main turn and project-thread turn.
    p.begin_turn(None, true);
    p.begin_turn(Some("t1"), true);
    assert_eq!(p.ping("kuro replied", "main answer", "normal", None, true), 0);
    assert_eq!(p.thread("t1", "alpha", "thread answer"), 0);
    assert_eq!(p.ping_for(Some("t1"), "alpha", "thread notify reply", "normal", None, true), 0);
    settle().await;
    assert!(f.ntfy.lock().unwrap().is_empty(), "ntfy must not get reply pushes for PC turns");

    // Non-reply notifications, watch pings, and approval cards still fire.
    assert_eq!(p.ping("disk alert", "95% full", "urgent", None, false), 1);
    settle().await;
    assert_eq!(f.ntfy.lock().unwrap().len(), 1);
    assert_eq!(p.ping_for(Some("t1"), "worker done", "finished build", "normal", None, false), 1);
    settle().await;
    assert_eq!(f.ntfy.lock().unwrap().len(), 2);
    let _ = fx.events.add(json!({"type": "approval", "aid": "a-pc-1", "who": "seimei", "action": "command",
                      "target": "run a command", "detail": "git push"}));
    settle().await;
    assert_eq!(f.ntfy.lock().unwrap().len(), 3, "approval card still reaches ntfy for PC turns");

    // The notify tool reports honest PC suppression and keeps non-reply alerts working.
    let call = |args: Value| {
        let msg = json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call",
                         "params": {"name": "notify", "arguments": args}});
        let seimei = fx.app.pool.plugins.seimei.get().unwrap();
        async move {
            let res = seimei(msg).await.unwrap();
            res["result"]["content"][0]["text"].as_str().unwrap_or("").to_string()
        }
    };
    let said = call(json!({"title": "kuro replied", "body": "all done", "reply": true})).await;
    assert!(said.contains("0 phone(s)") && said.contains("PC"), "got: {said}");
    settle().await;
    assert_eq!(f.ntfy.lock().unwrap().len(), 3);
    let said = call(json!({"title": "Watch alert", "body": "deploy finished", "reply": false})).await;
    assert!(said.contains("Sent to 1 phone(s)"), "got: {said}");
    settle().await;
    assert_eq!(f.ntfy.lock().unwrap().len(), 4);
    p.end_turn(None);

    // Next turn from phone resumes reply pushes normally.
    p.begin_turn(None, false);
    p.begin_turn(Some("t1"), false);
    assert_eq!(p.ping("kuro replied", "phone main answer", "normal", None, true), 1);
    assert_eq!(p.thread("t1", "alpha", "phone thread answer"), 1);
    settle().await;
    assert_eq!(f.ntfy.lock().unwrap().len(), 6);
}

#[tokio::test(flavor = "multi_thread")]
async fn http_nologin_presence_tracks_desktop_stream_and_focus() {
    let (f, fake_addr) = fake_ntfy().await;
    let fx = Fx::new("nologin-presence", ntfy_cfg(fake_addr, "nologin-presence", Some(ORIGIN))).await;
    let p = fx.push.clone();

    // Open an SSE stream as a desktop client in no-login mode.
    let mut sse = TcpStream::connect(fx.addr).await.unwrap();
    let req = format!(
        "GET /api/stream?after=0 HTTP/1.1\r\nHost: {HOST}\r\nAccept: text/event-stream\r\nX-Seimei-Client: desktop\r\n\r\n"
    );
    sse.write_all(req.as_bytes()).await.unwrap();
    let mut buf = [0u8; 512];
    let n = sse.read(&mut buf).await.unwrap();
    assert!(String::from_utf8_lossy(&buf[..n]).starts_with("HTTP/1.1 200"));
    settle().await;
    assert!(p.is_open("anon:pc"), "anonymous desktop stream is tracked as open");
    assert_eq!(p.ping("kuro replied", "in chat", "normal", None, true), 0);
    settle().await;
    assert!(f.ntfy.lock().unwrap().is_empty());

    // Unfocus via /api/presence makes the desktop count as away and resumes ntfy delivery.
    let body = json!({"view": "chat", "focused": false}).to_string();
    let (status, _) = raw_req(
        fx.addr,
        "POST",
        "/api/presence",
        &[("Origin", ORIGIN), ("Content-Type", "application/json"), ("X-Seimei-Client", "desktop")],
        &body,
    )
    .await;
    assert_eq!(status, 200);
    assert!(!p.is_open("anon:pc"), "unfocused anonymous desktop counts as away");
    assert_eq!(p.ping("kuro replied", "away now", "normal", None, true), 1);
    settle().await;
    assert_eq!(f.ntfy.lock().unwrap().len(), 1);

    drop(sse);
}

#[tokio::test(flavor = "multi_thread")]
async fn worker_arrival_after_pushed_user_turn_and_non_reply_ping_keep_reply_push() {
    let (f, addr) = fake_ntfy().await;
    let fx = Fx::new("arrival-push", ntfy_cfg(addr, "arrival-push", None)).await;
    let p = fx.push.clone();

    // A user turn pushes once; its guard clears when the turn ends, so a worker arrival reply still pushes.
    p.begin_thread_turn("t1");
    assert_eq!(p.ping_for(Some("t1"), "alpha", "build finished", "normal", None, true), 1);
    settle().await;
    assert_eq!(f.ntfy.lock().unwrap().len(), 1);
    p.end_turn(Some("t1"));
    p.begin_turn(Some("t1"), false);
    assert_eq!(p.thread("t1", "alpha", "worker result"), 1);
    settle().await;
    assert_eq!(f.ntfy.lock().unwrap().len(), 2);

    // A non-reply progress ping does not block the turn's closing reply push.
    p.begin_thread_turn("t2");
    assert_eq!(p.ping_for(Some("t2"), "alpha", "progress update", "normal", None, false), 1);
    settle().await;
    assert_eq!(f.ntfy.lock().unwrap().len(), 3);
    assert_eq!(p.thread("t2", "alpha", "final result"), 1);
    settle().await;
    assert_eq!(f.ntfy.lock().unwrap().len(), 4);
}
