//! Integration tests for GET /api/commands and server-driven slash commands in POST /api/send.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use seimei_core::auth::Auth;
use seimei_core::dispatcher;
use seimei_core::events::EventLog;
use seimei_core::plugins::Plugins;
use seimei_core::push::{Fcm, Push, WebPush};
use seimei_core::util::now;
use seimei_core::watches::NewRule;
use serde_json::{Map, Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

fn temp_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("seimei-cmdtest-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

async fn start_server_with(
    state: &Path,
    work: &Path,
    auth: Option<Arc<Auth>>,
) -> (Arc<seimei_server::App>, u16, tokio::task::JoinHandle<()>) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let events = Arc::new(EventLog::open(&state.join("events.jsonl")).unwrap());
    let push = Push::new(
        events.clone(),
        auth.clone(),
        Fcm::new(state.join("nofcm.json")),
        WebPush::new(state.join("vapid.pem"), "http://localhost"),
    );
    let plugins = Arc::new(Plugins::load(&toml::Table::new(), state, &[]));
    let disp: toml::Table =
        format!("model = \"opus\"\ncwd = \"{}\"\nname = \"seimei-test\"\n", work.display()).parse().unwrap();
    let app = Arc::new(
        seimei_server::App::new(seimei_server::Setup {
            events,
            auth,
            origins: HashSet::from([format!("http://localhost:{port}")]),
            web: Some(state.join("noweb")),
            state: state.into(),
            push,
            dispatcher: dispatcher::Config::new(&disp, "default", "test machine", true),
            shikigami: "default".into(),
            terminal: String::new(),
            plugins,
            asr: None,
            voice: seimei_core::voice::Config::from_toml(None),
            theme: seimei_core::theme::Config::default(),
        })
        .unwrap(),
    );
    let handle = tokio::spawn({
        let app = app.clone();
        async move {
            let _ = axum::serve(listener, seimei_server::router(app)).await;
        }
    });
    (app, port, handle)
}

async fn start_server(state: &Path, work: &Path) -> (Arc<seimei_server::App>, u16, tokio::task::JoinHandle<()>) {
    start_server_with(state, work, None).await
}

async fn http_raw(port: u16, method: &str, path: &str, cookie: Option<&str>, body: Option<&Value>) -> (u16, String) {
    let mut stream = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
    let payload = body.map(|b| b.to_string()).unwrap_or_default();
    let mut req = format!("{method} {path} HTTP/1.1\r\nHost: localhost:{port}\r\nConnection: close\r\n");
    if let Some(c) = cookie {
        req += &format!("Cookie: {c}\r\n");
    }
    if body.is_some() {
        req += &format!(
            "Origin: http://localhost:{port}\r\nContent-Type: application/json\r\nContent-Length: {}\r\n",
            payload.len()
        );
    }
    req += "\r\n";
    req += &payload;
    stream.write_all(req.as_bytes()).await.unwrap();
    let mut raw = Vec::new();
    stream.read_to_end(&mut raw).await.unwrap();
    let text = String::from_utf8_lossy(&raw);
    let (head, body_str) = text.split_once("\r\n\r\n").expect("http response");
    let status: u16 = head.lines().next().unwrap().split_whitespace().nth(1).unwrap().parse().unwrap();
    let decoded = if head.to_ascii_lowercase().contains("transfer-encoding: chunked") {
        decode_chunked(body_str)
    } else {
        body_str.to_string()
    };
    (status, decoded)
}

async fn http_json(port: u16, method: &str, path: &str, body: Option<&Value>) -> (u16, Value) {
    let (status, decoded) = http_raw(port, method, path, None, body).await;
    let val: Value = serde_json::from_str(&decoded).unwrap_or_else(|e| panic!("bad json ({status}): {e}: {decoded}"));
    (status, val)
}

fn decode_chunked(s: &str) -> String {
    let mut out = String::new();
    let mut rest = s;
    while let Some((len_hex, after)) = rest.split_once("\r\n") {
        let n = usize::from_str_radix(len_hex.trim(), 16).unwrap_or(0);
        if n == 0 {
            break;
        }
        out.push_str(&after[..n]);
        rest = &after[n + 2..];
    }
    out
}

async fn send_cmd(port: u16, text: &str, cid: &str) -> Value {
    let (status, val) = http_json(port, "POST", "/api/send", Some(&json!({"text": text, "cid": cid}))).await;
    assert_eq!(status, 200, "{val}");
    val
}

#[test]
fn parse_matches_only_known_commands() {
    assert_eq!(seimei_server::commands::parse("/compact"), Some(("compact", "")));
    assert_eq!(seimei_server::commands::parse("  /HELP  "), Some(("help", "")));
    assert_eq!(seimei_server::commands::parse("/Task   Buy milk "), Some(("task", "Buy milk")));
    assert_eq!(seimei_server::commands::parse("/stop worker-1"), Some(("stop", "worker-1")));
    assert_eq!(seimei_server::commands::parse("/var/log/app"), None);
    assert_eq!(seimei_server::commands::parse("/unknown foo"), None);
    assert_eq!(seimei_server::commands::parse("/"), None);
    assert_eq!(seimei_server::commands::parse("plain text"), None);
}

#[tokio::test]
async fn commands_endpoint_and_bootstrap_list_all_commands() {
    let base = temp_dir("list");
    let (state, work) = (base.join("state"), base.join("work"));
    std::fs::create_dir_all(&state).unwrap();
    std::fs::create_dir_all(&work).unwrap();
    let (_app, port, handle) = start_server(&state, &work).await;

    let (status, cmds) = http_json(port, "GET", "/api/commands", None).await;
    assert_eq!(status, 200);
    let arr = cmds.as_array().expect("commands array");
    let names: Vec<&str> = arr.iter().filter_map(|c| c["name"].as_str()).collect();
    assert_eq!(names, vec!["compact", "stop", "model", "task", "thread", "usage", "workers", "watches", "help"]);
    for c in arr {
        assert!(c["name"].is_string());
        assert!(c["args"].is_string());
        assert!(!c["summary"].as_str().unwrap_or("").is_empty());
    }

    // Initial history bootstrap includes commands; paged `?before=` requests omit it.
    let (hstatus, hist) = http_json(port, "GET", "/api/history?limit=0", None).await;
    assert_eq!(hstatus, 200);
    assert_eq!(hist["commands"], cmds);

    let (pstatus, paged) = http_json(port, "GET", "/api/history?before=10&limit=5", None).await;
    assert_eq!(pstatus, 200);
    assert!(paged.get("commands").is_none(), "paged history should not repeat commands");

    handle.abort();
    let _ = std::fs::remove_dir_all(&base);
}

#[tokio::test]
async fn commands_endpoint_and_send_require_auth() {
    let base = temp_dir("auth");
    let (state, work) = (base.join("state"), base.join("work"));
    std::fs::create_dir_all(&state).unwrap();
    std::fs::create_dir_all(&work).unwrap();
    let auth = Arc::new(Auth::new(&state, "http://localhost"));
    let token = auth.new_session("password", "test", None);
    let cookie = auth.set_cookie(&token).split(';').next().unwrap().to_string();
    let (_app, port, handle) = start_server_with(&state, &work, Some(auth)).await;

    // Unauthenticated callers are rejected with 401.
    let (s_unauth, _) = http_raw(port, "GET", "/api/commands", None, None).await;
    assert_eq!(s_unauth, 401);
    let (s_send_unauth, _) =
        http_raw(port, "POST", "/api/send", None, Some(&json!({"text": "/help", "cid": "c-unauth"}))).await;
    assert_eq!(s_send_unauth, 401);

    // Authenticated browser session receives the command list and can execute commands.
    let (s_auth, body) = http_raw(port, "GET", "/api/commands", Some(&cookie), None).await;
    assert_eq!(s_auth, 200, "{body}");
    let cmds: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(cmds.as_array().unwrap().len(), 9);

    let (s_cmd, cmd_body) =
        http_raw(port, "POST", "/api/send", Some(&cookie), Some(&json!({"text": "/help", "cid": "c-auth"}))).await;
    assert_eq!(s_cmd, 200, "{cmd_body}");
    let cmd_json: Value = serde_json::from_str(&cmd_body).unwrap();
    assert_eq!(cmd_json["mode"], "command");
    assert_eq!(cmd_json["command"], "help");

    handle.abort();
    let _ = std::fs::remove_dir_all(&base);
}

#[tokio::test]
async fn slash_commands_deduplicate_cid_retries_and_survive_restart() {
    let base = temp_dir("dedup");
    let (state, work) = (base.join("state"), base.join("work"));
    std::fs::create_dir_all(&state).unwrap();
    std::fs::create_dir_all(&work).unwrap();
    let (app, port, handle) = start_server(&state, &work).await;

    // First send creates task #1.
    let first = send_cmd(port, "/task Dedup cellular retry", "c-task-retry").await;
    assert_eq!(first["mode"], "command");
    assert_eq!(first["command"], "task");
    assert!(first.get("duplicate").is_none());
    assert_eq!(app.board.lock().unwrap().tasks().len(), 1);

    // Retrying with the exact same cid must NOT add a second task or duplicate events.
    let retry = send_cmd(port, "/task Dedup cellular retry", "c-task-retry").await;
    assert_eq!(retry["mode"], "command");
    assert_eq!(retry["command"], "task");
    assert_eq!(retry["duplicate"], true);
    assert_eq!(retry["id"], first["id"]);
    assert_eq!(retry["reply"]["text"], first["reply"]["text"]);
    assert_eq!(app.board.lock().unwrap().tasks().len(), 1);
    assert_eq!(app.events.after(0).iter().filter(|e| e["type"] == "user").count(), 1);
    assert_eq!(app.events.after(0).iter().filter(|e| e["type"] == "assistant").count(), 1);

    // Restart server on the same state directory: hydrated recent_cids must still deduplicate.
    handle.abort();
    let (app2, port2, handle2) = start_server(&state, &work).await;
    let after_restart = send_cmd(port2, "/task Dedup cellular retry", "c-task-retry").await;
    assert_eq!(after_restart["duplicate"], true);
    assert_eq!(after_restart["id"], first["id"]);
    assert_eq!(app2.board.lock().unwrap().tasks().len(), 1);

    handle2.abort();
    let _ = std::fs::remove_dir_all(&base);
}

#[tokio::test]
async fn slash_commands_fail_closed_on_event_log_write_error() {
    let base = temp_dir("failclosed");
    let (state, work) = (base.join("state"), base.join("work"));
    std::fs::create_dir_all(&state).unwrap();
    std::fs::create_dir_all(&work).unwrap();
    let (app, port, handle) = start_server(&state, &work).await;

    // Make events.jsonl fail to open for append.
    let log_path = state.join("events.jsonl");
    app.events.set_cache(0);
    let _ = std::fs::remove_file(&log_path);
    std::fs::create_dir(&log_path).unwrap();

    // Command fails closed with 500 and must NOT execute side effects or poison cid.
    let (status, body) =
        http_raw(port, "POST", "/api/send", None, Some(&json!({"text": "/task Must not run", "cid": "c-fail"}))).await;
    assert_eq!(status, 500, "{body}");
    assert!(app.board.lock().unwrap().tasks().is_empty(), "side effect ran despite failed append");

    // Once disk recovers, retrying with the same cid succeeds cleanly.
    std::fs::remove_dir(&log_path).unwrap();
    let ok_res = send_cmd(port, "/task Must not run", "c-fail").await;
    assert_eq!(ok_res["mode"], "command");
    assert!(ok_res.get("duplicate").is_none());
    assert_eq!(app.board.lock().unwrap().tasks().len(), 1);

    handle.abort();
    let _ = std::fs::remove_dir_all(&base);
}

#[tokio::test]
async fn slash_commands_execute_inline_and_unknown_paths_pass_through() {
    let base = temp_dir("exec");
    let (state, work) = (base.join("state"), base.join("work"));
    std::fs::create_dir_all(&state).unwrap();
    std::fs::create_dir_all(&work).unwrap();

    // Seed one recent shikigami record so /workers and /stop have a target to inspect.
    let seeded_worker = json!([{
        "id": "w1234567",
        "name": "builder",
        "task": "Verify slash command worker listing",
        "cwd": work.display().to_string(),
        "model": "sonnet",
        "effort": "high",
        "state": "done",
        "created": now() - 60.0,
        "updated": now() - 10.0,
    }]);
    std::fs::write(state.join("workers.json"), seeded_worker.to_string()).unwrap();

    let (app, port, handle) = start_server(&state, &work).await;

    // 1. /help
    let r = send_cmd(port, "/help", "c-help").await;
    assert_eq!(r["mode"], "command");
    assert_eq!(r["command"], "help");
    assert_eq!(r["event"]["cid"], "c-help");
    assert_eq!(r["reply"]["type"], "assistant");
    assert_eq!(r["reply"]["command"], "help");
    assert_eq!(r["reply"]["re"], r["id"]);
    let help_text = r["reply"]["text"].as_str().unwrap();
    for name in ["compact", "stop", "model", "task", "thread", "usage", "workers", "watches", "help"] {
        assert!(help_text.contains(&format!("/{name}")), "missing /{name} in {help_text}");
    }

    // 2. /task (usage + add without waking the dispatcher)
    let r_empty = send_cmd(port, "/task", "c-task-empty").await;
    assert!(r_empty["reply"]["text"].as_str().unwrap().contains("Usage: `/task <title>`"));
    assert!(app.board.lock().unwrap().tasks().is_empty());

    let r_add = send_cmd(port, "/task Ship slash commands", "c-task-add").await;
    assert_eq!(r_add["mode"], "command");
    let task_reply = r_add["reply"]["text"].as_str().unwrap();
    assert!(task_reply.contains("#1") && task_reply.contains("Ship slash commands"), "{task_reply}");
    {
        let board = app.board.lock().unwrap();
        assert_eq!(board.tasks().len(), 1);
        assert_eq!(board.tasks()[0].title, "Ship slash commands");
        assert_eq!(board.tasks()[0].state, "open");
    }

    // 3. /model (readout, switch model, switch model+effort+mode, invalid choice)
    let r_model = send_cmd(port, "/model", "c-model-show").await;
    let mtxt = r_model["reply"]["text"].as_str().unwrap();
    assert!(
        mtxt.contains("`opus`") && mtxt.contains("`sonnet`") && mtxt.contains("`high`") && mtxt.contains("`default`"),
        "{mtxt}"
    );

    let r_sw = send_cmd(port, "/model sonnet", "c-model-sw").await;
    assert!(r_sw["reply"]["text"].as_str().unwrap().contains("`sonnet`"));
    assert_eq!(app.dispatcher.current_model().0, "sonnet");

    let r_sw2 = send_cmd(port, "/model opus high mode=acceptEdits", "c-model-sw2").await;
    let sw2 = r_sw2["reply"]["text"].as_str().unwrap();
    assert!(sw2.contains("`opus`") && sw2.contains("`high`") && sw2.contains("`acceptEdits`"), "{sw2}");
    assert_eq!(app.dispatcher.current_model(), ("opus".into(), Some("high".into())));
    assert_eq!(app.dispatcher.current_mode(), "acceptEdits");

    let r_bad = send_cmd(port, "/model nonexistent", "c-model-bad").await;
    assert!(r_bad["reply"]["text"].as_str().unwrap().contains("Unknown model or effort"));

    let r_bad_mode = send_cmd(port, "/model mode=invalid", "c-model-badmode").await;
    assert!(r_bad_mode["reply"]["text"].as_str().unwrap().contains("Unknown mode"));

    // 4. /usage (with quota windows + recorded in-memory turn)
    let mut windows = Map::new();
    windows.insert("five_hour".into(), json!({"utilization": 0.42, "resets_at": now() + 7200.0}));
    windows.insert("seven_day".into(), json!({"utilization": 0.15, "resets_at": now() + 86400.0}));
    app.usage.set_windows("test-harness", windows, "allowed", "test");
    app.usage.turn(
        "seimei",
        "test-harness",
        "sess-1",
        Some(&json!({"opus": {
            "inputTokens": 2000,
            "outputTokens": 500,
            "cacheReadInputTokens": 8000,
            "cacheCreationInputTokens": 0
        }})),
        true,
    );
    let r_usage = send_cmd(port, "/usage", "c-usage").await;
    let utxt = r_usage["reply"]["text"].as_str().unwrap();
    assert!(utxt.contains("42%") && utxt.contains("15%"), "{utxt}");
    assert!(utxt.contains("10.0k in") && utxt.contains("80.0% cache hit") && utxt.contains("500 out"), "{utxt}");

    // 5. /workers
    let r_workers = send_cmd(port, "/workers", "c-workers").await;
    let wtxt = r_workers["reply"]["text"].as_str().unwrap();
    assert!(wtxt.contains("builder") && wtxt.contains("w1234567") && wtxt.contains("done"), "{wtxt}");

    // 6. /watches (empty, then with a rule)
    let r_w0 = send_cmd(port, "/watches", "c-watches-0").await;
    assert!(r_w0["reply"]["text"].as_str().unwrap().contains("No active watch rules"));

    let rule = NewRule {
        trigger: "time".into(),
        target: "in 1h".into(),
        title: "Check deploy".into(),
        level: "normal".into(),
        hours: 24.0,
        note: "Check deploy health".into(),
        every: "1h".into(),
        ..Default::default()
    };
    app.watches.add(rule).unwrap();
    let r_w1 = send_cmd(port, "/watches", "c-watches-1").await;
    let watch_txt = r_w1["reply"]["text"].as_str().unwrap();
    assert!(watch_txt.contains("Check deploy health") && watch_txt.contains("every 1h"), "{watch_txt}");

    // 7. /stop (dispatcher idle, unknown worker, already-done worker)
    let r_stop0 = send_cmd(port, "/stop", "c-stop-0").await;
    assert!(r_stop0["reply"]["text"].as_str().unwrap().contains("idle"));

    let r_stop_missing = send_cmd(port, "/stop ghost", "c-stop-ghost").await;
    assert!(r_stop_missing["reply"]["text"].as_str().unwrap().contains("No shikigami named `ghost`"));

    let r_stop_done = send_cmd(port, "/stop builder", "c-stop-builder").await;
    assert!(r_stop_done["reply"]["text"].as_str().unwrap().contains("already **done**"));

    // 8. /compact (reports cleanly when dispatcher is not connected)
    let r_compact = send_cmd(port, "/compact", "c-compact").await;
    assert_eq!(r_compact["command"], "compact");
    assert!(r_compact["reply"]["text"].as_str().unwrap().contains("not connected"));

    // 9. /thread (empty arg returns usage)
    let r_thread0 = send_cmd(port, "/thread", "c-thread-0").await;
    assert!(r_thread0["reply"]["text"].as_str().unwrap().contains("Usage: `/thread <topic>`"));

    // 10. Non-command paths like /var/log/app and unknown /foo pass through to dispatcher normally.
    let r_path = send_cmd(port, "/var/log/app", "c-path").await;
    assert_eq!(r_path["ok"], true);
    assert!(r_path.get("mode").is_none());
    assert!(r_path.get("reply").is_none());
    assert!(app.events.after(0).iter().any(|e| e["cid"] == "c-path" && e["text"] == "/var/log/app"));

    let r_unknown = send_cmd(port, "/unknown foo bar", "c-unknown").await;
    assert_eq!(r_unknown["ok"], true);
    assert!(r_unknown.get("mode").is_none());
    assert!(r_unknown.get("reply").is_none());
    assert!(app.events.after(0).iter().any(|e| e["cid"] == "c-unknown" && e["text"] == "/unknown foo bar"));

    handle.abort();
    let _ = std::fs::remove_dir_all(&base);
}
