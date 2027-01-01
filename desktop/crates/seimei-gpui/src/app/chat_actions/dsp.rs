//! Pure Rust DSP port of web/pcm.js and web/phrases.js for native voice calls and dictation.
//! Includes 16 kHz resampling, PCM16/WAV encoding, energy VAD, phrase cutting, and echo-adaptive barge-in.

use std::collections::VecDeque;

pub const RATE: u32 = 16_000;
/// 20 ms at 16 kHz: one frame up the WebSocket.
pub const FRAME: usize = 320;

const HIST_BINS: usize = 400;
const HIST_MIN_DB: f64 = -100.0;
const HIST_SCALE: f64 = 4.0;

#[derive(Clone, Copy, Debug)]
pub struct VadConfig {
    pub frame_ms: u32,
    pub silence_ms: u32,
    pub spec_ms: u32,
    pub max_phrase_ms: u32,
    pub min_voice_ms: u32,
    pub preroll_ms: u32,
    pub margin_db: f64,
    pub hold_db: f64,
    pub min_db: f64,
    pub warmup_ms: u32,
    pub onset_ms: u32,
    pub echo_db: f64,
    pub echo_start: f64,
    pub echo_fall_db: f64,
}

pub const CUT_CONFIG: VadConfig = VadConfig {
    frame_ms: 20,
    silence_ms: 400,
    spec_ms: 250,
    max_phrase_ms: 15_000,
    min_voice_ms: 300,
    preroll_ms: 500,
    margin_db: 8.0,
    hold_db: 6.0,
    min_db: -62.0,
    warmup_ms: 400,
    onset_ms: 60,
    echo_db: 6.0,
    echo_start: 10.0,
    echo_fall_db: 15.0,
};

pub const BARGE_CONFIG: VadConfig = VadConfig { margin_db: 10.0, min_db: -42.0, onset_ms: 120, ..CUT_CONFIG };

/// Takes mono samples at the microphone's rate and returns them at 16 kHz via box averaging.
pub struct Down {
    ratio: f64,
    buf: Vec<f32>,
    t: f64,
}

impl Down {
    pub fn new(from_rate: u32) -> Self {
        let ratio = (from_rate.max(1) as f64) / (RATE as f64);
        Self { ratio, buf: Vec::new(), t: 0.0 }
    }

    pub fn push(&mut self, samples: &[f32]) -> Vec<f32> {
        self.buf.extend_from_slice(samples);
        let count = ((self.buf.len() as f64 - self.t) / self.ratio).floor().max(0.0) as usize;
        let mut out = Vec::with_capacity(count);
        let mut t = self.t;
        for _ in 0..count {
            let a = t.floor() as usize;
            let b = ((t + self.ratio).floor() as usize).max(a + 1).min(self.buf.len());
            let mut sum = 0.0f64;
            for &s in &self.buf[a..b] {
                sum += f64::from(s);
            }
            out.push((sum / ((b - a).max(1) as f64)) as f32);
            t += self.ratio;
        }
        let keep = (t.floor() as usize).min(self.buf.len());
        self.buf.drain(..keep);
        self.t = t - (keep as f64);
        out
    }
}

pub fn to_pcm16_le(samples: &[f32]) -> Vec<u8> {
    let mut out = Vec::with_capacity(samples.len() * 2);
    for &s in samples {
        let v = (s.clamp(-1.0, 1.0) * 32767.0) as i16;
        out.extend_from_slice(&v.to_le_bytes());
    }
    out
}

pub fn from_pcm16_le(bytes: &[u8]) -> Vec<f32> {
    let mut out = Vec::with_capacity(bytes.len() / 2);
    for chunk in bytes.as_chunks::<2>().0 {
        let s = i16::from_le_bytes([chunk[0], chunk[1]]);
        out.push(f32::from(s) / 32768.0);
    }
    out
}

/// Encodes 16 kHz mono f32 samples into a standard RIFF PCM16 WAV file.
pub fn encode_wav_16k(samples: &[f32]) -> Vec<u8> {
    let data_bytes = (samples.len() * 2) as u32;
    let mut out = Vec::with_capacity(44 + data_bytes as usize);
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&(36 + data_bytes).to_le_bytes());
    out.extend_from_slice(b"WAVE");
    out.extend_from_slice(b"fmt ");
    out.extend_from_slice(&16u32.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes()); // PCM
    out.extend_from_slice(&1u16.to_le_bytes()); // mono
    out.extend_from_slice(&RATE.to_le_bytes());
    out.extend_from_slice(&(RATE * 2).to_le_bytes());
    out.extend_from_slice(&2u16.to_le_bytes());
    out.extend_from_slice(&16u16.to_le_bytes());
    out.extend_from_slice(b"data");
    out.extend_from_slice(&data_bytes.to_le_bytes());
    for &s in samples {
        let v = (s.clamp(-1.0, 1.0) * 32767.0) as i16;
        out.extend_from_slice(&v.to_le_bytes());
    }
    out
}

/// Mean square level mapped to 0..1 for meter bars (-60 dBFS -> 0.0, -10 dBFS -> 1.0).
pub fn level(samples: &[f32]) -> f32 {
    if samples.is_empty() {
        return 0.0;
    }
    (((frame_db(samples) + 60.0) / 50.0) as f32).clamp(0.0, 1.0)
}

/// Frame RMS level in dBFS from samples in -1..1.
pub fn frame_db(samples: &[f32]) -> f64 {
    if samples.is_empty() {
        return -90.3;
    }
    let sum: f64 = samples.iter().map(|&s| f64::from(s) * f64::from(s)).sum();
    let rms = (sum / (samples.len() as f64)).sqrt();
    20.0 * rms.max(1.0 / 32768.0).log10()
}

/// Energy VAD with 100 ms power smoothing and an O(1) 5th-percentile 10s noise floor histogram.
pub struct Vad {
    cfg: VadConfig,
    n: u64,
    powers: [f64; 5],
    power_count: usize,
    power_pos: usize,
    ring: Vec<u16>,
    bins: [u16; HIST_BINS],
    hist_len: usize,
    ring_pos: usize,
}

impl Vad {
    pub fn new(cfg: VadConfig) -> Self {
        let cap = (10_000 / cfg.frame_ms.max(1)).max(1) as usize;
        Self {
            cfg,
            n: 0,
            powers: [0.0; 5],
            power_count: 0,
            power_pos: 0,
            ring: vec![0; cap],
            bins: [0; HIST_BINS],
            hist_len: 0,
            ring_pos: 0,
        }
    }

    pub fn voice(&mut self, frame: &[f32], in_phrase: bool) -> bool {
        self.voice_db(frame_db(frame), in_phrase)
    }

    pub fn voice_db(&mut self, db: f64, in_phrase: bool) -> bool {
        self.n += 1;
        if self.n * u64::from(self.cfg.frame_ms) <= u64::from(self.cfg.warmup_ms) {
            return false;
        }
        let p = 10.0f64.powf(db / 10.0);
        self.powers[self.power_pos] = p;
        self.power_pos = (self.power_pos + 1) % 5;
        if self.power_count < 5 {
            self.power_count += 1;
        }
        let power_sum: f64 = self.powers[..self.power_count].iter().sum();
        let smoothed = 10.0 * (power_sum / (self.power_count as f64)).max(1e-12).log10();

        if db > -85.0 {
            let bin =
                (((smoothed - HIST_MIN_DB) * HIST_SCALE).round() as isize).clamp(0, (HIST_BINS - 1) as isize) as usize;
            let cap = self.ring.len();
            if self.hist_len == cap {
                let old = self.ring[self.ring_pos] as usize;
                self.bins[old] = self.bins[old].saturating_sub(1);
            } else {
                self.hist_len += 1;
            }
            self.ring[self.ring_pos] = bin as u16;
            self.bins[bin] = self.bins[bin].saturating_add(1);
            self.ring_pos = (self.ring_pos + 1) % cap;
        }

        let mut noise = -60.0;
        if self.hist_len >= 10 {
            let target = self.hist_len / 20;
            let mut acc = 0usize;
            for (b, &cnt) in self.bins.iter().enumerate() {
                acc += usize::from(cnt);
                if acc > target {
                    noise = HIST_MIN_DB + (b as f64) / HIST_SCALE;
                    break;
                }
            }
        }
        let margin = self.cfg.margin_db - if in_phrase { self.cfg.hold_db } else { 0.0 };
        smoothed > (noise + margin).max(self.cfg.min_db)
    }
}

#[derive(Debug)]
pub enum PhraseEvent {
    Send { seq: u64, samples: Vec<f32> },
    Cancel { seq: u64 },
}

/// Energy-VAD phrase cutter for fallback POST /api/asr dictation.
pub struct Phrases {
    cfg: VadConfig,
    vad: Vad,
    pre: VecDeque<Vec<f32>>,
    phrase: Option<Vec<Vec<f32>>>,
    voiced: usize,
    quiet: usize,
    onset: usize,
    early: Option<u64>,
    seq: u64,
}

impl Phrases {
    pub fn new(cfg: VadConfig) -> Self {
        Self {
            cfg,
            vad: Vad::new(cfg),
            pre: VecDeque::new(),
            phrase: None,
            voiced: 0,
            quiet: 0,
            onset: 0,
            early: None,
            seq: 0,
        }
    }

    fn frames(&self, ms: u32) -> usize {
        (ms / self.cfg.frame_ms.max(1)) as usize
    }

    fn next_seq(&mut self) -> u64 {
        let seq = self.seq;
        self.seq += 1;
        seq
    }

    pub fn push(&mut self, frame: Vec<f32>, mut can_cancel: impl FnMut(u64) -> bool) -> Vec<PhraseEvent> {
        let mut events = Vec::new();
        let v = self.vad.voice(&frame, self.phrase.is_some());
        if self.phrase.is_none() {
            self.pre.push_back(frame);
            let preroll = self.frames(self.cfg.preroll_ms);
            if self.pre.len() > preroll {
                self.pre.pop_front();
            }
            self.onset = if v { self.onset + 1 } else { 0 };
            if self.onset >= self.frames(self.cfg.onset_ms).max(1) {
                self.phrase = Some(self.pre.drain(..).collect());
                self.voiced = self.onset;
                self.quiet = 0;
            }
            return events;
        }

        let spec_frames = self.frames(self.cfg.spec_ms);
        let silence_frames = self.frames(self.cfg.silence_ms);
        let max_phrase_frames = self.frames(self.cfg.max_phrase_ms);
        let tail_frames = self.frames(200);
        let phr = self.phrase.as_mut().unwrap();
        phr.push(frame);
        if v {
            self.voiced += 1;
            if self.quiet > 0
                && let Some(early_seq) = self.early.take()
            {
                if can_cancel(early_seq) {
                    events.push(PhraseEvent::Cancel { seq: early_seq });
                } else {
                    let keep = (self.quiet + 1).min(phr.len());
                    let start = phr.len() - keep;
                    phr.drain(..start);
                    self.voiced = 1;
                }
            }
            self.quiet = 0;
        } else {
            self.quiet += 1;
        }

        let enough = (self.voiced as u32) * self.cfg.frame_ms >= self.cfg.min_voice_ms;
        let phr_len = self.phrase.as_ref().unwrap().len();
        if self.cfg.spec_ms > 0 && self.quiet == spec_frames && self.early.is_none() && enough {
            let seq = self.next_seq();
            self.early = Some(seq);
            events.push(PhraseEvent::Send { seq, samples: flatten_frames(self.phrase.as_ref().unwrap()) });
        }
        if self.quiet >= silence_frames || phr_len >= max_phrase_frames {
            if self.early.is_none() && enough {
                let trim = self.quiet.saturating_sub(tail_frames);
                let end = phr_len.saturating_sub(trim);
                let seq = self.next_seq();
                events.push(PhraseEvent::Send { seq, samples: flatten_frames(&self.phrase.as_ref().unwrap()[..end]) });
            }
            self.phrase = None;
            self.voiced = 0;
            self.quiet = 0;
            self.onset = 0;
            self.early = None;
        }
        events
    }

    pub fn end(&mut self) -> Option<PhraseEvent> {
        let phr = self.phrase.take()?;
        let enough = (self.voiced as u32) * self.cfg.frame_ms >= self.cfg.min_voice_ms;
        if self.early.is_none() && enough {
            let seq = self.next_seq();
            return Some(PhraseEvent::Send { seq, samples: flatten_frames(&phr) });
        }
        None
    }
}

fn flatten_frames(frames: &[Vec<f32>]) -> Vec<f32> {
    let total: usize = frames.iter().map(Vec::len).sum();
    let mut out = Vec::with_capacity(total);
    for f in frames {
        out.extend_from_slice(f);
    }
    out
}

/// Echo-adaptive local barge-in detector matching web/pcm.js Barge.
pub struct Barge {
    cfg: VadConfig,
    vad: Vad,
    onset: usize,
    quiet: usize,
    fired: bool,
    pub echo: f64,
}

impl Barge {
    pub fn new(cfg: VadConfig) -> Self {
        Self { cfg, vad: Vad::new(cfg), onset: 0, quiet: 0, fired: false, echo: cfg.echo_start }
    }

    pub fn push(&mut self, frame: &[f32], play_db: Option<f64>) -> bool {
        let onset_frames = (self.cfg.onset_ms / self.cfg.frame_ms.max(1)) as usize;
        let db = frame_db(frame);
        let mut v = self.vad.voice_db(db, self.onset >= onset_frames);
        if let Some(pdb) = play_db {
            let over = db - pdb;
            if over <= self.echo + self.cfg.echo_db {
                self.echo = over.max(self.echo - self.cfg.echo_fall_db * f64::from(self.cfg.frame_ms) / 1000.0);
                v = false;
            }
        }
        self.onset = if v { self.onset + 1 } else { 0 };
        self.quiet = if v { 0 } else { self.quiet + 1 };
        if (self.quiet as u32) * self.cfg.frame_ms >= self.cfg.silence_ms {
            self.fired = false;
        }
        if play_db.is_none() || self.fired || (self.onset as u32) * self.cfg.frame_ms < self.cfg.onset_ms {
            return false;
        }
        self.fired = true;
        true
    }

    pub fn talking(&self) -> bool {
        (self.onset as u32) * self.cfg.frame_ms >= self.cfg.onset_ms
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn downsampler_reduces_48k_to_16k_accurately() {
        let mut d = Down::new(48_000);
        let input = vec![0.5f32; 960];
        let out = d.push(&input);
        assert_eq!(out.len(), 320);
        assert!((out[0] - 0.5).abs() < 1e-5);
    }

    #[test]
    fn wav_encoder_emits_valid_riff_header_and_roundtrips_pcm16() {
        let samples = vec![0.0f32, 0.5, -0.5, 1.0];
        let wav = encode_wav_16k(&samples);
        assert_eq!(&wav[0..4], b"RIFF");
        assert_eq!(&wav[8..12], b"WAVE");
        assert_eq!(wav.len(), 44 + 8);
        let decoded = from_pcm16_le(&wav[44..]);
        assert_eq!(decoded.len(), 4);
        assert!((decoded[1] - 0.5).abs() < 0.001);
        assert!((decoded[2] + 0.5).abs() < 0.001);
    }

    #[test]
    fn phrases_cuts_speech_after_silence() {
        let mut p = Phrases::new(CUT_CONFIG);
        let quiet = vec![0.0005f32; FRAME];
        let loud = vec![0.25f32; FRAME];
        let mut sent = 0;
        // 30 frames warmup/noise (600ms)
        for _ in 0..30 {
            p.push(quiet.clone(), |_| true);
        }
        // 25 frames voice (500ms)
        for _ in 0..25 {
            for ev in p.push(loud.clone(), |_| true) {
                if matches!(ev, PhraseEvent::Send { .. }) {
                    sent += 1;
                }
            }
        }
        // 25 frames silence (500ms) -> triggers phrase cut
        for _ in 0..25 {
            for ev in p.push(quiet.clone(), |_| true) {
                if matches!(ev, PhraseEvent::Send { .. }) {
                    sent += 1;
                }
            }
        }
        assert!(sent >= 1);
    }
}
