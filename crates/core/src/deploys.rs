//! Last deploy outcome (`deploy/last.json`), read after restarts.

use std::path::Path;
use std::time::Duration;

use serde_json::Value;

use crate::util::{local_time, now, read_json};

const RECENT: f64 = 3600.0;

pub fn last(state: &Path) -> Option<Value> {
    read_json(&state.join("deploy").join("last.json")).filter(Value::is_object)
}

fn show(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Null => "unknown".into(),
        v => v.to_string(),
    }
}

pub fn note(state: &Path) -> String {
    let Some(d) = last(state) else { return String::new() };
    if now() - d["updated"].as_f64().unwrap_or(0.0) > RECENT {
        return String::new();
    }
    let at = local_time(d["started"].as_f64().unwrap_or(0.0), "%H:%M");
    match d["state"].as_str() {
        Some("done") => {
            let res = if d.get("result").is_some() { &d["result"] } else { &d["rev"] };
            format!("The deploy started at {at} finished: {}.", show(res))
        }
        Some("failed") => format!(
            "The deploy of {} started at {at} failed at its {} step ({}); log: {}.",
            show(&d["rev"]),
            show(&d["step"]),
            d["result"].as_str().unwrap_or(""),
            show(&d["log"])
        ),
        _ => format!(
            "The deploy of {} started at {at} is still running ({}); its result lands in {}/deploy/last.json.",
            show(&d["rev"]),
            show(&d["step"]),
            state.display()
        ),
    }
}

pub async fn settled(state: &Path, timeout: Duration) {
    let end = tokio::time::Instant::now() + timeout;
    while tokio::time::Instant::now() < end {
        let busy = last(state).is_some_and(|d| {
            d["state"] == "running"
                && matches!(d["step"].as_str(), Some("restart" | "verify"))
                && now() - d["updated"].as_f64().unwrap_or(0.0) <= 120.0
        });
        if !busy {
            return;
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
}
