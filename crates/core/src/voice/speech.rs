//! The direct call's voice (docs/voice-direct.md): text to speech via direct Google Gemini TTS, HeyGen's API or OpenRouter, and the splitter that cuts a streaming reply into what to speak.

use std::path::PathBuf;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use base64::Engine;
use serde_json::{Value, json};

pub const GOOGLE_TTS_MODEL: &str = "gemini-3.8-flash-lite-tts";
pub const GOOGLE_TTS_VOICE: &str = "Zephyr";
pub const GOOGLE_TTS_URL: &str = "https://generativelanguage.googleapis.com";

/// The socket's rate: PCM16 mono.
pub const RATE: u32 = 16_000;
/// The first piece of a reply is spoken from a clause this long, so the first words come sooner.
const FIRST_WORDS: usize = 5;
/// Subsequent long sentences also split on a clause break once this many words accumulate, keeping TTS requests short.
const CLAUSE_WORDS: usize = 12;
/// Target active-speech RMS (~ -15 dBFS) for TTS loudness normalization, leaving headroom for WSOLA stretch().
const NORM_TARGET_RMS: f64 = 0.178;
/// Frame RMS floor (~ -45 dBFS) so leading/trailing silence and low room noise are not boosted.
const NORM_ACTIVE_FLOOR: f64 = 0.0056;
/// Maximum linear gain (+9.5 dB) applied during TTS loudness normalization to limit inter-clause gain jumps.
const NORM_MAX_GAIN: f64 = 3.0;
/// Soft-limiter knee (~ -2.5 dBFS) and asymptotic peak ceiling (~ -1.0 dBFS) for WSOLA headroom.
const NORM_KNEE: f64 = 0.75;
const NORM_CEIL: f64 = 0.89;

/// Direct Google TTS request timeout before falling back.
const GOOGLE_TIMEOUT: Duration = Duration::from_secs(15);
/// HeyGen's first audio may take this long; past it, OpenRouter speaks the piece.
const HEYGEN_FIRST: Duration = Duration::from_secs(2);
/// How long a primary TTS rests after it failed, by why: no credit or a refused request, a timeout or a dropped link, too many requests.
const REST_REFUSED: Duration = Duration::from_secs(600);
const REST_DOWN: Duration = Duration::from_secs(30);
const REST_BUSY: Duration = Duration::from_secs(10);

/// Direct Google Gemini TTS (`gemini-3.8-flash-lite-tts` or `gemini-3.8-flash-tts`).
pub struct GoogleTts {
    pub model: String,
    pub voice: String,
    pub instructions: String,
    /// The API's base, `https://generativelanguage.googleapis.com` but for tests.
    pub url: String,
    pub key_file: PathBuf,
}

/// A voice designed or cloned in the user's HeyGen account: OpenRouter cannot reach it, so it is spoken on HeyGen's own API.
pub struct HeyGen {
    pub voice: String,
    pub model: String,
    /// The API's base, `https://api.heygen.com` but for tests.
    pub url: String,
    pub key_file: PathBuf,
}

pub struct Tts {
    pub model: String,
    pub voice: String,
    pub instructions: String,
    url: String,
    key_file: PathBuf,
    zdr: bool,
    google: Option<GoogleTts>,
    google_rest: Mutex<Option<Instant>>,
    heygen: Option<HeyGen>,
    /// Fallback speaks when Google TTS or HeyGen fails.
    fallback: bool,
    /// HeyGen is skipped until then, after a failure.
    rest: Mutex<Option<Instant>>,
}

/// Which service spoke a piece.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum By {
    Google,
    HeyGen,
    OpenRouter,
}

impl By {
    pub fn name(self) -> &'static str {
        match self {
            By::Google => "google",
            By::HeyGen => "heygen",
            By::OpenRouter => "openrouter",
        }
    }
}

/// Why HeyGen did not speak, and how long it rests for it.
fn rest_for(status: Option<u16>, retry_after: Option<u64>) -> Duration {
    match status {
        Some(429) => retry_after.map_or(REST_BUSY, |s| Duration::from_secs(s.clamp(1, 60))),
        Some(s) if s >= 500 => REST_DOWN,
        Some(_) => REST_REFUSED,
        None => REST_DOWN,
    }
}

impl Tts {
    /// `api` is OpenRouter's API base.
    pub fn new(model: &str, voice: &str, api: &str, key_file: PathBuf, zdr: bool) -> Tts {
        let url = format!("{api}/audio/speech");
        let (model, voice) = (model.into(), voice.into());
        Tts {
            model,
            voice,
            instructions: String::new(),
            url,
            key_file,
            zdr,
            google: None,
            google_rest: Mutex::new(None),
            heygen: None,
            fallback: true,
            rest: Mutex::new(None),
        }
    }

    /// Sets optional delivery instructions passed to OpenRouter speech models that support them (e.g. Gemini 3.8 TTS).
    pub fn with_instructions(mut self, instructions: &str) -> Tts {
        self.instructions = instructions.trim().to_string();
        self
    }

    /// Speaks with direct Google Gemini TTS first; falls back to HeyGen / OpenRouter when `fallback` is true.
    pub fn with_google(mut self, google: GoogleTts, fallback: bool) -> Tts {
        self.google = Some(google);
        self.fallback = fallback;
        self
    }

    /// Speaks with a HeyGen account's voice; `fallback` lets OpenRouter's voice speak when HeyGen fails.
    pub fn with_heygen(mut self, heygen: HeyGen, fallback: bool) -> Tts {
        self.heygen = Some(heygen);
        self.fallback = fallback;
        self
    }

    /// Whether at least one configured TTS provider has a readable, non-empty API key.
    pub fn ready(&self) -> bool {
        let has = |p: &PathBuf| std::fs::read_to_string(p).is_ok_and(|k| !k.trim().is_empty());
        self.google.as_ref().is_some_and(|g| has(&g.key_file))
            || self.heygen.as_ref().is_some_and(|h| has(&h.key_file))
            || has(&self.key_file)
    }

    /// Opens the connections ahead of the first reply, so its speech skips the TLS handshake. Any answer will do.
    pub fn warm(&self) {
        let mut urls = vec![];
        if let Some(g) = &self.google {
            urls.push(g.url.clone());
        }
        if let Some(h) = &self.heygen {
            urls.push(h.url.clone());
        }
        if std::fs::read_to_string(&self.key_file).is_ok_and(|k| !k.trim().is_empty()) {
            urls.push(self.url.clone());
        }
        for url in urls {
            tokio::spawn(async move {
                let _ = crate::util::http_client().get(url).timeout(Duration::from_secs(5)).send().await;
            });
        }
    }

    /// The text as PCM16 mono at RATE, normalized for voice-call audibility, and who spoke it: Google Gemini TTS when set and not resting, then HeyGen, else OpenRouter.
    pub async fn speak(&self, text: &str) -> Result<(Vec<u8>, By), String> {
        let (pcm, by) = self.speak_raw(text).await?;
        Ok((normalize_pcm(&pcm), by))
    }

    async fn speak_raw(&self, text: &str) -> Result<(Vec<u8>, By), String> {
        if let Some(g) = &self.google {
            let resting = self.google_rest.lock().unwrap().is_some_and(|until| Instant::now() < until);
            if !resting {
                match self.google(g, text).await {
                    Ok(pcm) => return Ok((pcm, By::Google)),
                    Err((e, rest)) => {
                        *self.google_rest.lock().unwrap() = Some(Instant::now() + rest);
                        if !self.fallback {
                            return Err(format!("google tts: {e}"));
                        }
                        eprintln!("seimei: voice: google tts: {e}; falling back for {} s", rest.as_secs());
                    }
                }
            } else if !self.fallback {
                return Err("google tts rests after a failure".into());
            }
        }
        if let Some(h) = &self.heygen {
            let resting = self.rest.lock().unwrap().is_some_and(|until| Instant::now() < until);
            if !resting {
                match self.heygen(h, text).await {
                    Ok(pcm) => return Ok((pcm, By::HeyGen)),
                    Err((e, rest)) => {
                        *self.rest.lock().unwrap() = Some(Instant::now() + rest);
                        if !self.fallback {
                            return Err(format!("heygen: {e}"));
                        }
                        eprintln!(
                            "seimei: voice: heygen: {e}; {} on OpenRouter speaks for {} s",
                            self.voice,
                            rest.as_secs()
                        );
                    }
                }
            } else if !self.fallback {
                return Err("heygen rests after a failure".into());
            }
        }
        Ok((self.openrouter(text).await?, By::OpenRouter))
    }

    /// Direct Google Gemini TTS via `:generateContent`, decoded from WAV or 24 kHz PCM16 and resampled to 16 kHz mono.
    async fn google(&self, g: &GoogleTts, text: &str) -> Result<Vec<u8>, (String, Duration)> {
        let key = std::fs::read_to_string(&g.key_file)
            .map_err(|e| (format!("no Google key: {e}"), REST_REFUSED))?;
        let key = key.trim();
        if key.is_empty() {
            return Err(("empty Google key".into(), REST_REFUSED));
        }
        let mut part = json!({ "text": text });
        if !g.instructions.trim().is_empty() {
            part["speechMetadata"] = json!({ "style": g.instructions.trim() });
        }
        let body = json!({
            "contents": [{ "role": "user", "parts": [part] }],
            "generationConfig": {
                "responseModalities": ["AUDIO"],
                "speechConfig": {
                    "voiceConfig": {
                        "prebuiltVoiceConfig": {
                            "voiceName": g.voice
                        }
                    }
                }
            }
        });
        let url = format!("{}/v1beta/models/{}:generateContent", g.url.trim_end_matches('/'), g.model);
        let send = crate::util::http_client()
            .post(url)
            .header("x-goog-api-key", key)
            .json(&body)
            .send();
        let r = match tokio::time::timeout(GOOGLE_TIMEOUT, send).await {
            Err(_) => return Err((format!("no answer in {} s", GOOGLE_TIMEOUT.as_secs()), REST_DOWN)),
            Ok(Err(e)) => return Err((e.to_string(), REST_DOWN)),
            Ok(Ok(r)) => r,
        };
        let status = r.status().as_u16();
        let retry = r.headers().get("retry-after").and_then(|v| v.to_str().ok()?.parse().ok());
        let text_body = match tokio::time::timeout(GOOGLE_TIMEOUT, r.text()).await {
            Ok(Ok(b)) => b,
            Ok(Err(e)) => return Err((e.to_string(), REST_DOWN)),
            Err(_) => return Err(("reply stalled".into(), REST_DOWN)),
        };
        if !(200..300).contains(&status) {
            let why = format!("HTTP {status}: {}", crate::util::cut(&text_body, 200));
            return Err((why, rest_for(Some(status), retry)));
        }
        let v: Value = serde_json::from_str(&text_body).map_err(|e| (format!("reply: {e}"), REST_DOWN))?;
        let (data_b64, mime) = extract_google_audio(&v).ok_or_else(|| ("no audio in reply".into(), REST_DOWN))?;
        let raw = base64::engine::general_purpose::STANDARD
            .decode(data_b64)
            .map_err(|e| (format!("base64: {e}"), REST_DOWN))?;
        if raw.is_empty() {
            return Err(("empty audio".into(), REST_DOWN));
        }
        // Gemini 3.8 TTS may return either RIFF WAV or raw 24 kHz linear PCM16.
        if raw.len() >= 44 && &raw[..4] == b"RIFF" {
            let parsed = crate::asr::google::parse_wav(&raw).map_err(|e| (e, REST_DOWN))?;
            return Ok(crate::asr::google::to_16k_mono(parsed.pcm, parsed.sample_rate, parsed.channels));
        }
        let sr = rate(mime);
        let samples: Vec<i16> = raw.as_chunks::<2>().0.iter().map(|b| i16::from_le_bytes(*b)).collect();
        Ok(resample(&samples, sr, RATE).iter().flat_map(|s| s.to_le_bytes()).collect())
    }

    /// HeyGen's streaming speech, read whole: it ends a few tenths of a second after its first audio.
    async fn heygen(&self, h: &HeyGen, text: &str) -> Result<Vec<u8>, (String, Duration)> {
        let key = std::fs::read_to_string(&h.key_file).map_err(|e| (format!("no HeyGen key: {e}"), REST_REFUSED))?;
        let body = json!({"model": h.model, "voice_id": h.voice, "text": text,
            "output_format": {"encoding": "pcm", "sample_rate_hertz": RATE}});
        let send = crate::util::http_client()
            .post(format!("{}/v3/models/audio/tts/stream", h.url))
            .header("X-Api-Key", key.trim())
            .json(&body)
            .send();
        let r = match tokio::time::timeout(HEYGEN_FIRST, send).await {
            Err(_) => return Err((format!("no answer in {} s", HEYGEN_FIRST.as_secs()), REST_DOWN)),
            Ok(Err(e)) => return Err((e.to_string(), REST_DOWN)),
            Ok(Ok(r)) => r,
        };
        let status = r.status().as_u16();
        let retry = r.headers().get("retry-after").and_then(|v| v.to_str().ok()?.parse().ok());
        let ctype = r.headers().get("content-type").and_then(|h| h.to_str().ok()).unwrap_or("").to_string();
        let rate = r
            .headers()
            .get("x-audio-sample-rate")
            .and_then(|v| v.to_str().ok()?.parse::<u32>().ok())
            .filter(|&r| r > 0)
            .unwrap_or(RATE);
        let bytes = match tokio::time::timeout(Duration::from_secs(20), r.bytes()).await {
            Ok(Ok(b)) => b,
            Ok(Err(e)) => return Err((e.to_string(), REST_DOWN)),
            Err(_) => return Err(("audio stalled".into(), REST_DOWN)),
        };
        if !(200..300).contains(&status) || !ctype.starts_with("audio/") {
            let body = String::from_utf8_lossy(&bytes);
            let why = format!("HTTP {status}: {}", crate::util::cut(&body, 200));
            return Err((why, rest_for(Some(status), retry)));
        }
        if bytes.is_empty() {
            return Err(("no audio".into(), REST_DOWN));
        }
        let samples: Vec<i16> = bytes.as_chunks::<2>().0.iter().map(|b| i16::from_le_bytes(*b)).collect();
        Ok(resample(&samples, rate, RATE).iter().flat_map(|s| s.to_le_bytes()).collect())
    }

    /// OpenRouter's speech, which returns its PCM (or WAV) whole and resamples to 16 kHz mono.
    async fn openrouter(&self, text: &str) -> Result<Vec<u8>, String> {
        let key = std::fs::read_to_string(&self.key_file).map_err(|e| format!("no OpenRouter key: {e}"))?;
        let mut body = json!({"model": self.model, "input": text, "voice": self.voice, "response_format": "pcm"});
        if !self.instructions.is_empty() {
            body["instructions"] = json!(self.instructions);
        }
        if self.zdr {
            body["provider"] = json!({"zdr": true});
        }
        let r = (crate::util::http_client()
            .post(&self.url)
            .timeout(Duration::from_secs(20))
            .bearer_auth(key.trim())
            .json(&body)
            .send()
            .await)
            .map_err(|e| e.to_string())?;
        let status = r.status();
        let ctype = r.headers().get("content-type").and_then(|h| h.to_str().ok()).unwrap_or("").to_string();
        let bytes = r.bytes().await.map_err(|e| e.to_string())?;
        if !status.is_success() {
            return Err(format!(
                "HTTP {}: {}",
                status.as_u16(),
                crate::util::cut(&String::from_utf8_lossy(&bytes), 200)
            ));
        }
        if bytes.len() >= 44 && &bytes[..4] == b"RIFF" {
            let parsed = crate::asr::google::parse_wav(&bytes)?;
            return Ok(crate::asr::google::to_16k_mono(parsed.pcm, parsed.sample_rate, parsed.channels));
        }
        let samples: Vec<i16> = bytes.as_chunks::<2>().0.iter().map(|b| i16::from_le_bytes(*b)).collect();
        let out = resample(&samples, rate(&ctype), RATE);
        Ok(out.iter().flat_map(|s| s.to_le_bytes()).collect())
    }
}

/// Finds the first inline audio payload and mime type in a Gemini `generateContent` response.
fn extract_google_audio(v: &Value) -> Option<(&str, &str)> {
    let parts = v["candidates"][0]["content"]["parts"].as_array()?;
    for p in parts {
        let inline = p.get("inlineData").or_else(|| p.get("inline_data"));
        if let Some(d) = inline
            && let Some(b64) = d["data"].as_str().filter(|s| !s.is_empty())
        {
            let mime = d["mimeType"].as_str().or_else(|| d["mime_type"].as_str()).unwrap_or("audio/L16;rate=24000");
            return Some((b64, mime));
        }
    }
    None
}

/// The sample rate in a content type such as `audio/pcm;rate=44100;channels=1`; 24 kHz when it says none.
fn rate(ctype: &str) -> u32 {
    ctype
        .split(';')
        .find_map(|p| p.trim().strip_prefix("rate=")?.parse::<u32>().ok())
        .filter(|&r| r > 0)
        .unwrap_or(24_000)
}

/// Cap resampled output to 10 minutes at 16 kHz (~19 MB) so extreme rate ratios cannot OOM the process.
const MAX_RESAMPLE_SAMPLES: usize = 16_000 * 600;

/// Linear interpolation after an O(N) prefix-sum moving average, which keeps speech clean when downsampling.
pub fn resample(x: &[i16], from: u32, to: u32) -> Vec<i16> {
    if from == 0 || to == 0 || x.is_empty() {
        return Vec::new();
    }
    if from == to {
        return x.to_vec();
    }
    let taps = (from / to).max(1) as usize;
    let smooth: Vec<f64> = if taps > 1 {
        let mut prefix = Vec::with_capacity(x.len() + 1);
        prefix.push(0.0f64);
        let mut acc = 0.0f64;
        for &s in x {
            acc += f64::from(s);
            prefix.push(acc);
        }
        (0..x.len())
            .map(|i| {
                let lo = i.saturating_sub(taps / 2);
                let hi = lo.saturating_add(taps).min(x.len());
                (prefix[hi] - prefix[lo]) / (hi - lo) as f64
            })
            .collect()
    } else {
        x.iter().map(|s| f64::from(*s)).collect()
    };
    let n = ((x.len() as u128 * u128::from(to) / u128::from(from)) as usize).min(MAX_RESAMPLE_SAMPLES);
    let step = f64::from(from) / f64::from(to);
    (0..n)
        .map(|i| {
            let p = i as f64 * step;
            let j = p as usize;
            let a = smooth[j.min(smooth.len() - 1)];
            let b = smooth[(j + 1).min(smooth.len() - 1)];
            (a + (b - a) * (p - j as f64)).round().clamp(-32768.0, 32767.0) as i16
        })
        .collect()
}

/// Normalizes 16 kHz mono PCM16 speech toward -15 dBFS active RMS with a C1 soft peak limiter.
pub fn normalize_pcm(pcm: &[u8]) -> Vec<u8> {
    let samples: Vec<f64> =
        pcm.as_chunks::<2>().0.iter().map(|b| f64::from(i16::from_le_bytes(*b)) / 32768.0).collect();
    if samples.is_empty() {
        return pcm.to_vec();
    }
    const FRAME: usize = 320;
    let mut active_sum = 0.0;
    let mut active_n = 0usize;
    for chunk in samples.chunks(FRAME) {
        let s: f64 = chunk.iter().map(|x| x * x).sum();
        if (s / chunk.len() as f64).sqrt() >= NORM_ACTIVE_FLOOR {
            active_sum += s;
            active_n += chunk.len();
        }
    }
    if active_n == 0 {
        return pcm.to_vec();
    }
    let active_rms = (active_sum / active_n as f64).sqrt();
    let gain = (NORM_TARGET_RMS / active_rms).clamp(0.5, NORM_MAX_GAIN);
    samples
        .iter()
        .flat_map(|&x| {
            let y = soft_limit(x * gain);
            ((y * 32768.0).round().clamp(-32768.0, 32767.0) as i16).to_le_bytes()
        })
        .collect()
}

fn soft_limit(x: f64) -> f64 {
    let a = x.abs();
    if a <= NORM_KNEE {
        x
    } else {
        let span = NORM_CEIL - NORM_KNEE;
        let y = NORM_KNEE + span * ((a - NORM_KNEE) / span).tanh();
        y.copysign(x)
    }
}

/// PCM16 mono at RATE played `speed` times as fast at the same pitch (WSOLA: overlap-add of 20 ms frames, each placed where it best continues the last).
pub fn stretch(pcm: &[u8], speed: f64) -> Vec<u8> {
    const N: usize = 320;
    const HOP: usize = N / 2;
    const SEEK: usize = 80;
    let x: Vec<f64> = pcm.as_chunks::<2>().0.iter().map(|b| f64::from(i16::from_le_bytes(*b))).collect();
    if !speed.is_finite() || (speed - 1.0).abs() < 0.01 || x.len() < 4 * N {
        return pcm.to_vec();
    }
    // A periodic Hann window: frames at HOP overlap to a constant 1.
    let win: Vec<f64> = (0..N).map(|i| 0.5 - 0.5 * (2.0 * std::f64::consts::PI * i as f64 / N as f64).cos()).collect();
    let frames = ((x.len() - N) as f64 / (HOP as f64 * speed)) as usize;
    let mut out = vec![0.0; frames * HOP + N];
    let mut prev = 0usize;
    for k in 0..=frames {
        let nominal = (k as f64 * HOP as f64 * speed) as usize;
        let at = if k == 0 {
            0
        } else {
            // The frame that best matches how the last one would go on, within SEEK of where it should start.
            let want = prev + HOP;
            let lo = nominal.saturating_sub(SEEK);
            let hi = (nominal + SEEK).min(x.len() - N);
            let score = |p: usize| -> f64 {
                (0..HOP).step_by(2).map(|i| x.get(want + i).copied().unwrap_or(0.0) * x[p + i]).sum()
            };
            (lo..=hi.max(lo)).max_by(|a, b| score(*a).total_cmp(&score(*b))).unwrap_or(nominal)
        };
        if at + N > x.len() {
            break;
        }
        for i in 0..N {
            out[k * HOP + i] += x[at + i] * win[i];
        }
        prev = at;
    }
    out.iter().flat_map(|s| (s.round().clamp(-32768.0, 32767.0) as i16).to_le_bytes()).collect()
}

/// Cuts a streaming reply into pieces to speak: whole sentences, and the first piece from a clause of FIRST_WORDS.
/// Markdown is dropped: the reply is heard.
#[derive(Default)]
pub struct Splitter {
    buf: String,
    continued: bool,
}

impl Splitter {
    pub fn new() -> Splitter {
        Splitter::default()
    }

    /// More text; the pieces it completes.
    pub fn push(&mut self, text: &str) -> Vec<String> {
        self.buf.push_str(text);
        let mut out = vec![];
        while let Some(at) = self.cut() {
            let piece: String = self.buf.drain(..at).collect();
            if let Some(p) = clean(&piece) {
                out.push(p);
                self.continued = true;
            }
        }
        out
    }

    /// The reply ended: what is left.
    pub fn end(&mut self) -> Option<String> {
        self.continued = false;
        clean(&std::mem::take(&mut self.buf))
    }

    /// Where the next piece ends: after a sentence's stop and its space, or a line break.
    fn cut(&self) -> Option<usize> {
        let b = self.buf.as_bytes();
        for i in 0..b.len() {
            let next = b.get(i + 1);
            // Markdown may close right after the stop, as in "**Done.**".
            let mut after = i + 1;
            while b.get(after).is_some_and(|c| matches!(c, b'*' | b'_' | b'`' | b')' | b'"')) {
                after += 1;
            }
            let stop = matches!(b[i], b'.' | b'!' | b'?') && b.get(after).is_some_and(|n| n.is_ascii_whitespace());
            if stop {
                // "e.g. this" stays whole: a stop needs a word of two letters or a number before it.
                let word = self.buf[..i].rsplit(|c: char| !c.is_alphanumeric()).next().unwrap_or("");
                if word.chars().count() >= 2 || word.chars().all(|c| c.is_ascii_digit()) {
                    return Some(after + 1);
                }
            }
            if b[i] == b'\n' {
                return Some(i + 1);
            }
            if matches!(b[i], b',' | b';' | b':') && next.is_some_and(|n| n.is_ascii_whitespace()) {
                let words = self.buf[..i].split_whitespace().count();
                let limit = if self.continued { CLAUSE_WORDS } else { FIRST_WORDS };
                if words >= limit {
                    return Some(i + 2);
                }
            }
        }
        None
    }
}

/// A piece as it is said: no markdown marks, links as their text, at least one letter.
fn clean(piece: &str) -> Option<String> {
    let mut s = String::new();
    let mut chars = piece.chars();
    let mut link = false;
    while let Some(c) = chars.next() {
        match c {
            '*' | '_' | '`' | '#' | '>' | '|' | '[' => {}
            ']' => {
                link = true;
                continue;
            }
            // [text](url) is said as text.
            '(' if link => {
                for c in chars.by_ref() {
                    if c == ')' {
                        break;
                    }
                }
            }
            _ => s.push(c),
        }
        link = false;
    }
    let s = s.split_whitespace().collect::<Vec<_>>().join(" ");
    let s = s.trim_start_matches(['-', ' ']).to_string();
    s.chars().any(char::is_alphanumeric).then_some(s)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_sentences_and_the_first_clause() {
        let mut s = Splitter::new();
        let mut got = vec![];
        for piece in [
            "Yeah, so the echo test went through, the build",
            "'s on your phone. Version 3.5 is ",
            "out! Give it a call",
        ] {
            got.extend(s.push(piece));
        }
        got.extend(s.end());
        assert_eq!(
            got,
            [
                "Yeah, so the echo test went through,",
                "the build's on your phone.",
                "Version 3.5 is out!",
                "Give it a call"
            ]
        );
    }

    #[test]
    fn drops_markdown() {
        let mut s = Splitter::new();
        let got = s.push("**Done.** See [the doc](https://x.y/z) now.\n- `cargo test` passes\n");
        assert_eq!(got, ["Done.", "See the doc now.", "cargo test passes"]);
    }

    #[test]
    fn resamples_by_length() {
        let x: Vec<i16> = (0..44100).map(|i| ((i as f64 * 0.01).sin() * 1000.0) as i16).collect();
        let y = resample(&x, 44100, 16000);
        assert_eq!(y.len(), 16000);
        assert_eq!(rate("audio/pcm;rate=44100;channels=1"), 44100);
    }

    #[test]
    fn stretches_by_speed_and_keeps_pitch() {
        // One second of a 200 Hz tone.
        let pcm: Vec<u8> = (0..16_000)
            .flat_map(|i| {
                (((f64::from(i) * 2.0 * std::f64::consts::PI * 200.0 / 16_000.0).sin() * 8000.0) as i16).to_le_bytes()
            })
            .collect();
        assert_eq!(stretch(&pcm, 1.0), pcm);
        let fast = stretch(&pcm, 1.25);
        let secs = fast.len() as f64 / 32_000.0;
        assert!((0.78..0.84).contains(&secs), "{secs} s");
        // The pitch stays: zero crossings per second, about 400 for 200 Hz.
        let s: Vec<i16> = fast.as_chunks::<2>().0.iter().map(|b| i16::from_le_bytes(*b)).collect();
        let mid = &s[800..s.len() - 800];
        let crossings = mid.windows(2).filter(|w| (w[0] < 0) != (w[1] < 0)).count() as f64;
        let hz = crossings / 2.0 / (mid.len() as f64 / 16_000.0);
        assert!((190.0..210.0).contains(&hz), "{hz} Hz");
    }

    #[test]
    fn splits_russian() {
        let mut s = Splitter::new();
        let mut got = s.push("Да, тест эха прошёл, сборка уже на телефоне. Версия 3.5 вышла! Звони");
        got.extend(s.end());
        assert_eq!(got, ["Да, тест эха прошёл, сборка уже на телефоне.", "Версия 3.5 вышла!", "Звони"]);
    }

    #[test]
    fn splits_long_continued_clauses() {
        let mut s = Splitter::new();
        let mut got = s.push(
            "First sentence is done. Then we checked the server logs and the audio pipeline and the client buffer, and found the root cause.",
        );
        got.extend(s.end());
        assert_eq!(
            got,
            [
                "First sentence is done.",
                "Then we checked the server logs and the audio pipeline and the client buffer,",
                "and found the root cause.",
            ]
        );
    }

    #[test]
    fn normalizes_quiet_tts_without_clipping() {
        let rms = |pcm: &[u8]| -> f64 {
            let s: Vec<f64> =
                pcm.as_chunks::<2>().0.iter().map(|b| f64::from(i16::from_le_bytes(*b)) / 32768.0).collect();
            (s.iter().map(|x| x * x).sum::<f64>() / s.len() as f64).sqrt()
        };
        let peak = |pcm: &[u8]| -> f64 {
            pcm.as_chunks::<2>()
                .0
                .iter()
                .map(|b| (f64::from(i16::from_le_bytes(*b)) / 32768.0).abs())
                .fold(0.0, f64::max)
        };
        // Quiet speech (~ -24 dBFS sine) padded with silence should boost toward -15 dBFS RMS without clipping.
        let mut quiet = vec![0u8; 3200];
        quiet.extend((0..8000i32).flat_map(|i| (((f64::from(i) * 0.1).sin() * 2800.0) as i16).to_le_bytes()));
        quiet.extend(vec![0u8; 3200]);
        let boosted = normalize_pcm(&quiet);
        let active_before = rms(&quiet[3200..19200]);
        let active_after = rms(&boosted[3200..19200]);
        assert!(active_after > active_before * 2.0, "before {active_before}, after {active_after}");
        assert!((0.15..=0.20).contains(&active_after), "active rms {active_after}");
        assert!(peak(&boosted) <= NORM_CEIL + 0.002, "peak {}", peak(&boosted));

        // Hot transient speech stays strictly below the soft-limit ceiling.
        let hot: Vec<u8> = (0..6400i32)
            .flat_map(|i| {
                let amp = if i % 400 == 0 { 32000.0 } else { 3000.0 };
                (((f64::from(i) * 0.1).sin() * amp).round().clamp(-32768.0, 32767.0) as i16).to_le_bytes()
            })
            .collect();
        let limited = normalize_pcm(&hot);
        assert!(peak(&limited) <= NORM_CEIL + 0.002, "limited peak {}", peak(&limited));

        // Low-level noise (~ -48 dBFS, active_n == 0) is left completely untouched.
        let low_noise: Vec<u8> =
            (0..3200i32).flat_map(|i| (((f64::from(i) * 0.1).sin() * 180.0) as i16).to_le_bytes()).collect();
        assert_eq!(normalize_pcm(&low_noise), low_noise);

        // Loud input (~ -6 dBFS sine) is attenuated toward -15 dBFS.
        let loud: Vec<u8> =
            (0..6400i32).flat_map(|i| (((f64::from(i) * 0.1).sin() * 23000.0) as i16).to_le_bytes()).collect();
        let tamed = normalize_pcm(&loud);
        assert!(rms(&tamed) < rms(&loud) * 0.65, "before {}, after {}", rms(&loud), rms(&tamed));
        assert!(peak(&tamed) <= NORM_CEIL + 0.002, "tamed peak {}", peak(&tamed));

        // Empty, odd-byte, and i16::MIN buffers never panic or overflow.
        assert_eq!(normalize_pcm(&[]), Vec::<u8>::new());
        assert_eq!(normalize_pcm(&[0x42]), vec![0x42]);
        let odd_active: Vec<u8> =
            (0..320i32).flat_map(|_| 4000i16.to_le_bytes()).chain(std::iter::once(0xAB)).collect();
        assert_eq!(normalize_pcm(&odd_active).len(), 640);
        let min_samples: Vec<u8> = (0..640i32).flat_map(|_| i16::MIN.to_le_bytes()).collect();
        let min_out = normalize_pcm(&min_samples);
        assert_eq!(min_out.len(), min_samples.len());
        assert!(peak(&min_out) <= NORM_CEIL + 0.002, "i16::MIN peak {}", peak(&min_out));
    }

    #[test]
    fn heygen_rests_by_why_it_failed() {
        assert_eq!(rest_for(Some(402), None), REST_REFUSED);
        assert_eq!(rest_for(Some(429), Some(3)), Duration::from_secs(3));
        assert_eq!(rest_for(Some(429), Some(900)), Duration::from_secs(60));
        assert_eq!(rest_for(Some(429), None), REST_BUSY);
        assert_eq!(rest_for(Some(503), None), REST_DOWN);
        assert_eq!(rest_for(None, None), REST_DOWN);
    }

    #[tokio::test]
    async fn google_tts_resamples_24k_pcm_and_falls_back() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        let dir = std::env::temp_dir().join(format!("seimei-google-tts-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let gkey = dir.join("google.key");
        let okey = dir.join("openrouter.key");
        std::fs::write(&gkey, "gm-test-key\n").unwrap();
        std::fs::write(&okey, "or-test-key\n").unwrap();

        // 0.25 s of 24 kHz PCM16 (6000 samples = 12000 bytes) -> should resample to 4000 samples (8000 bytes) at 16 kHz.
        let pcm24: Vec<u8> = (0..6000i32)
            .flat_map(|i| (((f64::from(i) * 0.1).sin() * 7000.0) as i16).to_le_bytes())
            .collect();
        let b64 = base64::engine::general_purpose::STANDARD.encode(&pcm24);
        let google_reply = json!({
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
        })
        .to_string();

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let seen = std::sync::Arc::new(Mutex::new(Vec::<String>::new()));
        let seen2 = seen.clone();
        tokio::spawn(async move {
            let mut google_calls = 0usize;
            for _ in 0..3 {
                let Ok((mut s, _)) = listener.accept().await else { break };
                let mut buf = vec![0u8; 8192];
                let n = s.read(&mut buf).await.unwrap_or(0);
                let req = String::from_utf8_lossy(&buf[..n]).to_string();
                seen2.lock().unwrap().push(req.clone());
                if req.starts_with("POST /v1beta/models/gemini-3.8-flash-lite-tts:generateContent") {
                    google_calls += 1;
                    if google_calls == 1 {
                        let resp = format!(
                            "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{google_reply}",
                            google_reply.len()
                        );
                        let _ = s.write_all(resp.as_bytes()).await;
                    } else {
                        let err = r#"{"error":{"message":"quota"}}"#;
                        let resp = format!(
                            "HTTP/1.1 402 Payment Required\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{err}",
                            err.len()
                        );
                        let _ = s.write_all(resp.as_bytes()).await;
                    }
                } else {
                    let fallback_pcm = vec![0u8; 3200];
                    let head = format!(
                        "HTTP/1.1 200 OK\r\ncontent-type: audio/pcm;rate=16000;channels=1\r\ncontent-length: {}\r\nconnection: close\r\n\r\n",
                        fallback_pcm.len()
                    );
                    let _ = s.write_all(head.as_bytes()).await;
                    let _ = s.write_all(&fallback_pcm).await;
                }
            }
        });

        let tts = Tts::new("heygen/heygen-voice-1-turbo", "bram", &format!("http://127.0.0.1:{port}/api/v1"), okey, false)
            .with_google(
                GoogleTts {
                    model: GOOGLE_TTS_MODEL.into(),
                    voice: GOOGLE_TTS_VOICE.into(),
                    instructions: "calm and concise".into(),
                    url: format!("http://127.0.0.1:{port}"),
                    key_file: gkey,
                },
                true,
            );

        let (pcm, by) = tts.speak("Build is green.").await.unwrap();
        assert_eq!(by, By::Google);
        assert_eq!(pcm.len(), 8000);
        // Second call triggers 402 on Google -> falls back to OpenRouter.
        let (pcm2, by2) = tts.speak("Second sentence.").await.unwrap();
        assert_eq!(by2, By::OpenRouter);
        assert_eq!(pcm2.len(), 3200);
        let reqs = seen.lock().unwrap();
        assert!(reqs[0].to_lowercase().contains("x-goog-api-key: gm-test-key"), "{}", reqs[0]);
        assert!(reqs[0].contains("\"voiceName\":\"Zephyr\""), "{}", reqs[0]);
        assert!(reqs[0].contains("\"style\":\"calm and concise\""), "{}", reqs[0]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn openrouter_gemini_tts_passes_instructions_and_resamples_24k() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        let dir = std::env::temp_dir().join(format!("seimei-or-gemini-tts-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let okey = dir.join("openrouter.key");
        std::fs::write(&okey, "or-test-key\n").unwrap();

        let pcm24: Vec<u8> = (0..6000i32)
            .flat_map(|i| (((f64::from(i) * 0.1).sin() * 6000.0) as i16).to_le_bytes())
            .collect();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let seen = std::sync::Arc::new(Mutex::new(String::new()));
        let seen2 = seen.clone();
        tokio::spawn(async move {
            let (mut s, _) = listener.accept().await.unwrap();
            let mut buf = vec![0u8; 4096];
            let n = s.read(&mut buf).await.unwrap_or(0);
            *seen2.lock().unwrap() = String::from_utf8_lossy(&buf[..n]).to_string();
            let head = format!(
                "HTTP/1.1 200 OK\r\ncontent-type: audio/pcm;rate=24000;channels=1\r\ncontent-length: {}\r\nconnection: close\r\n\r\n",
                pcm24.len()
            );
            let _ = s.write_all(head.as_bytes()).await;
            let _ = s.write_all(&pcm24).await;
        });

        let tts = Tts::new(
            "google/gemini-3.8-flash-lite-tts",
            "Zephyr",
            &format!("http://127.0.0.1:{port}/api/v1"),
            okey,
            false,
        )
        .with_instructions("warm and brisk");
        let (pcm, by) = tts.speak("All tests pass.").await.unwrap();
        assert_eq!(by, By::OpenRouter);
        assert_eq!(pcm.len(), 8000);
        let req = seen.lock().unwrap().clone();
        assert!(req.contains("\"model\":\"google/gemini-3.8-flash-lite-tts\""), "{req}");
        assert!(req.contains("\"instructions\":\"warm and brisk\""), "{req}");
        assert!(req.contains("\"response_format\":\"pcm\""), "{req}");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
