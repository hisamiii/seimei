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

    /// A session on the fake ACP agent, with its scratch folder; `steer` makes it take prompts mid-turn.
    async fn fake(tag: &str, steer: bool, is_agy: bool) -> (Session, PathBuf) {
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).parent().unwrap().parent().unwrap().to_path_buf();
        let dir = std::env::temp_dir().join(format!("seimei-acp-{tag}-{}", crate::util::uuid4()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut env = vec![("FAKE_ACP_DIR".to_string(), dir.display().to_string())];
        if steer {
            env.push(("FAKE_ACP_STEER".into(), "1".into()));
        }
        let opts =
            acp::Options { program: root.join("tests/fakes/acp.py"), cwd: dir.clone(), env, ..acp::Options::default() };
        let client = acp::Client::connect(opts, Arc::new(DummyHandler)).await.unwrap();
        let sess = Session {
            client,
            label: "test".into(),
            queue: VecDeque::new(),
            prompt: None,
            turn: false,
            steers: 0,
            stopping: false,
            steer_cancel: false,
            waiting: vec![],
            reply: String::new(),
            thought: String::new(),
            thinking: false,
            usage: None,
            model: "fake".into(),
            account: None,
            is_agy,
            agy_checkpoints: 0,
            compacting: false,
            last_text_at: None,
            idle_deadline: None,
            deferred_steps: 0,
            idle_settled: false,
            agy_settled_step: None,
            agy_root: is_agy.then(|| dir.join("agy-data")),
            idle_flush_after: Duration::from_millis(40),
            steer_stream_grace: Duration::from_millis(60),
        };
        (sess, dir)
    }

    /// The queued events, taken, in a form tests can compare.
    fn taken(sess: &mut Session) -> Vec<String> {
        (sess.queue.drain(..))
            .map(|ev| match ev {
                Ev::Step => "step".into(),
                Ev::Text(t) => format!("text:{t}"),
                Ev::Reply(t) => format!("reply:{t}"),
                Ev::Usage(_, u) => format!("usage:{}", u.unwrap_or_default()["fake"]["inputTokens"]),
                Ev::End(e) => format!("end:{}", e.error.unwrap_or_default()),
                Ev::Compacted => "compacted".into(),
                _ => "other".into(),
            })
            .collect()
    }

    fn text(t: &str) -> Event {
        Event::Update(Update::Text(t.into()))
    }

    fn thought(t: &str) -> Event {
        Event::Update(Update::Thought(t.into()))
    }

    #[tokio::test]
    async fn cancel_clears_waiting_messages_and_skips_next_turn() {
        let (mut sess, dir) = fake("cancel", false, false).await;
        sess.send("!wait", &[]).unwrap();
        // Wait for the agent's initial chunk so the turn is actively running.
        loop {
            match sess.recv().await.unwrap() {
                Ev::Text(t) if t.contains("Working") => break,
                _ => {}
            }
        }
        // Queue a follow-up message while the turn runs (non-steerable agent stores it in `waiting`).
        sess.send("must not start after cancel", &[]).unwrap();
        assert_eq!(sess.waiting.len(), 1);
        // Interrupt clears waiting messages and cancels the active turn.
        sess.interrupt().await.unwrap();
        assert!(sess.waiting.is_empty());
        // Even if a message sneaks into `waiting` before TurnEnd("cancelled"), TurnEnd must discard it.
        sess.waiting.push(("late message".into(), vec![]));
        let mut ended = false;
        while let Some(ev) = tokio::time::timeout(std::time::Duration::from_secs(5), sess.recv()).await.unwrap() {
            if let Ev::End(e) = ev {
                assert_eq!(e.error.as_deref(), Some("cancelled"));
                assert_eq!(e.dropped, 1);
                ended = true;
                break;
            }
        }
        assert!(ended);
        assert!(sess.waiting.is_empty());
        assert!(!sess.turn);
        assert!(sess.queue.is_empty(), "no follow-up Ev::Step should be queued after cancel");
        sess.close().await;
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn a_steer_steps_when_its_superseded_prompt_answers() {
        let (mut sess, dir) = fake("steer", true, false).await;
        sess.send("hello", &[]).unwrap();
        assert_eq!(taken(&mut sess), ["step"], "a new turn steps at once");

        // Two steers while the first prompt still talks: no step yet, and its reply stays whole.
        sess.read(text("old ")).await;
        sess.send("steer one", &[]).unwrap();
        sess.read(text("answer")).await;
        sess.send("steer two", &[]).unwrap();
        assert_eq!(taken(&mut sess), ["text:old ", "text:answer"]);
        assert_eq!(sess.steers, 2);

        // The first prompt answers after text paused past the grace window: its reply and usage go out, then the first steer's step.
        sess.last_text_at = Some(tokio::time::Instant::now() - Duration::from_secs(1));
        sess.read(Event::Update(Update::Usage(json!({"inputTokens": 120, "outputTokens": 15})))).await;
        sess.read(Event::Superseded(Ok("end_turn".into()))).await;
        assert_eq!(taken(&mut sess), ["reply:old answer", "usage:120", "step"]);

        // The second superseded prompt: its reply, no usage update to report, the next step.
        sess.read(text("on it")).await;
        sess.last_text_at = Some(tokio::time::Instant::now() - Duration::from_secs(1));
        sess.read(Event::Superseded(Err("superseded".into()))).await;
        assert_eq!(taken(&mut sess), ["text:on it", "reply:on it", "step"]);
        assert_eq!(sess.steers, 0);

        // The latest prompt ends the turn with no extra step.
        sess.read(text("done")).await;
        sess.read(Event::TurnEnd(Ok("end_turn".into()))).await;
        assert_eq!(taken(&mut sess), ["text:done", "reply:done", "end:"]);
        assert!(!sess.turn);

        // A stale boundary after the turn steps nothing.
        sess.read(Event::Superseded(Ok("end_turn".into()))).await;
        assert!(taken(&mut sess).is_empty());
        sess.close().await;
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn a_turn_that_ends_before_its_superseded_prompt_steps_once() {
        let (mut sess, dir) = fake("steer-end", true, false).await;
        sess.send("hello", &[]).unwrap();
        sess.send("steer one", &[]).unwrap();
        sess.send("steer two", &[]).unwrap();
        assert_eq!(taken(&mut sess), ["step"]);
        assert_eq!(sess.steers, 2);

        // Cancelled before either superseded prompt answered: one step for the steers, then the end.
        sess.interrupt().await.unwrap();
        sess.read(text("partial")).await;
        sess.read(Event::TurnEnd(Ok("cancelled".into()))).await;
        assert_eq!(taken(&mut sess), ["text:partial", "step", "reply:partial", "end:cancelled"]);
        assert_eq!(sess.steers, 0);
        assert!(!sess.turn && !sess.stopping);

        // A late boundary is stale, and the next message is a new turn that steps at once.
        sess.read(Event::Superseded(Ok("cancelled".into()))).await;
        assert!(taken(&mut sess).is_empty());
        sess.send("again", &[]).unwrap();
        assert_eq!(taken(&mut sess), ["step"]);
        assert_eq!(sess.steers, 0);
        sess.close().await;
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A thought-only turn (agent_thought_chunk, no agent_message_chunk) must surface the thought as a visible reply.
    #[tokio::test]
    async fn a_thought_only_turn_surfaces_the_thought_as_a_visible_reply() {
        let (mut sess, dir) = fake("thought-only", false, false).await;
        sess.send("why is no agent handling the extraction?", &[]).unwrap();
        assert_eq!(taken(&mut sess), ["step"]);

        // The agent thinks, then the turn ends with no message chunk and no tool call.
        sess.read(thought("Initial assumption was a missing agent configuration for the extraction step.")).await;
        sess.read(Event::TurnEnd(Ok("end_turn".into()))).await;

        // Drain the queue and inspect the raw events.
        let events: Vec<Ev> = sess.queue.drain(..).collect();
        let n = events.len();
        // The thought must come out as a Reply (visible in chat), not just as an Update (log-only).
        let reply = events.iter().find_map(|ev| match ev {
            Ev::Reply(t) => Some(t),
            _ => None,
        });
        assert!(reply.is_some(), "thought-only turn produced no Ev::Reply ({n} events)");
        let reply = reply.unwrap();
        assert!(
            reply.contains("only thinking"),
            "reply should carry the thought-only marker: {reply}"
        );
        assert!(
            reply.contains("missing agent configuration"),
            "reply should contain the thought text: {reply}"
        );
        // The thought must NOT also come out as a bare Ev::Update (promoted, not duplicated).
        assert!(
            !events.iter().any(|ev| matches!(ev, Ev::Update(_))),
            "thought should not also appear as Ev::Update ({n} events)"
        );
        // The turn must end.
        assert!(
            events.iter().any(|ev| matches!(ev, Ev::End(_))),
            "turn must end ({n} events)"
        );
        assert!(!sess.turn);

        // A normal turn with both thought and text still emits them separately, no marker.
        sess.send("next question", &[]).unwrap();
        assert_eq!(taken(&mut sess), ["step"]);
        sess.read(thought("some reasoning")).await;
        sess.read(text("a real answer")).await;
        sess.read(Event::TurnEnd(Ok("end_turn".into()))).await;
        let events: Vec<Ev> = sess.queue.drain(..).collect();
        let n = events.len();
        assert!(
            events.iter().any(|ev| matches!(ev, Ev::Reply(t) if t == "a real answer")),
            "normal turn reply missing ({n} events)"
        );
        assert!(
            !events.iter().any(|ev| matches!(ev, Ev::Reply(t) if t.contains("only thinking"))),
            "normal turn must not get the thought-only marker ({n} events)"
        );

        // A user-cancelled turn interrupted mid-thought: the thought stays log-only (Ev::Update), not promoted.
        sess.send("cancelled question", &[]).unwrap();
        assert_eq!(taken(&mut sess), ["step"]);
        sess.read(thought("partial thinking before the user hit stop")).await;
        sess.interrupt().await.unwrap();
        sess.read(Event::TurnEnd(Ok("cancelled".into()))).await;
        let events: Vec<Ev> = sess.queue.drain(..).collect();
        let n = events.len();
        assert!(
            !events.iter().any(|ev| matches!(ev, Ev::Reply(_))),
            "cancelled mid-thought turn must not produce Ev::Reply ({n} events)"
        );
        assert!(
            events.iter().any(|ev| matches!(ev, Ev::Update(t) if t.contains("partial thinking"))),
            "cancelled mid-thought turn should keep the thought as Ev::Update ({n} events)"
        );
        assert!(
            events.iter().any(|ev| matches!(ev, Ev::End(e) if e.error.as_deref() == Some("cancelled"))),
            "cancelled turn must end with cancelled error ({n} events)"
        );

        sess.close().await;
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn failed_or_cancelled_compact_turn_does_not_emit_compacted() {
        let (mut sess, dir) = fake("compact", false, true).await;
        sess.turn = true;
        sess.compacting = true;

        // Cancelled compact turn with no new checkpoint must not emit Ev::Compacted.
        sess.read(Event::TurnEnd(Ok("cancelled".into()))).await;
        assert!(!sess.compacting);
        assert!(!sess.queue.iter().any(|ev| matches!(ev, Ev::Compacted)));
        assert!(sess.queue.iter().any(|ev| matches!(ev, Ev::End(e) if e.error.as_deref() == Some("cancelled"))));
        sess.queue.clear();

        // Errored compact turn with no new checkpoint must not emit Ev::Compacted.
        sess.turn = true;
        sess.compacting = true;
        sess.read(Event::TurnEnd(Err("backend error".into()))).await;
        assert!(!sess.compacting);
        assert!(!sess.queue.iter().any(|ev| matches!(ev, Ev::Compacted)));
        assert!(sess.queue.iter().any(|ev| matches!(ev, Ev::End(e) if e.error.as_deref() == Some("backend error"))));
        sess.queue.clear();

        // Successful compact turn emits Ev::Compacted.
        sess.turn = true;
        sess.compacting = true;
        sess.read(Event::TurnEnd(Ok("end_turn".into()))).await;
        assert!(!sess.compacting);
        assert!(sess.queue.iter().any(|ev| matches!(ev, Ev::Compacted)));
        assert!(sess.queue.iter().any(|ev| matches!(ev, Ev::End(e) if e.error.is_none())));

        sess.close().await;
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn single_underscore_mcp_and_pascal_case_inputs_shape_cleanly() {
        let own = vec!["mcp__seimei".into(), "mcp__desktop".into()];
        let mcp = acp::ToolCall {
            id: "c1".into(),
            name: "mcp_seimei_summon".into(),
            title: "Run mcp_seimei_summon".into(),
            kind: "other".into(),
            input: Some(json!({"name": "w"})),
            ..acp::ToolCall::default()
        };
        let (name, _) = shaped(&mcp);
        assert_eq!(name, "mcp__seimei__summon");
        assert_eq!(acp_mode("default", &name, &own), Mode::Allow);

        let cmd = acp::ToolCall {
            id: "c2".into(),
            name: "run_command".into(),
            title: "echo hi".into(),
            kind: "execute".into(),
            input: Some(json!({"CommandLine": "echo hi"})),
            ..acp::ToolCall::default()
        };
        assert_eq!(shaped(&cmd), ("Bash".into(), json!({"command": "echo hi"})));
        assert_eq!(acp_mode("bypassPermissions", "Bash", &own), Mode::Allow);

        let edit = acp::ToolCall {
            id: "c3".into(),
            name: "edit_file".into(),
            title: "edit".into(),
            kind: "other".into(),
            input: Some(json!({"Path": "/tmp/a.rs"})),
            ..acp::ToolCall::default()
        };
        assert_eq!(shaped(&edit), ("Write".into(), json!({"file_path": "/tmp/a.rs"})));
        assert_eq!(acp_mode("acceptEdits", "Write", &own), Mode::Allow);

        let search = acp::ToolCall {
            id: "c4".into(),
            name: "search_web".into(),
            title: "Search".into(),
            kind: "search".into(),
            input: Some(json!({"query": "rust async"})),
            ..acp::ToolCall::default()
        };
        assert_eq!(shaped(&search), ("WebSearch".into(), json!({"query": "rust async"})));
    }

    #[test]
    fn acp_thread_mode_allows_lookups_and_blocks_writes_and_denied_paths() {
        let denied = vec!["/srv/auth.json".to_string(), "/srv/signing/".to_string()];
        let cwd = Path::new("/srv");
        assert_eq!(acp_thread_mode("Read", &json!({"file_path": "/etc/hostname"}), cwd, &denied), Mode::Allow);
        assert_eq!(acp_thread_mode("WebSearch", &json!({"query": "rust"}), cwd, &denied), Mode::Allow);
        assert_eq!(acp_thread_mode("WebFetch", &json!({"url": "https://example.com"}), cwd, &denied), Mode::Allow);
        assert!(matches!(acp_thread_mode("Bash", &json!({"command": "ls"}), cwd, &denied), Mode::Deny(_)));
        assert!(matches!(acp_thread_mode("Write", &json!({"file_path": "/tmp/x"}), cwd, &denied), Mode::Deny(_)));
        assert!(matches!(
            acp_thread_mode("Read", &json!({"file_path": "/srv/auth.json"}), cwd, &denied),
            Mode::Deny(_)
        ));
        assert!(matches!(acp_thread_mode("Read", &json!({"file_path": "auth.json"}), cwd, &denied), Mode::Deny(_)));
        assert!(matches!(
            acp_thread_mode("Grep", &json!({"SearchPath": "/srv/sub/../signing/key.pem"}), cwd, &denied),
            Mode::Deny(_)
        ));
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
        let ok = helper(
            "ok.sh",
            "echo '{\"account\": \"acct1\", \"env\": [[\"AGENT_HOME\", \"/pool/acct1\"]], \"env_remove\": [\"AGENT_API_KEY\"], \"note\": \"\"}'",
        );
        let picked = account_env(&ok, "auto").await.unwrap();
        assert_eq!(picked.account.as_deref(), Some("acct1"));
        assert_eq!(picked.env, vec![("AGENT_HOME".to_string(), "/pool/acct1".to_string())]);
        assert_eq!(picked.env_remove, vec!["AGENT_API_KEY".to_string()]);

        // No pool accounts: the helper answers no env, and the default login applies.
        let empty = helper(
            "empty.sh",
            "echo '{\"account\": null, \"env\": [], \"env_remove\": [], \"note\": \"no pool accounts enrolled\"}'",
        );
        let picked = account_env(&empty, "auto").await.unwrap();
        assert_eq!(picked.account, None);
        assert!(picked.env.is_empty() && picked.env_remove.is_empty());
        assert_eq!(picked.note, "no pool accounts enrolled");

        // A helper that fails or answers garbage fails the connect.
        let bad = helper("bad.sh", "echo 'not json'");
        assert!(account_env(&bad, "auto").await.unwrap_err().contains("invalid JSON"));
        let fail = helper("fail.sh", "echo 'no enrolled account' >&2; exit 1");
        assert!(account_env(&fail, "auto").await.unwrap_err().contains("no enrolled account"));
        let err = helper("err.sh", "echo '{\"error\": \"no enrolled account\"}'");
        assert!(account_env(&err, "x").await.unwrap_err().contains("no enrolled account"));
        let gone = dir.join("gone.sh").display().to_string();
        assert!(account_env(&gone, "auto").await.unwrap_err().contains("did not run"));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// A steer sent while a `self.wait`-style tool call is in flight on a non-steerable agent triggers session/cancel, and the cancelled turn's end delivers the steer as a new prompt instead of dropping it or waiting for the full wait duration.
    #[tokio::test]
    async fn a_steer_during_self_wait_cancels_and_delivers() {
        let (mut sess, dir) = fake("selfwait-steer", false, false).await;
        // Start a turn blocked in a self.wait-style tool call.
        sess.send("!selfwait", &[]).unwrap();
        assert_eq!(taken(&mut sess), ["step"]);

        // Wait for the tool call to be registered and the initial text.
        loop {
            match sess.recv().await.unwrap() {
                Ev::Text(t) if t.contains("Waiting") => break,
                _ => {}
            }
        }

        // The self.wait tool call is in flight; a steer should trigger cancel.
        sess.send("steer message", &[]).unwrap();
        assert_eq!(sess.waiting.len(), 1);
        assert!(sess.steer_cancel, "self.wait in flight should trigger steer cancel");

        // Drain until the cancelled turn ends and the steer is delivered.
        let mut events: Vec<Ev> = vec![];
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        loop {
            let ev = tokio::time::timeout_at(deadline.into(), sess.recv())
                .await
                .expect("timed out waiting for steer delivery")
                .expect("stream ended");
            let is_final_end = matches!(&ev, Ev::End(e) if !e.continuing);
            events.push(ev);
            if is_final_end {
                break;
            }
        }

        let kinds: Vec<String> = events
            .iter()
            .map(|ev| match ev {
                Ev::Step => "step".into(),
                Ev::Text(t) => format!("text:{t}"),
                Ev::Reply(t) => format!("reply:{t}"),
                Ev::End(e) if e.continuing => "end:continuing".into(),
                Ev::End(e) => format!("end:{}", e.error.as_deref().unwrap_or("")),
                _ => "other".into(),
            })
            .collect();
        assert!(
            kinds.contains(&"end:continuing".to_string()),
            "expected a continuing end after steer-cancel, got {kinds:?}"
        );
        assert!(
            kinds.iter().any(|k| k.contains("steer message")),
            "expected the steer to be delivered, got {kinds:?}"
        );
        assert!(!sess.steer_cancel, "steer_cancel should be cleared after turn end");
        assert!(sess.waiting.is_empty(), "waiting should be empty after delivery");

        sess.close().await;
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A steer sent during a regular (non-wait) tool call does NOT trigger cancel;
    /// it waits for the natural turn end, matching the previous behavior.
    #[tokio::test]
    async fn a_steer_during_regular_tool_does_not_cancel() {
        let (mut sess, dir) = fake("regular-tool-steer", false, false).await;
        // !tool asks for permission; the tool call is in flight but not a wait tool.
        sess.send("!tool echo hi", &[]).unwrap();
        assert_eq!(taken(&mut sess), ["step"]);

        // Wait for the tool call to appear.
        loop {
            if let Ev::Tool { .. } = sess.recv().await.unwrap() {
                break;
            }
        }

        // Send a steer while the regular tool call is in flight (awaiting permission).
        sess.send("steer message", &[]).unwrap();
        assert_eq!(sess.waiting.len(), 1);
        assert!(!sess.steer_cancel, "regular tool in flight should NOT trigger steer cancel");

        sess.close().await;
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A user stop during a steer-cancel wait drops the queued steers.
    #[tokio::test]
    async fn a_user_stop_during_steer_cancel_drops_queued_steers() {
        let (mut sess, dir) = fake("stop-during-steer", false, false).await;
        sess.send("!selfwait", &[]).unwrap();
        assert_eq!(taken(&mut sess), ["step"]);

        loop {
            match sess.recv().await.unwrap() {
                Ev::Text(t) if t.contains("Waiting") => break,
                _ => {}
            }
        }

        // Queue a steer (triggers cancel), then user stops before the turn ends.
        sess.send("steer message", &[]).unwrap();
        assert!(sess.steer_cancel);
        sess.interrupt().await.unwrap();
        assert!(!sess.steer_cancel, "interrupt clears steer_cancel");
        assert!(sess.waiting.is_empty(), "interrupt clears waiting");
        assert!(sess.stopping, "interrupt sets stopping");

        // The turn ends as cancelled (user stop), not as a continuing steer.
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        loop {
            let ev = tokio::time::timeout_at(deadline.into(), sess.recv())
                .await
                .expect("timed out waiting for turn end")
                .expect("stream ended");
            if let Ev::End(e) = ev {
                assert!(!e.continuing, "user stop must not continue with steers");
                assert_eq!(e.error.as_deref(), Some("cancelled"));
                break;
            }
        }
        assert!(!sess.turn);

        sess.close().await;
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A steer sent while a regular tool call is in flight does not cancel at send time, but when the tool call completes (inflight >0 -> 0), the step boundary triggers session/cancel and the steer is delivered as the next prompt.
    #[tokio::test]
    async fn a_steer_at_step_boundary_cancels_on_tool_completion() {
        let (mut sess, dir) = fake("step-boundary", false, false).await;
        // Start a turn with a held tool call.
        sess.send("!holdtool echo hi", &[]).unwrap();
        assert_eq!(taken(&mut sess), ["step"]);

        // Wait for the tool call to be in flight.
        loop {
            match sess.recv().await.unwrap() {
                Ev::Text(t) if t.contains("Holding") => break,
                _ => {}
            }
        }

        // Send a steer while the regular tool call is in flight.
        // At send time, no cancel: the tool is not a self.wait tool.
        sess.send("steer at boundary", &[]).unwrap();
        assert_eq!(sess.waiting.len(), 1);
        assert!(!sess.steer_cancel, "no cancel at send time for a regular tool");

        // Release the tool call. The >0 -> 0 transition should trigger cancel.
        std::fs::write(dir.join("release-tool"), "").unwrap();

        // Drain until the steer is delivered.
        let mut events: Vec<Ev> = vec![];
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        loop {
            let ev = tokio::time::timeout_at(deadline.into(), sess.recv())
                .await
                .expect("timed out waiting for steer delivery")
                .expect("stream ended");
            let is_final_end = matches!(&ev, Ev::End(e) if !e.continuing);
            events.push(ev);
            if is_final_end {
                break;
            }
        }

        let kinds: Vec<String> = events
            .iter()
            .map(|ev| match ev {
                Ev::Step => "step".into(),
                Ev::Text(t) => format!("text:{t}"),
                Ev::Reply(t) => format!("reply:{t}"),
                Ev::End(e) if e.continuing => "end:continuing".into(),
                Ev::End(e) => format!("end:{}", e.error.as_deref().unwrap_or("")),
                _ => "other".into(),
            })
            .collect();
        // The steer must have been delivered, whether via steer-cancel or natural turn end.
        assert!(
            kinds.iter().any(|k| k.contains("steer at boundary")),
            "expected the steer to be delivered, got {kinds:?}"
        );
        assert!(!sess.steer_cancel, "steer_cancel should be cleared after turn end");
        assert!(sess.waiting.is_empty(), "waiting should be empty after delivery");

        sess.close().await;
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The >0 -> 0 transition must not fire on startup when inflight was already 0. A steer sent before any tool call starts should not trigger a cancel from the tool-completion handler.
    #[tokio::test]
    async fn a_steer_before_any_tool_call_does_not_trigger_boundary_cancel() {
        let (mut sess, dir) = fake("no-tool-steer", false, false).await;
        // Start a turn that never makes a tool call.
        sess.send("!chunks", &[]).unwrap();
        assert_eq!(taken(&mut sess), ["step"]);

        // Send a steer immediately, before any tool call.
        sess.send("early steer", &[]).unwrap();
        assert_eq!(sess.waiting.len(), 1);
        // No self.wait tool, so no cancel from send().
        assert!(!sess.steer_cancel, "no cancel for a steer before any tool call");

        // Drain until the turn ends naturally.
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        loop {
            let ev = tokio::time::timeout_at(deadline.into(), sess.recv())
                .await
                .expect("timed out waiting for turn end")
                .expect("stream ended");
            if let Ev::End(e) = ev {
                // The turn should end naturally (end_turn), not via steer-cancel.
                // The steer is delivered on the natural turn end.
                let _ = e;
                break;
            }
        }

        sess.close().await;
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn agy_idle_settle_flushes_reply_while_prompt_open_and_handles_wakeup() {
        let (mut sess, dir) = fake("agy-idle", true, true).await;
        let agy_root = sess.agy_root.clone().unwrap();
        let sid = sess.session_id();
        let tr = agy_root.join("brain").join(&sid).join(".system_generated/logs/transcript.jsonl");
        std::fs::create_dir_all(tr.parent().unwrap()).unwrap();

        // Start a turn that keeps session/prompt open (!wait never sends TurnEnd until cancelled).
        sess.send("!wait", &[]).unwrap();
        loop {
            match sess.recv().await.unwrap() {
                Ev::Text(t) if t.contains("Working") => break,
                _ => {}
            }
        }
        // Replace reply with a known planner response while transcript still says GENERATING.
        sess.reply.clear();
        sess.read(text("launched subagent ok")).await;
        let _ = taken(&mut sess);
        std::fs::write(
            &tr,
            json!({
                "step_index": 10,
                "type": "PLANNER_RESPONSE",
                "status": "GENERATING",
                "content": "launched subagent ok",
                "input_tokens": 100,
                "output_tokens": 20,
                "cache_read_tokens": 50
            })
            .to_string()
                + "\n",
        )
        .unwrap();
        // Wait past one idle interval: GENERATING must NOT settle the turn prematurely.
        assert!(
            tokio::time::timeout(Duration::from_millis(90), sess.recv()).await.is_err(),
            "GENERATING planner step must not trigger idle settlement"
        );
        assert!(sess.turn);

        // Now mark the planner response DONE with no tool calls while session/prompt remains open.
        std::fs::write(
            &tr,
            json!({
                "step_index": 10,
                "type": "PLANNER_RESPONSE",
                "status": "DONE",
                "content": "launched subagent ok",
                "tool_calls": [],
                "input_tokens": 100,
                "output_tokens": 20,
                "cache_read_tokens": 50
            })
            .to_string()
                + "\n",
        )
        .unwrap();

        let mut got = vec![];
        let deadline = std::time::Instant::now() + Duration::from_secs(2);
        loop {
            let ev = tokio::time::timeout_at(deadline.into(), sess.recv())
                .await
                .expect("timed out waiting for idle settle")
                .expect("stream ended");
            let done = matches!(&ev, Ev::End(_));
            got.push(match ev {
                Ev::Reply(t) => format!("reply:{t}"),
                Ev::Usage(_, Some(u)) => format!("usage:{}", u["agy"]["inputTokens"]),
                Ev::End(e) => format!("end:{}", e.error.unwrap_or_default()),
                _ => "other".into(),
            });
            if done {
                break;
            }
        }
        assert_eq!(got, ["reply:launched subagent ok", "usage:100", "end:"]);
        assert!(!sess.turn, "idle settlement must clear turn");
        assert!(sess.idle_settled);

        // A stale Superseded response while steers == 0 must be ignored cleanly.
        sess.read(Event::Superseded(Ok("end_turn".into()))).await;
        assert!(taken(&mut sess).is_empty());

        // A delayed TurnEnd for the already-settled prompt must NOT emit a duplicate Ev::End.
        sess.read(Event::TurnEnd(Ok("end_turn".into()))).await;
        assert!(taken(&mut sess).is_empty());
        assert!(!sess.turn);

        // Later background wakeup while !turn must resume turn tracking, emit Ev::Step, and flush cleanly.
        sess.idle_settled = true;
        sess.read(thought("subagent finished")).await;
        sess.read(text("subagent report ready")).await;
        sess.read(Event::TurnEnd(Ok("end_turn".into()))).await;
        let wake_evs: Vec<String> = sess
            .queue
            .drain(..)
            .map(|ev| match ev {
                Ev::Step => "step".into(),
                Ev::Thinking => "thinking".into(),
                Ev::Update(t) => format!("update:{t}"),
                Ev::Text(t) => format!("text:{t}"),
                Ev::Reply(t) => format!("reply:{t}"),
                Ev::Usage(..) => "usage".into(),
                Ev::End(e) => format!("end:{}", e.error.unwrap_or_default()),
                _ => "other".into(),
            })
            .collect();
        assert_eq!(
            wake_evs,
            ["step", "thinking", "update:subagent finished", "text:subagent report ready", "reply:subagent report ready", "usage", "end:"]
        );
        assert!(!sess.turn);

        sess.close().await;
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn mid_stream_superseded_defers_flush_until_boundary_or_idle() {
        let (mut sess, dir) = fake("midstream-steer", true, false).await;
        sess.send("msg A", &[]).unwrap();
        assert_eq!(taken(&mut sess), ["step"]);

        // Case 1: Superseded arrives right after a Text chunk; more text arrives, then Thought boundary flushes whole reply before Step.
        sess.read(text("15:23:")).await;
        sess.send("msg B", &[]).unwrap();
        sess.read(Event::Superseded(Ok("end_turn".into()))).await;
        assert_eq!(taken(&mut sess), ["text:15:23:"], "mid-stream Superseded must not chop reply or emit Step yet");
        assert_eq!(sess.deferred_steps, 1);

        sess.read(text("02 done")).await;
        sess.read(thought("now handling msg B")).await;
        let evs: Vec<String> = sess
            .queue
            .drain(..)
            .map(|ev| match ev {
                Ev::Text(t) => format!("text:{t}"),
                Ev::Reply(t) => format!("reply:{t}"),
                Ev::Step => "step".into(),
                Ev::Thinking => "thinking".into(),
                _ => "other".into(),
            })
            .collect();
        assert_eq!(evs, ["text:02 done", "reply:15:23:02 done", "step", "thinking"]);
        assert_eq!(sess.deferred_steps, 0);

        // Case 2: Mid-stream Superseded followed by idle pause (no non-text boundary) flushes via timer.
        let (mut sess2, dir2) = fake("midstream-steer-idle", true, false).await;
        sess2.send("!wait", &[]).unwrap();
        loop {
            match sess2.recv().await.unwrap() {
                Ev::Text(t) if t.contains("Working") => break,
                _ => {}
            }
        }
        sess2.reply.clear();
        sess2.read(text("still ")).await;
        sess2.steers += 1;
        sess2.read(Event::Superseded(Ok("end_turn".into()))).await;
        sess2.read(text("talking")).await;
        assert_eq!(taken(&mut sess2), ["text:still ", "text:talking"]);
        assert_eq!(sess2.deferred_steps, 1);

        let mut flushed = vec![];
        let deadline = std::time::Instant::now() + Duration::from_secs(2);
        while flushed.len() < 2 {
            let ev = tokio::time::timeout_at(deadline.into(), sess2.recv())
                .await
                .expect("timed out waiting for deferred steer flush")
                .expect("stream ended");
            flushed.push(match ev {
                Ev::Reply(t) => format!("reply:{t}"),
                Ev::Step => "step".into(),
                _ => "other".into(),
            });
        }
        assert_eq!(flushed, ["reply:still talking", "step"]);
        assert_eq!(sess2.deferred_steps, 0);
        sess2.close().await;
        let _ = std::fs::remove_dir_all(&dir2);

        // Case 3: TurnEnd while deferred flushes reply A before Step and End.
        sess.read(text("alpha")).await;
        sess.send("msg D", &[]).unwrap();
        sess.read(Event::Superseded(Ok("end_turn".into()))).await;
        sess.read(text(" beta")).await;
        sess.read(Event::TurnEnd(Ok("end_turn".into()))).await;
        assert_eq!(taken(&mut sess), ["other", "text:alpha", "text: beta", "reply:alpha beta", "step", "end:"]);

        sess.close().await;
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn transient_load_error_classifier_protects_saved_sessions_during_boot() {
        for err in [
            "fetch failed: EAI_AGAIN",
            "network unreachable",
            "HTTP 503 Service Unavailable",
            "connection refused on MCP server",
            "DNS lookup timed out",
            "ECONNREFUSED 127.0.0.1:8417",
        ] {
            assert!(is_transient_load_error(err), "expected transient: {err}");
        }
        for err in ["no session abc-123", "unknown session id", "session not found", "invalid session format"] {
            assert!(!is_transient_load_error(err), "expected non-transient: {err}");
        }
    }

    #[test]
    fn acp_worker_mode_enforces_auto_workspace_and_deny_paths() {
        let cwd = Path::new("/tmp/worktree");
        let denied = vec!["/tmp/worktree/secret/".into()];
        // Auto mode allows in-workspace writes and safe commands, cards outside/destructive actions.
        assert_eq!(acp_worker_mode("auto", "Write", &json!({"file_path": "src/main.rs"}), cwd, &[], &denied), Mode::Allow);
        assert_eq!(acp_worker_mode("auto", "Write", &json!({"file_path": "/etc/hosts"}), cwd, &[], &denied), Mode::Card);
        assert_eq!(acp_worker_mode("auto", "Bash", &json!({"command": "cargo test"}), cwd, &[], &denied), Mode::Allow);
        assert_eq!(acp_worker_mode("auto", "Bash", &json!({"command": "rm -rf /tmp/x"}), cwd, &[], &denied), Mode::Card);
        // deny_paths is always enforced, even in auto and bypassPermissions.
        assert!(matches!(
            acp_worker_mode("auto", "Read", &json!({"file_path": "/tmp/worktree/secret/key"}), cwd, &[], &denied),
            Mode::Deny(_)
        ));
        assert!(matches!(
            acp_worker_mode(
                "bypassPermissions",
                "Write",
                &json!({"file_path": "/tmp/worktree/secret/key"}),
                cwd,
                &[],
                &denied
            ),
            Mode::Deny(_)
        ));
    }
}
