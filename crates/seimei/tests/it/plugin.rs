//! The plugins end to end on stdio, as the agent's CLI starts them, with seimei's card socket.

use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::sync::Arc;
use std::time::Duration;

use seimei_core::approvals::Approvals;
use seimei_core::events::EventLog;
use seimei_core::plugins::Plugins;
use serde_json::{Value, json};

use crate::fake_queue::fake_queue;

fn cases(file: &str) -> Value {
    serde_json::from_str(&std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("../..").join(file)).unwrap()).unwrap()
}

struct Server {
    child: Child,
    stdin: ChildStdin,
    stdout: BufReader<ChildStdout>,
}

impl Server {
    fn start(name: &str, env: &serde_json::Map<String, Value>, more: &[(&str, String)]) -> Server {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_seimei"));
        cmd.args(["plugin", name]);
        Server::spawn(cmd, env, more)
    }

    fn spawn(mut cmd: Command, env: &serde_json::Map<String, Value>, more: &[(&str, String)]) -> Server {
        cmd.stdin(Stdio::piped()).stdout(Stdio::piped());
        for (k, v) in env { cmd.env(k, v.as_str().unwrap()); }
        let mut child = cmd.envs(more.iter().map(|(k, v)| (k, v))).spawn().unwrap();
        let (stdin, stdout) = (child.stdin.take().unwrap(), BufReader::new(child.stdout.take().unwrap()));
        Server { child, stdin, stdout }
    }

    fn send(&mut self, msg: Value) { self.stdin.write_all(format!("{msg}\n").as_bytes()).unwrap(); }

    fn ask(&mut self, id: i64, method: &str, params: Value) -> Value {
        self.send(json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}));
        loop {
            let mut line = String::new();
            assert!(self.stdout.read_line(&mut line).unwrap() > 0, "the plugin quit");
            let r: Value = serde_json::from_str(&line).unwrap();
            if r["id"] == id { return r["result"].clone(); }
        }
    }

    fn check_spec(&mut self, spec_json: &str) {
        let spec: Value = serde_json::from_str(spec_json).unwrap();
        assert_eq!(self.ask(1, "initialize", json!({"protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": {"name": "t", "version": "1"}})), spec["initialize"]);
        assert_eq!(self.ask(2, "tools/list", json!({}))["tools"], spec["tools"]);
    }

    fn call(&mut self, id: i64, tool: &str, args: Value) -> (String, bool) {
        let r = self.ask(id, "tools/call", json!({"name": tool, "arguments": args}));
        (r["content"][0]["text"].as_str().unwrap_or("").to_string(), r["isError"] == true)
    }
}

impl Drop for Server {
    fn drop(&mut self) { let _ = self.child.kill(); let _ = self.child.wait(); }
}

struct Host {
    dir: PathBuf,
    events: Arc<EventLog>,
    approvals: Arc<Approvals>,
    plugins: Arc<Plugins>,
}

impl Drop for Host {
    fn drop(&mut self) { let _ = std::fs::remove_dir_all(&self.dir); }
}

async fn host(name: &str, enabled: &str) -> Host {
    let dir = std::env::temp_dir().join(format!("seimei-plugin-{name}-{}", std::process::id()));
    let state = dir.join("state");
    std::fs::create_dir_all(&state).unwrap();
    let events = Arc::new(EventLog::open(&state.join("events.jsonl")).unwrap());
    let approvals = Arc::new(Approvals::new(events.clone()));
    let cfg: toml::Table = format!("enabled = [\"{enabled}\"]").parse().unwrap();
    let plugins = Arc::new(Plugins::load(&cfg, &state, &seimei::BUILTINS));
    plugins.servers("seimei", None, None);
    plugins.root("seimei", None, Some(std::process::id()));
    tokio::spawn(plugins.clone().listen(approvals.clone()));
    for _ in 0..100 {
        if state.join("plugins.sock").exists() { break; }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    Host { dir, events, approvals, plugins }
}

async fn next_ev(sub: &mut tokio::sync::mpsc::Receiver<seimei_core::events::Event>, kind: &str) -> seimei_core::events::Event {
    loop {
        let ev = tokio::time::timeout(Duration::from_secs(10), sub.recv()).await.unwrap().unwrap();
        if ev["type"] == kind { return ev; }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn queue_plugin_over_stdio() {
    let h = host("queue", "queue").await;
    let qdir = h.dir.join("queue");
    std::fs::create_dir_all(&qdir).unwrap();
    let seen = fake_queue(qdir.join("cqd.sock"), cases("plugins/queue/tests/cases.json")["describe"][0]["snap"].clone());
    let entry = h.plugins.servers("seimei", None, None)["queue"].clone();
    let env = entry["env"].as_object().unwrap().clone();
    assert_eq!(entry["args"], json!(["plugin", "queue"]));

    let (env2, dir2) = (env.clone(), qdir.clone());
    let mut srv = tokio::task::spawn_blocking(move || {
        let mut srv = Server::start("queue", &env2, &[("CLAUDE_QUEUE_DIR", dir2.display().to_string())]);
        srv.check_spec(seimei_plugin_queue::PLUGIN.spec);
        let (t, err) = srv.call(3, "queue", json!({}));
        assert!(!err && t.starts_with("L3 holds the turn: pid 4242") && t.contains("pid 99 (seimei (you)) make gpu"), "{t}");
        srv
    }).await.unwrap();
    assert_eq!(tokio::task::spawn_blocking(move || srv.call(4, "queue_stop", json!({}))).await.unwrap(), ("Sent SIGTERM to 1 processes of L3.".into(), false));

    let gone = h.dir.join("no-queue");
    tokio::task::spawn_blocking(move || {
        let (t, err) = Server::start("queue", &env, &[("CLAUDE_QUEUE_DIR", gone.display().to_string())]).call(1, "queue", json!({}));
        assert!(err && t.starts_with("The queue is not running"), "{t}");
    }).await.unwrap();
    assert_eq!(seen.lock().unwrap().iter().filter(|r| r["op"] == "stop").count(), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn music_plugin_over_stdio() {
    let h = host("music", "music").await;
    let env = h.plugins.servers("seimei", None, None)["music"]["env"].as_object().unwrap().clone();
    let status = cases("plugins/music/tests/cases.json")["describe"][3].clone();
    let sock = h.dir.join("ql.sock");
    let listener = std::os::unix::net::UnixListener::bind(&sock).unwrap();
    let sent = Arc::new(std::sync::Mutex::new(vec![]));
    let (log, result) = (sent.clone(), status["result"].clone());
    std::thread::spawn(move || {
        for conn in listener.incoming().flatten() {
            let mut line = String::new();
            BufReader::new(&conn).read_line(&mut line).unwrap();
            let req: Value = serde_json::from_str(&line).unwrap();
            let reply = if req["cmd"] == "status" { json!({"result": result}) } else { json!({"result": {}}) };
            log.lock().unwrap().push(req);
            (&conn).write_all(format!("{reply}\n").as_bytes()).unwrap();
        }
    });
    let (bin, args_log) = (h.dir.join("bin"), h.dir.join("playerctl.log"));
    std::fs::create_dir_all(&bin).unwrap();
    std::fs::write(bin.join("playerctl"), format!("#!/bin/sh\necho \"$@\" >> {}\n[ \"$1\" = -a ] && echo 'spotify: Playing A - B'\nexit 0\n", args_log.display())).unwrap();
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(bin.join("playerctl"), std::fs::Permissions::from_mode(0o755)).unwrap();
    let more = [("SEIMEI_QL_SOCK", sock.display().to_string()), ("PATH", format!("{}:{}", bin.display(), std::env::var("PATH").unwrap_or_default()))];
    let want = status["want"].as_str().unwrap().to_string();
    let mut srv = tokio::task::spawn_blocking(move || {
        let mut srv = Server::start("music", &env, &more);
        srv.check_spec(seimei_plugin_music::PLUGIN.spec);
        assert_eq!(srv.call(3, "music", json!({"command": "status"})), (want, false));
        assert_eq!(srv.call(4, "media", json!({"action": "status"})), ("spotify: Playing A - B".into(), false));
        assert_eq!(srv.call(5, "media", json!({"action": "volume", "player": "spotify", "volume": 0.3})), ("Done.".into(), false));
        srv
    }).await.unwrap();
    assert!(std::fs::read_to_string(&args_log).unwrap().ends_with("-p spotify volume 0.30\n"));
    let (srv, r) = tokio::task::spawn_blocking(move || { let r = srv.call(6, "music", json!({"command": "playlist_delete", "args": {"name": "Faves"}})); (srv, r) }).await.unwrap();
    assert!(!r.1 && sent.lock().unwrap().iter().map(|r| r["cmd"].clone()).collect::<Vec<_>>() == [json!("status"), json!("playlist_delete")]);
    drop(srv);
}

#[tokio::test(flavor = "multi_thread")]
async fn watch_plugin_over_stdio() {
    let h = host("watch", "watch").await;
    let env = h.plugins.servers("seimei", None, None)["watch"]["env"].as_object().unwrap().clone();
    let fakes = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../plugins/watch/tests/fakes");
    let adb = h.dir.join("adb");
    std::fs::create_dir_all(&adb).unwrap();
    let more = [("FAKE_ADB", adb.display().to_string()), ("PATH", format!("{}:{}", fakes.display(), std::env::var("PATH").unwrap_or_default()))];
    tokio::task::spawn_blocking(move || {
        let mut srv = Server::start("watch", &env, &more);
        srv.check_spec(seimei_plugin_watch::PLUGIN.spec);
        assert_eq!(srv.call(3, "key", json!({"key": "back"})), ("Pressed back.".into(), false));
    }).await.unwrap();
    assert!(std::fs::read_to_string(adb.join("log")).unwrap().ends_with("[\"-s\", \"127.0.0.1:5590\", \"shell\", \"input keyevent KEYCODE_BACK\"]\n"));
}

fn connector(path: PathBuf, answer: fn(&str, &Value) -> Value) -> Arc<std::sync::Mutex<Vec<Value>>> {
    let seen = Arc::new(std::sync::Mutex::new(vec![]));
    let log = seen.clone();
    std::thread::spawn(move || {
        let conn = loop {
            if let Ok(c) = std::os::unix::net::UnixStream::connect(&path) { break c; }
            std::thread::sleep(Duration::from_millis(20));
        };
        for line in BufReader::new(&conn).lines() {
            let req: Value = serde_json::from_str(&line.unwrap()).unwrap();
            let result = answer(req["op"].as_str().unwrap(), &req["args"]);
            log.lock().unwrap().push(req.clone());
            (&conn).write_all(format!("{}\n", json!({"id": req["id"], "ok": true, "result": result})).as_bytes()).unwrap();
        }
    });
    seen
}

fn browser_op(op: &str, a: &Value) -> Value {
    let tab = |id: i64, title: &str| json!({"id": id, "window": 1, "index": id, "title": title, "url": format!("https://x.org/{id}"), "active": false, "pinned": false, "audible": false, "asleep": false});
    match op {
        "tabs" => json!({"tabs": [tab(5, "Mine")], "focused": 1}),
        "open" => tab(9, "Opened"),
        "info" => json!(a["tabs"].as_array().unwrap().iter().map(|i| tab(i.as_i64().unwrap(), "Mine")).collect::<Vec<_>>()),
        "close" => json!(a["tabs"].as_array().unwrap().len()),
        _ => Value::Null,
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn browser_plugin_forwards_to_seimei() {
    let h = host("browser", "browser").await;
    let link = h.dir.join("run/seimei/browser.sock");
    tokio::spawn(h.plugins.get::<seimei_plugin_browser::Browser>("browser").unwrap().link.clone().run(link.clone()));
    let seen = connector(link, browser_op);
    let env = h.plugins.servers("seimei", None, None)["browser"]["env"].as_object().unwrap().clone();
    let spec: Value = serde_json::from_str(seimei_plugin_browser::PLUGIN.spec).unwrap();
    let env2 = env.clone();
    let mut srv = tokio::task::spawn_blocking(move || {
        let mut srv = Server::start("browser", &env2, &[]);
        assert_eq!(srv.ask(1, "tools/list", json!({}))["tools"], spec["tools"]);
        let mut tabs = srv.call(2, "browser_tabs", json!({}));
        for i in 0..50 {
            if !tabs.1 { break; }
            std::thread::sleep(Duration::from_millis(50));
            tabs = srv.call(100 + i, "browser_tabs", json!({}));
        }
        assert_eq!(tabs, ("Window 1 (focused):\n  [5] Mine · https://x.org/5".into(), false));
        let (t, err) = srv.call(3, "browser_open", json!({"url": "https://x.org/9"}));
        assert!(!err && t.starts_with("Opened tab [9]"));
        assert_eq!(srv.call(4, "browser_close", json!({"tabs": [9]})), ("Closed 1 tab.".into(), false));
        srv
    }).await.unwrap();

    let mut sub = h.events.subscribe();
    let call = tokio::task::spawn_blocking(move || { let r = srv.call(5, "browser_close", json!({"tabs": [5]})); (srv, r) });
    let card = next_ev(&mut sub, "approval").await;
    assert_eq!((&card["who"], &card["target"]), (&json!("seimei"), &json!("close the tab \"Mine\"")));
    h.approvals.decide(card["aid"].as_str().unwrap(), false, None, None);
    let (mut srv, r) = call.await.unwrap();
    assert_eq!(r, ("The user denied it; no tabs closed.".into(), true));

    let kill = json!({"name": "browser_close", "arguments": {"tabs": [5]}});
    for id in [6, 7] {
        let mut sub = h.events.subscribe();
        srv.send(json!({"jsonrpc": "2.0", "id": id, "method": "tools/call", "params": kill}));
        let card = next_ev(&mut sub, "approval").await;
        if id == 6 { srv.send(json!({"jsonrpc": "2.0", "method": "notifications/cancelled", "params": {"requestId": 6}})); } else { srv.child.kill().unwrap(); }
        let done = next_ev(&mut sub, "approval_done").await;
        assert_eq!((&done["aid"], &done["outcome"]), (&card["aid"], &json!("cancelled")));
    }
    drop(srv);
    assert_eq!(seen.lock().unwrap().iter().filter(|r| r["op"] == "close").map(|r| r["args"].clone()).collect::<Vec<_>>(), [json!({"tabs": [9]})]);

    let groups = ["queue".to_string()];
    assert!(h.plugins.servers("w", Some("w1"), Some(&groups)).get("browser").is_none());
    let w_token = h.plugins.servers("w", Some("w1"), None)["browser"]["env"]["SEIMEI_TOKEN"].clone();
    h.plugins.servers("w", Some("w1"), Some(&groups));
    h.plugins.root("w", Some("w1"), Some(std::process::id()));
    let mut w_env = env.clone();
    w_env.insert("SEIMEI_TOKEN".into(), w_token);
    let mut other = Command::new("sleep").arg("30").spawn().unwrap();
    let refused = tokio::task::spawn_blocking(move || { let mut s = Server::start("browser", &w_env, &[]); (s.call(1, "browser_tabs", json!({})), s) }).await.unwrap();
    assert_eq!(refused.0, ("this session has no browser tools".into(), true));
    drop(refused.1);
    h.plugins.root("seimei", None, Some(other.id()));
    assert_eq!(tokio::task::spawn_blocking(move || Server::start("browser", &env, &[]).call(1, "browser_tabs", json!({}))).await.unwrap(), ("not this session's process".into(), true));
    let _ = other.kill();
    let _ = other.wait();
}

#[tokio::test(flavor = "multi_thread")]
async fn template_plugin_as_a_user_installs_it() {
    let d = std::env::temp_dir().join(format!("seimei-template-{}", std::process::id()));
    let (home, data) = (d.join("home"), d.join("data"));
    let folder = home.join(".config/seimei/plugins/template");
    std::fs::create_dir_all(&folder).unwrap();
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../plugins/template");
    for f in ["plugin.toml", "prompt.md", "server.py"] { std::fs::copy(src.join(f), folder.join(f)).unwrap(); }
    let mut env = crate::env::Env::lock();
    env.set("HOME", &home);
    env.set("XDG_CONFIG_HOME", home.join(".config"));
    let h = host("template", "template").await;
    assert!(h.plugins.prompt(None).starts_with("## Notes (the template plugin)"));
    assert!(h.plugins.worker_notes().contains("The template plugin keeps notes"));
    let server = h.plugins.servers("seimei", None, None)["template"].clone();
    assert_eq!(server["command"], json!(folder.join("server.py").display().to_string()));
    let senv = server["env"].as_object().unwrap().clone();
    let more = [("XDG_DATA_HOME", data.display().to_string())];
    let mut srv = tokio::task::spawn_blocking(move || {
        let mut srv = Server::spawn(Command::new(server["command"].as_str().unwrap()), &senv, &more);
        assert_eq!(srv.ask(1, "initialize", json!({"protocolVersion": "2025-06-18", "capabilities": {}}))["serverInfo"]["name"], "template");
        let names: Vec<Value> = srv.ask(2, "tools/list", json!({}))["tools"].as_array().unwrap().iter().map(|t| t["name"].clone()).collect();
        assert_eq!(names, [json!("notes_add"), json!("notes_list"), json!("notes_clear")]);
        assert_eq!(srv.call(3, "notes_add", json!({"text": "buy  milk"})), ("Added. 1 notes.".into(), false));
        assert_eq!(srv.call(4, "notes_add", json!({"text": "call the plumber"})), ("Added. 2 notes.".into(), false));
        assert_eq!(srv.call(5, "notes_list", json!({})), ("1. buy milk\n2. call the plumber".into(), false));
        srv
    }).await.unwrap();

    for (approve, want) in [(false, ("The user denied it; the notes stay.", true)), (true, ("Removed.", false))] {
        let mut sub = h.events.subscribe();
        let call = tokio::task::spawn_blocking(move || { let r = srv.call(6, "notes_clear", json!({})); (srv, r) });
        let card = next_ev(&mut sub, "approval").await;
        assert_eq!((&card["who"], &card["target"], &card["detail"]), (&json!("seimei"), &json!("remove all 2 notes"), &json!("buy milk\ncall the plumber")));
        h.approvals.decide(card["aid"].as_str().unwrap(), approve, None, None);
        let (back, r) = call.await.unwrap();
        srv = back;
        assert_eq!(r, (want.0.into(), want.1));
    }
    assert_eq!(srv.call(7, "notes_list", json!({})), ("No notes.".into(), false));
    drop((srv, h, env));
    let _ = std::fs::remove_dir_all(&d);
}
