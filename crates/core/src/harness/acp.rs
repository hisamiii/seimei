//! The dispatcher's session on an ACP agent or `codex app-server`: one prompt at a time, the system prompt in a new session's first one (Codex: its developer instructions), and the agent's updates as [`Ev`]s.

use std::collections::{HashMap, VecDeque};
use std::path::Path;
use std::sync::Arc;

use seimei_proto::acp::{self, Event, Update};
use seimei_proto::{BoxFuture, Permission, PermissionRequest, codex};
use serde_json::{Value, json};

use super::{Ev, Fut, Harness, Spec};
use crate::dispatcher::Seimei;
use crate::workers::{Mode, acp_mode, acp_servers, shaped};

pub struct Session {
    client: acp::Client,
    queue: VecDeque<Ev>,
    /// seimei's system prompt, until a new session's first prompt carries it.
    prompt: Option<String>,
    /// A prompt runs: what is sent meanwhile waits for its end.
    turn: bool,
    /// Steers sent mid-turn whose superseded prompt has not answered yet: each answer is the steer's model step.
    steers: usize,
    /// Interrupt was requested for the active turn; waiting messages are dropped on turn end.
    stopping: bool,
    waiting: Vec<(String, Vec<(String, String)>)>,
    /// The reply so far, whole once something else comes.
    reply: String,
    /// The thought so far, whole once something else comes.
    thought: String,
    thinking: bool,
    /// Codex's latest token use of the thread, for the turn's end, and the model it runs.
    usage: Option<Value>,
    model: String,
    /// Antigravity CLI session: read turn token totals and compaction state from its transcript on disk.
    is_agy: bool,
    /// Last seen `CHECKPOINT` count in an Antigravity transcript, to emit `Ev::Compacted` when one lands.
    agy_checkpoints: usize,
    /// True while a manual or idle `/compact` turn is running on an Antigravity session.
    compacting: bool,
}

impl Session {
    /// Load the session it had, or start a new one when there is none or the agent cannot load it.
    pub async fn connect(spec: Spec) -> Result<Session, String> {
        let a = spec.agent.clone().expect("an ACP agent");
        let mut http = spec.mcp_servers.clone();
        http.insert("seimei".into(), Value::Object(spec.own_server.clone()));
        let mut stdio = spec.mcp_stdio_servers.clone();
        stdio.insert("seimei".into(), Value::Object(spec.own_stdio_server.clone()));
        let mut env = spec.env.clone();
        env.extend(a.env);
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
            env_remove: vec![],
            mcp_servers: acp_servers(stdio),
            mcp_http_servers: acp_servers(http),
            load: (!spec.fresh).then(|| spec.session.clone()),
            model: model.clone(),
            // Codex takes the system prompt as the thread's developer instructions, on a resumed thread too.
            instructions: (a.protocol == "codex").then(|| spec.prompt.clone()),
        };
        let side = || -> Arc<dyn acp::Handler> { Arc::new(Side { seimei: spec.handler.clone(), own: own(&spec) }) };
        let open = async |opts: &acp::Options| match a.protocol.as_str() {
            "codex" => codex::connect(opts.clone(), side()).await,
            _ => spec.acp.connect(opts.clone(), side()).await,
        };
        let mut client = match open(&opts).await {
            Ok(c) => c,
            // Only an agent that refuses the session starts a new one; a timeout or a crash keeps it for the retry.
            Err(e @ (acp::Error::Refused(_) | acp::Error::Unsupported(_))) if opts.load.is_some() => {
                eprintln!("seimei: dispatcher: session {} did not load ({e}); starting a new one", spec.session);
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
            .or_else(|| client.session["model"].as_str().map(String::from))
            .unwrap_or(fallback_model);
        let agy_checkpoints = if is_agy {
            let sid = client.session_id.clone();
            tokio::task::spawn_blocking(move || crate::agy::checkpoint_count(None, &sid)).await.unwrap_or(0)
        } else {
            0
        };
        Ok(Session {
            client,
            queue: VecDeque::new(),
            prompt,
            turn: false,
            steers: 0,
            stopping: false,
            waiting: vec![],
            reply: String::new(),
            thought: String::new(),
            thinking: false,
            usage: None,
            model,
            is_agy,
            agy_checkpoints,
            compacting: false,
        })
    }

    /// Whether a message sent mid-turn can steer the running turn directly.
    fn can_steer(&self) -> bool {
        self.is_agy || self.client.supports_steer()
    }

    /// A new turn (or a mid-turn steer) on a message: its text, and its images as blocks where the agent takes them.
    fn start(&mut self, text: &str, images: &[(String, String)]) -> Result<(), String> {
        let mut text = match self.prompt.take() {
            Some(p) => format!("{p}\n\n{text}"),
            None => text.to_string(),
        };
        let sent = if self.client.takes_images() {
            let mut blocks: Vec<Value> =
                images.iter().map(|(kind, data)| json!({"type": "image", "mimeType": kind, "data": data})).collect();
            blocks.push(json!({"type": "text", "text": text}));
            self.client.prompt(blocks)
        } else {
            if !images.is_empty() {
                text = format!("[The user attached {} photo(s), which this agent cannot see.]\n{text}", images.len());
            }
            self.client.prompt_text(&text)
        };
        sent.map_err(|e| e.to_string())?;
        self.stopping = false;
        if self.turn {
            // The running prompt still answers and may still be saying something: the step waits for that answer.
            self.steers += 1;
            return Ok(());
        }
        self.said();
        self.flush_thought();
        self.turn = true;
        self.queue.push_back(Ev::Step);
        Ok(())
    }

    /// The token use since the last report: the Antigravity transcript's totals, else the agent's last usage update.
    async fn push_usage(&mut self) {
        let session = self.client.session_id.clone();
        if self.is_agy {
            self.usage = None;
            let sid = session.clone();
            let usage = tokio::task::spawn_blocking(move || crate::agy::session_usage(None, &sid)).await;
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
                self.flush_thought();
                self.reply.push_str(&t);
                self.queue.push_back(Ev::Text(t));
            }
            Event::Update(Update::Thought(t)) => {
                if !self.thinking {
                    if t.trim().is_empty() {
                        return;
                    }
                    self.said();
                    self.thinking = true;
                    self.queue.push_back(Ev::Thinking);
                }
                self.thought.push_str(&t);
            }
            Event::Update(Update::ToolCall(t)) => {
                self.said();
                self.flush_thought();
                let (name, input) = shaped(&t);
                self.queue.push_back(Ev::Tool { id: t.id, name, input, agent: None });
            }
            Event::Update(Update::ToolCallUpdate(t)) if matches!(t.status.as_str(), "completed" | "failed") => {
                self.said();
                self.flush_thought();
                let error = t.status == "failed";
                self.queue.push_back(Ev::Result { id: t.id, text: t.content.join("\n"), error });
            }
            Event::Update(Update::Compacted) => {
                self.said();
                self.flush_thought();
                self.queue.push_back(Ev::Compacted);
            }
            Event::Update(Update::Usage(u)) => self.usage = Some(u),
            Event::Update(Update::RateLimits(snap)) => self.queue.extend(windows(&snap).into_iter().map(Ev::RateLimit)),
            Event::Update(_) => {}
            Event::Superseded(end) => {
                if let Err(e) = &end {
                    eprintln!("seimei: dispatcher: a superseded prompt failed: {e}");
                }
                // A boundary no steer waits for is stale: it must not step the turn.
                if self.steers == 0 {
                    return;
                }
                // The old prompt is done: what it said goes out under its own message, then the steer's step starts.
                self.steers -= 1;
                self.said();
                self.flush_thought();
                self.push_usage().await;
                self.queue.push_back(Ev::Step);
            }
            Event::TurnEnd(end) => {
                // A turn that ends before its superseded prompts answered still took the steer: its last reply answers it.
                if std::mem::take(&mut self.steers) > 0 {
                    self.queue.push_back(Ev::Step);
                }
                self.said();
                self.flush_thought();
                self.turn = false;
                let cancelled = std::mem::take(&mut self.stopping) || end.as_deref() == Ok("cancelled");
                let succeeded = !cancelled && end.as_deref() == Ok("end_turn");
                if self.is_agy {
                    let sid = self.client.session_id.clone();
                    let cp = tokio::task::spawn_blocking(move || crate::agy::checkpoint_count(None, &sid))
                        .await
                        .unwrap_or(self.agy_checkpoints);
                    let was_compacting = std::mem::take(&mut self.compacting);
                    if cp > self.agy_checkpoints || (was_compacting && succeeded) {
                        self.agy_checkpoints = cp;
                        self.queue.push_back(Ev::Compacted);
                    }
                }
                self.push_usage().await;
                let failed = match end {
                    Ok(r) if r == "end_turn" => None,
                    Ok(r) | Err(r) => Some(r),
                };
                self.queue.push_back(Ev::End(failed));
                if cancelled {
                    self.waiting.clear();
                } else if !self.waiting.is_empty() {
                    // What came during the turn goes on as the next one.
                    let waiting = std::mem::take(&mut self.waiting);
                    let waiting_n = waiting.len();
                    let text = waiting.iter().map(|(t, _)| t.as_str()).collect::<Vec<_>>().join("\n\n");
                    let images: Vec<(String, String)> = waiting.into_iter().flat_map(|(_, i)| i).collect();
                    if let Err(e) = self.start(&text, &images) {
                        let what = if waiting_n == 1 { "message" } else { "messages" };
                        self.queue
                            .push_back(Ev::End(Some(format!("the {what} sent during the turn did not go ({e})"))));
                    }
                }
            }
            Event::Unreadable(line) => {
                eprintln!("seimei: dispatcher: unreadable line: {}", crate::util::chars(&line, 200))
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

    fn resumes(&self) -> bool {
        self.client.resumes()
    }

    fn send(&mut self, text: &str, images: &[(String, String)]) -> Result<(), String> {
        if self.turn && !self.can_steer() {
            self.waiting.push((text.to_string(), images.to_vec()));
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
                let ev = self.client.recv().await?;
                self.read(ev).await;
            }
        })
    }

    fn interrupt(&mut self) -> Fut<'_, Result<(), String>> {
        self.stopping = self.turn;
        self.waiting.clear();
        Box::pin(async move { self.client.cancel().map_err(|e| e.to_string()) })
    }

    fn compact(&mut self) -> Fut<'_, Result<(), String>> {
        if !self.is_agy {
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
        if !self.is_agy {
            return Box::pin(async { Ok(0) });
        }
        let sid = self.client.session_id.clone();
        Box::pin(async move {
            Ok(tokio::task::spawn_blocking(move || crate::agy::context_used(None, &sid)).await.unwrap_or(0))
        })
    }

    fn close(&mut self) -> Fut<'_, ()> {
        Box::pin(async move {
            self.client.close().await;
        })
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

/// The tools that never ask: seimei's own and the plugins'.
fn own(spec: &Spec) -> Vec<String> {
    [vec!["mcp__seimei".into()], spec.allowed_tools.clone()].concat()
}

/// What the agent asks of seimei: permission, through the dispatcher's mode and then a card.
/// Only the once options are ever picked: an agent's always rules would be rules seimei cannot see.
struct Side {
    seimei: Arc<Seimei>,
    own: Vec<String>,
}

impl acp::Handler for Side {
    fn permission(&self, req: acp::PermissionRequest) -> BoxFuture<acp::Outcome> {
        let (seimei, own) = (self.seimei.clone(), self.own.clone());
        Box::pin(async move {
            let pick = |kind: &str| req.options.iter().find(|o| o.kind == kind).map(|o| o.id.clone());
            let reject = pick("reject_once").map_or(acp::Outcome::Cancelled, acp::Outcome::Selected);
            let Some(allow) = pick("allow_once") else { return reject };
            let (tool, input) = shaped(&req.tool);
            match acp_mode(seimei.mode(), &tool, &own) {
                Mode::Allow => return acp::Outcome::Selected(allow),
                Mode::Deny(_) => return reject,
                Mode::Card => {}
            }
            let ask = PermissionRequest {
                tool_name: tool,
                input,
                tool_use_id: Some(req.tool.id.clone()),
                description: Some(req.tool.title.clone()).filter(|t| !t.is_empty()),
                ..PermissionRequest::default()
            };
            match seimei.card(&ask).await {
                Permission::Allow { .. } => acp::Outcome::Selected(allow),
                Permission::Deny { .. } => reject,
            }
        })
    }

    /// Before the session opens: Codex starts its MCP servers then, and seimei's own checks the process.
    fn spawned(&self, pid: u32) {
        self.seimei.spawned(pid);
    }

    /// Codex's questions as the question cards AskUserQuestion raises; a skipped one gets no answer.
    fn questions(&self, qs: Vec<acp::Question>) -> BoxFuture<HashMap<String, Vec<String>>> {
        let seimei = self.seimei.clone();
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
            let Permission::Allow { updated_input: Some(got), .. } = seimei.ask(&json!({"questions": asked})).await
            else {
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
            queue: VecDeque::new(),
            prompt: None,
            turn: false,
            steers: 0,
            stopping: false,
            waiting: vec![],
            reply: String::new(),
            thought: String::new(),
            thinking: false,
            usage: None,
            model: "fake".into(),
            is_agy,
            agy_checkpoints: 0,
            compacting: false,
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
                Ev::End(why) => format!("end:{}", why.unwrap_or_default()),
                Ev::Compacted => "compacted".into(),
                _ => "other".into(),
            })
            .collect()
    }

    fn text(t: &str) -> Event {
        Event::Update(Update::Text(t.into()))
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
            if let Ev::End(why) = ev {
                assert_eq!(why.as_deref(), Some("cancelled"));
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

        // The first prompt answers: its reply and usage go out, then the first steer's step.
        sess.read(Event::Update(Update::Usage(json!({"inputTokens": 120, "outputTokens": 15})))).await;
        sess.read(Event::Superseded(Ok("end_turn".into()))).await;
        assert_eq!(taken(&mut sess), ["reply:old answer", "usage:120", "step"]);

        // The second superseded prompt: its reply, no usage update to report, the next step.
        sess.read(text("on it")).await;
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

    #[tokio::test]
    async fn failed_or_cancelled_compact_turn_does_not_emit_compacted() {
        let (mut sess, dir) = fake("compact", false, true).await;
        sess.turn = true;
        sess.compacting = true;

        // Cancelled compact turn with no new checkpoint must not emit Ev::Compacted.
        sess.read(Event::TurnEnd(Ok("cancelled".into()))).await;
        assert!(!sess.compacting);
        assert!(!sess.queue.iter().any(|ev| matches!(ev, Ev::Compacted)));
        assert!(sess.queue.iter().any(|ev| matches!(ev, Ev::End(Some(r)) if r == "cancelled")));
        sess.queue.clear();

        // Errored compact turn with no new checkpoint must not emit Ev::Compacted.
        sess.turn = true;
        sess.compacting = true;
        sess.read(Event::TurnEnd(Err("backend error".into()))).await;
        assert!(!sess.compacting);
        assert!(!sess.queue.iter().any(|ev| matches!(ev, Ev::Compacted)));
        assert!(sess.queue.iter().any(|ev| matches!(ev, Ev::End(Some(r)) if r == "backend error")));
        sess.queue.clear();

        // Successful compact turn emits Ev::Compacted.
        sess.turn = true;
        sess.compacting = true;
        sess.read(Event::TurnEnd(Ok("end_turn".into()))).await;
        assert!(!sess.compacting);
        assert!(sess.queue.iter().any(|ev| matches!(ev, Ev::Compacted)));
        assert!(sess.queue.iter().any(|ev| matches!(ev, Ev::End(None))));

        sess.close().await;
        let _ = std::fs::remove_dir_all(&dir);
    }
}
