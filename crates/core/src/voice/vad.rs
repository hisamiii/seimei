pub const FRAME: usize = 320;
const FRAME_MS: u32 = 20;
const CLAUSE_MS: u32 = 140;
const PAUSE_MS: u32 = 200;
const SMOOTH_MS: u32 = 100;
const END_MS: u32 = 2500;
const MAX_CLAUSE_MS: u32 = 15_000;
const MIN_VOICE_MS: u32 = 300;
const PREROLL_MS: u32 = 500;
const MARGIN_DB: f64 = 8.0;
const HOLD_DB: f64 = 6.0;
const MIN_DB: f64 = -62.0;
const WARMUP_MS: u32 = 400;
const ONSET_MS: u32 = 60;
fn frames(ms: u32) -> usize {
    (ms / FRAME_MS) as usize
}
pub fn frame_db(f: &[i16]) -> f64 {
    let s: f64 = f.iter().map(|x| (f64::from(*x) / 32768.0).powi(2)).sum();
    let rms = if f.is_empty() { 0.0 } else { (s / f.len() as f64).sqrt() };
    20.0 * rms.max(1.0 / 32768.0).log10()
}
#[derive(Default)]
pub struct Vad {
    n: usize,
    powers: Vec<f64>,
    history: std::collections::VecDeque<f64>,
    pub level: f64,
    pub gate: Option<f64>,
}
impl Vad {
    pub fn voice(&mut self, f: &[i16], held: bool) -> bool {
        self.n += 1;
        let db = frame_db(f);
        if self.n <= frames(WARMUP_MS) {
            return false;
        }
        self.powers.push(10f64.powf(db / 10.0));
        if self.powers.len() > 5 {
            self.powers.remove(0);
        }
        let level = 10.0 * (self.powers.iter().sum::<f64>() / self.powers.len() as f64).log10();
        self.level = level;
        if db > -85.0 {
            self.history.push_back(level);
            if self.history.len() > frames(10_000) {
                self.history.pop_front();
            }
        }
        let noise = if self.history.len() < 10 {
            -60.0
        } else {
            let mut h: Vec<f64> = self.history.iter().copied().collect();
            h.sort_by(f64::total_cmp);
            h[h.len() / 20]
        };
        let margin = MARGIN_DB - if held { HOLD_DB } else { 0.0 };
        let gate = self.gate.map_or(MIN_DB, |g| g - if held { HOLD_DB } else { 0.0 });
        level > (noise + margin).max(MIN_DB).max(gate)
    }
}
#[derive(Debug, PartialEq)]
pub enum Cut {
    Start,
    Clause(Vec<i16>, f64),
    Pause,
    Resume,
    End,
}
#[derive(Default)]
pub struct Cutter {
    vad: Vad,
    pre: std::collections::VecDeque<Vec<i16>>,
    clause: Vec<Vec<i16>>,
    speaking: bool,
    onset: usize,
    quiet: usize,
    voiced: usize,
    sent: bool,
    paused: bool,
    end: usize,
    levels: Vec<f64>,
    rest: Vec<i16>,
}
impl Cutter {
    pub fn in_turn(&self) -> bool {
        self.speaking
    }
    pub fn clause_pcm(&self) -> Vec<i16> {
        self.clause.concat()
    }
    pub fn set_end(&mut self, ms: u32) {
        self.end = frames(ms.saturating_sub(SMOOTH_MS)).max(frames(PAUSE_MS) + 1);
    }
    pub fn set_gate(&mut self, db: Option<f64>) {
        self.vad.gate = db;
    }
    pub fn quiet_ms(&self) -> u32 {
        if self.speaking { self.quiet as u32 * FRAME_MS + SMOOTH_MS } else { 0 }
    }
    fn end_frames(&self) -> usize {
        if self.end == 0 { frames(END_MS - SMOOTH_MS) } else { self.end }
    }
    fn drain_frames(&mut self, pcm: &[i16], mut on_frame: impl FnMut(&mut Self, &[i16])) {
        self.rest.extend_from_slice(pcm);
        let rest = std::mem::take(&mut self.rest);
        let (frames, tail) = rest.as_chunks::<FRAME>();
        for f in frames {
            on_frame(self, f);
        }
        self.rest = tail.to_vec();
    }
    fn begin_turn(&mut self, clause: Vec<Vec<i16>>, voiced: usize) {
        self.speaking = true;
        self.clause = clause;
        self.levels.clear();
        self.voiced = voiced;
        self.quiet = 0;
        self.sent = false;
        self.paused = false;
        self.end = 0;
    }
    pub fn push(&mut self, pcm: &[i16]) -> Vec<Cut> {
        let mut out = vec![];
        self.drain_frames(pcm, |s, f| s.frame(f, &mut out));
        out
    }
    fn frame(&mut self, f: &[i16], out: &mut Vec<Cut>) {
        let v = self.vad.voice(f, self.speaking);
        if !self.speaking {
            self.pre.push_back(f.to_vec());
            if self.pre.len() > frames(PREROLL_MS) {
                self.pre.pop_front();
            }
            self.onset = if v { self.onset + 1 } else { 0 };
            if self.onset >= frames(ONSET_MS) {
                let clause = self.pre.drain(..).collect();
                self.begin_turn(clause, self.onset);
                out.push(Cut::Start);
            }
            return;
        }
        if v && self.sent {
            let keep = self.quiet.min(frames(PREROLL_MS)) + 1;
            self.clause = self.clause.split_off(self.clause.len().saturating_sub(keep - 1));
            self.sent = false;
            self.levels.clear();
        }
        if v && self.paused {
            self.paused = false;
            self.end = 0;
            out.push(Cut::Resume);
        }
        self.clause.push(f.to_vec());
        if v {
            self.voiced += 1;
            self.quiet = 0;
            self.levels.push(self.vad.level);
        } else {
            self.quiet += 1;
        }
        let enough = self.voiced >= frames(MIN_VOICE_MS);
        let long = self.clause.len() >= frames(MAX_CLAUSE_MS);
        if !self.sent && ((self.quiet == frames(CLAUSE_MS) && enough) || long) {
            out.push(Cut::Clause(self.clause.concat(), self.level()));
            self.sent = true;
            if long {
                self.clause.clear();
            }
        }
        if self.quiet == frames(PAUSE_MS) && enough {
            self.paused = true;
            out.push(Cut::Pause);
        }
        if self.quiet >= self.end_frames() {
            if enough {
                out.push(Cut::End);
            }
            self.close();
        }
    }
    fn level(&self) -> f64 {
        let mut l = self.levels.clone();
        if l.is_empty() {
            return self.vad.level;
        }
        l.sort_by(f64::total_cmp);
        l[l.len() * 4 / 5]
    }
    pub fn close(&mut self) {
        self.speaking = false;
        self.paused = false;
        self.end = 0;
        self.clause.clear();
        self.onset = 0;
        self.voiced = 0;
    }
    pub fn hold(&mut self, pcm: &[i16]) {
        self.drain_frames(pcm, |s, f| {
            s.pre.push_back(f.to_vec());
            if s.pre.len() > frames(PREROLL_MS) {
                s.pre.pop_front();
            }
        });
    }
    pub fn barge(&mut self) -> Vec<Cut> {
        if self.speaking {
            return vec![];
        }
        let clause = self.pre.drain(..).collect();
        self.begin_turn(clause, frames(ONSET_MS));
        vec![Cut::Start]
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    fn tone(ms: u32, amp: f64) -> Vec<i16> {
        (0..(ms * 16) as usize).map(|i| (amp * 32767.0 * (i as f64 * 0.12).sin()) as i16).collect()
    }
    fn run(c: &mut Cutter, parts: &[(u32, f64)]) -> Vec<String> {
        let mut out = vec![];
        for (ms, amp) in parts {
            for cut in c.push(&tone(*ms, *amp)) {
                out.push(match cut {
                    Cut::Start => "start".to_string(),
                    Cut::Clause(p, _) => format!("clause {}", p.len() / 16),
                    Cut::Pause => "pause".to_string(),
                    Cut::Resume => "resume".to_string(),
                    Cut::End => "end".to_string(),
                });
            }
        }
        out
    }
    #[test]
    fn clauses_and_turns() {
        let mut c = Cutter::default();
        let got = run(&mut c, &[(1000, 0.002), (800, 0.3), (260, 0.002), (600, 0.3), (2600, 0.002)]);
        assert_eq!(got.iter().filter(|s| *s == "start").count(), 1, "{got:?}");
        assert_eq!(got.iter().filter(|s| s.starts_with("clause")).count(), 2, "{got:?}");
        assert_eq!(got.last().unwrap(), "end");
        assert!(!c.in_turn());
    }
    #[test]
    fn a_pause_then_more_speech_is_one_turn() {
        let mut c = Cutter::default();
        let got = run(&mut c, &[(1000, 0.002), (800, 0.3), (1500, 0.002), (600, 0.3), (1500, 0.002)]);
        let marks: Vec<&str> = got.iter().map(String::as_str).filter(|s| !s.starts_with("clause")).collect();
        assert_eq!(marks, ["start", "pause", "resume", "pause"], "{got:?}");
        assert!(c.in_turn());
        assert_eq!(run(&mut c, &[(1100, 0.002)]), ["end"]);
        assert!(!c.in_turn());
    }
    #[test]
    fn a_finished_turn_ends_early() {
        let mut c = Cutter::default();
        let got = run(&mut c, &[(1000, 0.002), (800, 0.3), (600, 0.002)]);
        assert!(got.contains(&"pause".to_string()) && !got.contains(&"end".to_string()), "{got:?}");
        assert!((560..=700).contains(&c.quiet_ms()), "{}", c.quiet_ms());
        c.set_end(400);
        assert_eq!(run(&mut c, &[(20, 0.002)]), ["end"]);
    }
    #[test]
    fn a_quiet_voice_under_the_gate_is_no_turn() {
        let mut c = Cutter::default();
        c.set_gate(Some(-30.0));
        assert_eq!(run(&mut c, &[(1000, 0.002), (800, 0.022), (600, 0.002)]), Vec::<String>::new());
        let mut levels = vec![];
        for cut in c.push(&tone(800, 0.3)).into_iter().chain(c.push(&tone(600, 0.002))) {
            if let Cut::Clause(_, db) = cut {
                levels.push(db);
            }
        }
        assert!(levels.len() == 1 && (-17.0..-10.0).contains(&levels[0]), "{levels:?}");
    }
    #[test]
    fn a_cough_is_no_turn() {
        let mut c = Cutter::default();
        assert_eq!(run(&mut c, &[(1000, 0.002), (120, 0.3), (600, 0.002)]), ["start"]);
    }
    #[test]
    fn a_mid_sentence_pause_does_not_prematurely_end_turn() {
        let cfg = super::super::Config::from_toml(None);
        assert!(cfg.end_finished_ms >= 1000 && cfg.end_native_ms >= 1200);
        let mut c = Cutter::default();
        let got = run(&mut c, &[(1000, 0.002), (800, 0.3), (400, 0.002)]);
        assert!(got.contains(&"pause".to_string()) && !got.contains(&"end".to_string()), "{got:?}");
        c.set_end(cfg.end_finished_ms);
        let mid = run(&mut c, &[(500, 0.002), (500, 0.3)]);
        assert!(!mid.contains(&"end".to_string()) && mid.contains(&"resume".to_string()), "{mid:?}");
        assert!(c.in_turn());
        let tail = run(&mut c, &[(400, 0.002)]);
        assert!(tail.contains(&"pause".to_string()) && !tail.contains(&"end".to_string()), "{tail:?}");
        c.set_end(cfg.end_finished_ms);
        let done = run(&mut c, &[(cfg.end_finished_ms, 0.002)]);
        assert!(done.contains(&"end".to_string()), "{done:?}");
        assert!(!c.in_turn());
    }
    #[test]
    fn a_clause_keeps_its_preroll() {
        let mut c = Cutter::default();
        let got = run(&mut c, &[(1000, 0.002), (500, 0.3), (400, 0.002)]);
        let ms: u32 = got[1].trim_start_matches("clause ").parse().unwrap();
        assert!((700..=1300).contains(&ms), "{got:?}");
    }
}
