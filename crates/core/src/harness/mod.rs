//! An agent session on any harness: what the turn loop reads from it ([`Ev`]) and what it asks of it ([`Harness`]).
//! The default harness has one implementation, and ACP agents (Codex among them) the other.

pub mod acp;
pub mod claude; // lint: allow scoped-name
pub mod registry;

pub use registry::{Capabilities, HarnessEntry, HarnessRegistry, Protocol, canonical_id, is_builtin, label_for};

use std::future::Future;
use std::path::PathBuf;
use std::pin::Pin;
use std::sync::Arc;

use seimei_proto::{Permission, PermissionRequest};
use serde_json::{Map, Value};

use crate::workers::Agent;

pub type Fut<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// Which kind of session starts: decides prompt delivery, tool scope, hooks, and resume fallback.
pub enum Role {
    Dispatcher { name: String, checklist: PathBuf, compact_window: i64 },
    Worker,
    Thread,
}

/// How a turn ended.
#[derive(Debug, Default)]
pub struct TurnEnd {
    /// Some(why) when the turn failed or was cancelled.
    pub error: Option<String>,
    /// Another queued mid-turn message starts right away on a non-steerable agent.
    pub continuing: bool,
    /// Queued mid-turn messages dropped because the turn failed or was cancelled.
    pub dropped: usize,
    /// Final result text carried by the harness's turn-end message, if any.
    pub result: Option<String>,
}

/// What the turn loop reads, the same from every harness.
pub enum Ev {
    /// A model request starts: the turn's lane is decided here.
    Step,
    /// A piece of the reply being written.
    Text(String),
    /// A whole reply, for its markers.
    Reply(String),
    Thinking,
    /// The short update the agent shows between tool calls, from its thinking.
    Update(String),
    /// A tool call. agent: the subagent that made it, whose calls are audited but not shown.
    Tool {
        id: String,
        name: String,
        input: Value,
        /// Display `(name, summary)` when the harness formats the tool line apart from `(name, summarize(&input))`.
        display: Option<(String, String)>,
        agent: Option<String>,
    },
    Result {
        id: String,
        text: String,
        error: bool,
    },
    /// An ACP agent's full plan step list, mirrored onto a shikigami's board task.
    Plan(Vec<seimei_proto::acp::PlanEntry>),
    /// A background subagent or shell started inside the harness.
    TaskStarted {
        id: String,
        shell: bool,
        description: String,
    },
    /// A background subagent or shell ended inside the harness.
    TaskEnded {
        id: String,
    },
    /// The harness's own input, named for the chat: a background task ending, a peer's message.
    Own(String),
    /// The agent compacted: the After compaction block goes with the next message.
    Compacted,
    /// A turn's token use: the session and its usage per model.
    Usage(String, Option<Value>),
    RateLimit(Value),
    /// The turn ended.
    End(TurnEnd),
}

/// What a harness session asks of seimei: permissions, hooks, in-process MCP, questions, and process registration.
pub trait Callbacks: seimei_proto::Handler {
    /// Current permission mode for ACP requests.
    fn mode(&self) -> String;
    /// Decide an ACP tool call before raising a card.
    fn check_acp(&self, tool: &str, _input: &Value, own: &[String]) -> acp::Mode {
        acp::acp_mode(&self.mode(), tool, own)
    }
    /// Called when an ACP call is refused without a card.
    fn denied_acp(&self, _tool: &str, _why: &str) {}
    /// Raise a permission card for an ACP call that passed mode checks.
    fn acp_card(&self, req: PermissionRequest) -> Fut<'_, Permission>;
    /// Called as soon as the agent subprocess spawns, before session initialization finishes.
    fn spawned(&self, _pid: u32) {}
    /// Raise question cards (e.g. Codex requestUserInput); default declines.
    fn ask(&self, _input: Value) -> Fut<'_, Permission> {
        Box::pin(async { Permission::Deny { message: String::new(), interrupt: false } })
    }
}

/// What a session starts from (dispatcher, shikigami, or side thread).
pub struct Spec {
    pub role: Role,
    /// Display/log label for stderr warnings (e.g. "dispatcher" or worker name).
    pub label: String,
    pub cwd: PathBuf,
    pub model: String,
    /// Explicit model id for ACP/Codex agents; overrides the agent's default when allowed.
    pub explicit_model: Option<String>,
    /// None leaves it to the harness's own settings.
    pub effort: Option<String>,
    pub mode: String,
    /// seimei's system prompt.
    pub prompt: String,
    pub env: Vec<(String, String)>,
    /// The session to resume, or the id a new one takes.
    pub session: String,
    /// True when no session exists to resume yet.
    pub fresh: bool,
    /// The ACP agent to run on; None for the default harness.
    pub agent: Option<Agent>,
    /// The login account pick for an agent with account_command: "auto" or a name; None leaves it to the helper.
    pub account: Option<String>,
    /// Shared ACP process pool, shared across the dispatcher, shikigami and side threads.
    pub acp: Arc<seimei_proto::acp::Pool>,
    /// The plugins' MCP servers (Streamable HTTP or stdio).
    pub mcp_servers: Map<String, Value>,
    /// The plugins' stdio MCP servers (fallback for ACP agents without HTTP MCP).
    pub mcp_stdio_servers: Map<String, Value>,
    pub mcp_config_file: Option<PathBuf>,
    /// seimei's own tools as an HTTP MCP server, for a harness that cannot serve them in-process.
    pub own_server: Map<String, Value>,
    /// seimei's own tools as a stdio MCP server (fallback for ACP agents without HTTP MCP).
    pub own_stdio_server: Map<String, Value>,
    /// Plugin tool prefixes allowed without a card (excluding the built-in server prefix, added by role).
    pub allowed_tools: Vec<String>,
    /// Paths no agent may read or edit.
    pub deny: Vec<String>,
    /// seimei's side: permission cards, hooks and its own tools.
    pub handler: Arc<dyn Callbacks>,
}

/// A connected agent session.
pub trait Harness: Send {
    /// The agent's process, whose descendants may use the plugins' session token.
    fn pid(&self) -> Option<u32>;
    /// The session's id, which a restart resumes.
    fn session_id(&self) -> String;
    /// The login account a pool helper picked for this session, when the agent has account_command.
    fn account(&self) -> Option<String> {
        None
    }
    /// A restart can open this session again; when not, a planned one asks for a handoff first.
    fn resumes(&self) -> bool;
    /// Whether this harness accepts inline `audio/*` prompt blocks directly.
    fn takes_audio(&self) -> bool {
        false
    }
    /// Whether `send()` mid-turn steers the active turn rather than queuing a follow-up turn.
    fn can_steer(&self) -> bool {
        true
    }
    /// A message; one sent mid-turn joins the running turn. media: (media type, base64 data) for images or audio.
    fn send(&mut self, text: &str, images: &[(String, String)]) -> Result<(), String>;
    /// The next event; None when the agent is gone.
    fn recv(&mut self) -> Fut<'_, Option<Ev>>;
    /// Stop the running turn, which then ends as stopped.
    fn interrupt(&mut self) -> Fut<'_, Result<(), String>>;
    /// Compact now, while idle.
    fn compact(&mut self) -> Fut<'_, Result<(), String>>;
    /// The tokens of context in use.
    fn context_used(&mut self) -> Fut<'_, Result<i64, String>>;
    fn close(&mut self) -> Fut<'_, ()>;
    /// The model currently active on this live session, when the harness reports one.
    fn active_model(&self) -> Option<String> {
        None
    }
    /// Model ids advertised by this live session (from ACP `models` or `configOptions`).
    fn available_models(&self) -> Vec<String> {
        vec![]
    }
    /// Switch the model on a live session.
    fn set_model(&mut self, _model: &str) -> Fut<'_, Result<(), String>> {
        Box::pin(async { Ok(()) })
    }
    /// Switch the permission mode on a live session.
    fn set_mode(&mut self, _mode: &str) -> Fut<'_, Result<(), String>> {
        Box::pin(async { Ok(()) })
    }
    /// Apply an effort change while idle (default harness only).
    fn set_effort(&mut self, _effort: &str) -> Result<(), String> {
        Ok(())
    }
    /// Whether this session configured HTTP MCP servers on an HTTP-capable agent.
    fn uses_http_mcp(&self) -> bool {
        false
    }
    /// Evict any pooled agent daemon behind this session so the next connect spawns a fresh process.
    fn recycle_daemon(&mut self) -> Fut<'_, ()> {
        Box::pin(async {})
    }
    /// Drop any messages queued behind a running turn and return how many were dropped.
    fn clear_queued(&mut self) -> usize {
        0
    }
}

/// Start a session on the configured harness.
pub async fn connect(spec: Spec) -> Result<Box<dyn Harness>, String> {
    match spec.agent {
        Some(_) => Ok(Box::new(acp::Session::connect(spec).await?)),
        None => Ok(Box::new(claude::Session::connect(spec).await?)), // lint: allow scoped-name
    }
}
