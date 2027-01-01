//! An agent session on any harness: what the turn loop reads ([`Ev`]) and asks of it ([`Harness`]).

pub mod acp;
pub mod claude; // lint: allow scoped-name
pub mod registry;

pub use registry::{Capabilities, HarnessEntry, HarnessRegistry, Protocol, canonical_id, is_builtin, label_for};

/// Global skill folders for built-in harnesses, relative to home.
pub fn skill_dirs() -> Vec<&'static str> {
    let mut dirs = claude::skill_dirs().to_vec(); // lint: allow scoped-name
    dirs.extend(crate::agy::skill_dirs());
    dirs
}

use std::future::Future;
use std::path::PathBuf;
use std::pin::Pin;
use std::sync::Arc;

use seimei_proto::{Permission, PermissionRequest};
use serde_json::{Map, Value};

use crate::workers::Agent;

pub type Fut<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// Session kind: decides prompt delivery, tool scope, hooks, and resume fallback.
pub enum Role {
    Dispatcher { name: String, checklist: PathBuf, compact_window: i64 },
    Worker,
    Thread,
}

/// How a turn ended.
#[derive(Debug, Default)]
pub struct TurnEnd {
    pub error: Option<String>,
    /// Another queued mid-turn message starts right away on a non-steerable agent.
    pub continuing: bool,
    pub dropped: usize,
    pub result: Option<String>,
}

/// Harness-agnostic events read by the turn loop.
pub enum Ev {
    Step,
    Text(String),
    Reply(String),
    Thinking,
    Update(String),
    Tool { id: String, name: String, input: Value, display: Option<(String, String)>, agent: Option<String> },
    Result { id: String, text: String, error: bool },
    Plan(Vec<seimei_proto::acp::PlanEntry>),
    TaskStarted { id: String, shell: bool, description: String },
    TaskEnded { id: String },
    Own(String),
    Compacted,
    Usage(String, Option<Value>),
    RateLimit(Value),
    End(TurnEnd),
}

/// What a harness session asks of seimei: permissions, hooks, in-process MCP, questions, and process registration.
pub trait Callbacks: seimei_proto::Handler {
    fn mode(&self) -> String;
    fn check_acp(&self, tool: &str, _input: &Value, own: &[String]) -> acp::Mode {
        acp::acp_mode(&self.mode(), tool, own)
    }
    fn denied_acp(&self, _tool: &str, _why: &str) {}
    fn acp_card(&self, req: PermissionRequest) -> Fut<'_, Permission>;
    fn spawned(&self, _pid: u32) {}
    fn ask(&self, _input: Value) -> Fut<'_, Permission> {
        Box::pin(async { Permission::Deny { message: String::new(), interrupt: false } })
    }
}

/// Parameters for starting or resuming any session (dispatcher, shikigami, or side thread).
pub struct Spec {
    pub role: Role,
    pub label: String,
    pub cwd: PathBuf,
    pub model: String,
    pub explicit_model: Option<String>,
    pub effort: Option<String>,
    pub mode: String,
    pub prompt: String,
    pub env: Vec<(String, String)>,
    pub session: String,
    pub fresh: bool,
    pub agent: Option<Agent>,
    pub account: Option<String>,
    pub mcp_servers: Map<String, Value>,
    pub mcp_stdio_servers: Map<String, Value>,
    pub mcp_config_file: Option<PathBuf>,
    pub own_server: Map<String, Value>,
    pub own_stdio_server: Map<String, Value>,
    pub allowed_tools: Vec<String>,
    pub deny: Vec<String>,
    pub handler: Arc<dyn Callbacks>,
}

/// A connected agent session.
pub trait Harness: Send {
    fn pid(&self) -> Option<u32>;
    fn session_id(&self) -> String;
    fn account(&self) -> Option<String> {
        None
    }
    fn resumes(&self) -> bool;
    fn takes_audio(&self) -> bool {
        false
    }
    fn can_steer(&self) -> bool {
        true
    }
    fn send(&mut self, text: &str, images: &[(String, String)]) -> Result<(), String>;
    fn recv(&mut self) -> Fut<'_, Option<Ev>>;
    fn interrupt(&mut self) -> Fut<'_, Result<(), String>>;
    fn compact(&mut self) -> Fut<'_, Result<(), String>>;
    fn context_used(&mut self) -> Fut<'_, Result<i64, String>>;
    fn close(&mut self) -> Fut<'_, ()>;
    fn active_model(&self) -> Option<String> {
        None
    }
    fn available_models(&self) -> Vec<String> {
        vec![]
    }
    fn set_model(&mut self, _model: &str) -> Fut<'_, Result<(), String>> {
        Box::pin(async { Ok(()) })
    }
    fn set_mode(&mut self, _mode: &str) -> Fut<'_, Result<(), String>> {
        Box::pin(async { Ok(()) })
    }
    fn set_effort(&mut self, _effort: &str) -> Result<(), String> {
        Ok(())
    }
    fn uses_http_mcp(&self) -> bool {
        false
    }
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
