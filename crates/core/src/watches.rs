//! Watch rules the dispatcher registers: triggers, timers, detached commands, and panel projection.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

use crate::archive::ENDED;
use crate::boot::{BOOT_ID, boot_id};
use crate::events::EventLog;
use crate::plugins::{Panel, PanelAction, PanelItem, PanelSection, Plugins};
use crate::procfs;
use crate::push::Push;
use crate::util::{
    DirBuilderExt, OpenOptionsExt, as_text, chars, hex, local_time, now, random_bytes, save_json, truthy,
};

pub const TRIGGERS: [(&str, &str); 11] = [
    ("shikigami_done", "a shikigami (target: its name, or * for any) finishes its task"),
    ("shikigami_failed", "a shikigami fails"),
    ("shikigami_asks", "a shikigami asks a question"),
    ("shikigami_ends", "a shikigami ends in any way: done, failed, stopped, interrupted"),
    (
        "shikigami_all_done",
        "every shikigami in target (names or ids, comma-separated) has ended in any way, counting those that ended before the rule, and it fires once",
    ),
    ("session_asks", "one of the user's sessions (target: its name, or *) asks a question or waits on a prompt"),
    ("session_idle", "a session finishes its turn (busy -> idle)"),
    (
        "command_exits",
        "seimei runs target as a shell command, niced and apart from every session, and wakes you with its exit code and last lines when it ends (remove stops it)",
    ),
    (
        "time",
        "wakes you at target (HH:MM, YYYY-MM-DD HH:MM, or a delay like 30m or 2h), and again each every when given",
    ),
    (
        "after_reboot",
        "wakes you after the machine reboots, with what ran before (session and message: resume a session of the user's they approved the reboot for)",
    ),
    (
        "after_restart",
        "wakes you after seimei restarts (including after a deploy, once deploy.sh finishes verifying), with your note",
    ),
];
pub const WAKES: [&str; 5] = ["command_exits", "time", "after_reboot", "after_restart", "shikigami_all_done"];
const RUN: &str = "sh -c \"$1\"; echo $? > \"$2\"";
const KEEP_OUTPUT: f64 = 7.0 * 86400.0;
const LATE: f64 = 120.0;
pub const DEFAULT_HOURS: f64 = 24.0;
pub const MAX_HOURS: f64 = 7.0 * 24.0;
const TICK: Duration = Duration::from_secs(15);
const BUNDLE_ONE_MAX: usize = 600;
const BUNDLE_TOTAL_MAX: usize = 4000;
const BUNDLE_GRACE: f64 = 30.0;
pub const AFTER_RESTART_FILE: &str = "after_restart";

pub type Line = Box<dyn Fn(&str) + Send + Sync>;
pub type WorkerState = Box<dyn Fn(&str) -> Option<String> + Send + Sync>;
pub type WorkerReport = Box<dyn Fn(&str) -> Option<String> + Send + Sync>;

fn worker_done(state: &str) -> bool {
    ENDED.contains(&state) || state == "released"
}

pub fn save_after_restart_note(state: &Path, note: &str) -> std::io::Result<bool> {
    let (path, tr) = (state.join(AFTER_RESTART_FILE), note.trim());
    if tr.is_empty() {
        return match std::fs::remove_file(&path) {
            Ok(()) => Ok(false),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
            Err(e) => Err(e),
        };
    }
    crate::util::write_file(&path, format!("{}\n", chars(tr, 2000)).as_bytes())?;
    Ok(true)
}

pub fn take_after_restart_note(state: &Path) -> Option<String> {
    static CLAIMS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let claim = state.join(format!(
        "{AFTER_RESTART_FILE}.taking.{}.{}",
        std::process::id(),
        CLAIMS.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
    ));
    std::fs::rename(state.join(AFTER_RESTART_FILE), &claim).ok()?;
    let text = std::fs::read_to_string(&claim).unwrap_or_default();
    let _ = std::fs::remove_file(&claim);
    let tr = text.trim();
    (!tr.is_empty()).then(|| tr.into())
}

pub fn mins(s: f64) -> String {
    let s = s as i64;
    if s < 60 {
        format!("{s}s")
    } else if s < 3600 {
        format!("{} min", s.div_euclid(60))
    } else {
        format!("{} h {} min", s.div_euclid(3600), s.rem_euclid(3600) / 60)
    }
}

#[derive(Default)]
pub struct NewRule {
    pub trigger: String,
    pub target: String,
    pub title: String,
    pub body: String,
    pub level: String,
    pub key: Value,
    pub reply: bool,
    pub hours: f64,
    pub repeat: bool,
    pub note: String,
    pub every: String,
    pub session: Value,
    pub by: String,
    pub shikigami: Vec<(String, String, String)>,
    pub bundle: bool,
}

#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(default)]
struct ShikigamiRef {
    id: String,
    name: String,
    state: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    summary: Option<String>,
}

#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(default)]
struct Rule {
    id: String,
    trigger: String,
    target: String,
    title: String,
    body: String,
    level: String,
    key: Value,
    reply: bool,
    repeat: bool,
    created: f64,
    expires: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    note: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    due: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    every: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    by: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    session: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pid: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    start: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    boot: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    out: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    exit: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    started: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    shikigami: Option<Vec<ShikigamiRef>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    bundle: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    fired: Option<bool>,
    #[serde(flatten)]
    extra: Map<String, Value>,
}

impl Rule {
    fn to_value(&self) -> Value {
        serde_json::to_value(self).unwrap_or(Value::Null)
    }
    fn note_str(&self) -> &str {
        self.note.as_deref().unwrap_or("")
    }
    fn is_bundled(&self) -> bool {
        self.bundle == Some(true)
    }
    fn is_running(&self) -> bool {
        static THIS_BOOT: OnceLock<String> = OnceLock::new();
        let boot = THIS_BOOT.get_or_init(|| boot_id(Path::new(BOOT_ID)));
        let pid = self.pid.unwrap_or(0) as i64;
        pid > 0
            && self.boot.as_deref() == Some(boot.as_str())
            && procfs::stat(pid).is_some_and(|s| self.start.as_deref() == Some(s.start.to_string().as_str()))
    }
    fn wake_text(&self, at: f64) -> String {
        let by = self.by.as_deref().filter(|b| !b.is_empty()).map(|b| format!(" from {b}")).unwrap_or_default();
        let exp = || mins(self.expires.unwrap_or(0.0) - at);
        let mut line = match self.trigger.as_str() {
            "command_exits" => format!(
                "{}: command_exits `{}`, running for {} (output in {})",
                self.id,
                chars(&self.target, 200),
                mins(at - self.started.unwrap_or(at)),
                self.out.as_deref().unwrap_or("")
            ),
            "shikigami_all_done" => {
                let left: Vec<String> = self
                    .shikigami
                    .iter()
                    .flatten()
                    .filter(|w| !worker_done(&w.state))
                    .map(|w| format!("{} ({})", w.name, w.state))
                    .collect();
                format!(
                    "{}: shikigami_all_done {}, waiting on {}{}, expires in {}",
                    self.id,
                    self.target,
                    left.join(", "),
                    if self.is_bundled() { ", bundled" } else { "" },
                    exp()
                )
            }
            "time" => format!(
                "{}: time {}, next {}{}",
                self.id,
                self.target,
                local_time(self.due.unwrap_or(0.0), "%a %Y-%m-%d %H:%M"),
                self.every.map(|e| format!(", then every {}", mins(e))).unwrap_or_default()
            ),
            "after_restart" => format!("{}: after_restart{by}, expires in {}", self.id, exp()),
            _ => {
                let mut l = format!("{}: after_reboot{by}", self.id);
                if let Some(s) = self.session.as_ref().and_then(Value::as_object) {
                    l += &format!(", resumes the user's session \"{}\"", as_text(&s["name"]));
                    let msg = s.get("message").map(as_text).unwrap_or_default();
                    if !msg.is_empty() {
                        l += &format!(" with \"{}\"", chars(&msg, 200));
                    }
                }
                l + &format!(", expires in {}", exp())
            }
        };
        if !self.note_str().is_empty() {
            line += &format!("; note: {}", chars(self.note_str(), 200));
        }
        if !self.title.is_empty() {
            line += &format!("; pings \"{}\"", self.title);
        }
        line
    }
}

pub fn span_secs(text: &str) -> Option<f64> {
    let (mut total, mut num, mut units) = (0.0, String::new(), 0);
    for c in text.chars().filter(|c| !c.is_whitespace()) {
        if c.is_ascii_digit() || c == '.' {
            num.push(c);
            continue;
        }
        let unit = match c {
            's' => 1.0,
            'm' => 60.0,
            'h' => 3600.0,
            'd' => 86400.0,
            'w' => 7.0 * 86400.0,
            _ => return None,
        };
        total += num.parse::<f64>().ok()? * unit;
        num.clear();
        units += 1;
    }
    (units > 0 && num.is_empty() && total > 0.0).then_some(total)
}

pub fn when(text: &str, at: f64) -> Result<f64, String> {
    use chrono::{Days, Local, NaiveDateTime, NaiveTime, TimeZone};
    let t = text.trim();
    if let Some(s) = span_secs(t.strip_prefix("in ").or_else(|| t.strip_prefix('+')).unwrap_or(t)) {
        return Ok(at + s);
    }
    let local = |n: NaiveDateTime| Local.from_local_datetime(&n).earliest().map(|d| d.timestamp() as f64);
    for f in ["%Y-%m-%d %H:%M", "%Y-%m-%dT%H:%M", "%Y-%m-%d %H:%M:%S", "%Y-%m-%dT%H:%M:%S"] {
        if let Ok(n) = NaiveDateTime::parse_from_str(t, f) {
            return local(n).filter(|d| *d > at).ok_or_else(|| format!("{t} is not in the future"));
        }
    }
    if let Ok(hm) = NaiveTime::parse_from_str(t, "%H:%M") {
        let today = Local.timestamp_opt(at as i64, 0).single().ok_or("no local time now")?.date_naive();
        let next = |d: chrono::NaiveDate| local(d.and_time(hm));
        return next(today)
            .filter(|d| *d > at)
            .or_else(|| next(today.checked_add_days(Days::new(1))?))
            .ok_or_else(|| format!("{t} does not exist in the local time zone"));
    }
    Err(format!("the time is HH:MM, YYYY-MM-DD HH:MM or a delay like 30m, 2h or 1d, not \"{t}\""))
}

fn tail(path: &Path) -> String {
    let text = String::from_utf8_lossy(&crate::util::read_tail(path, 8000).unwrap_or_default()).into_owned();
    let lines: Vec<&str> = text.trim_end().lines().collect();
    let last = lines[lines.len().saturating_sub(20)..].join("\n");
    last.chars().skip(last.chars().count().saturating_sub(2000)).collect()
}

struct Row {
    id: String,
    group: &'static str,
    title: String,
    sub: String,
    at: Value,
    every: Value,
    running: bool,
}

pub struct Watches {
    path: PathBuf,
    push: Arc<Push>,
    tell: Line,
    rules: Mutex<Vec<Rule>>,
    workers: Mutex<HashMap<String, String>>,
    sessions: Mutex<HashMap<String, (String, String)>>,
    pub plugins: OnceLock<Arc<Plugins>>,
    pub wake: OnceLock<Line>,
    pub detach: OnceLock<Vec<String>>,
    pub worker_state: OnceLock<WorkerState>,
    pub worker_report: OnceLock<WorkerReport>,
    recently_bundled: Mutex<HashMap<String, f64>>,
    pub on_change: OnceLock<Box<dyn Fn() + Send + Sync>>,
    ended: Arc<tokio::sync::Notify>,
}

impl Watches {
    pub fn new(path: &Path, push: Arc<Push>, tell: Line) -> Watches {
        let rules = std::fs::File::open(path)
            .ok()
            .and_then(|f| serde_json::from_reader(std::io::BufReader::new(f)).ok())
            .unwrap_or_default();
        Watches {
            path: path.into(),
            push,
            tell,
            rules: Mutex::new(rules),
            workers: Mutex::default(),
            sessions: Mutex::default(),
            plugins: OnceLock::new(),
            wake: OnceLock::new(),
            detach: OnceLock::new(),
            worker_state: OnceLock::new(),
            worker_report: OnceLock::new(),
            recently_bundled: Mutex::default(),
            on_change: OnceLock::new(),
            ended: Arc::default(),
        }
    }

    fn dir(&self) -> PathBuf {
        self.path.with_file_name("watch")
    }
    fn snapshot(&self) -> Vec<Rule> {
        self.rules.lock().unwrap().clone()
    }
    pub fn rules(&self) -> Vec<Value> {
        self.rules.lock().unwrap().iter().map(Rule::to_value).collect()
    }
    pub fn tick(&self) {
        self.tick_at(now());
    }
    pub fn take_after_reboot(&self) -> Vec<Value> {
        self.drain_where(|r| r.trigger == "after_reboot").iter().map(Rule::to_value).collect()
    }
    pub fn wake_line(r: &Value, at: f64) -> String {
        serde_json::from_value::<Rule>(r.clone()).unwrap_or_default().wake_text(at)
    }

    fn mutate<R>(&self, f: impl FnOnce(&mut Vec<Rule>) -> (bool, R)) -> R {
        let (dirty, out) = {
            let mut rules = self.rules.lock().unwrap();
            let (d, r) = f(&mut rules);
            if d {
                save_json(&self.path, &*rules);
            }
            (d, r)
        };
        if dirty && let Some(cb) = self.on_change.get() {
            cb();
        }
        out
    }

    fn take(&self, id: &str) -> bool {
        self.mutate(|rules| {
            let n = rules.len();
            rules.retain(|r| r.id != id);
            let rm = rules.len() < n;
            (rm, rm)
        })
    }

    fn drain_where(&self, pred: impl Fn(&Rule) -> bool) -> Vec<Rule> {
        self.mutate(|rules| {
            let (taken, kept): (Vec<_>, Vec<_>) = rules.drain(..).partition(&pred);
            *rules = kept;
            (!taken.is_empty(), taken)
        })
    }

    pub fn triggers(&self) -> Vec<(&'static str, &'static str)> {
        let mut all = TRIGGERS.to_vec();
        all.extend(self.plugins.get().map(|p| p.triggers()).unwrap_or_default());
        all
    }

    pub fn add(&self, r: NewRule) -> Result<Value, String> {
        let triggers = self.triggers();
        if !triggers.iter().any(|(t, _)| *t == r.trigger) {
            return Err(format!(
                "unknown trigger \"{}\"; one of {}",
                r.trigger,
                triggers.iter().map(|(t, _)| *t).collect::<Vec<_>>().join(", ")
            ));
        }
        let (target, at) = (r.target.trim(), now());
        let norm = if target.is_empty() { "*" } else { target };
        if let Some(p) = self.plugins.get() {
            p.check_trigger(&r.trigger, norm)?;
        }
        let hours = if r.hours == 0.0 || r.hours.is_nan() { DEFAULT_HOURS } else { r.hours };
        let id = format!("w{}", &hex(&random_bytes(3))[..5]);
        let wakes = WAKES.contains(&r.trigger.as_str());
        let mut rule = Rule {
            id: id.clone(),
            trigger: r.trigger.clone(),
            target: norm.into(),
            title: chars(&r.title, 120),
            body: chars(&r.body, 600),
            level: r.level,
            key: r.key,
            reply: r.reply,
            repeat: if wakes { false } else { r.repeat },
            created: at,
            expires: Some(at + 3600.0 * hours.clamp(0.05, MAX_HOURS)),
            note: wakes.then(|| chars(&r.note, 2000)),
            ..Rule::default()
        };
        match r.trigger.as_str() {
            "command_exits" => {
                if target.is_empty() || target == "*" {
                    return Err("command_exits runs its target: give the shell command there".into());
                }
                rule.expires = None;
                self.start_cmd(&mut rule, target)?;
            }
            "time" => {
                rule.due = Some(when(target, at)?);
                rule.expires = None;
                if !r.every.trim().is_empty() {
                    let every = span_secs(&r.every)
                        .filter(|s| *s >= 60.0)
                        .ok_or_else(|| format!("every is a repeat of 1m or more, like 1d, not \"{}\"", r.every))?;
                    rule.every = Some(every);
                    rule.repeat = true;
                }
            }
            "after_reboot" => {
                if r.note.trim().is_empty() && r.session.is_null() {
                    return Err("after_reboot needs a note, or a session to resume".into());
                }
                rule.by = Some(r.by);
                rule.session = Some(r.session);
            }
            "after_restart" => {
                if r.note.trim().is_empty() && r.title.trim().is_empty() {
                    return Err("after_restart needs a note for you, or a title to ping the user".into());
                }
                rule.by = Some(r.by);
            }
            "shikigami_all_done" => {
                if r.shikigami.is_empty() {
                    return Err(
                        "shikigami_all_done waits on named shikigami: give their names or ids in target, comma-separated"
                            .into(),
                    );
                }
                if r.note.trim().is_empty() && r.title.trim().is_empty() {
                    return Err("shikigami_all_done needs a note for you, or a title to ping the user".into());
                }
                rule.target = r.shikigami.iter().map(|(_, n, _)| n.as_str()).collect::<Vec<_>>().join(",");
                rule.shikigami = Some(
                    r.shikigami
                        .into_iter()
                        .map(|(id, name, state)| ShikigamiRef { id, name, state, summary: None })
                        .collect(),
                );
                if r.bundle {
                    rule.bundle = Some(true);
                }
            }
            _ => {}
        }
        self.mutate(|rules| {
            rules.push(rule.clone());
            (true, ())
        });
        if r.trigger == "shikigami_all_done"
            && let Some(r2) = self.refresh_all_done(&[], Some(&id)).into_iter().next()
        {
            rule.shikigami = r2.shikigami.clone();
            if self.all_ended(&r2) {
                rule.fired = Some(true);
            }
        }
        Ok(rule.to_value())
    }

    pub fn bundles_worker(&self, worker_id: &str) -> bool {
        if self.rules.lock().unwrap().iter().any(|r| {
            r.trigger == "shikigami_all_done"
                && r.is_bundled()
                && r.shikigami.iter().flatten().any(|w| w.id == worker_id)
        }) {
            return true;
        }
        let at = now();
        let mut recent = self.recently_bundled.lock().unwrap();
        recent.retain(|_, t| at - *t <= BUNDLE_GRACE);
        recent.remove(worker_id).is_some()
    }

    fn bundled_reports(&self, them: &[ShikigamiRef]) -> String {
        let (mut lines, mut total) = (vec![], 0usize);
        for w in them {
            let raw = self
                .worker_report
                .get()
                .and_then(|l| l(&w.id))
                .or_else(|| w.summary.clone().filter(|s| !s.trim().is_empty()))
                .unwrap_or_default();
            let flat = raw.trim();
            let line = if flat.is_empty() {
                format!("- {} ({}): (no report)", w.name, w.state)
            } else if flat.chars().count() > BUNDLE_ONE_MAX {
                format!("- {} ({}): {}...", w.name, w.state, chars(flat, BUNDLE_ONE_MAX).trim_end())
            } else {
                format!("- {} ({}): {flat}", w.name, w.state)
            };
            let len = line.chars().count();
            if !lines.is_empty() && total + len + 1 > BUNDLE_TOTAL_MAX {
                lines.push(format!("... (+{} more; use peek for full reports)", them.len() - lines.len()));
                break;
            }
            total += len + 1;
            lines.push(line);
        }
        if lines.is_empty() { String::new() } else { format!("\nReports:\n{}", lines.join("\n")) }
    }

    fn all_ended(&self, r: &Rule) -> bool {
        let them = r.shikigami.as_deref().unwrap_or(&[]);
        if !them.iter().all(|w| worker_done(&w.state)) {
            return false;
        }
        if r.is_bundled() {
            let at = now();
            let mut recent = self.recently_bundled.lock().unwrap();
            recent.retain(|_, t| at - *t <= BUNDLE_GRACE);
            for w in them {
                if !w.id.is_empty() {
                    recent.insert(w.id.clone(), at);
                }
            }
        }
        if !self.take(&r.id) {
            return false;
        }
        let each: Vec<String> = them.iter().map(|w| format!("{} {}", w.name, w.state)).collect();
        let more = if r.is_bundled() { self.bundled_reports(them) } else { String::new() };
        self.woke(r, &format!("every shikigami you listed has ended: {}.", each.join(", ")), &more);
        true
    }

    fn refresh_all_done(&self, list: &[Value], only_id: Option<&str>) -> Vec<Rule> {
        self.mutate(|rules| {
            let (mut ready, mut dirty) = (vec![], false);
            for r in
                rules.iter_mut().filter(|r| r.trigger == "shikigami_all_done" && only_id.is_none_or(|id| r.id == id))
            {
                let (bundled, mut moved) = (r.is_bundled(), false);
                for w in r.shikigami.iter_mut().flatten() {
                    let row = list.iter().find(|x| x["id"].as_str() == Some(w.id.as_str()));
                    let state = row
                        .and_then(|x| x["state"].as_str())
                        .map(String::from)
                        .or_else(|| self.worker_state.get().and_then(|l| l(&w.id)));
                    if let Some(s) = state
                        && w.state != s
                    {
                        w.state = s;
                        moved = true;
                    }
                    if bundled
                        && let Some(s) = row.and_then(|x| x["summary"].as_str()).filter(|s| !s.trim().is_empty())
                        && w.summary.as_deref() != Some(s)
                    {
                        w.summary = Some(s.into());
                        moved = true;
                    }
                }
                dirty |= moved;
                if only_id.is_some() || moved || r.shikigami.iter().flatten().all(|w| worker_done(&w.state)) {
                    ready.push(r.clone());
                }
            }
            (dirty, ready)
        })
    }

    fn start_cmd(&self, rule: &mut Rule, command: &str) -> Result<(), String> {
        let dir = self.dir();
        let _ = std::fs::DirBuilder::new().recursive(true).mode(0o700).create(&dir);
        for e in std::fs::read_dir(&dir).into_iter().flatten().flatten() {
            if e.metadata()
                .ok()
                .and_then(|m| m.modified().ok())
                .and_then(|t| t.elapsed().ok())
                .is_some_and(|d| d.as_secs_f64() > KEEP_OUTPUT)
            {
                let _ = std::fs::remove_file(e.path());
            }
        }
        let (out, exit, at) = (dir.join(format!("{}.out", rule.id)), dir.join(format!("{}.exit", rule.id)), now());
        let log = std::fs::OpenOptions::new()
            .create(true)
            .write(true)
            .truncate(true)
            .mode(0o600)
            .open(&out)
            .map_err(|e| format!("{}: {e}", out.display()))?;
        let mut argv = self.detach.get().cloned().unwrap_or_default();
        argv.extend(["sh", "-c", RUN, "sh", command, &exit.display().to_string()].map(String::from));
        let mut c = std::process::Command::new(&argv[0]);
        c.args(&argv[1..])
            .current_dir(crate::paths::home())
            .stdin(Stdio::null())
            .stdout(log.try_clone().map_err(|e| e.to_string())?)
            .stderr(log);
        #[cfg(unix)]
        {
            use std::os::unix::process::CommandExt;
            unsafe {
                c.pre_exec(|| {
                    libc::setsid();
                    libc::nice(19);
                    Ok(())
                });
            }
        }
        crate::sys::detach_command(&mut c);
        let mut child = c.spawn().map_err(|e| format!("could not start it: {e}"))?;
        let (pid, ended) = (child.id(), self.ended.clone());
        std::thread::spawn(move || {
            let _ = child.wait();
            ended.notify_one();
        });
        rule.pid = Some(pid);
        rule.start = procfs::stat(pid.into()).map(|s| s.start.to_string());
        rule.boot = Some(boot_id(Path::new(BOOT_ID)));
        rule.out = Some(out.display().to_string());
        rule.exit = Some(exit.display().to_string());
        rule.started = Some(at);
        Ok(())
    }

    fn send_ping(&self, r: &Rule, name: &str, detail: &str, default_level: Option<&str>) -> (String, usize) {
        let fill = |x: &str| x.replace("{name}", name).replace("{detail}", detail);
        let (title, body) = (fill(&r.title), fill(&r.body));
        let level = if r.level.is_empty() { default_level.unwrap_or("") } else { &r.level };
        let key = r.key.as_str().filter(|k| !k.is_empty());
        (title.clone(), self.push.ping(&title, &body, level, key, r.reply))
    }

    fn woke(&self, r: &Rule, what: &str, more: &str) {
        let mut text = format!("watch {} fired: {what}", r.id);
        if !r.note_str().is_empty() {
            text += &format!("\nYour note: {}", r.note_str());
        }
        if !r.title.is_empty() {
            let (title, n) = self.send_ping(r, &r.target, what, Some("normal"));
            text += &format!("\nPinged the user \"{title}\" to {n} phone(s).");
        }
        text += more;
        match self.wake.get() {
            Some(wake) => wake(&text),
            None => (self.tell)(&text),
        }
    }

    pub fn check_commands(&self) {
        let at = now();
        for r in self.snapshot().into_iter().filter(|r| r.trigger == "command_exits") {
            let exit = PathBuf::from(r.exit.as_deref().unwrap_or(""));
            let code = std::fs::read_to_string(&exit).ok().and_then(|t| t.trim().parse::<i32>().ok());
            if (code.is_none() && r.is_running()) || !self.take(&r.id) {
                continue;
            }
            let _ = std::fs::remove_file(&exit);
            let (took, cmd, out) = (
                mins(at - r.started.unwrap_or(at)),
                chars(&r.target, 200),
                PathBuf::from(r.out.as_deref().unwrap_or("")),
            );
            let what = match code {
                Some(c) => format!("`{cmd}` exited with {c} after {took}."),
                None => {
                    format!("`{cmd}` ended without an exit code after {took}: it was killed, or the machine restarted.")
                }
            };
            let last = tail(&out);
            let more = if last.is_empty() {
                format!("\nIt wrote no output ({}).", out.display())
            } else {
                format!("\nIts last lines (all of it in {}):\n```\n{last}\n```", out.display())
            };
            self.woke(&r, &what, &more);
        }
    }

    fn check_times(&self, at: f64) {
        for r in self.snapshot().into_iter().filter(|r| r.trigger == "time" && r.due.is_some_and(|d| d <= at)) {
            let (when_at, every) = (r.due.unwrap_or(at), r.every.filter(|e| *e > 0.0));
            match every {
                Some(e) => {
                    let next = when_at + e * (((at - when_at) / e).floor() + 1.0);
                    let updated = self.mutate(|rs| match rs.iter_mut().find(|x| x.id == r.id) {
                        Some(x) => {
                            x.due = Some(next);
                            (true, true)
                        }
                        None => (false, false),
                    });
                    if !updated {
                        continue;
                    }
                }
                None if !self.take(&r.id) => continue,
                None => {}
            }
            let late = if at - when_at > LATE {
                format!(" (it was due {}, while seimei was not running)", local_time(when_at, "%a %H:%M"))
            } else {
                String::new()
            };
            let next = every.map(|e| format!(" It comes again every {}.", mins(e))).unwrap_or_default();
            self.woke(&r, &format!("it is {}, the time you set{late}.{next}", local_time(at, "%a %H:%M")), "");
        }
    }

    pub fn fire_after_restart(&self, started_at: f64, deploy: &str) -> usize {
        let taken = self.drain_where(|r| {
            r.trigger == "after_restart" && r.created <= started_at && r.expires.is_none_or(|e| e > started_at)
        });
        let what = if deploy.is_empty() {
            format!("{} restarted.", self.push.brand())
        } else {
            format!("{} restarted. {deploy}", self.push.brand())
        };
        for r in &taken {
            self.woke(r, &what, "");
        }
        taken.len()
    }

    pub fn remove(&self, id: &str) -> bool {
        let gone = self.rules.lock().unwrap().iter().find(|r| r.id == id).cloned();
        if let Some(r) = gone.as_ref().filter(|r| r.trigger == "command_exits" && r.is_running()) {
            crate::sys::kill_group(r.pid.unwrap_or(0) as i64, crate::sys::SIGTERM);
        }
        gone.is_some() && self.take(id)
    }

    fn build_rows(&self) -> Vec<Row> {
        let line = |s: &str| crate::workers::first_line(s, 120);
        let brand = self.push.brand();
        self.snapshot()
            .into_iter()
            .map(|r| {
                let (note, title) = (line(r.note_str()), line(&r.title));
                let by = r.by.as_deref().unwrap_or("");
                let by = by.strip_prefix("shikigami ").unwrap_or(by);
                let or = |a: &str, b: String| if a.is_empty() { b } else { a.into() };
                let any = |what: &str| if r.target == "*" { format!("any {what}") } else { r.target.clone() };
                let (group, head, sub, at) = match r.trigger.as_str() {
                    "time" => {
                        let is_dur = r.target.chars().next().is_some_and(|c| c.is_ascii_digit())
                            && !r.target.contains(':')
                            && matches!(r.target.chars().last(), Some('s' | 'm' | 'h' | 'd'));
                        (
                            "time",
                            or(&note, or(&title, format!("{} {}", if is_dur { "in" } else { "at" }, r.target))),
                            or(by, brand.into()),
                            json!(r.due),
                        )
                    }
                    "command_exits" => ("exits", line(&r.target), note, json!(r.started)),
                    "after_reboot" => {
                        let fallback = r
                            .session
                            .as_ref()
                            .and_then(|s| s.as_object())
                            .map(|s| format!("resume {}", as_text(&s["name"])))
                            .unwrap_or_else(|| "After reboot".into());
                        (
                            "reboot",
                            or(&note, fallback),
                            if by.is_empty() { brand.into() } else { format!("left by {by}") },
                            json!(r.created),
                        )
                    }
                    "after_restart" => (
                        "reboot",
                        or(&note, or(&title, "After restart".into())),
                        if by.is_empty() { "After restart".into() } else { format!("After restart · {by}") },
                        json!(r.created),
                    ),
                    t => {
                        let when = match t {
                            "shikigami_done" => format!("when {} finishes", any("shikigami")),
                            "shikigami_failed" => format!("when {} fails", any("shikigami")),
                            "shikigami_asks" => format!("when {} asks", any("shikigami")),
                            "shikigami_ends" => format!("when {} ends", any("shikigami")),
                            "shikigami_all_done" => {
                                if r.target.contains(',') {
                                    format!("when {} all finish", r.target.replace(',', ", "))
                                } else {
                                    format!("when {} finishes", r.target)
                                }
                            }
                            "session_asks" => format!("when {} asks", any("session")),
                            "session_idle" => format!("when {} goes idle", any("session")),
                            _ if r.target == "*" || r.target.is_empty() => t.replace('_', " "),
                            _ => format!("{} {}", t.replace('_', " "), r.target),
                        };
                        ("ping", when, note, json!(r.expires))
                    }
                };
                Row {
                    running: r.trigger == "command_exits" && r.is_running(),
                    id: r.id,
                    group,
                    title: head,
                    sub,
                    at,
                    every: json!(r.every),
                }
            })
            .collect()
    }

    pub fn rows(&self) -> Vec<Value> {
        self.build_rows()
            .into_iter()
            .map(|r| json!({"id": r.id, "group": r.group, "title": r.title, "sub": r.sub, "at": r.at, "every": r.every, "running": r.running}))
            .collect()
    }

    pub fn panel(&self) -> Panel {
        let rows = self.build_rows();
        let sections = [("time", "Timers"), ("exits", "When it exits"), ("reboot", "After reboot"), ("ping", "Pings")]
            .into_iter()
            .filter_map(|(gid, gtitle)| {
                let items: Vec<PanelItem> = rows
                    .iter()
                    .filter(|r| r.group == gid)
                    .map(|r| {
                        let every = as_text(&r.every);
                        PanelItem {
                            id: r.id.clone(),
                            title: r.title.clone(),
                            subtitle: (!r.sub.is_empty()).then(|| r.sub.clone()),
                            badge: (!every.is_empty()).then(|| format!("Every {every}")),
                            active: Some(r.running),
                            meta: Some(json!({"group": gid, "at": r.at, "every": r.every, "running": r.running})),
                            actions: vec![PanelAction {
                                id: "remove".into(),
                                label: "Remove".into(),
                                confirm: Some(format!("{} will be notified.", self.push.brand())),
                                style: Some("danger".into()),
                            }],
                        }
                    })
                    .collect();
                (!items.is_empty()).then(|| PanelSection { id: gid.into(), title: gtitle.into(), items })
            })
            .collect();
        Panel {
            id: "watches".into(),
            title: "Watches".into(),
            icon: "watch".into(),
            badge: (!rows.is_empty()).then(|| rows.len().to_string()),
            empty: Some("Timers and active triggers appear here.".into()),
            sections,
            items: Vec::new(),
            actions: Vec::new(),
        }
    }

    pub fn listing(&self) -> String {
        let rules = self.rules.lock().unwrap();
        if rules.is_empty() {
            return "No watch rules.".into();
        }
        let at = now();
        rules
            .iter()
            .map(|r| {
                if WAKES.contains(&r.trigger.as_str()) {
                    return r.wake_text(at);
                }
                let mut l = format!("{}: {} {} -> {} ping \"{}\"", r.id, r.trigger, r.target, r.level, r.title);
                if truthy(&r.key) {
                    l += &format!(" (key {})", as_text(&r.key));
                }
                if r.reply {
                    l += ", reply";
                }
                if r.repeat {
                    l += ", repeats";
                }
                l + &format!(", expires in {}", mins(r.expires.unwrap_or(0.0) - at))
            })
            .collect::<Vec<_>>()
            .join("\n")
    }

    pub fn fire(&self, trigger: &str, name: &str, detail: &str) {
        let hits: Vec<Rule> = self
            .rules
            .lock()
            .unwrap()
            .iter()
            .filter(|r| {
                r.trigger == trigger && (r.target.is_empty() || r.target == "*" || r.target.eq_ignore_ascii_case(name))
            })
            .cloned()
            .collect();
        self.ping(trigger, name, detail, hits);
    }

    pub fn fire_rule(&self, rule: &Value, name: &str, detail: &str) {
        let Some(id) = rule["id"].as_str() else { return };
        if let Some(r) = self.rules.lock().unwrap().iter().find(|r| r.id == id).cloned() {
            self.ping(&r.trigger.clone(), name, detail, vec![r]);
        }
    }

    fn ping(&self, trigger: &str, name: &str, detail: &str, hits: Vec<Rule>) {
        let detail = chars(detail, 300);
        for r in hits {
            let (title, n) = self.send_ping(&r, name, &detail, None);
            if !r.repeat {
                self.take(&r.id);
            }
            (self.tell)(&format!(
                "watch {} fired ({trigger} {name}): pinged the user \"{title}\" to {n} phone(s){}",
                r.id,
                if r.repeat { "" } else { "; the rule is done" }
            ));
        }
    }

    pub fn handle(&self, ev: &Value) {
        #[derive(Deserialize, Default)]
        #[serde(default)]
        struct WRow {
            id: String,
            name: String,
            state: String,
            question: Value,
            summary: Value,
        }
        match ev["type"].as_str() {
            Some("workers") => {
                let list = ev["list"].as_array().map(Vec::as_slice).unwrap_or_default();
                let mut changed = vec![];
                {
                    let mut map = self.workers.lock().unwrap();
                    for raw in list {
                        let Ok(w) = serde_json::from_value::<WRow>(raw.clone()) else { continue };
                        if map.get(&w.id).is_none_or(|was| was != &w.state)
                            && map.insert(w.id.clone(), w.state.clone()).is_some()
                        {
                            changed.push(w);
                        }
                    }
                }
                for w in changed {
                    let detail = if w.state == "asking" {
                        as_text(&w.question)
                    } else if truthy(&w.summary) {
                        as_text(&w.summary)
                    } else {
                        String::new()
                    };
                    if w.state == "asking" {
                        self.fire("shikigami_asks", &w.name, &detail);
                    }
                    if matches!(w.state.as_str(), "done" | "failed" | "stopped" | "interrupted") {
                        if matches!(w.state.as_str(), "done" | "failed") {
                            self.fire(&format!("shikigami_{}", w.state), &w.name, &detail);
                        }
                        self.fire(
                            "shikigami_ends",
                            &w.name,
                            &if detail.is_empty() { w.state } else { format!("{}: {detail}", w.state) },
                        );
                    }
                }
                for r in self.refresh_all_done(list, None) {
                    self.all_ended(&r);
                }
            }
            Some("sessions") => {
                for x in ev["list"].as_array().into_iter().flatten() {
                    let sid = if truthy(&x["session_id"]) { as_text(&x["session_id"]) } else { as_text(&x["pid"]) };
                    let (status, is_q) = (as_text(&x["status"]), x["question"].as_bool() == Some(true));
                    let q = if is_q { x["ask"].as_str().unwrap_or("") } else { x["question"].as_str().unwrap_or("") };
                    let asks = if !q.is_empty() {
                        q.into()
                    } else if is_q || status.starts_with("waiting") {
                        Some(as_text(&x["waiting_text"]))
                            .filter(|t| !t.is_empty())
                            .unwrap_or_else(|| "Waiting on the server".into())
                    } else {
                        String::new()
                    };
                    let Some((was_s, was_a)) =
                        self.sessions.lock().unwrap().insert(sid, (status.clone(), asks.clone()))
                    else {
                        continue;
                    };
                    let name = as_text(&x["name"]);
                    if !asks.is_empty() && was_a.is_empty() {
                        self.fire("session_asks", &name, asks.lines().next().unwrap_or(""));
                    }
                    if was_s == "busy" && status == "idle" {
                        self.fire("session_idle", &name, "");
                    }
                }
            }
            _ => {}
        }
    }

    pub fn tick_at(&self, at: f64) {
        self.check_times(at);
        self.check_commands();
        for r in self.refresh_all_done(&[], None) {
            self.all_ended(&r);
        }
        for r in self.drain_where(|r| r.expires.is_some_and(|e| e <= at)) {
            (self.tell)(&format!("watch {} ({} {}) expired without firing", r.id, r.trigger, r.target));
        }
    }

    pub async fn run(self: Arc<Self>, events: Arc<EventLog>) {
        let (mut q, mut every) = (events.subscribe(), tokio::time::interval(TICK));
        loop {
            tokio::select! {
                ev = q.recv() => match ev {
                    Some(ev) => self.handle(&ev),
                    None => q = events.subscribe(),
                },
                _ = self.ended.notified() => self.check_commands(),
                _ = every.tick() => {
                    self.tick();
                    if let Some(p) = self.plugins.get() {
                        p.watch(&self).await;
                    }
                }
            }
        }
    }
}
