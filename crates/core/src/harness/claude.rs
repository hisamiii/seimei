//! Claude Code harness session adapter: options, stream-json client, and `Ev` translation.

use std::collections::VecDeque;
use std::sync::{Arc, LazyLock};

use regex::Regex;
use seimei_proto::{Client, ContentBlock, Handler, Message, Options, ResultMessage, SystemPrompt, UserContent};
use serde_json::{Value, json};

use super::{Ev, Fut, Harness, Role, Spec, TurnEnd};
use crate::dispatcher::result_text;
use crate::util::as_text;
use crate::workers::{THREAD_TOOLS, harness};

const WORKER_SKILLS: [&str; 2] = ["code-review", "simplify"];

/// Global skill folders read by this harness, relative to home.
pub fn skill_dirs() -> &'static [&'static str] {
    &[".claude/skills"]
}

pub struct Session {
    client: Client,
    session: String,
    label: String,
    queue: VecDeque<Ev>,
    turn: bool,
    cut: bool,
    quiet: u32,
}

impl Session {
    pub async fn connect(spec: Spec) -> Result<Self, String> {
        let (handler, session, label): (Arc<dyn Handler>, _, _) =
            (spec.handler.clone(), spec.session.clone(), spec.label.clone());
        let client = Client::connect(options(spec), handler).await.map_err(|e| e.to_string())?;
        Ok(Self { client, session, label, queue: VecDeque::new(), turn: false, cut: false, quiet: 0 })
    }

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
            Message::StreamEvent(e) if e.parent_tool_use_id.is_none() => match e.event["type"].as_str().unwrap_or("") {
                "message_start" => {
                    self.turn = true;
                    q.push_back(Ev::Step);
                }
                "content_block_delta" if e.event["delta"]["type"] == "text_delta" => {
                    q.push_back(Ev::Text(e.event["delta"]["text"].as_str().unwrap_or("").into()))
                }
                "content_block_start" if e.event["content_block"]["type"] == "thinking" => q.push_back(Ev::Thinking),
                _ => {}
            },
            Message::Assistant(a) => {
                let agent = a.parent_tool_use_id;
                if agent.is_none()
                    && self.quiet > 0
                    && (a.message.model == "<synthetic>"
                        || a.message
                            .content
                            .iter()
                            .any(|b| matches!(b, ContentBlock::Text { text } if effort_set(text))))
                {
                    return;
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
                        ContentBlock::Thinking { thinking } if agent.is_none() && !thinking.trim().is_empty() => {
                            q.push_back(Ev::Update(thinking.trim().into()))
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
            Message::System(s) => match s.subtype.as_str() {
                "task_started" => {
                    let kind = s.data["task_type"].as_str().unwrap_or("");
                    let desc = s.data["description"].as_str().filter(|d| !d.is_empty()).unwrap_or("a subagent");
                    q.push_back(Ev::TaskStarted {
                        id: as_text(&s.data["task_id"]),
                        shell: kind.contains("bash") || kind.contains("shell"),
                        description: desc.into(),
                    });
                }
                "task_notification" => q.push_back(Ev::TaskEnded { id: as_text(&s.data["task_id"]) }),
                "compact_boundary" => q.push_back(Ev::Compacted),
                _ => {}
            },
            Message::Result(r) => {
                q.push_back(Ev::Usage(r.session_id.clone(), r.model_usage.clone()));
                let error = r.is_error.then(|| r.result.clone().filter(|t| !t.is_empty()).unwrap_or(r.subtype));
                q.push_back(Ev::End(TurnEnd {
                    error,
                    result: Some(r.result.unwrap_or_default()),
                    ..Default::default()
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
        let imgs: Vec<_> = images.iter().filter(|(k, _)| !k.starts_with("audio/")).collect();
        let content = if imgs.is_empty() {
            json!(text)
        } else {
            let mut blocks: Vec<Value> = imgs
                .iter()
                .map(|(k, d)| json!({"type": "image", "source": {"type": "base64", "media_type": k, "data": d}}))
                .collect();
            blocks.push(json!({"type": "text", "text": text}));
            Value::Array(blocks)
        };
        let now = self.turn;
        (if now { self.client.steer(content) } else { self.client.query_content(content) })
            .map_err(|e| e.to_string())?;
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
        self.cut = false;
        Box::pin(async move { self.client.interrupt().await.map_err(|e| e.to_string()) })
    }
    fn compact(&mut self) -> Fut<'_, Result<(), String>> {
        Box::pin(async move { self.client.query("/compact").map_err(|e| e.to_string()) })
    }
    fn context_used(&mut self) -> Fut<'_, Result<i64, String>> {
        Box::pin(async move {
            Ok(self.client.context_usage().await.map_err(|e| e.to_string())?["totalTokens"].as_i64().unwrap_or(0))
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
        self.client.query(&harness::effort_command(effort)).map_err(|e| {
            self.quiet -= 1;
            e.to_string()
        })
    }
    fn close(&mut self) -> Fut<'_, ()> {
        Box::pin(async move {
            self.client.close().await;
        })
    }
}

fn options(spec: Spec) -> Options {
    let mut env = spec.env;
    let fresh = match &spec.role {
        Role::Dispatcher { .. } => harness::transcript(&spec.session, &spec.cwd.display().to_string()).is_none(),
        _ => spec.fresh,
    };
    let (resume, session_id) = if fresh { (None, Some(spec.session)) } else { (Some(spec.session), None) };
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
    let mut apply = |srv: &str, off: &[&str], skills: Vec<String>, hooks: &[&str], settings: String, name: String| {
        opts.permission_mode = Some(spec.mode.clone());
        opts.can_use_tool = true;
        opts.allowed_tools = [vec![format!("mcp__{srv}")], spec.allowed_tools.clone()].concat();
        opts.system_prompt = SystemPrompt::Preset { append: Some(spec.prompt.clone()) };
        opts.disallowed_tools = harness::OFF_TOOLS.iter().chain(off).map(|t| (*t).to_string()).collect();
        opts.skills = Some(skills);
        opts.sdk_mcp_servers = vec![srv.into()];
        opts.hooks = harness::hooks(hooks);
        opts.settings = Some(settings);
        opts.extra_args = vec![("name".into(), Some(name))];
    };
    match spec.role {
        Role::Dispatcher { name, checklist, compact_window } => {
            env.extend(harness::dispatcher_env(compact_window));
            opts.include_partial_messages = true;
            apply(
                "seimei",
                &harness::DISPATCHER_OFF,
                vec![],
                &["style"],
                crate::recall::settings(&checklist, &spec.deny),
                name,
            );
        }
        Role::Worker => apply(
            "shikigami",
            &harness::WORKER_OFF,
            WORKER_SKILLS.map(String::from).to_vec(),
            &["done", "nudge", "style"],
            harness::settings(&spec.deny, None),
            format!("shikigami {}", spec.label),
        ),
        Role::Thread => {
            opts.permission_mode = Some("dontAsk".into());
            opts.allowed_tools =
                THREAD_TOOLS.into_iter().map(String::from).chain(std::iter::once("mcp__shikigami".into())).collect();
            opts.sdk_mcp_servers = vec!["shikigami".into()];
            opts.system_prompt = SystemPrompt::Custom(spec.prompt);
            opts.skills = Some(vec![]);
            opts.hooks = harness::hooks(&["done", "style"]);
            opts.settings = Some(harness::settings(&spec.deny, None));
            opts.extra_args = vec![
                ("name".into(), Some(format!("workspace {}", spec.label))),
                ("tools".into(), Some(THREAD_TOOLS.join(","))),
                ("strict-mcp-config".into(), None),
            ];
        }
    }
    opts.env = env;
    opts
}

fn effort_set(text: &str) -> bool {
    harness::EFFORT_SET.iter().any(|e| text.starts_with(e))
}
fn local_result(r: &ResultMessage) -> bool {
    r.num_turns == 0 || r.result.as_deref().is_some_and(effort_set)
}

fn own_input(text: &str) -> Option<String> {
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
