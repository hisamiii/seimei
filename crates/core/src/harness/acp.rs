//! A session on an ACP agent or `codex app-server`: one prompt at a time, the system prompt in a new session's first prompt (or Codex developer instructions), and the agent's updates as [`Ev`]s.

use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use seimei_proto::acp::{self, Event, Update};
use seimei_proto::{BoxFuture, Permission, PermissionRequest, codex};
use serde_json::{Map, Value, json};

use super::{Callbacks, Ev, Fut, Harness, Role, Spec, TurnEnd};
use crate::util::sh_quote;
use crate::workers::{THREAD_TOOLS, first_line};

/// Idle pause after the last text chunk before checking whether an Antigravity turn has settled while a background task holds `session/prompt` open.
const AGY_TEXT_IDLE: Duration = Duration::from_millis(1500);
/// Grace window after a text chunk during which `Superseded` defers flushing until a non-text boundary or idle pause.
const STEER_STREAM_GRACE: Duration = Duration::from_millis(500);

pub struct Session {
    client: acp::Client,
    label: String,
    queue: VecDeque<Ev>,
    /// seimei's system prompt, until a new session's first prompt carries it.
    prompt: Option<String>,
    /// A prompt runs: what is sent meanwhile waits for its end.
    turn: bool,
    /// Steers sent mid-turn whose superseded prompt has not answered yet: each answer is the steer's model step.
    steers: usize,
    /// Interrupt was requested for the active turn; waiting messages are dropped on turn end.
    stopping: bool,
    /// A steer triggered session/cancel on a non-steerable agent; the cancelled turn's end delivers waiting messages instead of dropping them.
    steer_cancel: bool,
    waiting: Vec<(String, Vec<(String, String)>)>,
    /// The reply so far, whole once something else comes.
    reply: String,
    /// The thought so far, whole once something else comes.
    thought: String,
    thinking: bool,
    /// Codex's latest token use of the thread, for the turn's end, and the model it runs.
    usage: Option<Value>,
    model: String,
    /// The login account a pool helper picked, when the agent has account_command.
    account: Option<String>,
    /// Antigravity CLI session: read turn token totals and compaction state from its transcript on disk.
    is_agy: bool,
    /// Last seen `CHECKPOINT` count in an Antigravity transcript, to emit `Ev::Compacted` when one lands.
    agy_checkpoints: usize,
    /// True while a manual or idle `/compact` turn is running on an Antigravity session.
    compacting: bool,
    /// Timestamp of the latest `Update::Text` chunk in `reply`.
    last_text_at: Option<tokio::time::Instant>,
    /// Next deadline to flush deferred mid-stream steer boundaries or check an idle settled Antigravity turn.
    idle_deadline: Option<tokio::time::Instant>,
    /// Steer boundaries received while text was still streaming; flushed at the next non-text boundary or grace pause.
    deferred_steps: usize,
    /// True after an Antigravity turn ended via idle settlement while its `session/prompt` stayed open.
    idle_settled: bool,
    /// Last Antigravity `PLANNER_RESPONSE` step index already settled, so one step never triggers twice.
    agy_settled_step: Option<u64>,
    /// Override for the Antigravity app data root (`None` uses the default root).
    agy_root: Option<PathBuf>,
    /// Idle settlement and mid-stream steer deferral timings (shortened in tests).
    idle_flush_after: Duration,
    steer_stream_grace: Duration,
}

/// What a pool helper answers for one session: the env to inject, the vars to drop, the account it picked, and a note for the log.
#[derive(serde::Deserialize, Debug)]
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

/// Run an agent's account helper for one session: `<cmd> env --account <want> --json`. A helper that fails, or that names an error, fails the connect.
async fn account_env(cmd: &str, want: &str) -> Result<AccountEnv, String> {
    let mut proc = tokio::process::Command::new(cmd);
    proc.args(["env", "--account", want, "--json"]).kill_on_drop(true);
    let out = tokio::time::timeout(std::time::Duration::from_secs(30), proc.output())
        .await
        .map_err(|_| format!("account helper {cmd} timed out"))?
        .map_err(|e| format!("account helper {cmd} did not run: {e}"))?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr);
        return Err(format!("account helper {cmd} failed: {}", err.trim()));
    }
    let picked: AccountEnv =
        serde_json::from_slice(&out.stdout).map_err(|e| format!("account helper {cmd} answered invalid JSON: {e}"))?;
    if let Some(err) = picked.error.as_deref()
        && !err.is_empty()
    {
        return Err(format!("account helper {cmd}: {err}"));
    }
    Ok(picked)
}

/// Whether an ACP session/load refusal looks like a transient boot, network or MCP error rather than a missing session.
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
        "temporarily unavailable",
        "service unavailable",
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
    .any(|needle| low.contains(needle))
}

impl Session {
    /// Load the session it had, or start a new one when fresh (or when `fallback_fresh` permits).
    pub async fn connect(spec: Spec) -> Result<Session, String> {
        let a = spec.agent.clone().expect("an ACP agent");
        let is_dispatcher = matches!(spec.role, Role::Dispatcher { .. });
        let own_name = match spec.role {
            Role::Dispatcher { .. } => Some("seimei"),
            Role::Worker => Some("shikigami"),
            Role::Thread => None,
        };
        let mut http = Map::new();
        let mut stdio = Map::new();
        if let Some(own) = own_name {
            http.insert(own.into(), Value::Object(spec.own_server.clone()));
            stdio.insert(own.into(), Value::Object(spec.own_stdio_server.clone()));
        }
        http.extend(spec.mcp_servers.clone());
        stdio.extend(spec.mcp_stdio_servers.clone());
        let mut env = spec.env.clone();
        env.extend(a.env);
        // An agent with account_command runs each process under the login a pool helper picks; a helper that fails fails the connect, so a session never silently lands on the default login.
        let mut env_remove: Vec<String> = vec![];
        let mut account: Option<String> = None;
        if let Some(cmd) = a.account_command.as_deref() {
            let want = spec.account.as_deref().unwrap_or("auto");
            let picked = account_env(cmd, want).await?;
            env.extend(picked.env);
            env_remove.extend(picked.env_remove);
            account = picked.account;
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
            // Codex takes the dispatcher's system prompt as developer instructions, on a resumed thread too.
            instructions: (a.protocol == "codex" && is_dispatcher).then(|| spec.prompt.clone()),
        };
        let mut own = spec.allowed_tools.clone();
        if let Some(name) = own_name {
            own.insert(0, format!("mcp__{name}"));
        }
        let side = || -> Arc<dyn acp::Handler> { Arc::new(AcpSide { cb: spec.handler.clone(), own: own.clone() }) };
        let open = async |opts: &acp::Options| match a.protocol.as_str() {
            "codex" => codex::connect(opts.clone(), side()).await,
            _ => spec.acp.connect(opts.clone(), side()).await,
        };
        let mut client = match open(&opts).await {
            Ok(c) => c,
            // Only fall back to a new session when the agent says it cannot load or the saved session is gone.
            // Transient network, boot, timeout, MCP or crash errors keep the saved session id for reconnect retry.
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
        // A loaded session replays its history, which the event log has already.
        client.drain();
        let prompt = (opts.load.is_none() && opts.instructions.is_none()).then_some(spec.prompt);
        let fallback_model = if a.protocol == "codex" { "codex".to_string() } else { agent_name };
        let model = model
            .or_else(|| client.session["models"]["currentModelId"].as_str().map(String::from))
            .or_else(|| acp::current_config_model(&client.session))
            .or_else(|| client.session["model"].as_str().map(String::from))
            .unwrap_or(fallback_model);
        let (agy_checkpoints, agy_settled_step) = if is_agy {
            let sid = client.session_id.clone();
            tokio::task::spawn_blocking(move || {
                (crate::agy::checkpoint_count(None, &sid), crate::agy::last_settled_planner_step(None, &sid))
            })
            .await
            .unwrap_or((0, None))
        } else {
            (0, None)
        };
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
            is_agy,
            agy_checkpoints,
            compacting: false,
            last_text_at: None,
            idle_deadline: None,
            deferred_steps: 0,
            idle_settled: false,
            agy_settled_step,
            agy_root: None,
            idle_flush_after: AGY_TEXT_IDLE,
            steer_stream_grace: STEER_STREAM_GRACE,
        })
    }

    /// Whether a message sent mid-turn can steer the running turn directly.
    fn can_steer(&self) -> bool {
        self.is_agy || self.client.supports_steer()
    }

    /// Whether a steer-cancel is safe right now: only when a `self.wait`-style tool (name contains "wait") is in flight. Such tools are designed to be interrupted. Any other state (no tool, or a regular tool mid-call) waits for the natural turn end, matching the previous behavior and avoiding races with in-flight replies.
    fn safe_to_steer_cancel(&self) -> bool {
        let names = self.client.inflight_tool_names();
        !names.is_empty() && names.iter().all(|name| name.to_lowercase().contains("wait"))
    }

    /// Trigger a steer-cancel if steers are queued, it is safe, and not already pending.
    fn maybe_steer_cancel(&mut self) {
        if !self.steer_cancel && !self.waiting.is_empty() && self.safe_to_steer_cancel() {
            self.steer_cancel = true;
            let _ = self.client.cancel();
        }
    }

    /// Trigger a steer-cancel at a step boundary: the last in-flight tool call just completed (inflight transitioned >0 -> 0) and steers are waiting. Only called from the tool-call-completed handler, so inflight was >0 before; never fires on startup when inflight was already 0.
    fn maybe_steer_cancel_at_boundary(&mut self) {
        if !self.steer_cancel && !self.waiting.is_empty() && self.client.inflight_tool_names().is_empty() {
            self.steer_cancel = true;
            let _ = self.client.cancel();
        }
    }

    /// A new turn (or a mid-turn steer) on a message: its text, plus image and audio blocks where the agent takes them.
    fn start(&mut self, text: &str, images: &[(String, String)]) -> Result<(), String> {
        let mut text = match self.prompt.as_deref() {
            Some(p) => format!("{p}\n\n{text}"),
            None => text.to_string(),
        };
        let mut blocks: Vec<Value> = vec![];
        let mut missed_images = 0usize;
        for (kind, data) in images {
            if kind.starts_with("audio/") {
                if self.client.takes_audio() {
                    blocks.push(json!({"type": "audio", "mimeType": kind, "data": data}));
                }
            } else if self.client.takes_images() {
                blocks.push(json!({"type": "image", "mimeType": kind, "data": data}));
            } else {
                missed_images += 1;
            }
        }
        if missed_images > 0 {
            text = format!("[The user attached {missed_images} photo(s), which this agent cannot see.]\n{text}");
        }
        let sent = if !blocks.is_empty() {
            blocks.push(json!({"type": "text", "text": text}));
            self.client.prompt(blocks)
        } else {
            self.client.prompt_text(&text)
        };
        sent.map_err(|e| e.to_string())?;
        self.prompt = None;
        self.stopping = false;
        self.idle_settled = false;
        if self.turn {
            // The running prompt still answers and may still be saying something: the step waits for that answer.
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

    /// Arm or clear the idle deadline for deferred steer steps or Antigravity settled-turn detection.
    fn arm_idle_check(&mut self) {
        if self.deferred_steps > 0 {
            let base = self.last_text_at.unwrap_or_else(tokio::time::Instant::now);
            self.idle_deadline = Some(base + self.steer_stream_grace);
        } else if self.is_agy
            && self.turn
            && self.steers == 0
            && !self.compacting
            && !self.stopping
            && !self.reply.trim().is_empty()
        {
            let base = self.last_text_at.unwrap_or_else(tokio::time::Instant::now);
            self.idle_deadline = Some(base + self.idle_flush_after);
        } else {
            self.idle_deadline = None;
        }
    }

    /// Flush mid-stream `Superseded` boundaries once text reaches a non-text boundary or pauses past the grace window.
    async fn flush_deferred_steps(&mut self) {
        let n = std::mem::take(&mut self.deferred_steps);
        if n == 0 {
            return;
        }
        self.said();
        self.flush_thought();
        self.push_usage().await;
        for _ in 0..n {
            self.queue.push_back(Ev::Step);
        }
        self.arm_idle_check();
    }

    /// Resume turn tracking when a background task wakes up an idle-settled prompt.
    fn wake_turn(&mut self) {
        if !self.turn {
            self.idle_settled = false;
            self.turn = true;
            self.queue.push_back(Ev::Step);
        }
    }

    /// Handle an expired idle deadline: flush deferred steer steps, or settle an Antigravity turn whose background task holds `session/prompt` open.
    async fn on_idle_deadline(&mut self) {
        self.idle_deadline = None;
        if self.deferred_steps > 0 {
            self.flush_deferred_steps().await;
            return;
        }
        if !self.is_agy
            || !self.turn
            || self.steers > 0
            || self.compacting
            || self.stopping
            || self.reply.trim().is_empty()
        {
            return;
        }
        let root = self.agy_root.clone();
        let sid = self.client.session_id.clone();
        let reply = self.reply.clone();
        let settled = tokio::task::spawn_blocking(move || {
            crate::agy::settled_planner_step(root.as_deref(), &sid, &reply)
        })
        .await
        .ok()
        .flatten();
        let Some(step_idx) = settled.filter(|&idx| Some(idx) != self.agy_settled_step) else {
            // Still generating or WAL not committed yet: check again after another idle interval.
            self.idle_deadline = Some(tokio::time::Instant::now() + self.idle_flush_after);
            return;
        };
        self.agy_settled_step = Some(step_idx);
        self.said();
        self.flush_thought();
        self.turn = false;
        self.idle_settled = true;
        self.push_usage().await;
        self.queue.push_back(Ev::End(TurnEnd::default()));
    }

    /// The token use since the last report: the Antigravity transcript's totals, else the agent's last usage update.
    async fn push_usage(&mut self) {
        let session = self.client.session_id.clone();
        if self.is_agy {
            self.usage = None;
            let root = self.agy_root.clone();
            let sid = session.clone();
            let usage =
                tokio::task::spawn_blocking(move || crate::agy::session_usage(root.as_deref(), &sid)).await;
            if let Ok(Some(u)) = usage {
                self.queue.push_back(Ev::Usage(session, Some(u)));
            }
        } else if let Some(u) = self.usage.take() {
            self.queue.push_back(Ev::Usage(session, Some(model_usage(&u, &self.model))));
        }
    }

    /// The reply that streamed, as a whole, once something else comes.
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

    /// The thought that streamed, as one update once something else comes.
    fn flush_thought(&mut self) {
        self.thinking = false;
        let text = std::mem::take(&mut self.thought);
        let text = text.trim();
        if !text.is_empty() {
            self.queue.push_back(Ev::Update(text.to_string()));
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
                self.wake_turn();
                self.flush_deferred_steps().await;
                self.said();
                self.flush_thought();
                let (name, input) = shaped(&t);
                let display = Some(tool_line(&t));
                self.queue.push_back(Ev::Tool { id: t.id, name, input, display, agent: None });
            }
            Event::Update(Update::ToolCallUpdate(t)) if matches!(t.status.as_str(), "completed" | "failed") => {
                self.wake_turn();
                self.flush_deferred_steps().await;
                self.said();
                self.flush_thought();
                let error = t.status == "failed";
                self.queue.push_back(Ev::Result { id: t.id, text: t.content.join("\n"), error });
                // Step boundary: the last in-flight tool call just completed (>0 -> 0).
                // If steers are queued, cancel now so they are delivered at this boundary.
                self.maybe_steer_cancel_at_boundary();
            }
            Event::Update(Update::Plan(entries)) => {
                self.wake_turn();
                self.flush_deferred_steps().await;
                self.said();
                self.flush_thought();
                self.queue.push_back(Ev::Plan(entries));
            }
            Event::Update(Update::Compacted) => {
                self.flush_deferred_steps().await;
                self.said();
                self.flush_thought();
                self.queue.push_back(Ev::Compacted);
            }
            Event::Update(Update::Usage(u)) => self.usage = Some(u),
            Event::Update(Update::RateLimits(snap)) => self.queue.extend(windows(&snap).into_iter().map(Ev::RateLimit)),
            Event::Update(_) => {}
            Event::Superseded(end) => {
                if let Err(e) = &end {
                    eprintln!("seimei: {}: a superseded prompt failed: {e}", self.label);
                }
                // A boundary no steer waits for is stale: it must not step the turn.
                if self.steers == 0 {
                    return;
                }
                self.steers -= 1;
                // Mid-stream steer: defer flush and step until a non-text boundary or grace pause so the reply stays whole under its own user message.
                let mid_stream = !self.reply.trim().is_empty()
                    && self.last_text_at.is_some_and(|t| t.elapsed() <= self.steer_stream_grace);
                if mid_stream {
                    self.deferred_steps += 1;
                    self.arm_idle_check();
                    return;
                }
                // The old prompt is done: what it said goes out under its own message, then the steer's step starts.
                self.said();
                self.flush_thought();
                self.push_usage().await;
                self.queue.push_back(Ev::Step);
                self.arm_idle_check();
            }
            Event::TurnEnd(end) => {
                // Delayed close of an already idle-settled prompt: ignore so no duplicate turn end fires.
                if !self.turn
                    && self.idle_settled
                    && self.waiting.is_empty()
                    && self.reply.trim().is_empty()
                    && self.thought.trim().is_empty()
                {
                    self.idle_settled = false;
                    self.idle_deadline = None;
                    return;
                }
                self.idle_settled = false;
                self.idle_deadline = None;
                self.flush_deferred_steps().await;
                // A turn that ends before its superseded prompts answered still took the steer: its last reply answers it.
                if std::mem::take(&mut self.steers) > 0 {
                    self.queue.push_back(Ev::Step);
                }
                // A steer-cancelled turn delivers its waiting messages; a user stop drops them.
                let steer_cancelled = std::mem::take(&mut self.steer_cancel) && end.as_deref() == Ok("cancelled");
                let cancelled = std::mem::take(&mut self.stopping) || (end.as_deref() == Ok("cancelled") && !steer_cancelled);
                let succeeded = !cancelled && end.as_deref() == Ok("end_turn");
                // A thought-only turn (agent_thought_chunk but no agent_message_chunk): surface the thought as the reply.
                // Only on a cleanly finished turn: a user-cancelled turn interrupted mid-thought keeps the thought log-only.
                if !cancelled && succeeded && self.reply.trim().is_empty() && !self.thought.trim().is_empty() {
                    let thought = std::mem::take(&mut self.thought);
                    self.thinking = false;
                    self.reply = format!("[the agent produced only thinking, no visible reply]\n{}", thought.trim());
                }
                self.said();
                self.flush_thought();
                self.turn = false;
                if self.is_agy {
                    let root = self.agy_root.clone();
                    let sid = self.client.session_id.clone();
                    let fallback_cp = self.agy_checkpoints;
                    let (cp, settled) = tokio::task::spawn_blocking(move || {
                        (
                            crate::agy::checkpoint_count(root.as_deref(), &sid),
                            crate::agy::last_settled_planner_step(root.as_deref(), &sid),
                        )
                    })
                    .await
                    .unwrap_or((fallback_cp, self.agy_settled_step));
                    if let Some(idx) = settled {
                        self.agy_settled_step = Some(idx);
                    }
                    let was_compacting = std::mem::take(&mut self.compacting);
                    if cp > self.agy_checkpoints || (was_compacting && succeeded) {
                        self.agy_checkpoints = cp;
                        self.queue.push_back(Ev::Compacted);
                    }
                }
                self.push_usage().await;
                if (!cancelled && succeeded || steer_cancelled) && !self.waiting.is_empty() {
                    // What came during the turn goes on as the next one; `continuing` tells workers not to report done yet.
                    let waiting = std::mem::take(&mut self.waiting);
                    let waiting_n = waiting.len();
                    let text = waiting.iter().map(|(t, _)| t.as_str()).collect::<Vec<_>>().join("\n\n");
                    let images: Vec<(String, String)> = waiting.into_iter().flat_map(|(_, i)| i).collect();
                    self.queue.push_back(Ev::End(TurnEnd { continuing: true, ..TurnEnd::default() }));
                    if let Err(e) = self.start(&text, &images) {
                        let what = if waiting_n == 1 { "message" } else { "messages" };
                        self.queue.push_back(Ev::End(TurnEnd {
                            error: Some(format!("the {what} sent during the turn did not go ({e})")),
                            dropped: waiting_n,
                            ..TurnEnd::default()
                        }));
                    }
                } else {
                    let dropped = self.waiting.len();
                    self.waiting.clear();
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

    fn send(&mut self, text: &str, images: &[(String, String)]) -> Result<(), String> {
        if self.turn && !self.can_steer() {
            self.waiting.push((text.to_string(), images.to_vec()));
            // Queue the steer and cancel if a self.wait-style tool is in flight so it is delivered without waiting for the whole prompt.
            self.maybe_steer_cancel();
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
                match self.idle_deadline {
                    Some(deadline) => {
                        tokio::select! {
                            biased;
                            ev = self.client.recv() => {
                                let ev = ev?;
                                self.read(ev).await;
                            }
                            _ = tokio::time::sleep_until(deadline) => {
                                self.on_idle_deadline().await;
                            }
                        }
                    }
                    None => {
                        let ev = self.client.recv().await?;
                        self.read(ev).await;
                    }
                }
            }
        })
    }

    fn interrupt(&mut self) -> Fut<'_, Result<(), String>> {
        self.stopping = self.turn;
        self.steer_cancel = false;
        self.idle_deadline = None;
        self.waiting.clear();
        Box::pin(async move { self.client.cancel().map_err(|e| e.to_string()) })
    }

    fn compact(&mut self) -> Fut<'_, Result<(), String>> {
        if !self.is_agy {
            return Box::pin(async { Err("the agent compacts by itself".into()) });
        }
        self.compacting = true;
        // Send bare `/compact` only: trailing text after `/compact` causes Antigravity to run an extra model turn.
        let res = self.start("/compact", &[]);
        if res.is_err() {
            self.compacting = false;
        }
        Box::pin(async move { res })
    }

    fn context_used(&mut self) -> Fut<'_, Result<i64, String>> {
        if !self.is_agy {
            return Box::pin(async { Ok(0) });
        }
        let root = self.agy_root.clone();
        let sid = self.client.session_id.clone();
        Box::pin(async move {
            Ok(tokio::task::spawn_blocking(move || crate::agy::context_used(root.as_deref(), &sid))
                .await
                .unwrap_or(0))
        })
    }

    fn active_model(&self) -> Option<String> {
        Some(self.model.clone()).filter(|m| !m.is_empty())
    }

    fn available_models(&self) -> Vec<String> {
        acp::available_config_models(&self.client.session)
    }

    fn set_model(&mut self, model: &str) -> Fut<'_, Result<(), String>> {
        let model = model.to_string();
        Box::pin(async move {
            self.client.set_model(&model).await.map_err(|e| e.to_string())?;
            self.model = model;
            Ok(())
        })
    }

    fn uses_http_mcp(&self) -> bool {
        self.client.uses_http_mcp()
    }

    fn recycle_daemon(&mut self) -> Fut<'_, ()> {
        Box::pin(async move {
            self.client.evict_daemon().await;
        })
    }

    fn clear_queued(&mut self) -> usize {
        let n = self.waiting.len();
        self.waiting.clear();
        self.steer_cancel = false;
        n
    }

    fn close(&mut self) -> Fut<'_, ()> {
        Box::pin(async move {
            self.client.close().await;
        })
    }
}

/// Human-readable message for ACP non-normal stop reasons.
pub(crate) fn stop_reason(reason: &str) -> Option<&'static str> {
    match reason {
        "max_tokens" => Some("Ran out of tokens"),
        "max_turn_requests" => Some("Hit its limit of model requests for a turn"),
        "refusal" => Some("Refused"),
        _ => None,
    }
}

/// Token use as the default harness counts it per model: cache reads apart from input.
pub(crate) fn model_usage(u: &Value, model: &str) -> Value {
    let t = if u["total"].is_object() { &u["total"] } else { u };
    let n = |k: &str| t[k].as_i64().unwrap_or(0);
    let cached = t["cachedInputTokens"].as_i64().or_else(|| t["cachedReadTokens"].as_i64()).unwrap_or(0);
    let write = t["cacheWriteInputTokens"].as_i64().or_else(|| t["cachedWriteTokens"].as_i64()).unwrap_or(0);
    json!({model: {
        "inputTokens": (n("inputTokens") - cached).max(0),
        "outputTokens": n("outputTokens"),
        "cacheReadInputTokens": cached,
        "cacheCreationInputTokens": write,
    }})
}

/// Codex's rate-limit windows as the default harness's rate-limit events, named apart from that account's windows.
fn windows(snap: &Value) -> Vec<Value> {
    let reached = !snap["rateLimitReachedType"].is_null();
    (["primary", "secondary"].iter().map(|k| &snap[*k]))
        .filter(|w| w["usedPercent"].is_number())
        .map(|w| {
            let used = w["usedPercent"].as_f64().unwrap_or(0.0);
            let name = match w["windowDurationMins"].as_i64() {
                Some(300) => "Codex 5-hour".to_string(),
                Some(10080) => "Codex weekly".to_string(),
                Some(m) => format!("Codex {m}-minute"),
                None => "Codex".to_string(),
            };
            let status = if reached && used >= 100.0 { "rejected" } else { "allowed" };
            json!({"rateLimitType": name, "status": status, "utilization": used / 100.0, "resetsAt": w["resetsAt"]})
        })
        .collect()
}

/// The granted plugins as an ACP agent takes them: stdio or Streamable HTTP servers.
fn acp_servers(servers: Map<String, Value>) -> Vec<acp::McpServer> {
    let strs = |v: &Value| -> Vec<String> {
        v.as_array().into_iter().flatten().filter_map(|x| x.as_str().map(String::from)).collect()
    };
    let pairs = |v: &Value| -> Vec<(String, String)> {
        (v.as_object().into_iter().flatten())
            .filter_map(|(k, v)| v.as_str().map(|v| (k.clone(), v.to_string())))
            .collect()
    };
    (servers.into_iter())
        .filter_map(|(name, e)| {
            if let Some(url) = e["url"].as_str() {
                return Some(acp::McpServer::Http { name, url: url.to_string(), headers: pairs(&e["headers"]) });
            }
            let command = e["command"].as_str()?.to_string();
            Some(acp::McpServer::Stdio { name, command, args: strs(&e["args"]), env: pairs(&e["env"]) })
        })
        .collect()
}

/// Single-underscore MCP tool names (`mcp_<server>_<tool>`, or a display title `Run mcp_<server>_<tool>`) normalized to `mcp__<server>__<tool>`.
fn mcp_name(raw: &str) -> Option<String> {
    let n = raw.trim().strip_prefix("Run ").unwrap_or(raw.trim());
    if n.starts_with("mcp__") {
        return Some(n.to_string());
    }
    let rest = n.strip_prefix("mcp_")?;
    let (server, tool) = rest.split_once('_')?;
    if server.is_empty() || tool.is_empty() {
        return None;
    }
    Some(format!("mcp__{server}__{tool}"))
}

/// An ACP tool call in the shape the cards and the audit log know: a command is Bash, a file edit Write, a read Read, a fetch WebFetch.
/// An agent that calls everything kind other (dsh) is read by its tool's name; what has no such shape keeps its name and raw input.
pub fn shaped(t: &acp::ToolCall) -> (String, Value) {
    let raw = t.input.clone().unwrap_or(json!({}));
    if let Some(mcp) = mcp_name(&t.name).or_else(|| mcp_name(&t.title)) {
        return (mcp, raw);
    }
    let named = matches!(t.kind.as_str(), "other" | "");
    let label = if !t.name.is_empty() { t.name.as_str() } else { t.title.as_str() };
    let kind = match label.to_lowercase().as_str() {
        "bash" | "shell" | "run_command" if named => "execute",
        "write" | "edit" | "str_replace_editor" | "edit_file" | "write_file" if named => "edit",
        "read" | "read_image" | "read_file" if named => "read",
        "web_fetch" if named => "fetch",
        "grep" | "grep_search" if named => return ("Grep".into(), raw),
        "glob" | "find_by_name" if named => return ("Glob".into(), raw),
        "web_search" | "search_web" if named => return ("WebSearch".into(), raw),
        _ if named && !label.is_empty() => return (label.to_string(), raw),
        _ => t.kind.as_str(),
    };
    let s = |k: &str| raw[k].as_str().filter(|v| !v.is_empty()).map(String::from);
    let path = ["file_path", "path", "abs_path", "Path", "TargetFile", "AbsolutePath"].iter().find_map(|k| s(k));
    let cmd = raw.get("command").filter(|v| !v.is_null()).or_else(|| raw.get("CommandLine"));
    let command = match cmd {
        Some(Value::String(c)) => Some(c.clone()),
        // Codex sends argv; a shell's -c script is the command itself.
        Some(Value::Array(a)) => {
            let argv: Vec<&str> = a.iter().filter_map(Value::as_str).collect();
            let shell = |p: &str| ["sh", "bash", "zsh", "dash"].contains(&p.rsplit('/').next().unwrap_or(p));
            match argv.as_slice() {
                [sh, flag, script] if shell(sh) && ["-c", "-lc"].contains(flag) => Some(script.to_string()),
                _ if argv.len() == a.len() && !a.is_empty() => {
                    Some(argv.iter().map(|w| sh_quote(w)).collect::<Vec<_>>().join(" "))
                }
                _ => None,
            }
        }
        _ => None,
    };
    // A command run in another folder (dsh's workdir) is that cd first.
    let command = match (command, s("workdir")) {
        (Some(c), Some(wd)) => Some(format!("cd {} && {c}", sh_quote(&wd))),
        (c, _) => c,
    };
    let url = s("url").or_else(|| s("Url"));
    let query = s("query").or_else(|| s("Query"));
    match (kind, command, path) {
        ("execute", Some(c), _) => ("Bash".into(), json!({"command": c})),
        ("edit" | "delete" | "move", _, Some(p)) => ("Write".into(), json!({"file_path": p})),
        ("read" | "search", _, Some(p)) => ("Read".into(), json!({"file_path": p})),
        ("search", _, None) if query.is_some() => ("WebSearch".into(), raw),
        ("fetch", _, _) if url.is_some() => ("WebFetch".into(), json!({"url": url})),
        (kind, _, _) => (if kind.is_empty() { "tool".into() } else { kind.into() }, raw),
    }
}

/// A tool call as a shikigami's log shows it: its kind and title, or for kind other, its shaped tool and target.
fn tool_line(t: &acp::ToolCall) -> (String, String) {
    if !matches!(t.kind.as_str(), "other" | "") {
        return (t.kind.clone(), t.title.clone());
    }
    let (name, input) = shaped(t);
    let on = ["command", "file_path", "url", "pattern", "query"].iter().find_map(|k| input[k].as_str());
    let name = if name.is_empty() { "tool".into() } else { name };
    (name, on.map_or_else(|| t.title.clone(), |v| first_line(v, 160)))
}

/// What a session's permission mode makes of an ACP request.
#[derive(Debug, PartialEq)]
pub enum Mode {
    Allow,
    Deny(String),
    Card,
}

/// An ACP agent's request under a session's mode: own tools and reads go on, bypass allows the rest, acceptEdits file edits, and what is left is a card (dontAsk and plan refuse it).
/// A command or file call without its command or path is a card even in bypass; own holds tool prefixes that never ask.
pub fn acp_mode(mode: &str, tool: &str, own: &[String]) -> Mode {
    if own.iter().any(|p| tool.strip_prefix(p.as_str()).is_some_and(|rest| rest.is_empty() || rest.starts_with("__"))) {
        return Mode::Allow;
    }
    // dsh's job tools only read or stop a command that was asked for.
    if matches!(tool, "Read" | "Grep" | "Glob" | "job_output" | "job_kill") {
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

/// Whether an ACP tool call's input targets any path in `[approvals] deny_paths`.
fn path_denied(input: &Value, cwd: &Path, denied: &[String]) -> bool {
    if denied.is_empty() {
        return false;
    }
    const KEYS: [&str; 9] = [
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
    for key in KEYS {
        let Some(raw) = input[key].as_str().filter(|s| !s.is_empty()) else { continue };
        let expanded = PathBuf::from(crate::paths::expand(raw));
        let full = if expanded.is_absolute() { expanded } else { cwd.join(expanded) };
        if crate::permissions::path_denied(&full, denied) {
            return true;
        }
    }
    false
}

/// Whether a file path argument stays inside `cwd` (after resolving relative paths).
fn path_in_workspace(input: &Value, cwd: &Path) -> bool {
    const KEYS: [&str; 6] = ["file_path", "path", "abs_path", "Path", "TargetFile", "AbsolutePath"];
    let mut found = false;
    for key in KEYS {
        let Some(raw) = input[key].as_str().filter(|s| !s.is_empty()) else { continue };
        found = true;
        let expanded = PathBuf::from(crate::paths::expand(raw));
        let full = if expanded.is_absolute() { expanded } else { cwd.join(expanded) };
        let norm = normalize_lexical(&full);
        let root = normalize_lexical(cwd);
        if !norm.starts_with(&root) {
            return false;
        }
    }
    found
}

fn normalize_lexical(path: &Path) -> PathBuf {
    use std::path::Component;
    let mut out = PathBuf::new();
    for c in path.components() {
        match c {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            other => out.push(other.as_os_str()),
        }
    }
    out
}

/// Whether a shell command looks destructive or reaches outside the worker workspace.
fn destructive_or_external_command(cmd: &str) -> bool {
    let low = cmd.to_ascii_lowercase();
    const DANGER: [&str; 14] = [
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
    DANGER.iter().any(|p| low.contains(p))
}

/// Worker permission check for ACP/Codex agents: always enforces `deny_paths`, and makes `"auto"` workspace-autonomous.
pub fn acp_worker_mode(mode: &str, tool: &str, input: &Value, cwd: &Path, own: &[String], denied: &[String]) -> Mode {
    if path_denied(input, cwd, denied) {
        return Mode::Deny("path is in [approvals] deny_paths".into());
    }
    if mode == "auto" {
        if own.iter().any(|p| tool.strip_prefix(p.as_str()).is_some_and(|rest| rest.is_empty() || rest.starts_with("__")))
            || matches!(tool, "Read" | "Grep" | "Glob" | "job_output" | "job_kill")
        {
            return Mode::Allow;
        }
        return match tool {
            "Write" if path_in_workspace(input, cwd) => Mode::Allow,
            "Bash" => {
                let cmd = input["command"].as_str().unwrap_or("");
                if cmd.is_empty() || destructive_or_external_command(cmd) { Mode::Card } else { Mode::Allow }
            }
            _ => Mode::Card,
        };
    }
    acp_mode(mode, tool, own)
}

/// Side-thread permission check for ACP agents: look-up tools only, denied paths blocked, never a card.
pub fn acp_thread_mode(tool: &str, input: &Value, cwd: &Path, denied: &[String]) -> Mode {
    if !THREAD_TOOLS.contains(&tool) {
        return Mode::Deny("side threads are read-only".into());
    }
    if path_denied(input, cwd, denied) {
        return Mode::Deny("that path is denied".into());
    }
    Mode::Allow
}

/// Bridges an ACP or Codex agent's requests onto seimei's [`Callbacks`]: permissions, process registration, and questions.
/// Only the once options are ever picked: an agent's always rules would be rules seimei cannot see.
struct AcpSide {
    cb: Arc<dyn Callbacks>,
    own: Vec<String>,
}

impl acp::Handler for AcpSide {
    fn permission(&self, req: acp::PermissionRequest) -> BoxFuture<acp::Outcome> {
        let (cb, own) = (self.cb.clone(), self.own.clone());
        Box::pin(async move {
            let pick = |kind: &str| req.options.iter().find(|o| o.kind == kind).map(|o| o.id.clone());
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

    /// Before the session opens: stdio MCP servers start then, and seimei's own checks the process.
    fn spawned(&self, pid: u32) {
        self.cb.spawned(pid);
    }

    /// Codex's questions as the question cards AskUserQuestion raises; a skipped one gets no answer.
    fn questions(&self, qs: Vec<acp::Question>) -> BoxFuture<HashMap<String, Vec<String>>> {
        let cb = self.cb.clone();
        Box::pin(async move {
            if qs.is_empty() {
                return HashMap::new();
            }
            let asked: Vec<Value> = (qs.iter())
                .map(|q| {
                    let options: Vec<Value> =
                        q.options.iter().map(|(l, d)| json!({"label": l, "description": d})).collect();
                    json!({"question": q.question, "header": q.header, "options": options})
                })
                .collect();
            let Permission::Allow { updated_input: Some(got), .. } = cb.ask(json!({"questions": asked})).await else {
                return HashMap::new();
            };
            (qs.into_iter())
                .filter_map(|q| Some((q.id, vec![got["answers"][&q.question].as_str()?.to_string()])))
                .collect()
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    struct DummyHandler;
    impl acp::Handler for DummyHandler {}

    struct FakeSess {
        sess: Session,
        dir: PathBuf,
    }
    impl std::ops::Deref for FakeSess {
        type Target = Session;
        fn deref(&self) -> &Session { &self.sess }
    }
    impl std::ops::DerefMut for FakeSess {
        fn deref_mut(&mut self) -> &mut Session { &mut self.sess }
    }
    impl Drop for FakeSess {
        fn drop(&mut self) { let _ = std::fs::remove_dir_all(&self.dir); }
    }

    async fn fake(tag: &str, steer: bool, is_agy: bool) -> FakeSess {
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).parent().unwrap().parent().unwrap().to_path_buf();
        let dir = std::env::temp_dir().join(format!("seimei-acp-{tag}-{}", crate::util::uuid4()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut env = vec![("FAKE_ACP_DIR".to_string(), dir.display().to_string())];
        if steer {
            env.push(("FAKE_ACP_STEER".into(), "1".into()));
        }
        let opts = acp::Options { program: root.join("tests/fakes/acp.py"), cwd: dir.clone(), env, ..acp::Options::default() };
        let client = acp::Client::connect(opts, Arc::new(DummyHandler)).await.unwrap();
        let sess = Session {
            client, label: "test".into(), queue: VecDeque::new(), prompt: None, turn: false, steers: 0,
            stopping: false, steer_cancel: false, waiting: vec![], reply: String::new(), thought: String::new(),
            thinking: false, usage: None, model: "fake".into(), account: None, is_agy, agy_checkpoints: 0,
            compacting: false, last_text_at: None, idle_deadline: None, deferred_steps: 0, idle_settled: false,
            agy_settled_step: None, agy_root: is_agy.then(|| dir.join("agy-data")),
            idle_flush_after: Duration::from_millis(40), steer_stream_grace: Duration::from_millis(60),
        };
        FakeSess { sess, dir }
    }

    fn tag_ev(ev: &Ev) -> String {
        match ev {
            Ev::Step => "step".into(),
            Ev::Thinking => "thinking".into(),
            Ev::Update(t) => format!("update:{t}"),
            Ev::Text(t) => format!("text:{t}"),
            Ev::Reply(t) => format!("reply:{t}"),
            Ev::Usage(_, u) => format!("usage:{}", u.as_ref().and_then(|v| v["fake"]["inputTokens"].as_u64().or_else(|| v["agy"]["inputTokens"].as_u64())).unwrap_or(0)),
            Ev::End(e) if e.continuing => "end:continuing".into(),
            Ev::End(e) => format!("end:{}", e.error.as_deref().unwrap_or("")),
            Ev::Compacted => "compacted".into(),
            _ => "other".into(),
        }
    }

    fn taken(sess: &mut Session) -> Vec<String> { sess.queue.drain(..).map(|ev| tag_ev(&ev)).collect() }
    fn text(t: &str) -> Event { Event::Update(Update::Text(t.into())) }
    fn thought(t: &str) -> Event { Event::Update(Update::Thought(t.into())) }

    async fn wait_text(sess: &mut Session, needle: &str) {
        loop {
            if let Ev::Text(t) = sess.recv().await.unwrap() && t.contains(needle) { break; }
        }
    }

    async fn drain_final(sess: &mut Session, secs: u64) -> Vec<Ev> {
        let mut events = vec![];
        let deadline = std::time::Instant::now() + Duration::from_secs(secs);
        loop {
            let ev = tokio::time::timeout_at(deadline.into(), sess.recv()).await.expect("timeout").expect("eof");
            let done = matches!(&ev, Ev::End(e) if !e.continuing);
            events.push(ev);
            if done { return events; }
        }
    }

    #[tokio::test]
    async fn cancel_clears_waiting_messages_and_skips_next_turn() {
        let mut s = fake("cancel", false, false).await;
        s.send("!wait", &[]).unwrap();
        wait_text(&mut s, "Working").await;
        s.send("must not start after cancel", &[]).unwrap();
        assert_eq!(s.waiting.len(), 1);
        s.interrupt().await.unwrap();
        assert!(s.waiting.is_empty());
        s.waiting.push(("late message".into(), vec![]));
        let evs = drain_final(&mut s, 5).await;
        assert!(evs.iter().any(|ev| matches!(ev, Ev::End(e) if e.error.as_deref() == Some("cancelled") && e.dropped == 1)));
        assert!(s.waiting.is_empty() && !s.turn && s.queue.is_empty());
        s.close().await;
    }

    #[tokio::test]
    async fn a_steer_steps_when_its_superseded_prompt_answers() {
        let mut s = fake("steer", true, false).await;
        s.send("hello", &[]).unwrap();
        assert_eq!(taken(&mut s), ["step"]);
        s.read(text("old ")).await;
        s.send("steer one", &[]).unwrap();
        s.read(text("answer")).await;
        s.send("steer two", &[]).unwrap();
        assert_eq!(taken(&mut s), ["text:old ", "text:answer"]);
        assert_eq!(s.steers, 2);

        s.last_text_at = Some(tokio::time::Instant::now() - Duration::from_secs(1));
        s.read(Event::Update(Update::Usage(json!({"inputTokens": 120, "outputTokens": 15})))).await;
        s.read(Event::Superseded(Ok("end_turn".into()))).await;
        assert_eq!(taken(&mut s), ["reply:old answer", "usage:120", "step"]);

        s.read(text("on it")).await;
        s.last_text_at = Some(tokio::time::Instant::now() - Duration::from_secs(1));
        s.read(Event::Superseded(Err("superseded".into()))).await;
        assert_eq!(taken(&mut s), ["text:on it", "reply:on it", "step"]);
        assert_eq!(s.steers, 0);

        s.read(text("done")).await;
        s.read(Event::TurnEnd(Ok("end_turn".into()))).await;
        assert_eq!(taken(&mut s), ["text:done", "reply:done", "end:"]);
        assert!(!s.turn);
        s.read(Event::Superseded(Ok("end_turn".into()))).await;
        assert!(taken(&mut s).is_empty());
        s.close().await;
    }

    #[tokio::test]
    async fn a_turn_that_ends_before_its_superseded_prompt_steps_once() {
        let mut s = fake("steer-end", true, false).await;
        for m in ["hello", "steer one", "steer two"] { s.send(m, &[]).unwrap(); }
        assert_eq!((taken(&mut s), s.steers), (vec!["step".into()], 2));
        s.interrupt().await.unwrap();
        s.read(text("partial")).await;
        s.read(Event::TurnEnd(Ok("cancelled".into()))).await;
        assert_eq!(taken(&mut s), ["text:partial", "step", "reply:partial", "end:cancelled"]);
        assert!(s.steers == 0 && !s.turn && !s.stopping);
        s.read(Event::Superseded(Ok("cancelled".into()))).await;
        assert!(taken(&mut s).is_empty());
        s.send("again", &[]).unwrap();
        assert_eq!((taken(&mut s), s.steers), (vec!["step".into()], 0));
        s.close().await;
    }

    #[tokio::test]
    async fn a_thought_only_turn_surfaces_the_thought_as_a_visible_reply() {
        let mut s = fake("thought-only", false, false).await;
        s.send("why?", &[]).unwrap();
        assert_eq!(taken(&mut s), ["step"]);
        s.read(thought("Initial assumption was a missing agent configuration.")).await;
        s.read(Event::TurnEnd(Ok("end_turn".into()))).await;
        let evs: Vec<Ev> = s.queue.drain(..).collect();
        let reply = evs.iter().find_map(|ev| if let Ev::Reply(t) = ev { Some(t) } else { None }).unwrap();
        assert!(reply.contains("only thinking") && reply.contains("missing agent configuration"));
        assert!(!evs.iter().any(|ev| matches!(ev, Ev::Update(_))) && evs.iter().any(|ev| matches!(ev, Ev::End(_))) && !s.turn);

        // Normal turn with thought + text emits separately, no marker.
        s.send("next", &[]).unwrap();
        let _ = taken(&mut s);
        s.read(thought("some reasoning")).await;
        s.read(text("a real answer")).await;
        s.read(Event::TurnEnd(Ok("end_turn".into()))).await;
        let evs: Vec<Ev> = s.queue.drain(..).collect();
        assert!(evs.iter().any(|ev| matches!(ev, Ev::Reply(t) if t == "a real answer")));
        assert!(!evs.iter().any(|ev| matches!(ev, Ev::Reply(t) if t.contains("only thinking"))));

        // Cancelled mid-thought stays Ev::Update, not promoted.
        s.send("cancelled", &[]).unwrap();
        let _ = taken(&mut s);
        s.read(thought("partial thinking")).await;
        s.interrupt().await.unwrap();
        s.read(Event::TurnEnd(Ok("cancelled".into()))).await;
        let evs: Vec<Ev> = s.queue.drain(..).collect();
        assert!(!evs.iter().any(|ev| matches!(ev, Ev::Reply(_))));
        assert!(evs.iter().any(|ev| matches!(ev, Ev::Update(t) if t.contains("partial thinking"))));
        assert!(evs.iter().any(|ev| matches!(ev, Ev::End(e) if e.error.as_deref() == Some("cancelled"))));
        s.close().await;
    }

    #[tokio::test]
    async fn failed_or_cancelled_compact_turn_does_not_emit_compacted() {
        let mut s = fake("compact", false, true).await;
        for (res, want_cmp, want_err) in [
            (Ok("cancelled".into()), false, Some("cancelled")),
            (Err("backend error".into()), false, Some("backend error")),
            (Ok("end_turn".into()), true, None),
        ] {
            (s.turn, s.compacting) = (true, true);
            s.read(Event::TurnEnd(res)).await;
            assert!(!s.compacting);
            assert_eq!(s.queue.iter().any(|ev| matches!(ev, Ev::Compacted)), want_cmp);
            assert!(s.queue.iter().any(|ev| matches!(ev, Ev::End(e) if e.error.as_deref() == want_err)));
            s.queue.clear();
        }
        s.close().await;
    }

    #[test]
    fn single_underscore_mcp_and_pascal_case_inputs_shape_cleanly() {
        let own = vec!["mcp__seimei".into(), "mcp__desktop".into()];
        let tc = |name: &str, title: &str, kind: &str, input: Value| acp::ToolCall {
            id: "c".into(), name: name.into(), title: title.into(), kind: kind.into(), input: Some(input), ..Default::default()
        };
        let (name, _) = shaped(&tc("mcp_seimei_summon", "Run mcp_seimei_summon", "other", json!({"name": "w"})));
        assert_eq!((name.as_str(), acp_mode("default", &name, &own)), ("mcp__seimei__summon", Mode::Allow));
        assert_eq!(shaped(&tc("run_command", "echo hi", "execute", json!({"CommandLine": "echo hi"}))), ("Bash".into(), json!({"command": "echo hi"})));
        assert_eq!(acp_mode("bypassPermissions", "Bash", &own), Mode::Allow);
        assert_eq!(shaped(&tc("edit_file", "edit", "other", json!({"Path": "/tmp/a.rs"}))), ("Write".into(), json!({"file_path": "/tmp/a.rs"})));
        assert_eq!(acp_mode("acceptEdits", "Write", &own), Mode::Allow);
        assert_eq!(shaped(&tc("search_web", "Search", "search", json!({"query": "rust async"}))), ("WebSearch".into(), json!({"query": "rust async"})));
    }

    #[test]
    fn acp_thread_mode_allows_lookups_and_blocks_writes_and_denied_paths() {
        let denied = vec!["/srv/auth.json".to_string(), "/srv/signing/".to_string()];
        let cwd = Path::new("/srv");
        for (t, inp) in [("Read", json!({"file_path": "/etc/hostname"})), ("WebSearch", json!({"query": "rust"})), ("WebFetch", json!({"url": "https://example.com"}))] {
            assert_eq!(acp_thread_mode(t, &inp, cwd, &denied), Mode::Allow);
        }
        for (t, inp) in [
            ("Bash", json!({"command": "ls"})),
            ("Write", json!({"file_path": "/tmp/x"})),
            ("Read", json!({"file_path": "/srv/auth.json"})),
            ("Read", json!({"file_path": "auth.json"})),
            ("Grep", json!({"SearchPath": "/srv/sub/../signing/key.pem"})),
        ] {
            assert!(matches!(acp_thread_mode(t, &inp, cwd, &denied), Mode::Deny(_)));
        }
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_pool_helper_names_the_env_or_fails_the_connect() {
        let dir = std::env::temp_dir().join(format!("seimei-acct-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let helper = |name: &str, body: &str| {
            let path = dir.join(name);
            std::fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
            path.display().to_string()
        };
        let ok = helper("ok.sh", r#"echo '{"account": "acct1", "env": [["AGENT_HOME", "/pool/acct1"]], "env_remove": ["AGENT_API_KEY"], "note": ""}'"#);
        let picked = account_env(&ok, "auto").await.unwrap();
        assert_eq!((picked.account.as_deref(), picked.env.as_slice(), picked.env_remove.as_slice()), (Some("acct1"), &[("AGENT_HOME".into(), "/pool/acct1".into())][..], &["AGENT_API_KEY".into()][..]));

        let empty = helper("empty.sh", r#"echo '{"account": null, "env": [], "env_remove": [], "note": "no pool accounts enrolled"}'"#);
        let picked = account_env(&empty, "auto").await.unwrap();
        assert!(picked.account.is_none() && picked.env.is_empty() && picked.env_remove.is_empty() && picked.note == "no pool accounts enrolled");

        for (name, body, acct, needle) in [
            ("bad.sh", "echo 'not json'", "auto", "invalid JSON"),
            ("fail.sh", "echo 'no enrolled account' >&2; exit 1", "auto", "no enrolled account"),
            ("err.sh", r#"echo '{"error": "no enrolled account"}'"#, "x", "no enrolled account"),
        ] {
            assert!(account_env(&helper(name, body), acct).await.unwrap_err().contains(needle));
        }
        assert!(account_env(&dir.join("gone.sh").display().to_string(), "auto").await.unwrap_err().contains("did not run"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn a_steer_during_self_wait_cancels_and_delivers() {
        let mut s = fake("selfwait-steer", false, false).await;
        s.send("!selfwait", &[]).unwrap();
        assert_eq!(taken(&mut s), ["step"]);
        wait_text(&mut s, "Waiting").await;
        s.send("steer message", &[]).unwrap();
        assert!(s.waiting.len() == 1 && s.steer_cancel);
        let kinds: Vec<String> = drain_final(&mut s, 10).await.iter().map(tag_ev).collect();
        assert!(kinds.contains(&"end:continuing".to_string()) && kinds.iter().any(|k| k.contains("steer message")), "{kinds:?}");
        assert!(!s.steer_cancel && s.waiting.is_empty());
        s.close().await;
    }

    #[tokio::test]
    async fn a_steer_during_regular_tool_does_not_cancel() {
        let mut s = fake("regular-tool-steer", false, false).await;
        s.send("!tool echo hi", &[]).unwrap();
        let _ = taken(&mut s);
        while !matches!(s.recv().await.unwrap(), Ev::Tool { .. }) {}
        s.send("steer message", &[]).unwrap();
        assert!(s.waiting.len() == 1 && !s.steer_cancel);
        s.close().await;
    }

    #[tokio::test]
    async fn a_user_stop_during_steer_cancel_drops_queued_steers() {
        let mut s = fake("stop-during-steer", false, false).await;
        s.send("!selfwait", &[]).unwrap();
        let _ = taken(&mut s);
        wait_text(&mut s, "Waiting").await;
        s.send("steer message", &[]).unwrap();
        assert!(s.steer_cancel);
        s.interrupt().await.unwrap();
        assert!(!s.steer_cancel && s.waiting.is_empty() && s.stopping);
        let evs = drain_final(&mut s, 10).await;
        assert!(evs.iter().any(|ev| matches!(ev, Ev::End(e) if !e.continuing && e.error.as_deref() == Some("cancelled"))));
        assert!(!s.turn);
        s.close().await;
    }

    #[tokio::test]
    async fn a_steer_at_step_boundary_cancels_on_tool_completion() {
        let mut s = fake("step-boundary", false, false).await;
        s.send("!holdtool echo hi", &[]).unwrap();
        let _ = taken(&mut s);
        wait_text(&mut s, "Holding").await;
        s.send("steer at boundary", &[]).unwrap();
        assert!(s.waiting.len() == 1 && !s.steer_cancel);
        std::fs::write(s.dir.join("release-tool"), "").unwrap();
        let kinds: Vec<String> = drain_final(&mut s, 10).await.iter().map(tag_ev).collect();
        assert!(kinds.iter().any(|k| k.contains("steer at boundary")), "{kinds:?}");
        assert!(!s.steer_cancel && s.waiting.is_empty());
        s.close().await;
    }

    #[tokio::test]
    async fn a_steer_before_any_tool_call_does_not_trigger_boundary_cancel() {
        let mut s = fake("no-tool-steer", false, false).await;
        s.send("!chunks", &[]).unwrap();
        let _ = taken(&mut s);
        s.send("early steer", &[]).unwrap();
        assert!(s.waiting.len() == 1 && !s.steer_cancel);
        let _ = drain_final(&mut s, 10).await;
        s.close().await;
    }

    #[tokio::test]
    async fn agy_idle_settle_flushes_reply_while_prompt_open_and_handles_wakeup() {
        let mut s = fake("agy-idle", true, true).await;
        let tr = s.agy_root.as_ref().unwrap().join("brain").join(s.session_id()).join(".system_generated/logs/transcript.jsonl");
        std::fs::create_dir_all(tr.parent().unwrap()).unwrap();
        s.send("!wait", &[]).unwrap();
        wait_text(&mut s, "Working").await;
        s.reply.clear();
        s.read(text("launched subagent ok")).await;
        let _ = taken(&mut s);
        let write_tr = |status: &str, tc: Option<Value>| {
            let mut v = json!({"step_index": 10, "type": "PLANNER_RESPONSE", "status": status, "content": "launched subagent ok", "input_tokens": 100, "output_tokens": 20, "cache_read_tokens": 50});
            if let Some(t) = tc { v["tool_calls"] = t; }
            std::fs::write(&tr, format!("{v}\n")).unwrap();
        };
        write_tr("GENERATING", None);
        assert!(tokio::time::timeout(Duration::from_millis(90), s.recv()).await.is_err() && s.turn);

        write_tr("DONE", Some(json!([])));
        let got: Vec<String> = drain_final(&mut s, 2).await.iter().map(tag_ev).collect();
        assert_eq!(got, ["reply:launched subagent ok", "usage:100", "end:"]);
        assert!(!s.turn && s.idle_settled);

        s.read(Event::Superseded(Ok("end_turn".into()))).await;
        s.read(Event::TurnEnd(Ok("end_turn".into()))).await;
        assert!(taken(&mut s).is_empty() && !s.turn);

        s.idle_settled = true;
        s.read(thought("subagent finished")).await;
        s.read(text("subagent report ready")).await;
        s.read(Event::TurnEnd(Ok("end_turn".into()))).await;
        assert_eq!(taken(&mut s), ["step", "thinking", "update:subagent finished", "text:subagent report ready", "reply:subagent report ready", "usage:100", "end:"]);
        assert!(!s.turn);
        s.close().await;
    }

    #[tokio::test]
    async fn mid_stream_superseded_defers_flush_until_boundary_or_idle() {
        let mut s = fake("midstream-steer", true, false).await;
        s.send("msg A", &[]).unwrap();
        assert_eq!(taken(&mut s), ["step"]);
        s.read(text("15:23:")).await;
        s.send("msg B", &[]).unwrap();
        s.read(Event::Superseded(Ok("end_turn".into()))).await;
        assert_eq!((taken(&mut s), s.deferred_steps), (vec!["text:15:23:".into()], 1));
        s.read(text("02 done")).await;
        s.read(thought("now handling msg B")).await;
        assert_eq!((taken(&mut s), s.deferred_steps), (vec!["text:02 done".into(), "reply:15:23:02 done".into(), "step".into(), "thinking".into()], 0));

        // Case 2: idle timer flushes deferred steer.
        let mut s2 = fake("midstream-steer-idle", true, false).await;
        s2.send("!wait", &[]).unwrap();
        wait_text(&mut s2, "Working").await;
        s2.reply.clear();
        s2.read(text("still ")).await;
        s2.steers += 1;
        s2.read(Event::Superseded(Ok("end_turn".into()))).await;
        s2.read(text("talking")).await;
        assert_eq!((taken(&mut s2), s2.deferred_steps), (vec!["text:still ".into(), "text:talking".into()], 1));
        let deadline = std::time::Instant::now() + Duration::from_secs(2);
        let mut flushed = vec![];
        while flushed.len() < 2 {
            let ev = tokio::time::timeout_at(deadline.into(), s2.recv()).await.unwrap().unwrap();
            flushed.push(tag_ev(&ev));
        }
        assert_eq!((flushed, s2.deferred_steps), (vec!["reply:still talking".into(), "step".into()], 0));
        s2.close().await;

        // Case 3: TurnEnd flushes deferred reply before Step and End.
        s.read(text("alpha")).await;
        s.send("msg D", &[]).unwrap();
        s.read(Event::Superseded(Ok("end_turn".into()))).await;
        s.read(text(" beta")).await;
        s.read(Event::TurnEnd(Ok("end_turn".into()))).await;
        assert_eq!(taken(&mut s), ["update:now handling msg B", "text:alpha", "text: beta", "reply:alpha beta", "step", "end:"]);
        s.close().await;
    }

    #[test]
    fn transient_load_error_classifier_protects_saved_sessions_during_boot() {
        for err in ["fetch failed: EAI_AGAIN", "network unreachable", "HTTP 503 Service Unavailable", "connection refused on MCP server", "DNS lookup timed out", "ECONNREFUSED 127.0.0.1:8417"] {
            assert!(is_transient_load_error(err), "expected transient: {err}");
        }
        for err in ["no session abc-123", "unknown session id", "session not found", "invalid session format"] {
            assert!(!is_transient_load_error(err), "expected non-transient: {err}");
        }
    }

    #[test]
    fn acp_worker_mode_enforces_auto_workspace_and_deny_paths() {
        let (cwd, denied) = (Path::new("/tmp/worktree"), vec!["/tmp/worktree/secret/".into()]);
        assert_eq!(acp_worker_mode("auto", "Write", &json!({"file_path": "src/main.rs"}), cwd, &[], &denied), Mode::Allow);
        assert_eq!(acp_worker_mode("auto", "Write", &json!({"file_path": "/etc/hosts"}), cwd, &[], &denied), Mode::Card);
        assert_eq!(acp_worker_mode("auto", "Bash", &json!({"command": "cargo test"}), cwd, &[], &denied), Mode::Allow);
        assert_eq!(acp_worker_mode("auto", "Bash", &json!({"command": "rm -rf /tmp/x"}), cwd, &[], &denied), Mode::Card);
        for (m, t) in [("auto", "Read"), ("bypassPermissions", "Write")] {
            assert!(matches!(acp_worker_mode(m, t, &json!({"file_path": "/tmp/worktree/secret/key"}), cwd, &[], &denied), Mode::Deny(_)));
        }
    }
}
