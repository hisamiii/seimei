//! The ACP client against tests/fakes/acp.py: the handshake, turns with text, thoughts, plans and tool calls, permission requests (allowed, rejected, cancelled while open), cancel, modes, MCP servers, loading a session, a request the client does not serve, and an agent that dies.
//! Every message both ways must parse as the protocol's own type (agent-client-protocol-schema).

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use agent_client_protocol_schema::v1 as acp;
use seimei_proto::BoxFuture;
use seimei_proto::acp::{
    Client, Error, Event, Handler, McpServer, Options, Outcome, PermissionRequest, PlanEntry, Pool, Update,
};
use serde::de::DeserializeOwned;
use serde_json::{Value, json};

fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")
}

/// A folder of its own per test: the fake keeps its sessions and its log there, and runs there.
fn options(test: &str) -> Options {
    let dir = std::env::temp_dir().join(format!("seimei-acp-{}-{test}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    Options {
        program: root().join("tests/fakes/acp.py"),
        cwd: dir.clone(),
        env: vec![
            ("FAKE_ACP_DIR".into(), dir.display().to_string()),
            ("FAKE_ACP_LOG".into(), dir.join("log.jsonl").display().to_string()),
        ],
        ..Options::default()
    }
}

/// Picks the first option of a kind, or holds the request until it is cancelled.
struct Pick {
    kind: Option<&'static str>,
    asked: Mutex<Vec<PermissionRequest>>,
    dropped: Arc<AtomicBool>,
}

impl Pick {
    fn new(kind: Option<&'static str>) -> Arc<Pick> {
        Arc::new(Pick { kind, asked: Mutex::default(), dropped: Arc::default() })
    }
}

struct Flag(Arc<AtomicBool>);

impl Drop for Flag {
    fn drop(&mut self) {
        self.0.store(true, Ordering::SeqCst);
    }
}

impl Handler for Pick {
    fn permission(&self, req: PermissionRequest) -> BoxFuture<Outcome> {
        self.asked.lock().unwrap().push(req.clone());
        let pick = self.kind.and_then(|k| req.options.iter().find(|o| o.kind == k)).map(|o| o.id.clone());
        let flag = Flag(self.dropped.clone());
        Box::pin(async move {
            let _flag = flag;
            match pick {
                Some(id) => Outcome::Selected(id),
                None => std::future::pending().await,
            }
        })
    }
}

/// Events until the turn ends; the updates and how it ended.
async fn turn(c: &mut Client) -> (Vec<Update>, Result<String, String>) {
    let mut ups = vec![];
    loop {
        match tokio::time::timeout(Duration::from_secs(20), c.recv()).await.expect("an event in time") {
            Some(Event::Update(u)) => ups.push(u),
            Some(Event::TurnEnd(end)) => return (ups, end),
            Some(Event::Superseded(end)) => panic!("a prompt superseded without a steer: {end:?}"),
            Some(Event::Unreadable(l)) => panic!("unreadable: {l}"),
            None => panic!("the agent exited mid-turn"),
        }
    }
}

/// Events until a steer supersedes the running prompt; the updates before it and how the superseded prompt ended.
async fn superseded(c: &mut Client) -> (Vec<Update>, Result<String, String>) {
    let mut ups = vec![];
    loop {
        match tokio::time::timeout(Duration::from_secs(20), c.recv()).await.expect("an event in time") {
            Some(Event::Update(u)) => ups.push(u),
            Some(Event::Superseded(end)) => return (ups, end),
            other => panic!("unexpected before the boundary: {other:?}"),
        }
    }
}

fn text(t: &str) -> Update {
    Update::Text(t.into())
}

/// The JSON the agent said in its one message.
fn said(ups: Vec<Update>) -> Value {
    match &ups[..] {
        [Update::Text(t)] => serde_json::from_str(t).unwrap(),
        _ => panic!("{ups:?}"),
    }
}

/// `parsed` keeps every field of `orig` that it serializes: a field the protocol's type dropped or replaced (it reads a malformed optional field as its default) shows here.
fn same(orig: &Value, parsed: &Value, at: &str) {
    match (orig, parsed) {
        (Value::Object(o), Value::Object(p)) => {
            for (k, v) in o {
                if let Some(pv) = p.get(k) {
                    same(v, pv, &format!("{at}.{k}"));
                }
            }
        }
        (Value::Array(o), Value::Array(p)) => {
            assert_eq!(o.len(), p.len(), "{at}");
            for (i, (a, b)) in o.iter().zip(p).enumerate() {
                same(a, b, &format!("{at}[{i}]"));
            }
        }
        _ => assert_eq!(orig, parsed, "{at}"),
    }
}

fn check<T: DeserializeOwned + serde::Serialize>(v: &Value, what: &str) {
    let t: T = serde_json::from_value(v.clone()).unwrap_or_else(|e| panic!("{what}: {e}\n{v}"));
    same(v, &serde_json::to_value(&t).unwrap(), what);
}

/// Every message in the fake's log as ACP's types: requests and notifications by method, answers by the method of the request they answer.
fn conform(dir: &Path) {
    let log = std::fs::read_to_string(dir.join("log.jsonl")).unwrap();
    let lines: Vec<Value> = log.lines().map(|l| serde_json::from_str(l).unwrap()).collect();
    // Ids count from 1 in each agent process.
    let asked = |dir: &str, pid: &Value, id: &Value| {
        lines
            .iter()
            .find(|l| l["dir"] == dir && l["pid"] == *pid && l["msg"]["id"] == *id && l["msg"]["method"].is_string())
            .map(|l| l["msg"]["method"].as_str().unwrap().to_string())
            .unwrap_or_else(|| panic!("an answer to no request: {id}"))
    };
    for l in &lines {
        let (m, p) = (&l["msg"], &l["msg"]["params"]);
        assert_eq!(m["jsonrpc"], "2.0", "{m}");
        let method = m["method"].as_str();
        match (l["dir"].as_str().unwrap(), method) {
            ("in", Some("initialize")) => check::<acp::InitializeRequest>(p, "initialize"),
            ("in", Some("session/new")) => check::<acp::NewSessionRequest>(p, "session/new"),
            ("in", Some("session/load")) => check::<acp::LoadSessionRequest>(p, "session/load"),
            ("in", Some("session/resume")) => check::<acp::ResumeSessionRequest>(p, "session/resume"),
            ("in", Some("session/close")) => check::<acp::CloseSessionRequest>(p, "session/close"),
            ("in", Some("session/prompt")) => check::<acp::PromptRequest>(p, "session/prompt"),
            ("in", Some("session/set_mode")) => check::<acp::SetSessionModeRequest>(p, "session/set_mode"),
            ("in", Some("session/cancel")) => {
                assert!(m.get("id").is_none(), "cancel is a notification");
                check::<acp::CancelNotification>(p, "session/cancel")
            }
            ("out", Some("session/update")) => check::<acp::SessionNotification>(p, "session/update"),
            ("out", Some("session/request_permission")) => {
                check::<acp::RequestPermissionRequest>(p, "request_permission")
            }
            ("out", Some("fs/read_text_file")) => check::<acp::ReadTextFileRequest>(p, "fs/read_text_file"),
            (d, Some(other)) => panic!("{d}: unexpected method {other}"),
            (d, None) => {
                let req = asked(if d == "in" { "out" } else { "in" }, &l["pid"], &m["id"]);
                if let Some(e) = m.get("error") {
                    check::<acp::Error>(e, &format!("error for {req}"));
                    continue;
                }
                let r = &m["result"];
                match req.as_str() {
                    "session/request_permission" => check::<acp::RequestPermissionResponse>(r, "permission answer"),
                    "initialize" => check::<acp::InitializeResponse>(r, "initialize answer"),
                    "session/new" => check::<acp::NewSessionResponse>(r, "session/new answer"),
                    "session/load" => check::<acp::LoadSessionResponse>(r, "session/load answer"),
                    "session/resume" => check::<acp::ResumeSessionResponse>(r, "session/resume answer"),
                    "session/close" => check::<acp::CloseSessionResponse>(r, "session/close answer"),
                    "session/prompt" => check::<acp::PromptResponse>(r, "session/prompt answer"),
                    "session/set_mode" => check::<acp::SetSessionModeResponse>(r, "session/set_mode answer"),
                    other => panic!("an answer to {other}"),
                }
            }
        }
    }
}

#[tokio::test]
async fn handshake_and_a_turn() {
    let o = options("turn");
    let mut c = Client::connect(o.clone(), Pick::new(None)).await.unwrap();
    assert_eq!(c.init["agentInfo"]["name"], "fake-acp");
    assert_eq!(c.session["modes"]["currentModeId"], "ask");
    assert!(!c.session_id.is_empty());
    c.prompt_text("hello there").unwrap();
    assert_eq!(turn(&mut c).await, (vec![text("You said: hello there")], Ok("end_turn".into())));
    c.prompt_text("!think").unwrap();
    let want = vec![Update::Thought("Thinking it over.".into()), text("Done thinking.")];
    assert_eq!(turn(&mut c).await, (want, Ok("end_turn".into())));
    c.prompt_text("!plan").unwrap();
    let (ups, end) = turn(&mut c).await;
    let plan = |st: [&str; 3]| {
        Update::Plan(
            ["Read the code", "Change it", "Test it"]
                .iter()
                .zip(st)
                .map(|(c, s)| PlanEntry { content: (*c).into(), status: s.into(), priority: "medium".into() })
                .collect(),
        )
    };
    let want =
        vec![plan(["pending", "pending", "pending"]), plan(["completed", "in_progress", "pending"]), text("Planned.")];
    assert_eq!((ups, end), (want, Ok("end_turn".into())));
    assert!(c.close().await.is_some_and(|s| s.success()));
    conform(&o.cwd);
}

#[tokio::test]
async fn cancel_ends_the_turn_and_answers_an_open_permission() {
    let o = options("cancel");
    let pick = Pick::new(None);
    let mut c = Client::connect(o.clone(), pick.clone()).await.unwrap();
    c.prompt_text("!wait").unwrap();
    let first = tokio::time::timeout(Duration::from_secs(10), c.recv()).await.unwrap();
    assert_eq!(first, Some(Event::Update(text("Working."))));
    c.cancel().unwrap();
    assert_eq!(turn(&mut c).await, (vec![], Ok("cancelled".into())));

    // The handler never decides: cancel drops it and answers cancelled for it.
    c.prompt_text("!tool make").unwrap();
    let first = tokio::time::timeout(Duration::from_secs(10), c.recv()).await.unwrap();
    assert!(matches!(first, Some(Event::Update(Update::ToolCall(_)))), "{first:?}");
    for _ in 0..100 {
        if !pick.asked.lock().unwrap().is_empty() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    c.cancel().unwrap();
    let (ups, end) = turn(&mut c).await;
    assert_eq!(end, Ok("cancelled".into()));
    assert!(matches!(&ups[..], [Update::ToolCallUpdate(t)] if t.status == "failed"), "{ups:?}");
    assert!(pick.dropped.load(Ordering::SeqCst), "the handler's future was dropped");
    c.prompt_text("still there?").unwrap();
    assert_eq!(turn(&mut c).await.1, Ok("end_turn".into()));
    c.close().await;
    conform(&o.cwd);
}

#[tokio::test]
async fn modes_mcp_servers_and_refused_requests() {
    let mut o = options("modes");
    o.mcp_servers = vec![McpServer::Stdio {
        name: "queue".into(),
        command: "/usr/bin/seimei".into(),
        args: vec!["plugin".into(), "queue".into()],
        env: vec![("SEIMEI_TOKEN".into(), "t0k".into()), ("SEIMEI_SOCKET".into(), "/run/x.sock".into())],
    }];
    let mut c = Client::connect(o.clone(), Pick::new(None)).await.unwrap();
    c.set_mode("code").await.unwrap();
    let ev = tokio::time::timeout(Duration::from_secs(10), c.recv()).await.unwrap();
    assert_eq!(ev, Some(Event::Update(Update::Mode("code".into()))));
    assert!(matches!(c.set_mode("yolo").await, Err(Error::Refused(e)) if e == "no mode yolo"));
    c.prompt_text("!mode").unwrap();
    assert_eq!(turn(&mut c).await.0, [text("mode code")]);
    c.prompt_text("!mcp").unwrap();
    let want = json!([{"name": "queue", "command": "/usr/bin/seimei", "args": ["plugin", "queue"],
                       "env": ["SEIMEI_SOCKET", "SEIMEI_TOKEN"]}]);
    assert_eq!(said(turn(&mut c).await.0), want);
    // seimei offers no file system: the agent hears so.
    c.prompt_text("!fs").unwrap();
    let want = json!({"code": -32601, "message": "Method not found: fs/read_text_file"});
    assert_eq!(said(turn(&mut c).await.0), want);
    c.close().await;
    conform(&o.cwd);
}

#[tokio::test]
async fn load_goes_on_with_a_session() {
    let o = options("load");
    let mut c = Client::connect(o.clone(), Pick::new(None)).await.unwrap();
    let id = c.session_id.clone();
    c.prompt_text("the kingfisher is blue").unwrap();
    assert_eq!(turn(&mut c).await.1, Ok("end_turn".into()));
    c.close().await;

    let mut again = o.clone();
    again.load = Some(id.clone());
    let mut c = Client::connect(again.clone(), Pick::new(None)).await.unwrap();
    assert_eq!(c.session_id, id);
    let mut replay = vec![];
    for _ in 0..2 {
        replay.push(tokio::time::timeout(Duration::from_secs(10), c.recv()).await.unwrap().unwrap());
    }
    let want = [
        Event::Update(Update::User("the kingfisher is blue".into())),
        Event::Update(text("You said: the kingfisher is blue")),
    ];
    assert_eq!(replay, want);
    c.prompt_text("and the heron?").unwrap();
    assert_eq!(turn(&mut c).await.0, [text("You said: and the heron?")]);
    c.close().await;

    again.load = Some("no-such-session".into());
    let e = Client::connect(again.clone(), Pick::new(None)).await.err().unwrap();
    assert!(matches!(&e, Error::Refused(m) if m == "no session no-such-session"), "{e}");
    again.load = Some(id.clone());
    again.env.push(("FAKE_ACP_NO_LOAD".into(), "1".into()));
    let e = Client::connect(again.clone(), Pick::new(None)).await.err().unwrap();
    assert_eq!(e.to_string(), "the agent cannot load or resume a session");

    // An agent that can only resume (dsh): the same session, nothing replayed.
    again.env.push(("FAKE_ACP_RESUME".into(), "1".into()));
    let mut c = Client::connect(again, Pick::new(None)).await.unwrap();
    assert_eq!(c.session_id, id);
    c.prompt_text("and the wren?").unwrap();
    assert_eq!(turn(&mut c).await.0, [text("You said: and the wren?")]);
    c.close().await;
    conform(&o.cwd);
}

#[tokio::test]
async fn superseded_prompt_steers_without_premature_turn_end() {
    let mut o = options("steer");
    o.env.push(("FAKE_ACP_STEER".into(), "1".into()));
    let mut c = Client::connect(o.clone(), Pick::new(None)).await.unwrap();
    assert!(c.supports_steer());

    c.prompt_text("!steertool").unwrap();
    let first = tokio::time::timeout(Duration::from_secs(10), c.recv()).await.unwrap();
    assert!(matches!(first, Some(Event::Update(Update::ToolCall(ref t))) if t.id == "call_s1"), "{first:?}");

    // Steering mid-turn answers the old prompt early: a boundary with its usage, and only the steered prompt emits TurnEnd.
    c.prompt_text("switch to tests").unwrap();
    let (before, end) = superseded(&mut c).await;
    assert_eq!(end, Ok("end_turn".into()));
    assert!(before.iter().any(|u| matches!(u, Update::Usage(v) if v["inputTokens"] == 120)), "{before:?}");
    let (ups, end) = turn(&mut c).await;
    assert_eq!(end, Ok("end_turn".into()));
    assert!(
        ups.iter().any(|u| matches!(u, Update::ToolCallUpdate(t) if t.id == "call_s1" && t.status == "completed")),
        "{ups:?}"
    );
    assert!(ups.contains(&text("Steered: switch to tests")), "{ups:?}");

    // Cancelling a steered turn ends cleanly with cancelled.
    c.prompt_text("!steertool").unwrap();
    let first = tokio::time::timeout(Duration::from_secs(10), c.recv()).await.unwrap();
    assert!(matches!(first, Some(Event::Update(Update::ToolCall(_)))), "{first:?}");
    c.prompt_text("!wait").unwrap();
    assert_eq!(superseded(&mut c).await.1, Ok("end_turn".into()));
    loop {
        match tokio::time::timeout(Duration::from_secs(10), c.recv()).await.unwrap() {
            Some(Event::Update(u)) if u == text("Working.") => break,
            Some(Event::Update(_)) => {}
            other => panic!("unexpected before Working.: {other:?}"),
        }
    }
    c.cancel().unwrap();
    assert_eq!(turn(&mut c).await.1, Ok("cancelled".into()));

    c.close().await;
    conform(&o.cwd);
}

#[tokio::test]
async fn missing_folder_and_missing_agent() {
    let mut o = options("missing");
    o.cwd = o.cwd.join("not-here");
    let e = Client::connect(o.clone(), Pick::new(None)).await.err().unwrap();
    assert!(matches!(e, Error::NoFolder(_)), "{e}");
    let mut o = options("missing2");
    o.program = "/nonexistent/agent".into();
    let e = Client::connect(o, Pick::new(None)).await.err().unwrap();
    assert!(matches!(e, Error::Spawn(_)), "{e}");
}

#[tokio::test]
async fn pool_multiplexes_concurrent_sessions_and_isolates_close() {
    let mut base = options("mux");
    base.env.push(("FAKE_ACP_MUX".into(), "1".into()));
    base.env.push(("FAKE_ACP_STEER".into(), "1".into()));
    let work = base.cwd.join("work");
    std::fs::create_dir_all(&work).unwrap();
    let work = work.canonicalize().unwrap();

    let mut opt_a = base.clone();
    opt_a.cwd = work.clone();
    opt_a.mcp_servers = vec![McpServer::Stdio {
        name: "alpha".into(),
        command: "/bin/true".into(),
        args: vec!["a".into()],
        env: vec![],
    }];
    let mut opt_b = base.clone();
    opt_b.cwd = work.clone();
    opt_b.mcp_servers = vec![McpServer::Stdio {
        name: "beta".into(),
        command: "/bin/true".into(),
        args: vec!["b".into()],
        env: vec![],
    }];

    // Simultaneous cold start in one folder spawns only one shared process.
    let pool = Pool::new().with_idle(None);
    let pick_a = Pick::new(Some("allow_once"));
    let pick_b = Pick::new(Some("reject_once"));
    let (res_a, res_b) = tokio::join!(pool.connect(opt_a, pick_a.clone()), pool.connect(opt_b, pick_b.clone()));
    let (mut a, mut b) = (res_a.unwrap(), res_b.unwrap());
    assert!(a.supports_close());
    assert_eq!(a.pid(), b.pid(), "both sessions share one OS process");
    assert_ne!(a.session_id, b.session_id);

    // The shared process runs in the sessions' folder, and each session keeps its own MCP servers.
    a.prompt_text("!pwd").unwrap();
    b.prompt_text("!pwd").unwrap();
    let ((ups_a, end_a), (ups_b, end_b)) = tokio::join!(turn(&mut a), turn(&mut b));
    assert_eq!((ups_a, end_a), (vec![text(&work.display().to_string())], Ok("end_turn".into())));
    assert_eq!((ups_b, end_b), (vec![text(&work.display().to_string())], Ok("end_turn".into())));

    a.prompt_text("!mcp").unwrap();
    b.prompt_text("!mcp").unwrap();
    let ((ups_a, _), (ups_b, _)) = tokio::join!(turn(&mut a), turn(&mut b));
    assert_eq!(said(ups_a)[0]["name"], "alpha");
    assert_eq!(said(ups_b)[0]["name"], "beta");

    // Interleaved permission requests route to each session's own handler without cross-talk.
    a.prompt_text("!tool echo a").unwrap();
    b.prompt_text("!tool echo b").unwrap();
    let ((ups_a, end_a), (ups_b, end_b)) = tokio::join!(turn(&mut a), turn(&mut b));
    assert_eq!(end_a, Ok("end_turn".into()));
    assert_eq!(end_b, Ok("end_turn".into()));
    assert!(ups_a.contains(&text("Ran it (allow-once).")), "{ups_a:?}");
    assert!(ups_b.contains(&text("Did not run it (reject-once).")), "{ups_b:?}");
    assert_eq!(pick_a.asked.lock().unwrap().len(), 1);
    assert_eq!(pick_b.asked.lock().unwrap().len(), 1);

    // Mid-turn steering on session A does not interfere with session B's concurrent turn.
    a.prompt_text("!steertool").unwrap();
    b.prompt_text("!chunks").unwrap();
    let first_a = tokio::time::timeout(Duration::from_secs(10), a.recv()).await.unwrap();
    assert!(matches!(first_a, Some(Event::Update(Update::ToolCall(ref t))) if t.id == "call_s1"), "{first_a:?}");
    a.prompt_text("focus a").unwrap();
    let steered_a = async {
        assert_eq!(superseded(&mut a).await.1, Ok("end_turn".into()));
        turn(&mut a).await
    };
    let ((ups_a, end_a), (ups_b, end_b)) = tokio::join!(steered_a, turn(&mut b));
    assert_eq!(end_a, Ok("end_turn".into()));
    assert!(ups_a.contains(&text("Steered: focus a")), "{ups_a:?}");
    assert_eq!(end_b, Ok("end_turn".into()));
    assert_eq!(ups_b, [text("one "), text("two "), text("three")]);

    // Closing session A sends session/close and leaves session B working on the same process.
    let pid = a.pid();
    a.close().await;
    b.prompt_text("still alive").unwrap();
    assert_eq!(turn(&mut b).await, (vec![text("You said: still alive")], Ok("end_turn".into())));
    assert_eq!(b.pid(), pid);

    b.close().await;
    pool.close_all().await;

    let log = std::fs::read_to_string(base.cwd.join("log.jsonl")).unwrap();
    let lines: Vec<Value> = log.lines().map(|l| serde_json::from_str(l).unwrap()).collect();
    let pids: std::collections::HashSet<i64> = lines.iter().filter_map(|l| l["pid"].as_i64()).collect();
    assert_eq!(pids.len(), 1, "only one process handled both sessions");
    let inits = lines.iter().filter(|l| l["dir"] == "in" && l["msg"]["method"] == "initialize").count();
    assert_eq!(inits, 1);
    let closes = lines.iter().filter(|l| l["dir"] == "in" && l["msg"]["method"] == "session/close").count();
    assert_eq!(closes, 2);
    conform(&base.cwd);
    let _ = std::fs::remove_dir_all(&base.cwd);
}

#[tokio::test]
async fn pool_keeps_one_process_per_folder() {
    let mut base = options("mux-dirs");
    base.env.push(("FAKE_ACP_MUX".into(), "1".into()));
    let (dir_a, dir_b) = (base.cwd.join("work-a"), base.cwd.join("work-b"));
    std::fs::create_dir_all(&dir_a).unwrap();
    std::fs::create_dir_all(&dir_b).unwrap();
    let (dir_a, dir_b) = (dir_a.canonicalize().unwrap(), dir_b.canonicalize().unwrap());
    let in_dir = |d: &PathBuf| Options { cwd: d.clone(), ..base.clone() };

    // Sessions in one folder share a process; a session in another folder gets its own, started there.
    let pool = Pool::new().with_idle(Some(Duration::from_millis(150)));
    let (a1, a2, b) = tokio::join!(
        pool.connect(in_dir(&dir_a), Pick::new(None)),
        pool.connect(in_dir(&dir_a), Pick::new(None)),
        pool.connect(in_dir(&dir_b), Pick::new(None)),
    );
    let (mut a1, mut a2, mut b) = (a1.unwrap(), a2.unwrap(), b.unwrap());
    assert_eq!(a1.pid(), a2.pid());
    assert_ne!(a1.pid(), b.pid(), "another folder never joins this process");
    a1.prompt_text("!pwd").unwrap();
    b.prompt_text("!pwd").unwrap();
    let ((ups_a, _), (ups_b, _)) = tokio::join!(turn(&mut a1), turn(&mut b));
    assert_eq!(ups_a, [text(&dir_a.display().to_string())]);
    assert_eq!(ups_b, [text(&dir_b.display().to_string())]);

    // Each folder's process idles out on its own: closing folder A's sessions leaves folder B's process running.
    let (pid_a, pid_b) = (a1.pid(), b.pid());
    a1.close().await;
    a2.close().await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    b.prompt_text("still here").unwrap();
    assert_eq!(turn(&mut b).await, (vec![text("You said: still here")], Ok("end_turn".into())));
    assert_eq!(b.pid(), pid_b);
    let mut a3 = pool.connect(in_dir(&dir_a), Pick::new(None)).await.unwrap();
    assert_ne!(a3.pid(), pid_a, "folder A's idle process exited");
    a3.close().await;
    b.close().await;
    pool.close_all().await;
    let _ = std::fs::remove_dir_all(&base.cwd);
}

#[tokio::test]
async fn pool_crash_notifies_all_sessions_and_respawns_cleanly() {
    let mut opts = options("mux-crash");
    opts.env.push(("FAKE_ACP_MUX".into(), "1".into()));

    let pool = Pool::new().with_idle(None);
    let mut a = pool.connect(opts.clone(), Pick::new(None)).await.unwrap();
    let mut b = pool.connect(opts.clone(), Pick::new(None)).await.unwrap();
    let mut idle = pool.connect(opts.clone(), Pick::new(None)).await.unwrap();
    let old_pid = a.pid().unwrap();
    assert_eq!(b.pid(), Some(old_pid));
    assert_eq!(idle.pid(), Some(old_pid));

    // Session B waits mid-turn; session A crashes the shared process.
    b.prompt_text("!wait").unwrap();
    let first = tokio::time::timeout(Duration::from_secs(10), b.recv()).await.unwrap();
    assert_eq!(first, Some(Event::Update(text("Working."))));
    a.prompt_text("!crash").unwrap();

    let (_, end_a) = turn(&mut a).await;
    let (_, end_b) = turn(&mut b).await;
    assert_eq!(end_a, Err("the agent exited".into()));
    assert_eq!(end_b, Err("the agent exited".into()));
    assert_eq!(tokio::time::timeout(Duration::from_secs(5), a.recv()).await.unwrap(), None);
    assert_eq!(tokio::time::timeout(Duration::from_secs(5), b.recv()).await.unwrap(), None);
    // An idle session sees EOF without a spurious TurnEnd.
    assert_eq!(tokio::time::timeout(Duration::from_secs(5), idle.recv()).await.unwrap(), None);

    // The dead process is evicted: the next connect spawns a fresh shared process.
    let mut fresh = pool.connect(opts.clone(), Pick::new(None)).await.unwrap();
    assert_ne!(fresh.pid(), Some(old_pid));
    fresh.prompt_text("after crash").unwrap();
    assert_eq!(turn(&mut fresh).await, (vec![text("You said: after crash")], Ok("end_turn".into())));
    fresh.close().await;
    pool.close_all().await;
    let _ = std::fs::remove_dir_all(&opts.cwd);
}

#[tokio::test]
async fn pool_closes_idle_daemon_and_keeps_non_mux_standalone() {
    // A multiplexing agent shuts down after its idle timeout once all sessions close.
    let mut mux = options("mux-idle");
    mux.env.push(("FAKE_ACP_MUX".into(), "1".into()));
    let pool = Pool::new().with_idle(Some(Duration::from_millis(150)));
    let mut c1 = pool.connect(mux.clone(), Pick::new(None)).await.unwrap();
    let pid1 = c1.pid().unwrap();
    c1.close().await;
    tokio::time::sleep(Duration::from_millis(400)).await;
    let mut c2 = pool.connect(mux.clone(), Pick::new(None)).await.unwrap();
    assert_ne!(c2.pid(), Some(pid1), "idle daemon closed and a fresh one started");
    c2.close().await;
    pool.close_all().await;
    let _ = std::fs::remove_dir_all(&mux.cwd);

    // An agent without sessionCapabilities.close stays one process per session.
    let solo = options("mux-solo");
    let pool = Pool::new();
    let mut s1 = pool.connect(solo.clone(), Pick::new(None)).await.unwrap();
    let mut s2 = pool.connect(solo.clone(), Pick::new(None)).await.unwrap();
    assert_ne!(s1.pid(), s2.pid());
    s1.close().await;
    s2.close().await;
    let _ = std::fs::remove_dir_all(&solo.cwd);
}
