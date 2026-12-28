//! An ACP shikigami's own tools (ask, board, show_image, send_file, after_reboot): the fake agent starts `seimei plugin shikigami` as its session got it, and the call reaches the worker through the plugin socket (a temp one), from that agent's process tree only.

use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Write};
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use seimei_core::approvals::Approvals;
use seimei_core::audit::Audit;
use seimei_core::events::EventLog;
use seimei_core::plugins::Plugins;
use seimei_core::push::{Fcm, Push, WebPush};
use seimei_core::tasks::Board;
use seimei_core::usage::Usage;
use seimei_core::watches::Watches;
use seimei_core::workers::{Agent, Parts, Pool, Summon, Worker};
use serde_json::{Value, json};

async fn until(secs: u64, f: impl Fn() -> bool) -> bool {
    for _ in 0..secs * 20 {
        if f() {
            return true;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    f()
}

fn said(w: &Worker) -> Vec<String> {
    (w.log.after(0).iter())
        .filter(|e| e["type"] == "assistant")
        .map(|e| e["text"].as_str().unwrap().to_string())
        .collect()
}

#[tokio::test(flavor = "multi_thread")]
async fn acp_own_tools() {
    let base = std::env::temp_dir().join(format!("seimei-acpt-{}", std::process::id()));
    let (state, work, fake) = (base.join("state"), base.join("work"), base.join("fake"));
    for d in [&state, &work, &fake] {
        std::fs::create_dir_all(d).unwrap();
    }
    let events = Arc::new(EventLog::open(&state.join("events.jsonl")).unwrap());
    let approvals = Arc::new(Approvals::new(events.clone()));
    let plugins =
        Arc::new(Plugins::load_at(&toml::Table::new(), &state, env!("CARGO_BIN_EXE_seimei"), &seimei::BUILTINS));
    let parts = Parts {
        events: events.clone(),
        board: Arc::new(Mutex::new(Board::open(&state.join("tasks.json"), Some(events.clone())))),
        usage: Arc::new(Usage::new(&state, Some(events.clone()))),
        approvals: approvals.clone(),
        audit: Arc::new(Audit::new(&state)),
        terminal: String::new(),
        plugins,
    };
    let pool = Pool::new(&state, "default", "test machine", parts).unwrap();
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..").canonicalize().unwrap();
    let agent = Agent {
        command: root.join("tests/fakes/acp.py").display().to_string(),
        args: vec![],
        env: vec![
            ("FAKE_ACP_DIR".into(), fake.display().to_string()),
            ("FAKE_ACP_LOG".into(), fake.join("log.jsonl").display().to_string()),
        ],
        protocol: "acp".into(),
        ..Agent::default()
    };
    pool.agents.set(BTreeMap::from([("fake".to_string(), agent)])).unwrap();
    tokio::spawn(pool.plugins.clone().listen(approvals.clone()));
    let socket = state.join("plugins.sock");
    let s2 = socket.clone();
    assert!(until(5, || s2.exists()).await);

    // ask: it waits on the user; the answer is its next message.
    let task = "!call shikigami ask {\"question\": \"Blue or green?\"}";
    let w = pool
        .summon(Summon {
            account: None,
            name: "asker".into(),
            task: task.into(),
            cwd: work.display().to_string(),
            model: String::new(),
            effort: None,
            context: "256k".into(),
            subagents: String::new(),
            project: None,
            link: None,
            tools: vec![],
            mode: None,
            harness: Some("acp:fake".into()),
            worktree: None,
            base_ref: None,
            quiet: false,
            ephemeral: false,
            timeout_mins: None,
            handoff_from: None,
            role: None,
            can_message: vec![],
            max_peer_turns: None,
            channels: vec![],
            max_channel_messages: None,
            ..Default::default()
        })
        .await
        .unwrap();
    let w2 = w.clone();
    assert!(until(20, || said(&w2).len() == 1).await, "{:?}", w.log.after(0));
    let got: Value = serde_json::from_str(&said(&w)[0]).unwrap();
    assert_eq!(
        got["content"][0]["text"], "Asked. The answer arrives as your next message; end your turn now.",
        "{got}"
    );
    assert_eq!((w.state(), w.rec().question.as_deref()), ("asking".to_string(), Some("Blue or green?")));
    w.send("green", None, vec![]).await.unwrap();
    assert!(until(20, || w2.state() == "done").await, "{}", w.state());
    assert_eq!(said(&w)[1], "You said: green");

    // board: it ships its own task.
    let tid = pool.board.lock().unwrap().current(&w.id).unwrap().id.clone();
    let ship = format!("!call shikigami board {{\"action\": \"ship\", \"id\": \"{tid}\"}}");
    w.send(&ship, None, vec![]).await.unwrap();
    assert!(until(20, || said(&w2).len() == 3 && w2.state() == "done").await, "{:?}", said(&w));
    let got: Value = serde_json::from_str(&said(&w)[2]).unwrap();
    let text = got["content"][0]["text"].as_str().unwrap();
    assert!(text.starts_with(&tid) && got["isError"] != true, "{got}");

    // show_image and send_file: the chat shows them as this shikigami's, without moving the dispatcher's turn.
    let img = root.join("tests/qa/img/tiny.png");
    let show = format!("!call shikigami show_image {{\"path\": \"{}\", \"caption\": \"a dot\"}}", img.display());
    w.send(&show, None, vec![]).await.unwrap();
    let ev2 = events.clone();
    assert!(until(20, || ev2.after(0).iter().any(|e| e["type"] == "image")).await);
    let shown = (events.after(0).iter()).find(|e| e["type"] == "image").unwrap().clone();
    assert_eq!(
        (&shown["from"], &shown["worker"], &shown["lane"], &shown["caption"]),
        (&json!("asker"), &json!(w.id), &json!("c"), &json!("a dot")),
        "{shown}"
    );
    let send = format!("!call shikigami send_file {{\"path\": \"{}\"}}", root.join("tests/qa/img/notes.txt").display());
    w.send(&send, None, vec![]).await.unwrap();
    assert!(until(20, || ev2.after(0).iter().any(|e| e["type"] == "file")).await);
    let sent = (events.after(0).iter()).find(|e| e["type"] == "file").unwrap().clone();
    assert_eq!(
        (&sent["from"], &sent["name"], &sent["lane"]),
        (&json!("asker"), &json!("notes.txt"), &json!("c")),
        "{sent}"
    );

    // after_reboot: a note seimei hears after the next reboot, marked as this shikigami's.
    let push =
        Push::new(events.clone(), None, Fcm::new(state.join("fcm.json")), WebPush::new(state.join("v.pem"), "x"));
    let watches = Arc::new(Watches::new(&state.join("watches.json"), push, Box::new(|_| {})));
    let _ = pool.watches.set(watches.clone());
    w.send("!call shikigami after_reboot {\"note\": \"rerun the GPU checks\"}", None, vec![]).await.unwrap();
    let w3 = watches.clone();
    assert!(until(20, || !w3.rules().is_empty()).await);
    let note = &watches.rules()[0];
    assert_eq!(
        (&note["trigger"], &note["note"], &note["by"]),
        (&json!("after_reboot"), &json!("rerun the GPU checks"), &json!("shikigami asker")),
        "{note}"
    );

    // Its token works only from its agent's process tree: not from here.
    let log = std::fs::read_to_string(fake.join("log.jsonl")).unwrap();
    let new = (log.lines().map(|l| serde_json::from_str::<Value>(l).unwrap()))
        .find(|l| l["msg"]["method"] == "session/new")
        .unwrap();
    let own = &new["msg"]["params"]["mcpServers"][0];
    assert_eq!((&own["name"], &own["args"]), (&json!("shikigami"), &json!(["plugin", "shikigami"])));
    let token = (own["env"].as_array().unwrap().iter()).find(|e| e["name"] == "SEIMEI_TOKEN").unwrap()["value"].clone();
    let mut sock = std::os::unix::net::UnixStream::connect(&socket).unwrap();
    let req = json!({"token": token, "op": "call", "plugin": "shikigami", "tool": "ask", "args": {"question": "x"}});
    sock.write_all(format!("{req}\n").as_bytes()).unwrap();
    let mut line = String::new();
    BufReader::new(&sock).read_line(&mut line).unwrap();
    assert_eq!(serde_json::from_str::<Value>(&line).unwrap(), json!({"error": "not this session's process"}));
    assert_eq!(w.rec().question, None, "the outside call asked nothing");

    let _ = std::fs::remove_dir_all(&base);
}

#[tokio::test(flavor = "multi_thread")]
async fn acp_peer_messaging_bidirectional_rotate_and_cap() {
    let base = std::env::temp_dir().join(format!("seimei-acpp-{}", seimei_core::util::uuid4()));
    let (state, work, fake) = (base.join("state"), base.join("work"), base.join("fake"));
    for d in [&state, &work, &fake] {
        std::fs::create_dir_all(d).unwrap();
    }
    let events = Arc::new(EventLog::open(&state.join("events.jsonl")).unwrap());
    let approvals = Arc::new(Approvals::new(events.clone()));
    let plugins =
        Arc::new(Plugins::load_at(&toml::Table::new(), &state, env!("CARGO_BIN_EXE_seimei"), &seimei::BUILTINS));
    let parts = Parts {
        events: events.clone(),
        board: Arc::new(Mutex::new(Board::open(&state.join("tasks.json"), Some(events.clone())))),
        usage: Arc::new(Usage::new(&state, Some(events.clone()))),
        approvals: approvals.clone(),
        audit: Arc::new(Audit::new(&state)),
        terminal: String::new(),
        plugins,
    };
    let pool = Pool::new(&state, "default", "test machine", parts).unwrap();
    let wakes: Arc<Mutex<Vec<String>>> = Arc::default();
    let notes: Arc<Mutex<Vec<String>>> = Arc::default();
    struct Spy {
        wakes: Arc<Mutex<Vec<String>>>,
        notes: Arc<Mutex<Vec<String>>>,
    }
    impl seimei_core::workers::Listener for Spy {
        fn wake(&self, text: &str) {
            self.wakes.lock().unwrap().push(text.to_string());
        }
        fn note(&self, text: &str, _key: Option<&str>) {
            self.notes.lock().unwrap().push(text.to_string());
        }
        fn rate_limit(&self, _info: &Value, _harness: &str, _who: &str, _session: &str) {}
        fn session_id(&self) -> Option<String> {
            None
        }
    }
    let _ = pool.dispatcher.set(Arc::new(Spy { wakes: wakes.clone(), notes: notes.clone() }));

    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..").canonicalize().unwrap();
    let agent = Agent {
        command: root.join("tests/fakes/acp.py").display().to_string(),
        args: vec![],
        env: vec![
            ("FAKE_ACP_DIR".into(), fake.display().to_string()),
            ("FAKE_ACP_LOG".into(), fake.join("log.jsonl").display().to_string()),
        ],
        protocol: "acp".into(),
        ..Agent::default()
    };
    pool.agents.set(BTreeMap::from([("fake".to_string(), agent)])).unwrap();
    tokio::spawn(pool.plugins.clone().listen(approvals.clone()));
    let socket = state.join("plugins.sock");
    let s2 = socket.clone();
    assert!(until(5, || s2.exists()).await);

    let make = |name: &str, task: &str, can_message: Vec<String>, max_peer_turns: Option<u32>| Summon {
        account: None,
        name: name.into(),
        task: task.into(),
        cwd: work.display().to_string(),
        model: String::new(),
        effort: None,
        context: "256k".into(),
        subagents: String::new(),
        project: None,
        link: None,
        tools: vec![],
        mode: None,
        harness: Some("acp:fake".into()),
        worktree: None,
        base_ref: None,
        quiet: false,
        ephemeral: false,
        timeout_mins: None,
        handoff_from: None,
        role: None,
        can_message,
        max_peer_turns,
        channels: vec![],
        max_channel_messages: None,
        ..Default::default()
    };

    // Unlinked worker does not see message_peer in tools/list over stdio MCP.
    let wa = pool.summon(make("builder", "!tools shikigami", vec![], None)).await.unwrap();
    let wa2 = wa.clone();
    assert!(until(20, || said(&wa2).len() == 1 && wa2.state() == "done").await, "{:?}", said(&wa));
    let tools_a: Value = serde_json::from_str(&said(&wa)[0]).unwrap();
    let names_a: Vec<&str> =
        tools_a["tools"].as_array().unwrap().iter().filter_map(|t| t["name"].as_str()).collect();
    assert!(!names_a.contains(&"message_peer"), "{names_a:?}");

    // Summoning gate linked to builder creates a symmetric link and exposes message_peer.
    let wb = pool.summon(make("gate", "!tools shikigami", vec!["builder".into()], Some(2))).await.unwrap();
    let wb2 = wb.clone();
    assert!(until(20, || said(&wb2).len() == 1 && wb2.state() == "done").await, "{:?}", said(&wb));
    let tools_b: Value = serde_json::from_str(&said(&wb)[0]).unwrap();
    let names_b: Vec<&str> =
        tools_b["tools"].as_array().unwrap().iter().filter_map(|t| t["name"].as_str()).collect();
    assert!(names_b.contains(&"message_peer"), "{names_b:?}");
    assert_eq!(wa.rec().can_message, vec![wb.id.clone()]);
    assert_eq!(wb.rec().can_message, vec![wa.id.clone()]);

    // Retroactively linked builder sees message_peer on its next turn without manually stopping it.
    wa.send("!tools shikigami", None, vec![]).await.unwrap();
    assert!(until(20, || said(&wa2).len() == 2 && wa2.state() == "done").await, "{:?}", said(&wa));
    let tools_a2: Value = serde_json::from_str(&said(&wa)[1]).unwrap();
    let names_a2: Vec<&str> =
        tools_a2["tools"].as_array().unwrap().iter().filter_map(|t| t["name"].as_str()).collect();
    assert!(names_a2.contains(&"message_peer"), "retroactively linked peer missing message_peer: {names_a2:?}");

    // Wait for startup batch flush, clear wakes, and send hop 1 from gate -> builder without waking the dispatcher.
    tokio::time::sleep(Duration::from_millis(3300)).await;
    wakes.lock().unwrap().clear();
    notes.lock().unwrap().clear();
    let ev_start = events.after(0).len();
    wb.send(
        "!call shikigami message_peer {\"worker\": \"builder\", \"text\": \"!wait\"}",
        None,
        vec![],
    )
    .await
    .unwrap();
    assert!(until(20, || said(&wb2).len() == 2 && wb2.state() == "done").await, "{:?}", said(&wb));
    assert!(until(20, || said(&wa2).len() == 3).await, "{:?}", said(&wa));
    let hop1_res: Value = serde_json::from_str(&said(&wb)[1]).unwrap();
    assert_ne!(hop1_res["isError"], true, "{hop1_res}");
    assert!(
        wa.log.after(0).iter().any(|e| {
            e["type"] == "user"
                && e["from_worker"] == wb.id
                && e["peer_hop"] == 1
                && e["peer_cap"] == 2
                && e["text"].as_str().is_some_and(|t| t.contains("[from peer gate ("))
        }),
        "receiver log missing peer metadata: {:?}",
        wa.log.after(0)
    );
    // Wait past batch flush window (default 3s) while builder is still busy and verify gate's handoff did NOT wake dispatcher.
    tokio::time::sleep(Duration::from_millis(3300)).await;
    let handoff_events = &events.after(0)[ev_start..];
    assert!(
        !handoff_events.iter().any(|e| e["type"] == "worker" && e["worker"] == wb.id && e["event"] == "done"),
        "intermediate peer handoff should not emit worker/done card: {handoff_events:?}"
    );
    assert!(
        notes.lock().unwrap().iter().any(|n| n.contains("handed off to peer")),
        "expected passive handoff note: {:?}",
        notes.lock().unwrap()
    );
    assert!(
        wakes.lock().unwrap().is_empty(),
        "intermediate peer handoff must not wake dispatcher: {:?}",
        wakes.lock().unwrap()
    );

    // Stop builder's !wait turn before sending hop 2 (acp.py waits 30s before reading the next prompt).
    wa.stop().await;
    assert!(until(10, || wa2.state() == "stopped").await, "{}", wa.state());

    // Hop 2 from builder -> gate with rotate=true creates gate-r2 carrying link and turn counter.
    wa.send(
        "!call shikigami message_peer {\"worker\": \"gate\", \"text\": \"round 2 check\", \"rotate\": true}",
        None,
        vec![],
    )
    .await
    .unwrap();
    assert!(until(20, || said(&wa2).iter().any(|s| s.contains("gate-r2")) && wa2.state() == "done").await, "{:?}", said(&wa));
    let gate_r2 = pool.find("gate-r2").expect("rotated gate-r2 should exist");
    let g2 = gate_r2.clone();
    assert!(until(20, || g2.state() == "done").await, "{}", gate_r2.state());
    assert_eq!(gate_r2.rec().can_message, vec![wa.id.clone()]);
    assert_eq!(wa.rec().can_message, vec![gate_r2.id.clone()]);
    assert!(wb.rec().can_message.is_empty(), "rotated prev must clear can_message");
    assert!(wb.rec().peer_turns.is_empty(), "rotated prev must clear peer_turns");
    assert_eq!(gate_r2.rec().max_peer_turns, Some(2));
    assert_eq!(gate_r2.rec().peer_turns.get(&wa.id).copied(), Some(1));
    assert_eq!(wa.rec().peer_turns.get(&gate_r2.id).copied(), Some(1));
    assert!(gate_r2.rec().task.contains("hop 2/2"), "{}", gate_r2.rec().task);

    // Concurrent double-rotate on the already-rotated (archived) gate is rejected cleanly.
    let double_rot = pool.rotate(&wb, "dup".into(), None, 5, true).await.err().unwrap();
    assert!(double_rot.contains("archived"), "{double_rot}");
    assert!(pool.find("gate-r3").is_none(), "double-rotate must not spawn gate-r3");

    // Hop 3 hits max_peer_turns (2/2), rejects, and escalates urgently to dispatcher.
    wakes.lock().unwrap().clear();
    gate_r2
        .send("!call shikigami message_peer {\"worker\": \"builder\", \"text\": \"loop again\"}", None, vec![])
        .await
        .unwrap();
    assert!(until(20, || !said(&g2).is_empty() && g2.state() == "done").await, "{:?}", said(&gate_r2));
    let last_reply = said(&gate_r2).last().unwrap().clone();
    let hop3_res: Value = serde_json::from_str(&last_reply).unwrap();
    assert_eq!(hop3_res["isError"], true, "{hop3_res}");
    assert!(hop3_res["content"][0]["text"].as_str().unwrap().contains("limit reached (2/2"), "{hop3_res}");
    let wakes2 = wakes.clone();
    assert!(
        until(10, || wakes2.lock().unwrap().iter().any(|w| w.contains("max_peer_turns"))).await,
        "expected dispatcher escalation wake, got: {:?}",
        wakes.lock().unwrap()
    );

    pool.close_all().await;
    let _ = std::fs::remove_dir_all(&base);
}

/// Group channels: summon/tune membership, broadcast fan-out excluding sender, direct channel peer message, structured events, and cap escalation.
#[tokio::test(flavor = "multi_thread")]
async fn acp_group_channel_broadcast_direct_tune_and_cap_escalation() {
    let base = std::env::temp_dir().join(format!("seimei-acp-chan-{}", seimei_core::util::uuid4()));
    let (state, work, fake) = (base.join("state"), base.join("work"), base.join("fake"));
    for d in [&state, &work, &fake] {
        std::fs::create_dir_all(d).unwrap();
    }
    let events = Arc::new(EventLog::open(&state.join("events.jsonl")).unwrap());
    let approvals = Arc::new(Approvals::new(events.clone()));
    let plugins =
        Arc::new(Plugins::load_at(&toml::Table::new(), &state, env!("CARGO_BIN_EXE_seimei"), &seimei::BUILTINS));
    let parts = Parts {
        events: events.clone(),
        board: Arc::new(Mutex::new(Board::open(&state.join("tasks.json"), Some(events.clone())))),
        usage: Arc::new(Usage::new(&state, Some(events.clone()))),
        approvals: approvals.clone(),
        audit: Arc::new(Audit::new(&state)),
        terminal: String::new(),
        plugins,
    };
    let pool = Pool::new(&state, "default", "test machine", parts).unwrap();
    let wakes: Arc<Mutex<Vec<String>>> = Arc::default();
    let notes: Arc<Mutex<Vec<String>>> = Arc::default();
    struct Spy {
        wakes: Arc<Mutex<Vec<String>>>,
        notes: Arc<Mutex<Vec<String>>>,
    }
    impl seimei_core::workers::Listener for Spy {
        fn wake(&self, text: &str) {
            self.wakes.lock().unwrap().push(text.to_string());
        }
        fn note(&self, text: &str, _key: Option<&str>) {
            self.notes.lock().unwrap().push(text.to_string());
        }
        fn rate_limit(&self, _info: &Value, _harness: &str, _who: &str, _session: &str) {}
        fn session_id(&self) -> Option<String> {
            None
        }
    }
    let _ = pool.dispatcher.set(Arc::new(Spy { wakes: wakes.clone(), notes: notes.clone() }));
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..").canonicalize().unwrap();
    let agent = Agent {
        command: root.join("tests/fakes/acp.py").display().to_string(),
        args: vec![],
        env: vec![
            ("FAKE_ACP_DIR".into(), fake.display().to_string()),
            ("FAKE_ACP_LOG".into(), fake.join("log.jsonl").display().to_string()),
        ],
        protocol: "acp".into(),
        ..Agent::default()
    };
    pool.agents.set(BTreeMap::from([("fake".to_string(), agent)])).unwrap();
    tokio::spawn(pool.plugins.clone().listen(approvals.clone()));
    let socket = state.join("plugins.sock");
    let s2 = socket.clone();
    assert!(until(5, || s2.exists()).await);

    let make = |name: &str, task: &str, channels: Vec<String>, max_channel_messages: Option<u32>| Summon {
        account: None,
        name: name.into(),
        task: task.into(),
        cwd: work.display().to_string(),
        model: String::new(),
        effort: None,
        context: "256k".into(),
        subagents: String::new(),
        project: None,
        link: None,
        tools: vec![],
        mode: None,
        harness: Some("acp:fake".into()),
        worktree: None,
        base_ref: None,
        quiet: false,
        ephemeral: false,
        timeout_mins: None,
        handoff_from: None,
        role: None,
        can_message: vec![],
        max_peer_turns: None,
        channels,
        max_channel_messages,
        ..Default::default()
    };

    // alpha and beta join #team-x on summon (cap 2); gamma starts outside any channel.
    let alpha = pool.summon(make("alpha", "!tools shikigami", vec!["#Team-X".into()], Some(2))).await.unwrap();
    let beta = pool.summon(make("beta", "!tools shikigami", vec!["team-x".into()], None)).await.unwrap();
    let gamma = pool.summon(make("gamma", "!tools shikigami", vec![], None)).await.unwrap();
    let (a2, b2, g2) = (alpha.clone(), beta.clone(), gamma.clone());
    assert!(until(20, || said(&a2).len() == 1 && a2.state() == "done").await, "{:?}", said(&alpha));
    assert!(until(20, || said(&b2).len() == 1 && b2.state() == "done").await, "{:?}", said(&beta));
    assert!(until(20, || said(&g2).len() == 1 && g2.state() == "done").await, "{:?}", said(&gamma));

    let tool_names = |reply: &str| -> Vec<String> {
        let v: Value = serde_json::from_str(reply).unwrap();
        v["tools"].as_array().unwrap().iter().filter_map(|t| t["name"].as_str().map(String::from)).collect()
    };
    let a_tools = tool_names(&said(&alpha)[0]);
    let g_tools = tool_names(&said(&gamma)[0]);
    assert!(a_tools.iter().any(|n| n == "message_peer"), "{a_tools:?}");
    assert!(a_tools.iter().any(|n| n == "broadcast_channel"), "{a_tools:?}");
    assert!(!g_tools.iter().any(|n| n == "message_peer"), "{g_tools:?}");
    assert!(!g_tools.iter().any(|n| n == "broadcast_channel"), "{g_tools:?}");

    // gamma joins #team-x via tune and sees both channel tools on its next turn.
    gamma.tune(None, None, None, Some(vec!["team-x".into()]), None, "seimei").await.unwrap();
    gamma.send("!tools shikigami", None, vec![]).await.unwrap();
    assert!(until(20, || said(&g2).len() == 2 && g2.state() == "done").await, "{:?}", said(&gamma));
    let g_tools2 = tool_names(&said(&gamma)[1]);
    assert!(g_tools2.iter().any(|n| n == "message_peer"), "{g_tools2:?}");
    assert!(g_tools2.iter().any(|n| n == "broadcast_channel"), "{g_tools2:?}");

    // Wait past startup batch flush, clear wakes/notes, then broadcast msg 1 from alpha -> #team-x.
    tokio::time::sleep(Duration::from_millis(3300)).await;
    wakes.lock().unwrap().clear();
    notes.lock().unwrap().clear();
    let ev_start = events.after(0).len();
    alpha
        .send("!call shikigami broadcast_channel {\"channel\": \"team-x\", \"text\": \"hello swarm\"}", None, vec![])
        .await
        .unwrap();
    assert!(until(20, || said(&a2).len() == 2 && a2.state() == "done").await, "{:?}", said(&alpha));
    assert!(until(20, || said(&b2).len() == 2 && b2.state() == "done").await, "{:?}", said(&beta));
    assert!(until(20, || said(&g2).len() == 3 && g2.state() == "done").await, "{:?}", said(&gamma));
    let bc1_res: Value = serde_json::from_str(&said(&alpha)[1]).unwrap();
    assert_ne!(bc1_res["isError"], true, "{bc1_res}");
    // Sender excluded; both beta and gamma received the broadcast with channel metadata.
    assert!(
        !alpha.log.after(0).iter().any(|e| e["type"] == "user" && e["from_worker"] == alpha.id),
        "sender must not receive its own broadcast"
    );
    for peer in [&beta, &gamma] {
        assert!(
            peer.log.after(0).iter().any(|e| {
                e["type"] == "user"
                    && e["from_worker"] == alpha.id
                    && e["channel"] == "team-x"
                    && e["peer_hop"] == 1
                    && e["peer_cap"] == 2
            }),
            "{} missing broadcast event: {:?}",
            peer.name(),
            peer.log.after(0)
        );
    }
    let ch_events = &events.after(0)[ev_start..];
    assert!(
        ch_events.iter().any(|e| {
            e["type"] == "channel_message"
                && e["lane"] == "t"
                && e["channel"] == "team-x"
                && e["from_worker"] == alpha.id
                && e["hop"] == 1
                && e["cap"] == 2
                && e["text"] == "hello swarm"
        }),
        "missing structured channel_message event: {ch_events:?}"
    );
    // Broadcast msg 2 via message_peer(worker="#team-x") from beta -> alpha & gamma.
    beta.send("!call shikigami message_peer {\"worker\": \"#team-x\", \"text\": \"ack from beta\"}", None, vec![])
        .await
        .unwrap();
    assert!(until(20, || said(&b2).len() == 3 && b2.state() == "done").await, "{:?}", said(&beta));
    assert!(until(20, || said(&a2).len() == 3 && a2.state() == "done").await, "{:?}", said(&alpha));
    assert!(until(20, || said(&g2).len() == 4 && g2.state() == "done").await, "{:?}", said(&gamma));
    let bc2_res: Value = serde_json::from_str(&said(&beta)[2]).unwrap();
    assert_ne!(bc2_res["isError"], true, "{bc2_res}");

    // Direct 1:1 message_peer between channel members without pairwise can_message emits peer_message with channel.
    let ev_direct = events.after(0).len();
    gamma
        .send("!call shikigami message_peer {\"worker\": \"alpha\", \"text\": \"direct ping\"}", None, vec![])
        .await
        .unwrap();
    assert!(until(20, || said(&g2).len() == 5 && g2.state() == "done").await, "{:?}", said(&gamma));
    assert!(until(20, || said(&a2).len() == 4 && a2.state() == "done").await, "{:?}", said(&alpha));
    let direct_evs = &events.after(0)[ev_direct..];
    assert!(
        direct_evs.iter().any(|e| {
            e["type"] == "peer_message"
                && e["lane"] == "t"
                && e["from_worker"] == gamma.id
                && e["to_worker"] == alpha.id
                && e["channel"] == "team-x"
                && e["text"] == "direct ping"
        }),
        "missing structured peer_message event: {direct_evs:?}"
    );

    // Broadcast msg 3 hits max_channel_messages (2/2), rejects, and escalates urgently to dispatcher.
    wakes.lock().unwrap().clear();
    gamma
        .send("!call shikigami broadcast_channel {\"channel\": \"team-x\", \"text\": \"one too many\"}", None, vec![])
        .await
        .unwrap();
    assert!(until(20, || said(&g2).len() == 6 && g2.state() == "done").await, "{:?}", said(&gamma));
    let cap_res: Value = serde_json::from_str(&said(&gamma)[5]).unwrap();
    assert_eq!(cap_res["isError"], true, "{cap_res}");
    assert!(cap_res["content"][0]["text"].as_str().unwrap().contains("limit reached (2/2)"), "{cap_res}");
    let wakes2 = wakes.clone();
    assert!(
        until(10, || wakes2.lock().unwrap().iter().any(|w| w.contains("max_channel_messages"))).await,
        "expected dispatcher escalation wake on channel cap, got: {:?}",
        wakes.lock().unwrap()
    );

    pool.close_all().await;
    let _ = std::fs::remove_dir_all(&base);
}
