//! End-to-end contract tests for `seimei`: dispatcher, ACP rollover/handoff, peers, orchestration tools, threads, secrets, stdio plugins, CLI, and uploads.

use std::collections::{BTreeMap, HashSet};
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::time::Duration;

use seimei::BUILTINS;
use seimei_core::dispatcher;
use seimei_core::events::EventLog;
use seimei_core::plugins::Plugins;
use seimei_core::push::{Fcm, Push, WebPush};
use seimei_core::workers::{Agent, Summon};
use seimei_server::{App, Setup, router};
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, TcpStream};

static ENV_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")
}
fn bin() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_seimei"))
}

async fn until(secs: u64, mut f: impl FnMut() -> bool) -> bool {
    for _ in 0..(secs * 20) {
        if f() {
            return true;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    false
}

fn after(app: &App, from: i64) -> Vec<Value> {
    app.events.after(from).iter().map(|e| (**e).clone()).collect()
}

async fn turn(app: &App, text: &str) -> Vec<Value> {
    let from = app.events.last_id();
    app.dispatcher.send(text, &[], vec![], &[], None, None);
    let done = |evs: &[Value]| evs.iter().any(|e| e["type"] == "assistant" || e["type"] == "system");
    assert!(until(20, || done(&after(app, from)) && !app.dispatcher.busy()).await, "{text}: {:?}", after(app, from));
    after(app, from)
}

async fn call_tool(app: &App, name: &str, args: Value) -> (String, bool) {
    let msg = json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": {"name": name, "arguments": args}});
    let res = (app.pool.plugins.seimei.get().unwrap())(msg).await.unwrap();
    (res["result"]["content"][0]["text"].as_str().unwrap_or("").into(), res["result"]["isError"] == true)
}

async fn http_req(addr: SocketAddr, method: &str, uri: &str, ctype: Option<&str>, body: &[u8]) -> (u16, Vec<u8>) {
    let mut s = TcpStream::connect(addr).await.unwrap();
    let mut req = format!(
        "{method} {uri} HTTP/1.1\r\nHost: localhost\r\nOrigin: http://localhost:8417\r\nConnection: close\r\nContent-Length: {}\r\n",
        body.len()
    );
    if let Some(ct) = ctype {
        req.push_str(&format!("Content-Type: {ct}\r\n"));
    }
    req.push_str("\r\n");
    s.write_all(req.as_bytes()).await.unwrap();
    if !body.is_empty() {
        s.write_all(body).await.unwrap();
    }
    let mut raw = Vec::new();
    s.read_to_end(&mut raw).await.unwrap();
    let split = raw.windows(4).position(|w| w == b"\r\n\r\n").unwrap();
    let status: u16 = String::from_utf8_lossy(&raw[..split]).split_whitespace().nth(1).unwrap().parse().unwrap();
    (status, raw[split + 4..].to_vec())
}

fn make_app(state: &Path, disp_toml: &str, agents: BTreeMap<String, Agent>) -> Arc<App> {
    std::fs::create_dir_all(state).unwrap();
    let events = Arc::new(EventLog::open(&state.join("events.jsonl")).unwrap());
    let push =
        Push::new(events.clone(), None, Fcm::new(state.join("fcm.json")), WebPush::new(state.join("vapid.pem"), "x"));
    let tbl: toml::Table = disp_toml.parse().unwrap();
    let cfg = dispatcher::Config::new(&tbl, "bypassPermissions", "test box", false);
    let plugins = Arc::new(Plugins::load_at(&Default::default(), state, &bin().display().to_string(), &BUILTINS));
    let app = Arc::new(
        App::new(Setup {
            events,
            auth: None,
            origins: HashSet::from(["http://localhost:8417".into()]),
            web: None,
            state: state.to_path_buf(),
            push,
            dispatcher: cfg,
            shikigami: "bypassPermissions".into(),
            terminal: "kitty".into(),
            plugins,
            asr: None,
            voice: Default::default(),
            theme: Default::default(),
        })
        .unwrap(),
    );
    let _ = app.pool.agents.set(agents);
    app
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn dispatcher_cli_orchestration_threads_worktrees_and_secrets() {
    let _env_guard = ENV_LOCK.lock().await;
    let base = std::env::temp_dir().join(format!("seimei-e2e-cli-{}", seimei_core::util::uuid4()));
    let (state, work, ccfg) = (base.join("state"), base.join("work"), base.join("claude-cfg"));
    for d in [&state, &work, &ccfg] {
        std::fs::create_dir_all(d).unwrap();
    }
    let fake = root().join("tests/fakes/claude.py");
    unsafe {
        std::env::set_var("SEIMEI_CLAUDE", &fake);
        std::env::set_var("FAKE_LOG", base.join("claude.log"));
        std::env::set_var("CLAUDE_CONFIG_DIR", &ccfg);
    }
    let app = make_app(&state, "", BTreeMap::new());
    let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = l.local_addr().unwrap();
    let r = router(app.clone());
    let srv = tokio::spawn(async move { axum::serve(l, r).await.unwrap() });
    let task = tokio::spawn(app.dispatcher.clone().run());
    assert!(until(20, || app.dispatcher.state()["connected"] == true).await);

    let evs = turn(&app, "hello e2e").await;
    assert!(evs.iter().any(|e| e["type"] == "assistant" && e["text"].as_str().unwrap_or("").contains("hello e2e")));
    let from = app.events.last_id();
    app.dispatcher.send("!slow", &[], vec![], &[], None, None);
    assert!(until(10, || app.dispatcher.busy()).await);
    tokio::time::sleep(Duration::from_millis(300)).await;
    app.dispatcher.interrupt();
    assert!(until(15, || !app.dispatcher.busy()).await);
    assert!(after(&app, from).iter().any(|e| e["type"] == "system" && e["text"] == "Stopped"));

    let (out, err) = call_tool(&app, "threads", json!({"action": "start", "text": "check docs"})).await;
    assert!(!err && out.starts_with("Started the side thread"), "{out}");
    let (list, _) = call_tool(&app, "threads", json!({"action": "list"})).await;
    assert!(!list.is_empty());

    let repo = work.join("repo");
    std::fs::create_dir_all(&repo).unwrap();
    for args in [&["init", "-q"][..], &["config", "user.email", "t@t"], &["config", "user.name", "t"]] {
        assert!(Command::new("git").current_dir(&repo).args(args).status().unwrap().success());
    }
    std::fs::write(repo.join("f.txt"), "hi\n").unwrap();
    for args in [&["add", "."][..], &["commit", "-qm", "init"]] {
        assert!(Command::new("git").current_dir(&repo).args(args).status().unwrap().success());
    }
    let (s, err) = call_tool(
        &app,
        "summon",
        json!({"name": "builder", "task": "!long", "cwd": repo, "model": "sonnet", "effort": "low", "context": "256k", "worktree": "feat/e2e"}),
    )
    .await;
    assert!(!err && s.contains("in its own worktree on branch feat/e2e"), "{s}");
    let w = app.pool.find("builder").unwrap();
    let wc = w.clone();
    assert!(until(20, || wc.state() == "done").await);
    let (pk, err) = call_tool(&app, "peek", json!({"worker": "builder", "full": true})).await;
    assert!(!err && pk.contains("Its last message, in full:\n"), "{pk}");
    let (wa, err) = call_tool(
        &app,
        "watch",
        json!({"action": "add", "trigger": "shikigami_all_done", "target": "builder", "note": "done"}),
    )
    .await;
    assert!(!err && wa.ends_with("they have all ended already, so it fired now."), "{wa}");
    let (ar, err) =
        call_tool(&app, "archive", json!({"worker": "builder", "remove_worktree": true, "force": true})).await;
    assert!(!err && ar.starts_with("Archived builder."), "{ar}");

    let sec_from = app.events.last_id();
    let sec_call = tokio::spawn({
        let a = app.clone();
        async move { call_tool(&a, "secret", json!({"name": "api_key", "label": "API key", "reason": "testing"})).await }
    });
    assert!(until(10, || after(&app, sec_from).iter().any(|e| e["type"] == "approval")).await);
    let aid = after(&app, sec_from).into_iter().find(|e| e["type"] == "approval").unwrap()["aid"]
        .as_str()
        .unwrap()
        .to_string();
    let (st, _) = http_req(
        addr,
        "POST",
        &format!("/api/approvals/{aid}/secret"),
        Some("application/json"),
        json!({"value": "s3cr3t-val"}).to_string().as_bytes(),
    )
    .await;
    assert_eq!(st, 200);
    let (sec_out, err) = sec_call.await.unwrap();
    assert!(!err && !sec_out.contains("s3cr3t-val"), "{sec_out}");
    let sec_file = state.join("secrets/api_key");
    assert_eq!(std::fs::read_to_string(&sec_file).unwrap(), "s3cr3t-val");
    assert!(call_tool(&app, "send_file", json!({"path": sec_file})).await.1);

    app.dispatcher.close().await;
    app.pool.close_all().await;
    task.abort();
    srv.abort();
    let _ = std::fs::remove_dir_all(&base);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn acp_dispatcher_rollover_handoff_and_peer_messaging() {
    let base = std::env::temp_dir().join(format!("seimei-e2e-acp-{}", seimei_core::util::uuid4()));
    let (state, work, fake) = (base.join("state"), base.join("work"), base.join("fake"));
    for d in [&state, &work, &fake] {
        std::fs::create_dir_all(d).unwrap();
    }
    let peer_agent = Agent {
        command: "python3".into(),
        args: vec![root().join("tests/fakes/acp.py").display().to_string()],
        env: vec![
            ("FAKE_ACP_DIR".into(), fake.display().to_string()),
            ("FAKE_ACP_LOG".into(), fake.join("log.jsonl").display().to_string()),
        ],
        ..Default::default()
    };
    let mut disp_agent = peer_agent.clone();
    disp_agent.env.push(("FAKE_ACP_NO_LOAD".into(), "1".into()));
    let app = make_app(&state, "harness = \"fake\"\n", BTreeMap::from([("fake".into(), disp_agent)]));
    let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = l.local_addr().unwrap().port();
    app.pool.plugins.set_http_base(format!("http://127.0.0.1:{port}"));
    let r = router(app.clone());
    let srv = tokio::spawn(async move { axum::serve(l, r).await.unwrap() });
    let dt = tokio::spawn(app.dispatcher.clone().run());
    assert!(until(20, || app.dispatcher.state()["connected"] == true).await);

    let evs = turn(&app, "!thinksteps").await;
    assert!(evs.iter().any(|e| e["type"] == "tool" && e["name"] == "Bash"));
    assert!(evs.iter().any(|e| e["type"] == "assistant" && e["text"] == "All set."));
    let h_from = app.events.last_id();
    app.dispatcher.handoff().await;
    assert!(after(&app, h_from).iter().any(|e| e["handoff"] == "start" && e["lane"] == "t"));

    let p_state = base.join("peer-state");
    let p_app = make_app(&p_state, "", BTreeMap::from([("fake".into(), peer_agent)]));
    let pl_l = TcpListener::bind("127.0.0.1:0").await.unwrap();
    p_app.pool.plugins.set_http_base(format!("http://127.0.0.1:{}", pl_l.local_addr().unwrap().port()));
    let sock_task = p_app
        .pool
        .plugins
        .bind_socket()
        .map(|sock| tokio::spawn(p_app.pool.plugins.clone().listen_on(sock, p_app.approvals.clone())));
    let pl_r = router(p_app.clone());
    let pl_srv = tokio::spawn(async move { axum::serve(pl_l, pl_r).await.unwrap() });

    let wa = p_app
        .pool
        .summon(Summon {
            name: "builder".into(),
            task: "ready".into(),
            cwd: work.display().to_string(),
            context: "256k".into(),
            harness: Some("fake".into()),
            max_peer_turns: Some(1),
            ..Default::default()
        })
        .await
        .unwrap();
    let wac = wa.clone();
    assert!(until(15, || wac.state() == "done").await);
    let wb = p_app
        .pool
        .summon(Summon {
            name: "gate".into(),
            task: "ready".into(),
            cwd: work.display().to_string(),
            context: "256k".into(),
            harness: Some("fake".into()),
            can_message: vec!["builder".into()],
            max_peer_turns: Some(1),
            ..Default::default()
        })
        .await
        .unwrap();
    let wbc = wb.clone();
    assert!(until(15, || wbc.state() == "done").await);
    wb.send("!call shikigami message_peer {\"worker\": \"builder\", \"text\": \"hop1\"}", None, vec![]).await.unwrap();
    assert!(
        until(15, || {
            wa.log.after(0).iter().any(|e| e["type"] == "user" && e["from_worker"] == wb.id && e["peer_hop"] == 1)
                && wbc.state() == "done"
                && wac.state() == "done"
        })
        .await,
        "wb={:?} wa={:?}",
        wb.log.after(0),
        wa.log.after(0)
    );
    wb.send("!call shikigami message_peer {\"worker\": \"builder\", \"text\": \"hop2\"}", None, vec![]).await.unwrap();
    assert!(
        until(15, || {
            wb.log
                .after(0)
                .iter()
                .any(|e| e["type"] == "assistant" && e["text"].as_str().unwrap_or("").contains("max_peer_turns"))
        })
        .await
    );

    p_app.pool.close_all().await;
    app.dispatcher.close().await;
    app.pool.close_all().await;
    if let Some(st) = sock_task {
        st.abort();
    }
    dt.abort();
    srv.abort();
    pl_srv.abort();
    let _ = std::fs::remove_dir_all(&base);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn stdio_plugin_cli_and_uploads_smoke() {
    let out = Command::new(bin()).arg("version").output().unwrap();
    assert!(out.status.success() && String::from_utf8_lossy(&out.stdout).starts_with("seimei "));
    let out = Command::new(bin()).arg("--help").output().unwrap();
    assert!(out.status.success() && String::from_utf8_lossy(&out.stdout).contains("worktrees"));

    let dir = std::env::temp_dir().join(format!("seimei-e2e-pl-{}", seimei_core::util::uuid4()));
    std::fs::create_dir_all(&dir).unwrap();
    let mut child = tokio::process::Command::new(bin())
        .args(["plugin", "music"])
        .env("SEIMEI_STATE", &dir)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let mut stdin = child.stdin.take().unwrap();
    let mut lines = BufReader::new(child.stdout.take().unwrap()).lines();
    let init = json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {"protocolVersion": "2025-06-18"}});
    stdin.write_all(format!("{init}\n").as_bytes()).await.unwrap();
    let line = tokio::time::timeout(Duration::from_secs(5), lines.next_line()).await.unwrap().unwrap().unwrap();
    let resp: Value = serde_json::from_str(&line).unwrap();
    assert_eq!(resp["result"]["serverInfo"]["name"], "music");
    drop(stdin);
    let _ = child.wait().await;

    let app = make_app(&dir, "", BTreeMap::new());
    let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = l.local_addr().unwrap();
    let r = router(app.clone());
    let srv = tokio::spawn(async move { axum::serve(l, r).await.unwrap() });
    let (st, raw) =
        http_req(addr, "POST", "/api/upload?name=hello.txt", Some("application/octet-stream"), b"hello upload").await;
    assert_eq!(st, 200);
    let v: Value = serde_json::from_slice(&raw).unwrap();
    let (st2, dl) = http_req(addr, "GET", &format!("/api/uploads/{}", v["id"].as_str().unwrap()), None, &[]).await;
    assert_eq!((st2, &dl[..]), (200, b"hello upload".as_slice()));
    srv.abort();
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn workspaces_scoping_batched_summon_and_cohort_arrival() {
    let _env_guard = ENV_LOCK.lock().await;
    let base = std::env::temp_dir().join(format!("seimei-e2e-ws-cohort-{}", seimei_core::util::uuid4()));
    let (state, work, ccfg) = (base.join("state"), base.join("work"), base.join("claude-cfg"));
    for d in [&state, &work, &ccfg] {
        std::fs::create_dir_all(d).unwrap();
    }
    let fake = root().join("tests/fakes/claude.py");
    unsafe {
        std::env::set_var("SEIMEI_CLAUDE", &fake);
        std::env::set_var("SEIMEI_BATCH", "0.05");
        std::env::set_var("CLAUDE_CONFIG_DIR", &ccfg);
    }
    let app = make_app(&state, "", BTreeMap::new());
    let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = l.local_addr().unwrap();
    let r = router(app.clone());
    let srv = tokio::spawn(async move { axum::serve(l, r).await.unwrap() });
    let dt = tokio::spawn(app.dispatcher.clone().run());
    assert!(until(20, || app.dispatcher.state()["connected"] == true).await);

    // 1. Fork main chat into a workspace and verify snapshot + 0..N shikigami scoping.
    let _ = turn(&app, "main chat context seed").await;
    let (fork_out, err) = call_tool(&app, "threads", json!({"action": "fork", "title": "Research WS"})).await;
    assert!(!err && fork_out.contains("Forked workspace \"Research WS\""), "{fork_out}");
    let ws = app.pool.thread("Research WS").unwrap();
    assert_eq!(app.pool.workspace_workers(&ws.id).len(), 0);

    // Summon a batched cohort of 2 workers scoped to the workspace (arrival: cohort).
    let main_before_ws = app.events.last_id();
    let (ws_batch_out, err) = call_tool(
        &app,
        "summon",
        json!({
            "workspace": ws.id,
            "cohort": "ws-alpha",
            "wait_all": true,
            "cwd": work,
            "model": "sonnet",
            "effort": "low",
            "context": "256k",
            "batch": [
                {"name": "ws-a", "task": "!fast check alpha"},
                {"name": "ws-b", "task": "!fast check beta"}
            ]
        }),
    )
    .await;
    assert!(
        !err && ws_batch_out.contains("Summoned batch of 2 shikigami") && ws_batch_out.contains("ws-alpha"),
        "{ws_batch_out}"
    );
    assert_eq!(app.pool.workspace_workers(&ws.id).len(), 2);
    let row = app.pool.thread_row(&ws);
    assert_eq!(row["worker_count"].as_u64(), Some(2));

    // Wait for both workspace children to finish and cohort to settle into the workspace (NOT main chat).
    assert!(
        until(20, || {
            ws.log
                .after(0)
                .iter()
                .any(|e| e["type"] == "worker" && e["event"] == "cohort_settled" && e["cohort"] == "ws-alpha")
        })
        .await,
        "ws log: {:?}",
        ws.log.after(0)
    );
    let settled_ws =
        ws.log.after(0).into_iter().find(|e| e["type"] == "worker" && e["event"] == "cohort_settled").unwrap();
    assert_eq!(settled_ws["done"].as_u64(), Some(2));
    assert_eq!(settled_ws["total"].as_u64(), Some(2));
    // Main chat was not cluttered with workspace-scoped worker events.
    assert!(
        !after(&app, main_before_ws).iter().any(|e| e["type"] == "worker" && e["workspace_id"] == json!(ws.id)),
        "workspace worker leaked into main chat: {:?}",
        after(&app, main_before_ws)
    );

    // Archive workspace via `archive` MCP tool -> crisp 1-block archive summary lands in main chat.
    let main_before_arch = app.events.last_id();
    let (arch_out, err) = call_tool(&app, "archive", json!({"workspace": ws.id})).await;
    assert!(!err && arch_out.contains("posted summary to main chat"), "{arch_out}");
    assert!(
        after(&app, main_before_arch).iter().any(|e| e["kind"] == "workspace_archive"
            && e["workspace_id"] == json!(ws.id)
            && e["text"].as_str().unwrap_or("").contains("ws-a")),
        "missing archive summary in main chat: {:?}",
        after(&app, main_before_arch)
    );

    // 2. Main-chat batched summon with mixed success/failure cohort coalescing.
    let main_before_mix = app.events.last_id();
    let (mix_out, err) = call_tool(
        &app,
        "summon",
        json!({
            "cohort": "mix-run",
            "arrival": "cohort",
            "cwd": work,
            "model": "sonnet",
            "effort": "low",
            "context": "256k",
            "batch": [
                {"name": "mix-ok", "task": "!fast ok"},
                {"name": "mix-bad", "task": "!error"}
            ]
        }),
    )
    .await;
    assert!(!err && mix_out.contains("mix-ok") && mix_out.contains("mix-bad"), "{mix_out}");
    assert!(
        until(20, || {
            after(&app, main_before_mix)
                .iter()
                .any(|e| e["type"] == "worker" && e["event"] == "cohort_settled" && e["cohort"] == "mix-run")
        })
        .await,
        "main events: {:?}",
        after(&app, main_before_mix)
    );
    let mix_ev = after(&app, main_before_mix)
        .into_iter()
        .find(|e| e["type"] == "worker" && e["event"] == "cohort_settled" && e["cohort"] == "mix-run")
        .unwrap();
    assert_eq!(
        (mix_ev["done"].as_u64(), mix_ev["failed"].as_u64(), mix_ev["total"].as_u64()),
        (Some(1), Some(1), Some(2))
    );

    // 3. Early flush on explicit peek(flush=true) while a sibling is still running.
    let main_before_early = app.events.last_id();
    let (early_out, err) = call_tool(
        &app,
        "summon",
        json!({
            "cohort": "early-flush",
            "wait_all": true,
            "cwd": work,
            "model": "sonnet",
            "effort": "low",
            "context": "256k",
            "batch": [
                {"name": "ef-fast", "task": "!fast quick"},
                {"name": "ef-slow", "task": "!slow hold"}
            ]
        }),
    )
    .await;
    assert!(!err && early_out.contains("early-flush"), "{early_out}");
    let ef_fast = app.pool.find("ef-fast").unwrap();
    let ef_slow = app.pool.find("ef-slow").unwrap();
    assert!(until(15, || ef_fast.state() == "done").await);
    // Cohort is STILL held while ef-slow runs!
    assert!(!app.pool.cohort("early-flush").unwrap().settled);
    assert!(
        !after(&app, main_before_early)
            .iter()
            .any(|e| e["type"] == "worker" && e["event"] == "cohort_settled" && e["cohort"] == "early-flush")
    );
    // Explicit peek with flush=true flushes early cleanly.
    let (pk_out, err) = call_tool(&app, "peek", json!({"cohort": "early-flush", "flush": true})).await;
    assert!(!err && pk_out.contains("flushed early: peek"), "{pk_out}");
    assert!(app.pool.cohort("early-flush").unwrap().settled);
    // Stop ef-slow cleanly.
    let (_, _) = call_tool(&app, "stop", json!({"worker": ef_slow.id})).await;
    let _ = addr;

    app.dispatcher.close().await;
    app.pool.close_all().await;
    dt.abort();
    srv.abort();
    let _ = std::fs::remove_dir_all(&base);
}
