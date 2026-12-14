//! A direct voice call through /api/voice/ws (docs/voice-direct.md), with the fake agent CLI as the dispatcher.
//! Covers both the OpenRouter + HeyGen fallback path and direct Google Gemini Live (`gemini-transcribe-live-1`) + Gemini 3.8 TTS, plus streaming dictation (`/api/asr/ws`), `POST /api/asr` and `asr.sock`.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use tokio_tungstenite::tungstenite::Message;

use crate::dispatcher::{after, app_full, until};

const WORDS: &str = "Is the lantern benchmark done? Also tell me what the board says about the kiln run, the open tasks, the release notes, the recent test runs, and whether any shikigami left a summary waiting in the thread before we wrap up today.";
/// What a short clause is heard as: words that trail off, so the turn waits for more.
const HALF: &str = "and the kiln, like";
/// What a 3 to 4 s clause is heard as: the user asks for quiet, and the dispatcher mutes their mic.
const MUTE: &str = "Hold on, mute for a sec.";
/// What a longer clause is heard as: the user says bye, and the dispatcher hangs up.
const BYE: &str = "Okay, that's all for now, bye.";

#[test]
fn a_direct_voice_call_on_the_fakes() {
    let base = std::env::temp_dir().join(format!("seimei-voice-direct-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    for d in ["state", "work", "agent", "cfg/seimei", "run", "data", "keys"] {
        std::fs::create_dir_all(base.join(d)).unwrap();
    }
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let mut env = crate::env::Env::lock();
    env.set("SEIMEI_CLAUDE", root.join("tests/fakes/claude.py"));
    env.set("CLAUDE_CONFIG_DIR", base.join("agent"));
    env.set("FAKE_CLAUDE_LOG", base.join("heard.jsonl"));
    env.set("XDG_CONFIG_HOME", base.join("cfg"));
    env.set("XDG_RUNTIME_DIR", base.join("run"));
    env.set("XDG_DATA_HOME", base.join("data"));
    let rt = tokio::runtime::Builder::new_multi_thread().enable_all().build().unwrap();
    rt.block_on(run(base.canonicalize().unwrap()));
    drop(rt);
    let _ = std::fs::remove_dir_all(&base);
}

/// What the fake OpenRouter was asked, by path.
type Asked = Arc<Mutex<Vec<(String, Value)>>>;

/// OpenRouter's endpoints and HeyGen's speech: recognition hears WORDS, speech is 200 ms of tone per piece.
/// HeyGen speaks the first piece, then answers 402 as an account out of credit does.
async fn fake_openrouter(asked: Asked) -> u16 {
    let route = |path: &'static str, asked: Asked| {
        axum::routing::post(move |body: axum::Json<Value>| {
            let asked = asked.clone();
            async move {
                let n = {
                    let mut asked = asked.lock().unwrap();
                    asked.push((path.to_string(), body.0.clone()));
                    asked.iter().filter(|(p, _)| p == path).count()
                };
                match path {
                    "heygen" if n > 1 => (
                        axum::http::StatusCode::PAYMENT_REQUIRED,
                        axum::Json(json!({"error": {"code": "insufficient_credit"}})),
                    )
                        .into_response(),
                    "speech" | "heygen" => {
                        let pcm: Vec<u8> = (0..3200i32)
                            .flat_map(|i| (((f64::from(i) * 0.2).sin() * 8000.0) as i16).to_le_bytes())
                            .collect();
                        ([("content-type", "audio/pcm;rate=16000;channels=1")], pcm).into_response()
                    }
                    _ => {
                        // A clause of under 1.8 s, pre-roll and pause included, is the half sentence.
                        let wav = body.0["input_audio"]["data"].as_str().map_or(0, str::len) * 3 / 4;
                        let secs = |tenths: usize| 44 + 32_000 * tenths / 10;
                        let text = match wav {
                            n if n < secs(18) => HALF,
                            n if n < secs(30) => WORDS,
                            n if n < secs(40) => MUTE,
                            _ => BYE,
                        };
                        axum::Json(json!({"text": text})).into_response()
                    }
                }
            }
        })
    };
    use axum::response::IntoResponse;
    let app = axum::Router::new()
        .route("/api/v1/audio/transcriptions", route("asr", asked.clone()))
        .route("/api/v1/audio/speech", route("speech", asked.clone()))
        .route("/v3/models/audio/tts/stream", route("heygen", asked.clone()));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    port
}

/// 20 ms frames of PCM16: room noise, or speech-loud tone.
fn frames(ms: u32, loud: bool) -> Vec<Vec<u8>> {
    let amp = if loud { 9000.0 } else { 60.0 };
    (0..ms / 20)
        .map(|f| (0..320).flat_map(|i| (((f64::from(f * 320 + i) * 0.12).sin() * amp) as i16).to_le_bytes()).collect())
        .collect()
}

async fn run(base: PathBuf) {
    let asked: Asked = Arc::new(Mutex::new(vec![]));
    let port = fake_openrouter(asked.clone()).await;
    std::fs::write(base.join("keys/or"), "sk-or-test\n").unwrap();
    std::fs::write(base.join("keys/heygen"), "hg-test\n").unwrap();
    let asr: toml::Table =
        format!("key_file = \"{}/keys/or\"\nurl = \"http://127.0.0.1:{port}/api/v1/\"\n", base.display())
            .parse()
            .unwrap();
    let asr = seimei_core::asr::Asr::new(
        seimei_core::asr::Config::from_toml(Some(&toml::Value::Table(asr))),
        &base.join("state"),
    );
    let voice: toml::Table = format!(
        "on = true\nengine = \"direct\"\nheygen_voice = \"voice-a\"\nheygen_key_file = \"{}/keys/heygen\"\nheygen_url = \"http://127.0.0.1:{port}\"\n",
        base.display()
    )
    .parse()
    .unwrap();
    let app = Arc::new(app_full(
        &base.join("state"),
        &base.join("work"),
        "",
        seimei_core::voice::Config::from_toml(Some(&toml::Value::Table(voice))),
        Some(asr),
    ));
    let added = app.board.lock().unwrap().tool(&json!({"action": "add", "title": "lantern benchmark",
        "project": "bench", "owner": "you"}));
    assert!(!added.1, "{added:?}");
    tokio::spawn(app.dispatcher.clone().run());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let server = listener.local_addr().unwrap().port();
    let router = seimei_server::router(app.clone());
    tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    let from = app.events.last_id();

    let (sock, _) = tokio_tungstenite::connect_async(format!("ws://127.0.0.1:{server}/api/voice/ws")).await.unwrap();
    let (mut tx, mut rx) = sock.split();
    let got: Arc<Mutex<(Vec<Value>, usize)>> = Arc::default();
    let reader = {
        let got = got.clone();
        tokio::spawn(async move {
            while let Some(Ok(msg)) = rx.next().await {
                match msg {
                    Message::Binary(b) => got.lock().unwrap().1 += b.len(),
                    Message::Text(t) => {
                        // Each message notes how much audio came before it.
                        let mut got = got.lock().unwrap();
                        let mut m: Value = serde_json::from_str(&t).unwrap();
                        m["_bytes"] = json!(got.1);
                        got.0.push(m);
                    }
                    Message::Close(_) => break,
                    _ => {}
                }
            }
        })
    };
    // In real time, so pre-think's guess lands while the user still talks: a 1.6 s turn gets a window at 1.2 s of its clause.
    let mut talk = frames(1000, false);
    talk.extend(frames(1600, true));
    talk.extend(frames(1400, false));
    for f in talk {
        tx.send(Message::Binary(f.into())).await.unwrap();
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let msgs = || got.lock().unwrap().0.clone();
    let said = |who: &str| msgs().into_iter().filter(|m| m["type"] == "said" && m["who"] == who).count();
    assert!(until(20, || said("partner") >= 1).await, "no reply ended: {:?}", msgs());

    // The first sound is the dispatcher's reply: no filler before it.
    let saying: Vec<String> =
        msgs().iter().filter(|m| m["type"] == "saying").map(|m| m["text"].as_str().unwrap().to_string()).collect();
    assert!(saying[0].starts_with("Echo"), "{saying:?}");
    // Audio goes down at the pace it plays.
    let want = 6400 * saying.len();
    assert!(until(10, || got.lock().unwrap().1 >= want).await, "each piece's 200 ms of audio went down");
    assert!(msgs().iter().any(|m| m["type"] == "said" && m["who"] == "user" && m["text"] == WORDS));

    // The dispatcher got the words straight from transcription (no pre-think lookups).
    let heard = std::fs::read_to_string(base.join("heard.jsonl")).unwrap_or_default();
    assert!(heard.contains(&format!("[voice call] {WORDS}")), "{heard}");
    assert!(!heard.contains("looked up while the user talked"), "{heard}");
    let speech: Vec<String> = (asked.lock().unwrap().iter())
        .filter(|(p, _)| p == "speech")
        .map(|(_, b)| b["input"].as_str().unwrap_or("").to_string())
        .collect();
    assert!(speech.iter().all(|s| !s.contains('[') && !s.contains('*')), "markdown was spoken: {speech:?}");
    // HeyGen spoke the first piece with the account's voice.
    let heygen: Vec<Value> =
        (asked.lock().unwrap().iter()).filter(|(p, _)| p == "heygen").map(|(_, b)| b.clone()).collect();
    assert!(
        heygen[0]["voice_id"] == "voice-a" && heygen[0]["text"].as_str().unwrap().starts_with("Echo"),
        "{heygen:?}"
    );

    // A second turn, once seimei is quiet, cut off by a barge while seimei speaks: the client hears a flush.
    assert!(until(20, || msgs().last().is_some_and(|m| m["state"] == "listening")).await, "{:?}", msgs());
    tokio::time::sleep(Duration::from_millis(400)).await;
    for f in frames(1600, true).into_iter().chain(frames(1400, false)) {
        tx.send(Message::Binary(f.into())).await.unwrap();
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(until(20, || msgs().iter().any(|m| m["state"] == "speaking")).await);
    assert!(until(20, || said("user") >= 2).await, "no second turn: {:?}", msgs());
    assert!(
        until(20, || msgs()
            .iter()
            .rev()
            .take_while(|m| m["type"] != "said" || m["who"] != "user")
            .any(|m| m["type"] == "saying"))
        .await
    );
    tx.send(Message::text(json!({"type": "barge"}).to_string())).await.unwrap();
    assert!(until(10, || msgs().iter().any(|m| m["type"] == "flush")).await, "no flush: {:?}", msgs());
    // After HeyGen's 402, bram on OpenRouter spoke the rest, and HeyGen rested.
    let by = |path: &str| asked.lock().unwrap().iter().filter(|(p, _)| p == path).count();
    assert!(by("heygen") == 2 && by("speech") >= 2, "heygen {}, openrouter {}", by("heygen"), by("speech"));

    // The words that cut the reply: a half sentence, a pause of 1.5 s, and the rest.
    // One turn, since the half trails off, and one message that completes the last one: the rest of the cut reply is not spoken.
    let flushed = msgs().iter().rposition(|m| m["type"] == "flush").unwrap();
    let before = said("user");
    let mut talk = frames(700, true);
    talk.extend(frames(1500, false));
    talk.extend(frames(1600, true));
    talk.extend(frames(1400, false));
    for f in talk {
        tx.send(Message::Binary(f.into())).await.unwrap();
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(until(20, || said("user") > before).await, "no third turn: {:?}", msgs());
    let since: Vec<Value> = msgs()[flushed..].to_vec();
    let third: Vec<&Value> = since.iter().filter(|m| m["type"] == "said" && m["who"] == "user").collect();
    assert_eq!(third.len(), 1, "the pause split the turn: {since:?}");
    assert_eq!(third[0]["text"], format!("{HALF} {WORDS}"));
    let first_said = since.iter().position(|m| m["type"] == "said" && m["who"] == "user").unwrap();
    assert!(!since[..first_said].iter().any(|m| m["type"] == "saying"), "the cut reply went on: {since:?}");
    let heard = std::fs::read_to_string(base.join("heard.jsonl")).unwrap_or_default();
    assert!(heard.contains("goes on from their last message"), "{heard}");
    assert_eq!(msgs().iter().filter(|m| m["type"] == "flush").count(), 1, "{:?}", msgs());

    // The user asks for quiet: the call pauses both ways right after the words before mute_call, with a tone.
    // The words after it only go to the chat, and the 2 s timer unmutes with a tone.
    assert!(until(20, || msgs().last().is_some_and(|m| m["state"] == "listening")).await, "{:?}", msgs());
    tokio::time::sleep(Duration::from_millis(400)).await;
    let before = msgs().len();
    for f in frames(2700, true).into_iter().chain(frames(1400, false)) {
        tx.send(Message::Binary(f.into())).await.unwrap();
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let muted = |on: bool, from: usize| msgs()[from..].iter().position(|m| m["type"] == "mute" && m["muted"] == on).map(|i| i + from);
    assert!(until(20, || muted(true, before).is_some()).await, "no mute: {:?}", &msgs()[before..]);
    let mute = muted(true, before).unwrap();
    let spoken: Vec<String> = msgs()[before..].iter().filter(|m| m["type"] == "saying").map(|m| m["text"].to_string()).collect();
    assert!(spoken.iter().any(|t| t.contains("muting you")), "the words before the mute: {spoken:?}");
    // The tone: two notes of 90 ms after the mute.
    let bytes = msgs()[mute]["_bytes"].as_u64().unwrap() as usize;
    assert!(until(5, || got.lock().unwrap().1 >= bytes + 2 * 16_000 * 18 / 100).await, "no tone");
    assert!(until(6, || muted(false, mute).is_some()).await, "the timer did not unmute: {:?}", &msgs()[mute..]);
    let spoken: Vec<String> = msgs()[before..].iter().filter(|m| m["type"] == "saying").map(|m| m["text"].to_string()).collect();
    assert!(!spoken.iter().any(|t| t.contains("Back in two")), "words after the mute were spoken: {spoken:?}");
    // The user's own button mutes, and a message they type unmutes.
    let unmuted = muted(false, mute).unwrap();
    tx.send(Message::text(json!({"type": "mute", "muted": true}).to_string())).await.unwrap();
    tokio::time::sleep(Duration::from_millis(300)).await;
    app.dispatcher.send("back now", &[], vec![], &[], None, None);
    assert!(until(10, || muted(false, unmuted + 1).is_some()).await, "the typed message did not unmute: {:?}", &msgs()[unmuted..]);

    // The user says bye: the dispatcher says its goodbye, then calls end_call; the call ends once the goodbye played, and the words after it are not spoken.
    assert!(until(20, || msgs().last().is_some_and(|m| m["state"] == "listening")).await, "{:?}", msgs());
    tokio::time::sleep(Duration::from_millis(400)).await;
    let before = msgs().len();
    for f in frames(4000, true).into_iter().chain(frames(1400, false)) {
        tx.send(Message::Binary(f.into())).await.unwrap();
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(until(20, || msgs().iter().any(|m| m["state"] == "ended")).await, "no hang up: {:?}", &msgs()[before..]);
    let bye: Vec<Value> = msgs()[before..].to_vec();
    let goodbye = bye.iter().position(|m| m["type"] == "saying" && m["text"].as_str().unwrap().contains("Bye")).expect("the goodbye was spoken");
    assert!(!bye.iter().any(|m| m["type"] == "saying" && m["text"].as_str().unwrap().contains("Hung up")), "words after end_call were spoken: {bye:?}");
    let ended = bye.iter().position(|m| m["state"] == "ended").unwrap();
    assert!(goodbye < ended, "the call ended before the goodbye: {bye:?}");
    assert!(tokio::time::timeout(Duration::from_secs(10), reader).await.is_ok(), "the socket stayed open");

    // The thread: the user's spoken words, seimei's reply to them, and the call's end.
    let evs = after(&app, from);
    let words: Vec<&Value> = evs.iter().filter(|e| e["type"] == "user" && e["spoken"] == true).collect();
    assert_eq!(words.len(), 5, "{evs:?}");
    assert_eq!(words[0]["text"], WORDS);
    assert_eq!(words[0]["voice"], true);
    let first = words[0]["id"].as_i64().unwrap();
    assert!(evs.iter().any(|e| e["type"] == "assistant" && e["re"] == first));
    assert!(until(10, || after(&app, from).iter().any(|e| e["type"] == "voice_end")).await);
}

/// Mock Google Gemini Live WebSocket (`gemini-transcribe-live-1`) and Gemini 3.8 TTS HTTP server.
async fn fake_google(seen_setup: Arc<Mutex<Vec<Value>>>, seen_tts: Arc<Mutex<Vec<Value>>>) -> u16 {
    use axum::extract::ws::{Message as WsMsg, WebSocketUpgrade};
    use axum::response::IntoResponse;

    let ws_handler = {
        let seen_setup = seen_setup.clone();
        move |ws: WebSocketUpgrade| {
            let seen_setup = seen_setup.clone();
            async move {
                ws.on_upgrade(move |mut sock| async move {
                    let Some(Ok(WsMsg::Text(first))) = sock.recv().await else { return };
                    let setup: Value = serde_json::from_str(&first).unwrap_or_default();
                    seen_setup.lock().unwrap().push(setup);
                    let _ = sock.send(WsMsg::Text(json!({"setupComplete": {}}).to_string().into())).await;
                    let mut chunks = 0usize;
                    while let Some(Ok(WsMsg::Text(t))) = sock.recv().await {
                        let v: Value = serde_json::from_str(&t).unwrap_or_default();
                        if v["realtimeInput"]["audio"].is_object() {
                            chunks += 1;
                            if chunks == 1 {
                                let _ = sock
                                    .send(WsMsg::Text(
                                        json!({"serverContent": {"interimInputTranscription": {"text": "Is the lantern"}}})
                                            .to_string()
                                            .into(),
                                    ))
                                    .await;
                            }
                        } else if v["realtimeInput"]["audioStreamEnd"] == true {
                            let _ = sock
                                .send(WsMsg::Text(
                                    json!({
                                        "serverContent": {
                                            "inputTranscription": {
                                                "text": WORDS,
                                                "finished": true
                                            },
                                            "turnComplete": true
                                        }
                                    })
                                    .to_string()
                                    .into(),
                                ))
                                .await;
                            break;
                        }
                    }
                })
            }
        }
    };

    let tts_handler = {
        let seen_tts = seen_tts.clone();
        move |body: axum::Json<Value>| {
            let seen_tts = seen_tts.clone();
            async move {
                seen_tts.lock().unwrap().push(body.0);
                // 200 ms at 24 kHz = 4800 samples -> resampled to 3200 samples (6400 bytes) at 16 kHz.
                let pcm24: Vec<u8> = (0..4800i32)
                    .flat_map(|i| (((f64::from(i) * 0.15).sin() * 8000.0) as i16).to_le_bytes())
                    .collect();
                let b64 = openssl::base64::encode_block(&pcm24);
                axum::Json(json!({
                    "candidates": [{
                        "content": {
                            "parts": [{
                                "inlineData": {
                                    "mimeType": "audio/L16;codec=pcm;rate=24000",
                                    "data": b64
                                }
                            }]
                        }
                    }]
                }))
                .into_response()
            }
        }
    };

    let app = axum::Router::new()
        .route("/ws", axum::routing::get(ws_handler))
        .route("/v1beta/models/gemini-3.8-flash-lite-tts:generateContent", axum::routing::post(tts_handler));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    port
}

#[test]
fn google_live_call_and_streaming_dictation() {
    let base = std::env::temp_dir().join(format!("seimei-google-voice-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    for d in ["state", "work", "agent", "cfg/seimei", "run", "data", "keys"] {
        std::fs::create_dir_all(base.join(d)).unwrap();
    }
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let mut env = crate::env::Env::lock();
    env.set("SEIMEI_CLAUDE", root.join("tests/fakes/claude.py"));
    env.set("CLAUDE_CONFIG_DIR", base.join("agent"));
    env.set("FAKE_CLAUDE_LOG", base.join("heard.jsonl"));
    env.set("XDG_CONFIG_HOME", base.join("cfg"));
    env.set("XDG_RUNTIME_DIR", base.join("run"));
    env.set("XDG_DATA_HOME", base.join("data"));
    let rt = tokio::runtime::Builder::new_multi_thread().enable_all().build().unwrap();
    rt.block_on(run_google(base.canonicalize().unwrap()));
    drop(rt);
    let _ = std::fs::remove_dir_all(&base);
}

async fn run_google(base: PathBuf) {
    let seen_setup: Arc<Mutex<Vec<Value>>> = Arc::default();
    let seen_tts: Arc<Mutex<Vec<Value>>> = Arc::default();
    let gport = fake_google(seen_setup.clone(), seen_tts.clone()).await;

    std::fs::write(base.join("keys/google.key"), "gm-fake-key\n").unwrap();
    std::fs::create_dir_all(base.join("state/asr")).unwrap();
    std::fs::write(base.join("state/asr/words.txt"), "seimei\nshikigami\n").unwrap();

    let asr_tbl: toml::Table = format!(
        "google_key_file = \"{}/keys/google.key\"\ngoogle_url = \"ws://127.0.0.1:{gport}/ws\"\nkey_file = \"{}/keys/missing\"\n",
        base.display(),
        base.display(),
    )
    .parse()
    .unwrap();
    let asr = seimei_core::asr::Asr::new(
        seimei_core::asr::Config::from_toml(Some(&toml::Value::Table(asr_tbl))),
        &base.join("state"),
    );
    let voice_tbl: toml::Table = format!(
        "on = true\nengine = \"direct\"\ngoogle_tts_url = \"http://127.0.0.1:{gport}\"\ngoogle_tts_voice = \"Zephyr\"\n"
    )
    .parse()
    .unwrap();
    let mut app = app_full(
        &base.join("state"),
        &base.join("work"),
        "",
        seimei_core::voice::Config::from_toml(Some(&toml::Value::Table(voice_tbl))),
        Some(asr),
    );
    app.origins.insert("http://localhost:8417".into());
    let app = Arc::new(app);
    tokio::spawn(app.dispatcher.clone().run());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let server = listener.local_addr().unwrap().port();
    let router = seimei_server::router(app.clone());
    tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    let state_dir = base.join("state");
    let app_sock = app.clone();
    tokio::spawn(async move { seimei_server::asr::serve_socket(app_sock, &state_dir).await });

    // 1. GET /api/asr reports enabled=true and streaming=true even without an OpenRouter key.
    let status: Value = reqwest::get(format!("http://127.0.0.1:{server}/api/asr")).await.unwrap().json().await.unwrap();
    assert_eq!(status["enabled"], true);
    assert_eq!(status["streaming"], true);

    // 2. Streaming dictation over GET /api/asr/ws emits ready, partial, final, done.
    let (sock, _) = tokio_tungstenite::connect_async(format!("ws://127.0.0.1:{server}/api/asr/ws")).await.unwrap();
    let (mut tx, mut rx) = sock.split();
    tx.send(Message::text(json!({"type": "start", "client": "web", "chat": "seimei"}).to_string()))
        .await
        .unwrap();
    let ready: Value = serde_json::from_str(rx.next().await.unwrap().unwrap().to_text().unwrap()).unwrap();
    assert_eq!(ready["type"], "ready");
    assert_eq!(ready["model"], "gemini-transcribe-live-1");
    for f in frames(200, true) {
        tx.send(Message::Binary(f.into())).await.unwrap();
    }
    tx.send(Message::text(json!({"type": "end"}).to_string())).await.unwrap();
    let mut asr_msgs = vec![];
    while let Some(Ok(Message::Text(t))) = rx.next().await {
        let m: Value = serde_json::from_str(&t).unwrap();
        let done = m["type"] == "done";
        asr_msgs.push(m);
        if done {
            break;
        }
    }
    assert!(asr_msgs.iter().any(|m| m["type"] == "partial" && m["text"] == "Is the lantern"), "{asr_msgs:?}");
    assert!(asr_msgs.iter().any(|m| m["type"] == "final" && m["text"] == WORDS), "{asr_msgs:?}");

    // 3. One-shot POST /api/asr works through gemini-transcribe-live-1.
    let wav_samples = vec![400i16; 3200];
    let data = (wav_samples.len() * 2) as u32;
    let mut wav = Vec::with_capacity(44 + data as usize);
    wav.extend_from_slice(b"RIFF");
    wav.extend_from_slice(&(36 + data).to_le_bytes());
    wav.extend_from_slice(b"WAVEfmt \x10\0\0\0\x01\0\x01\0");
    wav.extend_from_slice(&16_000u32.to_le_bytes());
    wav.extend_from_slice(&32_000u32.to_le_bytes());
    wav.extend_from_slice(b"\x02\0\x10\0data");
    wav.extend_from_slice(&data.to_le_bytes());
    wav.extend(wav_samples.iter().flat_map(|s| s.to_le_bytes()));
    let post_res: Value = reqwest::Client::new()
        .post(format!("http://127.0.0.1:{server}/api/asr"))
        .header("content-type", "audio/wav")
        .header("origin", "http://localhost:8417")
        .body(wav.clone())
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(post_res["text"], WORDS);
    assert_eq!(post_res["model"], "gemini-transcribe-live-1");

    // 4. Local Unix socket (<state>/asr.sock) still serves one-shot WAV transcription.
    let sock_path = base.join("state/asr.sock");
    assert!(until(5, || sock_path.exists()).await, "asr.sock did not appear");
    let mut us = tokio::net::UnixStream::connect(&sock_path).await.unwrap();
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let req = format!(
        "POST /asr HTTP/1.1\r\nhost: localhost\r\ncontent-type: audio/wav\r\ncontent-length: {}\r\nconnection: close\r\n\r\n",
        wav.len()
    );
    us.write_all(req.as_bytes()).await.unwrap();
    us.write_all(&wav).await.unwrap();
    let mut resp = Vec::new();
    us.read_to_end(&mut resp).await.unwrap();
    let resp_str = String::from_utf8_lossy(&resp);
    assert!(resp_str.contains(WORDS), "{resp_str}");

    // 5. Direct voice call over /api/voice/ws streams live to gemini-transcribe-live-1 and speaks via direct Gemini TTS.
    let (vsock, _) = tokio_tungstenite::connect_async(format!("ws://127.0.0.1:{server}/api/voice/ws")).await.unwrap();
    let (mut vtx, mut vrx) = vsock.split();
    let got: Arc<Mutex<(Vec<Value>, usize)>> = Arc::default();
    let reader = {
        let got = got.clone();
        tokio::spawn(async move {
            while let Some(Ok(msg)) = vrx.next().await {
                match msg {
                    Message::Binary(b) => got.lock().unwrap().1 += b.len(),
                    Message::Text(t) => got.lock().unwrap().0.push(serde_json::from_str(&t).unwrap()),
                    Message::Close(_) => break,
                    _ => {}
                }
            }
        })
    };
    let mut talk = frames(1000, false);
    talk.extend(frames(1000, true));
    talk.extend(frames(2700, false));
    for f in talk {
        vtx.send(Message::Binary(f.into())).await.unwrap();
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    let msgs = || got.lock().unwrap().0.clone();
    assert!(
        until(20, || msgs().iter().any(|m| m["type"] == "said" && m["who"] == "partner")).await,
        "no partner reply: {:?}",
        msgs()
    );
    assert!(msgs().iter().any(|m| m["type"] == "said" && m["who"] == "user" && m["text"] == WORDS));
    assert!(until(10, || got.lock().unwrap().1 >= 6400).await, "no resampled TTS audio received");
    assert!(seen_tts.lock().unwrap().iter().any(|b| b["generationConfig"]["speechConfig"]["voiceConfig"]["prebuiltVoiceConfig"]["voiceName"] == "Zephyr"));
    assert!(seen_setup.lock().unwrap().iter().any(|s| s["setup"]["inputAudioTranscription"]["customVocabulary"].as_array().is_some_and(|a| a.iter().any(|v| v == "seimei"))));
    let _ = vtx.send(Message::text(json!({"type": "end"}).to_string())).await;
    let _ = tokio::time::timeout(Duration::from_secs(5), reader).await;
}

#[test]
fn native_audio_call_inline_acp_and_voice_notes() {
    let base = std::env::temp_dir().join(format!("seimei-native-audio-acp-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    for d in ["state", "work", "fake", "agent", "cfg/seimei", "run", "data", "keys"] {
        std::fs::create_dir_all(base.join(d)).unwrap();
    }
    let mut env = crate::env::Env::lock();
    env.set("CLAUDE_CONFIG_DIR", base.join("agent"));
    env.set("XDG_CONFIG_HOME", base.join("cfg"));
    env.set("XDG_RUNTIME_DIR", base.join("run"));
    env.set("XDG_DATA_HOME", base.join("data"));
    let rt = tokio::runtime::Builder::new_multi_thread().enable_all().build().unwrap();
    rt.block_on(run_native_acp(base.canonicalize().unwrap()));
    drop(rt);
    let _ = std::fs::remove_dir_all(&base);
}

async fn run_native_acp(base: PathBuf) {
    use std::collections::BTreeMap;
    use seimei_core::workers::Agent;

    let seen_setup: Arc<Mutex<Vec<Value>>> = Arc::default();
    let seen_tts: Arc<Mutex<Vec<Value>>> = Arc::default();
    let gport = fake_google(seen_setup.clone(), seen_tts.clone()).await;

    std::fs::write(base.join("keys/google.key"), "gm-fake-key\n").unwrap();
    // No ASR key at all: only [asr] mode = "voice_note" and [voice] native_audio = true + google_key_file for TTS.
    let asr_tbl: toml::Table = format!(
        "mode = \"voice_note\"\nkey_file = \"{}/keys/missing\"\n",
        base.display(),
    )
    .parse()
    .unwrap();
    let asr = seimei_core::asr::Asr::new(
        seimei_core::asr::Config::from_toml(Some(&toml::Value::Table(asr_tbl))),
        &base.join("state"),
    );
    let voice_tbl: toml::Table = format!(
        "on = true\nengine = \"direct\"\nnative_audio = true\ngoogle_key_file = \"{}/keys/google.key\"\ngoogle_tts_url = \"http://127.0.0.1:{gport}\"\ngoogle_tts_voice = \"voice_3b5ubukohd9w\"\n",
        base.display(),
    )
    .parse()
    .unwrap();
    let mut app = app_full(
        &base.join("state"),
        &base.join("work"),
        "harness = \"acp:fake\"",
        seimei_core::voice::Config::from_toml(Some(&toml::Value::Table(voice_tbl))),
        Some(asr),
    );
    app.origins.insert("http://localhost:8417".into());
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..").canonicalize().unwrap();
    let fake = base.join("fake");
    let agent = Agent {
        command: root.join("tests/fakes/acp.py").display().to_string(),
        args: vec![],
        env: vec![
            ("FAKE_ACP_DIR".into(), fake.display().to_string()),
            ("FAKE_ACP_LOG".into(), fake.join("log.jsonl").display().to_string()),
            ("FAKE_ACP_AUDIO".into(), "1".into()),
        ],
        protocol: "acp".into(),
        ..Agent::default()
    };
    app.pool.agents.set(BTreeMap::from([("fake".to_string(), agent)])).unwrap();
    let app = Arc::new(app);
    tokio::spawn(app.dispatcher.clone().run());
    assert!(until(15, || app.dispatcher.takes_audio()).await, "ACP dispatcher did not advertise takes_audio()");

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let server = listener.local_addr().unwrap().port();
    let router = seimei_server::router(app.clone());
    tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });

    // 1. GET /api/asr reports enabled=true, streaming=false, mode="voice_note" with no ASR API key.
    let status: Value = reqwest::get(format!("http://127.0.0.1:{server}/api/asr")).await.unwrap().json().await.unwrap();
    assert_eq!(status["enabled"], true);
    assert_eq!(status["streaming"], false);
    assert_eq!(status["mode"], "voice_note");

    // 2. Composer voice note: upload WAV via /api/upload and post via /api/send -> delivered inline as audio/wav to ACP.
    let wav_samples = vec![500i16; 3200];
    let data = (wav_samples.len() * 2) as u32;
    let mut wav = Vec::with_capacity(44 + data as usize);
    wav.extend_from_slice(b"RIFF");
    wav.extend_from_slice(&(36 + data).to_le_bytes());
    wav.extend_from_slice(b"WAVEfmt \x10\0\0\0\x01\0\x01\0");
    wav.extend_from_slice(&16_000u32.to_le_bytes());
    wav.extend_from_slice(&32_000u32.to_le_bytes());
    wav.extend_from_slice(b"\x02\0\x10\0data");
    wav.extend_from_slice(&data.to_le_bytes());
    wav.extend(wav_samples.iter().flat_map(|s| s.to_le_bytes()));
    let client = reqwest::Client::new();
    let up: Value = client
        .post(format!("http://127.0.0.1:{server}/api/upload?name=voice-note.wav"))
        .header("content-type", "application/octet-stream")
        .header("origin", "http://localhost:8417")
        .body(wav)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let up_id = up["id"].as_str().unwrap().to_string();
    let from = app.events.last_id();
    let send_resp = client
        .post(format!("http://127.0.0.1:{server}/api/send"))
        .header("content-type", "application/json")
        .header("origin", "http://localhost:8417")
        .json(&json!({"text": "", "files": [up_id]}))
        .send()
        .await
        .unwrap();
    assert!(send_resp.status().is_success());
    assert!(
        until(15, || {
            after(&app, from).iter().any(|e| e["type"] == "assistant" && e["text"].as_str().unwrap_or("").contains("audio(audio/wav"))
        })
        .await,
        "voice note was not delivered inline: {:?}",
        after(&app, from)
    );

    // 3. Direct native-audio call over /api/voice/ws -> zero ASR calls, inline audio/wav to ACP, direct Gemini TTS with custom voice ID.
    let from_call = app.events.last_id();
    let (vsock, _) = tokio_tungstenite::connect_async(format!("ws://127.0.0.1:{server}/api/voice/ws")).await.unwrap();
    let (mut vtx, mut vrx) = vsock.split();
    let got: Arc<Mutex<(Vec<Value>, usize)>> = Arc::default();
    let reader = {
        let got = got.clone();
        tokio::spawn(async move {
            while let Some(Ok(msg)) = vrx.next().await {
                match msg {
                    Message::Binary(b) => got.lock().unwrap().1 += b.len(),
                    Message::Text(t) => got.lock().unwrap().0.push(serde_json::from_str(&t).unwrap()),
                    Message::Close(_) => break,
                    _ => {}
                }
            }
        })
    };
    let mut talk = frames(1000, false);
    talk.extend(frames(900, true));
    talk.extend(frames(1600, false));
    for f in talk {
        vtx.send(Message::Binary(f.into())).await.unwrap();
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    let msgs = || got.lock().unwrap().0.clone();
    assert!(
        until(20, || msgs().iter().any(|m| m["type"] == "said" && m["who"] == "partner")).await,
        "no partner reply on native audio call: {:?}",
        msgs()
    );
    assert!(seen_setup.lock().unwrap().is_empty(), "zero ASR calls expected in native_audio mode");
    assert!(until(10, || got.lock().unwrap().1 >= 6400).await, "no TTS audio received");
    assert!(seen_tts.lock().unwrap().iter().any(|b| {
        b["generationConfig"]["speechConfig"]["voiceConfig"]["prebuiltVoiceConfig"]["voiceName"] == "voice_3b5ubukohd9w"
    }));
    let evs = after(&app, from_call);
    assert!(
        evs.iter().any(|e| {
            e["type"] == "user"
                && e["spoken"] == true
                && e["text"] == "[voice message]"
                && e["files"].as_array().is_some_and(|f| !f.is_empty())
        }),
        "chat event should include audio attachment: {evs:?}"
    );
    assert!(
        evs.iter().any(|e| e["type"] == "assistant" && e["text"].as_str().unwrap_or("").contains("audio(audio/wav")),
        "ACP dispatcher did not receive inline audio block: {evs:?}"
    );
    let _ = vtx.send(Message::text(json!({"type": "end"}).to_string())).await;
    let _ = tokio::time::timeout(Duration::from_secs(5), reader).await;
}

#[test]
fn native_audio_call_falls_back_to_read_file_path() {
    let base = std::env::temp_dir().join(format!("seimei-native-audio-path-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    for d in ["state", "work", "agent", "cfg/seimei", "run", "data", "keys"] {
        std::fs::create_dir_all(base.join(d)).unwrap();
    }
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let mut env = crate::env::Env::lock();
    env.set("SEIMEI_CLAUDE", root.join("tests/fakes/claude.py"));
    env.set("CLAUDE_CONFIG_DIR", base.join("agent"));
    env.set("FAKE_CLAUDE_LOG", base.join("heard.jsonl"));
    env.set("XDG_CONFIG_HOME", base.join("cfg"));
    env.set("XDG_RUNTIME_DIR", base.join("run"));
    env.set("XDG_DATA_HOME", base.join("data"));
    let rt = tokio::runtime::Builder::new_multi_thread().enable_all().build().unwrap();
    rt.block_on(run_native_path(base.canonicalize().unwrap()));
    drop(rt);
    let _ = std::fs::remove_dir_all(&base);
}

async fn run_native_path(base: PathBuf) {
    let seen_setup: Arc<Mutex<Vec<Value>>> = Arc::default();
    let seen_tts: Arc<Mutex<Vec<Value>>> = Arc::default();
    let gport = fake_google(seen_setup.clone(), seen_tts.clone()).await;
    std::fs::write(base.join("keys/google.key"), "gm-fake-key\n").unwrap();
    let voice_tbl: toml::Table = format!(
        "on = true\nengine = \"direct\"\nnative_audio = true\ngoogle_key_file = \"{}/keys/google.key\"\ngoogle_tts_url = \"http://127.0.0.1:{gport}\"\ngoogle_tts_voice = \"voice_3b5ubukohd9w\"\n",
        base.display(),
    )
    .parse()
    .unwrap();
    let app = Arc::new(app_full(
        &base.join("state"),
        &base.join("work"),
        "",
        seimei_core::voice::Config::from_toml(Some(&toml::Value::Table(voice_tbl))),
        None,
    ));
    tokio::spawn(app.dispatcher.clone().run());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let server = listener.local_addr().unwrap().port();
    let router = seimei_server::router(app.clone());
    tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });

    let (vsock, _) = tokio_tungstenite::connect_async(format!("ws://127.0.0.1:{server}/api/voice/ws")).await.unwrap();
    let (mut vtx, mut vrx) = vsock.split();
    let got: Arc<Mutex<(Vec<Value>, usize)>> = Arc::default();
    let reader = {
        let got = got.clone();
        tokio::spawn(async move {
            while let Some(Ok(msg)) = vrx.next().await {
                match msg {
                    Message::Binary(b) => got.lock().unwrap().1 += b.len(),
                    Message::Text(t) => got.lock().unwrap().0.push(serde_json::from_str(&t).unwrap()),
                    Message::Close(_) => break,
                    _ => {}
                }
            }
        })
    };
    let mut talk = frames(1000, false);
    talk.extend(frames(900, true));
    talk.extend(frames(1600, false));
    for f in talk {
        vtx.send(Message::Binary(f.into())).await.unwrap();
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    let msgs = || got.lock().unwrap().0.clone();
    assert!(until(20, || msgs().iter().any(|m| m["type"] == "said" && m["who"] == "partner")).await, "{:?}", msgs());
    assert!(seen_setup.lock().unwrap().is_empty());
    let heard = std::fs::read_to_string(base.join("heard.jsonl")).unwrap_or_default();
    assert!(heard.contains("with read_file and answer directly in spoken style") && heard.contains("voice-call.wav"), "{heard}");
    assert!(seen_tts.lock().unwrap().iter().any(|b| {
        b["generationConfig"]["speechConfig"]["voiceConfig"]["prebuiltVoiceConfig"]["voiceName"] == "voice_3b5ubukohd9w"
    }));
    let _ = vtx.send(Message::text(json!({"type": "end"}).to_string())).await;
    let _ = tokio::time::timeout(Duration::from_secs(5), reader).await;
}
