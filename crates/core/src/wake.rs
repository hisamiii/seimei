//! Suspend detection via CLOCK_BOOTTIME vs CLOCK_MONOTONIC.

use std::sync::Arc;
use std::time::Duration;

use serde_json::json;

use crate::events::EventLog;
use crate::util::{local_time, now};
use crate::workers::Pool;

const MIN_SLEEP: f64 = 60.0;

pub fn span(seconds: f64) -> String {
    let m = (seconds / 60.0).round_ties_even() as i64;
    if m < 60 {
        format!("{m} min")
    } else if m < 1440 {
        format!("{} h {} min", m / 60, m % 60)
    } else {
        format!("{} d {} h", m / 1440, m % 1440 / 60)
    }
}

#[cfg(unix)]
fn clocks() -> (f64, f64) {
    let get = |id: libc::clockid_t| {
        let mut t = libc::timespec { tv_sec: 0, tv_nsec: 0 };
        unsafe { libc::clock_gettime(id, &mut t) };
        t.tv_sec as f64 + t.tv_nsec as f64 / 1e9
    };
    (get(libc::CLOCK_BOOTTIME), get(libc::CLOCK_MONOTONIC))
}

#[cfg(not(unix))]
fn clocks() -> (f64, f64) {
    static START: std::sync::LazyLock<std::time::Instant> = std::sync::LazyLock::new(std::time::Instant::now);
    (now(), START.elapsed().as_secs_f64())
}

pub struct WakeWatch {
    events: Arc<EventLog>,
    pool: Arc<Pool>,
}

impl WakeWatch {
    pub fn new(events: Arc<EventLog>, pool: Arc<Pool>) -> Self {
        Self { events, pool }
    }

    pub async fn run(self, every: Duration) {
        let (mut boot, mut mono) = clocks();
        loop {
            tokio::time::sleep(every).await;
            let (b, m) = clocks();
            let slept = (b - boot) - (m - mono);
            (boot, mono) = (b, m);
            if slept >= MIN_SLEEP {
                self.woke(slept).await;
            }
        }
    }

    pub async fn woke(&self, slept: f64) {
        let at = now();
        let (a, b) = (local_time(at - slept, "%H:%M"), local_time(at, "%H:%M"));
        let when = format!("{a} to {b}");
        let _ = self.events.add(json!({
            "type": "system",
            "text": format!("Server was suspended from {when}."),
            "clock": [[at - slept, a], [at, b]],
        }));
        let mut lines = vec![format!(
            "The server was asleep for {} ({when}). Network calls in flight then may have failed or stalled.",
            span(slept)
        )];
        let busy: Vec<String> = self
            .pool
            .all()
            .iter()
            .map(|w| (w.name(), w.state()))
            .filter(|(_, st)| matches!(st.as_str(), "running" | "asking"))
            .map(|(n, st)| format!("{n} ({st})"))
            .collect();
        if !busy.is_empty() {
            lines.push(format!(
                "Shikigami that were mid-task: {}. Peek at them to see whether they carried on.",
                busy.join(", ")
            ));
        }
        let pool = self.pool.clone();
        let rows = tokio::task::spawn_blocking(move || pool.user_sessions()).await.unwrap_or_default();
        if !rows.is_empty() {
            let each: Vec<String> = rows
                .iter()
                .map(|s| {
                    let q = if s["question"] == true { " with an open question" } else { "" };
                    format!("{} {}{q}", s["name"].as_str().unwrap_or(""), s["status"].as_str().unwrap_or(""))
                })
                .collect();
            lines.push(format!("The user's sessions now: {}.", each.join("; ")));
        }
        if let Some(d) = self.pool.dispatcher.get() {
            d.note(&lines.join(" "), None);
        }
    }
}
