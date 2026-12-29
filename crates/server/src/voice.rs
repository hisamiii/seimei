//! GET /api/voice/ws (docs/voice.md): a voice call. Binary frames carry PCM16 mono at 16 kHz both ways; text frames carry JSON.
//! Up: {"type": "speed", "speed": 1.2} when the device's speed changes mid-call, {"type": "mute", "muted": true} when the user presses mute, {"type": "barge"} when the client's own voice detection hears the user over the partner (it has cut its playback already), {"type": "stats"} for the server log, {"type": "end"}.
//! Down: {"type": "state"}, "flush" (drop what is queued to play), "saying" (the partner's words as they play), "said", "asking", "answered", "error", and "mute" with "muted" (seimei mutes or unmutes the user's mic, as the mute button does).
//! Optional `?call=<id>` enables a short grace window on unexpected socket drops so `?resume=<id>` can reattach to the live call.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade, rejection::WebSocketUpgradeRejection};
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
/// How long an active resumable call stays alive after an unexpected WS drop before tearing down.
const RESUME_GRACE: Duration = Duration::from_secs(15);

/// Active resumable voice calls indexed by `(client_scope, call_id)`.
#[derive(Default)]
pub struct ActiveCalls {
    calls: Mutex<HashMap<String, mpsc::Sender<WebSocket>>>,
}

impl ActiveCalls {
    fn register(&self, key: String, tx: mpsc::Sender<WebSocket>) {
        let mut g = self.calls.lock().unwrap();
        if g.len() >= 32 {
            g.retain(|_, v| !v.is_closed());
        }
        g.insert(key, tx);
    }

    fn take_sender(&self, key: &str) -> Option<mpsc::Sender<WebSocket>> {
        self.calls.lock().unwrap().get(key).filter(|tx| !tx.is_closed()).cloned()
    }

    fn remove(&self, key: &str) {
        self.calls.lock().unwrap().remove(key);
    }
}

fn valid_call_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 64 && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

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
    let scope = app
        .auth
        .as_ref()
        .and_then(|a| a.client_of(&headers))
        .unwrap_or_else(|| "local".into());
    if let Some(resume_id) = q.get("resume").filter(|id| valid_call_id(id)) {
        let key = format!("{scope}:{resume_id}");
        let Some(reattach) = app.voice_calls.take_sender(&key) else {
            return text(StatusCode::NOT_FOUND, "call not found");
        };
        let ws = match ws {
            Ok(ws) => ws,
            Err(e) => return e.into_response(),
        };
        return ws.on_upgrade(move |sock| async move {
            let _ = reattach.send(sock).await;
        });
    }
    let ws = match ws {
        Ok(ws) => ws,
        Err(e) => return e.into_response(),
    };
    let call_key = q.get("call").filter(|id| valid_call_id(id)).map(|id| format!("{scope}:{id}"));
    // The page's speed setting, kept on the device: `?speed=1.2`.
    let speed = q.get("speed").and_then(|s| s.parse().ok());
    ws.on_upgrade(move |sock| async move {
        let (up_tx, up_rx) = mpsc::channel(QUEUE);
        let (down_tx, mut down_rx) = mpsc::channel(QUEUE);
        let mut shut = app.shutdown_rx();
        let call = tokio::spawn(voice.call(up_rx, down_tx, speed));
        let (re_tx, mut re_rx) = mpsc::channel::<WebSocket>(2);
        if let Some(k) = &call_key {
            app.voice_calls.register(k.clone(), re_tx);
        }
        let mut sock = sock;
        let mut last_state: Option<String> = None;
        'session: loop {
            let mut clean_end = false;
            loop {
                tokio::select! {
                    _ = crate::wait_shutdown(&mut shut) => {
                        let _ = sock.send(Message::Close(None)).await;
                        break 'session;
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
                                Some("end") => {
                                    clean_end = true;
                                    let _ = up_tx.send(Up::End).await;
                                }
                                // The page's own numbers: whether its audio could play, and what cut it.
                                Some("stats") => eprintln!("seimei: voice: page: {}", seimei_core::util::chars(&t, 600)),
                                _ => {}
                            }
                        }
                        Some(Ok(Message::Close(frame))) => {
                            if frame.as_ref().is_some_and(|f| f.code == 1000) {
                                clean_end = true;
                            }
                            break;
                        }
                        None | Some(Err(_)) => break,
                        Some(Ok(_)) => {}
                    },
                    out = down_rx.recv() => match out {
                        Some(Down::Audio(pcm)) => if sock.send(Message::Binary(pcm.into())).await.is_err() { break },
                        Some(Down::Json(v)) => {
                            let text = v.to_string();
                            if v["type"] == "state" {
                                last_state = Some(text.clone());
                            }
                            if sock.send(Message::Text(text.into())).await.is_err() {
                                break;
                            }
                        }
                        None => {
                            let _ = sock.send(Message::Close(None)).await;
                            break 'session;
                        }
                    },
                }
            }
            // Non-resumable calls and clean hang-ups tear down immediately.
            if clean_end || call_key.is_none() {
                break;
            }
            // Grace window: keep the upstream voice call alive while the client reconnects over a brief signal drop.
            let deadline = tokio::time::Instant::now() + RESUME_GRACE;
            let reattached = loop {
                tokio::select! {
                    _ = crate::wait_shutdown(&mut shut) => break None,
                    _ = tokio::time::sleep_until(deadline) => break None,
                    next_sock = re_rx.recv() => break next_sock,
                    out = down_rx.recv() => match out {
                        Some(Down::Audio(_)) => {}
                        Some(Down::Json(v)) => {
                            if v["type"] == "state" {
                                last_state = Some(v.to_string());
                            }
                        }
                        None => break None,
                    },
                }
            };
            let Some(mut next_sock) = reattached else {
                break;
            };
            if let Some(st) = &last_state {
                let _ = next_sock.send(Message::Text(st.clone().into())).await;
            }
            sock = next_sock;
        }
        if let Some(k) = &call_key {
            app.voice_calls.remove(k);
        }
        drop(up_tx);
        let _ = call.await;
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn valid_call_id_accepts_safe_tokens_and_rejects_injection() {
        assert!(valid_call_id("abc123_def-456"));
        assert!(!valid_call_id(""));
        assert!(!valid_call_id("has space"));
        assert!(!valid_call_id("../escape"));
        assert!(!valid_call_id(&"a".repeat(65)));
    }

    #[test]
    fn active_calls_registry_tracks_and_removes_live_senders() {
        let reg = ActiveCalls::default();
        let (tx, rx) = mpsc::channel(1);
        reg.register("local:c1".into(), tx);
        assert!(reg.take_sender("local:c1").is_some());
        assert!(reg.take_sender("local:missing").is_none());
        drop(rx);
        assert!(reg.take_sender("local:c1").is_none());
        reg.remove("local:c1");
    }
}
