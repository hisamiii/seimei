use base64::Engine;
use serde_json::json;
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
#[derive(serde::Deserialize)]
struct Reply {
    #[serde(default)]
    candidates: Vec<Candidate>,
}
#[derive(serde::Deserialize)]
struct Candidate {
    content: Option<Content>,
}
#[derive(serde::Deserialize)]
struct Content {
    #[serde(default)]
    parts: Vec<Part>,
}
#[derive(serde::Deserialize)]
struct Part {
    #[serde(rename = "inlineData", alias = "inline_data")]
    inline: Option<Inline>,
}
#[derive(serde::Deserialize)]
struct Inline {
    #[serde(rename = "mimeType", alias = "mime_type", default = "default_mime")]
    mime: String,
    #[serde(default)]
    data: String,
}
fn default_mime() -> String {
    "audio/L16;rate=24000".into()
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
        let reply: Reply = serde_json::from_slice(&bytes).map_err(|e| format!("reply: {e}"))?;
        let inline = reply
            .candidates
            .into_iter()
            .next()
            .and_then(|c| c.content)
            .and_then(|c| c.parts.into_iter().find_map(|p| p.inline.filter(|i| !i.data.is_empty())))
            .ok_or("no audio in reply")?;
        let raw = base64::engine::general_purpose::STANDARD.decode(inline.data).map_err(|e| format!("base64: {e}"))?;
        let pcm = super::pcm::decode_audio(&raw, rate(&inline.mime))?;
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
pub fn normalize_pcm(pcm: &[u8]) -> Vec<u8> {
    let samples: Vec<f64> =
        pcm.as_chunks::<2>().0.iter().map(|b| f64::from(i16::from_le_bytes(*b)) / 32768.0).collect();
    if samples.is_empty() {
        return pcm.to_vec();
    }
    const FRAME: usize = 320;
    let (mut active_sum, mut active_n) = (0.0, 0usize);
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
    let gain = (NORM_TARGET_RMS / (active_sum / active_n as f64).sqrt()).clamp(0.5, NORM_MAX_GAIN);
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
        assert_eq!(
            s.push("**Done.** See [the doc](https://x.y/z) now.\n- `cargo test` passes\n"),
            ["Done.", "See the doc now.", "cargo test passes"]
        );
    }
    #[test]
    fn resamples_by_length() {
        let x: Vec<i16> = (0..44100).map(|i| ((i as f64 * 0.01).sin() * 1000.0) as i16).collect();
        assert_eq!(resample(&x, 44100, 16000).len(), 16000);
        assert_eq!(rate("audio/pcm;rate=44100;channels=1"), 44100);
    }
    #[test]
    fn stretches_by_speed_and_keeps_pitch() {
        let pcm: Vec<u8> = (0..16_000)
            .flat_map(|i| {
                (((f64::from(i) * 2.0 * std::f64::consts::PI * 200.0 / 16_000.0).sin() * 8000.0) as i16).to_le_bytes()
            })
            .collect();
        assert_eq!(stretch(&pcm, 1.0), pcm);
        let fast = stretch(&pcm, 1.25);
        let secs = fast.len() as f64 / 32_000.0;
        assert!((0.78..0.84).contains(&secs), "{secs} s");
        let s: Vec<i16> = fast.as_chunks::<2>().0.iter().map(|b| i16::from_le_bytes(*b)).collect();
        let mid = &s[800..s.len() - 800];
        let hz =
            mid.windows(2).filter(|w| (w[0] < 0) != (w[1] < 0)).count() as f64 / 2.0 / (mid.len() as f64 / 16_000.0);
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
        let mut got = s.push("First sentence is done. Then we checked the server logs and the audio pipeline and the client buffer, and found the root cause.");
        got.extend(s.end());
        assert_eq!(
            got,
            [
                "First sentence is done.",
                "Then we checked the server logs and the audio pipeline and the client buffer,",
                "and found the root cause."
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
        let mut quiet = vec![0u8; 3200];
        quiet.extend((0..8000i32).flat_map(|i| (((f64::from(i) * 0.1).sin() * 2800.0) as i16).to_le_bytes()));
        quiet.extend(vec![0u8; 3200]);
        let boosted = normalize_pcm(&quiet);
        let (before, after) = (rms(&quiet[3200..19200]), rms(&boosted[3200..19200]));
        assert!(after > before * 2.0 && (0.15..=0.20).contains(&after), "before {before}, after {after}");
        assert!(peak(&boosted) <= NORM_CEIL + 0.002, "peak {}", peak(&boosted));
        let hot: Vec<u8> = (0..6400i32)
            .flat_map(|i| {
                (((f64::from(i) * 0.1).sin() * if i % 400 == 0 { 32000.0 } else { 3000.0 })
                    .round()
                    .clamp(-32768.0, 32767.0) as i16)
                    .to_le_bytes()
            })
            .collect();
        assert!(peak(&normalize_pcm(&hot)) <= NORM_CEIL + 0.002);
        let low_noise: Vec<u8> =
            (0..3200i32).flat_map(|i| (((f64::from(i) * 0.1).sin() * 180.0) as i16).to_le_bytes()).collect();
        assert_eq!(normalize_pcm(&low_noise), low_noise);
        let loud: Vec<u8> =
            (0..6400i32).flat_map(|i| (((f64::from(i) * 0.1).sin() * 23000.0) as i16).to_le_bytes()).collect();
        let tamed = normalize_pcm(&loud);
        assert!(rms(&tamed) < rms(&loud) * 0.65 && peak(&tamed) <= NORM_CEIL + 0.002);
        assert_eq!(normalize_pcm(&[]), Vec::<u8>::new());
        assert_eq!(normalize_pcm(&[0x42]), vec![0x42]);
        let odd_active: Vec<u8> =
            (0..320i32).flat_map(|_| 4000i16.to_le_bytes()).chain(std::iter::once(0xAB)).collect();
        assert_eq!(normalize_pcm(&odd_active).len(), 640);
        let min_samples: Vec<u8> = (0..640i32).flat_map(|_| i16::MIN.to_le_bytes()).collect();
        let min_out = normalize_pcm(&min_samples);
        assert_eq!(min_out.len(), min_samples.len());
        assert!(peak(&min_out) <= NORM_CEIL + 0.002);
    }
    #[tokio::test]
    async fn google_tts_resamples_24k_pcm() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let dir = std::env::temp_dir().join(format!("seimei-google-tts-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let gkey = dir.join("google.key");
        std::fs::write(&gkey, "gm-test-key\n").unwrap();
        let pcm24: Vec<u8> =
            (0..6000i32).flat_map(|i| (((f64::from(i) * 0.1).sin() * 7000.0) as i16).to_le_bytes()).collect();
        let b64 = base64::engine::general_purpose::STANDARD.encode(&pcm24);
        let google_reply = json!({"candidates": [{"content": {"parts": [{"inlineData": {"mimeType": "audio/L16;codec=pcm;rate=24000", "data": b64}}]}}]}).to_string();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let seen = std::sync::Arc::new(std::sync::Mutex::new(String::new()));
        let seen2 = seen.clone();
        tokio::spawn(async move {
            let (mut s, _) = listener.accept().await.unwrap();
            let mut buf = vec![0u8; 8192];
            let n = s.read(&mut buf).await.unwrap_or(0);
            *seen2.lock().unwrap() = String::from_utf8_lossy(&buf[..n]).to_string();
            let resp = format!(
                "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{google_reply}",
                google_reply.len()
            );
            let _ = s.write_all(resp.as_bytes()).await;
        });
        let tts = Tts::new(Some(GoogleTts {
            model: GOOGLE_TTS_MODEL.into(),
            voice: GOOGLE_TTS_VOICE.into(),
            instructions: "calm and concise".into(),
            url: format!("http://127.0.0.1:{port}"),
            key_file: gkey,
        }));
        let (pcm, by) = tts.speak("Build is green.").await.unwrap();
        assert_eq!((by, pcm.len()), (By::Google, 8000));
        let req = seen.lock().unwrap().clone();
        assert!(req.to_lowercase().contains("x-goog-api-key: gm-test-key"), "{req}");
        assert!(req.contains("\"voiceName\":\"Zephyr\"") && req.contains("\"style\":\"calm and concise\""), "{req}");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
