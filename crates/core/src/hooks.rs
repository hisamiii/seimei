//! Generic outbound notification sinks (`[notify.<name>]`) and lifecycle event hooks (`[hooks.<event>]`).
//! Every delivery runs asynchronously with a bounded timeout and fail-safe logging.

use std::collections::BTreeMap;
use std::process::Stdio;
use std::sync::Arc;
use std::time::Duration;

use serde_json::{Value, json};
use tokio::io::AsyncWriteExt;

use crate::config::parse_command_argv;

const DEFAULT_TIMEOUT_SECS: u64 = 5;
const MAX_TIMEOUT_SECS: u64 = 60;

/// Delivery target for a notification sink or lifecycle event hook.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Target {
    Webhook { url: String, headers: BTreeMap<String, String> },
    Command { argv: Vec<String> },
}

#[derive(Clone, Debug)]
pub struct HookEntry {
    pub name: String,
    pub match_events: Vec<String>,
    pub target: Target,
    pub timeout: Duration,
}

/// Fail-safe dispatcher for `[notify.*]` sinks and `[hooks.*]` event hooks.
#[derive(Clone, Debug, Default)]
pub struct HookDispatcher {
    pub sinks: Vec<HookEntry>,
    pub hooks: Vec<HookEntry>,
}

fn parse_target(sub: &toml::Table, label: &str) -> Result<Option<Target>, String> {
    if !sub.get("enabled").and_then(|v| v.as_bool()).unwrap_or(true) {
        return Ok(None);
    }
    let kind = sub.get("type").and_then(|v| v.as_str()).map(str::trim).unwrap_or("");
    let url = sub.get("url").or_else(|| sub.get("webhook")).and_then(|v| v.as_str()).map(str::trim).filter(|s| !s.is_empty());
    let cmd = sub.get("command");
    if !kind.is_empty() && !matches!(kind, "webhook" | "command") {
        return Err(format!("{label} type must be \"webhook\" or \"command\""));
    }
    if kind == "webhook" || (kind.is_empty() && url.is_some()) {
        let u = url.ok_or_else(|| format!("{label} requires url"))?;
        let parsed = url::Url::parse(u).map_err(|_| format!("{label} url {u:?} is not a valid http(s) URL"))?;
        if !matches!(parsed.scheme(), "http" | "https") {
            return Err(format!("{label} url must use http or https"));
        }
        let headers = sub
            .get("headers")
            .and_then(|v| v.as_table())
            .into_iter()
            .flatten()
            .filter_map(|(k, v)| v.as_str().map(|s| (k.clone(), s.to_string())))
            .collect();
        return Ok(Some(Target::Webhook { url: u.to_string(), headers }));
    }
    if kind == "command" || (kind.is_empty() && cmd.is_some()) {
        let argv = parse_command_argv(cmd.ok_or_else(|| format!("{label} requires command"))?)
            .map_err(|e| format!("{label} command: {e}"))?;
        return Ok(Some(Target::Command { argv }));
    }
    Err(format!("{label} requires url or command"))
}

fn parse_timeout(sub: &toml::Table) -> Duration {
    let secs = sub.get("timeout_secs").and_then(|v| v.as_integer()).map(|n| n.clamp(1, MAX_TIMEOUT_SECS as i64) as u64);
    Duration::from_secs(secs.unwrap_or(DEFAULT_TIMEOUT_SECS))
}

fn parse_entries(tbl: Option<&toml::Table>, section: &str, default_event_is_name: bool) -> Vec<HookEntry> {
    let mut out = Vec::new();
    for (name, val) in tbl.into_iter().flatten() {
        let Some(sub) = val.as_table() else { continue };
        let Ok(Some(target)) = parse_target(sub, &format!("[{section}.{name}]")).map_err(|e| eprintln!("seimei: hooks: {e}")) else {
            continue;
        };
        let mut match_events: Vec<String> = sub
            .get("events")
            .and_then(|v| v.as_array())
            .into_iter()
            .flatten()
            .filter_map(|x| x.as_str().map(|s| s.trim().to_string()))
            .filter(|s| !s.is_empty())
            .collect();
        if default_event_is_name && match_events.is_empty() {
            let ev = sub.get("event").and_then(|v| v.as_str()).map(str::trim).filter(|s| !s.is_empty()).unwrap_or(name);
            match_events.push(ev.to_string());
        }
        out.push(HookEntry { name: name.clone(), match_events, target, timeout: parse_timeout(sub) });
    }
    out
}

/// Validate `[notify]` and `[hooks]` config tables, collecting user-facing errors.
pub fn validate(notify: Option<&toml::Table>, hooks: Option<&toml::Table>, errors: &mut Vec<String>) {
    for (section, tbl) in [("notify", notify), ("hooks", hooks)] {
        for (name, val) in tbl.into_iter().flatten() {
            let Some(sub) = val.as_table() else {
                errors.push(format!("[{section}.{name}] must be a table"));
                continue;
            };
            if let Err(e) = parse_target(sub, &format!("[{section}.{name}]")) {
                errors.push(e);
            }
            if let Some(t) = sub.get("timeout_secs")
                && !matches!(t.as_integer(), Some(n) if (1..=MAX_TIMEOUT_SECS as i64).contains(&n))
            {
                errors.push(format!("[{section}.{name}] timeout_secs must be between 1 and {MAX_TIMEOUT_SECS}"));
            }
        }
    }
}

impl HookDispatcher {
    pub fn from_toml(notify: Option<&toml::Table>, hooks_tbl: Option<&toml::Table>) -> Arc<Self> {
        Arc::new(HookDispatcher {
            sinks: parse_entries(notify, "notify", false),
            hooks: parse_entries(hooks_tbl, "hooks", true),
        })
    }

    pub fn is_empty(&self) -> bool {
        self.sinks.is_empty() && self.hooks.is_empty()
    }

    fn fan_out(entries: &[HookEntry], tag: &'static str, match_key: &str, event: &str, body_fn: impl Fn(&str) -> Value) {
        for entry in entries {
            if !entry.match_events.is_empty() && !entry.match_events.iter().any(|e| e == "*" || e == match_key) {
                continue;
            }
            let (target, timeout, name, ev_name, body) =
                (entry.target.clone(), entry.timeout, entry.name.clone(), event.to_string(), body_fn(&entry.name));
            tokio::spawn(async move {
                if let Err(e) = deliver(&target, &ev_name, &body, timeout).await {
                    eprintln!("seimei: {tag}.{name}: {e}");
                }
            });
        }
    }

    /// Dispatch a notification payload to matching `[notify.*]` sinks without blocking the caller.
    pub fn dispatch_notify(self: &Arc<Self>, kind: &str, payload: &Value) {
        if !self.sinks.is_empty() {
            let ev = format!("notify.{kind}");
            Self::fan_out(&self.sinks, "notify", kind, &ev, |sink| {
                json!({"event": ev, "kind": kind, "sink": sink, "data": payload})
            });
        }
    }

    /// Dispatch a server event to matching `[hooks.*]` hooks without blocking the caller.
    pub fn dispatch_event(self: &Arc<Self>, ev: &Value) {
        if !self.hooks.is_empty()
            && let Some(ev_type) = ev["type"].as_str().filter(|s| !s.is_empty())
        {
            Self::fan_out(&self.hooks, "hook", ev_type, ev_type, |_| ev.clone());
        }
    }
}

/// Deliver one JSON payload to a webhook or subprocess command with strict timeout enforcement.
pub async fn deliver(target: &Target, event: &str, payload: &Value, timeout: Duration) -> Result<(), String> {
    match target {
        Target::Webhook { url, headers } => {
            let mut req = crate::util::http_client().post(url).timeout(timeout).json(payload);
            for (k, v) in headers {
                req = req.header(k, v);
            }
            let resp = req.send().await.map_err(|e| format!("webhook request: {e}"))?;
            if !resp.status().is_success() {
                return Err(format!("webhook HTTP {}", resp.status().as_u16()));
            }
            Ok(())
        }
        Target::Command { argv } => {
            let Some((prog, args)) = argv.split_first() else { return Err("empty command".into()) };
            let mut child = tokio::process::Command::new(prog)
                .args(args)
                .env("SEIMEI_EVENT", event)
                .stdin(Stdio::piped())
                .stdout(Stdio::null())
                .stderr(Stdio::piped())
                .kill_on_drop(true)
                .spawn()
                .map_err(|e| format!("spawn {prog}: {e}"))?;
            if let Some(mut stdin) = child.stdin.take() {
                let _ = stdin.write_all(&serde_json::to_vec(payload).unwrap_or_default()).await;
                let _ = stdin.shutdown().await;
            }
            let out = tokio::time::timeout(timeout, child.wait_with_output())
                .await
                .map_err(|_| format!("command timed out after {} s", timeout.as_secs()))?
                .map_err(|e| format!("wait {prog}: {e}"))?;
            if !out.status.success() {
                let err = String::from_utf8_lossy(&out.stderr);
                return Err(format!("exit {}: {}", out.status, crate::util::cut(err.trim(), 160)));
            }
            Ok(())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_notify_sinks_and_event_hooks_and_validates() {
        let cfg: toml::Table = r#"
[notify.slack]
type = "webhook"
url = "https://hooks.example.com/services/test"
events = ["approval", "ping"]
timeout_secs = 8

[notify.local]
command = ["echo", "hi"]

[hooks.on_approval]
event = "approval"
command = ["true"]
"#
        .parse()
        .unwrap();
        let notify = cfg.get("notify").and_then(|v| v.as_table());
        let hooks = cfg.get("hooks").and_then(|v| v.as_table());
        let mut errs = Vec::new();
        validate(notify, hooks, &mut errs);
        assert!(errs.is_empty(), "{errs:?}");
        let d = HookDispatcher::from_toml(notify, hooks);
        assert_eq!((d.sinks.len(), d.hooks.len()), (2, 1));
        assert_eq!(d.hooks[0].match_events, vec!["approval"]);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn command_hook_receives_stdin_and_enforces_timeout() {
        let dir = std::env::temp_dir().join(format!("seimei-hooks-{}", crate::util::uuid4()));
        std::fs::create_dir_all(&dir).unwrap();
        let out = dir.join("seen.json");
        let target = Target::Command { argv: vec!["sh".into(), "-c".into(), format!("cat > '{}'", out.display())] };
        deliver(&target, "approval", &json!({"ok": true}), Duration::from_secs(5)).await.unwrap();
        let got: Value = serde_json::from_str(&std::fs::read_to_string(&out).unwrap()).unwrap();
        assert_eq!(got["ok"], json!(true));
        let slow = Target::Command { argv: vec!["sleep".into(), "5".into()] };
        let err = deliver(&slow, "approval", &json!({}), Duration::from_millis(100)).await.unwrap_err();
        assert!(err.contains("timed out"), "{err}");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
