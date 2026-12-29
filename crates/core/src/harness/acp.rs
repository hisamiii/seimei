//! ACP and Codex session adapter producing unified harness events.

use std::collections::{HashMap, VecDeque};
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use seimei_proto::acp::{self, Event, Update};
use seimei_proto::{BoxFuture, Permission, PermissionRequest, codex};
use serde_json::{Map, Value, json};

use super::{Callbacks, Ev, Fut, Harness, Role, Spec, TurnEnd};
use crate::util::sh_quote;
use crate::workers::{THREAD_TOOLS, first_line};

const AGY_TEXT_IDLE: Duration = Duration::from_millis(1500);
const STEER_STREAM_GRACE: Duration = Duration::from_millis(500);

const FILE_KEYS: [&str; 6] = ["file_path", "path", "abs_path", "Path", "TargetFile", "AbsolutePath"];
const DENY_KEYS: [&str; 9] = [
    "file_path",
    "path",
    "abs_path",
    "Path",
    "TargetFile",
    "AbsolutePath",
    "SearchPath",
    "SearchDirectory",
    "DirectoryPath",
];
const DESTRUCTIVE: [&str; 14] = [
    "rm -rf",
    "rm -fr",
    "git push --force",
    "git push -f",
    "git reset --hard",
    "mkfs",
    "dd if=",
    "shutdown",
    "reboot",
    "poweroff",
    "systemctl ",
    "rc-service ",
    "sudo ",
    "doas ",
];

struct AgyHook {
    root: Option<PathBuf>,
    sid: String,
    checkpoints: usize,
    settled_step: Option<u64>,
    idle_settled: bool,
    idle_flush_after: Duration,
}

impl AgyHook {
    async fn init(sid: String) -> Self {
        let mut h = Self {
            root: None,
            sid,
            checkpoints: 0,
            settled_step: None,
            idle_settled: false,
            idle_flush_after: AGY_TEXT_IDLE,
        };
        (h.checkpoints, h.settled_step) = h
            .run(|r, s| (crate::agy::checkpoint_count(r, s), crate::agy::last_settled_planner_step(r, s)))
            .await
            .unwrap_or((0, None));
        h
    }
    async fn run<T: Send + 'static>(&self, f: impl FnOnce(Option<&Path>, &str) -> T + Send + 'static) -> Option<T> {
        let (root, sid) = (self.root.clone(), self.sid.clone());
        tokio::task::spawn_blocking(move || f(root.as_deref(), &sid)).await.ok()
    }
}

pub struct Session {
    client: acp::Client,
    label: String,
    queue: VecDeque<Ev>,
    prompt: Option<String>,
    turn: bool,
    steers: usize,
    stopping: bool,
    steer_cancel: bool,
    waiting: Vec<(String, Vec<(String, String)>)>,
    reply: String,
    thought: String,
    thinking: bool,
    usage: Option<Value>,
    model: String,
    account: Option<String>,
    agy: Option<AgyHook>,
    compacting: bool,
    last_text_at: Option<tokio::time::Instant>,
    idle_deadline: Option<tokio::time::Instant>,
    deferred_steps: usize,
    steer_stream_grace: Duration,
}

#[derive(serde::Deserialize)]
struct AccountEnv {
    account: Option<String>,
    #[serde(default)]
    env: Vec<(String, String)>,
    #[serde(default)]
    env_remove: Vec<String>,
    #[serde(default)]
    note: String,
    error: Option<String>,
}

async fn account_env(cmd: &str, want: &str) -> Result<AccountEnv, String> {
    let mut proc = tokio::process::Command::new(cmd);
    proc.args(["env", "--account", want, "--json"]).kill_on_drop(true);
    let out = tokio::time::timeout(Duration::from_secs(30), proc.output())
        .await
        .map_err(|_| format!("account helper {cmd} timed out"))?
        .map_err(|e| format!("account helper {cmd} did not run: {e}"))?;
    if !out.status.success() {
        return Err(format!("account helper {cmd} failed: {}", String::from_utf8_lossy(&out.stderr).trim()));
    }
    let picked: AccountEnv =
        serde_json::from_slice(&out.stdout).map_err(|e| format!("account helper {cmd} answered invalid JSON: {e}"))?;
    if let Some(err) = picked.error.as_deref().filter(|e| !e.is_empty()) {
        return Err(format!("account helper {cmd}: {err}"));
    }
    Ok(picked)
}

pub(crate) fn is_transient_load_error(msg: &str) -> bool {
    let low = msg.to_ascii_lowercase();
    [
        "network",
        "offline",
        "enotfound",
        "eai_again",
        "enetunreach",
        "ehostunreach",
        "econnrefused",
        "econnreset",
        "etimedout",
        "dns",
        "connection refused",
        "connection reset",
        "timed out",
        "timeout",
        "unavailable",
        "unreachable",
        "502",
        "503",
        "504",
        "mcp",
        "fetch failed",
        "socket hang up",
        "broken pipe",
    ]
    .iter()
    .any(|n| low.contains(n))
}

impl Session {
    pub async fn connect(spec: Spec) -> Result<Session, String> {
        let a = spec.agent.clone().expect("an ACP agent");
        let is_dispatcher = matches!(spec.role, Role::Dispatcher { .. });
        let own_name = match spec.role {
            Role::Dispatcher { .. } => Some("seimei"),
            Role::Worker | Role::Thread => Some("shikigami"),
        };
        let (mut http, mut stdio) = (Map::new(), Map::new());
        if let Some(own) = own_name {
            http.insert(own.into(), Value::Object(spec.own_server.clone()));
            stdio.insert(own.into(), Value::Object(spec.own_stdio_server.clone()));
        }
        http.extend(spec.mcp_servers.clone());
        stdio.extend(spec.mcp_stdio_servers.clone());
        let (mut env, mut env_remove, mut account) = (spec.env.clone(), vec![], None);
        env.extend(a.env);
        if let Some(cmd) = a.account_command.as_deref() {
            let picked = account_env(cmd, spec.account.as_deref().unwrap_or("auto")).await?;
            (env_remove, account) = (picked.env_remove, picked.account);
            env.extend(picked.env);
            if !picked.note.is_empty() {
                eprintln!("seimei: {}: account helper: {}", spec.label, picked.note);
            }
        }
        let model = match (spec.explicit_model.as_ref(), a.model.as_ref()) {
            (Some(m), _) if a.models.is_empty() || a.models.iter().any(|x| x == m) => Some(m.clone()),
            (_, Some(m)) => Some(m.clone()),
            _ => None,
        };
        let is_agy = crate::agy::is_binary(Path::new(&a.command));
        let agent_name = Path::new(&a.command)
            .file_name()
            .and_then(|n| n.to_str())
            .filter(|n| !n.is_empty())
            .unwrap_or(&a.protocol)
            .to_string();
        let mut opts = acp::Options {
            program: a.command.into(),
            args: a.args,
            cwd: spec.cwd.clone(),
            env,
            env_remove,
            mcp_servers: acp_servers(stdio),
            mcp_http_servers: acp_servers(http),
            load: (!spec.fresh).then(|| spec.session.clone()),
            model: model.clone(),
            instructions: (a.protocol == "codex" && is_dispatcher).then(|| spec.prompt.clone()),
        };
        let mut own = spec.allowed_tools.clone();
        if let Some(name) = own_name {
            own.insert(0, format!("mcp__{name}"));
        }
        let open = async |opts: &acp::Options| {
            let side: Arc<dyn acp::Handler> = Arc::new(AcpSide { cb: spec.handler.clone(), own: own.clone() });
            if a.protocol == "codex" {
                codex::connect(opts.clone(), side).await
            } else {
                acp::Client::connect(opts.clone(), side).await
            }
        };
        let mut client = match open(&opts).await {
            Ok(c) => c,
            Err(acp::Error::Unsupported(e)) if is_dispatcher && opts.load.is_some() => {
                eprintln!("seimei: {}: session {} unsupported ({e}); starting a new one", spec.label, spec.session);
                opts.load = None;
                open(&opts).await.map_err(|e| e.to_string())?
            }
            Err(acp::Error::Refused(e)) if is_dispatcher && opts.load.is_some() && !is_transient_load_error(&e) => {
                eprintln!("seimei: {}: session {} did not load ({e}); starting a new one", spec.label, spec.session);
                opts.load = None;
                open(&opts).await.map_err(|e| e.to_string())?
            }
            Err(e) => return Err(e.to_string()),
        };
        client.drain();
        let prompt = (opts.load.is_none() && opts.instructions.is_none()).then_some(spec.prompt);
        let model = model
            .or_else(|| client.session["models"]["currentModelId"].as_str().map(String::from))
            .or_else(|| acp::current_config_model(&client.session))
            .or_else(|| client.session["model"].as_str().map(String::from))
            .unwrap_or_else(|| if a.protocol == "codex" { "codex".into() } else { agent_name });
        let agy = if is_agy { Some(AgyHook::init(client.session_id.clone()).await) } else { None };
        Ok(Session {
            client,
            label: spec.label,
            queue: VecDeque::new(),
            prompt,
            turn: false,
            steers: 0,
            stopping: false,
            steer_cancel: false,
            waiting: vec![],
            reply: String::new(),
            thought: String::new(),
            thinking: false,
            usage: None,
            model,
            account,
            agy,
            compacting: false,
            last_text_at: None,
            idle_deadline: None,
            deferred_steps: 0,
            steer_stream_grace: STEER_STREAM_GRACE,
        })
    }

    fn can_steer(&self) -> bool {
        self.agy.is_some() || self.client.supports_steer()
    }

    fn try_steer_cancel(&mut self, allow_empty: bool) {
        if self.steer_cancel || self.waiting.is_empty() {
            return;
        }
        let names = self.client.inflight_tool_names();
        if (names.is_empty() && allow_empty)
            || (!names.is_empty() && names.iter().all(|n| n.to_lowercase().contains("wait")))
        {
            self.steer_cancel = true;
            let _ = self.client.cancel();
        }
    }

    fn start(&mut self, text: &str, images: &[(String, String)]) -> Result<(), String> {
        let mut text = self.prompt.as_deref().map_or_else(|| text.to_string(), |p| format!("{p}\n\n{text}"));
        let (mut blocks, mut missed) = (vec![], 0usize);
        for (kind, data) in images {
            if kind.starts_with("audio/") && self.client.takes_audio() {
                blocks.push(json!({"type": "audio", "mimeType": kind, "data": data}));
            } else if !kind.starts_with("audio/") && self.client.takes_images() {
                blocks.push(json!({"type": "image", "mimeType": kind, "data": data}));
            } else if !kind.starts_with("audio/") {
                missed += 1;
            }
        }
        if missed > 0 {
            text = format!("[The user attached {missed} photo(s), which this agent cannot see.]\n{text}");
        }
        let sent = if blocks.is_empty() {
            self.client.prompt_text(&text)
        } else {
            blocks.push(json!({"type": "text", "text": text}));
            self.client.prompt(blocks)
        };
        sent.map_err(|e| e.to_string())?;
        (self.prompt, self.stopping) = (None, false);
        if let Some(a) = self.agy.as_mut() {
            a.idle_settled = false;
        }
        if self.turn {
            self.steers += 1;
            self.arm_idle_check();
            return Ok(());
        }
        self.said();
        self.flush_thought();
        self.turn = true;
        self.queue.push_back(Ev::Step);
        Ok(())
    }

    fn can_idle_settle(&self) -> bool {
        self.agy.is_some()
            && self.turn
            && self.steers == 0
            && !self.compacting
            && !self.stopping
            && !self.reply.trim().is_empty()
    }

    fn arm_idle_check(&mut self) {
        let base = self.last_text_at.unwrap_or_else(tokio::time::Instant::now);
        self.idle_deadline = if self.deferred_steps > 0 {
            Some(base + self.steer_stream_grace)
        } else if self.can_idle_settle() {
            Some(base + self.agy.as_ref().unwrap().idle_flush_after)
        } else {
            None
        };
    }

    async fn flush_deferred_steps(&mut self) {
        let n = std::mem::take(&mut self.deferred_steps);
        if n == 0 {
            return;
        }
        self.said();
        self.flush_thought();
        self.push_usage().await;
        self.queue.extend(std::iter::repeat_with(|| Ev::Step).take(n));
        self.arm_idle_check();
    }

    fn wake_turn(&mut self) {
        if !self.turn {
            if let Some(a) = self.agy.as_mut() {
                a.idle_settled = false;
            }
            self.turn = true;
            self.queue.push_back(Ev::Step);
        }
    }

    async fn boundary(&mut self, wake: bool) {
        if wake {
            self.wake_turn();
        }
        self.flush_deferred_steps().await;
        self.said();
        self.flush_thought();
    }

    async fn on_idle_deadline(&mut self) {
        self.idle_deadline = None;
        if self.deferred_steps > 0 {
            self.flush_deferred_steps().await;
            return;
        }
        if !self.can_idle_settle() {
            return;
        }
        let (reply, agy) = (self.reply.clone(), self.agy.as_ref().unwrap());
        let settled = agy.run(move |r, s| crate::agy::settled_planner_step(r, s, &reply)).await.flatten();
        let Some(step_idx) = settled.filter(|&idx| Some(idx) != agy.settled_step) else {
            self.idle_deadline = Some(tokio::time::Instant::now() + agy.idle_flush_after);
            return;
        };
        let a = self.agy.as_mut().unwrap();
        (a.settled_step, a.idle_settled) = (Some(step_idx), true);
        self.said();
        self.flush_thought();
        self.turn = false;
        self.push_usage().await;
        self.queue.push_back(Ev::End(TurnEnd::default()));
    }

    async fn push_usage(&mut self) {
        let sid = self.client.session_id.clone();
        if let Some(agy) = self.agy.as_ref() {
            self.usage = None;
            if let Some(Some(u)) = agy.run(crate::agy::session_usage).await {
                self.queue.push_back(Ev::Usage(sid, Some(u)));
            }
        } else if let Some(u) = self.usage.take() {
            self.queue.push_back(Ev::Usage(sid, Some(model_usage(&u, &self.model))));
        }
    }

    fn said(&mut self) {
        let text = std::mem::take(&mut self.reply);
        self.last_text_at = None;
        if self.deferred_steps == 0 {
            self.idle_deadline = None;
        }
        if !text.trim().is_empty() {
            self.queue.push_back(Ev::Reply(text));
        }
    }

    fn flush_thought(&mut self) {
        self.thinking = false;
        let text = std::mem::take(&mut self.thought);
        if !text.trim().is_empty() {
            self.queue.push_back(Ev::Update(text.trim().to_string()));
        }
    }

    async fn read(&mut self, ev: Event) {
        match ev {
            Event::Update(Update::Text(t)) => {
                if !t.is_empty() {
                    self.wake_turn();
                }
                self.flush_thought();
                self.reply.push_str(&t);
                if !t.is_empty() {
                    self.last_text_at = Some(tokio::time::Instant::now());
                    self.arm_idle_check();
                }
                self.queue.push_back(Ev::Text(t));
            }
            Event::Update(Update::Thought(t)) => {
                if !self.thinking {
                    if t.trim().is_empty() {
                        return;
                    }
                    self.wake_turn();
                    self.flush_deferred_steps().await;
                    self.said();
                    self.thinking = true;
                    self.queue.push_back(Ev::Thinking);
                }
                self.thought.push_str(&t);
            }
            Event::Update(Update::ToolCall(t)) => {
                self.boundary(true).await;
                let (name, input) = shaped(&t);
                let display = Some(tool_line(&t, &name, &input));
                self.queue.push_back(Ev::Tool { id: t.id, name, input, display, agent: None });
            }
            Event::Update(Update::ToolCallUpdate(t)) if matches!(t.status.as_str(), "completed" | "failed") => {
                self.boundary(true).await;
                self.queue.push_back(Ev::Result { id: t.id, text: t.content.join("\n"), error: t.status == "failed" });
                self.try_steer_cancel(true);
            }
            Event::Update(Update::Plan(entries)) => {
                self.boundary(true).await;
                self.queue.push_back(Ev::Plan(entries));
            }
            Event::Update(Update::Compacted) => {
                self.boundary(false).await;
                self.queue.push_back(Ev::Compacted);
            }
            Event::Update(Update::Usage(u)) => self.usage = Some(u),
            Event::Update(Update::RateLimits(snap)) => self.queue.extend(windows(&snap).into_iter().map(Ev::RateLimit)),
            Event::Update(_) => {}
            Event::Superseded(end) => {
                if let Err(e) = &end {
                    eprintln!("seimei: {}: a superseded prompt failed: {e}", self.label);
                }
                if self.steers == 0 {
                    return;
                }
                self.steers -= 1;
                if !self.reply.trim().is_empty()
                    && self.last_text_at.is_some_and(|t| t.elapsed() <= self.steer_stream_grace)
                {
                    self.deferred_steps += 1;
                    self.arm_idle_check();
                    return;
                }
                self.said();
                self.flush_thought();
                self.push_usage().await;
                self.queue.push_back(Ev::Step);
                self.arm_idle_check();
            }
            Event::TurnEnd(end) => {
                let idle_settled = self.agy.as_mut().is_some_and(|a| std::mem::take(&mut a.idle_settled));
                self.idle_deadline = None;
                if !self.turn
                    && idle_settled
                    && self.waiting.is_empty()
                    && self.reply.trim().is_empty()
                    && self.thought.trim().is_empty()
                {
                    return;
                }
                self.flush_deferred_steps().await;
                if std::mem::take(&mut self.steers) > 0 {
                    self.queue.push_back(Ev::Step);
                }
                let steer_cancelled = std::mem::take(&mut self.steer_cancel) && end.as_deref() == Ok("cancelled");
                let cancelled =
                    std::mem::take(&mut self.stopping) || (end.as_deref() == Ok("cancelled") && !steer_cancelled);
                let succeeded = !cancelled && end.as_deref() == Ok("end_turn");
                if succeeded && self.reply.trim().is_empty() && !self.thought.trim().is_empty() {
                    self.thinking = false;
                    self.reply = format!(
                        "[the agent produced only thinking, no visible reply]\n{}",
                        std::mem::take(&mut self.thought).trim()
                    );
                }
                self.said();
                self.flush_thought();
                self.turn = false;
                if let Some(agy) = self.agy.as_mut() {
                    let (cp, settled) = agy
                        .run(|r, s| (crate::agy::checkpoint_count(r, s), crate::agy::last_settled_planner_step(r, s)))
                        .await
                        .unwrap_or((agy.checkpoints, agy.settled_step));
                    if let Some(idx) = settled {
                        agy.settled_step = Some(idx);
                    }
                    if cp > agy.checkpoints || (std::mem::take(&mut self.compacting) && succeeded) {
                        agy.checkpoints = cp;
                        self.queue.push_back(Ev::Compacted);
                    }
                }
                self.push_usage().await;
                if (succeeded || steer_cancelled) && !self.waiting.is_empty() {
                    let waiting = std::mem::take(&mut self.waiting);
                    let n = waiting.len();
                    let text = waiting.iter().map(|(t, _)| t.as_str()).collect::<Vec<_>>().join("\n\n");
                    let images: Vec<_> = waiting.into_iter().flat_map(|(_, i)| i).collect();
                    self.queue.push_back(Ev::End(TurnEnd { continuing: true, ..TurnEnd::default() }));
                    if let Err(e) = self.start(&text, &images) {
                        let what = if n == 1 { "message" } else { "messages" };
                        self.queue.push_back(Ev::End(TurnEnd {
                            error: Some(format!("the {what} sent during the turn did not go ({e})")),
                            dropped: n,
                            ..TurnEnd::default()
                        }));
                    }
                } else {
                    let dropped = std::mem::take(&mut self.waiting).len();
                    let error = match end {
                        Ok(r) if r == "end_turn" => None,
                        Ok(r) | Err(r) => Some(r),
                    };
                    self.queue.push_back(Ev::End(TurnEnd { error, dropped, ..TurnEnd::default() }));
                }
            }
            Event::Unreadable(line) => {
                eprintln!("seimei: {}: unreadable line: {}", self.label, crate::util::chars(&line, 200))
            }
        }
    }
}

impl Harness for Session {
    fn pid(&self) -> Option<u32> {
        self.client.pid()
    }
    fn session_id(&self) -> String {
        self.client.session_id.clone()
    }
    fn account(&self) -> Option<String> {
        self.account.clone()
    }
    fn resumes(&self) -> bool {
        self.client.resumes()
    }
    fn takes_audio(&self) -> bool {
        self.client.takes_audio()
    }
    fn can_steer(&self) -> bool {
        Session::can_steer(self)
    }
    fn active_model(&self) -> Option<String> {
        Some(self.model.clone()).filter(|m| !m.is_empty())
    }
    fn available_models(&self) -> Vec<String> {
        acp::available_config_models(&self.client.session)
    }
    fn uses_http_mcp(&self) -> bool {
        self.client.uses_http_mcp()
    }

    fn send(&mut self, text: &str, images: &[(String, String)]) -> Result<(), String> {
        if self.turn && !self.can_steer() {
            self.waiting.push((text.to_string(), images.to_vec()));
            self.try_steer_cancel(false);
            return Ok(());
        }
        self.start(text, images)
    }

    fn recv(&mut self) -> Fut<'_, Option<Ev>> {
        Box::pin(async move {
            loop {
                if let Some(ev) = self.queue.pop_front() {
                    return Some(ev);
                }
                let deadline = self.idle_deadline;
                tokio::select! {
                    biased;
                    ev = self.client.recv() => self.read(ev?).await,
                    _ = tokio::time::sleep_until(deadline.unwrap_or_else(crate::util::far)), if deadline.is_some() => self.on_idle_deadline().await,
                }
            }
        })
    }

    fn interrupt(&mut self) -> Fut<'_, Result<(), String>> {
        (self.stopping, self.steer_cancel, self.idle_deadline) = (self.turn, false, None);
        self.waiting.clear();
        Box::pin(async move { self.client.cancel().map_err(|e| e.to_string()) })
    }

    fn compact(&mut self) -> Fut<'_, Result<(), String>> {
        if self.agy.is_none() {
            return Box::pin(async { Err("the agent compacts by itself".into()) });
        }
        self.compacting = true;
        let res = self.start("/compact", &[]);
        if res.is_err() {
            self.compacting = false;
        }
        Box::pin(async move { res })
    }

    fn context_used(&mut self) -> Fut<'_, Result<i64, String>> {
        let Some(agy) = self.agy.as_ref() else { return Box::pin(async { Ok(0) }) };
        let (root, sid) = (agy.root.clone(), agy.sid.clone());
        Box::pin(async move {
            Ok(tokio::task::spawn_blocking(move || crate::agy::context_used(root.as_deref(), &sid)).await.unwrap_or(0))
        })
    }

    fn set_model(&mut self, model: &str) -> Fut<'_, Result<(), String>> {
        let model = model.to_string();
        Box::pin(async move {
            self.client.set_model(&model).await.map_err(|e| e.to_string())?;
            self.model = model;
            Ok(())
        })
    }

    fn clear_queued(&mut self) -> usize {
        self.steer_cancel = false;
        std::mem::take(&mut self.waiting).len()
    }

    fn close(&mut self) -> Fut<'_, ()> {
        Box::pin(async move {
            self.client.close().await;
        })
    }
}

pub(crate) fn model_usage(u: &Value, model: &str) -> Value {
    let t = if u["total"].is_object() { &u["total"] } else { u };
    let n = |k: &str| t[k].as_i64().unwrap_or(0);
    let cached = t["cachedInputTokens"].as_i64().or_else(|| t["cachedReadTokens"].as_i64()).unwrap_or(0);
    let write = t["cacheWriteInputTokens"].as_i64().or_else(|| t["cachedWriteTokens"].as_i64()).unwrap_or(0);
    json!({model: {"inputTokens": (n("inputTokens") - cached).max(0), "outputTokens": n("outputTokens"), "cacheReadInputTokens": cached, "cacheCreationInputTokens": write}})
}

fn windows(snap: &Value) -> Vec<Value> {
    let reached = !snap["rateLimitReachedType"].is_null();
    ["primary", "secondary"]
        .iter()
        .map(|k| &snap[*k])
        .filter(|w| w["usedPercent"].is_number())
        .map(|w| {
            let used = w["usedPercent"].as_f64().unwrap_or(0.0);
            let name = match w["windowDurationMins"].as_i64() {
                Some(300) => "Codex 5-hour".into(),
                Some(10080) => "Codex weekly".into(),
                Some(m) => format!("Codex {m}-minute"),
                None => "Codex".into(),
            };
            json!({"rateLimitType": name, "status": if reached && used >= 100.0 { "rejected" } else { "allowed" }, "utilization": used / 100.0, "resetsAt": w["resetsAt"]})
        })
        .collect()
}

fn acp_servers(servers: Map<String, Value>) -> Vec<acp::McpServer> {
    let strs = |v: &Value| v.as_array().into_iter().flatten().filter_map(|x| x.as_str().map(String::from)).collect();
    let pairs = |v: &Value| {
        v.as_object().into_iter().flatten().filter_map(|(k, v)| v.as_str().map(|v| (k.clone(), v.into()))).collect()
    };
    servers
        .into_iter()
        .filter_map(|(name, e)| {
            if let Some(url) = e["url"].as_str() {
                Some(acp::McpServer::Http { name, url: url.into(), headers: pairs(&e["headers"]) })
            } else {
                Some(acp::McpServer::Stdio {
                    name,
                    command: e["command"].as_str()?.into(),
                    args: strs(&e["args"]),
                    env: pairs(&e["env"]),
                })
            }
        })
        .collect()
}

fn mcp_name(raw: &str) -> Option<String> {
    let n = raw.trim().strip_prefix("Run ").unwrap_or(raw.trim());
    if n.starts_with("mcp__") {
        return Some(n.into());
    }
    let (server, tool) = n.strip_prefix("mcp_")?.split_once('_')?;
    (!server.is_empty() && !tool.is_empty()).then(|| format!("mcp__{server}__{tool}"))
}

pub fn shaped(t: &acp::ToolCall) -> (String, Value) {
    let raw = t.input.clone().unwrap_or(json!({}));
    if let Some(mcp) = mcp_name(&t.name).or_else(|| mcp_name(&t.title)) {
        return (mcp, raw);
    }
    let (named, label) =
        (matches!(t.kind.as_str(), "other" | ""), if !t.name.is_empty() { t.name.as_str() } else { t.title.as_str() });
    let kind = match label.to_lowercase().as_str() {
        "bash" | "shell" | "run_command" if named => "execute",
        "write" | "edit" | "str_replace_editor" | "edit_file" | "write_file" if named => "edit",
        "read" | "read_image" | "read_file" if named => "read",
        "web_fetch" if named => "fetch",
        "grep" | "grep_search" if named => return ("Grep".into(), raw),
        "glob" | "find_by_name" if named => return ("Glob".into(), raw),
        "web_search" | "search_web" if named => return ("WebSearch".into(), raw),
        _ if named && !label.is_empty() => return (label.into(), raw),
        _ => t.kind.as_str(),
    };
    let s = |k: &str| raw[k].as_str().filter(|v| !v.is_empty()).map(String::from);
    let path = FILE_KEYS.iter().find_map(|k| s(k));
    let cmd = match raw.get("command").filter(|v| !v.is_null()).or_else(|| raw.get("CommandLine")) {
        Some(Value::String(c)) => Some(c.clone()),
        Some(Value::Array(a)) => {
            let argv: Vec<&str> = a.iter().filter_map(Value::as_str).collect();
            let shell = |p: &str| ["sh", "bash", "zsh", "dash"].contains(&p.rsplit('/').next().unwrap_or(p));
            match argv.as_slice() {
                [sh, flag, script] if shell(sh) && ["-c", "-lc"].contains(flag) => Some((*script).into()),
                _ if argv.len() == a.len() && !a.is_empty() => {
                    Some(argv.iter().map(|w| sh_quote(w)).collect::<Vec<_>>().join(" "))
                }
                _ => None,
            }
        }
        _ => None,
    }
    .map(|c| s("workdir").map_or(c.clone(), |wd| format!("cd {} && {c}", sh_quote(&wd))));
    match (kind, cmd, path) {
        ("execute", Some(c), _) => ("Bash".into(), json!({"command": c})),
        ("edit" | "delete" | "move", _, Some(p)) => ("Write".into(), json!({"file_path": p})),
        ("read" | "search", _, Some(p)) => ("Read".into(), json!({"file_path": p})),
        ("search", _, None) if s("query").or_else(|| s("Query")).is_some() => ("WebSearch".into(), raw),
        ("fetch", _, _) if s("url").or_else(|| s("Url")).is_some() => {
            ("WebFetch".into(), json!({"url": s("url").or_else(|| s("Url"))}))
        }
        (kind, _, _) => (if kind.is_empty() { "tool".into() } else { kind.into() }, raw),
    }
}

fn tool_line(t: &acp::ToolCall, shaped_name: &str, shaped_input: &Value) -> (String, String) {
    if !matches!(t.kind.as_str(), "other" | "") {
        return (t.kind.clone(), t.title.clone());
    }
    let on = ["command", "file_path", "url", "pattern", "query"].iter().find_map(|k| shaped_input[k].as_str());
    (
        if shaped_name.is_empty() { "tool".into() } else { shaped_name.into() },
        on.map_or_else(|| t.title.clone(), |v| first_line(v, 160)),
    )
}

#[derive(Debug, PartialEq)]
pub enum Mode {
    Allow,
    Deny(String),
    Card,
}

fn own_or_read(tool: &str, own: &[String]) -> bool {
    own.iter().any(|p| tool.strip_prefix(p.as_str()).is_some_and(|r| r.is_empty() || r.starts_with("__")))
        || matches!(tool, "Read" | "Grep" | "Glob" | "job_output" | "job_kill")
}

fn resolved_paths<'a>(input: &'a Value, cwd: &'a Path, keys: &'a [&'a str]) -> impl Iterator<Item = PathBuf> + 'a {
    keys.iter().filter_map(move |k| {
        let p = PathBuf::from(crate::paths::expand(input[*k].as_str().filter(|s| !s.is_empty())?));
        Some(if p.is_absolute() { p } else { cwd.join(p) })
    })
}

fn clean_path(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for c in path.components() {
        match c {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            o => out.push(o.as_os_str()),
        }
    }
    out
}

fn path_denied(input: &Value, cwd: &Path, denied: &[String]) -> bool {
    !denied.is_empty() && resolved_paths(input, cwd, &DENY_KEYS).any(|p| crate::permissions::path_denied(&p, denied))
}

fn path_in_workspace(input: &Value, cwd: &Path) -> bool {
    let root = clean_path(cwd);
    let mut paths = resolved_paths(input, cwd, &FILE_KEYS).peekable();
    paths.peek().is_some() && paths.all(|p| clean_path(&p).starts_with(&root))
}

pub fn acp_mode(mode: &str, tool: &str, own: &[String]) -> Mode {
    if own_or_read(tool, own) {
        return Mode::Allow;
    }
    if matches!(tool, "execute" | "edit" | "delete" | "move" | "read" | "search" | "fetch" | "tool") {
        return Mode::Card;
    }
    match mode {
        "bypassPermissions" => Mode::Allow,
        "acceptEdits" if tool == "Write" => Mode::Allow,
        "dontAsk" => Mode::Deny("allowed-only mode permits pre-approved tools only".into()),
        "plan" => Mode::Deny("plan mode permits read-only tools until the plan is approved".into()),
        _ => Mode::Card,
    }
}

pub fn acp_worker_mode(mode: &str, tool: &str, input: &Value, cwd: &Path, own: &[String], denied: &[String]) -> Mode {
    if path_denied(input, cwd, denied) {
        return Mode::Deny("path is in [approvals] deny_paths".into());
    }
    if mode == "auto" {
        if own_or_read(tool, own) {
            return Mode::Allow;
        }
        return match tool {
            "Write" if path_in_workspace(input, cwd) => Mode::Allow,
            "Bash" => match input["command"].as_str().unwrap_or("") {
                cmd if !cmd.is_empty() && !DESTRUCTIVE.iter().any(|p| cmd.to_ascii_lowercase().contains(p)) => {
                    Mode::Allow
                }
                _ => Mode::Card,
            },
            _ => Mode::Card,
        };
    }
    acp_mode(mode, tool, own)
}

pub fn acp_thread_mode(tool: &str, input: &Value, cwd: &Path, denied: &[String], own: &[String]) -> Mode {
    if own.iter().any(|o| o == tool) {
        Mode::Allow
    } else if !THREAD_TOOLS.contains(&tool) {
        Mode::Deny("workspaces are read-only directly; summon a shikigami for edits or commands".into())
    } else if path_denied(input, cwd, denied) {
        Mode::Deny("that path is denied".into())
    } else {
        Mode::Allow
    }
}

struct AcpSide {
    cb: Arc<dyn Callbacks>,
    own: Vec<String>,
}

impl acp::Handler for AcpSide {
    fn permission(&self, req: acp::PermissionRequest) -> BoxFuture<acp::Outcome> {
        let (cb, own) = (self.cb.clone(), self.own.clone());
        Box::pin(async move {
            let pick = |kind: &str| req.options.iter().find(|o| o.kind == kind).map(|o| o.id.clone());
            // Never pick allow_always: seimei must stay in control of every rule.
            let reject = pick("reject_once").map_or(acp::Outcome::Cancelled, acp::Outcome::Selected);
            let Some(allow) = pick("allow_once") else { return reject };
            let (tool, input) = shaped(&req.tool);
            match cb.check_acp(&tool, &input, &own) {
                Mode::Allow => return acp::Outcome::Selected(allow),
                Mode::Deny(why) => {
                    cb.denied_acp(&tool, &why);
                    return reject;
                }
                Mode::Card => {}
            }
            let ask = PermissionRequest {
                tool_name: tool,
                input,
                tool_use_id: Some(req.tool.id.clone()),
                description: Some(req.tool.title.clone()).filter(|t| !t.is_empty()),
                ..PermissionRequest::default()
            };
            match cb.acp_card(ask).await {
                Permission::Allow { .. } => acp::Outcome::Selected(allow),
                Permission::Deny { .. } => reject,
            }
        })
    }

    fn spawned(&self, pid: u32) {
        self.cb.spawned(pid);
    }

    fn questions(&self, qs: Vec<acp::Question>) -> BoxFuture<HashMap<String, Vec<String>>> {
        let cb = self.cb.clone();
        Box::pin(async move {
            if qs.is_empty() {
                return HashMap::new();
            }
            let asked: Vec<Value> = qs
                .iter()
                .map(|q| {
                    let opts: Vec<Value> =
                        q.options.iter().map(|(l, d)| json!({"label": l, "description": d})).collect();
                    json!({"question": q.question, "header": q.header, "options": opts})
                })
                .collect();
            let Permission::Allow { updated_input: Some(got), .. } = cb.ask(json!({"questions": asked})).await else {
                return HashMap::new();
            };
            qs.into_iter().filter_map(|q| Some((q.id, vec![got["answers"][&q.question].as_str()?.into()]))).collect()
        })
    }
}
