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
    let langs: Vec<&str> = languages.iter().map(|s| s.trim()).filter(|s| !s.is_empty() && *s != "auto").collect();
    let mut tr = json!({ "mode": "VERBATIM" });
    if !langs.is_empty() {
        tr["languageCodes"] = json!(langs);
    }
    if !terms.is_empty() {
        tr["customVocabulary"] = json!(terms.iter().map(String::as_str).take(MAX_VOCAB).collect::<Vec<_>>());
    }
    json!({ "setup": { "model": model, "generationConfig": { "responseModalities": ["TEXT"] }, "inputAudioTranscription": tr } })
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
fn parsed(r: serde_json::Result<Value>) -> Next {
    r.map_or_else(|e| Next::BadJson(e.to_string()), Next::Json)
}
async fn next_json(sock: &mut Socket) -> Next {
    loop {
        match sock.next().await {
            Some(Ok(Message::Text(t))) => return parsed(serde_json::from_str(&t)),
            Some(Ok(Message::Binary(b))) => return parsed(serde_json::from_slice(&b)),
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
    async fn send(&mut self, v: Value, what: &str) -> Result<(), String> {
        self.sock.send(Message::text(v.to_string())).await.map_err(|e| format!("Gemini live {what}: {e}"))
    }
    pub async fn send_pcm(&mut self, pcm16: &[u8]) -> Result<(), String> {
        if pcm16.is_empty() {
            return Ok(());
        }
        self.send(audio_payload(pcm16), "send").await
    }
    pub async fn end_audio(&mut self) -> Result<(), String> {
        self.send(end_audio_payload(), "end_audio").await
    }
    pub async fn recv(&mut self) -> Option<LiveEvent> {
        loop {
            if let Some(ev) = self.pending.pop_front() {
                return Some(ev);
            }
            match next_json(&mut self.sock).await {
                Next::Json(v) => self.parse_message(&v),
                Next::BadJson(_) => {}
                Next::Closed if !self.turn_text.trim().is_empty() && !self.saw_input_tr => {
                    return Some(LiveEvent::Final(std::mem::take(&mut self.turn_text).trim().to_string()));
                }
                Next::Closed => return None,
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
            let Some(ev) = self.recv().await else {
                on_event(LiveEvent::TurnComplete)?;
                break;
            };
            if on_event(ev)? {
                break;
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
        for (key, final_ok) in [("interimInputTranscription", false), ("inputTranscription", true)] {
            if let Some(text) = sc[key]["text"].as_str() {
                self.saw_input_tr = true;
                let text = text.trim();
                let fin = final_ok && sc[key]["finished"].as_bool() != Some(false);
                if !text.is_empty() {
                    let ev =
                        if fin { LiveEvent::Final(text.to_string()) } else { LiveEvent::Partial(text.to_string()) };
                    self.pending.push_back(ev);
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
        Ok(r) => r?,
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
