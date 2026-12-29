//! The direct call's voice (docs/voice-direct.md): text to speech via direct Google Gemini TTS, and the splitter that cuts a streaming reply into what to speak.

use std::path::PathBuf;
use std::time::Duration;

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
const GOOGLE_TIMEOUT: Duration = Duration::from_secs(15);

/// Direct Google Gemini TTS (`gemini-3.8-flash-lite-tts` or `gemini-3.8-flash-tts`).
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

/// Decode WAV or raw linear PCM16 LE at `default_rate` into 16 kHz mono PCM16 bytes.
fn decode_audio(raw: &[u8], default_rate: u32) -> Result<Vec<u8>, String> {
    if raw.is_empty() {
        return Err("empty audio".into());
    }
    if raw.len() >= 44 && &raw[..4] == b"RIFF" {
        let parsed = crate::asr::google::parse_wav(raw)?;
        return Ok(crate::asr::google::to_16k_mono(parsed.pcm, parsed.sample_rate, parsed.channels));
    }
    let samples: Vec<i16> = raw.as_chunks::<2>().0.iter().map(|b| i16::from_le_bytes(*b)).collect();
    Ok(resample(&samples, default_rate, RATE).iter().flat_map(|s| s.to_le_bytes()).collect())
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

    /// The text as PCM16 mono at RATE, normalized for voice-call audibility.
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
        let body = json!({
            "contents": [{ "role": "user", "parts": [part] }],
            "generationConfig": {
                "responseModalities": ["AUDIO"],
                "speechConfig": { "voiceConfig": { "prebuiltVoiceConfig": { "voiceName": g.voice } } }
            }
        });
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
        let v: Value = serde_json::from_slice(&bytes).map_err(|e| format!("reply: {e}"))?;
        let (data_b64, mime) = extract_google_audio(&v).ok_or("no audio in reply")?;
        let raw = base64::engine::general_purpose::STANDARD.decode(data_b64).map_err(|e| format!("base64: {e}"))?;
        let pcm = decode_audio(&raw, rate(mime))?;
        Ok((normalize_pcm(&pcm), By::Google))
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

    #[tokio::test]
    async fn google_tts_resamples_24k_pcm() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        let dir = std::env::temp_dir().join(format!("seimei-google-tts-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let gkey = dir.join("google.key");
        std::fs::write(&gkey, "gm-test-key\n").unwrap();

        let pcm24: Vec<u8> = (0..6000i32)
            .flat_map(|i| (((f64::from(i) * 0.1).sin() * 7000.0) as i16).to_le_bytes())
            .collect();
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
        assert_eq!(by, By::Google);
        assert_eq!(pcm.len(), 8000);
        let req = seen.lock().unwrap().clone();
        assert!(req.to_lowercase().contains("x-goog-api-key: gm-test-key"), "{req}");
        assert!(req.contains("\"voiceName\":\"Zephyr\"") && req.contains("\"style\":\"calm and concise\""), "{req}");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
