//! A client for `codex app-server` driven through the same [`Client`], [`Event`]s and [`Handler`] as ACP.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, OnceLock};

use serde_json::{Map, Value, json};
use tokio::process::ChildStdout;
use tokio::sync::mpsc;

use crate::acp::{
    Client, Error, Event, Handler, McpServer, Options, Outcome, PermissionOption, PermissionRequest, PlanEntry,
    Question, ToolCall, Update,
};
use crate::rpc::{Frame, MAX_LINE, Rpc, Waiter, read_json_lines, response_result, s, short};

#[derive(Default)]
struct TurnState {
    running: bool,
    id: Option<String>,
    cancel: bool,
}

#[derive(Default)]
pub(crate) struct Turn {
    state: Mutex<TurnState>,
    thread: OnceLock<String>,
}

impl Turn {
    pub(crate) fn start(&self, rpc: &Rpc, thread: &str, text: &str) -> Result<(), Error> {
        {
            let mut t = self.state.lock().unwrap();
            if t.running {
                return Err(Error::Refused("a turn is running already".into()));
            }
            *t = TurnState { running: true, ..Default::default() };
        }
        let n = rpc.id();
        rpc.pending.lock().unwrap().insert(n, Waiter::Turn);
        rpc.call_raw(
            n,
            "turn/start",
            json!({"threadId": thread, "input": [{"type": "text", "text": text, "text_elements": []}]}),
        )
        .inspect_err(|_| {
            rpc.pending.lock().unwrap().remove(&n);
            self.state.lock().unwrap().running = false;
        })
    }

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

    fn known(&self, rpc: &Rpc, id: &str) {
        let mut t = self.state.lock().unwrap();
        if !t.running || t.id.is_some() {
            return;
        }
        t.id = Some(id.into());
        if t.cancel {
            let _ = self.interrupt(rpc, id);
        }
    }

    fn interrupt(&self, rpc: &Rpc, turn: &str) -> Result<(), Error> {
        rpc.call_raw(
            rpc.id(),
            "turn/interrupt",
            json!({"threadId": self.thread.get().map_or("", String::as_str), "turnId": turn}),
        )
    }
}

pub async fn connect(opts: Options, handler: Arc<dyn Handler>) -> Result<Client, Error> {
    let turn = Arc::new(Turn::default());
    let (mut c, stdout, events) = Client::start_codex(&opts, &*handler, turn.clone())?;
    tokio::spawn(read(stdout, handler, c.rpc.clone(), turn.clone(), events, opts.cwd.display().to_string()));
    if let Err(e) = open(&mut c, &opts, &turn).await {
        c.close().await;
        return Err(e);
    }
    Ok(c)
}

fn mcp_config(opts: &Options) -> Map<String, Value> {
    let servers = if !opts.mcp_http_servers.is_empty() { &opts.mcp_http_servers } else { &opts.mcp_servers };
    servers.iter().map(|m| match m {
        McpServer::Stdio { name, command, args, env } => (format!("mcp_servers.{name}"), json!({"command": command, "args": args, "env": env.iter().map(|(k, v)| (k.clone(), json!(v))).collect::<Map<_, _>>(), "default_tools_approval_mode": "approve"})),
        McpServer::Http { name, url, headers } => (format!("mcp_servers.{name}"), json!({"url": url, "http_headers": headers.iter().map(|(k, v)| (k.clone(), json!(v))).collect::<Map<_, _>>(), "default_tools_approval_mode": "approve"})),
    }).collect()
}

async fn open(c: &mut Client, opts: &Options, turn: &Turn) -> Result<(), Error> {
    c.init = c.request("initialize", json!({"clientInfo": {"name": "seimei", "title": "seimei", "version": env!("CARGO_PKG_VERSION")}, "capabilities": {}})).await?;
    c.rpc.notify("initialized", None)?;
    let mut params = json!({"cwd": opts.cwd, "approvalPolicy": "untrusted", "config": mcp_config(opts)});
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
    let _ = turn.thread.set(c.session_id.clone());
    if let Some(o) = r.as_object_mut() {
        o.remove("thread");
    }
    c.session = r;
    Ok(())
}

fn cmd_input(command: &str, wd: Option<&str>, cwd: &str) -> Value {
    let mut input = json!({"command": command});
    if let Some(wd) = wd.filter(|wd| !wd.is_empty() && *wd != cwd) {
        input["workdir"] = json!(wd);
    }
    input
}

fn tool_call(item: &Value, cwd: &str) -> Option<ToolCall> {
    let (title, kind, input) = match item["type"].as_str()? {
        "commandExecution" => {
            let c = s(&item["command"]);
            let i = cmd_input(&c, item["cwd"].as_str(), cwd);
            (c, "execute", i)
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
        id: s(&item["id"]),
        name: String::new(),
        title,
        kind: kind.into(),
        status: status.into(),
        input: Some(input).filter(|i| !i.is_null()),
        content: vec![],
    })
}

fn output(item: &Value) -> Vec<String> {
    let text = match item["type"].as_str() {
        Some("commandExecution") => s(&item["aggregatedOutput"]),
        Some("mcpToolCall") => item["error"]["message"].as_str().map_or_else(
            || {
                item["result"]["content"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|c| c["text"].as_str())
                    .collect::<Vec<_>>()
                    .join("\n")
            },
            String::from,
        ),
        _ => String::new(),
    };
    if text.is_empty() { vec![] } else { vec![text] }
}

#[derive(Default)]
struct Items {
    calls: HashMap<String, ToolCall>,
    streamed: HashSet<String>,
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
    let mut it = Items::default();
    let up = |u: Update| {
        let _ = events.send(Event::Update(u));
    };
    read_json_lines(stdout, MAX_LINE, |frame| match frame {
        Frame::TooLong(n) => {
            let _ = events.send(Event::Unreadable(format!("a line of {n} bytes, over the {MAX_LINE} limit")));
        }
        Frame::Unreadable(_, t) => {
            let _ = events.send(Event::Unreadable(short(&t, 200)));
        }
        Frame::Json(v, t) => {
            let p = &v["params"];
            match (v["method"].as_str(), v.get("id").filter(|i| !i.is_null())) {
                (Some("item/agentMessage/delta"), None) => {
                    let item_id = p["itemId"].as_str().unwrap_or("");
                    if !it.streamed.contains(item_id) && it.streamed.insert(item_id.into()) && it.said {
                        up(Update::Text("\n\n".into()));
                    }
                    it.said = true;
                    up(Update::Text(s(&p["delta"])));
                }
                (Some("item/reasoning/summaryTextDelta" | "item/reasoning/textDelta"), None) => {
                    up(Update::Thought(s(&p["delta"])))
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
                        let (id, text) = (s(&item["id"]), s(&item["text"]));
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
                            id: call.id,
                            status: call.status,
                            content: call.content,
                            ..Default::default()
                        }));
                    }
                }
                (Some("turn/started"), None) => turn.known(&rpc, &s(&p["turn"]["id"])),
                (Some("turn/plan/updated"), None) => up(Update::Plan(
                    p["plan"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .map(|e| PlanEntry {
                            content: s(&e["step"]),
                            status: match e["status"].as_str() {
                                Some("inProgress") => "in_progress".into(),
                                Some(st) => st.into(),
                                None => "pending".into(),
                            },
                            priority: "medium".into(),
                        })
                        .collect(),
                )),
                (Some("thread/tokenUsage/updated"), None) => up(Update::Usage(p["tokenUsage"].clone())),
                (Some("account/rateLimits/updated"), None) => up(Update::RateLimits(p["rateLimits"].clone())),
                (Some("turn/completed"), None) => {
                    let end = match p["turn"]["status"].as_str() {
                        Some("interrupted") => Ok("cancelled".into()),
                        Some("failed") => {
                            Err(p["turn"]["error"]["message"].as_str().unwrap_or("the turn failed").into())
                        }
                        _ => Ok("end_turn".into()),
                    };
                    *turn.state.lock().unwrap() = TurnState::default();
                    it = Items::default();
                    let _ = events.send(Event::TurnEnd(end));
                }
                (Some(_), None) => {}
                (Some(m), Some(id)) => request(m, id.clone(), p, &it.calls, &cwd, &handler, &rpc),
                (None, Some(id)) => {
                    let Some(w) = id.as_u64().and_then(|n| rpc.pending.lock().unwrap().remove(&n)) else { return };
                    match (w, response_result(&v)) {
                        (Waiter::Once(tx), res) => {
                            let _ = tx.send(res);
                        }
                        (Waiter::Turn, Ok(r)) => turn.known(&rpc, &s(&r["turn"]["id"])),
                        (Waiter::Turn, Err(e)) => {
                            *turn.state.lock().unwrap() = TurnState::default();
                            let _ = events.send(Event::TurnEnd(Err(e)));
                        }
                        (Waiter::Prompt, _) => {}
                    }
                }
                (None, None) => {
                    let _ = events.send(Event::Unreadable(short(t, 200)));
                }
            }
        }
    })
    .await;
    rpc.pending.lock().unwrap().clear();
    if std::mem::take(&mut *turn.state.lock().unwrap()).running {
        let _ = events.send(Event::TurnEnd(Err("the agent exited".into())));
    }
    rpc.abort_inflight();
}

fn request(
    method: &str,
    id: Value,
    p: &Value,
    calls: &HashMap<String, ToolCall>,
    cwd: &str,
    handler: &Arc<dyn Handler>,
    rpc: &Arc<Rpc>,
) {
    let item = s(&p["itemId"]);
    let mut tool = calls.get(&item).cloned().unwrap_or_else(|| ToolCall { id: item.clone(), ..Default::default() });
    let asks: Vec<ToolCall> = match method {
        "item/commandExecution/requestApproval" => {
            if let Some(c) = p["command"].as_str() {
                tool.input = Some(cmd_input(c, p["cwd"].as_str(), cwd));
                tool.title = c.into();
            }
            tool.kind = "execute".into();
            vec![tool]
        }
        "item/fileChange/requestApproval" => {
            tool.kind = "edit".into();
            let mut paths: Vec<String> = tool
                .input
                .as_ref()
                .and_then(|i| i["paths"].as_array())
                .into_iter()
                .flatten()
                .filter_map(|p| p.as_str().map(String::from))
                .collect();
            if paths.is_empty()
                && let Some(root) = p["grantRoot"].as_str()
            {
                paths.push(root.into());
            }
            if paths.is_empty() {
                vec![tool]
            } else {
                paths
                    .into_iter()
                    .map(|path| ToolCall { title: path.clone(), input: Some(json!({"path": path})), ..tool.clone() })
                    .collect()
            }
        }
        "item/permissions/requestApproval" => {
            let _ = rpc.reply(id, json!({"permissions": {}, "scope": "turn"}));
            return;
        }
        "item/tool/requestUserInput" => return questions(id, p, handler, rpc),
        "mcpServer/elicitation/request" => {
            let _ = rpc.reply(id, json!({"action": "decline", "content": null, "_meta": null}));
            return;
        }
        _ => {
            let _ = rpc.reply_err(id, -32601, format!("Method not found: {method}"));
            return;
        }
    };
    let options = vec![
        PermissionOption { id: "accept".into(), name: "Allow".into(), kind: "allow_once".into() },
        PermissionOption { id: "decline".into(), name: "Decline".into(), kind: "reject_once".into() },
    ];
    let h = handler.clone();
    rpc.spawn_inflight(id, json!({"decision": "cancel"}), async move {
        let mut decision = "accept";
        for tool in asks {
            match h.permission(PermissionRequest { tool, options: options.clone() }).await {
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
        json!({"decision": decision})
    });
}

fn questions(id: Value, p: &Value, handler: &Arc<dyn Handler>, rpc: &Arc<Rpc>) {
    let qs: Vec<Question> = p["questions"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|q| Question {
            id: s(&q["id"]),
            header: s(&q["header"]),
            question: s(&q["question"]),
            options: q["options"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|o| (s(&o["label"]), s(&o["description"])))
                .collect(),
        })
        .collect();
    let h = handler.clone();
    rpc.spawn_inflight(id, json!({"answers": {}}), async move {
        json!({"answers": h.questions(qs).await.into_iter().map(|(k, v)| (k, json!({"answers": v}))).collect::<Map<_, _>>()})
    });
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
