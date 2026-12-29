use base64::Engine;
use serde_json::{Value, json};
use std::{path::PathBuf, time::Duration};
pub const GOOGLE_TTS_MODEL: &str = "gemini-3.8-flash-lite-tts";
pub const GOOGLE_TTS_VOICE: &str = "Zephyr";
pub const GOOGLE_TTS_URL: &str = "https://generativelanguage.googleapis.com";
pub const RATE: u32 = 16_000;
const FIRST_WORDS: usize = 5;
const CLAUSE_WORDS: usize = 12;
const NORM_TARGET_RMS: f64 = 0.178;
const NORM_ACTIVE_FLOOR: f64 = 0.0056;
const NORM_MAX_GAIN: f64 = 3.0;
const NORM_KNEE: f64 = 0.75;
const NORM_CEIL: f64 = 0.89;
const GOOGLE_TIMEOUT: Duration = Duration::from_secs(15);
pub struct GoogleTts {
    pub model: String,
    pub voice: String,
    pub instructions: String,
    pub url: String,
    pub key_file: PathBuf,
}
pub struct Tts {
    google: Option<GoogleTts>,
}
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum By {
    Google,
}
impl By {
    pub fn name(self) -> &'static str {
        "google"
    }
}
impl Tts {
    pub fn new(google: Option<GoogleTts>) -> Tts {
        Tts { google }
    }
    pub fn ready(&self) -> bool {
        self.google.as_ref().is_some_and(|g| std::fs::read_to_string(&g.key_file).is_ok_and(|k| !k.trim().is_empty()))
    }
    pub fn warm(&self) {
        if let Some(g) = &self.google {
            let url = g.url.clone();
            tokio::spawn(async move {
                let _ = crate::util::http_client().get(url).timeout(Duration::from_secs(5)).send().await;
            });
        }
    }
    pub async fn speak(&self, text: &str) -> Result<(Vec<u8>, By), String> {
        let g = self.google.as_ref().ok_or("no Google TTS key configured")?;
        let key = std::fs::read_to_string(&g.key_file).map_err(|e| format!("no Google key: {e}"))?;
        let key = key.trim();
        if key.is_empty() {
            return Err("empty Google key".into());
        }
        let mut part = json!({ "text": text });
        if !g.instructions.trim().is_empty() {
            part["speechMetadata"] = json!({ "style": g.instructions.trim() });
        }
        let body = json!({ "contents": [{ "role": "user", "parts": [part] }], "generationConfig": { "responseModalities": ["AUDIO"], "speechConfig": { "voiceConfig": { "prebuiltVoiceConfig": { "voiceName": g.voice } } } } });
        let url = format!("{}/v1beta/models/{}:generateContent", g.url.trim_end_matches('/'), g.model);
        let req = crate::util::http_client().post(url).header("x-goog-api-key", key).json(&body);
        let r = tokio::time::timeout(GOOGLE_TIMEOUT, req.send())
            .await
            .map_err(|_| format!("no answer in {} s", GOOGLE_TIMEOUT.as_secs()))?
            .map_err(|e| e.to_string())?;
        let status = r.status().as_u16();
        let bytes = tokio::time::timeout(GOOGLE_TIMEOUT, r.bytes())
            .await
            .map_err(|_| "reply stalled".to_string())?
            .map_err(|e| e.to_string())?;
        if !(200..300).contains(&status) {
            return Err(format!("HTTP {status}: {}", crate::util::cut(&String::from_utf8_lossy(&bytes), 200)));
        }
        let reply: Value = serde_json::from_slice(&bytes).map_err(|e| format!("reply: {e}"))?;
        let parts = reply["candidates"][0]["content"]["parts"].as_array().ok_or("no audio in reply")?;
        let (mime, data) = parts
            .iter()
            .find_map(|p| {
                let i = p.get("inlineData").or_else(|| p.get("inline_data"))?;
                let data = i["data"].as_str().filter(|d| !d.is_empty())?;
                Some((
                    i["mimeType"].as_str().or_else(|| i["mime_type"].as_str()).unwrap_or("audio/L16;rate=24000"),
                    data,
                ))
            })
            .ok_or("no audio in reply")?;
        let raw = base64::engine::general_purpose::STANDARD.decode(data).map_err(|e| format!("base64: {e}"))?;
        let pcm = super::pcm::decode_audio(&raw, rate(mime))?;
        Ok((normalize_pcm(&pcm), By::Google))
    }
}
fn rate(ctype: &str) -> u32 {
    ctype
        .split(';')
        .find_map(|p| p.trim().strip_prefix("rate=")?.parse::<u32>().ok())
        .filter(|&r| r > 0)
        .unwrap_or(24_000)
}
const MAX_RESAMPLE_SAMPLES: usize = 16_000 * 600;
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
        prefix.push(0.0);
        let mut acc = 0.0;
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
    let at = |i: usize| smooth[i.min(smooth.len() - 1)];
    (0..n)
        .map(|i| {
            let p = i as f64 * step;
            let (j, f) = (p as usize, p.fract());
            let (a, b) = (at(j), at(j + 1));
            (a + (b - a) * f).round().clamp(-32768.0, 32767.0) as i16
        })
        .collect()
}
pub fn normalize_pcm(pcm: &[u8]) -> Vec<u8> {
    let samples: Vec<f64> =
        pcm.as_chunks::<2>().0.iter().map(|b| f64::from(i16::from_le_bytes(*b)) / 32768.0).collect();
    let (mut sum, mut n) = (0.0, 0usize);
    for chunk in samples.chunks(320) {
        let s: f64 = chunk.iter().map(|x| x * x).sum();
        if (s / chunk.len() as f64).sqrt() >= NORM_ACTIVE_FLOOR {
            sum += s;
            n += chunk.len();
        }
    }
    if n == 0 {
        return pcm.to_vec();
    }
    let gain = (NORM_TARGET_RMS / (sum / n as f64).sqrt()).clamp(0.5, NORM_MAX_GAIN);
    samples
        .iter()
        .flat_map(|&x| ((soft_limit(x * gain) * 32768.0).round().clamp(-32768.0, 32767.0) as i16).to_le_bytes())
        .collect()
}
fn soft_limit(x: f64) -> f64 {
    let a = x.abs();
    if a <= NORM_KNEE {
        x
    } else {
        let span = NORM_CEIL - NORM_KNEE;
        (NORM_KNEE + span * ((a - NORM_KNEE) / span).tanh()).copysign(x)
    }
}
pub fn stretch(pcm: &[u8], speed: f64) -> Vec<u8> {
    const N: usize = 320;
    const HOP: usize = N / 2;
    const SEEK: usize = 80;
    let x: Vec<f64> = pcm.as_chunks::<2>().0.iter().map(|b| f64::from(i16::from_le_bytes(*b))).collect();
    if !speed.is_finite() || (speed - 1.0).abs() < 0.01 || x.len() < 4 * N {
        return pcm.to_vec();
    }
    let win: Vec<f64> = (0..N).map(|i| 0.5 - 0.5 * (2.0 * std::f64::consts::PI * i as f64 / N as f64).cos()).collect();
    let frames = ((x.len() - N) as f64 / (HOP as f64 * speed)) as usize;
    let mut out = vec![0.0; frames * HOP + N];
    let mut prev = 0usize;
    for k in 0..=frames {
        let nominal = (k as f64 * HOP as f64 * speed) as usize;
        let at = if k == 0 {
            0
        } else {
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
#[derive(Default)]
pub struct Splitter {
    buf: String,
    continued: bool,
}
impl Splitter {
    pub fn new() -> Splitter {
        Splitter::default()
    }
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
    pub fn end(&mut self) -> Option<String> {
        self.continued = false;
        clean(&std::mem::take(&mut self.buf))
    }
    fn cut(&self) -> Option<usize> {
        let b = self.buf.as_bytes();
        for i in 0..b.len() {
            let next = b.get(i + 1);
            let mut after = i + 1;
            while b.get(after).is_some_and(|c| matches!(c, b'*' | b'_' | b'`' | b')' | b'"')) {
                after += 1;
            }
            if matches!(b[i], b'.' | b'!' | b'?') && b.get(after).is_some_and(|n| n.is_ascii_whitespace()) {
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
                if words >= if self.continued { CLAUSE_WORDS } else { FIRST_WORDS } {
                    return Some(i + 2);
                }
            }
        }
        None
    }
}
fn clean(piece: &str) -> Option<String> {
    let (mut s, mut link) = (String::new(), false);
    let mut chars = piece.chars();
    while let Some(c) = chars.next() {
        match c {
            '*' | '_' | '`' | '#' | '>' | '|' | '[' => {}
            ']' => {
                link = true;
                continue;
            }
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
