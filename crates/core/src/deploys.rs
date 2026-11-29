//! The last deploy's outcome (deploy.sh writes deploy/last.json), told to whoever seimei resumes after a restart: a deploy ends with a restart that cuts off whoever started it.

use std::path::Path;
use std::time::Duration;

use serde_json::Value;

use crate::util::{now, read_json};

/// Deploys older than this go unmentioned.
const RECENT: f64 = 3600.0;

pub fn last(state: &Path) -> Option<Value> {
    read_json(&state.join("deploy").join("last.json")).filter(Value::is_object)
}

fn num(v: &Value) -> f64 {
    v.as_f64().unwrap_or(0.0)
}

/// A field of the deploy record for the note: a string as it is, a missing one as "unknown".
fn show(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Null => "unknown".into(),
        v => v.to_string(),
    }
}

/// One sentence about a deploy from the last hour, or "".
pub fn note(state: &Path) -> String {
    let Some(d) = last(state) else { return String::new() };
    if now() - num(&d["updated"]) > RECENT {
        return String::new();
    }
    let at = crate::util::local_time(num(&d["started"]), "%H:%M");
    match d["state"].as_str() {
        Some("done") => {
            let result = if d.get("result").is_some() { &d["result"] } else { &d["rev"] };
            format!("The deploy started at {at} finished: {}.", show(result))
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

/// A deploy in its restart or verify step is this restart: give it the moment it takes to write its result.
pub async fn settled(state: &Path, timeout: Duration) {
    let end = tokio::time::Instant::now() + timeout;
    while tokio::time::Instant::now() < end {
        let restarting = last(state).is_some_and(|d| {
            d["state"] == "running"
                && matches!(d["step"].as_str(), Some("restart" | "verify"))
                && now() - num(&d["updated"]) <= 120.0
        });
        if !restarting {
            return;
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[tokio::test]
    async fn settled_waits_through_verify_step() {
        let dir = std::env::temp_dir().join(format!("seimei-deploy-settled-{}", crate::util::uuid4()));
        let deploy_dir = dir.join("deploy");
        std::fs::create_dir_all(&deploy_dir).unwrap();
        let path = deploy_dir.join("last.json");
        let t = now();
        let write = |state: &str, step: &str, extra: Option<(&str, Value)>| {
            let mut v = json!({"unit": "seimei-deploy-1", "rev": "main", "started": t, "updated": now(), "state": state, "step": step});
            if let Some((k, val)) = extra {
                v[k] = val;
            }
            std::fs::write(&path, v.to_string()).unwrap();
        };
        write("running", "verify", None);
        let p = path.clone();
        let updater = tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(200)).await;
            let v = json!({"unit": "seimei-deploy-1", "rev": "main", "started": t, "updated": now(),
                "finished": now(), "state": "done", "step": "restart", "result": "deployed abc1234"});
            std::fs::write(&p, v.to_string()).unwrap();
        });
        settled(&dir, Duration::from_secs(5)).await;
        updater.await.unwrap();
        let d = last(&dir).unwrap();
        assert_eq!(d["state"], "done");
        assert!(note(&dir).contains("deployed abc1234"), "{}", note(&dir));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
