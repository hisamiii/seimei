//! A direct voice call through /api/voice/ws (docs/voice-direct.md), with the fake agent CLI as the dispatcher.
//! Covers both OpenRouter ASR + Gemini TTS and direct Google Gemini Live (`gemini-transcribe-live-1`) + Gemini 3.8 TTS, plus streaming dictation (`/api/asr/ws`), `POST /api/asr` and `asr.sock`.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::response::IntoResponse;
use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use tokio_tungstenite::tungstenite::Message;

use crate::dispatcher::{after, app_full, until};

const WORDS: &str = "Is the lantern benchmark done? Also tell me what the board says about the kiln run, the open tasks, the release notes, the recent test runs, and whether any shikigami left a summary waiting in the thread before we wrap up today.";
const HALF: &str = "and the kiln, like";
const MUTE: &str = "Hold on, mute for a sec.";
const BYE: &str = "Okay, that's all for now, bye.";

type Asked = Arc<Mutex<Vec<(String, Value)>>>;
type WsGot = Arc<Mutex<(Vec<Value>, usize)>>;

fn run_voice_test<F, Fut>(tag: &str, use_fake_cli: bool, f: F)
where
    F: FnOnce(PathBuf) -> Fut,
    Fut: std::future::Future<Output = ()>,
{
    let base = std::env::temp_dir().join(format!("seimei-voice-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    for d in ["state", "work", "fake", "agent", "cfg/seimei", "run", "data", "keys"] {
        std::fs::create_dir_all(base.join(d)).unwrap();
    }
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let mut env = crate::env::Env::lock();
    if use_fake_cli {
        env.set("SEIMEI_CLAUDE", root.join("tests/fakes/claude.py"));
        env.set("FAKE_CLAUDE_LOG", base.join("heard.jsonl"));
    }
    env.set("CLAUDE_CONFIG_DIR", base.join("agent"));
    env.set("XDG_CONFIG_HOME", base.join("cfg"));
    env.set("XDG_RUNTIME_DIR", base.join("run"));
    env.set("XDG_DATA_HOME", base.join("data"));
    let rt = tokio::runtime::Builder::new_multi_thread().enable_all().build().unwrap();
    rt.block_on(f(base.canonicalize().unwrap()));
    drop(rt);
    let _ = std::fs::remove_dir_all(&base);
}

fn tts_tone_response() -> axum::response::Response {
    let pcm24: Vec<u8> = (0..4800i32).flat_map(|i| (((f64::from(i) * 0.15).sin() * 8000.0) as i16).to_le_bytes()).collect();
    let b64 = openssl::base64::encode_block(&pcm24);
    axum::Json(json!({"candidates": [{"content": {"parts": [{"inlineData": {"mimeType": "audio/L16;codec=pcm;rate=24000", "data": b64}}]}}]})).into_response()
}

fn frames(ms: u32, loud: bool) -> Vec<Vec<u8>> {
    let amp = if loud { 9000.0 } else { 60.0 };
    (0..ms / 20)
        .map(|f| (0..320).flat_map(|i| (((f64::from(f * 320 + i) * 0.12).sin() * amp) as i16).to_le_bytes()).collect())
        .collect()
}

fn make_wav(sample: i16) -> Vec<u8> {
    let samples = vec![sample; 3200];
    let data = (samples.len() * 2) as u32;
    let mut wav = Vec::with_capacity(44 + data as usize);
    wav.extend_from_slice(b"RIFF");
    wav.extend_from_slice(&(36 + data).to_le_bytes());
    wav.extend_from_slice(b"WAVEfmt \x10\0\0\0\x01\0\x01\0");
    wav.extend_from_slice(&16_000u32.to_le_bytes());
    wav.extend_from_slice(&32_000u32.to_le_bytes());
    wav.extend_from_slice(b"\x02\0\x10\0data");
    wav.extend_from_slice(&data.to_le_bytes());
    wav.extend(samples.iter().flat_map(|s| s.to_le_bytes()));
    wav
}

async fn serve_router(app: axum::Router) -> u16 {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    port
}

async fn start_app_server(app: Arc<seimei_server::App>) -> u16 {
    tokio::spawn(app.dispatcher.clone().run());
    serve_router(seimei_server::router(app)).await
}

fn parse_asr(base: &Path, src: &str) -> Arc<seimei_core::asr::Asr> {
    let tbl: toml::Table = src.parse().unwrap();
    seimei_core::asr::Asr::new(seimei_core::asr::Config::from_toml(Some(&toml::Value::Table(tbl))), &base.join("state"))
}

fn parse_voice(src: &str) -> seimei_core::voice::Config {
    let tbl: toml::Table = src.parse().unwrap();
    seimei_core::voice::Config::from_toml(Some(&toml::Value::Table(tbl)))
}

async fn connect_voice_ws(
    server: u16,
    stamp_bytes: bool,
) -> (
    futures_util::stream::SplitSink<tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>, Message>,
    WsGot,
    tokio::task::JoinHandle<()>,
) {
    let (sock, _) = tokio_tungstenite::connect_async(format!("ws://127.0.0.1:{server}/api/voice/ws")).await.unwrap();
    let (tx, mut rx) = sock.split();
    let got: WsGot = Arc::default();
    let g = got.clone();
    let reader = tokio::spawn(async move {
        while let Some(Ok(msg)) = rx.next().await {
            match msg {
                Message::Binary(b) => g.lock().unwrap().1 += b.len(),
                Message::Text(t) => {
                    let mut g = g.lock().unwrap();
                    let mut m: Value = serde_json::from_str(&t).unwrap();
                    if stamp_bytes { m["_bytes"] = json!(g.1); }
                    g.0.push(m);
                }
                Message::Close(_) => break,
                _ => {}
            }
        }
    });
    (tx, got, reader)
}

async fn send_audio(
    tx: &mut futures_util::stream::SplitSink<tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>, Message>,
    segs: &[(u32, bool)],
    pace_ms: u64,
) {
    for &(ms, loud) in segs {
        for f in frames(ms, loud) {
            tx.send(Message::Binary(f.into())).await.unwrap();
            if pace_ms > 0 { tokio::time::sleep(Duration::from_millis(pace_ms)).await; }
        }
    }
}

async fn fake_openrouter(asked: Asked) -> u16 {
    let route = |path: &'static str, asked: Asked| {
        axum::routing::post(move |body: axum::Json<Value>| {
            let asked = asked.clone();
            async move {
                asked.lock().unwrap().push((path.to_string(), body.0.clone()));
                if path == "speech" {
                    return tts_tone_response();
                }
                let wav = body.0["input_audio"]["data"].as_str().map_or(0, str::len) * 3 / 4;
                let secs = |t: usize| 44 + 32_000 * t / 10;
                let text = match wav { n if n < secs(18) => HALF, n if n < secs(30) => WORDS, n if n < secs(40) => MUTE, _ => BYE };
                axum::Json(json!({"text": text})).into_response()
            }
        })
    };
    serve_router(
        axum::Router::new()
            .route("/api/v1/audio/transcriptions", route("asr", asked.clone()))
            .route("/v1beta/models/gemini-3.8-flash-lite-tts:generateContent", route("speech", asked)),
    )
    .await
}

async fn fake_google(seen_setup: Arc<Mutex<Vec<Value>>>, seen_tts: Arc<Mutex<Vec<Value>>>) -> u16 {
    use axum::extract::ws::{Message as WsMsg, WebSocketUpgrade};
    let ws_handler = move |ws: WebSocketUpgrade| {
        let seen_setup = seen_setup.clone();
        async move {
            ws.on_upgrade(move |mut sock| async move {
                let Some(Ok(WsMsg::Text(first))) = sock.recv().await else { return };
                seen_setup.lock().unwrap().push(serde_json::from_str(&first).unwrap_or_default());
                let _ = sock.send(WsMsg::Text(json!({"setupComplete": {}}).to_string().into())).await;
                let mut chunks = 0usize;
                while let Some(Ok(WsMsg::Text(t))) = sock.recv().await {
                    let v: Value = serde_json::from_str(&t).unwrap_or_default();
                    if v["realtimeInput"]["audio"].is_object() {
                        chunks += 1;
                        if chunks == 1 {
                            let _ = sock.send(WsMsg::Text(json!({"serverContent": {"interimInputTranscription": {"text": "Is the lantern"}}}).to_string().into())).await;
                        }
                    } else if v["realtimeInput"]["audioStreamEnd"] == true {
                        let _ = sock.send(WsMsg::Text(json!({"serverContent": {"inputTranscription": {"text": WORDS, "finished": true}, "turnComplete": true}}).to_string().into())).await;
                        break;
                    }
                }
            })
        }
    };
    let tts_handler = move |body: axum::Json<Value>| {
        let seen_tts = seen_tts.clone();
        async move { seen_tts.lock().unwrap().push(body.0); tts_tone_response() }
    };
    serve_router(
        axum::Router::new()
            .route("/ws", axum::routing::get(ws_handler))
            .route("/v1beta/models/gemini-3.8-flash-lite-tts:generateContent", axum::routing::post(tts_handler)),
    )
    .await
}

#[test]
fn a_direct_voice_call_on_the_fakes() {
    run_voice_test("direct", true, |base| async move {
        let asked: Asked = Arc::default();
        let port = fake_openrouter(asked.clone()).await;
        std::fs::write(base.join("keys/or"), "sk-or-test\n").unwrap();
        std::fs::write(base.join("keys/google"), "gm-test\n").unwrap();
        let asr = parse_asr(&base, &format!("key_file = \"{}/keys/or\"\nurl = \"http://127.0.0.1:{port}/api/v1/\"\ngoogle_key_file = \"{}/keys/google\"\ngoogle_url = \"\"\n", base.display(), base.display()));
        let voice = parse_voice(&format!("on = true\nengine = \"direct\"\ngoogle_tts_voice = \"Zephyr\"\ngoogle_tts_key_file = \"{}/keys/google\"\ngoogle_tts_url = \"http://127.0.0.1:{port}\"\n", base.display()));
        let app = Arc::new(app_full(&base.join("state"), &base.join("work"), "", voice, Some(asr)));
        assert!(!app.board.lock().unwrap().tool(&json!({"action": "add", "title": "lantern benchmark", "project": "bench", "owner": "you"})).1);
        let server = start_app_server(app.clone()).await;
        let from = app.events.last_id();

        let (mut tx, got, reader) = connect_voice_ws(server, true).await;
        send_audio(&mut tx, &[(1000, false), (1600, true), (1400, false)], 20).await;
        let msgs = || got.lock().unwrap().0.clone();
        let said = |who: &str| msgs().into_iter().filter(|m| m["type"] == "said" && m["who"] == who).count();
        assert!(until(20, || said("partner") >= 1).await, "{:?}", msgs());

        let saying: Vec<String> = msgs().iter().filter(|m| m["type"] == "saying").map(|m| m["text"].as_str().unwrap().to_string()).collect();
        assert!(saying[0].starts_with("Echo"), "{saying:?}");
        assert!(until(10, || got.lock().unwrap().1 >= 6400 * saying.len()).await);
        assert!(msgs().iter().any(|m| m["type"] == "said" && m["who"] == "user" && m["text"] == WORDS));
        let heard = std::fs::read_to_string(base.join("heard.jsonl")).unwrap_or_default();
        assert!(heard.contains(&format!("[voice call] {WORDS}")) && !heard.contains("looked up while the user talked"));
        let speech: Vec<String> = asked.lock().unwrap().iter().filter(|(p, _)| p == "speech").map(|(_, b)| b["contents"][0]["parts"][0]["text"].as_str().unwrap_or("").to_string()).collect();
        assert!(!speech.is_empty() && speech[0].starts_with("Echo") && speech.iter().all(|s| !s.contains('[') && !s.contains('*')));

        // Second turn cut off by barge -> flush.
        assert!(until(20, || msgs().last().is_some_and(|m| m["state"] == "listening")).await);
        tokio::time::sleep(Duration::from_millis(400)).await;
        send_audio(&mut tx, &[(1600, true), (1400, false)], 20).await;
        assert!(until(20, || msgs().iter().any(|m| m["state"] == "speaking")).await);
        assert!(until(20, || said("user") >= 2).await);
        assert!(until(20, || msgs().iter().rev().take_while(|m| m["type"] != "said" || m["who"] != "user").any(|m| m["type"] == "saying")).await);
        tx.send(Message::text(json!({"type": "barge"}).to_string())).await.unwrap();
        assert!(until(10, || msgs().iter().any(|m| m["type"] == "flush")).await);
        assert!(asked.lock().unwrap().iter().filter(|(p, _)| p == "speech").count() >= 2);

        // Half sentence + 1.5s pause + rest -> one combined turn.
        let flushed = msgs().iter().rposition(|m| m["type"] == "flush").unwrap();
        let before = said("user");
        send_audio(&mut tx, &[(700, true), (1500, false), (1600, true), (1400, false)], 20).await;
        assert!(until(20, || said("user") > before).await);
        let since: Vec<Value> = msgs()[flushed..].to_vec();
        let third: Vec<&Value> = since.iter().filter(|m| m["type"] == "said" && m["who"] == "user").collect();
        assert_eq!((third.len(), &third[0]["text"]), (1, &json!(format!("{HALF} {WORDS}"))));
        let first_said = since.iter().position(|m| m["type"] == "said" && m["who"] == "user").unwrap();
        assert!(!since[..first_said].iter().any(|m| m["type"] == "saying"));
        assert!(std::fs::read_to_string(base.join("heard.jsonl")).unwrap_or_default().contains("goes on from their last message"));
        assert_eq!(msgs().iter().filter(|m| m["type"] == "flush").count(), 1);

        // Mute call + timer unmute + manual mute + typed unmute.
        assert!(until(20, || msgs().last().is_some_and(|m| m["state"] == "listening")).await);
        tokio::time::sleep(Duration::from_millis(400)).await;
        let before = msgs().len();
        send_audio(&mut tx, &[(2700, true), (1400, false)], 20).await;
        let muted = |on: bool, from: usize| msgs()[from..].iter().position(|m| m["type"] == "mute" && m["muted"] == on).map(|i| i + from);
        assert!(until(20, || muted(true, before).is_some()).await);
        let mute = muted(true, before).unwrap();
        let spoken: Vec<String> = msgs()[before..].iter().filter(|m| m["type"] == "saying").map(|m| m["text"].to_string()).collect();
        assert!(spoken.iter().any(|t| t.contains("muting you")));
        let bytes = msgs()[mute]["_bytes"].as_u64().unwrap() as usize;
        assert!(until(5, || got.lock().unwrap().1 >= bytes + 2 * 16_000 * 18 / 100).await);
        assert!(until(6, || muted(false, mute).is_some()).await);
        assert!(!msgs()[before..].iter().filter(|m| m["type"] == "saying").any(|m| m["text"].to_string().contains("Back in two")));
        let unmuted = muted(false, mute).unwrap();
        tx.send(Message::text(json!({"type": "mute", "muted": true}).to_string())).await.unwrap();
        tokio::time::sleep(Duration::from_millis(300)).await;
        app.dispatcher.send("back now", &[], vec![], &[], None, None);
        assert!(until(10, || muted(false, unmuted + 1).is_some()).await);

        // Goodbye -> end_call after goodbye plays.
        assert!(until(20, || msgs().last().is_some_and(|m| m["state"] == "listening")).await);
        tokio::time::sleep(Duration::from_millis(400)).await;
        let before = msgs().len();
        send_audio(&mut tx, &[(4000, true), (1400, false)], 20).await;
        assert!(until(20, || msgs().iter().any(|m| m["state"] == "ended")).await);
        let bye: Vec<Value> = msgs()[before..].to_vec();
        let goodbye = bye.iter().position(|m| m["type"] == "saying" && m["text"].as_str().unwrap().contains("Bye")).unwrap();
        assert!(!bye.iter().any(|m| m["type"] == "saying" && m["text"].as_str().unwrap().contains("Hung up")));
        assert!(goodbye < bye.iter().position(|m| m["state"] == "ended").unwrap());
        assert!(tokio::time::timeout(Duration::from_secs(10), reader).await.is_ok());

        let evs = after(&app, from);
        let words: Vec<&Value> = evs.iter().filter(|e| e["type"] == "user" && e["spoken"] == true).collect();
        assert_eq!((words.len(), &words[0]["text"], &words[0]["voice"]), (5, &json!(WORDS), &json!(true)));
        let first = words[0]["id"].as_i64().unwrap();
        assert!(evs.iter().any(|e| e["type"] == "assistant" && e["re"] == first));
        assert!(until(10, || after(&app, from).iter().any(|e| e["type"] == "voice_end")).await);
    });
}

#[test]
fn google_live_call_and_streaming_dictation() {
    run_voice_test("google", true, |base| async move {
        let (seen_setup, seen_tts) = (Arc::default(), Arc::default());
        let gport = fake_google(Arc::clone(&seen_setup), Arc::clone(&seen_tts)).await;
        std::fs::write(base.join("keys/google.key"), "gm-fake-key\n").unwrap();
        std::fs::create_dir_all(base.join("state/asr")).unwrap();
        std::fs::write(base.join("state/asr/words.txt"), "seimei\nshikigami\n").unwrap();
        let asr = parse_asr(&base, &format!("google_key_file = \"{}/keys/google.key\"\ngoogle_url = \"ws://127.0.0.1:{gport}/ws\"\nkey_file = \"{}/keys/missing\"\n", base.display(), base.display()));
        let voice = parse_voice(&format!("on = true\nengine = \"direct\"\ngoogle_tts_url = \"http://127.0.0.1:{gport}\"\ngoogle_tts_voice = \"Zephyr\"\n"));
        let mut app = app_full(&base.join("state"), &base.join("work"), "", voice, Some(asr));
        app.origins.insert("http://localhost:8417".into());
        let app = Arc::new(app);
        let server = start_app_server(app.clone()).await;
        let (state_dir, app_sock) = (base.join("state"), app.clone());
        tokio::spawn(async move { seimei_server::asr::serve_socket(app_sock, &state_dir).await });

        // 1. GET /api/asr
        let status: Value = reqwest::get(format!("http://127.0.0.1:{server}/api/asr")).await.unwrap().json().await.unwrap();
        assert_eq!((&status["enabled"], &status["streaming"]), (&json!(true), &json!(true)));

        // 2. Streaming dictation /api/asr/ws
        let (sock, _) = tokio_tungstenite::connect_async(format!("ws://127.0.0.1:{server}/api/asr/ws")).await.unwrap();
        let (mut tx, mut rx) = sock.split();
        tx.send(Message::text(json!({"type": "start", "client": "web", "chat": "seimei"}).to_string())).await.unwrap();
        let ready: Value = serde_json::from_str(rx.next().await.unwrap().unwrap().to_text().unwrap()).unwrap();
        assert_eq!((&ready["type"], &ready["model"]), (&json!("ready"), &json!("gemini-transcribe-live-1")));
        send_audio(&mut tx, &[(200, true)], 0).await;
        tx.send(Message::text(json!({"type": "end"}).to_string())).await.unwrap();
        let mut asr_msgs = vec![];
        while let Some(Ok(Message::Text(t))) = rx.next().await {
            let m: Value = serde_json::from_str(&t).unwrap();
            let done = m["type"] == "done";
            asr_msgs.push(m);
            if done { break; }
        }
        assert!(asr_msgs.iter().any(|m| m["type"] == "partial" && m["text"] == "Is the lantern"));
        assert!(asr_msgs.iter().any(|m| m["type"] == "final" && m["text"] == WORDS));

        // 3. One-shot POST /api/asr
        let wav = make_wav(400);
        let post_res: Value = reqwest::Client::new()
            .post(format!("http://127.0.0.1:{server}/api/asr"))
            .header("content-type", "audio/wav")
            .header("origin", "http://localhost:8417")
            .body(wav.clone())
            .send().await.unwrap().json().await.unwrap();
        assert_eq!((&post_res["text"], &post_res["model"]), (&json!(WORDS), &json!("gemini-transcribe-live-1")));

        // 4. Local Unix socket asr.sock
        let sock_path = base.join("state/asr.sock");
        assert!(until(5, || sock_path.exists()).await);
        let mut us = tokio::net::UnixStream::connect(&sock_path).await.unwrap();
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let req = format!("POST /asr HTTP/1.1\r\nhost: localhost\r\ncontent-type: audio/wav\r\ncontent-length: {}\r\nconnection: close\r\n\r\n", wav.len());
        us.write_all(req.as_bytes()).await.unwrap();
        us.write_all(&wav).await.unwrap();
        let mut resp = Vec::new();
        us.read_to_end(&mut resp).await.unwrap();
        assert!(String::from_utf8_lossy(&resp).contains(WORDS));

        // 5. Direct voice call over /api/voice/ws
        let (mut vtx, got, reader) = connect_voice_ws(server, false).await;
        send_audio(&mut vtx, &[(1000, false), (1000, true), (2700, false)], 10).await;
        let msgs = || got.lock().unwrap().0.clone();
        assert!(until(20, || msgs().iter().any(|m| m["type"] == "said" && m["who"] == "partner")).await);
        assert!(msgs().iter().any(|m| m["type"] == "said" && m["who"] == "user" && m["text"] == WORDS));
        assert!(until(10, || got.lock().unwrap().1 >= 6400).await);
        assert!(seen_tts.lock().unwrap().iter().any(|b| b["generationConfig"]["speechConfig"]["voiceConfig"]["prebuiltVoiceConfig"]["voiceName"] == "Zephyr"));
        assert!(seen_setup.lock().unwrap().iter().any(|s| s["setup"]["inputAudioTranscription"]["customVocabulary"].as_array().is_some_and(|a| a.iter().any(|v| v == "seimei"))));
        let _ = vtx.send(Message::text(json!({"type": "end"}).to_string())).await;
        let _ = tokio::time::timeout(Duration::from_secs(5), reader).await;
    });
}

#[test]
fn native_audio_call_inline_acp_and_voice_notes() {
    run_voice_test("native-acp", false, |base| async move {
        use std::collections::BTreeMap;
        use seimei_core::workers::Agent;
        let (seen_setup, seen_tts) = (Arc::default(), Arc::default());
        let gport = fake_google(Arc::clone(&seen_setup), Arc::clone(&seen_tts)).await;
        std::fs::write(base.join("keys/google.key"), "gm-fake-key\n").unwrap();
        let asr = parse_asr(&base, &format!("mode = \"voice_note\"\nkey_file = \"{}/keys/missing\"\n", base.display()));
        let voice = parse_voice(&format!("on = true\nengine = \"direct\"\nnative_audio = true\ngoogle_key_file = \"{}/keys/google.key\"\ngoogle_tts_url = \"http://127.0.0.1:{gport}\"\ngoogle_tts_voice = \"voice_3b5ubukohd9w\"\n", base.display()));
        let mut app = app_full(&base.join("state"), &base.join("work"), "harness = \"acp:fake\"", voice, Some(asr));
        app.origins.insert("http://localhost:8417".into());
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..").canonicalize().unwrap();
        let fake = base.join("fake");
        let agent = Agent {
            command: root.join("tests/fakes/acp.py").display().to_string(),
            env: vec![("FAKE_ACP_DIR".into(), fake.display().to_string()), ("FAKE_ACP_LOG".into(), fake.join("log.jsonl").display().to_string()), ("FAKE_ACP_AUDIO".into(), "1".into())],
            protocol: "acp".into(),
            ..Agent::default()
        };
        app.pool.agents.set(BTreeMap::from([("fake".into(), agent)])).unwrap();
        let app = Arc::new(app);
        let server = start_app_server(app.clone()).await;
        assert!(until(15, || app.dispatcher.takes_audio()).await);

        let status: Value = reqwest::get(format!("http://127.0.0.1:{server}/api/asr")).await.unwrap().json().await.unwrap();
        assert_eq!((&status["enabled"], &status["streaming"], &status["mode"]), (&json!(true), &json!(false), &json!("voice_note")));

        let client = reqwest::Client::new();
        let up: Value = client.post(format!("http://127.0.0.1:{server}/api/upload?name=voice-note.wav"))
            .header("content-type", "application/octet-stream").header("origin", "http://localhost:8417")
            .body(make_wav(500)).send().await.unwrap().json().await.unwrap();
        let from = app.events.last_id();
        assert!(client.post(format!("http://127.0.0.1:{server}/api/send"))
            .header("content-type", "application/json").header("origin", "http://localhost:8417")
            .json(&json!({"text": "", "files": [up["id"]]}))
            .send().await.unwrap().status().is_success());
        assert!(until(15, || after(&app, from).iter().any(|e| e["type"] == "assistant" && e["text"].as_str().unwrap_or("").contains("audio(audio/wav"))).await);

        let from_call = app.events.last_id();
        let (mut vtx, got, reader) = connect_voice_ws(server, false).await;
        send_audio(&mut vtx, &[(1000, false), (900, true), (1600, false)], 10).await;
        assert!(until(20, || got.lock().unwrap().0.iter().any(|m| m["type"] == "said" && m["who"] == "partner")).await);
        assert!(seen_setup.lock().unwrap().is_empty());
        assert!(until(10, || got.lock().unwrap().1 >= 6400).await);
        assert!(seen_tts.lock().unwrap().iter().any(|b| b["generationConfig"]["speechConfig"]["voiceConfig"]["prebuiltVoiceConfig"]["voiceName"] == "voice_3b5ubukohd9w"));
        let evs = after(&app, from_call);
        assert!(evs.iter().any(|e| e["type"] == "user" && e["spoken"] == true && e["text"] == "[voice message]" && e["files"].as_array().is_some_and(|f| !f.is_empty())));
        assert!(evs.iter().any(|e| e["type"] == "assistant" && e["text"].as_str().unwrap_or("").contains("audio(audio/wav")));
        let _ = vtx.send(Message::text(json!({"type": "end"}).to_string())).await;
        let _ = tokio::time::timeout(Duration::from_secs(5), reader).await;
    });
}

#[test]
fn native_audio_call_falls_back_to_read_file_path() {
    run_voice_test("native-path", true, |base| async move {
        let (seen_setup, seen_tts) = (Arc::default(), Arc::default());
        let gport = fake_google(Arc::clone(&seen_setup), Arc::clone(&seen_tts)).await;
        std::fs::write(base.join("keys/google.key"), "gm-fake-key\n").unwrap();
        let voice = parse_voice(&format!("on = true\nengine = \"direct\"\nnative_audio = true\ngoogle_key_file = \"{}/keys/google.key\"\ngoogle_tts_url = \"http://127.0.0.1:{gport}\"\ngoogle_tts_voice = \"voice_3b5ubukohd9w\"\n", base.display()));
        let app = Arc::new(app_full(&base.join("state"), &base.join("work"), "", voice, None));
        let server = start_app_server(app).await;

        let (mut vtx, got, reader) = connect_voice_ws(server, false).await;
        send_audio(&mut vtx, &[(1000, false), (900, true), (1600, false)], 10).await;
        assert!(until(20, || got.lock().unwrap().0.iter().any(|m| m["type"] == "said" && m["who"] == "partner")).await);
        assert!(seen_setup.lock().unwrap().is_empty());
        let heard = std::fs::read_to_string(base.join("heard.jsonl")).unwrap_or_default();
        assert!(heard.contains("with read_file and answer directly in spoken style") && heard.contains("voice-call.wav"), "{heard}");
        assert!(seen_tts.lock().unwrap().iter().any(|b| b["generationConfig"]["speechConfig"]["voiceConfig"]["prebuiltVoiceConfig"]["voiceName"] == "voice_3b5ubukohd9w"));
        let _ = vtx.send(Message::text(json!({"type": "end"}).to_string())).await;
        let _ = tokio::time::timeout(Duration::from_secs(5), reader).await;
    });
}
