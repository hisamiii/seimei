//! Voice mode (docs/voice.md): a speech-to-speech partner talks with the user and the dispatcher acts.
//! The bridge holds both sockets: the client's audio on one side, Phonic's conversation socket on the other.
//! The partner answers from the context pack and read-only lookups; ask_seimei is its only way to the dispatcher, as a [voice] message in the real thread.

pub mod direct;
pub mod lookups;
pub mod pack;
pub mod speech;
pub mod vad;
pub mod web;

use std::collections::{HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use base64::Engine;
use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use tokio::sync::mpsc;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;

use crate::audit::{Audit, Call as AuditCall};
use crate::dispatcher::Dispatcher;
use crate::events::EventLog;
use crate::paths::expand;
use crate::util::{chars, local_time, now};

use lookups::Reach;

/// Phonic's limit for one conversation; a call that reaches it goes on in a new one.
const MAX_CONVERSATION: u64 = 7200;
/// A barge the partner's own detection does not confirm by then was a false alarm: its audio flows again.
const BARGE_HOLD: Duration = Duration::from_millis(1500);
/// ask_seimei waits this long for the dispatcher before the partner hears "still working"; Phonic's limit is 180 s.
const ASK_WAIT: Duration = Duration::from_secs(150);
/// The call's transcript in the dispatcher's note, at most.
const NOTE_MAX: usize = 4000;
/// Phonic's limit on one boosted keyword, and how many the call sends at most.
const KEYWORD_MAX: usize = 50;
const KEYWORDS: usize = 200;
/// A chat line passed to the partner during the call, at most.
const DELTA_MAX: usize = 600;
/// The most of a call's transcript the dispatcher reads for the summary: it stays in its context.
const SUMMARY_IN: usize = 12_000;
/// A sample above this is sound: Phonic streams silent chunks between its turns.
const AUDIBLE: i16 = 200;
/// Fresh conversations after a dropped socket, in a row, before the call ends.
const RETRIES: u32 = 3;
/// A microphone frame with a mean square above this (an RMS of about -36 dBFS) holds speech, for the turn timings.
const SPEECH: f64 = 500.0 * 500.0;

/// [voice] in config.toml (docs/config.md).
#[derive(Clone, Debug)]
pub struct Config {
    pub on: bool,
    pub url: String,
    pub key_file: PathBuf,
    pub model: String,
    /// Empty leaves Phonic's default voice.
    pub voice: String,
    pub turn_taking: String,
    /// standard or high: Phonic's faster model or its more capable one.
    pub intelligence_level: String,
    /// How fast the partner talks: 0.5 to 1.5, 1 is normal.
    pub audio_speed: f64,
    pub default_language: String,
    pub additional_languages: Vec<String>,
    /// How the partner switches language: request, auto or initial.
    pub multilingual_mode: String,
    /// Seconds of silence before Phonic ends the call.
    pub idle: u64,
    pub sections: Vec<String>,
    /// A folder with MEMORY.md and one .md file per memory; None leaves memory out.
    pub memory: Option<PathBuf>,
    /// Folders read_file and search_files may read, besides the memory folder and seimei's notes.
    pub roots: Vec<PathBuf>,
    /// Words speech recognition should favor, besides the names seimei knows.
    pub keywords: Vec<String>,
    pub pronounce: Vec<(String, String)>,
    pub search_url: String,
    pub search_key_file: PathBuf,
    pub search_model: String,
    /// phonic: the Phonic partner; direct: the dispatcher itself answers (docs/voice-direct.md).
    pub engine: String,
    /// Send recorded turn audio straight to the dispatcher (zero ASR).
    pub native_audio: bool,
    /// Silence in ms that ends a turn in native-audio mode.
    pub end_native_ms: u32,
    pub tts_model: String,
    pub tts_voice: String,
    /// Optional style instructions for OpenRouter TTS models that support them (e.g. google/gemini-3.8-flash-lite-tts).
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
        let s = |k: &str, d: &str| get(k).and_then(|v| v.as_str()).unwrap_or(d).to_string();
        let flag = |k: &str, d: bool| get(k).and_then(|v| v.as_bool()).unwrap_or(d);
        let int = |k: &str, d: i64| get(k).and_then(|v| v.as_integer()).unwrap_or(d);
        let num = |k: &str, d: f64| {
            get(k).and_then(|v| v.as_float().or_else(|| v.as_integer().map(|i| i as f64))).unwrap_or(d)
        };
        let list = |k: &str| -> Option<Vec<String>> {
            Some(get(k)?.as_array().into_iter().flatten().filter_map(|x| x.as_str().map(String::from)).collect())
        };
        let mut sections = list("sections").unwrap_or_else(|| pack::SECTIONS.map(String::from).to_vec());
        sections.retain(|x| {
            let known = pack::SECTIONS.contains(&x.as_str());
            if !known {
                eprintln!("seimei: [voice] sections: {x:?} is not one of {}", pack::SECTIONS.join(", "));
            }
            known
        });
        // Phonic's auto mode takes at most two additional languages and refuses the call past that.
        let additional_languages = list("additional_languages").unwrap_or_default();
        let mut multilingual_mode = s("multilingual_mode", "auto");
        if multilingual_mode == "auto" && additional_languages.len() > 2 {
            eprintln!(
                "seimei: [voice] multilingual_mode \"auto\" takes at most 2 additional_languages, not {}: calls use \"request\"",
                additional_languages.len()
            );
            multilingual_mode = "request".into();
        }
        let pronounce = (get("pronounce").and_then(|p| p.as_table()).into_iter().flatten())
            .filter_map(|(k, v)| Some((k.clone(), v.as_str()?.to_string())))
            .collect();
        Config {
            on: flag("on", false),
            url: s("url", "wss://api.phonic.ai/v1/sts/ws"),
            key_file: expand(&s("key_file", "~/.config/phonic/api_key")).into(),
            model: s("model", "phonic-1"),
            voice: s("voice", ""),
            turn_taking: s("turn_taking", "eager"),
            intelligence_level: s("intelligence_level", "standard"),
            audio_speed: num("audio_speed", 1.0).clamp(0.5, 1.5),
            default_language: s("default_language", "en"),
            additional_languages,
            multilingual_mode,
            idle: int("idle", 300).clamp(10, 3600) as u64,
            sections,
            memory: Some(s("memory", "")).filter(|m| !m.is_empty()).map(|m| expand(&m).into()),
            roots: list("roots").unwrap_or_default().iter().map(|r| expand(r).into()).collect(),
            keywords: list("keywords").unwrap_or_default(),
            pronounce,
            search_url: s("search_url", "https://openrouter.ai/api/v1/chat/completions"),
            search_key_file: expand(&s("search_key_file", "~/.config/seimei/openrouter-key")).into(),
            search_model: s("search_model", "openai/gpt-4.1-mini"),
            engine: s("engine", "phonic"),
            native_audio: flag("native_audio", false),
            end_native_ms: int("end_native_ms", 1400).clamp(300, 10_000) as u32,
            tts_model: s("tts_model", "heygen/heygen-voice-1-turbo"),
            tts_voice: s("tts_voice", "bram"),
            tts_instructions: s("tts_instructions", ""),
            google_tts_model: s("google_tts_model", speech::GOOGLE_TTS_MODEL),
            google_tts_voice: s("google_tts_voice", speech::GOOGLE_TTS_VOICE),
            google_tts_instructions: s("google_tts_instructions", ""),
            google_tts_url: s("google_tts_url", speech::GOOGLE_TTS_URL).trim_end_matches('/').to_string(),
            google_key_file: {
                let k = s("google_key_file", "");
                (!k.trim().is_empty()).then(|| expand(&k).into())
            },
            heygen_voice: s("heygen_voice", ""),
            heygen_model: s("heygen_model", "heygen-voice-1-turbo"),
            heygen_key_file: expand(&s("heygen_key_file", "~/.config/heygen/api_key")).into(),
            heygen_url: s("heygen_url", "https://api.heygen.com").trim_end_matches('/').to_string(),
            tts_fallback: flag("tts_fallback", true),
            end_finished_ms: int("end_finished_ms", 1200).clamp(300, 10_000) as u32,
            end_trailing_ms: int("end_trailing_ms", 2500).clamp(300, 10_000) as u32,
            near_db: num("near_db", 15.0).clamp(3.0, 40.0),
            floor_db: num("floor_db", -60.0).clamp(-90.0, -10.0),
        }
    }
}

/// What the client sends: its microphone as PCM16 mono at 16 kHz, a barge when its own voice detection hears the user over the partner, and the end of the call.
pub enum Up {
    Audio(Vec<u8>),
    Barge,
    /// The client's speed changed during the call: a direct call speaks its next words at it; Phonic keeps the one it started with.
    Speed(f64),
    /// The user pressed their mute button: whether the mic is muted now.
    Mute(bool),
    End,
}

/// What the client gets: the partner's audio as PCM16 mono at 16 kHz, and JSON messages (docs/voice.md).
#[derive(Debug)]
pub enum Down {
    Audio(Vec<u8>),
    Json(Value),
}

/// The board, the shikigami and the sessions, read through `Tools::lookup`, which runs only its read-only actions.
pub type Reader = Box<dyn Fn(&str, &Value) -> Value + Send + Sync>;
/// The paths no agent may read, from config; set after startup.
pub type Denied = Box<dyn Fn() -> Vec<String> + Send + Sync>;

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

/// Shared client-facing lifecycle for a voice call, owned by either the Phonic bridge or a direct call.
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
    summary: bool,
    line_open: bool,
}

impl CallSession {
    pub(crate) fn new(v: Arc<Voice>, down: mpsc::Sender<Down>, speed: Option<f64>, direct: bool) -> Self {
        let live = v.events.subscribe();
        let speed = speed.filter(|s| s.is_finite()).unwrap_or(v.cfg.audio_speed).clamp(0.5, 1.5);
        let (said_state, muted, lines, started, summary, line_open) =
            ("", false, vec![], Instant::now(), !direct, false);
        CallSession { v, down, live, said_state, speed, muted, lines, started, summary, line_open }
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
        self.v.ended(&self.lines, self.started.elapsed().as_secs(), self.summary);
    }
}

pub struct Voice {
    pub cfg: Config,
    pub line: Arc<Line>,
    events: Arc<EventLog>,
    dispatcher: Arc<Dispatcher>,
    audit: Arc<Audit>,
    read: Reader,
    denied: Denied,
    state: PathBuf,
    about: String,
    web: web::Web,
    /// Dictation, which a direct call's speech recognition and API keys come from.
    pub asr: Option<Arc<crate::asr::Asr>>,
    tts: Option<speech::Tts>,
}

/// The partner's next words as they join what it said: Phonic sends the sentences around a tool call with no space between them.
/// Only a capital starts a new sentence, so a number split as "3." and "5" stays whole.
pub fn spaced(said: &str, text: &str) -> String {
    let ends = said.ends_with(['.', '!', '?', ',', ';', ':']);
    if ends && text.starts_with(char::is_uppercase) { format!(" {text}") } else { text.to_string() }
}

/// Whether a frame of PCM16 holds speech, by its mean square.
fn speech(pcm: &[u8]) -> bool {
    let samples = pcm.as_chunks::<2>().0;
    let sum: f64 = samples.iter().map(|b| f64::from(i16::from_le_bytes(*b)).powi(2)).sum();
    !samples.is_empty() && sum / samples.len() as f64 > SPEECH
}

/// The text of a tool result as `tools::text` builds it.
fn tool_text(v: &Value) -> String {
    v["content"][0]["text"].as_str().unwrap_or("").to_string()
}

impl Voice {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        cfg: Config,
        events: Arc<EventLog>,
        dispatcher: Arc<Dispatcher>,
        audit: Arc<Audit>,
        read: Reader,
        denied: Denied,
        state: &Path,
        about: &str,
        asr: Option<Arc<crate::asr::Asr>>,
        line: Arc<Line>,
    ) -> Arc<Voice> {
        let web = web::Web::new(&cfg.search_url, cfg.search_key_file.clone(), &cfg.search_model);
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
        let (state, about) = (state.into(), about.into());
        Arc::new(Voice { cfg, line, events, dispatcher, audit, read, denied, state, about, web, asr, tts })
    }

    /// A direct call's voice.
    pub fn tts(&self) -> &speech::Tts {
        self.tts.as_ref().expect("tts configured")
    }

    /// Whether a direct call has at least one configured TTS provider key.
    pub fn has_tts(&self) -> bool {
        self.tts.as_ref().is_some_and(speech::Tts::ready)
    }

    /// The call is over: voice_end logs its length, and the dispatcher reads the transcript to write the summary.
    /// A direct call's turns are in the dispatcher's thread already: it gets no summary. A call where nobody said a word logs nothing.
    pub fn ended(&self, lines: &[String], secs: u64, summary: bool) {
        if lines.is_empty() {
            return;
        }
        // The summary names the persisted call event; a failed append has no id to name, so it is skipped.
        let ev = match self.events.add(json!({"type": "voice_end", "secs": secs})) {
            Ok(ev) => ev,
            Err(e) => {
                eprintln!("seimei: events: {e}");
                return;
            }
        };
        if !summary {
            return;
        }
        let call = ev["id"].as_i64().unwrap_or(0);
        let said = chars(&lines.join("\n"), SUMMARY_IN);
        self.dispatcher.chore(&format!(
            "Voice call {call} ended. Write its summary with voice_summary: one or two plain sentences on what the user \
             asked and what came of it. The user need not see this; answer nothing else.\n\n{said}"
        ));
    }

    fn on(&self, section: &str) -> bool {
        self.cfg.sections.iter().any(|s| s == section)
    }

    /// The paths never sent: config's denied paths and every key file voice knows.
    pub fn deny(&self) -> Vec<String> {
        let mut d = (self.denied)();
        for k in [&self.cfg.key_file, &self.cfg.search_key_file, &self.cfg.heygen_key_file] {
            d.push(k.display().to_string());
        }
        if let Some(k) = &self.cfg.google_key_file {
            d.push(k.display().to_string());
        }
        if let Some(a) = &self.asr {
            d.push(a.cfg.key_file.display().to_string());
            if let Some(k) = &a.cfg.google_key_file {
                d.push(k.display().to_string());
            }
        }
        d
    }

    pub fn reach(&self) -> Reach {
        let mut roots = self.cfg.roots.clone();
        roots.extend(self.cfg.memory.clone().filter(|_| self.on("memory")));
        let files = if self.on("notes") {
            vec![self.state.join("notes.md"), self.state.join("rules.md"), self.state.join("state.md")]
        } else {
            vec![]
        };
        Reach { roots, files, deny: self.deny(), own: vec![self.state.clone(), crate::util::data_dir()] }
    }

    fn files_on(&self) -> bool {
        !self.reach().roots.is_empty()
    }

    fn memory_index(&self) -> String {
        let dir = self.cfg.memory.as_ref().filter(|_| self.on("memory"));
        dir.and_then(|d| std::fs::read_to_string(d.join("MEMORY.md")).ok()).unwrap_or_default()
    }

    fn notes(&self) -> String {
        let mut parts = vec![];
        for name in ["rules.md", "state.md", "notes.md"] {
            let text = std::fs::read_to_string(self.state.join(name)).unwrap_or_default();
            let text = text.trim();
            if !text.is_empty() && !parts.iter().any(|p| p == text) {
                parts.push(text.to_string());
            }
        }
        parts.join("\n\n")
    }

    /// The pack's sources as they are now. Blocking: it reads files and the board.
    pub fn sources(&self) -> pack::Sources {
        pack::Sources {
            about: self.about.clone(),
            built: now(),
            style: crate::style::text(&self.state),
            chat: self.events.before(None, 400),
            board: tool_text(&(self.read)("board", &json!({"query": ""}))),
            workers: tool_text(&(self.read)("shikigami", &json!({"name": ""}))),
            sessions: tool_text(&(self.read)("sessions", &json!({"name": ""}))),
            notes: self.notes(),
            memory: self.memory_index(),
        }
    }

    pub fn tools(&self) -> Vec<Value> {
        let memory = self.cfg.memory.is_some();
        lookups::specs(&|s| self.on(s), memory, self.files_on(), self.web.ready())
    }

    /// Words for speech recognition, the surest first: seimei's own, config's, the shikigami's and sessions' names
    /// (also split at dashes), the board's projects, then active project folders and their docs (lookups::project_names).
    pub fn keywords(&self, src: &pack::Sources) -> Vec<String> {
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
        // A board project heads its items: "name (paused) [color x]", the items indented under it.
        let lines: Vec<&str> = src.board.lines().collect();
        for (i, line) in lines.iter().enumerate() {
            if !line.starts_with(' ') && lines.get(i + 1).is_some_and(|n| n.starts_with(' ')) {
                named(line.split([' ', '(', '[']).next().unwrap_or("").trim(), &mut out);
            }
        }
        if self.files_on() {
            out.extend(lookups::project_names(&self.cfg.roots, &out.clone()));
        }
        let mut seen = HashSet::new();
        out.retain(|k| k.chars().count() <= KEYWORD_MAX && seen.insert(k.to_lowercase()));
        out.truncate(KEYWORDS);
        out
    }

    /// The conversation's config message.
    pub fn config(&self, prompt: &str, keywords: Vec<String>) -> Value {
        let mut c = json!({
            "type": "config",
            "model": self.cfg.model,
            "system_prompt": prompt,
            "input_format": "pcm_16000",
            "output_format": "pcm_16000",
            "turn_taking": self.cfg.turn_taking,
            "intelligence_level": self.cfg.intelligence_level,
            "audio_speed": self.cfg.audio_speed,
            "default_language": self.cfg.default_language,
            "additional_languages": self.cfg.additional_languages,
            "multilingual_mode": self.cfg.multilingual_mode,
            "max_conversation_duration_sec": MAX_CONVERSATION,
            "no_input_end_conversation_sec": self.cfg.idle,
            "boosted_keywords": keywords,
            "tools": self.tools(),
        });
        if !self.cfg.voice.is_empty() {
            c["voice_id"] = json!(self.cfg.voice);
        }
        if !self.cfg.pronounce.is_empty() {
            let d: Vec<Value> =
                self.cfg.pronounce.iter().map(|(w, p)| json!({"word": w, "pronunciation": p})).collect();
            c["pronunciation_dictionary"] = json!(d);
        }
        c
    }

    /// A lookup's answer. Blocking: it reads files and state.
    pub fn lookup(&self, name: &str, p: &Value) -> String {
        let s = |k: &str| p[k].as_str().unwrap_or("");
        let out = match name {
            "board" | "shikigami" | "sessions" => tool_text(&(self.read)(name, p)),
            "search_notes" => lookups::search_notes(&self.notes(), s("query")),
            "search_memory" => lookups::search_memory(&self.memory_index(), s("query")),
            "read_memory" => match &self.cfg.memory {
                Some(dir) => lookups::read_memory(dir, s("name")),
                None => "There is no memory folder.".into(),
            },
            "recent_chat" => lookups::recent_chat(&self.events.before(None, usize::MAX), s("query")),
            "read_chat" => {
                let line = p["line"].as_i64().or_else(|| s("line").trim_start_matches('#').trim().parse().ok());
                match line {
                    Some(line) => lookups::read_chat(&self.events.before(None, usize::MAX), line),
                    None => "Say the line's number from recent_chat.".into(),
                }
            }
            "read_file" => self.reach().read_file(s("path")),
            "search_files" => self.reach().search_files(s("query")),
            _ => format!("{name} is not one of your tools."),
        };
        chars(&out, lookups::OUT_MAX)
    }

    /// A web tool's answer.
    pub async fn web(&self, name: &str, p: &Value) -> String {
        let arg = if name == "search_web" { p["query"].as_str() } else { p["url"].as_str() }.unwrap_or("").trim();
        if arg.is_empty() {
            return "Say what to look for.".into();
        }
        let got = if name == "search_web" { self.web.search(arg).await } else { self.web.fetch(arg).await };
        let out = got.unwrap_or_else(|e| format!("Couldn't: {e}."));
        chars(&out, lookups::OUT_MAX)
    }

    pub fn audit(&self, conversation: &str, id: &str, tool: &str, input: &Value) {
        let c = AuditCall { who: "voice", worker: None, session: conversation, agent: None, id, tool, input };
        self.audit.call(c);
    }

    /// A voice call, until the client hangs up or the partner ends it.
    /// It goes on in a new conversation, with a fresh pack, when Phonic's socket drops or the conversation reaches its time limit.
    /// `speed` is the client's own audio_speed, over the config's; Phonic takes it only when a conversation starts.
    pub async fn call(self: Arc<Self>, mut up: mpsc::Receiver<Up>, down: mpsc::Sender<Down>, speed: Option<f64>) {
        let direct = self.cfg.engine == "direct";
        let session = CallSession::new(self, down, speed, direct);
        if direct {
            return direct::call(session, up).await;
        }
        let mut call = Call {
            s: session,
            conv: ConvState::default(),
            user_turns: 0,
            cards: HashSet::new(),
            asks: vec![],
            replies: VecDeque::new(),
            out: vec![],
            transcript: vec![],
        };
        let mut failures = 0;
        loop {
            call.s.state("connecting");
            let started = Instant::now();
            let end = match call.conversation(&mut up).await {
                Ok(end) => end,
                Err(e) => {
                    eprintln!("seimei: voice: {e}");
                    call.s.error(&e);
                    End::Dropped
                }
            };
            failures = if started.elapsed() > Duration::from_secs(60) { 1 } else { failures + 1 };
            let at_limit = started.elapsed().as_secs() + 120 >= MAX_CONVERSATION;
            match end {
                End::Dropped if failures <= RETRIES => call.s.state("reconnecting"),
                End::Closed if at_limit => call.s.state("reconnecting"),
                _ => break,
            }
            call.lost();
        }
    }
}

/// How a conversation ended.
enum End {
    /// The client hung up.
    Client,
    /// Phonic closed it: the user was silent too long, or the time limit.
    Closed,
    /// The socket failed.
    Dropped,
}

/// The user's finished turn, until the partner's first sound: the server log gets its timings.
struct Turn {
    /// The last microphone frame with speech in it.
    spoke: Instant,
    /// When Phonic decided the user had finished.
    heard: Instant,
    /// Each lookup that ran meanwhile, with its time.
    tools: Vec<String>,
    /// The user's words, once Phonic has them.
    words: String,
}

/// An ask_seimei call waiting for the dispatcher: its user message's event id is what the reply answers.
struct Ask {
    call_id: String,
    event: i64,
    request: String,
    at: Instant,
    /// Its tool call has its output: the answer or the "still working" line.
    closed: bool,
    /// A few words the partner gave it, to name it when its answer comes after the talk moved on.
    topic: String,
    /// The user's turns so far when it was asked: more by the answer means the answer is late.
    turns: usize,
    answered: bool,
}

type Socket = tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

/// Per-conversation transient state reset on reconnect.
#[derive(Default)]
struct ConvState {
    conversation: String,
    offered: HashSet<String>,
    user_speaking: bool,
    partner_speaking: bool,
    /// What the partner has said so far in the reply that plays.
    said: String,
    /// The part of `said` that went to the client with its audio: after a barge, the words the user heard.
    sent: String,
    /// The client's barge: the partner's audio is held back until its own detection agrees or BARGE_HOLD passes.
    barge: Option<Instant>,
    /// The last microphone frame with speech in it.
    spoke: Option<Instant>,
    turn: Option<Turn>,
    /// Lookups that run, by tool call id: the tool's name and its start.
    running: HashMap<String, (String, Instant)>,
    /// A generate_reply that went out to speak seimei's answer, until its first sound.
    answer: Option<Instant>,
}

/// One call's state across its conversations.
struct Call {
    s: CallSession,
    conv: ConvState,
    /// The user's turns in this call.
    user_turns: usize,
    /// Approval cards the partner was told about.
    cards: HashSet<String>,
    asks: Vec<Ask>,
    /// generate_reply messages that wait until both sides are quiet.
    replies: VecDeque<Value>,
    /// Upstream messages from finished tool calls and the client.
    out: Vec<Value>,
    /// The call's turns since the dispatcher's last reply, for its keyed note.
    transcript: Vec<String>,
}

impl Call {
    fn tool_out(&mut self, id: &str, output: Value) {
        self.out.push(json!({"type": "tool_call_output", "tool_call_id": id, "output": output}));
    }

    fn system(&mut self, msg: String) {
        self.out.push(json!({"type": "add_system_message", "system_message": msg}));
    }

    fn reply(&mut self, msg: String) {
        self.replies.push_back(json!({"type": "generate_reply", "system_message": msg}));
    }

    /// The conversation went away: open tool calls died with it, so answers still to come are spoken with generate_reply.
    fn lost(&mut self) {
        for a in &mut self.asks {
            a.closed = true;
        }
        self.conv = ConvState::default();
    }

    async fn connect(&self) -> Result<Socket, String> {
        let key = std::fs::read_to_string(&self.s.v.cfg.key_file)
            .map_err(|_| "Voice is not configured (missing API key).".to_string())?;
        let mut req = self.s.v.cfg.url.as_str().into_client_request().map_err(|e| format!("voice url: {e}"))?;
        let auth = format!("Bearer {}", key.trim())
            .parse()
            .map_err(|_| "Voice API key was rejected.".to_string())?;
        req.headers_mut().insert("authorization", auth);
        let (sock, _) = tokio_tungstenite::connect_async(req).await.map_err(|e| format!("Phonic: {e}"))?;
        Ok(sock)
    }

    async fn conversation(&mut self, up: &mut mpsc::Receiver<Up>) -> Result<End, String> {
        let v = self.s.v.clone();
        let (prompt, mut config) = tokio::task::spawn_blocking(move || {
            let src = v.sources();
            let p = pack::build(&src, &v.cfg.sections);
            let config = v.config(&p.text, v.keywords(&src));
            (p, config)
        })
        .await
        .map_err(|e| e.to_string())?;
        config["audio_speed"] = json!(self.s.speed);
        self.conv.offered = (config["tools"].as_array().into_iter().flatten())
            .filter_map(|t| t["tool_schema"]["function"]["name"].as_str().map(String::from))
            .collect();
        let sizes: serde_json::Map<String, Value> =
            prompt.sizes.iter().map(|(n, s)| (n.to_string(), json!(s))).collect();
        self.s.v.audit("", "", "voice_pack", &json!({"chars": prompt.text.chars().count(), "sections": sizes}));
        let mut sock = self.connect().await?;
        sock.send(Message::text(config.to_string())).await.map_err(|e| e.to_string())?;
        let (done_tx, mut done_rx) = mpsc::unbounded_channel::<Value>();
        let mut tick = tokio::time::interval(Duration::from_millis(250));
        loop {
            tokio::select! {
                msg = sock.next() => match msg {
                    Some(Ok(Message::Text(t))) => {
                        let Ok(ev) = serde_json::from_str::<Value>(&t) else { continue };
                        self.upstream(&ev, &done_tx);
                    }
                    Some(Ok(Message::Close(_))) | None => return Ok(End::Closed),
                    Some(Ok(_)) => {}
                    Some(Err(e)) => {
                        eprintln!("seimei: voice: Phonic socket: {e}");
                        return Ok(End::Dropped);
                    }
                },
                msg = up.recv() => match msg {
                    Some(Up::Audio(pcm)) => {
                        if speech(&pcm) {
                            self.conv.spoke = Some(Instant::now());
                        }
                        let audio = base64::engine::general_purpose::STANDARD.encode(&pcm);
                        self.out.push(json!({"type": "audio_chunk", "audio": audio}));
                    }
                    Some(Up::Speed(_) | Up::Mute(_)) => {}
                    Some(Up::Barge) => {
                        if self.s.barge(self.conv.partner_speaking, "the partner") {
                            self.conv.barge = Some(Instant::now());
                        }
                    }
                    Some(Up::End) | None => {
                        // A hang-up in the middle of a reply: what the partner said of it is a cut turn.
                        if self.conv.partner_speaking {
                            let sent = std::mem::take(&mut self.conv.sent);
                            self.heard("partner", &sent, true);
                        }
                        let _ = sock.close(None).await;
                        return Ok(End::Client);
                    }
                },
                ev = self.s.live.recv() => match ev {
                    Some(ev) => self.chat(&ev),
                    None => {
                        let _ = sock.close(None).await;
                        return Ok(End::Client);
                    }
                },
                out = done_rx.recv() => if let Some(out) = out {
                    self.ran(&out);
                    self.out.push(out);
                },
                _ = tick.tick() => self.timers(),
            }
            if !self.conv.user_speaking && !self.conv.partner_speaking && !self.replies.is_empty() {
                self.conv.answer = Some(Instant::now());
                self.out.extend(self.replies.drain(..));
            }
            for m in std::mem::take(&mut self.out) {
                if sock.send(Message::text(m.to_string())).await.is_err() {
                    return Ok(End::Dropped);
                }
            }
        }
    }

    fn timers(&mut self) {
        if self.conv.barge.is_some_and(|b| b.elapsed() > BARGE_HOLD) && !self.conv.user_speaking {
            self.conv.barge = None;
        }
        for a in self.asks.iter_mut().filter(|a| !a.closed && a.at.elapsed() > ASK_WAIT) {
            a.closed = true;
            let status = "seimei is still working on it; its answer comes later";
            self.out.push(json!({"type": "tool_call_output", "tool_call_id": a.call_id, "output": {"status": status}}));
        }
    }

    /// One event from Phonic.
    fn upstream(&mut self, ev: &Value, done: &mpsc::UnboundedSender<Value>) {
        let s = |k: &str| ev[k].as_str().unwrap_or("");
        match s("type") {
            "conversation_created" => {
                self.conv.conversation = s("conversation_id").into();
                self.s.state("listening");
            }
            "audio_chunk" => {
                let text = spaced(&self.conv.said, s("text"));
                self.conv.said.push_str(&text);
                let pcm = base64::engine::general_purpose::STANDARD.decode(s("audio")).unwrap_or_default();
                let audible = pcm.as_chunks::<2>().0.iter().any(|b| i16::from_le_bytes(*b).saturating_abs() > AUDIBLE);
                if self.conv.barge.is_none()
                    && !pcm.is_empty()
                    && (self.conv.partner_speaking || audible || !text.is_empty())
                {
                    self.s.audio(pcm);
                    if !text.is_empty() {
                        self.conv.sent.push_str(&text);
                        self.s.say(json!({"type": "saying", "text": text}));
                    }
                    if audible {
                        self.first_sound();
                    }
                }
            }
            "assistant_started_speaking" => {
                (self.conv.partner_speaking, self.conv.barge) = (true, None);
                self.conv.said.clear();
                self.conv.sent.clear();
                self.s.state("speaking");
            }
            "assistant_finished_speaking" => {
                self.conv.partner_speaking = false;
                let said = std::mem::take(&mut self.conv.said);
                self.heard("partner", &said, false);
                self.s.state("listening");
            }
            "interrupted_response" => {
                self.conv.partner_speaking = false;
                self.conv.said.clear();
                // The cut line is what the user heard: what went to the client, or Phonic's text when that is shorter.
                // Phonic's runs on past the client's while the page's barge holds the audio back.
                let sent = std::mem::take(&mut self.conv.sent);
                let text = s("text");
                self.heard("partner", if text.trim().len() < sent.trim().len() { text } else { &sent }, true);
                self.s.say(json!({"type": "flush"}));
            }
            "user_started_speaking" => {
                self.conv.user_speaking = true;
                if self.conv.partner_speaking {
                    self.s.say(json!({"type": "flush"}));
                }
            }
            "user_finished_speaking" => {
                self.conv.user_speaking = false;
                if let Some(spoke) = self.conv.spoke {
                    self.conv.turn = Some(Turn { spoke, heard: Instant::now(), tools: vec![], words: String::new() });
                }
            }
            "input_text" => self.heard("user", s("text"), false),
            "tool_call" => self.tool_call(ev, done),
            "error" => {
                let text = chars(ev["error"]["message"].as_str().unwrap_or("Voice service reported an error."), 300);
                // Which parameter it rejected, e.g. {"tools.1.tool_schema.function.name": "This tool name is reserved"}.
                let why =
                    ev.get("param_errors").map(|p| format!(": {}", chars(&p.to_string(), 300))).unwrap_or_default();
                eprintln!("seimei: voice: Phonic error: {text}{why}");
                self.s.error(&text);
            }
            _ => {}
        }
    }

    /// A finished turn of either side: the thread's voice event, the client's line and the dispatcher's note.
    fn heard(&mut self, who: &str, text: &str, cut: bool) {
        let text = text.trim();
        if text.is_empty() {
            return;
        }
        if who == "user" {
            self.user_turns += 1;
        }
        let mut ev = json!({"type": "voice", "who": who, "text": text});
        if cut {
            ev["cut"] = json!(true);
        }
        let _ = self.s.v.events.add(ev);
        self.s.said(who, text);
        if let Some(t) = self.conv.turn.as_mut().filter(|_| who == "user") {
            t.words = chars(text, 80);
        }
        let line = format!("{}: {text}", if who == "user" { "user" } else { "partner" });
        self.transcript.push(line.clone());
        self.s.lines.push(line);
        let mut note = self.transcript.join("\n");
        if note.chars().count() > NOTE_MAX {
            let skip = note.chars().count() - NOTE_MAX;
            note = format!("[...]{}", note.chars().skip(skip).collect::<String>());
        }
        let head = "Voice call so far (the user talking with the voice partner, which paraphrases and cannot act):";
        self.s.v.dispatcher.note(&format!("{head}\n{note}"), Some("voice"));
    }

    fn tool_call(&mut self, ev: &Value, done: &mpsc::UnboundedSender<Value>) {
        let (id, name) = (ev["tool_call_id"].as_str().unwrap_or(""), ev["tool_name"].as_str().unwrap_or(""));
        let params = ev["parameters"].clone();
        self.s.v.audit(&self.conv.conversation, id, name, &params);
        if !self.conv.offered.contains(name) {
            return self.tool_out(id, json!(format!("{name} is not one of your tools.")));
        }
        if name == "ask_seimei" {
            if let Some(t) = &mut self.conv.turn {
                t.tools.push("ask_seimei".into());
            }
            return self.ask(id, ev_str(&params, "request"), ev_str(&params, "topic"));
        }
        let (id, name) = (id.to_string(), name.to_string());
        self.conv.running.insert(id.clone(), (name.clone(), Instant::now()));
        let (v, done) = (self.s.v.clone(), done.clone());
        tokio::spawn(async move {
            let output = if matches!(name.as_str(), "search_web" | "fetch_page") {
                v.web(&name, &params).await
            } else {
                tokio::task::spawn_blocking(move || v.lookup(&name, &params)).await.unwrap_or_default()
            };
            let _ = done.send(json!({"type": "tool_call_output", "tool_call_id": id, "output": output}));
        });
    }

    /// A lookup's output is ready: its time goes with the turn.
    fn ran(&mut self, out: &Value) {
        let id = out["tool_call_id"].as_str().unwrap_or("");
        if let Some((name, at)) = self.conv.running.remove(id)
            && let Some(t) = &mut self.conv.turn
        {
            t.tools.push(format!("{name} {:.2} s", at.elapsed().as_secs_f64()));
        }
    }

    /// The partner's first sound after the user's turn or after a reply to seimei's answer: one line in the server log.
    fn first_sound(&mut self) {
        if let Some(t) = self.conv.turn.take() {
            let tools = if t.tools.is_empty() { "none".to_string() } else { t.tools.join(", ") };
            eprintln!(
                "seimei: voice: turn: first sound {:.2} s after the user's speech, Phonic heard the end at {:.2} s, tools: {tools}, level {}, after {:?}",
                t.spoke.elapsed().as_secs_f64(),
                (t.heard - t.spoke).as_secs_f64(),
                self.s.v.cfg.intelligence_level,
                t.words,
            );
        } else if let Some(at) = self.conv.answer.take() {
            eprintln!("seimei: voice: answer: first sound {:.2} s after the reply request", at.elapsed().as_secs_f64());
        }
    }

    fn ask(&mut self, call_id: &str, request: &str, topic: &str) {
        if request.is_empty() {
            return self.tool_out(call_id, json!("Say what to ask seimei."));
        }
        let event = self.s.v.dispatcher.send_voice(request);
        self.s.lines.push(format!("partner asked seimei: {request}"));
        self.s.say(json!({"type": "asking", "request": request}));
        let topic = chars(if topic.is_empty() { request } else { topic }, 60);
        let (call_id, request) = (call_id.into(), request.into());
        self.asks.push(Ask {
            call_id,
            event,
            request,
            at: Instant::now(),
            closed: false,
            topic,
            turns: self.user_turns,
            answered: false,
        });
    }

    /// A thread event during the call: the dispatcher's answer to an ask, or news the partner should know.
    fn chat(&mut self, ev: &Value) {
        let at = local_time(ev["t"].as_f64().unwrap_or_else(now), "%H:%M");
        match ev_str(ev, "type") {
            "assistant" => {
                // The dispatcher ran a turn: the notes it had are delivered.
                self.transcript.clear();
                let text = ev_str(ev, "text");
                let turns = self.user_turns;
                if let Some(a) = self.asks.iter_mut().find(|a| ev["re"].as_i64() == Some(a.event)) {
                    let (call_id, request, topic) = (a.call_id.clone(), a.request.clone(), a.topic.clone());
                    let late = turns > a.turns;
                    let emit = !a.closed;
                    (a.answered, a.closed) = (true, true);
                    self.s.lines.push(format!("seimei answered: {text}"));
                    if emit {
                        self.tool_out(&call_id, json!({"seimei": text}));
                    }
                    let msg = if late {
                        format!(
                            "seimei answered an earlier request, about {topic} (\"{request}\"): {text}\nThe talk has moved on since. Start with \"About {topic}:\", then tell the answer in your own words in a sentence or two. Keep it apart from what you talk about now."
                        )
                    } else {
                        format!(
                            "seimei answered the request \"{request}\": {text}\nTell the user in your own words, in a sentence or two."
                        )
                    };
                    self.reply(msg);
                    self.s.say(json!({"type": "answered", "request": request}));
                } else if is_chat_lane(ev) {
                    self.system(format!("[{at}] seimei said in the chat: {}", chars(text, DELTA_MAX)));
                }
            }
            "user" if ev["voice"] != true => {
                self.system(format!("[{at}] the user typed to seimei: {}", chars(ev_str(ev, "text"), DELTA_MAX)));
            }
            // seimei waits on the user's ok for something it does for an open ask: the partner says so, once per card.
            "approval" if ev_str(ev, "who") == "seimei" && !ev_str(ev, "aid").is_empty() => {
                let Some(topic) = self.asks.iter().rev().find(|a| !a.answered).map(|a| a.topic.clone()) else { return };
                if !self.cards.insert(ev_str(ev, "aid").into()) {
                    return;
                }
                let what = [ev_str(ev, "sub"), ev_str(ev, "target")].into_iter().find(|x| !x.is_empty()).unwrap_or("");
                let msg = if ev_str(ev, "action") == "secret" {
                    // Never "say it to me": a secret spoken aloud would reach the transcript.
                    format!(
                        "seimei needs a secret from the user before it can go on with {topic}: {}. Tell the user in a sentence: the card is in the chat on the phone, and they type it there, never aloud.",
                        chars(ev["secret"]["label"].as_str().unwrap_or("a secret"), 80)
                    )
                } else {
                    format!(
                        "seimei needs the user's ok on the phone before it can go on with {topic}: it asks to {}. Tell the user in a sentence: the card is in the chat, and they tap Allow or Deny there.",
                        chars(what, 120)
                    )
                };
                self.reply(msg);
            }
            "worker" if matches!(ev_str(ev, "event"), "done" | "failed" | "asking") => {
                let what = match ev_str(ev, "event") {
                    "done" => "finished",
                    "failed" => "failed",
                    _ => "asks",
                };
                let text = chars(ev_str(ev, "text"), DELTA_MAX);
                self.system(format!("[{at}] shikigami {} {what}: {text}", ev_str(ev, "name")));
            }
            _ => {}
        }
    }
}
