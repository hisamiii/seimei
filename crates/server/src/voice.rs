//! GET /api/voice/ws (docs/voice.md): a voice call. Binary frames carry PCM16 mono at 16 kHz both ways; text frames carry JSON.
//! Up: {"type": "speed", "speed": 1.2} when the device's speed changes mid-call, {"type": "mute", "muted": true} when the user presses mute, {"type": "barge"} when the client's own voice detection hears the user over the partner (it has cut its playback already), {"type": "stats"} for the server log, {"type": "end"}.
//! Down: {"type": "state"}, "flush" (drop what is queued to play), "saying" (the partner's words as they play), "said", "asking", "answered", "error", and "mute" with "muted" (seimei mutes or unmutes the user's mic, as the mute button does).

use std::collections::HashMap;
use std::sync::Arc;

use axum::extract::ws::{Message, WebSocketUpgrade, rejection::WebSocketUpgradeRejection};
use axum::extract::{Query, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use seimei_core::auth::Auth;
use seimei_core::voice::{Down, Up};
use serde_json::Value;
use tokio::sync::mpsc;

use crate::{App, ok, text};

/// Microphone frames that wait for the bridge; past this they are dropped, as a live call would.
const QUEUE: usize = 256;

/// Whether to show the voice button.
pub async fn status(State(app): State<Arc<App>>) -> Response {
    ok(serde_json::json!({"enabled": app.voice.is_some()}))
}

pub async fn ws(
    State(app): State<Arc<App>>,
    headers: HeaderMap,
    Query(q): Query<HashMap<String, String>>,
    ws: Result<WebSocketUpgrade, WebSocketUpgradeRejection>,
) -> Response {
    let Some(voice) = app.voice.clone() else { return text(StatusCode::NOT_FOUND, "404: Not Found") };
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
        let (up_tx, up_rx) = mpsc::channel(QUEUE);
        let (down_tx, mut down_rx) = mpsc::channel(QUEUE);
        let mut shut = app.shutdown_rx();
        // The page's speed setting, kept on the device: `?speed=1.2`.
        let speed = q.get("speed").and_then(|s| s.parse().ok());
        let call = tokio::spawn(voice.call(up_rx, down_tx, speed));
        loop {
            tokio::select! {
                _ = crate::wait_shutdown(&mut shut) => {
                    let _ = sock.send(Message::Close(None)).await;
                    break;
                }
                msg = sock.recv() => match msg {
                    Some(Ok(Message::Binary(pcm))) => {
                        let _ = up_tx.try_send(Up::Audio(pcm.to_vec()));
                    }
                    Some(Ok(Message::Text(t))) => {
                        let v: Value = serde_json::from_str(&t).unwrap_or_default();
                        match v["type"].as_str() {
                            Some("barge") => _ = up_tx.try_send(Up::Barge),
                            Some("speed") => if let Some(s) = v["speed"].as_f64() { _ = up_tx.try_send(Up::Speed(s)) },
                            Some("mute") => _ = up_tx.try_send(Up::Mute(v["muted"] == true)),
                            Some("end") => _ = up_tx.send(Up::End).await,
                            // The page's own numbers: whether its audio could play, and what cut it.
                            Some("stats") => eprintln!("seimei: voice: page: {}", seimei_core::util::chars(&t, 600)),
                            _ => {}
                        }
                    }
                    Some(Ok(Message::Close(_))) | None | Some(Err(_)) => break,
                    Some(Ok(_)) => {}
                },
                out = down_rx.recv() => match out {
                    Some(Down::Audio(pcm)) => if sock.send(Message::Binary(pcm.into())).await.is_err() { break },
                    Some(Down::Json(v)) => if sock.send(Message::Text(v.to_string().into())).await.is_err() { break },
                    None => {
                        let _ = sock.send(Message::Close(None)).await;
                        break;
                    }
                },
            }
        }
        drop(up_tx);
        let _ = call.await;
    })
}
