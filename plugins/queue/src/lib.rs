#![forbid(unsafe_code)]
#![cfg(unix)]
#![allow(non_local_definitions)]
#![allow(unused_must_use)]
//! The queue plugin: GPU and NPU turns for every session.
pub mod gate;
use gate::Gate;
use seimei_core::plugins::args::{mcp_result, run_blocking};
use seimei_core::plugins::{Session, ipc, strip};
use seimei_core::sessions::{self, Own};
use seimei_core::util::{self, as_text as t, chars, now, read_json};
use seimei_core::watches::{Watches, mins};
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};
use std::time::Duration;
type R<T> = Result<T, String>;
const WN: f64 = 600.0;
const LAUNCH: [&str; 5] = [
    "env -u LD_PRELOAD systemd-run --user --collect <app>",
    "env -u LD_PRELOAD niri msg action spawn -- <app>",
    "env -u LD_PRELOAD hyprctl dispatch exec <app>",
    "env -u LD_PRELOAD swaymsg exec <app>",
    "env -u LD_PRELOAD setsid -f <app>",
];
pub const DEFAULT_LIB: &str = "~/.local/lib/claude-queue";
pub const TRIGGERS: [(&str, &str); 2] = [
    ("queue_free", "nothing holds or waits for the GPU/NPU turn (target unused)"),
    ("queue_wait", "a GPU/NPU wait passes N minutes (target: N, default 10)"),
];
pub struct Queue {
    l: PathBuf,
    g: Arc<Gate>,
    t: Mutex<HashSet<String>>,
}
seimei_core::builtin_factory! {
    name: "queue", what: "GPU turns: every session's GPU and NPU commands take turns",
    needs: "claude-queue (its shim and command prefix)", found: || util::on_path("claude-queue"),
    hosted: false, make: |c, _| Ok(Arc::new(Queue::new(c))),
}
seimei_core::plugin! {
    Queue, call: |_this, tool, args, session| { call(tool, session).await },
    worker_note: |this, note| { this.note(note) }, env: |this, session| { this.env(session) },
    wrap: |this, session, argv| { this.wrap(session, argv) }, triggers: |_this| { &TRIGGERS },
    check_trigger: |this, trigger, target| { this.check_trigger(trigger, target) },
    watch: |this, watches, state| { this.watch(watches, state).await },
    start: |this, host| { this.start(host) },
}
fn ask(r: &Value) -> Option<Value> {
    ipc::request_blocking(&gate::sock(), r, Duration::from_secs(3)).ok()
}
fn wait_minutes(x: &str) -> Option<f64> {
    let x = strip(x);
    if x.is_empty() || x == "*" { Some(10.0) } else { x.parse().ok().filter(|m: &f64| m.is_finite()) }
}
fn job_line(j: &Value, at: f64, n: &HashMap<String, String>) -> String {
    let a = t(&j["agent"]);
    let who = n.get(&a).cloned().unwrap_or(a);
    let cmd = chars(&t(&j["cmd"]), 80);
    format!("pid {} ({who}) {cmd}, {} for {}", j["pid"], t(&j["device"]), mins(at - j["since"].as_f64().unwrap_or(at)))
}
fn qn(n: &str) -> String {
    n.chars().map(|c| if c.is_ascii_alphanumeric() || c == '_' { c } else { '_' }).collect()
}
async fn ci(tool: &str, s: &dyn Session) -> R<String> {
    let snap = run_blocking(|| ask(&json!({"op": "status"})))
        .await
        .ok_or("The queue is not running (seimei serve is down, or the queue plugin is off).")?;
    match tool {
        "queue" => Ok(describe(&snap, &names(s.state()))),
        "queue_stop" => {
            let h = &snap["holder"];
            if h.is_null() {
                return Err("Nobody holds the turn.".into());
            }
            let req = json!({"op": "stop", "id": h["id"]});
            match run_blocking(move || ask(&req)).await {
                Some(r) if r["ok"] == true => {
                    Ok(format!("Sent SIGTERM to {} processes of {}.", r["stopped"], t(&h["id"])))
                }
                Some(r) => Err(format!("Could not stop it: {}", t(&r["error"]))),
                None => Err("The queue stopped answering.".into()),
            }
        }
        _ => Err(format!("no such tool: {tool}")),
    }
}
impl Queue {
    fn forget(&self, s: &Value) {
        let mut told = self.t.lock().unwrap();
        let ws = s["waiters"].as_array();
        told.retain(|k| ws.into_iter().flatten().any(|w| k.ends_with(&format!(":{}:{}", w["pid"], w["since"]))));
    }
    pub fn new(cfg: &toml::Table) -> Queue {
        let l = cfg.get("lib").and_then(|l| l.as_str()).filter(|l| !l.is_empty()).unwrap_or(DEFAULT_LIB);
        Queue { l: PathBuf::from(seimei_core::paths::expand(l)), g: Arc::default(), t: Mutex::default() }
    }
    fn note(&self, n: &str) -> String {
        n.replace("{launch}", launch())
    }
    pub fn env(&self, n: &str) -> Vec<(String, String)> {
        if !self.l.join("queue-prefix").exists() {
            return vec![];
        }
        let q = gate::runtime_dir();
        let _ = std::fs::create_dir_all(&q);
        let p = |x: &str| self.l.join(x).display().to_string();
        vec![
            ("CLAUDE_QUEUE".into(), qn(n)),
            ("CLAUDE_QUEUE_DIR".into(), q.display().to_string()),
            ("CLAUDE_QUEUE_LIB".into(), p("devgate.so")),
            ("CLAUDE_CODE_SHELL_PREFIX".into(), p("queue-prefix")),
        ]
    }
    pub fn wrap(&self, n: &str, mut a: Vec<String>) -> Vec<String> {
        if a.first().is_some_and(|x| x == "claude") {
            a.splice(0..1, ["claude-queue".into(), n.into()]);
        }
        a
    }
    pub fn check_trigger(&self, tr: &str, a: &str) -> R<()> {
        if tr == "queue_wait" && wait_minutes(a).is_none() {
            return Err(format!("queue_wait's target is minutes, not \"{a}\""));
        }
        Ok(())
    }
    pub async fn watch(&self, w: &Watches, s: &Path) {
        if !self.g.serving.load(Ordering::Relaxed) {
            return;
        }
        let snap = self.g.state.lock().unwrap().status(now());
        self.forget(&snap);
        let at = now();
        let ws = snap["waiters"].as_array().cloned().unwrap_or_default();
        if snap["holder"].is_null() && ws.is_empty() {
            w.fire("queue_free", "the queue", "nothing holds or waits for the GPU/NPU turn");
        }
        let n = names(s);
        for r in w.rules().iter().filter(|r| r["trigger"] == "queue_wait") {
            let lim = wait_minutes(r["target"].as_str().unwrap_or("")).unwrap_or(10.0) * 60.0;
            for x in ws.iter().filter(|x| at - x["since"].as_f64().unwrap_or(at) >= lim) {
                let tag = format!("{}:{}:{}", t(&r["id"]), x["pid"], x["since"]);
                if self.t.lock().unwrap().insert(tag) {
                    w.fire_rule(r, &t(&x["agent"]), &format!("waits: {}", job_line(x, at, &n)));
                }
            }
        }
    }
    pub fn news(&self, s: &Value, n: impl FnOnce() -> HashMap<String, String>) -> Vec<(String, String)> {
        self.forget(s);
        let at = s["t"].as_f64().unwrap_or_else(now);
        let new: Vec<(&Value, String)> = s["waiters"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|w| (w, format!("queue:{}:{}", w["pid"], w["since"])))
            .filter(|(w, k)| at - w["since"].as_f64().unwrap_or(at) >= WN && self.t.lock().unwrap().insert(k.clone()))
            .collect();
        if new.is_empty() {
            return vec![];
        }
        let n = n();
        let h = if s["holder"].is_null() { "nobody".into() } else { job_line(&s["holder"], at, &n) };
        new.into_iter().map(|(w, k)| (format!("GPU queue: {} waits, behind {h}", job_line(w, at, &n)), k)).collect()
    }
    fn start(self: Arc<Self>, h: Arc<seimei_core::plugins::Host>) {
        if h.dev {
            return;
        }
        tokio::spawn(self.g.clone().run(gate::sock()));
        let me = self.clone();
        tokio::spawn(async move {
            loop {
                tokio::time::sleep(Duration::from_secs(30)).await;
                let snap = me.g.state.lock().unwrap().status(now());
                for (l, k) in me.news(&snap, || names(&h.state)) {
                    (h.notify)(&l, true, &k);
                }
            }
        });
    }
}
pub fn queue_name(n: &str) -> String {
    qn(n)
}
pub fn names(s: &Path) -> HashMap<String, String> {
    let mut o = HashMap::new();
    for w in read_json(&s.join("workers.json")).and_then(|v| v.as_array().cloned()).unwrap_or_default() {
        if w["state"] != "released" {
            let n = w["name"].as_str().unwrap_or("");
            o.insert(qn(n), format!("shikigami {n}"));
        }
    }
    o.insert("seimei".into(), "seimei (you)".into());
    for x in sessions::live(&Own::new()) {
        if let Some(q) = seimei_core::procfs::env_var(x.pid, "CLAUDE_QUEUE") {
            o.entry(q).or_insert(format!("session \"{}\"", x.name));
        }
    }
    o
}
pub fn describe(s: &Value, n: &HashMap<String, String>) -> String {
    let at = s["t"].as_f64().unwrap_or_else(now);
    let Some(h) = s.get("holder") else {
        return "Another daemon (claude-queue's cqd) holds the queue socket; seimei's queue starts once it stops."
            .into();
    };
    let mut l = vec![];
    if h.is_null() {
        l.push("Nobody holds the GPU/NPU turn.".into());
    } else {
        l.push(format!("{} holds the turn: {}", t(&h["id"]), job_line(h, at, n)));
        if h["ended"] == true {
            l.push("Its processes are gone; the turn passes on in a few seconds.".into());
        }
    }
    let w = s["waiters"].as_array().cloned().unwrap_or_default();
    if w.is_empty() {
        l.push("Nothing waits.".into());
    } else {
        l.push("Waiting, in order:".into());
        l.extend(w.iter().map(|x| format!("- {}", job_line(x, at, n))));
    }
    l.join("\n")
}
pub fn launch() -> &'static str {
    let set = |v: &str| std::env::var_os(v).is_some_and(|v| !v.is_empty());
    let e = ["NIRI_SOCKET", "HYPRLAND_INSTANCE_SIGNATURE", "SWAYSOCK"];
    LAUNCH[if util::systemd() { 0 } else { 1 + e.iter().position(|v| set(v)).unwrap_or(3) }]
}
pub async fn call(tool: &str, s: &dyn Session) -> Value {
    mcp_result(ci(tool, s).await)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn all() {
        let q = Queue::new(&toml::Table::new());
        let w = json!([{"agent": "a", "pid": 5, "cmd": "x", "device": "/dev/kfd", "since": 0.0}]);
        let sn = |t: f64, w: Value| json!({"t": t, "holder": null, "waiters": w});
        let asked = std::cell::Cell::new(0);
        let n = || {
            asked.set(asked.get() + 1);
            HashMap::new()
        };
        assert!(q.news(&sn(10.0, w.clone()), n).is_empty());
        assert_eq!(asked.get(), 0, "no news, no names");
        assert_eq!(q.news(&sn(700.0, w.clone()), n).len(), 1);
        assert!(q.news(&sn(710.0, w.clone()), n).is_empty(), "told once");
        assert_eq!(asked.get(), 1);
        assert!(q.news(&sn(720.0, json!([])), n).is_empty());
        assert!(q.t.lock().unwrap().is_empty(), "the waiter left");
        use seimei_core::events::EventLog;
        use seimei_core::push::{Fcm, Push, WebPush};
        let dir = std::env::temp_dir().join(format!("seimei-queue-free-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let rule = json!([{"id": "w1", "trigger": "queue_free", "target": "", "title": "t", "body": "", "level": "normal", "key": null, "reply": false, "repeat": true, "created": 1, "expires": 9e12}]);
        std::fs::write(dir.join("watches.json"), rule.to_string()).unwrap();
        let ev = Arc::new(EventLog::open(&dir.join("events.jsonl")).unwrap());
        let push = Push::new(ev, None, Fcm::new(dir.join("fcm.json")), WebPush::new(dir.join("vapid.pem"), "x"));
        let told = Arc::new(Mutex::new(0));
        let t = told.clone();
        let ws = Watches::new(&dir.join("watches.json"), push, Box::new(move |_| *t.lock().unwrap() += 1));
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        rt.block_on(async {
            q.watch(&ws, &dir).await;
            assert_eq!(*told.lock().unwrap(), 0, "another daemon may hold the queue");
            q.g.serving.store(true, Ordering::Relaxed);
            q.watch(&ws, &dir).await;
            assert_eq!(*told.lock().unwrap(), 1);
        });
        let _ = std::fs::remove_dir_all(&dir);
    }
}
