use super::{
    CallSession, Up, Voice, ev_str, is_chat_lane,
    pcm::{i16_to_pcm, pcm_to_i16, wav},
    speech::{By, RATE, Splitter},
    vad::{Cut, Cutter},
};
use crate::{
    asr::{
        Asr, Context,
        google::{LiveCmd, LiveEvent, LiveSession},
        vocab::Tagged,
    },
    util::chars,
};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, HashSet, VecDeque},
    sync::Arc,
    time::{Duration, Instant},
};
use tokio::sync::mpsc;
const TAIL: Duration = Duration::from_millis(300);
const AHEAD: Duration = Duration::from_millis(500);
const RENDERING: usize = 3;
const USER_TURNS: usize = 5;
const HANG_TAIL: Duration = Duration::from_millis(400);
const LIVE_FLUSH_TIMEOUT: Duration = Duration::from_millis(1500);
const FALLBACK_MAX: usize = 120 * RATE as usize;
const CHUNK: usize = (RATE as usize / 50) * 2;
struct Standby {
    session: LiveSession,
    terms: Vec<String>,
    list: Tagged,
    model: String,
    connected_at: Instant,
}
enum Done {
    Text { turn: u64, idx: usize, text: String, ms: u64 },
    Standby(Box<Standby>),
    StandbyFailed(String),
    LiveReady { turn: u64, tx: mpsc::UnboundedSender<LiveCmd>, terms: Vec<String>, list: Tagged, model: String },
    LivePartial { turn: u64, text: String },
    LiveFinal { turn: u64, text: String },
    LiveEnd { turn: u64 },
    LiveError { turn: u64, err: String },
    Audio { epoch: u64, seq: u64, text: String, pcm: Vec<u8>, by: By, ms: u64 },
    Context(Context),
}
struct Timing {
    end: Instant,
    words: String,
    text: Option<Instant>,
    sent: Option<Instant>,
    delta: Option<Instant>,
    stt: Vec<u64>,
}
impl Timing {
    fn new(end: Instant, text: Option<Instant>) -> Timing {
        Timing { end, words: String::new(), text, sent: None, delta: None, stt: vec![] }
    }
}
struct LiveTurn {
    tx: Option<mpsc::UnboundedSender<LiveCmd>>,
    buf: Vec<u8>,
    finals: Vec<String>,
    partial: String,
    terms: Vec<String>,
    list: Tagged,
    model: String,
    started: Instant,
    audio_bytes: usize,
    flushed_at: Option<Instant>,
    done: bool,
    failed: bool,
    fallback_pcm: Vec<i16>,
    fallback_sent: bool,
}
impl LiveTurn {
    fn new() -> LiveTurn {
        LiveTurn {
            tx: None,
            buf: vec![],
            finals: vec![],
            partial: String::new(),
            terms: vec![],
            list: vec![],
            model: String::new(),
            started: Instant::now(),
            audio_bytes: 0,
            flushed_at: None,
            done: false,
            failed: false,
            fallback_pcm: vec![],
            fallback_sent: false,
        }
    }
    fn raw_words(&self) -> String {
        let mut parts: Vec<&str> = self.finals.iter().map(String::as_str).filter(|s| !s.is_empty()).collect();
        let p = self.partial.trim();
        if !p.is_empty() {
            parts.push(p);
        }
        parts.join(" ")
    }
    fn send_pcm(&mut self, samples: &[i16]) {
        if self.fallback_pcm.len() + samples.len() <= FALLBACK_MAX {
            self.fallback_pcm.extend_from_slice(samples);
        }
        if self.failed || self.flushed_at.is_some() {
            return;
        }
        let bytes = i16_to_pcm(samples);
        self.audio_bytes += bytes.len();
        if let Some(tx) = &self.tx {
            let _ = tx.send(LiveCmd::Pcm(bytes));
        } else {
            self.buf.extend_from_slice(&bytes);
        }
    }
    fn finish_audio(&mut self) {
        if self.flushed_at.is_some() || self.failed {
            return;
        }
        self.flushed_at = Some(Instant::now());
        if let Some(tx) = &self.tx {
            let _ = tx.send(LiveCmd::End);
        }
    }
}
#[derive(Default)]
struct Turn {
    id: u64,
    clauses: Vec<Option<String>>,
    live: Option<LiveTurn>,
    native_pcm: Vec<i16>,
    far_only: bool,
    ended: bool,
    paused: bool,
    stt_ms: Vec<u64>,
    timing: Option<Timing>,
    db: Option<f64>,
}
#[derive(Default)]
struct Play {
    split: Splitter,
    streamed: bool,
    epoch: u64,
    next_seq: u64,
    out_seq: u64,
    queue: VecDeque<String>,
    rendering: usize,
    rendered: BTreeMap<u64, (String, Vec<u8>, By)>,
    ends: BTreeMap<u64, String>,
    live: bool,
    out: VecDeque<u8>,
    heard: String,
    cut: Option<String>,
}
struct Direct {
    s: CallSession,
    asr: Option<Arc<Asr>>,
    native_audio: bool,
    done: mpsc::UnboundedSender<Done>,
    language: String,
    answering: Option<i64>,
    folded: Option<String>,
    user_db: Option<f64>,
    user_levels: VecDeque<f64>,
    cutter: Cutter,
    asr_ctx: Context,
    standby: Option<Standby>,
    standby_connecting: bool,
    google_rest_until: Option<Instant>,
    turn: Turn,
    mine: HashSet<i64>,
    timings: Vec<(i64, Timing)>,
    play: Play,
    clock: Instant,
    pending: Option<Pending>,
    unmute_at: Option<Instant>,
}
pub fn finished(words: &str) -> bool {
    const LEADS_ON: &str =
        "and but so or like um uh uhm erm hmm mm because cause и а но или чтобы если потому типа ну э эм ээ мм";
    let w = words.trim();
    if w.ends_with("...") || w.ends_with('…') || !w.ends_with(['.', '!', '?']) {
        return false;
    }
    let last = w.rsplit(char::is_whitespace).next().unwrap_or("");
    let last: String = last.chars().filter(|c| c.is_alphanumeric()).collect::<String>().to_lowercase();
    !LEADS_ON.split(' ').any(|x| x == last)
}
pub fn fillers_only(words: &str) -> bool {
    const FILLERS: &[&str] = &[
        "mm", "mmm", "mhm", "hm", "hmm", "um", "umm", "uh", "uhm", "erm", "ah", "eh", "oh", "мм", "ммм", "хм", "э",
        "эм", "ээ",
    ];
    let mut any = false;
    for w in words.split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()) {
        if !FILLERS.contains(&w.to_lowercase().as_str()) {
            return false;
        }
        any = true;
    }
    any
}
pub fn language_of<'a>(words: &str, additional: &'a [String]) -> Option<&'a str> {
    let letters: Vec<char> = words.chars().filter(|c| c.is_alphabetic()).collect();
    if letters.is_empty() {
        return None;
    }
    let cyrillic = letters.iter().filter(|c| ('\u{400}'..='\u{4ff}').contains(*c)).count();
    if cyrillic * 2 > letters.len() {
        Some(
            additional
                .iter()
                .find(|l| matches!(l.as_str(), "ru" | "uk" | "be" | "bg" | "sr" | "mk" | "kk"))
                .map_or("ru", String::as_str),
        )
    } else {
        Some("en")
    }
}
fn language_name(code: &str) -> &str {
    match code {
        "en" => "English",
        "ru" => "Russian",
        "uk" => "Ukrainian",
        "be" => "Belarusian",
        "bg" => "Bulgarian",
        "sr" => "Serbian",
        "mk" => "Macedonian",
        "kk" => "Kazakh",
        other => other,
    }
}
enum Act {
    HangUp,
    Mute(Option<Duration>),
}
struct Pending {
    act: Act,
    mark: u64,
    done: Option<Instant>,
    asked: Instant,
}
fn tone(muting: bool) -> Vec<u8> {
    let notes: [f64; 2] = if muting { [880.0, 587.0] } else { [587.0, 880.0] };
    let n = RATE as usize * 90 / 1000;
    let mut pcm = Vec::with_capacity(2 * n);
    for hz in notes {
        for i in 0..n {
            let t = i as f64 / f64::from(RATE);
            let edge = (i.min(n - i) as f64 / (n as f64 * 0.15)).min(1.0);
            pcm.push(((2.0 * std::f64::consts::PI * hz * t).sin() * 6000.0 * edge) as i16);
        }
    }
    i16_to_pcm(&pcm)
}
fn secs(a: Instant, b: Option<Instant>) -> String {
    b.map(|b| format!("{:.2} s", b.saturating_duration_since(a).as_secs_f64())).unwrap_or_else(|| "-".into())
}
fn asr_context(v: &Voice) -> Context {
    let src = v.sources();
    let chat: Vec<String> = src
        .chat
        .iter()
        .rev()
        .filter(|e| matches!(e["type"].as_str(), Some("user" | "assistant")) && is_chat_lane(e))
        .filter_map(|e| e["text"].as_str().map(|t| chars(t, 300)))
        .take(20)
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .collect();
    let board: Vec<String> = src.board.lines().map(|l| l.trim().to_string()).filter(|l| !l.is_empty()).collect();
    Context {
        client: "voice".into(),
        chat,
        agent: vec!["seimei".into()],
        names: v.keywords(&src),
        board,
        ..Default::default()
    }
}
fn spawn_live_pump(
    mut session: LiveSession,
    cmd_rx: mpsc::UnboundedReceiver<LiveCmd>,
    done: mpsc::UnboundedSender<Done>,
    turn: u64,
) {
    tokio::spawn(async move {
        let res = session
            .pump(cmd_rx, |ev, ended| {
                let stop = match ev {
                    LiveEvent::Partial(text) => {
                        let _ = done.send(Done::LivePartial { turn, text });
                        false
                    }
                    LiveEvent::Final(text) => {
                        let _ = done.send(Done::LiveFinal { turn, text });
                        false
                    }
                    LiveEvent::TurnComplete => {
                        let _ = done.send(Done::LiveEnd { turn });
                        ended
                    }
                    LiveEvent::Error(err) => {
                        let _ = done.send(Done::LiveError { turn, err });
                        true
                    }
                };
                Ok(stop)
            })
            .await;
        session.close().await;
        if let Err(err) = res {
            let _ = done.send(Done::LiveError { turn, err });
        }
    });
}
async fn connect_live(
    asr: Arc<Asr>,
    ctx: Context,
    langs: Vec<String>,
) -> Result<(LiveSession, Vec<String>, Tagged, String), String> {
    let model = asr.google_model().to_string();
    let (session, terms, list) = asr.live_session(&ctx, &langs).await?;
    Ok((session, terms, list, model))
}
pub(crate) async fn call(s: CallSession, mut up: mpsc::Receiver<Up>) {
    let asr = s.v.asr.clone().filter(|a| a.enabled());
    let native_audio = s.v.cfg.native_audio || asr.is_none();
    if !s.v.has_tts() {
        s.error("Voice requires a TTS API key in server settings (Google, HeyGen, or OpenRouter).");
        return;
    }
    let (done, mut done_rx) = mpsc::unbounded_channel();
    let language = asr.as_ref().map(|a| a.cfg.language.clone()).unwrap_or_else(|| s.v.cfg.default_language.clone());
    let mut c = Direct {
        s,
        asr,
        native_audio,
        done,
        language,
        answering: None,
        folded: None,
        user_db: None,
        user_levels: VecDeque::new(),
        cutter: Cutter::default(),
        asr_ctx: Context::default(),
        standby: None,
        standby_connecting: false,
        google_rest_until: None,
        turn: Turn::default(),
        mine: HashSet::new(),
        timings: vec![],
        play: Play::default(),
        clock: Instant::now(),
        pending: None,
        unmute_at: None,
    };
    c.cutter.set_gate(Some(c.s.v.cfg.floor_db));
    c.refresh();
    c.s.v.tts().warm();
    c.s.state("listening");
    c.s.open_line();
    let mut tick = tokio::time::interval(Duration::from_millis(20));
    loop {
        tokio::select! {
            msg = up.recv() => match msg { Some(Up::Audio(pcm)) => c.mic(&pcm), Some(Up::Barge) => c.barge(), Some(Up::Speed(sp)) => c.s.set_speed(sp), Some(Up::Mute(on)) => c.set_muted(on, "the user", false), Some(Up::End) | None => break },
            ev = c.s.live.recv() => match ev { Some(ev) => c.event(&ev), None => break }, d = done_rx.recv() => if let Some(d) = d { c.finished(d) },
            _ = tick.tick() => { c.check_live_flush(); c.send_audio(); if c.act() { break; } }
        }
    }
    if let Some(sb) = c.standby.take() {
        sb.session.close().await;
    }
}
impl Direct {
    fn use_google_live(&self) -> bool {
        !self.native_audio
            && self.asr.as_ref().is_some_and(|a| a.google_enabled())
            && !self.google_rest_until.is_some_and(|u| Instant::now() < u)
    }
    fn call_languages(&self) -> Vec<String> {
        let mut langs = vec![];
        if !self.s.v.cfg.default_language.is_empty() {
            langs.push(self.s.v.cfg.default_language.clone());
        }
        for l in &self.s.v.cfg.additional_languages {
            if !l.is_empty() && !langs.contains(l) {
                langs.push(l.clone());
            }
        }
        langs
    }
    fn speaking(&self) -> bool {
        self.clock + TAIL > Instant::now()
    }
    fn refresh(&self) {
        if self.native_audio {
            return;
        }
        let (v, done) = (self.s.v.clone(), self.done.clone());
        tokio::spawn(async move {
            if let Ok(asr) = tokio::task::spawn_blocking(move || asr_context(&v)).await {
                let _ = done.send(Done::Context(asr));
            }
        });
    }
    fn warm_standby(&mut self) {
        if !self.use_google_live() || self.standby_connecting || self.standby.is_some() {
            return;
        }
        let Some(asr) = self.asr.clone() else { return };
        self.standby_connecting = true;
        let (ctx, langs, done) = (self.asr_ctx.clone(), self.call_languages(), self.done.clone());
        tokio::spawn(async move {
            match connect_live(asr, ctx, langs).await {
                Ok((session, terms, list, model)) => {
                    let _ = done.send(Done::Standby(Box::new(Standby {
                        session,
                        terms,
                        list,
                        model,
                        connected_at: Instant::now(),
                    })));
                }
                Err(e) => {
                    let _ = done.send(Done::StandbyFailed(e));
                }
            }
        });
    }
    fn start_live_turn(&mut self, preroll: &[i16]) {
        let mut live = LiveTurn::new();
        let standby = self.standby.take().filter(|s| s.connected_at.elapsed() < Duration::from_secs(300));
        if let Some(sb) = standby {
            let (tx, rx) = mpsc::unbounded_channel();
            spawn_live_pump(sb.session, rx, self.done.clone(), self.turn.id);
            live.tx = Some(tx);
            live.terms = sb.terms;
            live.list = sb.list;
            live.model = sb.model;
        } else {
            let Some(asr) = self.asr.clone() else { return };
            let (ctx, langs, done, turn) =
                (self.asr_ctx.clone(), self.call_languages(), self.done.clone(), self.turn.id);
            tokio::spawn(async move {
                match connect_live(asr, ctx, langs).await {
                    Ok((session, terms, list, model)) => {
                        let (tx, rx) = mpsc::unbounded_channel();
                        spawn_live_pump(session, rx, done.clone(), turn);
                        let _ = done.send(Done::LiveReady { turn, tx, terms, list, model });
                    }
                    Err(e) => {
                        let _ = done.send(Done::LiveError { turn, err: e });
                    }
                }
            });
        }
        if !preroll.is_empty() {
            live.send_pcm(preroll);
        }
        self.turn.live = Some(live);
    }
    fn mic(&mut self, pcm: &[u8]) {
        let mut samples = pcm_to_i16(pcm);
        if self.s.muted {
            samples.fill(0);
        }
        if self.speaking() && !self.cutter.in_turn() {
            self.cutter.hold(&samples);
            return;
        }
        let was_in_turn = self.cutter.in_turn();
        let cuts = self.cutter.push(&samples);
        let mut started_now = false;
        for cut in cuts {
            if matches!(cut, Cut::Start) {
                started_now = true;
            }
            self.cut(cut);
        }
        if self.cutter.in_turn() && !started_now {
            if self.native_audio {
                if self.turn.native_pcm.len() + samples.len() <= FALLBACK_MAX {
                    self.turn.native_pcm.extend_from_slice(&samples);
                }
            } else if let Some(live) = &mut self.turn.live {
                live.send_pcm(&samples);
            }
        }
        if was_in_turn
            && !self.cutter.in_turn()
            && !self.turn.ended
            && (self.turn.live.is_some() || !self.turn.native_pcm.is_empty())
        {
            self.new_turn();
        }
    }
    fn transcribe_fallback(&self, pcm: Vec<i16>, idx: usize) {
        let Some(asr) = self.asr.clone() else { return };
        let mut ctx = self.asr_ctx.clone();
        ctx.language = Some(self.language.clone());
        let (done, turn) = (self.done.clone(), self.turn.id);
        tokio::spawn(async move {
            let t0 = Instant::now();
            let text = match asr.transcribe(&wav(&pcm), &ctx).await {
                Ok(v) => ev_str(&v, "text").to_string(),
                Err(e) => {
                    eprintln!("seimei: voice: speech recognition: {e}");
                    String::new()
                }
            };
            let _ = done.send(Done::Text { turn, idx, text, ms: t0.elapsed().as_millis() as u64 });
        });
    }
    fn cut(&mut self, cut: Cut) {
        match cut {
            Cut::Start => {
                if !self.turn.ended {
                    self.new_turn();
                } else {
                    self.turn.ended = false;
                }
                self.turn.paused = false;
                if self.native_audio {
                    if self.turn.native_pcm.is_empty() {
                        self.turn.native_pcm = self.cutter.clause_pcm();
                    }
                } else if self.use_google_live() && self.turn.live.is_none() {
                    let preroll = self.cutter.clause_pcm();
                    self.start_live_turn(&preroll);
                }
            }
            Cut::Pause => {
                self.turn.paused = true;
                let quiet = Duration::from_millis(u64::from(self.cutter.quiet_ms()));
                let end = Instant::now().checked_sub(quiet).unwrap_or_else(Instant::now);
                self.turn.timing = Some(Timing::new(end, self.all_heard().then(Instant::now)));
                self.check_end();
            }
            Cut::Resume => {
                self.turn.paused = false;
                self.turn.timing = None;
            }
            Cut::Clause(pcm, db) => {
                if let Some(user) = self.user_db
                    && db < user - self.s.v.cfg.near_db
                {
                    eprintln!("seimei: voice: a clause at {db:.0} dB, the user at {user:.0} dB: not theirs, dropped");
                    if self.native_audio || self.turn.live.is_some() {
                        if self.turn.db.is_none() {
                            self.turn.far_only = true;
                        }
                    } else {
                        self.turn.clauses.push(Some(String::new()));
                    }
                    self.check_end();
                    self.maybe_send();
                    return;
                }
                self.turn.far_only = false;
                self.turn.db = Some(self.turn.db.map_or(db, |cur| cur.max(db)));
                if self.native_audio {
                    if self.answering.is_some() {
                        self.fold();
                    }
                } else if self.turn.live.is_none() {
                    let idx = self.turn.clauses.len();
                    self.turn.clauses.push(None);
                    self.transcribe_fallback(pcm, idx);
                }
            }
            Cut::End => {
                self.turn.ended = true;
                self.turn.paused = false;
                let heard = self.all_heard();
                let t = self.turn.timing.get_or_insert_with(|| Timing::new(Instant::now(), None));
                if self.turn.live.is_none() && heard {
                    t.text.get_or_insert_with(Instant::now);
                }
                if let Some(live) = &mut self.turn.live {
                    if live.failed {
                        self.trigger_live_fallback();
                    } else {
                        live.finish_audio();
                    }
                }
                self.maybe_send();
            }
        }
    }
    fn trigger_live_fallback(&mut self) {
        let Some(live) = &mut self.turn.live else { return };
        if live.fallback_sent {
            return;
        }
        live.fallback_sent = true;
        if self.asr.as_ref().is_some_and(|a| a.openrouter_enabled()) && !live.fallback_pcm.is_empty() {
            let pcm = std::mem::take(&mut live.fallback_pcm);
            let idx = self.turn.clauses.len();
            self.turn.clauses.push(None);
            self.turn.live = None;
            self.transcribe_fallback(pcm, idx);
        } else {
            live.done = true;
        }
    }
    fn check_live_flush(&mut self) {
        if let Some(live) = &mut self.turn.live
            && !live.done
            && live.flushed_at.is_some_and(|t| t.elapsed() >= LIVE_FLUSH_TIMEOUT)
        {
            live.done = true;
            if let Some(t) = &mut self.turn.timing {
                t.text.get_or_insert_with(Instant::now);
            }
            self.maybe_send();
        }
    }
    fn check_end(&mut self) {
        if !self.turn.paused || self.turn.ended {
            return;
        }
        let cfg = &self.s.v.cfg;
        let ms = if self.native_audio {
            cfg.end_native_ms
        } else {
            let words = if let Some(live) = &self.turn.live {
                live.raw_words()
            } else {
                if !self.all_heard() {
                    return;
                }
                self.words()
            };
            if !words.is_empty() && finished(&words) { cfg.end_finished_ms } else { cfg.end_trailing_ms }
        };
        if self.cutter.quiet_ms() >= ms {
            self.cutter.close();
            self.turn.paused = false;
            self.turn.ended = true;
            if let Some(live) = &mut self.turn.live {
                if live.failed {
                    self.trigger_live_fallback();
                } else {
                    live.finish_audio();
                }
            }
            self.maybe_send();
        } else {
            self.cutter.set_end(ms);
        }
    }
    fn fold(&mut self) {
        let Some(id) = self.answering.take() else { return };
        let heard = self.play.heard.trim().to_string();
        self.mine.remove(&id);
        self.timings.retain(|(t, _)| *t != id);
        self.silence();
        eprintln!("seimei: voice: the user went on before the reply to {id} came: it folds into their next message");
        self.folded = Some(heard);
    }
    fn silence(&mut self) {
        if let Some(p) = &mut self.pending {
            p.done.get_or_insert_with(Instant::now);
        }
        self.play.epoch += 1;
        self.play.queue.clear();
        self.play.rendered.clear();
        self.play.rendering = 0;
        self.play.out_seq = self.play.next_seq;
        for (_, text) in std::mem::take(&mut self.play.ends) {
            self.said(text);
        }
        let had = !self.play.out.is_empty() || self.speaking();
        self.play.out.clear();
        self.clock = Instant::now().checked_sub(TAIL).unwrap_or_else(Instant::now);
        self.play.split = Splitter::new();
        self.play.streamed = false;
        self.play.heard.clear();
        if had {
            self.s.say(json!({"type": "flush"}));
        }
    }
    fn new_turn(&mut self) {
        self.turn = Turn { id: self.turn.id + 1, ..Turn::default() };
        self.refresh();
    }
    fn words(&self) -> String {
        self.turn.clauses.iter().flatten().map(String::as_str).filter(|t| !t.is_empty()).collect::<Vec<_>>().join(" ")
    }
    fn all_heard(&self) -> bool {
        if self.native_audio {
            true
        } else if let Some(live) = &self.turn.live {
            live.done
        } else {
            self.turn.clauses.iter().all(Option::is_some)
        }
    }
    fn finish_turn_context(&mut self) -> Vec<String> {
        if let Some(db) = self.turn.db {
            self.user_levels.push_back(db);
            if self.user_levels.len() > USER_TURNS {
                self.user_levels.pop_front();
            }
            let user = self.user_levels.iter().copied().fold(f64::INFINITY, f64::min);
            self.user_db = Some(user);
            let gate = self.s.v.cfg.floor_db.max(user - self.s.v.cfg.near_db);
            self.cutter.set_gate(Some(gate));
            eprintln!("seimei: voice: turn at {db:.0} dB, the user at {user:.0} dB, voice opens at {gate:.0} dB");
        }
        let mut extra = vec![];
        if let Some(heard) = self.folded.take() {
            let heard = if heard.is_empty() {
                "They heard none of your reply to it.".to_string()
            } else {
                format!("They heard your reply to it up to \"{}\" and no further.", chars(&heard, 300))
            };
            extra.push(format!("[voice call: the user goes on from their last message, which they had not finished: answer both as one request. {heard}]"));
            self.play.cut = None;
        }
        if let Some(cut) = self.play.cut.take() {
            extra.push(format!("[voice call: the user cut your last reply off after \"{}\"]", chars(&cut, 300)));
        }
        extra
    }
    fn discard_turn(&mut self) {
        if let Some(heard) = self.folded.take().filter(|h| !h.is_empty()) {
            self.play.cut = Some(heard);
        }
        self.new_turn();
    }
    fn record_sent(&mut self, id: i64, line: &str, said: &str, t: Option<Timing>, stt: Vec<u64>, words: String) {
        self.mine.insert(id);
        self.answering = Some(id);
        self.s.lines.push(format!("user: {line}"));
        self.s.said("user", said);
        if let Some(mut t) = t {
            t.stt = stt;
            t.words = words;
            t.sent = Some(Instant::now());
            self.timings.push((id, t));
        }
        self.new_turn();
    }
    fn maybe_send(&mut self) {
        if !self.turn.ended || !self.all_heard() {
            return;
        }
        if self.native_audio {
            let pcm = std::mem::take(&mut self.turn.native_pcm);
            let t = self.turn.timing.take();
            if self.turn.far_only || pcm.is_empty() {
                return self.discard_turn();
            }
            let extra = self.finish_turn_context();
            let audio = wav(&pcm);
            let id = self.s.v.dispatcher.send_spoken_audio(&audio, &extra.join("\n"));
            let words = format!("[voice message, {:.1} s]", pcm.len() as f64 / f64::from(RATE));
            self.record_sent(id, "[voice message]", "[voice message]", t, vec![], words);
            return;
        }
        let words = if self.turn.far_only {
            String::new()
        } else if let Some(live) = self.turn.live.take() {
            let raw = live.raw_words();
            let secs = live.audio_bytes as f64 / 32_000.0;
            let ms = live.started.elapsed().as_millis() as u64;
            let out = self.asr.as_ref().expect("asr enabled").finalize_text(
                &raw,
                &live.terms,
                &live.list,
                "",
                &self.asr_ctx,
                &live.model,
                secs,
                ms,
                Value::Null,
                !live.terms.is_empty(),
            );
            self.turn.stt_ms.push(ms);
            ev_str(&out, "text").to_string()
        } else {
            self.words()
        };
        let t = self.turn.timing.take();
        if words.is_empty() || fillers_only(&words) {
            if !words.is_empty() {
                eprintln!("seimei: voice: only fillers, no turn: {words:?}");
            }
            return self.discard_turn();
        }
        let mut extra = self.finish_turn_context();
        let language = language_of(&words, &self.s.v.cfg.additional_languages);
        if let Some(lang) = language
            && lang != self.s.v.cfg.default_language
        {
            extra.insert(0, format!("[voice call: the user spoke {}; answer in it]", language_name(lang)));
        }
        self.language = language.unwrap_or(&self.language).to_string();
        let id = self.s.v.dispatcher.send_spoken(&words, &extra.join("\n"));
        let stt = std::mem::take(&mut self.turn.stt_ms);
        self.record_sent(id, &words, &words, t, stt, chars(&words, 80));
    }
    fn current(&self, turn: u64) -> bool {
        turn == self.turn.id
    }
    fn maybe_fold(&mut self, text: &str) {
        if self.answering.is_some() && !text.is_empty() && !fillers_only(text) {
            self.fold();
        }
    }
    fn finished(&mut self, d: Done) {
        match d {
            Done::Context(asr) => {
                self.asr_ctx = asr;
                self.warm_standby();
            }
            Done::Standby(sb) => {
                self.standby_connecting = false;
                self.standby = Some(*sb);
            }
            Done::StandbyFailed(e) => {
                self.standby_connecting = false;
                eprintln!("seimei: voice: google live standby failed: {e}");
                self.google_rest_until = Some(Instant::now() + Duration::from_secs(30));
            }
            Done::LiveReady { turn, tx, terms, list, model } => {
                if !self.current(turn) {
                    return;
                }
                if let Some(live) = &mut self.turn.live {
                    let buf = std::mem::take(&mut live.buf);
                    if !buf.is_empty() {
                        let _ = tx.send(LiveCmd::Pcm(buf));
                    }
                    if live.flushed_at.is_some() {
                        let _ = tx.send(LiveCmd::End);
                    }
                    live.tx = Some(tx);
                    live.terms = terms;
                    live.list = list;
                    live.model = model;
                }
            }
            Done::LivePartial { turn, text } => {
                if !self.current(turn) {
                    return;
                }
                self.maybe_fold(&text);
                if let Some(live) = &mut self.turn.live {
                    live.partial = text;
                }
                self.check_end();
            }
            Done::LiveFinal { turn, text } => {
                if !self.current(turn) {
                    return;
                }
                self.maybe_fold(&text);
                if let Some(live) = &mut self.turn.live {
                    live.partial.clear();
                    if !text.is_empty() {
                        live.finals.push(text);
                    }
                }
                self.check_end();
            }
            Done::LiveEnd { turn } => {
                if !self.current(turn) {
                    return;
                }
                if let Some(live) = &mut self.turn.live {
                    live.done = true;
                }
                if let Some(t) = &mut self.turn.timing {
                    t.text.get_or_insert_with(Instant::now);
                }
                self.maybe_send();
            }
            Done::LiveError { turn, err } => {
                if !self.current(turn) {
                    return;
                }
                eprintln!("seimei: voice: google live error: {err}");
                self.google_rest_until = Some(Instant::now() + Duration::from_secs(30));
                if let Some(live) = &mut self.turn.live {
                    live.failed = true;
                }
                if self.turn.ended {
                    self.trigger_live_fallback();
                    self.maybe_send();
                }
            }
            Done::Text { turn, idx, text, ms } => {
                if !self.current(turn) || idx >= self.turn.clauses.len() {
                    return;
                }
                self.maybe_fold(&text);
                self.turn.clauses[idx] = Some(text);
                self.turn.stt_ms.push(ms);
                let heard = self.all_heard();
                if let Some(t) = &mut self.turn.timing
                    && heard
                {
                    t.text = Some(Instant::now());
                }
                self.check_end();
                self.maybe_send();
            }
            Done::Audio { epoch, seq, text, pcm, by, ms } => {
                if epoch != self.play.epoch {
                    return;
                }
                self.play.rendering -= 1;
                if pcm.is_empty() {
                    eprintln!("seimei: voice: tts gave nothing for {:?} in {ms} ms", chars(&text, 60));
                }
                self.play.rendered.insert(seq, (text, pcm, by));
                self.render();
            }
        }
    }
    fn speak(&mut self, text: String) {
        if self.s.muted {
            return;
        }
        self.play.queue.push_back(text);
        self.render();
    }
    fn speak_all(&mut self, text: &str) {
        let mut s = Splitter::new();
        let mut pieces = s.push(text);
        pieces.extend(s.end());
        for p in pieces {
            self.speak(p);
        }
    }
    fn render(&mut self) {
        while self.play.rendering < RENDERING
            && let Some(text) = self.play.queue.pop_front()
        {
            let (v, done, epoch, seq, speed) =
                (self.s.v.clone(), self.done.clone(), self.play.epoch, self.play.next_seq, self.s.speed);
            self.play.next_seq += 1;
            self.play.rendering += 1;
            tokio::spawn(async move {
                let t0 = Instant::now();
                let (pcm, by) = v.tts().speak(&text).await.unwrap_or_else(|e| {
                    eprintln!("seimei: voice: tts: {e}");
                    (vec![], By::Google)
                });
                let pcm = super::speech::stretch(&pcm, speed);
                let _ = done.send(Done::Audio { epoch, seq, text, pcm, by, ms: t0.elapsed().as_millis() as u64 });
            });
        }
        while !self.pending.as_ref().is_some_and(|p| self.play.out_seq >= p.mark)
            && let Some((text, pcm, by)) = self.play.rendered.remove(&self.play.out_seq)
        {
            let seq = self.play.out_seq;
            self.play.out_seq += 1;
            if !pcm.is_empty() {
                self.first_sound(by);
                self.saying(&text);
                self.play.heard.push_str(&text);
                self.play.heard.push(' ');
                self.play.out.extend(pcm);
            }
            if let Some(all) = self.play.ends.remove(&seq) {
                self.said(all);
            }
            let at = self.played_at();
            if let Some(p) = &mut self.pending
                && p.done.is_none()
                && seq + 1 >= p.mark
            {
                p.done = Some(at);
            }
        }
        self.send_audio();
    }
    fn saying(&mut self, text: &str) {
        let text = if self.play.live { format!(" {text}") } else { text.to_string() };
        self.play.live = true;
        self.s.say(json!({"type": "saying", "text": text}));
    }
    fn said(&mut self, text: String) {
        self.play.live = false;
        self.s.said("partner", &text);
    }
    fn reply_ended(&mut self, text: String) {
        if self.play.queue.is_empty() && self.play.out_seq == self.play.next_seq {
            self.said(text);
        } else {
            self.play.ends.insert(self.play.next_seq + self.play.queue.len() as u64 - 1, text);
        }
    }
    fn send_audio(&mut self) {
        let now = Instant::now();
        if self.cutter.in_turn() {
            return;
        }
        if self.clock < now && !self.play.out.is_empty() {
            self.clock = now;
        }
        while !self.play.out.is_empty() && self.clock < now + AHEAD {
            let n = CHUNK.min(self.play.out.len());
            let chunk: Vec<u8> = self.play.out.drain(..n).collect();
            self.clock += Duration::from_secs_f64(n as f64 / (2.0 * f64::from(RATE)));
            self.s.audio(chunk);
        }
        let state = if self.play.out.is_empty() && self.clock <= now { "listening" } else { "speaking" };
        if state == "listening" && self.s.said_state == "speaking" && !self.play.heard.is_empty() {
            self.play.heard.clear();
        }
        self.s.state(state);
    }
    fn call_tool(&mut self, ev: &Value) {
        let what = ev_str(ev, "do");
        if what == "unmute" {
            self.pending = None;
            self.set_muted(false, "seimei", true);
            return;
        }
        let act = match what {
            "hang up" => Act::HangUp,
            "mute" if !self.s.muted => Act::Mute(ev["seconds"].as_f64().map(Duration::from_secs_f64)),
            _ => return,
        };
        if let Some(rest) = self.play.split.end() {
            self.speak(rest);
        }
        let mark = self.play.next_seq + self.play.queue.len() as u64;
        let done = (self.play.out_seq >= mark).then(|| self.played_at());
        eprintln!(
            "seimei: voice: seimei asks to {what} after {} more piece(s)",
            mark.saturating_sub(self.play.out_seq)
        );
        self.pending = Some(Pending { act, mark, done, asked: Instant::now() });
    }
    fn played_at(&self) -> Instant {
        self.clock.max(Instant::now()) + Duration::from_secs_f64(self.play.out.len() as f64 / (2.0 * f64::from(RATE)))
    }
    fn act(&mut self) -> bool {
        let now = Instant::now();
        if self.s.muted && self.unmute_at.is_some_and(|t| t <= now) {
            self.set_muted(false, "the timer", true);
        }
        let Some(p) = &self.pending else { return false };
        if !p.done.is_some_and(|t| t + HANG_TAIL <= now) {
            return false;
        }
        let Some(Pending { act, asked, .. }) = self.pending.take() else { return false };
        let ms = asked.elapsed().as_millis();
        match act {
            Act::HangUp => {
                eprintln!("seimei: voice: seimei hangs up, {ms} ms after it asked");
                true
            }
            Act::Mute(secs) => {
                self.set_muted(true, "seimei", true);
                self.unmute_at = secs.map(|s| now + s);
                eprintln!("seimei: voice: the mute went out {ms} ms after seimei asked");
                false
            }
        }
    }
    fn set_muted(&mut self, on: bool, by: &str, notify: bool) {
        if !notify && on && self.pending.as_ref().is_some_and(|p| matches!(p.act, Act::Mute(_))) {
            self.pending = None;
        }
        self.unmute_at = None;
        if self.s.muted == on {
            return;
        }
        if on {
            self.silence();
        }
        self.s.set_muted(on, by, notify);
        if notify {
            self.play.out.extend(tone(on));
            self.send_audio();
        }
    }
    fn barge(&mut self) {
        let heard = self.play.heard.trim().to_string();
        if !self.s.barge(self.speaking(), "seimei") {
            return;
        }
        self.silence();
        if !heard.is_empty() {
            self.s.lines.push(format!("(the user cut seimei off after: {heard})"));
        }
        self.play.heard = heard.clone();
        if self.answering.is_some() {
            self.fold();
        } else if !heard.is_empty() {
            self.play.cut = Some(heard);
        }
        self.play.heard.clear();
        for cut in self.cutter.barge() {
            self.cut(cut);
        }
    }
    fn event(&mut self, ev: &Value) {
        let re = ev["re"].as_i64().is_some_and(|r| self.mine.contains(&r));
        match ev_str(ev, "type") {
            "user" if ev["voice"] != true && ev.get("thread").is_none() && self.s.muted => {
                self.set_muted(false, "a typed message", true)
            }
            "call" => self.call_tool(ev),
            "delta" if re && ev["lane"] == "c" => {
                if let Some((_, t)) = self.timings.iter_mut().find(|(id, _)| Some(*id) == ev["re"].as_i64()) {
                    t.delta.get_or_insert_with(Instant::now);
                }
                self.play.streamed = true;
                for piece in self.play.split.push(ev["text"].as_str().unwrap_or("")) {
                    self.speak(piece);
                }
            }
            "assistant" if is_chat_lane(ev) => {
                let text = ev_str(ev, "text");
                let from_event = ev.get("from").is_some_and(|f| !f.is_null());
                if re {
                    if self.answering == ev["re"].as_i64() {
                        self.answering = None;
                    }
                    if self.play.streamed {
                        if let Some(rest) = self.play.split.end() {
                            self.speak(rest);
                        }
                    } else {
                        self.speak_all(text);
                    }
                    (self.play.streamed, self.play.split) = (false, Splitter::new());
                } else if from_event && !text.is_empty() {
                    self.speak_all(text);
                }
                if !text.is_empty() && (re || from_event) {
                    self.s.lines.push(format!("seimei: {text}"));
                    self.reply_ended(text.into());
                }
            }
            _ => {}
        }
    }
    fn first_sound(&mut self, by: By) {
        let Some(i) = self.timings.iter().position(|(_, t)| t.delta.is_some()) else { return };
        let (_, t) = self.timings.remove(i);
        let ms = |v: &[u64]| v.iter().map(u64::to_string).collect::<Vec<_>>().join(", ");
        eprintln!(
            "seimei: voice: direct turn: from the end of speech: text {}, sent {}, first delta {}, first reply sound {} by {}; stt ms [{}], after {:?}",
            secs(t.end, t.text),
            secs(t.end, t.sent),
            secs(t.end, t.delta),
            secs(t.end, Some(Instant::now())),
            by.name(),
            ms(&t.stt),
            t.words
        );
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn finished_or_trailing() {
        for w in ["Is the build done?", "Okay, thanks.", "Да, давай.", "That's what it's for.", "Check the board!"]
        {
            assert!(finished(w), "{w}");
        }
        for w in [
            "I'm not fully sure if it would handle things like",
            "how do you handle stuff like pauses,",
            "so the build is, um.",
            "and then...",
            "Wait, and.",
            "ну типа",
            "Я думаю, что…",
        ] {
            assert!(!finished(w), "{w}");
        }
    }
    #[test]
    fn fillers_alone() {
        assert!(fillers_only("Mm. Mm.") && fillers_only("Um, uh.") && fillers_only("Эм."));
        assert!(!fillers_only("Mm. Mm. Yeah.") && !fillers_only("In the") && !fillers_only(""));
    }
    #[test]
    fn language_by_script() {
        let ru = vec!["ru".to_string()];
        assert_eq!(language_of("Что там с билдом?", &ru), Some("ru"));
        assert_eq!(language_of("Okay, сделай это.", &ru), Some("ru"));
        assert_eq!(language_of("Is the yah run done?", &ru), Some("en"));
        assert_eq!(language_of("Да", &[]), Some("ru"));
        assert_eq!(language_of("3.5", &ru), None);
    }
}
