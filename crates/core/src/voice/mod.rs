//! Direct voice mode (docs/voice-direct.md): the user talks with the dispatcher itself over /api/voice/ws.

pub mod direct;
pub mod speech;
pub mod vad;

use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Instant;

use serde_json::{Value, json};
use tokio::sync::mpsc;

use crate::dispatcher::Dispatcher;
use crate::events::EventLog;
use crate::paths::expand;

/// Maximum boosted keywords collected from live state for speech recognition.
const KEYWORD_MAX: usize = 50;
const KEYWORDS: usize = 200;

/// [voice] in config.toml (docs/config.md).
#[derive(Clone, Debug)]
pub struct Config {
    pub on: bool,
    /// How fast the voice talks: 0.5 to 1.5, 1 is normal.
    pub audio_speed: f64,
    pub default_language: String,
    pub additional_languages: Vec<String>,
    /// Words speech recognition should favor, besides the names seimei knows.
    pub keywords: Vec<String>,
    /// Send recorded turn audio straight to the dispatcher (zero ASR).
    pub native_audio: bool,
    /// Silence in ms that ends a turn in native-audio mode.
    pub end_native_ms: u32,
    pub tts_model: String,
    pub tts_voice: String,
    /// Optional style instructions for OpenRouter TTS models that support them.
    pub tts_instructions: String,
    /// Direct Google Gemini TTS model, voice, optional style instructions and API base.
    pub google_tts_model: String,
    pub google_tts_voice: String,
    pub google_tts_instructions: String,
    pub google_tts_url: String,
    /// Optional Google API key override for TTS; defaults to `[asr] google_key_file`.
    pub google_key_file: Option<PathBuf>,
    /// A voice in the user's HeyGen account, spoken on HeyGen's own API; empty leaves speech to Google or OpenRouter.
    pub heygen_voice: String,
    pub heygen_model: String,
    pub heygen_key_file: PathBuf,
    pub heygen_url: String,
    /// HeyGen / OpenRouter speaks when the primary TTS fails.
    pub tts_fallback: bool,
    /// The silence that ends a direct call's turn, in ms: after words that sound finished, and after words that trail off.
    pub end_finished_ms: u32,
    pub end_trailing_ms: u32,
    /// Speech this many dB under the user's own level, the quietest of their last turns in the call, is someone else's; none below floor_db (dBFS) counts.
    pub near_db: f64,
    pub floor_db: f64,
}

impl Config {
    pub fn from_toml(t: Option<&toml::Value>) -> Config {
        let get = |k: &str| t.and_then(|t| t.get(k));
        let tts = get("tts");
        let tts_sub = |sub: &str, k: &str| tts.and_then(|v| v.get(sub)).and_then(|v| v.get(k));
        let s = |k: &str, d: &str| get(k).and_then(|v| v.as_str()).unwrap_or(d).to_string();
        let ts = |k: &str, sub: Option<(&str, &str)>, flat: &str, d: &str| -> String {
            sub.and_then(|(p, pk)| tts_sub(p, pk))
                .or_else(|| tts.and_then(|v| v.get(k)))
                .or_else(|| get(flat))
                .and_then(|v| v.as_str())
                .unwrap_or(d)
                .to_string()
        };
        let flag = |k: &str, d: bool| get(k).and_then(|v| v.as_bool()).unwrap_or(d);
        let int = |k: &str, d: i64| get(k).and_then(|v| v.as_integer()).unwrap_or(d);
        let num = |k: &str, d: f64| {
            get(k).and_then(|v| v.as_float().or_else(|| v.as_integer().map(|i| i as f64))).unwrap_or(d)
        };
        let list = |k: &str| -> Vec<String> {
            get(k)
                .and_then(|v| v.as_array())
                .into_iter()
                .flatten()
                .filter_map(|x| x.as_str().map(String::from))
                .collect()
        };
        let google_key = ts("google_key_file", Some(("google", "key_file")), "google_key_file", "");
        let tts_fallback = tts
            .and_then(|v| v.get("fallback"))
            .or_else(|| get("tts_fallback"))
            .and_then(|v| v.as_bool())
            .unwrap_or(true);
        Config {
            on: flag("on", false),
            audio_speed: num("audio_speed", 1.0).clamp(0.5, 1.5),
            default_language: s("default_language", "en"),
            additional_languages: list("additional_languages"),
            keywords: list("keywords"),
            native_audio: flag("native_audio", false),
            end_native_ms: int("end_native_ms", 1400).clamp(300, 10_000) as u32,
            tts_model: ts("model", Some(("openrouter", "model")), "tts_model", "heygen/heygen-voice-1-turbo"),
            tts_voice: ts("voice", Some(("openrouter", "voice")), "tts_voice", "bram"),
            tts_instructions: ts("instructions", Some(("openrouter", "instructions")), "tts_instructions", ""),
            google_tts_model: ts("google_model", Some(("google", "model")), "google_tts_model", speech::GOOGLE_TTS_MODEL),
            google_tts_voice: ts("google_voice", Some(("google", "voice")), "google_tts_voice", speech::GOOGLE_TTS_VOICE),
            google_tts_instructions: ts("google_instructions", Some(("google", "instructions")), "google_tts_instructions", ""),
            google_tts_url: ts("google_url", Some(("google", "url")), "google_tts_url", speech::GOOGLE_TTS_URL)
                .trim_end_matches('/')
                .to_string(),
            google_key_file: (!google_key.trim().is_empty()).then(|| expand(&google_key).into()),
            heygen_voice: ts("heygen_voice", Some(("heygen", "voice")), "heygen_voice", ""),
            heygen_model: ts("heygen_model", Some(("heygen", "model")), "heygen_model", "heygen-voice-1-turbo"),
            heygen_key_file: expand(&ts("heygen_key_file", Some(("heygen", "key_file")), "heygen_key_file", "~/.config/heygen/api_key")).into(),
            heygen_url: ts("heygen_url", Some(("heygen", "url")), "heygen_url", "https://api.heygen.com")
                .trim_end_matches('/')
                .to_string(),
            tts_fallback,
            end_finished_ms: int("end_finished_ms", 1200).clamp(300, 10_000) as u32,
            end_trailing_ms: int("end_trailing_ms", 2500).clamp(300, 10_000) as u32,
            near_db: num("near_db", 15.0).clamp(3.0, 40.0),
            floor_db: num("floor_db", -60.0).clamp(-90.0, -10.0),
        }
    }
}

/// What the client sends: its microphone as PCM16 mono at 16 kHz, a barge when its own voice detection hears the user, and the end of the call.
pub enum Up {
    Audio(Vec<u8>),
    Barge,
    /// The client's speed changed during the call: a direct call speaks its next words at it.
    Speed(f64),
    /// The user pressed their mute button: whether the mic is muted now.
    Mute(bool),
    End,
}

/// What the client gets: audio as PCM16 mono at 16 kHz, and JSON messages.
#[derive(Debug)]
pub enum Down {
    Audio(Vec<u8>),
    Json(Value),
}

/// Live state snapshot passed to direct voice ASR context building.
pub(crate) struct AsrSources {
    pub chat: Vec<Arc<Value>>,
    pub board: String,
    pub workers: String,
    pub sessions: String,
}

/// The board, the shikigami and the sessions, read through `Tools::lookup`, which runs only its read-only actions.
pub type Reader = Box<dyn Fn(&str, &Value) -> Value + Send + Sync>;

/// Whether a direct call is on, for the dispatcher's call tools: end_call, mute_call and unmute_call.
/// The tools themselves reach the call as a flashed `call` event, in order with the reply text before them.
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

/// Client-facing lifecycle for a direct voice call.
/// Manages client framing, state transitions, speed and mute state, event subscription, transcript lines and end cleanup.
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
        CallSession { v, down, live, said_state: "", speed, muted: false, lines: vec![], started: Instant::now(), line_open: false }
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
    /// Dictation, which a direct call's speech recognition and API keys come from.
    pub asr: Option<Arc<crate::asr::Asr>>,
    tts: Option<speech::Tts>,
}

/// The text of a tool result as `tools::text` builds it.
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
        let tts = {
            let (key, zdr, api) = match asr.as_ref() {
                Some(a) => (a.cfg.key_file.clone(), a.cfg.zdr, a.cfg.url.as_str()),
                None => (expand("~/.config/seimei/openrouter-key").into(), false, "https://openrouter.ai/api/v1"),
            };
            let or_instructions = if cfg.tts_instructions.is_empty() {
                cfg.google_tts_instructions.as_str()
            } else {
                cfg.tts_instructions.as_str()
            };
            let mut tts = speech::Tts::new(&cfg.tts_model, &cfg.tts_voice, api, key, zdr)
                .with_instructions(or_instructions);
            if let Some(google_key) =
                cfg.google_key_file.clone().or_else(|| asr.as_ref().and_then(|a| a.cfg.google_key_file.clone()))
            {
                let g_instructions = if cfg.google_tts_instructions.is_empty() {
                    cfg.tts_instructions.clone()
                } else {
                    cfg.google_tts_instructions.clone()
                };
                let google = speech::GoogleTts {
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
                    instructions: g_instructions,
                    url: cfg.google_tts_url.clone(),
                    key_file: google_key,
                };
                tts = tts.with_google(google, cfg.tts_fallback);
            }
            if !cfg.heygen_voice.is_empty() {
                let heygen = speech::HeyGen {
                    voice: cfg.heygen_voice.clone(),
                    model: cfg.heygen_model.clone(),
                    url: cfg.heygen_url.clone(),
                    key_file: cfg.heygen_key_file.clone(),
                };
                tts = tts.with_heygen(heygen, cfg.tts_fallback);
            }
            Some(tts)
        };
        Arc::new(Voice { cfg, line, events, dispatcher, read, asr, tts })
    }

    /// A direct call's voice.
    pub fn tts(&self) -> &speech::Tts {
        self.tts.as_ref().expect("tts configured")
    }

    /// Whether a direct call has at least one configured TTS provider key.
    pub fn has_tts(&self) -> bool {
        self.tts.as_ref().is_some_and(speech::Tts::ready)
    }

    /// The call is over: voice_end logs its length. A call where nobody said a word logs nothing.
    pub fn ended(&self, lines: &[String], secs: u64) {
        if lines.is_empty() {
            return;
        }
        if let Err(e) = self.events.add(json!({"type": "voice_end", "secs": secs})) {
            eprintln!("seimei: events: {e}");
        }
    }

    /// Live state sources for ASR context building. Blocking: reads the board and worker state.
    pub(crate) fn sources(&self) -> AsrSources {
        AsrSources {
            chat: self.events.before(None, 400),
            board: tool_text(&(self.read)("board", &json!({"query": ""}))),
            workers: tool_text(&(self.read)("shikigami", &json!({"name": ""}))),
            sessions: tool_text(&(self.read)("sessions", &json!({"name": ""}))),
        }
    }

    /// Words for speech recognition: seimei's own, config's, active shikigami/sessions names and board projects.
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

    /// A direct voice call, until the client hangs up or the dispatcher ends it.
    pub async fn call(self: Arc<Self>, up: mpsc::Receiver<Up>, down: mpsc::Sender<Down>, speed: Option<f64>) {
        let session = CallSession::new(self, down, speed);
        direct::call(session, up).await;
    }
}
