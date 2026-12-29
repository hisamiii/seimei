pub use crate::voice::pcm::{WavPcm, parse_wav, to_16k_mono};
use base64::Engine;
use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use std::time::Duration;
use tokio::sync::mpsc;
use tokio_tungstenite::tungstenite::Message;
pub const DEFAULT_MODEL: &str = "gemini-transcribe-live-1";
pub const DEFAULT_URL: &str = "wss://generativelanguage.googleapis.com/ws/google.ai.generativelanguage.v1beta.GenerativeService.BidiGenerateContent";
pub const MAX_VOCAB: usize = 1000;
const SETUP_TIMEOUT: Duration = Duration::from_secs(10);
const FLUSH_TIMEOUT: Duration = Duration::from_secs(10);
const WAV_CHUNK: usize = 16_000;
type Socket = tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LiveEvent {
    Partial(String),
    Final(String),
    TurnComplete,
    Error(String),
}
#[derive(Debug, Clone)]
pub struct LiveConfig {
    pub url: String,
    pub model: String,
    pub api_key: String,
    pub languages: Vec<String>,
    pub terms: Vec<String>,
}
pub fn ws_url(base: &str, api_key: &str) -> String {
    format!("{base}{}key={}", if base.contains('?') { '&' } else { '?' }, api_key.trim())
}
pub fn setup_payload(model: &str, languages: &[String], terms: &[String]) -> Value {
    let model = if model.starts_with("models/") { model.to_string() } else { format!("models/{model}") };
    let mut tr = serde_json::Map::new();
    tr.insert("mode".into(), json!("VERBATIM"));
    let langs: Vec<&str> = languages.iter().map(|s| s.trim()).filter(|s| !s.is_empty() && *s != "auto").collect();
    if !langs.is_empty() {
        tr.insert("languageCodes".into(), json!(langs));
    }
    if !terms.is_empty() {
        tr.insert(
            "customVocabulary".into(),
            json!(terms.iter().map(String::as_str).take(MAX_VOCAB).collect::<Vec<_>>()),
        );
    }
    json!({ "setup": { "model": model, "generationConfig": { "responseModalities": ["TEXT"] }, "inputAudioTranscription": Value::Object(tr) } })
}
pub fn audio_payload(pcm16: &[u8]) -> Value {
    json!({ "realtimeInput": { "audio": { "mimeType": "audio/pcm;rate=16000", "data": base64::engine::general_purpose::STANDARD.encode(pcm16) } } })
}
pub fn end_audio_payload() -> Value {
    json!({ "realtimeInput": { "audioStreamEnd": true } })
}
enum Next {
    Json(Value),
    BadJson(String),
    Closed,
    Socket(String),
}
async fn next_json(sock: &mut Socket) -> Next {
    loop {
        match sock.next().await {
            Some(Ok(Message::Text(t))) => {
                return serde_json::from_str(&t).map_or_else(|e| Next::BadJson(e.to_string()), Next::Json);
            }
            Some(Ok(Message::Binary(b))) => {
                return serde_json::from_slice(&b).map_or_else(|e| Next::BadJson(e.to_string()), Next::Json);
            }
            Some(Ok(Message::Ping(p))) => {
                let _ = sock.send(Message::Pong(p)).await;
            }
            Some(Ok(Message::Close(_))) | None => return Next::Closed,
            Some(Ok(_)) => {}
            Some(Err(e)) => return Next::Socket(e.to_string()),
        }
    }
}
pub(crate) enum LiveCmd {
    Pcm(Vec<u8>),
    End,
}
pub struct LiveSession {
    sock: Socket,
    pending: std::collections::VecDeque<LiveEvent>,
    turn_text: String,
    saw_input_tr: bool,
}
impl LiveSession {
    pub async fn connect(cfg: &LiveConfig) -> Result<LiveSession, String> {
        let url = ws_url(&cfg.url, &cfg.api_key);
        let (mut sock, _) = tokio::time::timeout(SETUP_TIMEOUT, tokio_tungstenite::connect_async(&url))
            .await
            .map_err(|_| "Gemini live connect timed out".to_string())?
            .map_err(|e| format!("Gemini live connect: {e}"))?;
        sock.send(Message::text(setup_payload(&cfg.model, &cfg.languages, &cfg.terms).to_string()))
            .await
            .map_err(|e| format!("Gemini live setup send: {e}"))?;
        let wait = async {
            loop {
                match next_json(&mut sock).await {
                    Next::Json(v) => {
                        if let Some(err) = v.get("error") {
                            return Err(format!(
                                "Gemini live setup error: {}",
                                err["message"].as_str().unwrap_or("setup error")
                            ));
                        }
                        if v.get("setupComplete").is_some() {
                            return Ok(());
                        }
                    }
                    Next::BadJson(e) => return Err(format!("Gemini live setup reply: {e}")),
                    Next::Closed => return Err("Gemini live closed before setupComplete".into()),
                    Next::Socket(e) => return Err(format!("Gemini live setup socket: {e}")),
                }
            }
        };
        tokio::time::timeout(SETUP_TIMEOUT, wait)
            .await
            .map_err(|_| "Gemini live setupComplete timed out".to_string())??;
        Ok(LiveSession {
            sock,
            pending: std::collections::VecDeque::new(),
            turn_text: String::new(),
            saw_input_tr: false,
        })
    }
    pub async fn send_pcm(&mut self, pcm16: &[u8]) -> Result<(), String> {
        if pcm16.is_empty() {
            return Ok(());
        }
        self.sock
            .send(Message::text(audio_payload(pcm16).to_string()))
            .await
            .map_err(|e| format!("Gemini live send: {e}"))
    }
    pub async fn end_audio(&mut self) -> Result<(), String> {
        self.sock
            .send(Message::text(end_audio_payload().to_string()))
            .await
            .map_err(|e| format!("Gemini live end_audio: {e}"))
    }
    pub async fn recv(&mut self) -> Option<LiveEvent> {
        loop {
            if let Some(ev) = self.pending.pop_front() {
                return Some(ev);
            }
            match next_json(&mut self.sock).await {
                Next::Json(v) => self.parse_message(&v),
                Next::BadJson(_) => {}
                Next::Closed => {
                    if !self.turn_text.trim().is_empty() && !self.saw_input_tr {
                        return Some(LiveEvent::Final(std::mem::take(&mut self.turn_text).trim().to_string()));
                    }
                    return None;
                }
                Next::Socket(e) => return Some(LiveEvent::Error(format!("Gemini live socket: {e}"))),
            }
        }
    }
    pub async fn close(mut self) {
        let _ = self.sock.close(None).await;
    }
    pub(crate) async fn collect(
        &mut self,
        mut on_event: impl FnMut(LiveEvent) -> Result<bool, String>,
    ) -> Result<(), String> {
        loop {
            match self.recv().await {
                Some(ev) => {
                    if on_event(ev)? {
                        break;
                    }
                }
                None => {
                    on_event(LiveEvent::TurnComplete)?;
                    break;
                }
            }
        }
        Ok(())
    }
    pub(crate) async fn pump(
        &mut self,
        mut cmd_rx: mpsc::UnboundedReceiver<LiveCmd>,
        mut on_event: impl FnMut(LiveEvent, bool) -> Result<bool, String>,
    ) -> Result<(), String> {
        let mut ended = false;
        loop {
            tokio::select! {
                cmd = cmd_rx.recv(), if !ended => match cmd { Some(LiveCmd::Pcm(pcm)) => self.send_pcm(&pcm).await?, Some(LiveCmd::End) => { ended = true; self.end_audio().await?; } None => break },
                ev = self.recv() => match ev { Some(ev) => if on_event(ev, ended)? { break; }, None => { on_event(LiveEvent::TurnComplete, ended)?; break; } }
            }
        }
        Ok(())
    }
    fn parse_message(&mut self, v: &Value) {
        if let Some(err) = v.get("error") {
            self.pending.push_back(LiveEvent::Error(err["message"].as_str().unwrap_or("upstream error").to_string()));
            return;
        }
        let Some(sc) = v.get("serverContent") else { return };
        if let Some(interim) = sc.get("interimInputTranscription")
            && let Some(text) = interim["text"].as_str()
        {
            self.saw_input_tr = true;
            let text = text.trim();
            if !text.is_empty() {
                self.pending.push_back(LiveEvent::Partial(text.to_string()));
            }
        }
        if let Some(tr) = sc.get("inputTranscription")
            && let Some(text) = tr["text"].as_str()
        {
            self.saw_input_tr = true;
            let text = text.trim();
            if !text.is_empty() {
                if tr["finished"].as_bool() == Some(false) {
                    self.pending.push_back(LiveEvent::Partial(text.to_string()));
                } else {
                    self.pending.push_back(LiveEvent::Final(text.to_string()));
                }
            }
        }
        if !self.saw_input_tr
            && let Some(parts) = sc["modelTurn"]["parts"].as_array()
        {
            let mut added = false;
            for p in parts {
                if let Some(t) = p["text"].as_str() {
                    self.turn_text.push_str(t);
                    added = true;
                }
            }
            if added && !self.turn_text.trim().is_empty() {
                self.pending.push_back(LiveEvent::Partial(self.turn_text.trim().to_string()));
            }
        }
        if sc["turnComplete"].as_bool() == Some(true) || sc["generationComplete"].as_bool() == Some(true) {
            if !self.saw_input_tr && !self.turn_text.trim().is_empty() {
                self.pending.push_back(LiveEvent::Final(std::mem::take(&mut self.turn_text).trim().to_string()));
            }
            self.saw_input_tr = false;
            self.pending.push_back(LiveEvent::TurnComplete);
        }
    }
}
pub async fn transcribe_wav(cfg: &LiveConfig, wav: &[u8]) -> Result<String, String> {
    let raw = wav.to_vec();
    let pcm = tokio::task::spawn_blocking(move || {
        let parsed = parse_wav(&raw)?;
        Ok::<Vec<u8>, String>(to_16k_mono(parsed.pcm, parsed.sample_rate, parsed.channels))
    })
    .await
    .map_err(|e| format!("WAV decode failed: {e}"))??;
    if pcm.is_empty() {
        return Ok(String::new());
    }
    let mut session = LiveSession::connect(cfg).await?;
    for chunk in pcm.chunks(WAV_CHUNK) {
        session.send_pcm(chunk).await?;
    }
    session.end_audio().await?;
    let (mut finals, mut last_partial) = (vec![], String::new());
    let collect = session.collect(|ev| match ev {
        LiveEvent::Partial(t) => {
            last_partial = t;
            Ok(false)
        }
        LiveEvent::Final(t) => {
            last_partial.clear();
            finals.push(t);
            Ok(false)
        }
        LiveEvent::TurnComplete => Ok(true),
        LiveEvent::Error(e) => Err(e),
    });
    let res = tokio::time::timeout(FLUSH_TIMEOUT, collect).await;
    session.close().await;
    match res {
        Ok(Ok(())) => {}
        Ok(Err(e)) => return Err(e),
        Err(_) if finals.is_empty() && last_partial.is_empty() => {
            return Err("Gemini live transcription timed out".into());
        }
        Err(_) => {}
    }
    if !last_partial.is_empty() {
        finals.push(last_partial);
    }
    Ok(finals.join(" ").trim().to_string())
}
#[cfg(test)]
mod tests {
    use super::*;
    fn make_wav(samples: &[i16], rate: u32) -> Vec<u8> {
        let data = (samples.len() * 2) as u32;
        let mut w = Vec::with_capacity(44 + data as usize);
        w.extend_from_slice(b"RIFF");
        w.extend_from_slice(&(36 + data).to_le_bytes());
        w.extend_from_slice(b"WAVEfmt \x10\0\0\0\x01\0\x01\0");
        w.extend_from_slice(&rate.to_le_bytes());
        w.extend_from_slice(&(rate * 2).to_le_bytes());
        w.extend_from_slice(b"\x02\0\x10\0data");
        w.extend_from_slice(&data.to_le_bytes());
        w.extend(samples.iter().flat_map(|s| s.to_le_bytes()));
        w
    }
    #[test]
    fn setup_includes_vocab_and_languages() {
        let p =
            setup_payload("gemini-transcribe-live-1", &["en".into(), "ru".into()], &["seimei".into(), "niri".into()]);
        assert_eq!(p["setup"]["model"], "models/gemini-transcribe-live-1");
        assert_eq!(p["setup"]["generationConfig"]["responseModalities"], json!(["TEXT"]));
        assert_eq!(p["setup"]["inputAudioTranscription"]["mode"], "VERBATIM");
        assert_eq!(p["setup"]["inputAudioTranscription"]["languageCodes"], json!(["en", "ru"]));
        assert_eq!(p["setup"]["inputAudioTranscription"]["customVocabulary"], json!(["seimei", "niri"]));
    }
    #[test]
    fn wav_parser_and_resample() {
        let wav = make_wav(&[1000, -1000, 2000, -2000], 16_000);
        let p = parse_wav(&wav).unwrap();
        assert_eq!((p.sample_rate, p.channels, p.pcm.len()), (16_000, 1, 8));
        assert_eq!(to_16k_mono(p.pcm, p.sample_rate, p.channels), p.pcm);
    }
    #[tokio::test]
    async fn live_session_streams_partials_and_finals() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = tokio::spawn(async move {
            let (stream, _) = listener.accept().await.unwrap();
            let mut ws = tokio_tungstenite::accept_async(stream).await.unwrap();
            let first = ws.next().await.unwrap().unwrap();
            let setup: Value = serde_json::from_str(first.to_text().unwrap()).unwrap();
            assert_eq!(setup["setup"]["model"], "models/gemini-transcribe-live-1");
            assert_eq!(setup["setup"]["inputAudioTranscription"]["customVocabulary"], json!(["seimei", "shikigami"]));
            ws.send(Message::text(json!({"setupComplete": {}}).to_string())).await.unwrap();
            let mut audio_chunks = 0;
            while let Some(Ok(Message::Text(t))) = ws.next().await {
                let v: Value = serde_json::from_str(&t).unwrap();
                if v["realtimeInput"]["audio"].is_object() {
                    audio_chunks += 1;
                    if audio_chunks == 1 {
                        ws.send(Message::text(
                            json!({"serverContent": {"interimInputTranscription": {"text": "check the"}}}).to_string(),
                        ))
                        .await
                        .unwrap();
                    }
                } else if v["realtimeInput"]["audioStreamEnd"] == true {
                    ws.send(Message::text(json!({"serverContent": {"inputTranscription": {"text": "check the shikigami", "finished": true}, "turnComplete": true}}).to_string())).await.unwrap();
                    break;
                }
            }
            assert!(audio_chunks >= 1);
        });
        let cfg = LiveConfig {
            url: format!("ws://127.0.0.1:{port}/ws"),
            model: DEFAULT_MODEL.into(),
            api_key: "test-key".into(),
            languages: vec!["en".into()],
            terms: vec!["seimei".into(), "shikigami".into()],
        };
        assert_eq!(transcribe_wav(&cfg, &make_wav(&vec![500i16; 3200], 16_000)).await.unwrap(), "check the shikigami");
        server.await.unwrap();
    }
    #[test]
    fn parse_wav_rejects_extreme_sample_rates_and_resample_guards_zero_and_ratio() {
        assert!(parse_wav(&make_wav(&[100i16; 32], 1)).is_err());
        let mut high_sr = make_wav(&[100i16; 32], 48_000);
        high_sr[24..28].copy_from_slice(&u32::MAX.to_le_bytes());
        assert!(parse_wav(&high_sr).is_err());
        assert!(parse_wav(&make_wav(&[100i16; 32], 48_000)).is_ok());
        assert!(crate::voice::speech::resample(&[1, 2, 3], 0, 16_000).is_empty());
        assert!(crate::voice::speech::resample(&[1, 2, 3], 16_000, 0).is_empty());
        let down = crate::voice::speech::resample(&vec![1000i16; 4096], 192_000, 16_000);
        assert!(!down.is_empty() && (down[down.len() / 2] - 1000).abs() <= 2);
    }
}
