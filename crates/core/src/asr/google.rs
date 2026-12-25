//! Direct Google Gemini Live speech recognition (`gemini-transcribe-live-1`) over BidiGenerateContent WebSocket.
//! Streams 16 kHz mono PCM16 frames with custom vocabulary biasing and yields live partial and final transcript events.

use std::time::Duration;

use base64::Engine;
use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use tokio_tungstenite::tungstenite::Message;

pub const DEFAULT_MODEL: &str = "gemini-transcribe-live-1";
pub const DEFAULT_URL: &str = "wss://generativelanguage.googleapis.com/ws/google.ai.generativelanguage.v1beta.GenerativeService.BidiGenerateContent";
/// Maximum custom vocabulary terms supported by gemini-transcribe-live-1.
pub const MAX_VOCAB: usize = 1000;
const SETUP_TIMEOUT: Duration = Duration::from_secs(10);
const FLUSH_TIMEOUT: Duration = Duration::from_secs(10);
const WAV_CHUNK: usize = 16_000;

type Socket = tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

/// Events emitted by a live Gemini transcription session.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LiveEvent {
    /// Interim hypothesis while the user is still speaking.
    Partial(String),
    /// Finalized transcript segment.
    Final(String),
    /// The server finished the current turn after silence or `audioStreamEnd`.
    TurnComplete,
    /// Upstream reported an error or closed unexpectedly.
    Error(String),
}

/// Configuration for opening a Gemini Live transcription session.
#[derive(Debug, Clone)]
pub struct LiveConfig {
    pub url: String,
    pub model: String,
    pub api_key: String,
    pub languages: Vec<String>,
    pub terms: Vec<String>,
}

/// Parsed PCM payload extracted from a RIFF WAV buffer.
pub struct WavPcm<'a> {
    pub sample_rate: u32,
    pub channels: u16,
    pub pcm: &'a [u8],
}

/// Allowed WAV sample rate range so crafted headers cannot trigger OOM or CPU stalls during resampling.
const MIN_WAV_RATE: u32 = 8_000;
const MAX_WAV_RATE: u32 = 192_000;
const MAX_WAV_CHANNELS: u16 = 8;

/// Extracts the PCM16 payload and format fields from a RIFF WAV buffer.
pub fn parse_wav(wav: &[u8]) -> Result<WavPcm<'_>, String> {
    if wav.len() < 44 || &wav[..4] != b"RIFF" || &wav[8..12] != b"WAVE" {
        return Err("invalid WAV header".into());
    }
    let mut pos = 12usize;
    let mut sample_rate = 16_000u32;
    let mut channels = 1u16;
    let mut bits = 16u16;
    while pos + 8 <= wav.len() {
        let id = &wav[pos..pos + 4];
        let size = u32::from_le_bytes([wav[pos + 4], wav[pos + 5], wav[pos + 6], wav[pos + 7]]) as usize;
        let data_start = pos + 8;
        let data_end = data_start.saturating_add(size).min(wav.len());
        if id == b"fmt " && data_end >= data_start + 16 {
            channels = u16::from_le_bytes([wav[data_start + 2], wav[data_start + 3]]);
            sample_rate = u32::from_le_bytes([
                wav[data_start + 4],
                wav[data_start + 5],
                wav[data_start + 6],
                wav[data_start + 7],
            ]);
            bits = u16::from_le_bytes([wav[data_start + 14], wav[data_start + 15]]);
        } else if id == b"data" {
            if bits != 16
                || channels == 0
                || channels > MAX_WAV_CHANNELS
                || !(MIN_WAV_RATE..=MAX_WAV_RATE).contains(&sample_rate)
            {
                return Err(format!("unsupported WAV format: {sample_rate} Hz, {channels} ch, {bits}-bit"));
            }
            return Ok(WavPcm { sample_rate, channels, pcm: &wav[data_start..data_end] });
        }
        // Chunks are padded to an even byte boundary.
        pos = data_start.saturating_add(size + (size & 1));
    }
    Err("WAV missing data chunk".into())
}

/// Converts mono or multi-channel s16le PCM to 16 kHz mono s16le PCM.
pub fn to_16k_mono(pcm: &[u8], sample_rate: u32, channels: u16) -> Vec<u8> {
    let ch = usize::from(channels.max(1));
    let samples: Vec<i16> = if ch == 1 {
        pcm.as_chunks::<2>().0.iter().map(|b| i16::from_le_bytes(*b)).collect()
    } else {
        let all: Vec<i16> = pcm.as_chunks::<2>().0.iter().map(|b| i16::from_le_bytes(*b)).collect();
        all.chunks_exact(ch).map(|f| (f.iter().map(|&s| i32::from(s)).sum::<i32>() / ch as i32) as i16).collect()
    };
    let resampled = crate::voice::speech::resample(&samples, sample_rate, crate::voice::speech::RATE);
    resampled.iter().flat_map(|s| s.to_le_bytes()).collect()
}

/// Builds the BidiGenerateContent WebSocket URL with the API key query parameter.
pub fn ws_url(base: &str, api_key: &str) -> String {
    let sep = if base.contains('?') { '&' } else { '?' };
    format!("{base}{sep}key={}", api_key.trim())
}

/// Builds the initial `BidiGenerateContentSetup` payload for `gemini-transcribe-live-1`.
pub fn setup_payload(model: &str, languages: &[String], terms: &[String]) -> Value {
    let model = if model.starts_with("models/") { model.to_string() } else { format!("models/{model}") };
    let mut tr = serde_json::Map::new();
    tr.insert("mode".into(), json!("VERBATIM"));
    let langs: Vec<&str> = languages.iter().map(|s| s.trim()).filter(|s| !s.is_empty() && *s != "auto").collect();
    if !langs.is_empty() {
        tr.insert("languageCodes".into(), json!(langs));
    }
    if !terms.is_empty() {
        let cap: Vec<&str> = terms.iter().map(String::as_str).take(MAX_VOCAB).collect();
        tr.insert("customVocabulary".into(), json!(cap));
    }
    json!({
        "setup": {
            "model": model,
            "generationConfig": {
                "responseModalities": ["TEXT"]
            },
            "inputAudioTranscription": Value::Object(tr)
        }
    })
}

/// Builds a `realtimeInput` frame carrying 16 kHz mono PCM16 audio.
pub fn audio_payload(pcm16: &[u8]) -> Value {
    let data = base64::engine::general_purpose::STANDARD.encode(pcm16);
    json!({
        "realtimeInput": {
            "audio": {
                "mimeType": "audio/pcm;rate=16000",
                "data": data
            }
        }
    })
}

/// Builds the `realtimeInput` end-of-audio flush message.
pub fn end_audio_payload() -> Value {
    json!({ "realtimeInput": { "audioStreamEnd": true } })
}

/// A live WebSocket session to `gemini-transcribe-live-1`.
pub struct LiveSession {
    sock: Socket,
    pending: std::collections::VecDeque<LiveEvent>,
    /// Fallback text accumulator when a model emits `modelTurn.parts[].text` without `inputTranscription`.
    turn_text: String,
    saw_input_tr: bool,
}

impl LiveSession {
    /// Connects, sends the `setup` frame, and waits for `setupComplete`.
    pub async fn connect(cfg: &LiveConfig) -> Result<LiveSession, String> {
        let url = ws_url(&cfg.url, &cfg.api_key);
        let (mut sock, _) = tokio::time::timeout(SETUP_TIMEOUT, tokio_tungstenite::connect_async(&url))
            .await
            .map_err(|_| "Gemini live connect timed out".to_string())?
            .map_err(|e| format!("Gemini live connect: {e}"))?;
        let setup = setup_payload(&cfg.model, &cfg.languages, &cfg.terms);
        sock.send(Message::text(setup.to_string())).await.map_err(|e| format!("Gemini live setup send: {e}"))?;
        let wait = async {
            while let Some(msg) = sock.next().await {
                match msg {
                    Ok(Message::Text(t)) => {
                        let v: Value = serde_json::from_str(&t).map_err(|e| format!("Gemini live setup reply: {e}"))?;
                        if let Some(err) = v.get("error") {
                            let msg = err["message"].as_str().unwrap_or("setup error");
                            return Err(format!("Gemini live setup error: {msg}"));
                        }
                        if v.get("setupComplete").is_some() {
                            return Ok(());
                        }
                    }
                    Ok(Message::Binary(b)) => {
                        let v: Value =
                            serde_json::from_slice(&b).map_err(|e| format!("Gemini live setup reply: {e}"))?;
                        if let Some(err) = v.get("error") {
                            let msg = err["message"].as_str().unwrap_or("setup error");
                            return Err(format!("Gemini live setup error: {msg}"));
                        }
                        if v.get("setupComplete").is_some() {
                            return Ok(());
                        }
                    }
                    Ok(Message::Close(f)) => {
                        let why = f.map(|c| format!("{} {}", c.code, c.reason)).unwrap_or_default();
                        return Err(format!("Gemini live closed during setup: {why}"));
                    }
                    Ok(Message::Ping(p)) => {
                        let _ = sock.send(Message::Pong(p)).await;
                    }
                    Ok(_) => {}
                    Err(e) => return Err(format!("Gemini live setup socket: {e}")),
                }
            }
            Err("Gemini live closed before setupComplete".into())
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

    /// Streams a chunk of 16 kHz mono s16le PCM audio.
    pub async fn send_pcm(&mut self, pcm16: &[u8]) -> Result<(), String> {
        if pcm16.is_empty() {
            return Ok(());
        }
        let msg = audio_payload(pcm16);
        self.sock.send(Message::text(msg.to_string())).await.map_err(|e| format!("Gemini live send: {e}"))
    }

    /// Signals that the current audio stream ended so the server flushes any buffered speech.
    pub async fn end_audio(&mut self) -> Result<(), String> {
        self.sock
            .send(Message::text(end_audio_payload().to_string()))
            .await
            .map_err(|e| format!("Gemini live end_audio: {e}"))
    }

    /// Receives the next transcription event, or `None` when the socket closes cleanly.
    pub async fn recv(&mut self) -> Option<LiveEvent> {
        loop {
            if let Some(ev) = self.pending.pop_front() {
                return Some(ev);
            }
            match self.sock.next().await {
                Some(Ok(Message::Text(t))) => {
                    if let Ok(v) = serde_json::from_str::<Value>(&t) {
                        self.parse_message(&v);
                    }
                }
                Some(Ok(Message::Binary(b))) => {
                    if let Ok(v) = serde_json::from_slice::<Value>(&b) {
                        self.parse_message(&v);
                    }
                }
                Some(Ok(Message::Ping(p))) => {
                    let _ = self.sock.send(Message::Pong(p)).await;
                }
                Some(Ok(Message::Close(_))) | None => {
                    if !self.turn_text.trim().is_empty() && !self.saw_input_tr {
                        let text = std::mem::take(&mut self.turn_text).trim().to_string();
                        return Some(LiveEvent::Final(text));
                    }
                    return None;
                }
                Some(Ok(_)) => {}
                Some(Err(e)) => return Some(LiveEvent::Error(format!("Gemini live socket: {e}"))),
            }
        }
    }

    /// Closes the upstream WebSocket cleanly.
    pub async fn close(mut self) {
        let _ = self.sock.close(None).await;
    }

    fn parse_message(&mut self, v: &Value) {
        if let Some(err) = v.get("error") {
            let msg = err["message"].as_str().unwrap_or("upstream error");
            self.pending.push_back(LiveEvent::Error(msg.to_string()));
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
                let text = std::mem::take(&mut self.turn_text).trim().to_string();
                self.pending.push_back(LiveEvent::Final(text));
            }
            self.saw_input_tr = false;
            self.pending.push_back(LiveEvent::TurnComplete);
        }
    }
}

/// Transcribes a complete WAV clip by streaming its 16 kHz mono PCM through `gemini-transcribe-live-1`.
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
    let mut finals: Vec<String> = vec![];
    let mut last_partial = String::new();
    let collect = async {
        while let Some(ev) = session.recv().await {
            match ev {
                LiveEvent::Partial(t) => last_partial = t,
                LiveEvent::Final(t) => {
                    last_partial.clear();
                    finals.push(t);
                }
                LiveEvent::TurnComplete => break,
                LiveEvent::Error(e) => return Err(e),
            }
        }
        Ok(())
    };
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
        assert_eq!(p.sample_rate, 16_000);
        assert_eq!(p.channels, 1);
        assert_eq!(p.pcm.len(), 8);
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
                    ws.send(Message::text(
                        json!({"serverContent": {"inputTranscription": {"text": "check the shikigami", "finished": true}, "turnComplete": true}})
                            .to_string(),
                    ))
                    .await
                    .unwrap();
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
        let wav = make_wav(&vec![500i16; 3200], 16_000);
        let text = transcribe_wav(&cfg, &wav).await.unwrap();
        assert_eq!(text, "check the shikigami");
        server.await.unwrap();
    }

    #[test]
    fn parse_wav_rejects_extreme_sample_rates_and_resample_guards_zero_and_ratio() {
        let low_sr = make_wav(&[100i16; 32], 1);
        assert!(parse_wav(&low_sr).is_err(), "1 Hz WAV must be rejected to prevent resample OOM");
        let mut high_sr = make_wav(&[100i16; 32], 48_000);
        high_sr[24..28].copy_from_slice(&u32::MAX.to_le_bytes());
        assert!(parse_wav(&high_sr).is_err(), "u32::MAX Hz WAV must be rejected");
        let valid_sr = make_wav(&[100i16; 32], 48_000);
        assert!(parse_wav(&valid_sr).is_ok());

        // Resample never divides by zero and completes extreme downsampling in O(N).
        assert!(crate::voice::speech::resample(&[1, 2, 3], 0, 16_000).is_empty());
        assert!(crate::voice::speech::resample(&[1, 2, 3], 16_000, 0).is_empty());
        let big = vec![1000i16; 4096];
        let down = crate::voice::speech::resample(&big, 192_000, 16_000);
        assert!(!down.is_empty());
        assert!((down[down.len() / 2] - 1000).abs() <= 2);
    }
}
