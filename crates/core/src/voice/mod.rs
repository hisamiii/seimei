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
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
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
#[derive(serde::Deserialize, Default)]
struct Legacy {
    google_key_file: Option<String>,
    tts: Option<LegacyTts>,
}
#[derive(serde::Deserialize, Default)]
struct LegacyTts {
    google_key_file: Option<String>,
    google_model: Option<String>,
    google_voice: Option<String>,
    google_instructions: Option<String>,
    google_url: Option<String>,
    google: Option<LegacyGoogle>,
}
#[derive(serde::Deserialize, Default)]
struct LegacyGoogle {
    key_file: Option<String>,
    model: Option<String>,
    voice: Option<String>,
    instructions: Option<String>,
    url: Option<String>,
}
fn de_u32<'de, D: serde::Deserializer<'de>>(d: D) -> Result<u32, D::Error> {
    Ok(i64::deserialize(d)?.clamp(0, i64::from(u32::MAX)) as u32)
}
impl Config {
    pub fn from_toml(t: Option<&toml::Value>) -> Config {
        let mut c: Config = t.cloned().and_then(|v| v.try_into().ok()).unwrap_or_default();
        if let Some(t) = t {
            let l: Legacy = t.clone().try_into().unwrap_or_default();
            let tts = l.tts.unwrap_or_default();
            let g = tts.google.unwrap_or_default();
            let pick = |nested: Option<String>, mid: Option<String>, dst: &mut String| {
                if let Some(v) = nested.or(mid) {
                    *dst = v;
                }
            };
            pick(g.model, tts.google_model, &mut c.google_tts_model);
            pick(g.voice, tts.google_voice, &mut c.google_tts_voice);
            pick(g.instructions, tts.google_instructions, &mut c.google_tts_instructions);
            pick(g.url, tts.google_url, &mut c.google_tts_url);
            if let Some(k) = g.key_file.or(tts.google_key_file).or(l.google_key_file) {
                c.google_key_file = (!k.trim().is_empty()).then(|| expand(&k).into());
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
                |key_file| speech::GoogleTts {
                    model: if cfg.google_tts_model.is_empty() {
                        speech::GOOGLE_TTS_MODEL.into()
                    } else {
                        cfg.google_tts_model.clone()
                    },
                    voice: if cfg.google_tts_voice.is_empty() {
                        speech::GOOGLE_TTS_VOICE.into()
                    } else {
                        cfg.google_tts_voice.clone()
                    },
                    instructions: cfg.google_tts_instructions.clone(),
                    url: cfg.google_tts_url.clone(),
                    key_file,
                },
            );
        let tts = Some(speech::Tts::new(google));
        Arc::new(Voice { cfg, line, events, dispatcher, read, asr, tts })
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
