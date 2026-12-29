pub mod direct;
pub(crate) mod pcm;
pub mod speech;
pub mod vad;
use crate::{dispatcher::Dispatcher, events::EventLog, paths::expand};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    collections::HashSet,
    path::PathBuf,
    sync::Arc,
    sync::atomic::{AtomicUsize, Ordering},
    time::Instant,
};
use tokio::sync::mpsc;
const KEYWORD_MAX: usize = 50;
const KEYWORDS: usize = 200;
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct Config {
    pub on: bool,
    pub audio_speed: f64,
    pub default_language: String,
    pub additional_languages: Vec<String>,
    pub keywords: Vec<String>,
    pub native_audio: bool,
    #[serde(deserialize_with = "de_u32")]
    pub end_native_ms: u32,
    pub google_tts_model: String,
    pub google_tts_voice: String,
    pub google_tts_instructions: String,
    pub google_tts_url: String,
    #[serde(skip)]
    pub google_key_file: Option<PathBuf>,
    #[serde(deserialize_with = "de_u32")]
    pub end_finished_ms: u32,
    #[serde(deserialize_with = "de_u32")]
    pub end_trailing_ms: u32,
    pub near_db: f64,
    pub floor_db: f64,
}
impl Default for Config {
    fn default() -> Self {
        Config {
            on: false,
            audio_speed: 1.0,
            default_language: "en".into(),
            additional_languages: vec![],
            keywords: vec![],
            native_audio: false,
            end_native_ms: 1400,
            google_tts_model: speech::GOOGLE_TTS_MODEL.into(),
            google_tts_voice: speech::GOOGLE_TTS_VOICE.into(),
            google_tts_instructions: String::new(),
            google_tts_url: speech::GOOGLE_TTS_URL.into(),
            google_key_file: None,
            end_finished_ms: 1200,
            end_trailing_ms: 2500,
            near_db: 15.0,
            floor_db: -60.0,
        }
    }
}
fn de_u32<'de, D: serde::Deserializer<'de>>(d: D) -> Result<u32, D::Error> {
    Ok(i64::deserialize(d)?.clamp(0, i64::from(u32::MAX)) as u32)
}
fn legacy<'a>(t: &'a toml::Value, path: &[&str]) -> Option<&'a str> {
    path.iter().try_fold(t, |v, k| v.get(*k)).and_then(|v| v.as_str())
}
impl Config {
    pub fn from_toml(t: Option<&toml::Value>) -> Config {
        let mut c: Config = t.cloned().and_then(|v| v.try_into().ok()).unwrap_or_default();
        if let Some(t) = t {
            let pick = |paths: &[&[&str]], dst: &mut String| {
                if let Some(v) = paths.iter().find_map(|p| legacy(t, p)) {
                    *dst = v.into();
                }
            };
            pick(&[&["tts", "google", "model"], &["tts", "google_model"]], &mut c.google_tts_model);
            pick(&[&["tts", "google", "voice"], &["tts", "google_voice"]], &mut c.google_tts_voice);
            pick(
                &[&["tts", "google", "instructions"], &["tts", "google_instructions"]],
                &mut c.google_tts_instructions,
            );
            pick(&[&["tts", "google", "url"], &["tts", "google_url"]], &mut c.google_tts_url);
            let key = legacy(t, &["tts", "google", "key_file"])
                .or_else(|| legacy(t, &["tts", "google_key_file"]))
                .or_else(|| legacy(t, &["google_key_file"]));
            if let Some(k) = key {
                c.google_key_file = (!k.trim().is_empty()).then(|| expand(k).into());
            }
        }
        c.audio_speed = c.audio_speed.clamp(0.5, 1.5);
        c.end_native_ms = c.end_native_ms.clamp(300, 10_000);
        c.end_finished_ms = c.end_finished_ms.clamp(300, 10_000);
        c.end_trailing_ms = c.end_trailing_ms.clamp(300, 10_000);
        c.near_db = c.near_db.clamp(3.0, 40.0);
        c.floor_db = c.floor_db.clamp(-90.0, -10.0);
        c.google_tts_url = c.google_tts_url.trim_end_matches('/').to_string();
        c
    }
}
pub enum Up {
    Audio(Vec<u8>),
    Barge,
    Speed(f64),
    Mute(bool),
    End,
}
#[derive(Debug)]
pub enum Down {
    Audio(Vec<u8>),
    Json(Value),
}
pub(crate) struct AsrSources {
    pub chat: Vec<Arc<Value>>,
    pub board: String,
    pub workers: String,
    pub sessions: String,
}
pub type Reader = Box<dyn Fn(&str, &Value) -> Value + Send + Sync>;
#[derive(Default)]
pub struct Line {
    calls: AtomicUsize,
}
impl Line {
    pub fn on(&self) -> bool {
        self.calls.load(Ordering::Relaxed) > 0
    }
    pub(crate) fn open(&self) {
        self.calls.fetch_add(1, Ordering::Relaxed);
    }
    pub(crate) fn close(&self) {
        self.calls.fetch_sub(1, Ordering::Relaxed);
    }
}
pub(crate) fn ev_str<'a>(ev: &'a Value, key: &str) -> &'a str {
    ev[key].as_str().unwrap_or("").trim()
}
pub(crate) fn is_chat_lane(ev: &Value) -> bool {
    ev["lane"].as_str().unwrap_or("c") == "c"
}
pub(crate) struct CallSession {
    pub(crate) v: Arc<Voice>,
    down: mpsc::Sender<Down>,
    pub(crate) live: mpsc::Receiver<crate::events::Event>,
    pub(crate) said_state: &'static str,
    pub(crate) speed: f64,
    pub(crate) muted: bool,
    pub(crate) lines: Vec<String>,
    started: Instant,
    line_open: bool,
}
impl CallSession {
    pub(crate) fn new(v: Arc<Voice>, down: mpsc::Sender<Down>, speed: Option<f64>) -> Self {
        let live = v.events.subscribe();
        let speed = speed.filter(|s| s.is_finite()).unwrap_or(v.cfg.audio_speed).clamp(0.5, 1.5);
        CallSession {
            v,
            down,
            live,
            said_state: "",
            speed,
            muted: false,
            lines: vec![],
            started: Instant::now(),
            line_open: false,
        }
    }
    pub(crate) fn open_line(&mut self) {
        if !self.line_open {
            self.v.line.open();
            self.line_open = true;
        }
    }
    pub(crate) fn say(&self, msg: Value) {
        let _ = self.down.try_send(Down::Json(msg));
    }
    pub(crate) fn audio(&self, pcm: Vec<u8>) {
        let _ = self.down.try_send(Down::Audio(pcm));
    }
    pub(crate) fn state(&mut self, s: &'static str) {
        if self.said_state != s {
            self.said_state = s;
            self.say(json!({"type": "state", "state": s}));
        }
    }
    pub(crate) fn said(&self, who: &str, text: &str) {
        self.say(json!({"type": "said", "who": who, "text": text}));
    }
    pub(crate) fn error(&self, text: &str) {
        self.say(json!({"type": "error", "text": text}));
    }
    pub(crate) fn set_speed(&mut self, s: f64) {
        if s.is_finite() {
            self.speed = s.clamp(0.5, 1.5);
        }
    }
    pub(crate) fn barge(&self, speaking: bool, who: &str) -> bool {
        let tail = if speaking { String::new() } else { format!(", {who} was quiet") };
        eprintln!("seimei: voice: barge{tail}");
        speaking
    }
    pub(crate) fn set_muted(&mut self, on: bool, by: &str, notify: bool) {
        self.muted = on;
        eprintln!("seimei: voice: {by} {} the call", if on { "muted" } else { "unmuted" });
        if notify {
            self.say(json!({"type": "mute", "muted": on}));
        }
    }
}
impl Drop for CallSession {
    fn drop(&mut self) {
        if self.line_open {
            self.v.line.close();
        }
        self.state("ended");
        self.v.ended(&self.lines, self.started.elapsed().as_secs());
    }
}
pub struct Voice {
    pub cfg: Config,
    pub line: Arc<Line>,
    events: Arc<EventLog>,
    dispatcher: Arc<Dispatcher>,
    read: Reader,
    pub asr: Option<Arc<crate::asr::Asr>>,
    tts: Option<speech::Tts>,
}
fn tool_text(v: &Value) -> String {
    v["content"][0]["text"].as_str().unwrap_or("").to_string()
}
impl Voice {
    pub fn new(
        cfg: Config,
        events: Arc<EventLog>,
        dispatcher: Arc<Dispatcher>,
        read: Reader,
        asr: Option<Arc<crate::asr::Asr>>,
        line: Arc<Line>,
    ) -> Arc<Voice> {
        let google =
            cfg.google_key_file.clone().or_else(|| asr.as_ref().and_then(|a| a.cfg.google_key_file.clone())).map(
                |key_file| {
                    let pick = |v: &str, d: &str| if v.is_empty() { d.to_string() } else { v.to_string() };
                    speech::GoogleTts {
                        model: pick(&cfg.google_tts_model, speech::GOOGLE_TTS_MODEL),
                        voice: pick(&cfg.google_tts_voice, speech::GOOGLE_TTS_VOICE),
                        instructions: cfg.google_tts_instructions.clone(),
                        url: cfg.google_tts_url.clone(),
                        key_file,
                    }
                },
            );
        Arc::new(Voice { cfg, line, events, dispatcher, read, asr, tts: Some(speech::Tts::new(google)) })
    }
    pub fn tts(&self) -> &speech::Tts {
        self.tts.as_ref().expect("tts configured")
    }
    pub fn has_tts(&self) -> bool {
        self.tts.as_ref().is_some_and(speech::Tts::ready)
    }
    pub fn ended(&self, lines: &[String], secs: u64) {
        if lines.is_empty() {
            return;
        }
        if let Err(e) = self.events.add(json!({"type": "voice_end", "secs": secs})) {
            eprintln!("seimei: events: {e}");
        }
    }
    pub(crate) fn sources(&self) -> AsrSources {
        AsrSources {
            chat: self.events.before(None, 400),
            board: tool_text(&(self.read)("board", &json!({"query": ""}))),
            workers: tool_text(&(self.read)("shikigami", &json!({"name": ""}))),
            sessions: tool_text(&(self.read)("sessions", &json!({"name": ""}))),
        }
    }
    pub(crate) fn keywords(&self, src: &AsrSources) -> Vec<String> {
        let mut out: Vec<String> = vec!["seimei".into(), "shikigami".into()];
        out.extend(self.cfg.keywords.iter().cloned());
        let named = |name: &str, out: &mut Vec<String>| {
            if name.len() >= 3 && name.chars().all(|c| c.is_alphanumeric() || c == '-' || c == '_') {
                out.push(name.into());
                out.extend(name.split('-').filter(|p| p.len() >= 3).map(String::from));
            }
        };
        for line in src.workers.lines().chain(src.sessions.lines()) {
            named(line.split([' ', '(', '[']).next().unwrap_or("").trim(), &mut out);
        }
        let lines: Vec<&str> = src.board.lines().collect();
        for (i, line) in lines.iter().enumerate() {
            if !line.starts_with(' ') && lines.get(i + 1).is_some_and(|n| n.starts_with(' ')) {
                named(line.split([' ', '(', '[']).next().unwrap_or("").trim(), &mut out);
            }
        }
        let mut seen = HashSet::new();
        out.retain(|k| k.chars().count() <= KEYWORD_MAX && seen.insert(k.to_lowercase()));
        out.truncate(KEYWORDS);
        out
    }
    pub async fn call(self: Arc<Self>, up: mpsc::Receiver<Up>, down: mpsc::Sender<Down>, speed: Option<f64>) {
        let session = CallSession::new(self, down, speed);
        direct::call(session, up).await;
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    fn tone(ms: u32, amp: f64) -> Vec<i16> {
        (0..(ms * 16) as usize).map(|i| (amp * 32767.0 * (i as f64 * 0.12).sin()) as i16).collect()
    }
    fn marks(c: &mut vad::Cutter, parts: &[(u32, f64)]) -> Vec<String> {
        let name = |c: vad::Cut| format!("{c:?}").split(['(', ' ']).next().unwrap().to_string();
        parts.iter().flat_map(|(m, a)| c.push(&tone(*m, *a))).map(name).collect()
    }
    #[test]
    fn audio_and_speech() {
        let samples = [0i16, 1000, -1000, 32767];
        let bytes = pcm::i16_to_pcm(&samples);
        let w = pcm::wav(&samples);
        let parsed = pcm::parse_wav(&w).unwrap();
        assert_eq!(pcm::pcm_to_i16(&bytes), samples);
        assert_eq!((parsed.sample_rate, parsed.channels, parsed.pcm), (speech::RATE, 1, bytes.as_slice()));
        assert_eq!(pcm::decode_audio(&w, 8000).unwrap(), bytes);
        let mono = pcm::pcm_to_i16(&pcm::to_16k_mono(&pcm::i16_to_pcm(&[100, 300, -100, 100]), speech::RATE, 2));
        assert_eq!(mono, vec![200, 0]);
        assert!(pcm::parse_wav(b"short").is_err() && pcm::decode_audio(&[], speech::RATE).is_err());
        assert_eq!(speech::resample(&vec![1000i16; 44100], 44100, 16000).len(), 16000);
        let split = |text: &str| {
            let mut s = speech::Splitter::new();
            let mut got = s.push(text);
            got.extend(s.end());
            got
        };
        assert_eq!(split("One two three four five, six."), ["One two three four five,", "six."]);
        assert_eq!(split("**Done.** See [doc](x) now.\n"), ["Done.", "See doc now."]);
        let loud = speech::normalize_pcm(&pcm::i16_to_pcm(&vec![2800i16; 8000]));
        assert!(pcm::pcm_to_i16(&loud).len() == 8000 && pcm::pcm_to_i16(&loud)[0] > 5000);
        let pcm = pcm::i16_to_pcm(&vec![1000i16; 16_000]);
        assert_eq!(speech::stretch(&pcm, 1.0), pcm);
        let secs = speech::stretch(&pcm, 1.25).len() as f64 / 32_000.0;
        assert!((0.78..0.84).contains(&secs), "{secs} s");
    }
    #[test]
    fn cutter_turns() {
        let mut c = vad::Cutter::default();
        let got = marks(&mut c, &[(1000, 0.002), (800, 0.3), (260, 0.002), (600, 0.3), (2600, 0.002)]);
        assert_eq!(got.iter().filter(|s| *s == "Start").count(), 1, "{got:?}");
        assert_eq!(got.iter().filter(|s| *s == "Clause").count(), 2, "{got:?}");
        assert_eq!((got.last().map(String::as_str), c.in_turn()), (Some("End"), false));
        let mut c = vad::Cutter::default();
        let got = marks(&mut c, &[(1000, 0.002), (800, 0.3), (1500, 0.002), (600, 0.3), (1500, 0.002)]);
        assert!(got.iter().filter(|s| *s != "Clause").map(String::as_str).eq(["Start", "Pause", "Resume", "Pause"]));
        c.set_end(400);
        assert_eq!(marks(&mut c, &[(20, 0.002)]), ["End"]);
        let mut c = vad::Cutter::default();
        c.set_gate(Some(-30.0));
        assert!(marks(&mut c, &[(1000, 0.002), (800, 0.022), (600, 0.002)]).is_empty());
    }
    #[test]
    fn finished_fillers_and_language() {
        let done = ["Is the build done?", "Okay, thanks.", "Да, давай.", "Check the board!"];
        let open = ["how do you handle stuff like pauses,", "so the build is, um.", "and then...", "ну типа"];
        assert!(done.iter().all(|w| direct::finished(w)));
        assert!(open.iter().all(|w| !direct::finished(w)));
        assert!(direct::fillers_only("Mm. Mm.") && direct::fillers_only("Um, uh.") && direct::fillers_only("Эм."));
        assert!(!direct::fillers_only("Mm. Mm. Yeah.") && !direct::fillers_only("In the") && !direct::fillers_only(""));
        let ru = vec!["ru".to_string()];
        assert_eq!(direct::language_of("Что там с билдом?", &ru), Some("ru"));
        assert_eq!(direct::language_of("Okay, сделай это.", &ru), Some("ru"));
        assert_eq!(direct::language_of("Is the yah run done?", &ru), Some("en"));
        assert_eq!(direct::language_of("Да", &[]), Some("ru"));
        assert_eq!(direct::language_of("3.5", &ru), None);
    }
}
