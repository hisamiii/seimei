//! A shikigami on an ACP agent: its session, its events and turns, and the cards and modes for its calls.

use super::*;

impl Session {
    /// Start its ACP agent: a new session (its id goes on the record), or the one it had, loaded.
    /// The agent gets the granted plugins as stdio MCP servers and seimei's env for the shikigami, and runs its own login.
    pub(super) async fn connect_acp(&mut self, agent: &str) -> Result<(), String> {
        if self.acp.is_some() {
            return Ok(());
        }
        let a = (self.pool.agents.get().and_then(|m| m.get(agent)).cloned())
            .ok_or(format!("no ACP agent {agent} in config [agents]"))?;
        let r = self.w.rec();
        let (name, started) = (r.name.clone(), r.started);
        let thread = self.w.is_thread();
        let (mcp, mcp_http) = if thread {
            (vec![], vec![])
        } else {
            let groups = self.w.granted();
            let plugins = &self.pool.plugins;
            let mut http = Map::from_iter([("shikigami".into(), json!({}))]);
            http.extend(plugins.servers(&name, Some(&self.w.id), Some(&groups)));
            http.insert("shikigami".into(), Value::Object(plugins.own_server(&name, Some(&self.w.id))));
            let mut stdio = Map::from_iter([("shikigami".into(), json!({}))]);
            stdio.extend(plugins.stdio_servers(&name, Some(&self.w.id), Some(&groups)));
            stdio.insert("shikigami".into(), Value::Object(plugins.own_stdio_server(&name, Some(&self.w.id))));
            (acp_servers(stdio), acp_servers(http))
        };
        // ACP sessions share one process per agent config, so their process env stays session-neutral.
        let mut env = self.pool.plugins.env(if a.protocol == "codex" { &name } else { "seimei" });
        env.extend(a.env);
        let is_agy = crate::agy::is_binary(Path::new(&a.command));
        let model = Some(r.model.clone()).filter(|m| !m.is_empty() && !m.starts_with("acp:")).or(a.model);
        let opts = acp::Options {
            program: a.command.into(),
            args: a.args,
            cwd: PathBuf::from(&r.cwd),
            env,
            env_remove: vec![],
            mcp_servers: mcp,
            mcp_http_servers: mcp_http,
            load: started.then(|| r.session_id.clone()),
            model,
            instructions: None,
        };
        let handler: Arc<dyn acp::Handler> = Arc::new(AcpSide { w: self.w.clone() });
        let c = match a.protocol.as_str() {
            "codex" => codex::connect(opts, handler).await,
            _ => self.pool.acp.connect(opts, handler).await,
        };
        let mut c = c.map_err(|e| format!("{agent}: {e}"))?;
        // Its log has the history a loaded session replays.
        c.drain();
        if !thread {
            self.pool.plugins.root(&name, Some(&self.w.id), c.pid());
        }
        if !started {
            let sid = c.session_id.clone();
            self.w.edit(|r| {
                r.session_id = sid;
                r.started = true;
            });
            self.pool.changed();
            self.fresh = true;
        }
        if is_agy && started {
            self.pool.usage.seed_agy_cache(None, &c.session_id);
        }
        self.acp_agy = is_agy;
        self.acp = Some(c);
        Ok(())
    }

    /// Whether a message sent mid-turn can steer the running ACP turn directly.
    fn can_steer_acp(&self) -> bool {
        self.acp_agy || self.acp.as_ref().is_some_and(acp::Client::supports_steer)
    }

    /// A message for the agent: a new turn, a mid-turn steer when supported, or queued for the next turn.
    pub(super) fn prompt_acp(&mut self, text: String) -> Result<(), String> {
        let steer = self.turn && self.can_steer_acp();
        if self.turn && !steer {
            self.queued.push(text);
            return Ok(());
        }
        if steer {
            self.said();
            self.flush_thought();
        } else {
            self.thought.clear();
        }
        self.stopping = false;
        self.stop_due = None;
        self.last_text.clear();
        self.message.clear();
        let prompt = if self.fresh { format!("{}\n{text}", self.w.prompt()) } else { text };
        self.acp.as_ref().expect("a session").prompt_text(&prompt).map_err(|e| e.to_string())?;
        self.fresh = false;
        self.w.set("running", |r| r.question = None);
        self.turn = true;
        Ok(())
    }

    /// Its text so far, as one assistant event.
    pub(super) fn said(&mut self) {
        self.chunk_until = None;
        let text = std::mem::take(&mut self.chunk);
        if text.trim().is_empty() {
            return;
        }
        if self.aside.is_some() {
            self.message.push_str(&text);
            self.last_text = self.message.clone();
            return;
        }
        let text = self.w.titled(&text);
        if text.trim().is_empty() {
            return;
        }
        self.w.add(json!({"type": "assistant", "text": text}));
        self.w.doing(json!({"text": first_line(&text, 160)}));
        self.message.push_str(&text);
        self.last_text = self.message.clone();
    }

    /// Its thought so far, as one update event.
    pub(super) fn flush_thought(&mut self) {
        let text = std::mem::take(&mut self.thought);
        if self.aside.is_some() {
            return;
        }
        let text = text.trim();
        if text.is_empty() {
            return;
        }
        self.w.add(json!({"type": "update", "text": text}));
    }

    pub(super) fn acp_event(&mut self, ev: acp::Event) {
        use acp::{Event, Update};
        match ev {
            Event::Update(Update::Text(t)) => {
                self.flush_thought();
                self.chunk.push_str(&t);
                self.chunk_until = Some(Instant::now() + CHUNK_PAUSE);
            }
            Event::Update(Update::Thought(t)) => {
                if !t.trim().is_empty() && !self.chunk.is_empty() {
                    self.said();
                    self.message.clear();
                }
                self.thought.push_str(&t);
            }
            // Codex's own bookkeeping: no break in what it says.
            Event::Update(Update::Usage(u)) => self.acp_usage = Some(u),
            Event::Update(Update::RateLimits(_) | Update::Compacted) => {}
            Event::Update(u) => {
                self.said();
                self.flush_thought();
                self.message.clear();
                match u {
                    Update::ToolCall(t) => {
                        let (tool, input) = shaped(&t);
                        let r = self.w.rec();
                        let (who, worker, session) = (&r.name, Some(self.w.id.as_str()), &r.session_id);
                        let call = Call { who, worker, session, agent: None, id: &t.id, tool: &tool, input: &input };
                        self.pool.audit.call(call);
                        if self.aside.is_none() {
                            let (name, summary) = tool_line(&t);
                            let mut ev = json!({"type": "tool", "tool_id": t.id, "name": name, "summary": summary});
                            if let Some(cmd) = crate::transcripts::full_command(&input, &summary) {
                                ev["command"] = json!(cmd);
                            }
                            self.w.add(ev);
                            self.w.doing(json!({"name": name, "summary": summary}));
                        }
                    }
                    Update::ToolCallUpdate(t) if matches!(t.status.as_str(), "completed" | "failed") => {
                        if self.aside.is_none() {
                            let text = t.content.join("\n");
                            self.w.add(json!({"type": "tool_result", "tool_id": t.id, "error": t.status == "failed",
                                "text": text}));
                        }
                    }
                    Update::Plan(entries) if !self.w.is_thread() && self.aside.is_none() => self.plan_steps(&entries),
                    _ => {}
                }
            }
            Event::TurnEnd(end) => {
                self.said();
                self.flush_thought();
                self.turn = false;
                self.turn_ended(end);
            }
            Event::Unreadable(line) => eprintln!("seimei: {} wrote: {}", self.w.name(), chars(&line, 200)),
        }
    }

    /// The agent's plan is its task's steps: p1..pN, the whole list each time.
    pub(super) fn plan_steps(&mut self, entries: &[acp::PlanEntry]) {
        let mut board = self.pool.board.lock().unwrap();
        for (i, e) in entries.iter().enumerate() {
            board.step(&self.w.id, &format!("p{}", i + 1), Some(&e.content), Some(&e.status));
        }
        // Steps of a longer plan before (this session's or an earlier one's) go.
        let stale: Vec<String> = (board.current(&self.w.id).into_iter().flat_map(|t| &t.steps))
            .filter(|st| {
                st.id.strip_prefix('p').and_then(|n| n.parse::<usize>().ok()).is_some_and(|n| n > entries.len())
            })
            .map(|st| st.id.clone())
            .collect();
        for id in stale {
            board.step(&self.w.id, &id, None, Some("deleted"));
        }
    }

    /// Drops queued ACP messages and records a system note so nothing disappears silently.
    pub(super) fn drop_queued(&mut self) -> String {
        let n = self.queued.len();
        self.queued.clear();
        let unsent = match n {
            0 => return String::new(),
            1 => " The message sent during the turn did not go.".to_string(),
            n => format!(" The {n} messages sent during the turn did not go."),
        };
        self.w.add(json!({"type": "system", "text": unsent.trim()}));
        unsent
    }

    /// A turn ended with its stop reason (or the agent failed): the next queued message goes on, else it reports.
    pub(super) fn turn_ended(&mut self, end: Result<String, String>) {
        self.stop_due = None;
        let fresh = self.w.edit(|r| {
            r.turns += 1;
            r.turns == 1
        });
        let r = self.w.rec();
        let label = format!("{} {}", if self.w.is_thread() { "side thread" } else { "shikigami" }, r.name);
        let usage = if self.acp_agy {
            self.acp_usage = None;
            crate::agy::session_usage(None, &r.session_id)
        } else if let Some(u) = self.acp_usage.take() {
            let t = if u["total"].is_object() { &u["total"] } else { &u };
            let n = |k: &str| t[k].as_i64().unwrap_or(0);
            let cached = t["cachedInputTokens"].as_i64().or_else(|| t["cachedReadTokens"].as_i64()).unwrap_or(0);
            let write = t["cacheWriteInputTokens"].as_i64().or_else(|| t["cachedWriteTokens"].as_i64()).unwrap_or(0);
            let model = if r.model.is_empty() { "acp" } else { r.model.as_str() };
            Some(json!({model: {
                "inputTokens": (n("inputTokens") - cached).max(0),
                "outputTokens": n("outputTokens"),
                "cacheReadInputTokens": cached,
                "cacheCreationInputTokens": write,
            }}))
        } else {
            None
        };
        if usage.is_some() {
            let key = self.pool.harness_key(r.harness.as_deref());
            self.pool.usage.turn(&label, &key, &r.session_id, usage.as_ref(), fresh);
        }
        if let Some(done) = self.aside.take() {
            let said = split_title(&self.last_text).1.trim().to_string();
            let res = match end {
                Ok(r) if r == "end_turn" => Ok(said),
                Ok(r) | Err(r) => Err(crate::util::turn_error(if said.is_empty() { &r } else { &said })),
            };
            let _ = done.send(res);
            self.go_idle();
            return;
        }
        if self.acp_agy {
            for text in self.pool.usage.check_agy_cache(None, &r.session_id) {
                self.w.add(json!({"type": "system", "level": "warn", "text": text}));
            }
            self.pool.usage.nudge();
        }
        let stopped = std::mem::take(&mut self.stopping) || end.as_deref() == Ok("cancelled");
        if !stopped && end.is_ok() && !self.queued.is_empty() {
            let queued = std::mem::take(&mut self.queued);
            if self.prompt_acp(queued.join("\n\n")).is_ok() {
                return;
            }
            self.queued = queued;
        }
        let unsent = self.drop_queued();
        if self.w.is_thread() {
            let text = split_title(&self.last_text).1.trim().to_string();
            let error = match &end {
                Ok(reason) if reason == "end_turn" => None,
                Ok(reason) | Err(reason) => Some(match reason.as_str() {
                    "max_tokens" => "Ran out of tokens".to_string(),
                    "max_turn_requests" => "Hit its limit of model requests for a turn".to_string(),
                    "refusal" => "Refused".to_string(),
                    r => crate::util::turn_error(if text.is_empty() { r } else { &text }),
                }),
            };
            self.thread_finish(text, error, stopped);
            return;
        }
        let text = self.last_text.trim().to_string();
        let state = self.w.state();
        if state == "asking" && !stopped {
        } else if stopped {
            self.stopped();
        } else {
            match end {
                Ok(reason) if reason == "end_turn" => {
                    self.done(&text);
                }
                Ok(reason) | Err(reason) => {
                    let why = match reason.as_str() {
                        "max_tokens" => "Ran out of tokens".to_string(),
                        "max_turn_requests" => "Hit its limit of model requests for a turn".to_string(),
                        "refusal" => "Refused".to_string(),
                        r => format!("Failed: {r}"),
                    };
                    self.w.set("failed", |r| r.summary = why.clone());
                    let said = if text.is_empty() { why } else { format!("{why} It said: {text}") } + &unsent;
                    self.pool.report(&self.w, "failed", &said);
                }
            }
        }
        self.go_idle();
    }
}

/// The granted plugins as an ACP agent takes them: stdio or Streamable HTTP servers.
pub(crate) fn acp_servers(servers: Map<String, Value>) -> Vec<acp::McpServer> {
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
/// An agent that calls everything kind other (dsh) is read by its tool's name.
/// What has no such shape keeps its name and its raw input, which a card shows.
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

/// A tool call as its event shows it: its kind and title, or for an agent that names its tools in the title (dsh), the common tool it amounts to and what it works on.
fn tool_line(t: &acp::ToolCall) -> (String, String) {
    if !matches!(t.kind.as_str(), "other" | "") {
        return (t.kind.clone(), t.title.clone());
    }
    let (name, input) = shaped(t);
    let on = ["command", "file_path", "url", "pattern", "query"].iter().find_map(|k| input[k].as_str());
    let name = if name.is_empty() { "tool".into() } else { name };
    (name, on.map_or_else(|| t.title.clone(), |v| first_line(v, 160)))
}

/// What a shikigami's ACP agent asks of seimei: permission, through its mode and then a card.
/// Only the once options are ever picked: an agent's always rules would be rules seimei cannot see.
struct AcpSide {
    w: Arc<Worker>,
}

impl acp::Handler for AcpSide {
    /// Registers the subprocess PID immediately so stdio MCP calls during initialization pass process verification.
    fn spawned(&self, pid: u32) {
        if !self.w.is_thread() {
            self.w.pool().plugins.root(&self.w.name(), Some(&self.w.id), Some(pid));
        }
    }

    fn permission(&self, req: acp::PermissionRequest) -> BoxFuture<acp::Outcome> {
        let w = self.w.clone();
        let seq = w.asked.fetch_add(1, Ordering::SeqCst) + 1;
        Box::pin(async move {
            let pool = w.pool();
            let pick = |kind: &str| req.options.iter().find(|o| o.kind == kind).map(|o| o.id.clone());
            let reject = pick("reject_once").map_or(acp::Outcome::Cancelled, acp::Outcome::Selected);
            let Some(allow) = pick("allow_once") else { return reject };
            let (tool, input) = shaped(&req.tool);
            let r = w.rec();
            if w.is_thread() {
                return match acp_thread_mode(&tool, &input, Path::new(&r.cwd), &pool.denied()) {
                    Mode::Allow => acp::Outcome::Selected(allow),
                    Mode::Deny(why) => {
                        w.add(json!({"type": "system", "text": format!("Refused {tool} without a card: {why}.")}));
                        reject
                    }
                    Mode::Card => reject,
                };
            }
            let mode = w.mode();
            let own = [vec!["mcp__shikigami".into()], pool.plugins.allowed(Some(&w.granted()))].concat();
            match acp_mode(&mode, &tool, &own) {
                Mode::Allow => return acp::Outcome::Selected(allow),
                Mode::Deny(why) => {
                    w.add(json!({"type": "system", "text": format!("Refused {tool} without a card: {why}.")}));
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
            let waiting = |t: Option<String>| w.waiting_card(seq, t);
            // acp_mode already applied the session's mode; what is left is a card ("default").
            let d = crate::permissions::can_use(
                &pool.approvals,
                &r.name,
                Some(&w.id),
                &ask,
                &pool.mode,
                "default",
                Some(&waiting),
            )
            .await;
            // A card's "from now on" option (allow edits, bypass) is the session's mode for the next requests.
            if let Some(m) = d.mode {
                w.mode_chosen(&m);
            }
            match d.permission {
                Permission::Allow { .. } => acp::Outcome::Selected(allow),
                Permission::Deny { .. } => reject,
            }
        })
    }
}

/// What a shikigami's mode makes of an ACP request.
#[derive(Debug, PartialEq)]
pub enum Mode {
    Allow,
    Deny(String),
    Card,
}

/// An ACP agent's request under a shikigami's mode, as the default harness would treat the call: its own tools and reads go on, bypass allows the rest, acceptEdits file edits, and what is left is a card (dontAsk and plan refuse it instead).
/// A command or file call that came without its command or path is a card even in bypass: nothing says what it runs or touches. own: tool name prefixes that never ask (mcp__shikigami, granted plugins).
pub fn acp_mode(mode: &str, tool: &str, own: &[String]) -> Mode {
    if own.iter().any(|p| tool == p || tool.starts_with(&format!("{p}__"))) {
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
        "dontAsk" => Mode::Deny("the mode is dontAsk, so only allowed tools run".into()),
        "plan" => Mode::Deny("the mode is plan: only reads until the plan is approved".into()),
        _ => Mode::Card,
    }
}

/// Normalizes `.` and `..` in an absolute path without requiring it to exist on disk.
fn lexical_clean(path: &Path) -> PathBuf {
    use std::path::Component;
    let mut out = PathBuf::new();
    for c in path.components() {
        match c {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            c => out.push(c.as_os_str()),
        }
    }
    out
}

/// Whether a path matches any entry in `[approvals] deny_paths` (file or trailing-slash folder).
fn matches_denied(candidate: &Path, denied: &[String]) -> bool {
    let s = candidate.to_string_lossy();
    denied.iter().any(|d| {
        if let Some(dir) = d.strip_suffix('/') {
            s == dir || s.starts_with(d)
        } else {
            s == d.as_str()
        }
    })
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
        let clean = lexical_clean(&full);
        if matches_denied(&clean, denied) {
            return true;
        }
        if let Ok(canon) = std::fs::canonicalize(&clean)
            && matches_denied(&canon, denied)
        {
            return true;
        }
    }
    false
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

#[cfg(test)]
mod tests {
    use super::*;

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
        assert!(matches!(acp_thread_mode("Read", &json!({"file_path": "/srv/auth.json"}), cwd, &denied), Mode::Deny(_)));
        assert!(matches!(acp_thread_mode("Read", &json!({"file_path": "auth.json"}), cwd, &denied), Mode::Deny(_)));
        assert!(matches!(
            acp_thread_mode("Grep", &json!({"SearchPath": "/srv/sub/../signing/key.pem"}), cwd, &denied),
            Mode::Deny(_)
        ));
    }

    #[test]
    fn acp_side_registers_root_pid_on_spawned() {
        use seimei_proto::acp::Handler as _;
        let dir = std::env::temp_dir().join(format!("seimei-acp-spawned-{}", crate::util::uuid4()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let rec = json!([{
            "id": "w1",
            "name": "acp-worker",
            "state": "starting",
            "task": "hello",
            "cwd": dir.display().to_string(),
            "session_id": "s1",
            "started": false,
            "created": now(),
            "updated": now()
        }]);
        std::fs::write(dir.join("workers.json"), rec.to_string()).unwrap();
        let events = Arc::new(EventLog::open(&dir.join("events.jsonl")).unwrap());
        let board = Arc::new(Mutex::new(Board::open(&dir.join("tasks.json"), None)));
        let usage = Arc::new(Usage::new(&dir, None));
        let approvals = Arc::new(Approvals::new(events.clone()));
        let audit = Arc::new(Audit::new(&dir));
        let plugins = Arc::new(Plugins::load(&toml::Table::new(), &dir, &[]));
        let parts = Parts { events, board, usage, approvals, audit, terminal: "xterm".into(), plugins: plugins.clone() };
        let pool = Pool::new(&dir, "default", "test", parts).unwrap();
        let w = pool.get("w1").unwrap();
        let _ = plugins.own_server(&w.name(), Some(&w.id));
        let pid = std::process::id();
        assert!(!plugins.root_holds(&w.name(), Some(&w.id), pid));
        AcpSide { w: w.clone() }.spawned(pid);
        assert!(plugins.root_holds(&w.name(), Some(&w.id), pid));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
