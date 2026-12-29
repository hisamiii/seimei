//! Per-task metrics for shikigami (wall/busy time, spend, follow-ups, reopened, tunes).

use std::collections::HashMap;
use std::fmt::Write;
use std::sync::{Arc, LazyLock, Mutex};

use regex::Regex;
use serde_json::{Value, json};

use crate::cost::Spend;
use crate::events::EventLog;
use crate::usage::k;
use crate::util::local_time;
use crate::workers::Record;

const REOPEN: f64 = 24.0 * 3600.0;
const MAX_CACHED_EVENTS: usize = 50_000;
static ACK: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)^\W*(thanks?|thank you|thx|ty|ok(ay)?|great|nice|cool|perfect|good|got it|done|👍|❤️?|lgtm)\W*$")
        .unwrap()
});
const RESTART: [&str; 2] = ["continue:", "(its task again"];
const PAUSE: [&str; 5] = ["done", "failed", "stopped", "interrupted", "asking"];

#[derive(Clone)]
pub struct WorkerEv {
    pub event: Box<str>,
    pub t: f64,
}

pub fn worker(rec: &Record, log: &[Value], events: &[Value], spend: Option<&Spend>, now: f64) -> Value {
    let compact: Vec<WorkerEv> = events
        .iter()
        .map(|e| WorkerEv { event: e["event"].as_str().unwrap_or("").into(), t: e["t"].as_f64().unwrap_or(0.0) })
        .collect();
    worker_evs(rec, log, &compact, spend, now)
}

pub fn worker_evs(rec: &Record, log: &[Value], events: &[WorkerEv], spend: Option<&Spend>, now: f64) -> Value {
    let of = |kind: &'static str| events.iter().filter(move |e| e.event.as_ref() == kind).map(|e| e.t);
    let mut dones: Vec<f64> = of("done").collect();
    dones.sort_by(f64::total_cmp);
    let replied: Vec<f64> = of("replied").collect();
    let messages: Vec<&Value> = log.iter().filter(|e| e["type"] == "user").collect();
    let (mut follow, mut reopened) = (vec![], false);
    for m in messages.iter().skip(1) {
        let (when, text) = (m["t"].as_f64().unwrap_or(0.0), m["text"].as_str().unwrap_or(""));
        if dones.first().is_none_or(|&d| when <= d) || RESTART.iter().any(|r| text.starts_with(r)) {
            continue;
        }
        follow.push(if replied.iter().any(|r| (r - when).abs() < 5.0) { "user" } else { "seimei" });
        let last = dones.iter().copied().filter(|&d| d < when).fold(f64::MIN, f64::max);
        if when - last <= REOPEN && !ACK.is_match(text.trim()) {
            reopened = true;
        }
    }
    let active = matches!(rec.state.as_str(), "starting" | "running");
    let ends: Vec<f64> = events.iter().filter(|e| PAUSE.contains(&e.event.as_ref())).map(|e| e.t).collect();
    let end = if active { now } else { ends.iter().copied().reduce(f64::max).unwrap_or(rec.updated) };
    let mut marks: Vec<(f64, bool)> = vec![(rec.created, true)];
    marks.extend(messages.iter().map(|m| (m["t"].as_f64().unwrap_or(0.0), true)));
    marks.extend(ends.iter().map(|&x| (x, false)));
    marks.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
    let (mut busy, mut since) = (0.0, None);
    for (when, start) in marks {
        match (start, since) {
            (true, None) => since = Some(when),
            (false, Some(s)) => {
                busy += when - s;
                since = None;
            }
            _ => {}
        }
    }
    if let (Some(s), true) = (since, active) {
        busy += now - s;
    }
    let s = spend.cloned().unwrap_or_default();
    let by = |who: &str| follow.iter().filter(|f| **f == who).count();
    json!({
        "id": rec.id, "name": rec.name, "model": rec.model, "effort": rec.effort, "context": rec.context_cap,
        "cwd": rec.cwd, "state": rec.state, "adopted": rec.adopted.as_ref().is_some_and(|s| !s.is_empty()),
        "created": rec.created, "wall": (end - rec.created).max(0.0), "busy": busy, "first_done": dones.first(),
        "tokens": {"input": s.input, "cache_read": s.cache_read, "cache_write": s.cache_write, "output": s.output},
        "calls": s.calls, "usd": (s.usd * 1e4).round() / 1e4, "asks": of("asking").count(),
        "followups": follow.len(), "followups_by": {"seimei": by("seimei"), "user": by("user")},
        "reopened": reopened, "tunes": rec.tunes,
    })
}

fn span(sec: f64) -> String {
    let sec = sec as i64;
    if sec >= 3600 {
        format!("{} h {:02} min", sec / 3600, sec % 3600 / 60)
    } else if sec >= 60 {
        format!("{} min", sec / 60)
    } else {
        format!("{sec} s")
    }
}

pub fn text(rows: &[Value]) -> String {
    if rows.is_empty() {
        return "No shikigami yet.".into();
    }
    let mut lines = vec![
        "name (id): model / effort / context, folder | tokens in / cache read / cache write / out, $ at API prices | \
         wall time (busy), end state | asks, follow-ups after first done (seimei+user), reopened"
            .to_string(),
    ];
    let s = |v: &Value| match v {
        Value::String(s) => s.clone(),
        Value::Null => "None".into(),
        v => v.to_string(),
    };
    let or = |v: &Value, d: &str| if v.as_str().is_some_and(|x| !x.is_empty()) { s(v) } else { d.into() };
    let f = |v: &Value| v.as_f64().unwrap_or(0.0);
    for m in rows {
        let t = &m["tokens"];
        let mut line = format!(
            "{} ({}): {} / {} / {}, {}",
            s(&m["name"]),
            s(&m["id"]),
            s(&m["model"]),
            or(&m["effort"], "default"),
            or(&m["context"], "?"),
            s(&m["cwd"])
        );
        if m["adopted"] == true {
            line.push_str(" (adopted)");
        }
        let _ = write!(
            line,
            " | {} / {} / {} / {}, ${:.2} | {} (busy {}), {} | {} asks, {} follow-ups ({}+{}), {}",
            k(f(&t["input"])),
            k(f(&t["cache_read"])),
            k(f(&t["cache_write"])),
            k(f(&t["output"])),
            f(&m["usd"]),
            span(f(&m["wall"])),
            span(f(&m["busy"])),
            s(&m["state"]),
            m["asks"],
            m["followups"],
            m["followups_by"]["seimei"],
            m["followups_by"]["user"],
            if m["reopened"] == true { "reopened" } else { "not reopened" }
        );
        for x in m["tunes"].as_array().into_iter().flatten() {
            let _ = write!(line, " | {} by {} at {}", s(&x["what"]), s(&x["by"]), local_time(f(&x["t"]), "%H:%M"));
        }
        lines.push(line);
    }
    let total: f64 = rows.iter().map(|m| f(&m["usd"])).sum();
    let reopened = rows.iter().filter(|m| m["reopened"] == true).count();
    let finished = rows.iter().filter(|m| !m["first_done"].is_null()).count();
    lines.push(format!(
        "Total ${total:.2} over {} shikigami; reopened {reopened} of {finished} that finished at least once.",
        rows.len()
    ));
    lines.join("\n")
}

pub type ByWorker = Arc<HashMap<String, Vec<WorkerEv>>>;

pub struct WorkerEvents {
    log: Arc<EventLog>,
    cache: Mutex<(i64, ByWorker)>,
}

impl WorkerEvents {
    pub fn new(log: Arc<EventLog>) -> Self {
        Self { log, cache: Mutex::new((0, Arc::default())) }
    }

    pub fn evict_idle(&self) {
        let mut c = self.cache.lock().unwrap();
        if c.1.values().map(Vec::len).sum::<usize>() > MAX_CACHED_EVENTS {
            *c = (0, Arc::default());
        }
    }

    pub fn get(&self) -> ByWorker {
        let mut c = self.cache.lock().unwrap();
        let upto = self.log.last_id();
        if upto > c.0 {
            let after = c.0;
            let map = Arc::make_mut(&mut c.1);
            self.log.for_each_matching(after, Some(upto), Some(b"\"worker\""), |e| {
                if e["type"] == "worker"
                    && let Some(w) = e["worker"].as_str().filter(|w| !w.is_empty())
                {
                    map.entry(w.into()).or_default().push(WorkerEv {
                        event: e["event"].as_str().unwrap_or("").into(),
                        t: e["t"].as_f64().unwrap_or(0.0),
                    });
                }
            });
            c.0 = upto;
        }
        c.1.clone()
    }
}
