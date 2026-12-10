//! A session on Claude Code: its stream-json client, its options, and its messages as [`Ev`]s.

use std::collections::VecDeque;
use std::sync::{Arc, LazyLock};

use regex::Regex;
use seimei_proto::{Client, ContentBlock, Handler, Message, Options, ResultMessage, SystemPrompt, UserContent};
use serde_json::{Value, json};

use super::{Ev, Fut, Harness, Role, Spec, TurnEnd};
use crate::dispatcher::result_text;
use crate::util::as_text;
use crate::workers::{THREAD_TOOLS, harness};

/// The only skills a shikigami sees (the rest only fill its context).
const WORKER_SKILLS: [&str; 2] = ["code-review", "simplify"];

pub struct Session {
    client: Client,
    session: String,
    label: String,
    /// The events one message became, handed out one at a time.
    queue: VecDeque<Ev>,
    /// A turn this side started runs.
    turn: bool,
    /// A message cut into the running turn: that turn's end is not the turn's end.
    cut: bool,
    /// Local /effort commands whose synthetic reply and zero-turn result are not a turn of the task.
    quiet: u32,
}

impl Session {
    pub async fn connect(spec: Spec) -> Result<Session, String> {
        let handler: Arc<dyn Handler> = spec.handler.clone();
        let (session, label) = (spec.session.clone(), spec.label.clone());
        let client = Client::connect(options(spec), handler).await.map_err(|e| e.to_string())?;
        Ok(Session { client, session, label, queue: VecDeque::new(), turn: false, cut: false, quiet: 0 })
    }

    /// One message as the events the turn loop reads.
    fn read(&mut self, msg: Message) {
        if let Message::Result(r) = &msg {
            if self.quiet > 0 && local_result(r) {
                self.quiet -= 1;
                return;
            }
            let cut = std::mem::take(&mut self.cut) && r.aborted();
            self.turn = cut;
            if cut {
                self.queue.push_back(Ev::Usage(r.session_id.clone(), r.model_usage.clone()));
                return;
            }
        }
        let q = &mut self.queue;
        match msg {
            Message::StreamEvent(e) if e.parent_tool_use_id.is_none() => {
                let ev = &e.event;
                match ev["type"].as_str().unwrap_or("") {
                    "message_start" => {
                        self.turn = true;
                        q.push_back(Ev::Step);
                    }
                    "content_block_delta" if ev["delta"]["type"] == "text_delta" => {
                        q.push_back(Ev::Text(ev["delta"]["text"].as_str().unwrap_or("").to_string()))
                    }
                    "content_block_start" if ev["content_block"]["type"] == "thinking" => q.push_back(Ev::Thinking),
                    _ => {}
                }
            }
            Message::Assistant(a) => {
                let agent = a.parent_tool_use_id;
                if agent.is_none() && self.quiet > 0 {
                    let is_effort = a.message.model == "<synthetic>"
                        || a.message
                            .content
                            .iter()
                            .any(|b| matches!(b, ContentBlock::Text { text } if effort_set(text)));
                    if is_effort {
                        return;
                    }
                }
                if agent.is_none() {
                    self.turn = true;
                }
                for b in a.message.content {
                    match b {
                        ContentBlock::ToolUse { id, name, input } => {
                            q.push_back(Ev::Tool { id, name, input, display: None, agent: agent.clone() })
                        }
                        ContentBlock::Text { text } if agent.is_none() && !text.trim().is_empty() => {
                            q.push_back(Ev::Reply(text))
                        }
                        ContentBlock::Thinking { thinking, .. } if agent.is_none() && !thinking.trim().is_empty() => {
                            q.push_back(Ev::Update(thinking.trim().to_string()))
                        }
                        _ => {}
                    }
                }
            }
            Message::User(u) if u.parent_tool_use_id.is_none() => {
                let blocks = match u.message.content {
                    UserContent::Blocks(b) => b,
                    UserContent::Text(text) => vec![ContentBlock::Text { text }],
                };
                for b in blocks {
                    match b {
                        ContentBlock::Text { text } => q.extend(own_input(&text).map(Ev::Own)),
                        ContentBlock::ToolResult { tool_use_id, content, is_error } => q.push_back(Ev::Result {
                            id: tool_use_id,
                            text: result_text(&content),
                            error: is_error.unwrap_or(false),
                        }),
                        _ => {}
                    }
                }
            }
            Message::System(s) if s.subtype == "task_started" => {
                let kind = s.data["task_type"].as_str().unwrap_or("");
                let shell = kind.contains("bash") || kind.contains("shell");
                let description = s.data["description"].as_str().filter(|d| !d.is_empty()).unwrap_or("a subagent");
                q.push_back(Ev::TaskStarted {
                    id: as_text(&s.data["task_id"]),
                    shell,
                    description: description.into(),
                });
            }
            Message::System(s) if s.subtype == "task_notification" => {
                q.push_back(Ev::TaskEnded { id: as_text(&s.data["task_id"]) });
            }
            Message::System(s) if s.subtype == "compact_boundary" => q.push_back(Ev::Compacted),
            Message::Result(r) => {
                q.push_back(Ev::Usage(r.session_id.clone(), r.model_usage.clone()));
                let error = r.is_error.then(|| r.result.clone().filter(|t| !t.is_empty()).unwrap_or(r.subtype));
                q.push_back(Ev::End(TurnEnd {
                    error,
                    continuing: false,
                    dropped: 0,
                    result: Some(r.result.unwrap_or_default()),
                }));
            }
            Message::RateLimit(info) => q.push_back(Ev::RateLimit(info)),
            Message::Unreadable { error, .. } => eprintln!("seimei: {}: unreadable line: {error}", self.label),
            _ => {}
        }
    }
}

impl Harness for Session {
    fn pid(&self) -> Option<u32> {
        self.client.pid()
    }

    fn session_id(&self) -> String {
        self.session.clone()
    }

    fn resumes(&self) -> bool {
        true
    }

    fn send(&mut self, text: &str, images: &[(String, String)]) -> Result<(), String> {
        let imgs: Vec<&(String, String)> = images.iter().filter(|(k, _)| !k.starts_with("audio/")).collect();
        let content = if imgs.is_empty() {
            // Plain text, so a slash command such as /compact stays one.
            json!(text)
        } else {
            let mut blocks: Vec<Value> = imgs
                .iter()
                .map(|(kind, data)| json!({"type": "image", "source": {"type": "base64", "media_type": kind, "data": data}}))
                .collect();
            blocks.push(json!({"type": "text", "text": text}));
            Value::Array(blocks)
        };
        // A running turn takes the message at once, as the terminal's "send now", not at its next step.
        let now = self.turn;
        let sent = if now { self.client.steer(content) } else { self.client.query_content(content) };
        sent.map_err(|e| e.to_string())?;
        self.turn = true;
        self.cut |= now;
        Ok(())
    }

    fn recv(&mut self) -> Fut<'_, Option<Ev>> {
        Box::pin(async move {
            loop {
                if let Some(ev) = self.queue.pop_front() {
                    return Some(ev);
                }
                let msg = self.client.recv().await?;
                self.read(msg);
            }
        })
    }

    fn interrupt(&mut self) -> Fut<'_, Result<(), String>> {
        // Drop any pending mid-turn steer marker so the aborted result ends the turn instead of being swallowed.
        self.cut = false;
        Box::pin(async move { self.client.interrupt().await.map_err(|e| e.to_string()) })
    }

    fn compact(&mut self) -> Fut<'_, Result<(), String>> {
        Box::pin(async move { self.client.query("/compact").map_err(|e| e.to_string()) })
    }

    fn context_used(&mut self) -> Fut<'_, Result<i64, String>> {
        Box::pin(async move {
            let v = self.client.context_usage().await.map_err(|e| e.to_string())?;
            Ok(v["totalTokens"].as_i64().unwrap_or(0))
        })
    }

    fn set_model(&mut self, model: &str) -> Fut<'_, Result<(), String>> {
        let id = crate::plan::get().model_id(model);
        Box::pin(async move { self.client.set_model(Some(&id)).await.map_err(|e| e.to_string()) })
    }

    fn set_mode(&mut self, mode: &str) -> Fut<'_, Result<(), String>> {
        let mode = mode.to_string();
        Box::pin(async move { self.client.set_permission_mode(&mode).await.map_err(|e| e.to_string()) })
    }

    fn set_effort(&mut self, effort: &str) -> Result<(), String> {
        self.quiet += 1;
        if let Err(e) = self.client.query(&harness::effort_command(effort)) {
            self.quiet -= 1;
            return Err(e.to_string());
        }
        Ok(())
    }

    fn close(&mut self) -> Fut<'_, ()> {
        Box::pin(async move {
            self.client.close().await;
        })
    }
}

/// The CLI's options from a [`Spec`].
fn options(spec: Spec) -> Options {
    let mut env = spec.env;
    let cwd = spec.cwd.display().to_string();
    let (resume, session_id) = match &spec.role {
        // The dispatcher's transcript only exists after the first message: until then start fresh under its id.
        Role::Dispatcher { .. } if harness::transcript(&spec.session, &cwd).is_none() => (None, Some(spec.session)),
        Role::Dispatcher { .. } => (Some(spec.session), None),
        _ if spec.fresh => (None, Some(spec.session)),
        _ => (Some(spec.session), None),
    };
    let mut opts = Options {
        cwd: Some(spec.cwd),
        model: Some(spec.model),
        effort: spec.effort,
        setting_sources: Some(harness::SETTING_SOURCES.map(String::from).to_vec()),
        mcp_servers: spec.mcp_servers,
        mcp_config_file: spec.mcp_config_file,
        resume,
        session_id,
        ..Options::default()
    };
    match spec.role {
        Role::Dispatcher { name, checklist, compact_window } => {
            env.extend(harness::dispatcher_env(compact_window));
            opts.permission_mode = Some(spec.mode);
            opts.can_use_tool = true;
            opts.allowed_tools = [vec!["mcp__seimei".into()], spec.allowed_tools].concat();
            opts.include_partial_messages = true;
            opts.system_prompt = SystemPrompt::Preset { append: Some(spec.prompt) };
            opts.disallowed_tools =
                harness::OFF_TOOLS.iter().chain(&harness::DISPATCHER_OFF).map(|t| t.to_string()).collect();
            opts.skills = Some(vec![]);
            opts.sdk_mcp_servers = vec!["seimei".into()];
            opts.hooks = harness::hooks(&["style"]);
            opts.settings = Some(crate::recall::settings(&checklist, &spec.deny));
            opts.extra_args = vec![("name".into(), Some(name))];
        }
        Role::Worker => {
            opts.permission_mode = Some(spec.mode);
            opts.can_use_tool = true;
            opts.allowed_tools = [vec!["mcp__shikigami".into()], spec.allowed_tools].concat();
            opts.system_prompt = SystemPrompt::Preset { append: Some(spec.prompt) };
            opts.disallowed_tools =
                harness::OFF_TOOLS.iter().chain(&harness::WORKER_OFF).map(|t| t.to_string()).collect();
            opts.skills = Some(WORKER_SKILLS.map(String::from).to_vec());
            opts.sdk_mcp_servers = vec!["shikigami".into()];
            opts.hooks = harness::hooks(&["done", "nudge", "style"]);
            opts.settings = Some(harness::settings(&spec.deny, None));
            opts.extra_args = vec![("name".into(), Some(format!("shikigami {}", spec.label)))];
        }
        Role::Thread => {
            // Only the allowed look-up tools run; anything else is denied without a card.
            opts.permission_mode = Some("dontAsk".into());
            opts.allowed_tools = THREAD_TOOLS.map(String::from).to_vec();
            opts.system_prompt = SystemPrompt::Custom(spec.prompt);
            opts.skills = Some(vec![]);
            opts.hooks = harness::hooks(&["done", "style"]);
            opts.settings = Some(harness::settings(&spec.deny, None));
            opts.extra_args = vec![
                ("name".into(), Some(format!("side thread {}", spec.label))),
                ("tools".into(), Some(THREAD_TOOLS.join(","))),
                ("strict-mcp-config".into(), None),
            ];
        }
    }
    opts.env = env;
    opts
}

/// The CLI's answer to /effort: words that may change, and no model turn.
fn effort_set(text: &str) -> bool {
    harness::EFFORT_SET.iter().any(|e| text.starts_with(e))
}

/// The result of a local command, which ran no model turn.
fn local_result(r: &ResultMessage) -> bool {
    r.num_turns == 0 || r.result.as_deref().is_some_and(effort_set)
}

/// What the harness put in a turn by itself, named for the chat's mention of what started it.
fn own_input(text: &str) -> Option<String> {
    // The sender's name is in from-name; from is its socket address.
    static NAME: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r#"<cross-session-message [^>]*?from-name="([^"]*)""#).unwrap());
    static FROM: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#"<cross-session-message from="([^"]*)""#).unwrap());
    if text.contains("<task-notification>") {
        Some("a background task ended".into())
    } else if let Some(c) = NAME.captures(text).or_else(|| FROM.captures(text)) {
        Some(format!("a message from {}", &c[1]))
    } else if text.contains("Cross-session delivery notice") {
        Some("a delivery notice".into())
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_harness_inputs_are_named() {
        let bg = "<task-notification>\n<task-id>b1</task-id>\n<status>completed</status>";
        assert_eq!(own_input(bg).as_deref(), Some("a background task ended"));
        let peer = "<cross-session-message from=\"uds:/run/user/1000/cc-socks/1.sock\" from-name=\"cleanup\" \
                    from-mode=\"default\">hi</cross-session-message>";
        assert_eq!(own_input(peer).as_deref(), Some("a message from cleanup"));
        let unnamed = "<cross-session-message from=\"uds:/tmp/1.sock\">hi</cross-session-message>";
        assert_eq!(own_input(unnamed).as_deref(), Some("a message from uds:/tmp/1.sock"));
        assert_eq!(own_input("[Cross-session delivery notice] held").as_deref(), Some("a delivery notice"));
        assert_eq!(own_input("just text"), None);
    }

    #[test]
    fn an_effort_result_is_quiet_whatever_it_says() {
        let r = |turns: u64, text: &str| {
            let v = json!({"subtype": "success", "is_error": false, "num_turns": turns, "result": text});
            local_result(&serde_json::from_value(v).unwrap())
        };
        // As the CLI answers /effort high: no model turn.
        assert!(r(0, "Effort set to high"));
        assert!(r(1, "Set effort level to high"));
        assert!(!r(1, "Effort set to high"));
    }
}
