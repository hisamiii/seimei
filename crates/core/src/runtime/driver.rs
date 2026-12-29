//! Unified runtime core shared by the dispatcher, shikigami workers, and side threads.

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use seimei_proto::{BoxFuture, Handler, Permission, PermissionRequest};
use serde_json::{Map, Value, json};

use crate::audit::{Audit, Call};
use crate::dispatcher::summarize;
use crate::harness::{Callbacks, Ev, Fut, Harness, Role, Spec, acp};
use crate::usage::Usage;
use crate::workers::Pool;

/// How long an interrupt waits for `Ev::End` before timing out a wedged turn.
pub const STOP_TIMEOUT: Duration = Duration::from_secs(10);

/// Shared context-cap compaction state and trough hysteresis for Antigravity sessions.
#[derive(Default)]
pub struct CompactGuard {
    pub compacting: bool,
    pub just_compacted: bool,
    pub last_ctx: Option<i64>,
}

impl CompactGuard {
    pub const GROWTH_MIN: i64 = 30_000;
    pub fn on_compacted(&mut self) {
        self.just_compacted = true;
    }
    pub fn reset(&mut self) {
        (self.compacting, self.just_compacted, self.last_ctx) = (false, false, None);
    }

    pub fn record_trough(&mut self, used: i64) {
        if let Some(prev) = self.last_ctx
            && used > 0
            && used < prev
        {
            self.last_ctx = Some(used);
        }
    }

    pub fn should_cap(&self, used: i64, cap: Option<i64>) -> bool {
        !self.just_compacted
            && cap.is_some_and(|c| c > 0 && used >= c)
            && self.last_ctx.is_none_or(|p| used >= p.saturating_add(Self::GROWTH_MIN))
    }

    /// Starts a compaction turn and rolls back flags if `h.compact()` fails.
    pub async fn start(&mut self, h: &mut dyn Harness, cap_used: Option<i64>) -> Result<(), String> {
        let (prev_just, prev_ctx) = (self.just_compacted, self.last_ctx);
        (self.just_compacted, self.compacting) = (true, true);
        if let Some(used) = cap_used {
            self.last_ctx = Some(used);
        }
        if let Err(e) = h.compact().await {
            (self.just_compacted, self.last_ctx, self.compacting) = (prev_just, prev_ctx, false);
            return Err(e);
        }
        Ok(())
    }

    /// Records post-compaction context size after a cap-compaction turn finishes.
    pub async fn finish_cap(&mut self, h: &mut dyn Harness) {
        if let Ok(used) = h.context_used().await
            && used > 0
        {
            self.last_ctx = Some(used);
        }
    }
}

pub trait RoleHooks: Send + Sync + 'static {
    fn worker_id(&self) -> Option<&str> {
        None
    }
    fn mcp_server(&self) -> &'static str;
    fn mode(&self) -> String;
    fn check_acp(&self, tool: &str, _input: &Value, own: &[String]) -> acp::Mode {
        acp::acp_mode(&self.mode(), tool, own)
    }
    fn denied_acp(&self, _tool: &str, _why: &str) {}
    fn decide(&self, req: PermissionRequest, mode: String) -> BoxFuture<Permission>;
    fn ask(&self, _input: Value) -> BoxFuture<Permission> {
        Box::pin(async { Permission::Deny { message: String::new(), interrupt: false } })
    }
    fn spawned(&self, _pid: u32) {}
    fn on_nudge(&self, _input: &Value) -> Value {
        json!({})
    }
    fn on_mcp(&self, message: Value) -> BoxFuture<Option<Value>>;
}

pub struct SessionCallbacks {
    pub audit: Arc<Audit>,
    pub state: PathBuf,
    pub calls: Arc<AtomicU64>,
    pub hooks: Arc<dyn RoleHooks>,
}

impl Callbacks for SessionCallbacks {
    fn mode(&self) -> String {
        self.hooks.mode()
    }
    fn check_acp(&self, tool: &str, input: &Value, own: &[String]) -> acp::Mode {
        self.hooks.check_acp(tool, input, own)
    }
    fn denied_acp(&self, tool: &str, why: &str) {
        self.hooks.denied_acp(tool, why)
    }
    fn acp_card(&self, req: PermissionRequest) -> Fut<'_, Permission> {
        self.hooks.decide(req, "default".into())
    }
    fn spawned(&self, pid: u32) {
        self.hooks.spawned(pid)
    }
    fn ask(&self, input: Value) -> Fut<'_, Permission> {
        self.hooks.ask(input)
    }
}

impl Handler for SessionCallbacks {
    fn can_use_tool(&self, req: PermissionRequest) -> BoxFuture<Permission> {
        self.hooks.decide(req, self.hooks.mode())
    }

    fn hook(&self, callback_id: String, input: Value, tool_use_id: Option<String>) -> BoxFuture<Value> {
        let (audit, state, calls, hooks) =
            (self.audit.clone(), self.state.clone(), self.calls.clone(), self.hooks.clone());
        Box::pin(async move {
            let wid = hooks.worker_id();
            match callback_id.as_str() {
                "failed" => audit.failed(wid, &input, tool_use_id.as_deref()),
                "done" => audit.done(wid, &input),
                "nudge" => hooks.on_nudge(&input),
                "style" if input.get("agent_id").is_none_or(|a| a.is_null()) => {
                    crate::style::reminder(calls.fetch_add(1, Ordering::Relaxed) + 1, &state)
                }
                _ => json!({}),
            }
        })
    }

    fn mcp(&self, server: String, message: Value) -> BoxFuture<Option<Value>> {
        let hooks = self.hooks.clone();
        Box::pin(async move {
            if server != hooks.mcp_server() {
                let id = message.get("id").cloned().unwrap_or(Value::Null);
                return Some(
                    json!({"jsonrpc": "2.0", "id": id, "error": {"code": -32601, "message": format!("Server '{server}' not found")}}),
                );
            }
            hooks.on_mcp(message).await
        })
    }
}

pub struct SpecInput {
    pub role: Role,
    pub label: String,
    pub cwd: PathBuf,
    pub harness: Option<String>,
    pub model: String,
    pub explicit_model: Option<String>,
    pub effort: Option<String>,
    pub mode: String,
    pub prompt: String,
    pub extra_env: Vec<(String, String)>,
    pub session: String,
    pub fresh: bool,
    pub account: Option<String>,
    pub plugin_who: String,
    pub worker_id: Option<String>,
    pub granted_tools: Option<Vec<String>>,
    pub handler: Arc<dyn Callbacks>,
}

pub fn build_spec(pool: &Pool, inp: SpecInput) -> Result<Spec, String> {
    let (is_thread, is_worker) = (matches!(inp.role, Role::Thread), matches!(inp.role, Role::Worker));
    let agent =
        match inp.harness.as_deref().map(crate::harness::canonical_id).filter(|h| !crate::harness::is_builtin(h)) {
            None => None,
            Some(name) => Some(pool.agent(name).ok_or_else(|| format!("no ACP agent {name} in config [agents]"))?),
        };
    let (plugins, wid) = (&pool.plugins, inp.worker_id.as_deref());
    let (mcp_servers, mcp_stdio_servers, mcp_config_file, own_server, own_stdio_server, allowed_tools) = if is_thread {
        (
            Map::new(),
            Map::new(),
            None,
            plugins.own_server(&inp.plugin_who, wid),
            plugins.own_stdio_server(&inp.plugin_who, wid),
            vec![],
        )
    } else {
        let g = inp.granted_tools.as_deref();
        (
            plugins.servers(&inp.plugin_who, wid, g),
            plugins.stdio_servers(&inp.plugin_who, wid, g),
            Some(plugins.config_file(wid.unwrap_or(inp.plugin_who.as_str()))),
            plugins.own_server(&inp.plugin_who, wid),
            plugins.own_stdio_server(&inp.plugin_who, wid),
            plugins.allowed(g),
        )
    };
    let mut env = match (&agent, is_thread) {
        (Some(a), _) if wid.is_some() => plugins.env(if a.protocol == "codex" { &inp.plugin_who } else { "seimei" }),
        (None, true) => vec![],
        _ => plugins.env(&inp.plugin_who),
    };
    env.extend(inp.extra_env);
    // Mark worker subprocesses (never dispatcher or side threads) so native agent hooks can scope to workers.
    if is_worker
        && agent
            .as_ref()
            .is_none_or(|a| a.protocol == "codex" || crate::agy::is_binary(std::path::Path::new(&a.command)))
    {
        env.push(("SEIMEI_WORKER".into(), "1".into()));
    }
    Ok(Spec {
        role: inp.role,
        label: inp.label,
        cwd: inp.cwd,
        model: inp.model,
        explicit_model: inp.explicit_model,
        effort: inp.effort,
        mode: inp.mode,
        prompt: inp.prompt,
        env,
        session: inp.session,
        fresh: inp.fresh,
        agent,
        account: inp.account,
        mcp_servers,
        mcp_stdio_servers,
        mcp_config_file,
        own_server,
        own_stdio_server,
        allowed_tools,
        deny: pool.denied(),
        handler: inp.handler,
    })
}

pub fn audit_and_format_tool(
    audit: &Audit,
    call: Call<'_>,
    display: Option<(String, String)>,
) -> Option<(Value, String, String)> {
    let (id, name, input, agent) = (call.id, call.tool, call.input, call.agent);
    audit.call(call);
    if agent.is_some() {
        return None;
    }
    let (shown_name, summary) = display.unwrap_or_else(|| (name.to_string(), summarize(input)));
    let mut ev = json!({"type": "tool", "tool_id": id, "name": shown_name, "summary": summary});
    if let Some(cmd) = crate::transcripts::full_command(input, &summary) {
        ev["command"] = json!(cmd);
    }
    Some((ev, shown_name, summary))
}

/// Records turn token usage and optional prompt-cache notices on a blocking thread.
pub async fn record_usage(
    usage: Arc<Usage>,
    label: String,
    key: String,
    session: String,
    data: Option<Value>,
    fresh: bool,
    check_cache: bool,
) -> Vec<String> {
    tokio::task::spawn_blocking(move || {
        usage.turn(&label, &key, &session, data.as_ref(), fresh);
        if check_cache { usage.check_prompt_cache(&key, &session) } else { vec![] }
    })
    .await
    .unwrap_or_default()
}

/// Checks prompt cache invalidation notices for a session on a blocking thread.
pub async fn check_prompt_cache(usage: Arc<Usage>, key: String, session: String) -> Vec<String> {
    tokio::task::spawn_blocking(move || usage.check_prompt_cache(&key, &session)).await.unwrap_or_default()
}

/// Notifies `Usage` that an existing session resumed.
pub async fn on_session_resume(usage: Arc<Usage>, key: String, sid: String) {
    let _ = tokio::task::spawn_blocking(move || usage.on_session_resume(&key, &sid)).await;
}

/// Formats a user-facing notice when queued mid-turn messages were dropped.
pub fn dropped_notice(n: usize) -> Option<String> {
    match n {
        0 => None,
        1 => Some("The message sent during the turn did not go.".into()),
        n => Some(format!("The {n} messages sent during the turn did not go.")),
    }
}

/// Resolves the agent binary name for `util::turn_error`.
pub fn agent_command(pool: &Pool, harness: Option<&str>) -> String {
    match harness.map(crate::harness::canonical_id).filter(|h| !crate::harness::is_builtin(h)) {
        Some(id) => pool.agent(id).map(|a| a.command).unwrap_or_else(|| id.to_string()),
        None => crate::workers::harness::KIND.into(),
    }
}

/// Applies live model/effort/mode changes to a connected harness.
pub async fn apply_live_tune(
    h: &mut dyn Harness,
    model: Option<&str>,
    effort: Option<&str>,
    mode: Option<&str>,
) -> Result<(), String> {
    if let Some(m) = model {
        h.set_model(m).await?;
    }
    if let Some(e) = effort {
        h.set_effort(e)?;
    }
    if let Some(md) = mode {
        h.set_mode(md).await?;
    }
    Ok(())
}

/// Awaits the next event from an optional connected harness, or pends forever when disconnected.
pub async fn next_ev(h: Option<&mut Box<dyn Harness>>) -> Option<Ev> {
    match h {
        Some(h) => h.recv().await,
        None => std::future::pending().await,
    }
}
