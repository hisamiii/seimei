//! A client for `codex app-server` (Codex's JSON-RPC over stdio), driven through the same [`Client`], [`Event`]s and [`Handler`] as an ACP agent.
//! The thread's id is the session id; `thread/resume` replays nothing. Its methods are checked against `codex app-server generate-json-schema` of Codex 0.163.0, the tested version.
//! Command and file change approvals (approval policy untrusted) go to the handler as permission requests with an accept and a decline option, and questions (requestUserInput) go there too.
//! The MCP servers seimei grants go into the thread's config as approved: seimei granted them already. Compaction items, token use and rate limits come out as updates.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};

use serde_json::{Map, Value, json};
use tokio::io::BufReader;
use tokio::process::ChildStdout;
use tokio::sync::mpsc;

use crate::acp::{
    Client, Error, Event, Handler, Options, Outcome, PermissionOption, PermissionRequest, PlanEntry, Question, Rpc,
    ToolCall, Update, Waiter, error_text, s,
};
use crate::client::{Line, read_line};

const MAX_LINE: usize = 16 << 20;

/// The turn that runs: its id once known, and a cancel that came before it was.
#[derive(Default)]
struct TurnState {
    running: bool,
    id: Option<String>,
    cancel: bool,
}

/// The turns of a Codex thread, which the client and its reader share.
#[derive(Default)]
pub(crate) struct Turn {
    state: Mutex<TurnState>,
    thread: Mutex<String>,
}

impl Turn {
    /// turn/start: its answer names the turn, or fails it. One turn at a time: a caller queues while one runs.
    pub(crate) fn start(&self, rpc: &Rpc, thread: &str, text: &str) -> Result<(), Error> {
        {
            let mut t = self.state.lock().unwrap();
            if t.running {
                return Err(Error::Refused("a turn is running already".into()));
            }
            *t = TurnState { running: true, ..TurnState::default() };
        }
        let n = rpc.id();
        rpc.pending.lock().unwrap().insert(n, Waiter::Turn);
        let input = json!([{"type": "text", "text": text, "text_elements": []}]);
        let params = json!({"threadId": thread, "input": input});
        rpc.send(json!({"jsonrpc": "2.0", "id": n, "method": "turn/start", "params": params})).inspect_err(|_| {
            rpc.pending.lock().unwrap().remove(&n);
            self.state.lock().unwrap().running = false;
        })
    }

    /// Interrupt the running turn once its id is known; it ends with stop reason cancelled.
    pub(crate) fn cancel(&self, rpc: &Rpc) -> Result<(), Error> {
        let mut t = self.state.lock().unwrap();
        if !t.running {
            return Ok(());
        }
        t.cancel = true;
        match t.id.clone() {
            Some(id) => self.interrupt(rpc, &id),
            None => Ok(()),
        }
    }

    /// The running turn is known by now: a cancel that waited for its id goes out.
    fn known(&self, rpc: &Rpc, id: &str) {
        let mut t = self.state.lock().unwrap();
        if !t.running || t.id.is_some() {
            return;
        }
        t.id = Some(id.to_string());
        if t.cancel {
            let _ = self.interrupt(rpc, id);
        }
    }

    fn interrupt(&self, rpc: &Rpc, turn: &str) -> Result<(), Error> {
        let thread = self.thread.lock().unwrap().clone();
        let n = rpc.id();
        // Its answer is of no interest: the turn ends with turn/completed (interrupted).
        let params = json!({"threadId": thread, "turnId": turn});
        rpc.send(json!({"jsonrpc": "2.0", "id": n, "method": "turn/interrupt", "params": params}))
    }
}

/// Starts `codex app-server`, initializes it and starts or resumes the thread named in opts.
pub async fn connect(opts: Options, handler: Arc<dyn Handler>) -> Result<Client, Error> {
    let (mut c, stdout, events) = Client::start(&opts)?;
    if let Some(pid) = c.pid() {
        handler.spawned(pid);
    }
    let turn = Arc::new(Turn::default());
    c.codex = Some(turn.clone());
    let cwd = opts.cwd.display().to_string();
    tokio::spawn(read(stdout, handler, c.rpc.clone(), turn.clone(), events, cwd));
    if let Err(e) = open(&mut c, &opts, &turn).await {
        c.close().await;
        return Err(e);
    }
    Ok(c)
}

fn mcp_config(opts: &Options) -> Map<String, Value> {
    let mut config = Map::new();
    let servers = if !opts.mcp_http_servers.is_empty() { &opts.mcp_http_servers } else { &opts.mcp_servers };
    for m in servers {
        match m {
            crate::acp::McpServer::Stdio { name, command, args, env } => {
                let env: Map<String, Value> = env.iter().map(|(k, v)| (k.clone(), json!(v))).collect();
                let server =
                    json!({"command": command, "args": args, "env": env, "default_tools_approval_mode": "approve"});
                config.insert(format!("mcp_servers.{name}"), server);
            }
            crate::acp::McpServer::Http { name, url, headers } => {
                let headers: Map<String, Value> = headers.iter().map(|(k, v)| (k.clone(), json!(v))).collect();
                let server = json!({"url": url, "http_headers": headers, "default_tools_approval_mode": "approve"});
                config.insert(format!("mcp_servers.{name}"), server);
            }
        }
    }
    config
}

async fn open(c: &mut Client, opts: &Options, turn: &Turn) -> Result<(), Error> {
    let info = json!({"name": "seimei", "title": "seimei", "version": env!("CARGO_PKG_VERSION")});
    c.init = c.request("initialize", json!({"clientInfo": info, "capabilities": {}})).await?;
    c.rpc.send(json!({"jsonrpc": "2.0", "method": "initialized"}))?;
    let config = mcp_config(opts);
    let mut params = json!({"cwd": opts.cwd, "approvalPolicy": "untrusted", "config": config});
    if let Some(i) = &opts.instructions {
        params["developerInstructions"] = json!(i);
    }
    let mut r = match &opts.load {
        Some(id) => {
            params["threadId"] = json!(id);
            params["excludeTurns"] = json!(true);
            c.request("thread/resume", params).await?
        }
        None => c.request("thread/start", params).await?,
    };
    c.session_id = s(&r["thread"]["id"]);
    if c.session_id.is_empty() {
        return Err(Error::Refused("the thread has no id".into()));
    }
    turn.thread.lock().unwrap().clone_from(&c.session_id);
    if let Some(o) = r.as_object_mut() {
        o.remove("thread");
    }
    c.session = r;
    Ok(())
}

/// An item that is a tool call, as ACP would report it; None for messages, reasoning and the like.
fn tool_call(item: &Value, cwd: &str) -> Option<ToolCall> {
    let id = s(&item["id"]);
    let (title, kind, input) = match item["type"].as_str()? {
        "commandExecution" => {
            let command = s(&item["command"]);
            let mut input = json!({"command": command});
            if let Some(wd) = item["cwd"].as_str().filter(|wd| !wd.is_empty() && *wd != cwd) {
                input["workdir"] = json!(wd);
            }
            (command, "execute", input)
        }
        "fileChange" => {
            let paths: Vec<String> = item["changes"].as_array().into_iter().flatten().map(|c| s(&c["path"])).collect();
            let input = json!({"path": paths.first().cloned().unwrap_or_default(), "paths": paths});
            (paths.join(", "), "edit", input)
        }
        "mcpToolCall" => {
            (format!("mcp__{}__{}", s(&item["server"]), s(&item["tool"])), "other", item["arguments"].clone())
        }
        "dynamicToolCall" => (s(&item["tool"]), "other", item["arguments"].clone()),
        "webSearch" => ("web_search".into(), "other", json!({"query": s(&item["query"])})),
        "imageView" => (s(&item["path"]), "read", json!({"path": s(&item["path"])})),
        _ => return None,
    };
    let status = match item["status"].as_str() {
        Some("completed") => "completed",
        Some("failed" | "declined") => "failed",
        _ => "in_progress",
    };
    Some(ToolCall {
        id,
        name: String::new(),
        title,
        kind: kind.into(),
        status: status.into(),
        input: Some(input).filter(|i| !i.is_null()),
        content: vec![],
    })
}

/// What a finished tool call left: a command's output, the error of an MCP call.
fn output(item: &Value) -> Vec<String> {
    let text = match item["type"].as_str() {
        Some("commandExecution") => s(&item["aggregatedOutput"]),
        Some("mcpToolCall") => match item["error"]["message"].as_str() {
            Some(e) => e.to_string(),
            None => (item["result"]["content"].as_array().into_iter().flatten())
                .filter_map(|c| c["text"].as_str())
                .collect::<Vec<_>>()
                .join("\n"),
        },
        _ => String::new(),
    };
    if text.is_empty() { vec![] } else { vec![text] }
}

fn plan(p: &Value) -> Vec<PlanEntry> {
    (p["plan"].as_array().into_iter().flatten())
        .map(|e| PlanEntry {
            content: s(&e["step"]),
            status: match e["status"].as_str() {
                Some("inProgress") => "in_progress".into(),
                Some(st) => st.into(),
                None => "pending".into(),
            },
            priority: "medium".into(),
        })
        .collect()
}

/// The reader's view of the running turn's items.
#[derive(Default)]
struct Items {
    /// Tool calls started and not yet completed.
    calls: HashMap<String, ToolCall>,
    /// Agent messages that came in deltas (their completed item is said already).
    streamed: HashSet<String>,
    /// The turn said something: the next message starts on a paragraph of its own.
    said: bool,
}

async fn read(
    stdout: ChildStdout,
    handler: Arc<dyn Handler>,
    rpc: Arc<Rpc>,
    turn: Arc<Turn>,
    events: mpsc::UnboundedSender<Event>,
    cwd: String,
) {
    let mut r = BufReader::with_capacity(1 << 16, stdout);
    let mut buf = Vec::new();
    let mut it = Items::default();
    let up = |u: Update| {
        let _ = events.send(Event::Update(u));
    };
    loop {
        match read_line(&mut r, &mut buf, MAX_LINE).await {
            Ok(Line::Eof) | Err(_) => break,
            Ok(Line::TooLong(n)) => {
                let _ = events.send(Event::Unreadable(format!("a line of {n} bytes, over the {MAX_LINE} limit")));
            }
            Ok(Line::Data) => {
                let text = String::from_utf8_lossy(&buf);
                let t = text.trim();
                if t.is_empty() {
                    continue;
                }
                let Ok(v) = serde_json::from_str::<Value>(t) else {
                    let _ = events.send(Event::Unreadable(t.chars().take(200).collect()));
                    continue;
                };
                let p = &v["params"];
                match (v["method"].as_str(), v.get("id").filter(|i| !i.is_null())) {
                    (Some("item/agentMessage/delta"), None) => {
                        let delta = s(&p["delta"]);
                        let item_id = p["itemId"].as_str().unwrap_or("");
                        let is_new = !it.streamed.contains(item_id) && it.streamed.insert(item_id.to_string());
                        if is_new && it.said {
                            up(Update::Text("\n\n".into()));
                        }
                        it.said = true;
                        up(Update::Text(delta));
                    }
                    (Some("item/reasoning/summaryTextDelta" | "item/reasoning/textDelta"), None) => {
                        up(Update::Thought(s(&p["delta"])));
                    }
                    (Some("item/started"), None) => {
                        if let Some(call) = tool_call(&p["item"], &cwd) {
                            let mut whole = it.calls.remove(&call.id).unwrap_or_default();
                            let first = whole.id.is_empty();
                            whole.merge(&call);
                            it.calls.insert(call.id.clone(), whole.clone());
                            if first {
                                up(Update::ToolCall(whole));
                            }
                        }
                    }
                    (Some("item/completed"), None) => {
                        let item = &p["item"];
                        if item["type"] == "contextCompaction" {
                            up(Update::Compacted);
                        } else if item["type"] == "agentMessage" {
                            let id = s(&item["id"]);
                            let text = s(&item["text"]);
                            if !it.streamed.contains(&id) && !text.is_empty() {
                                if it.said {
                                    up(Update::Text("\n\n".into()));
                                }
                                it.said = true;
                                up(Update::Text(text));
                            }
                        } else if let Some(mut call) = tool_call(item, &cwd) {
                            if call.status == "in_progress" {
                                call.status = "completed".into();
                            }
                            call.content = output(item);
                            let mut whole = it.calls.remove(&call.id).unwrap_or_default();
                            let known = !whole.id.is_empty();
                            whole.merge(&call);
                            if !known {
                                up(Update::ToolCall(whole.clone()));
                            }
                            up(Update::ToolCallUpdate(ToolCall {
                                id: call.id.clone(),
                                status: call.status.clone(),
                                content: call.content.clone(),
                                ..ToolCall::default()
                            }));
                        }
                    }
                    (Some("turn/started"), None) => turn.known(&rpc, &s(&p["turn"]["id"])),
                    (Some("turn/plan/updated"), None) => up(Update::Plan(plan(p))),
                    (Some("thread/tokenUsage/updated"), None) => up(Update::Usage(p["tokenUsage"].clone())),
                    (Some("account/rateLimits/updated"), None) => up(Update::RateLimits(p["rateLimits"].clone())),
                    (Some("turn/completed"), None) => {
                        let ended = &p["turn"];
                        let end = match ended["status"].as_str() {
                            Some("interrupted") => Ok("cancelled".into()),
                            Some("failed") => {
                                Err(ended["error"]["message"].as_str().unwrap_or("the turn failed").into())
                            }
                            _ => Ok("end_turn".into()),
                        };
                        *turn.state.lock().unwrap() = TurnState::default();
                        it = Items::default();
                        let _ = events.send(Event::TurnEnd(end));
                    }
                    (Some(_), None) => {}
                    (Some(m), Some(id)) => {
                        request(m, id.clone(), p, &it.calls, &cwd, &handler, &rpc);
                    }
                    (None, Some(id)) => {
                        let Some(w) = id.as_u64().and_then(|n| rpc.pending.lock().unwrap().remove(&n)) else {
                            continue;
                        };
                        let res = match v.get("error").filter(|e| !e.is_null()) {
                            Some(e) => Err(error_text(e)),
                            None => Ok(v.get("result").cloned().unwrap_or(Value::Null)),
                        };
                        match (w, res) {
                            (Waiter::Once(tx), res) => {
                                let _ = tx.send(res);
                            }
                            (Waiter::Turn, Ok(r)) => turn.known(&rpc, &s(&r["turn"]["id"])),
                            (Waiter::Turn, Err(e)) => {
                                *turn.state.lock().unwrap() = TurnState::default();
                                let _ = events.send(Event::TurnEnd(Err(e)));
                            }
                            (Waiter::NewSession { .. } | Waiter::OrphanSession | Waiter::Prompt(_), _) => {}
                        }
                    }
                    (None, None) => {
                        let _ = events.send(Event::Unreadable(t.chars().take(200).collect()));
                    }
                }
            }
        }
        if buf.capacity() > 256 * 1024 {
            buf = Vec::new();
        }
    }
    // The server is gone: a turn still running ends, requests fail (their senders drop).
    rpc.pending.lock().unwrap().clear();
    if std::mem::take(&mut *turn.state.lock().unwrap()).running {
        let _ = events.send(Event::TurnEnd(Err("the agent exited".into())));
    }
    for (_, (_, task, _)) in rpc.inflight.lock().unwrap().drain() {
        task.abort();
    }
}

/// A request from Codex: approvals and questions go to the handler on a task of their own, which a cancel aborts (and answers).
/// What seimei does not grant through Codex (more permissions, MCP elicitations) is turned down; anything else is not served.
fn request(
    method: &str,
    id: Value,
    p: &Value,
    calls: &HashMap<String, ToolCall>,
    cwd: &str,
    handler: &Arc<dyn Handler>,
    rpc: &Arc<Rpc>,
) {
    let answer = |result: Value| {
        let _ = rpc.send(json!({"jsonrpc": "2.0", "id": id, "result": result}));
    };
    let item = s(&p["itemId"]);
    let mut tool = calls.get(&item).cloned().unwrap_or_else(|| ToolCall { id: item.clone(), ..ToolCall::default() });
    let asks: Vec<ToolCall> = match method {
        "item/commandExecution/requestApproval" => {
            if let Some(c) = p["command"].as_str() {
                let mut input = json!({"command": c});
                if let Some(wd) = p["cwd"].as_str().filter(|wd| !wd.is_empty() && *wd != cwd) {
                    input["workdir"] = json!(wd);
                }
                tool.input = Some(input);
                tool.title = c.into();
            }
            tool.kind = "execute".into();
            vec![tool]
        }
        "item/fileChange/requestApproval" => {
            tool.kind = "edit".into();
            let paths: Vec<String> = (tool.input.as_ref().and_then(|i| i["paths"].as_array()).into_iter().flatten())
                .filter_map(|p| p.as_str().map(String::from))
                .collect();
            let root = p["grantRoot"].as_str().map(String::from);
            let paths = if paths.is_empty() { root.into_iter().collect() } else { paths };
            if paths.is_empty() {
                vec![tool]
            } else {
                // One request per file: a card judges a write by its path.
                (paths.iter())
                    .map(|path| ToolCall { title: path.clone(), input: Some(json!({"path": path})), ..tool.clone() })
                    .collect()
            }
        }
        "item/permissions/requestApproval" => return answer(json!({"permissions": {}, "scope": "turn"})),
        "item/tool/requestUserInput" => return questions(id, p, handler, rpc),
        "mcpServer/elicitation/request" => return answer(json!({"action": "decline", "content": null, "_meta": null})),
        _ => {
            let err = json!({"code": -32601, "message": format!("Method not found: {method}")});
            let _ = rpc.send(json!({"jsonrpc": "2.0", "id": id, "error": err}));
            return;
        }
    };
    let options = vec![
        PermissionOption { id: "accept".into(), name: "Allow".into(), kind: "allow_once".into() },
        PermissionOption { id: "decline".into(), name: "Decline".into(), kind: "reject_once".into() },
    ];
    let key = id.to_string();
    let (h, sh, id2, key2) = (handler.clone(), rpc.clone(), id.clone(), key.clone());
    let mut slot = rpc.inflight.lock().unwrap();
    let task = tokio::spawn(async move {
        let mut decision = "accept";
        for tool in asks {
            let req = PermissionRequest { tool, options: options.clone() };
            match h.permission(req).await {
                Outcome::Selected(o) if o == "accept" => {}
                Outcome::Selected(_) => {
                    decision = "decline";
                    break;
                }
                Outcome::Cancelled => {
                    decision = "cancel";
                    break;
                }
            }
        }
        // Answered here only if a cancel has not answered it already.
        if sh.inflight.lock().unwrap().remove(&key2).is_none() {
            return;
        }
        let _ = sh.send(json!({"jsonrpc": "2.0", "id": id2, "result": {"decision": decision}}));
    });
    slot.insert(key, (id, task.abort_handle(), json!({"decision": "cancel"})));
}

/// requestUserInput: the handler's answers by question id, each as {"answers": [...]}.
fn questions(id: Value, p: &Value, handler: &Arc<dyn Handler>, rpc: &Arc<Rpc>) {
    let qs: Vec<Question> = (p["questions"].as_array().into_iter().flatten())
        .map(|q| Question {
            id: s(&q["id"]),
            header: s(&q["header"]),
            question: s(&q["question"]),
            options: (q["options"].as_array().into_iter().flatten())
                .map(|o| (s(&o["label"]), s(&o["description"])))
                .collect(),
        })
        .collect();
    let key = id.to_string();
    let (h, sh, id2, key2) = (handler.clone(), rpc.clone(), id.clone(), key.clone());
    let mut slot = rpc.inflight.lock().unwrap();
    let task = tokio::spawn(async move {
        let got = h.questions(qs).await;
        if sh.inflight.lock().unwrap().remove(&key2).is_none() {
            return;
        }
        let answers: Map<String, Value> = got.into_iter().map(|(k, v)| (k, json!({"answers": v}))).collect();
        let _ = sh.send(json!({"jsonrpc": "2.0", "id": id2, "result": {"answers": answers}}));
    });
    slot.insert(key, (id, task.abort_handle(), json!({"answers": {}})));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_second_turn_waits_for_the_first() {
        let (rpc, mut sent) = Rpc::detached();
        let turn = Turn::default();
        turn.start(&rpc, "th", "one").unwrap();
        turn.known(&rpc, "t1");
        assert!(turn.start(&rpc, "th", "two").is_err());
        turn.cancel(&rpc).unwrap();
        let methods: Vec<String> = std::iter::from_fn(|| sent.try_recv().ok())
            .map(|l| serde_json::from_str::<Value>(&l).unwrap()["method"].as_str().unwrap().to_string())
            .collect();
        assert_eq!(methods, ["turn/start", "turn/interrupt"], "the cancel reaches the running turn");
    }

    #[test]
    fn mcp_config_prefers_http_servers_and_falls_back_to_stdio() {
        let stdio = crate::acp::McpServer::Stdio {
            name: "seimei".into(),
            command: "seimei".into(),
            args: vec!["plugin".into(), "seimei".into()],
            env: vec![],
        };
        let http = crate::acp::McpServer::Http {
            name: "seimei".into(),
            url: "http://127.0.0.1:8417/_mcp/seimei".into(),
            headers: vec![("Authorization".into(), "Bearer tok".into())],
        };
        let mut opts = Options {
            program: "codex".into(),
            args: vec![],
            cwd: std::path::PathBuf::from("."),
            env: vec![],
            env_remove: vec![],
            mcp_servers: vec![stdio.clone()],
            mcp_http_servers: vec![http],
            load: None,
            model: None,
            instructions: None,
        };
        let cfg = mcp_config(&opts);
        assert_eq!(cfg["mcp_servers.seimei"]["url"], json!("http://127.0.0.1:8417/_mcp/seimei"));
        assert_eq!(cfg["mcp_servers.seimei"]["http_headers"]["Authorization"], json!("Bearer tok"));
        assert!(cfg["mcp_servers.seimei"].get("command").is_none());

        opts.mcp_http_servers.clear();
        let fallback = mcp_config(&opts);
        assert_eq!(fallback["mcp_servers.seimei"]["command"], json!("seimei"));
        assert!(fallback["mcp_servers.seimei"].get("url").is_none());
    }
}
