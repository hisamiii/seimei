//! Dictation routes (docs/asr.md): `POST /api/asr` takes a 16 kHz mono WAV and the client's hint in `X-Seimei-Asr`, adds the context seimei knows and returns the text.
//! `GET /api/asr/ws` streams 16 kHz mono PCM16 frames to `gemini-transcribe-live-1` and sends back live partial and final transcript events.
//! A local client posts the same to `<state>/asr.sock` (mode 600 in the 700 state dir on Unix; loopback TCP with a per-boot bearer token in `<state>/asr.token` on Windows), which also takes `/edit`.

use std::path::Path;
#[cfg(not(unix))]
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use axum::Router;
use axum::extract::ws::{Message, WebSocketUpgrade, rejection::WebSocketUpgradeRejection};
use axum::extract::{Request, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use seimei_core::asr::google::LiveEvent;
use seimei_core::asr::{Context, Window};
use seimei_core::auth::Auth;
use serde_json::{Value, json};

use crate::{App, json_status, ok, text};

/// A 2 minute dictation is 3.8 MB of WAV.
pub const ASR_BODY: usize = 8 << 20;
const CHAT: usize = 20;

type Shared = State<Arc<App>>;

fn base(p: &str) -> String {
    Path::new(p).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
}

/// The last messages (user and assistant text) of some events, oldest first.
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

/// The request's context: the hint, and what seimei knows about the open chat, its agents and the board.
pub fn context(app: &App, hint: &Value, client: &str) -> Context {
    let mut ctx = Context { client: client.into(), ..Default::default() };
    live(app, hint, &mut ctx);
    let w = &hint["window"];
    if w.is_object() {
        let s = |k: &str| w[k].as_str().unwrap_or("").to_string();
        ctx.window = Some(Window { app_id: s("app_id"), title: s("title"), cwd: s("cwd") });
    }
    ctx.draft = seimei_core::util::cut(hint["draft"].as_str().unwrap_or(""), 4000).to_string();
    ctx
}

fn live(app: &App, hint: &Value, ctx: &mut Context) {
    let chat = hint["chat"].as_str().unwrap_or("seimei");
    if let Some(id) = chat.strip_prefix("w:") {
        if let Some(w) = app.pool.get(id) {
            ctx.chat = texts(&w.log.before(None, 200));
            let rec = w.rec();
            ctx.agent = vec![w.name(), base(&rec.cwd)];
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
        if app.pool.archive.worker(&rec) {
            continue;
        }
        ctx.names.push(w.name());
        ctx.names.push(base(&rec.cwd));
    }
    if let Some(rows) = app.watcher.snapshot()["list"].as_array() {
        ctx.names.extend(rows.iter().filter_map(|r| r["name"].as_str().map(String::from)));
    }
    {
        let b = app.board.lock().unwrap();
        ctx.names.extend(b.projects().iter().map(|p| p.name.clone()));
        ctx.board = b.tasks().iter().filter(|t| t.state != "done").map(|t| t.title.clone()).collect();
    }
    ctx.names.retain(|n| !n.is_empty());
}

fn hint(headers: &HeaderMap) -> Value {
    headers
        .get("x-seimei-asr")
        .and_then(|h| h.to_str().ok())
        .and_then(|h| serde_json::from_str(h).ok())
        .unwrap_or(json!({}))
}

async fn run(app: Arc<App>, req: Request, client: &str) -> Response {
    let Some(asr) = app.asr.clone().filter(|a| a.enabled()) else {
        return text(
            StatusCode::SERVICE_UNAVAILABLE,
            "Dictation is disabled: no Google or OpenRouter API key configured.",
        );
    };
    let h = hint(req.headers());
    let client = h["client"].as_str().unwrap_or(client).to_string();
    let Ok(wav) = axum::body::to_bytes(req.into_body(), ASR_BODY).await else {
        return text(StatusCode::PAYLOAD_TOO_LARGE, "Request body too large.");
    };
    if wav.len() < 44 || &wav[..4] != b"RIFF" {
        return text(StatusCode::BAD_REQUEST, "Expected a WAV audio file.");
    }
    let ctx = tokio::task::spawn_blocking({
        let (app, h, client) = (app.clone(), h.clone(), client.clone());
        move || context(&app, &h, &client)
    })
    .await
    .unwrap_or_default();
    match asr.transcribe(&wav, &ctx).await {
        Ok(v) => ok(v),
        Err(e) => json_status(StatusCode::BAD_GATEWAY, json!({"error": e})),
    }
}

pub async fn transcribe(State(app): Shared, req: Request) -> Response {
    run(app, req, "phone").await
}

/// Whether to show the mic, whether live streaming over `/api/asr/ws` is available, and the composer mic mode (`transcribe` or `voice_note`).
pub async fn status(State(app): Shared) -> Response {
    let asr_enabled = app.asr.as_ref().is_some_and(|a| a.enabled());
    let voice_note = app.asr.as_ref().is_some_and(|a| a.voice_note())
        || (!asr_enabled && app.voice.as_ref().is_some_and(|v| v.cfg.native_audio));
    let enabled = voice_note || asr_enabled;
    let streaming = !voice_note && app.asr.as_ref().is_some_and(|a| a.google_enabled());
    let mode = if voice_note { "voice_note" } else { "transcribe" };
    ok(json!({"enabled": enabled, "streaming": streaming, "mode": mode}))
}

/// Live streaming dictation over WebSocket: initial JSON hint frame (`start`), continuous 16 kHz mono PCM16 binary frames, and `end`/`drop` control frames.
/// Streams back `ready`, `partial`, `final`, `done` and `error`.
pub async fn ws(
    State(app): Shared,
    headers: HeaderMap,
    ws: Result<WebSocketUpgrade, WebSocketUpgradeRejection>,
) -> Response {
    let Some(asr) = app.asr.clone().filter(|a| a.google_enabled()) else {
        return text(StatusCode::SERVICE_UNAVAILABLE, "streaming dictation requires [asr] google_key_file");
    };
    // A browser sends the login cookie with a WebSocket from any site: only the page's own origins may open one.
    let origin = headers.get(header::ORIGIN).and_then(|h| h.to_str().ok()).unwrap_or("");
    if app.auth.is_some() && Auth::bearer(&headers).is_none() && !app.origins.contains(origin) {
        return text(StatusCode::FORBIDDEN, "forbidden");
    }
    let ws = match ws {
        Ok(ws) => ws,
        Err(e) => return e.into_response(),
    };
    ws.on_upgrade(move |mut sock| async move {
        let mut shut = app.shutdown_rx();
        let mut first_pcm: Option<Vec<u8>> = None;
        let first_msg = tokio::select! {
            _ = crate::wait_shutdown(&mut shut) => return,
            m = tokio::time::timeout(Duration::from_secs(5), sock.recv()) => m,
        };
        let hint = match first_msg {
            Ok(Some(Ok(Message::Text(t)))) => {
                let v: Value = serde_json::from_str(&t).unwrap_or_else(|_| json!({}));
                if v["type"].as_str() == Some("drop") {
                    return;
                }
                v
            }
            Ok(Some(Ok(Message::Binary(b)))) => {
                first_pcm = Some(b.to_vec());
                json!({})
            }
            Ok(Some(Ok(Message::Close(_)))) | Ok(None) | Ok(Some(Err(_))) => return,
            _ => json!({}),
        };
        let client = hint["client"].as_str().unwrap_or("phone").to_string();
        let ctx = tokio::task::spawn_blocking({
            let (app, hint, client) = (app.clone(), hint.clone(), client.clone());
            move || context(&app, &hint, &client)
        })
        .await
        .unwrap_or_default();
        let model = if asr.cfg.google_model.is_empty() {
            seimei_core::asr::google::DEFAULT_MODEL.to_string()
        } else {
            asr.cfg.google_model.clone()
        };
        let (mut live, terms, list) = match asr.live_session(&ctx, &[]).await {
            Ok(s) => s,
            Err(e) => {
                let _ = sock.send(Message::Text(json!({"type": "error", "text": e}).to_string().into())).await;
                let _ = sock.send(Message::Close(None)).await;
                return;
            }
        };
        if sock
            .send(Message::Text(json!({"type": "ready", "model": model, "terms": terms.len()}).to_string().into()))
            .await
            .is_err()
        {
            live.close().await;
            return;
        }
        let mut audio_bytes: usize = 0;
        let mut seg_started = Instant::now();
        if let Some(pcm) = first_pcm {
            audio_bytes += pcm.len();
            if let Err(e) = live.send_pcm(&pcm).await {
                let _ = sock.send(Message::Text(json!({"type": "error", "text": e}).to_string().into())).await;
                live.close().await;
                return;
            }
        }
        let mut ended = false;
        let mut last_partial = String::new();
        let mut flush_deadline: Option<tokio::time::Instant> = None;
        loop {
            let flush_wait = async {
                match flush_deadline {
                    Some(dl) => tokio::time::sleep_until(dl).await,
                    None => std::future::pending::<()>().await,
                }
            };
            tokio::select! {
                _ = crate::wait_shutdown(&mut shut) => {
                    let _ = sock.send(Message::Close(None)).await;
                    break;
                }
                _ = flush_wait => {
                    if !last_partial.is_empty() {
                        let raw = std::mem::take(&mut last_partial);
                        let secs = audio_bytes as f64 / 32_000.0;
                        let ms = seg_started.elapsed().as_millis() as u64;
                        let out = asr.finalize_text(&raw, &terms, &list, "", &ctx, &model, secs, ms, Value::Null, !terms.is_empty());
                        let _ = sock.send(Message::Text(json!({
                            "type": "final",
                            "text": out["text"],
                            "raw": out["raw"],
                            "fixed": out["fixed"],
                            "model": out["model"],
                        }).to_string().into())).await;
                    }
                    let _ = sock.send(Message::Text(json!({"type": "done"}).to_string().into())).await;
                    let _ = sock.send(Message::Close(None)).await;
                    break;
                }
                msg = sock.recv() => match msg {
                    Some(Ok(Message::Binary(pcm))) => {
                        if !ended {
                            audio_bytes += pcm.len();
                            if let Err(e) = live.send_pcm(&pcm).await {
                                let _ = sock.send(Message::Text(json!({"type": "error", "text": e}).to_string().into())).await;
                                break;
                            }
                        }
                    }
                    Some(Ok(Message::Text(t))) => {
                        let v: Value = serde_json::from_str(&t).unwrap_or_default();
                        match v["type"].as_str() {
                            Some("end") if !ended => {
                                ended = true;
                                flush_deadline = Some(tokio::time::Instant::now() + Duration::from_secs(2));
                                if let Err(e) = live.end_audio().await {
                                    let _ = sock.send(Message::Text(json!({"type": "error", "text": e}).to_string().into())).await;
                                    break;
                                }
                            }
                            Some("drop") => break,
                            _ => {}
                        }
                    }
                    Some(Ok(Message::Close(_))) | None | Some(Err(_)) => break,
                    Some(Ok(_)) => {}
                },
                ev = live.recv() => match ev {
                    Some(LiveEvent::Partial(raw)) => {
                        last_partial = raw.clone();
                        let cleaned = asr.clean(&raw, &terms);
                        if sock.send(Message::Text(json!({
                            "type": "partial",
                            "text": cleaned.text,
                            "raw": raw,
                        }).to_string().into())).await.is_err() {
                            break;
                        }
                    }
                    Some(LiveEvent::Final(raw)) => {
                        last_partial.clear();
                        let secs = audio_bytes as f64 / 32_000.0;
                        let ms = seg_started.elapsed().as_millis() as u64;
                        audio_bytes = 0;
                        seg_started = Instant::now();
                        let out = asr.finalize_text(&raw, &terms, &list, "", &ctx, &model, secs, ms, Value::Null, !terms.is_empty());
                        if sock.send(Message::Text(json!({
                            "type": "final",
                            "text": out["text"],
                            "raw": out["raw"],
                            "fixed": out["fixed"],
                            "model": out["model"],
                        }).to_string().into())).await.is_err() {
                            break;
                        }
                    }
                    Some(LiveEvent::TurnComplete) => {
                        if ended {
                            if !last_partial.is_empty() {
                                let raw = std::mem::take(&mut last_partial);
                                let secs = audio_bytes as f64 / 32_000.0;
                                let ms = seg_started.elapsed().as_millis() as u64;
                                let out = asr.finalize_text(&raw, &terms, &list, "", &ctx, &model, secs, ms, Value::Null, !terms.is_empty());
                                let _ = sock.send(Message::Text(json!({
                                    "type": "final",
                                    "text": out["text"],
                                    "raw": out["raw"],
                                    "fixed": out["fixed"],
                                    "model": out["model"],
                                }).to_string().into())).await;
                            }
                            let _ = sock.send(Message::Text(json!({"type": "done"}).to_string().into())).await;
                            let _ = sock.send(Message::Close(None)).await;
                            break;
                        }
                    }
                    Some(LiveEvent::Error(e)) => {
                        let _ = sock.send(Message::Text(json!({"type": "error", "text": e}).to_string().into())).await;
                        let _ = sock.send(Message::Close(None)).await;
                        break;
                    }
                    None => {
                        if !last_partial.is_empty() {
                            let raw = std::mem::take(&mut last_partial);
                            let secs = audio_bytes as f64 / 32_000.0;
                            let ms = seg_started.elapsed().as_millis() as u64;
                            let out = asr.finalize_text(&raw, &terms, &list, "", &ctx, &model, secs, ms, Value::Null, !terms.is_empty());
                            let _ = sock.send(Message::Text(json!({
                                "type": "final",
                                "text": out["text"],
                                "raw": out["raw"],
                                "fixed": out["fixed"],
                                "model": out["model"],
                            }).to_string().into())).await;
                        }
                        if ended {
                            let _ = sock.send(Message::Text(json!({"type": "done"}).to_string().into())).await;
                        }
                        let _ = sock.send(Message::Close(None)).await;
                        break;
                    }
                }
            }
        }
        live.close().await;
    })
}

/// {dictated, sent}: the words the user changed before sending are logged as candidates for fixes.
pub async fn edited(State(app): Shared, req: Request) -> Response {
    let Ok(bytes) = axum::body::to_bytes(req.into_body(), 64 << 10).await else {
        return text(StatusCode::PAYLOAD_TOO_LARGE, "Request body too large.");
    };
    let Ok(b) = serde_json::from_slice::<Value>(&bytes) else {
        return text(StatusCode::BAD_REQUEST, "Invalid JSON request.");
    };
    if let Some(asr) = &app.asr {
        asr.edited(b["dictated"].as_str().unwrap_or(""), b["sent"].as_str().unwrap_or(""));
    }
    ok(json!({"ok": true}))
}

/// {hint, text?}: the context and list a request with this hint gets, and what the fixer makes of `text`.
/// For the eval and for checking what goes out; nothing is sent anywhere.
async fn local_context(State(app): Shared, req: Request) -> Response {
    let Ok(bytes) = axum::body::to_bytes(req.into_body(), 1 << 20).await else {
        return text(StatusCode::PAYLOAD_TOO_LARGE, "Request body too large.");
    };
    let Ok(b) = serde_json::from_slice::<Value>(&bytes) else {
        return text(StatusCode::BAD_REQUEST, "Invalid JSON request.");
    };
    let Some(asr) = app.asr.clone() else {
        return text(StatusCode::SERVICE_UNAVAILABLE, "Dictation is disabled.");
    };
    let hint = b["hint"].clone();
    let app2 = app.clone();
    let ctx = tokio::task::spawn_blocking(move || context(&app2, &hint, "dictate")).await.unwrap_or_default();
    let (list, desc) = asr.list(&ctx);
    let mut out = json!({
        "context": {"chat": ctx.chat, "agent": ctx.agent, "names": ctx.names, "board": ctx.board},
        "terms": list.iter().map(|(w, s)| json!([w, s])).collect::<Vec<_>>(),
        "description": desc,
    });
    if let Some(t) = b["text"].as_str() {
        let terms: Vec<String> = list.into_iter().map(|(w, _)| w).collect();
        let f = asr.clean(t, &terms);
        out["fixed"] = json!({"text": f.text, "fixed": f.fixed, "suspects": f.suspects});
    }
    ok(out)
}

async fn local_transcribe(State(app): Shared, req: Request) -> Response {
    run(app, req, "dictate").await
}

/// Rejects requests that do not carry the per-boot bearer token used on Windows loopback sockets.
async fn require_local_token(State(expected): State<Arc<String>>, req: Request, next: Next) -> Response {
    let valid = Auth::bearer_str(req.headers())
        .is_some_and(|got| seimei_core::util::same(got.as_bytes(), expected.as_bytes()));
    if !valid {
        return text(StatusCode::UNAUTHORIZED, "Unauthorized.");
    }
    next.run(req).await
}

/// The local socket router: no Host or Origin checks; Unix relies on the socket's mode 0600, while Windows wraps it with a per-boot bearer token.
pub fn local_router(app: Arc<App>) -> Router {
    local_router_with_token(app, None)
}

/// Local dictation routes, optionally guarded by a per-boot bearer token.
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

/// The local socket listener as an axum `Listener`: Unix domain socket on Unix, loopback TCP on Windows.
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
                    tokio::time::sleep(std::time::Duration::from_millis(100)).await;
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

/// Serve `<state>/asr.sock` until the process ends.
pub async fn serve_socket(app: Arc<App>, state: &Path) {
    let path = state.join("asr.sock");
    let _ = std::fs::remove_file(&path);
    let l = match seimei_proto::local::LocalListener::bind(&path) {
        Ok(l) => l,
        Err(e) => return eprintln!("seimei: asr: {}: {e}", path.display()),
    };
    let _ = seimei_core::util::set_mode(&path, 0o600);
    #[cfg(unix)]
    let router = local_router(app);
    #[cfg(not(unix))]
    let (_token_guard, router) = {
        // Loopback TCP on Windows has no mode bits, so clients present a per-boot bearer token from `<state>/asr.token`.
        let token = seimei_core::util::token_urlsafe(32);
        let token_path = state.join("asr.token");
        if let Err(e) = seimei_core::util::write_file(&token_path, token.as_bytes()) {
            return eprintln!("seimei: asr: {}: {e}", token_path.display());
        }
        (RemoveOnDrop(token_path), local_router_with_token(app, Some(token)))
    };
    if let Err(e) = axum::serve(LocalIncoming(l), router).await {
        eprintln!("seimei: asr: {}: {e}", path.display());
    }
}
