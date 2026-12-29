//! Dictation routes (docs/asr.md): `POST /api/asr`, live `GET /api/asr/ws`, and local socket `<state>/asr.sock`.

use std::path::Path;
#[cfg(not(unix))]
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use axum::Router;
use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade, rejection::WebSocketUpgradeRejection};
use axum::extract::{Request, State};
use axum::http::{HeaderMap, StatusCode};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use seimei_core::asr::{Context, Window, google::LiveEvent};
use seimei_core::auth::Auth;
use serde_json::{Value, json};

use crate::{ApiError, ApiResult, App, ok, ok_true, text, ws_origin_ok};

pub const ASR_BODY: usize = 8 << 20;
const CHAT: usize = 20;
type Shared = State<Arc<App>>;

fn base(p: &str) -> String {
    Path::new(p).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
}
fn texts(events: &[seimei_core::events::Event]) -> Vec<String> {
    let mut out: Vec<String> = events
        .iter()
        .rev()
        .filter(|e| matches!(e["type"].as_str(), Some("user" | "assistant")) && e["lane"] != "t")
        .filter_map(|e| e["text"].as_str().map(String::from))
        .take(CHAT)
        .collect();
    out.reverse();
    out
}

pub fn context(app: &App, hint: &Value, client: &str) -> Context {
    let mut ctx = Context { client: client.into(), ..Default::default() };
    let chat = hint["chat"].as_str().unwrap_or("seimei");
    if let Some(id) = chat.strip_prefix("w:") {
        if let Some(w) = app.pool.get(id) {
            ctx.chat = texts(&w.log.before(None, 200));
            ctx.agent = vec![w.name(), base(&w.rec().cwd)];
        }
    } else if let Some(pid) = chat.strip_prefix("s:") {
        if let Some(row) = pid.parse().ok().and_then(|p| app.watcher.row(p)) {
            ctx.agent = vec![row["name"].as_str().unwrap_or("").into(), base(row["cwd"].as_str().unwrap_or(""))];
        }
    } else {
        ctx.chat = texts(&app.events.before(None, 200));
        ctx.agent = vec!["seimei".into()];
    }
    ctx.agent.retain(|a| !a.is_empty());
    for w in app.pool.all() {
        let rec = w.rec();
        if !app.pool.archive.worker(&rec) {
            ctx.names.extend([w.name(), base(&rec.cwd)]);
        }
    }
    ctx.names.extend(
        app.watcher.snapshot()["list"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|r| r["name"].as_str().map(String::from)),
    );
    {
        let b = app.board.lock().unwrap();
        ctx.names.extend(b.projects().iter().map(|p| p.name.clone()));
        ctx.board = b.tasks().iter().filter(|t| t.state != "done").map(|t| t.title.clone()).collect();
    }
    ctx.names.retain(|n| !n.is_empty());
    if hint["window"].is_object() {
        let s = |k: &str| hint["window"][k].as_str().unwrap_or("").into();
        ctx.window = Some(Window { app_id: s("app_id"), title: s("title"), cwd: s("cwd") });
    }
    ctx.draft = seimei_core::util::cut(hint["draft"].as_str().unwrap_or(""), 4000).into();
    ctx
}

async fn load_context(app: Arc<App>, hint: Value, client: String) -> Context {
    tokio::task::spawn_blocking(move || context(&app, &hint, &client)).await.unwrap_or_default()
}

async fn run(app: Arc<App>, req: Request, client: &str) -> ApiResult {
    let asr = app.asr.clone().filter(|a| a.enabled()).ok_or_else(|| {
        ApiError::status(
            StatusCode::SERVICE_UNAVAILABLE,
            "Dictation is disabled: no Google or OpenRouter API key configured.",
        )
    })?;
    let h: Value = req
        .headers()
        .get("x-seimei-asr")
        .and_then(|h| h.to_str().ok())
        .and_then(|s| serde_json::from_str(s).ok())
        .unwrap_or_else(|| json!({}));
    let client = h["client"].as_str().unwrap_or(client).into();
    let wav = axum::body::to_bytes(req.into_body(), ASR_BODY)
        .await
        .map_err(|_| ApiError::status(StatusCode::PAYLOAD_TOO_LARGE, "Request body too large."))?;
    if wav.len() < 44 || &wav[..4] != b"RIFF" {
        return Err(ApiError::bad("Expected a WAV audio file."));
    }
    asr.transcribe(&wav, &load_context(app, h, client).await)
        .await
        .map(ok)
        .map_err(|e| ApiError::json(StatusCode::BAD_GATEWAY, json!({"error": e})))
}

pub(crate) async fn transcribe(State(app): Shared, req: Request) -> ApiResult {
    run(app, req, "phone").await
}
pub async fn status(State(app): Shared) -> Response {
    let asr_on = app.asr.as_ref().is_some_and(|a| a.enabled());
    let vn = app.asr.as_ref().is_some_and(|a| a.voice_note())
        || (!asr_on && app.voice.as_ref().is_some_and(|v| v.cfg.native_audio));
    ok(
        json!({"enabled": vn || asr_on, "streaming": !vn && app.asr.as_ref().is_some_and(|a| a.google_enabled()), "mode": if vn { "voice_note" } else { "transcribe" }}),
    )
}

async fn ws_send(sock: &mut WebSocket, v: Value) -> bool {
    sock.send(Message::Text(v.to_string().into())).await.is_ok()
}
async fn ws_err(sock: &mut WebSocket, e: impl Into<String>, close: bool) {
    let _ = ws_send(sock, json!({"type": "error", "text": e.into()})).await;
    if close {
        let _ = sock.send(Message::Close(None)).await;
    }
}

pub(crate) async fn ws(
    State(app): Shared,
    headers: HeaderMap,
    ws: Result<WebSocketUpgrade, WebSocketUpgradeRejection>,
) -> ApiResult {
    let asr = app.asr.clone().filter(|a| a.google_enabled()).ok_or_else(|| {
        ApiError::status(StatusCode::SERVICE_UNAVAILABLE, "streaming dictation requires [asr] google_key_file")
    })?;
    ws_origin_ok(&app, &headers)?;
    let ws = ws.map_err(|e| ApiError::Raw(Box::new(e.into_response())))?;
    Ok(ws.on_upgrade(move |mut sock| async move {
        let (mut shut, mut first_pcm) = (app.shutdown_rx(), None);
        let first_msg = tokio::select! { _ = crate::wait_shutdown(&mut shut) => return, m = tokio::time::timeout(Duration::from_secs(5), sock.recv()) => m };
        let hint = match first_msg {
            Ok(Some(Ok(Message::Text(t)))) => { let v: Value = serde_json::from_str(&t).unwrap_or_else(|_| json!({})); if v["type"] == "drop" { return; } v }
            Ok(Some(Ok(Message::Binary(b)))) => { first_pcm = Some(b.to_vec()); json!({}) }
            Ok(Some(Ok(Message::Close(_)))) | Ok(None) | Ok(Some(Err(_))) => return,
            _ => json!({}),
        };
        let client = hint["client"].as_str().unwrap_or("phone").into();
        let (ctx, model) = (load_context(app.clone(), hint, client).await, asr.google_model().to_string());
        let (mut live, terms, list) = match asr.live_session(&ctx, &[]).await { Ok(s) => s, Err(e) => { ws_err(&mut sock, e, true).await; return; } };
        if !ws_send(&mut sock, json!({"type": "ready", "model": model, "terms": terms.len()})).await { live.close().await; return; }
        let (mut audio_bytes, mut seg_started) = (0usize, Instant::now());
        if let Some(pcm) = first_pcm {
            audio_bytes += pcm.len();
            if let Err(e) = live.send_pcm(&pcm).await { ws_err(&mut sock, e, false).await; live.close().await; return; }
        }
        let (mut ended, mut last_partial, mut flush_deadline, mut flush_done) = (false, String::new(), None::<tokio::time::Instant>, false);
        let final_json = |raw: &str, bytes: usize, started: Instant| {
            let out = asr.finalize_text(raw, &terms, &list, "", &ctx, &model, bytes as f64 / 32_000.0, started.elapsed().as_millis() as u64, Value::Null, !terms.is_empty());
            json!({"type": "final", "text": out["text"], "raw": out["raw"], "fixed": out["fixed"], "model": out["model"]})
        };
        loop {
            let flush_wait = async { match flush_deadline { Some(dl) => tokio::time::sleep_until(dl).await, None => std::future::pending().await } };
            tokio::select! {
                _ = crate::wait_shutdown(&mut shut) => { let _ = sock.send(Message::Close(None)).await; break; }
                _ = flush_wait => { flush_done = true; break; }
                msg = sock.recv() => match msg {
                    Some(Ok(Message::Binary(pcm))) if !ended => {
                        audio_bytes += pcm.len();
                        if let Err(e) = live.send_pcm(&pcm).await { ws_err(&mut sock, e, false).await; break; }
                    }
                    Some(Ok(Message::Text(t))) => match serde_json::from_str::<Value>(&t).unwrap_or_default()["type"].as_str() {
                        Some("end") if !ended => {
                            (ended, flush_deadline) = (true, Some(tokio::time::Instant::now() + Duration::from_secs(2)));
                            if let Err(e) = live.end_audio().await { ws_err(&mut sock, e, false).await; break; }
                        }
                        Some("drop") => break,
                        _ => {}
                    },
                    Some(Ok(Message::Close(_))) | None | Some(Err(_)) => break,
                    Some(Ok(_)) => {}
                },
                ev = live.recv() => match ev {
                    Some(LiveEvent::Partial(raw)) => {
                        last_partial = raw.clone();
                        if !ws_send(&mut sock, json!({"type": "partial", "text": asr.clean(&raw, &terms).text, "raw": raw})).await { break; }
                    }
                    Some(LiveEvent::Final(raw)) => {
                        last_partial.clear();
                        let f = final_json(&raw, audio_bytes, seg_started);
                        (audio_bytes, seg_started) = (0, Instant::now());
                        if !ws_send(&mut sock, f).await { break; }
                    }
                    Some(LiveEvent::TurnComplete) if ended => { flush_done = true; break; }
                    Some(LiveEvent::TurnComplete) => {}
                    Some(LiveEvent::Error(e)) => { ws_err(&mut sock, e, true).await; break; }
                    None => { flush_done = true; break; }
                }
            }
        }
        if flush_done {
            if !last_partial.is_empty() { let _ = ws_send(&mut sock, final_json(&last_partial, audio_bytes, seg_started)).await; }
            if ended { let _ = ws_send(&mut sock, json!({"type": "done"})).await; }
            let _ = sock.send(Message::Close(None)).await;
        }
        live.close().await;
    }))
}

async fn read_json_body(req: Request, max: usize) -> Result<Value, ApiError> {
    let bytes = axum::body::to_bytes(req.into_body(), max)
        .await
        .map_err(|_| ApiError::status(StatusCode::PAYLOAD_TOO_LARGE, "Request body too large."))?;
    serde_json::from_slice(&bytes).map_err(|_| ApiError::bad("Invalid JSON request."))
}

pub(crate) async fn edited(State(app): Shared, req: Request) -> ApiResult {
    let b = read_json_body(req, 64 << 10).await?;
    if let Some(asr) = &app.asr {
        asr.edited(b["dictated"].as_str().unwrap_or(""), b["sent"].as_str().unwrap_or(""));
    }
    ok_true()
}

async fn local_context(State(app): Shared, req: Request) -> ApiResult {
    let b = read_json_body(req, 1 << 20).await?;
    let asr =
        app.asr.clone().ok_or_else(|| ApiError::status(StatusCode::SERVICE_UNAVAILABLE, "Dictation is disabled."))?;
    let ctx = load_context(app, b["hint"].clone(), "dictate".into()).await;
    let (list, desc) = asr.list(&ctx);
    let mut out = json!({"context": {"chat": ctx.chat, "agent": ctx.agent, "names": ctx.names, "board": ctx.board}, "terms": list.iter().map(|(w, s)| json!([w, s])).collect::<Vec<_>>(), "description": desc});
    if let Some(t) = b["text"].as_str() {
        let f = asr.clean(t, &list.into_iter().map(|(w, _)| w).collect::<Vec<_>>());
        out["fixed"] = json!({"text": f.text, "fixed": f.fixed, "suspects": f.suspects});
    }
    Ok(ok(out))
}

async fn local_transcribe(State(app): Shared, req: Request) -> ApiResult {
    run(app, req, "dictate").await
}

async fn require_local_token(State(expected): State<Arc<String>>, req: Request, next: Next) -> Response {
    if Auth::bearer_str(req.headers()).is_some_and(|got| seimei_core::util::same(got.as_bytes(), expected.as_bytes())) {
        next.run(req).await
    } else {
        text(StatusCode::UNAUTHORIZED, "Unauthorized.")
    }
}

pub fn local_router(app: Arc<App>) -> Router {
    local_router_with_token(app, None)
}
pub(crate) fn local_router_with_token(app: Arc<App>, token: Option<String>) -> Router {
    let router = Router::new()
        .route("/asr", post(local_transcribe))
        .route("/edit", post(edited))
        .route("/context", post(local_context))
        .route("/status", get(status))
        .with_state(app);
    match token {
        Some(tok) => router.layer(middleware::from_fn_with_state(Arc::new(tok), require_local_token)),
        None => router,
    }
}

struct LocalIncoming(seimei_proto::local::LocalListener);
impl axum::serve::Listener for LocalIncoming {
    type Io = seimei_proto::local::LocalStream;
    type Addr = seimei_proto::local::LocalAddr;
    async fn accept(&mut self) -> (Self::Io, Self::Addr) {
        loop {
            match self.0.accept().await {
                Ok(tup) => return tup,
                Err(e) => {
                    eprintln!("seimei: asr: accept: {e}");
                    tokio::time::sleep(Duration::from_millis(100)).await;
                }
            }
        }
    }
    fn local_addr(&self) -> std::io::Result<Self::Addr> {
        self.0.local_addr()
    }
}

#[cfg(not(unix))]
struct RemoveOnDrop(PathBuf);
#[cfg(not(unix))]
impl Drop for RemoveOnDrop {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

pub async fn serve_socket(app: Arc<App>, state: &Path) {
    let path = state.join("asr.sock");
    let _ = std::fs::remove_file(&path);
    let Ok(l) = seimei_proto::local::LocalListener::bind(&path) else {
        return eprintln!("seimei: asr: {}: bind failed", path.display());
    };
    let _ = seimei_core::util::set_mode(&path, 0o600);
    #[cfg(unix)]
    let router = local_router(app);
    #[cfg(not(unix))]
    let (_token_guard, router) = {
        let (token, token_path) = (seimei_core::util::token_urlsafe(32), state.join("asr.token"));
        if let Err(e) = seimei_core::util::write_file(&token_path, token.as_bytes()) {
            return eprintln!("seimei: asr: {}: {e}", token_path.display());
        }
        (RemoveOnDrop(token_path), local_router_with_token(app, Some(token)))
    };
    if let Err(e) = axum::serve(LocalIncoming(l), router).await {
        eprintln!("seimei: asr: {}: {e}", path.display());
    }
}
