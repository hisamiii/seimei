//! The dispatcher on the fake ACP agent in tests/fakes: the system prompt rides a new session's first prompt, a reply streams, a mid-turn message waits for the turn's end, images go as blocks.
//! A call made unasked lands in the audit log, one that asks raises a card, seimei's own tools answer through `seimei plugin seimei` (ask with the question card), a Stop cancels, and a restart loads the session.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

use seimei_core::workers::Agent;
use serde_json::{Value, json};

use crate::dispatcher::{after, saved, turn, until};

/// What the fake got and said, oldest first.
fn log(fake: &Path) -> Vec<Value> {
    let text = std::fs::read_to_string(fake.join("log.jsonl")).unwrap_or_default();
    text.lines().map(|l| serde_json::from_str::<Value>(l).unwrap()["msg"].clone()).collect()
}

/// The prompts the fake got: their text and their other blocks.
fn prompts(fake: &Path) -> Vec<(String, Vec<Value>)> {
    (log(fake).into_iter())
        .filter(|m| m["method"] == "session/prompt")
        .map(|m| {
            let blocks = m["params"]["prompt"].as_array().cloned().unwrap_or_default();
            let text = blocks.iter().filter_map(|b| b["text"].as_str()).collect();
            (text, blocks.into_iter().filter(|b| b["type"] != "text").collect())
        })
        .collect()
}

/// The dispatcher on the fake ACP agent; no_load: an agent that can neither load nor resume a session.
fn app(state: &Path, work: &Path, fake: &Path, no_load: bool) -> seimei_server::App {
    let app = crate::dispatcher::app_on(state, work, "harness = \"acp:fake\"");
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..").canonicalize().unwrap();
    let agent = Agent {
        command: root.join("tests/fakes/acp.py").display().to_string(),
        args: vec![],
        env: vec![
            ("FAKE_ACP_DIR".into(), fake.display().to_string()),
            ("FAKE_ACP_LOG".into(), fake.join("log.jsonl").display().to_string()),
            ("FAKE_ACP_EARLY_MCP".into(), "seimei".into()),
        ]
        .into_iter()
        .chain(no_load.then(|| ("FAKE_ACP_NO_LOAD".to_string(), "1".to_string())))
        .collect(),
        protocol: "acp".into(),
        ..Agent::default()
    };
    app.pool.agents.set(BTreeMap::from([("fake".to_string(), agent)])).unwrap();
    app
}

#[test]
fn dispatcher_on_the_fake_acp_agent() {
    let base = std::env::temp_dir().join(format!("seimei-dispatcher-acp-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    let (state, work, fake) = (base.join("state"), base.join("work"), base.join("fake"));
    for d in [&state, &work, &fake, &base.join("agent"), &base.join("cfg/seimei"), &base.join("run")] {
        std::fs::create_dir_all(d).unwrap();
    }
    let mut env = crate::env::Env::lock();
    env.set("CLAUDE_CONFIG_DIR", base.join("agent"));
    env.set("XDG_CONFIG_HOME", base.join("cfg"));
    env.set("XDG_RUNTIME_DIR", base.join("run"));
    let rt = tokio::runtime::Builder::new_multi_thread().enable_all().build().unwrap();
    rt.block_on(run(state, work.canonicalize().unwrap(), fake));
    drop(rt);
    let _ = std::fs::remove_dir_all(&base);
}

async fn run(state: PathBuf, work: PathBuf, fake: PathBuf) {
    let first = app(&state, &work, &fake, false);
    tokio::spawn(first.pool.plugins.clone().listen(first.approvals.clone()));
    let task = tokio::spawn(first.dispatcher.clone().run());

    // A new session: the system prompt comes first in its first prompt only, and the reply answers the message.
    let evs = turn(&first, "hello there").await;
    let asked = evs.iter().find(|e| e["type"] == "user").unwrap();
    let reply = evs.iter().find(|e| e["type"] == "assistant").unwrap();
    assert!(reply["text"].as_str().unwrap().starts_with("You said: "), "{reply}");
    assert_eq!((&reply["lane"], &reply["re"]), (&json!("c"), &asked["id"]));
    let got = prompts(&fake);
    assert!(got[0].0.starts_with(&first.dispatcher.prompt()), "{}", got[0].0);
    assert!(got[0].0.contains("hello there"));
    let sid = saved(&state).1;
    let new = log(&fake).into_iter().find(|m| m["result"]["sessionId"].is_string()).unwrap();
    assert_eq!(new["result"]["sessionId"], json!(sid), "the agent's session id is kept");

    // A reply streams in chunks and ends as one message; the next prompt has no system prompt.
    let evs = turn(&first, "!chunks").await;
    let reply = evs.iter().find(|e| e["type"] == "assistant").unwrap();
    assert_eq!(reply["text"], "one two three");
    assert!(prompts(&fake)[1].0.starts_with("!chunks"));

    // Thought chunks buffer into update events between tool calls and still flash thinking.
    let mut sub = first.events.subscribe();
    let evs = turn(&first, "!thinksteps").await;
    let mut saw_thinking = false;
    while let Ok(Some(e)) = tokio::time::timeout(Duration::from_millis(10), sub.recv()).await {
        if e["type"] == "thinking" {
            saw_thinking = true;
            break;
        }
    }
    assert!(saw_thinking, "first thought chunk flashes thinking");
    let seq: Vec<(&str, &str)> = evs
        .iter()
        .filter_map(|e| {
            let kind = e["type"].as_str()?;
            match kind {
                "update" | "assistant" => Some((kind, e["text"].as_str()?)),
                "tool" => Some((kind, e["name"].as_str()?)),
                _ => None,
            }
        })
        .collect();
    assert_eq!(
        seq,
        [
            ("update", "Checking the files."),
            ("tool", "Bash"),
            ("tool", "Bash"),
            ("update", "Wrapping up."),
            ("assistant", "All set."),
        ]
    );

    // A message sent mid-turn waits for the turn's end, then goes as a turn of its own.
    let from = first.events.last_id();
    first.dispatcher.send("!slow", &[], vec![], &[], None, None);
    assert!(until(20, || first.dispatcher.busy()).await);
    first.dispatcher.send("and then this", &[], vec![], &[], None, None);
    let both = |evs: &[Value]| evs.iter().filter(|e| e["type"] == "assistant").count() == 2;
    assert!(until(20, || both(&after(&first, from)) && !first.dispatcher.busy()).await, "{:?}", after(&first, from));
    let evs = after(&first, from);
    let users: Vec<&Value> = evs.iter().filter(|e| e["type"] == "user").collect();
    let replies: Vec<&Value> = evs.iter().filter(|e| e["type"] == "assistant").collect();
    assert_eq!(replies[0]["text"], "First half, second half.");
    assert!(replies[1]["text"].as_str().unwrap().contains("and then this"));
    assert_eq!((&replies[0]["re"], &replies[1]["re"]), (&users[0]["id"], &users[1]["id"]));
    let msgs = log(&fake);
    let slow = msgs
        .iter()
        .position(|m| {
            m["method"] == "session/prompt"
                && m["params"]["prompt"][0]["text"].as_str().is_some_and(|t| t.starts_with("!slow"))
        })
        .unwrap();
    let ended =
        slow + msgs[slow..].iter().position(|m| m["id"] == msgs[slow]["id"] && m["result"].is_object()).unwrap();
    let then = msgs
        .iter()
        .position(|m| {
            m["method"] == "session/prompt"
                && m["params"]["prompt"][0]["text"].as_str().is_some_and(|t| t.starts_with("and then this"))
        })
        .unwrap();
    assert!(then > ended, "the second prompt went before the first ended");

    // A photo goes as an image block.
    let from = first.events.last_id();
    first.dispatcher.send("look", &["a.png".into()], vec![("image/png".into(), "iVBORw0K".into())], &[], None, None);
    assert!(
        until(20, || after(&first, from).iter().any(|e| e["type"] == "assistant") && !first.dispatcher.busy()).await
    );
    let (text, blocks) = prompts(&fake).pop().unwrap();
    assert!(text.starts_with("look"), "{text}");
    assert_eq!(blocks, [json!({"type": "image", "mimeType": "image/png", "data": "iVBORw0K"})]);

    // A call the agent makes unasked is in the audit log.
    let evs = turn(&first, "!unasked ls -la").await;
    let tool = evs.iter().find(|e| e["type"] == "tool").unwrap();
    assert_eq!((&tool["name"], &tool["tool_id"]), (&json!("Bash"), &json!("call_u")));
    let audit = std::fs::read_to_string(state.join("audit.jsonl")).unwrap();
    let calls: Vec<Value> = audit.lines().map(|l| serde_json::from_str(l).unwrap()).collect();
    let call = calls.iter().find(|c| c["id"] == "call_u").expect("the call is audited");
    assert_eq!(
        (&call["who"], &call["tool"], &call["session"], &call["input"]),
        (&json!("seimei"), &json!("Bash"), &json!(sid), &json!(r#"{"command":"ls -la"}"#))
    );

    // A call that asks raises a card; allowed, it runs.
    let from = first.events.last_id();
    first.dispatcher.send("!tool touch x", &[], vec![], &[], None, None);
    assert!(until(20, || after(&first, from).iter().any(|e| e["type"] == "approval")).await);
    let card = after(&first, from).into_iter().find(|e| e["type"] == "approval").unwrap();
    assert_eq!((&card["who"], &card["tool"]), (&json!("seimei"), &json!("Bash")), "{card}");
    assert!(first.approvals.decide(card["aid"].as_str().unwrap(), true, None, None));
    assert!(
        until(20, || after(&first, from).iter().any(|e| e["type"] == "assistant") && !first.dispatcher.busy()).await
    );
    let ran = after(&first, from).into_iter().find(|e| e["type"] == "assistant").unwrap();
    assert_eq!(ran["text"], "Ran it (allow-once).");

    // seimei's own tools, from the agent's MCP server, which answers while the session opens too.
    let evs = turn(&first, "!early").await;
    let said = evs.iter().find(|e| e["type"] == "assistant").unwrap()["text"].as_str().unwrap().to_string();
    let early: Value = serde_json::from_str(&said).unwrap();
    assert!(early["tools"].as_array().is_some_and(|t| t.iter().any(|t| t["name"] == "tasks")), "{early}");
    let evs = turn(&first, "!call seimei tasks {}").await;
    let said = evs.iter().find(|e| e["type"] == "assistant").unwrap()["text"].as_str().unwrap().to_string();
    let result: Value = serde_json::from_str(&said).unwrap();
    assert!(result["content"].is_array() && result["isError"] != true, "{result}");

    // ask raises the question card, and the user's pick is its answer; the prompt names it in place of AskUserQuestion.
    assert!(got[0].0.contains("use mcp__seimei__ask: they get a card"));
    let from = first.events.last_id();
    let q = r#"{"question": "Blue or green?", "options": [{"label": "Blue"}, {"label": "Green"}]}"#;
    first.dispatcher.send(&format!("!call seimei ask {q}"), &[], vec![], &[], None, None);
    assert!(until(20, || after(&first, from).iter().any(|e| e["type"] == "approval")).await);
    let card = after(&first, from).into_iter().find(|e| e["type"] == "approval").unwrap();
    assert_eq!((&card["action"], &card["detail"]), (&json!("question"), &json!("Blue or green?")), "{card}");
    assert!(first.approvals.decide(card["aid"].as_str().unwrap(), true, Some("c1".into()), None));
    assert!(
        until(20, || after(&first, from).iter().any(|e| e["type"] == "assistant") && !first.dispatcher.busy()).await
    );
    let said = after(&first, from).into_iter().find(|e| e["type"] == "assistant").unwrap();
    let result: Value = serde_json::from_str(said["text"].as_str().unwrap()).unwrap();
    assert_eq!(result["content"][0]["text"], "The user picked: Green", "{result}");

    // A Stop cancels the running turn.
    let from = first.events.last_id();
    first.dispatcher.send("!wait", &[], vec![], &[], None, None);
    assert!(until(20, || first.dispatcher.busy()).await);
    tokio::time::sleep(Duration::from_millis(500)).await;
    first.dispatcher.interrupt();
    assert!(until(20, || !first.dispatcher.busy()).await);
    let stopped = after(&first, from).into_iter().find(|e| e["type"] == "system").unwrap();
    assert_eq!((&stopped["text"], &stopped["lane"]), (&json!("Stopped"), &json!("c")));

    // A restart loads the same session, and its first prompt carries no system prompt.
    // The first load crashes the agent: the retry loads it again rather than starting a new one.
    task.abort();
    let _ = task.await;
    drop(first);
    std::fs::write(fake.join("crash-next-load"), "").unwrap();
    let second = app(&state, &work, &fake, false);
    let task = tokio::spawn(second.dispatcher.clone().run());
    let evs = turn(&second, "back again").await;
    assert!(
        evs.iter().any(|e| e["type"] == "assistant" && e["text"].as_str().unwrap().starts_with("You said: back again"))
    );
    let loaded = log(&fake).into_iter().filter(|m| m["method"] == "session/load").collect::<Vec<_>>();
    assert_eq!(loaded.len(), 2);
    assert!(loaded.iter().all(|m| m["params"]["sessionId"] == json!(sid)));
    assert_eq!(saved(&state), ("acp:fake".to_string(), sid));
    task.abort();
    let _ = task.await;
}

#[test]
fn rollover_on_the_fake_acp_agent() {
    let base = std::env::temp_dir().join(format!("seimei-rollover-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    let (state, work, fake) = (base.join("state"), base.join("work"), base.join("fake"));
    for d in [&state, &work, &fake, &base.join("agent"), &base.join("cfg/seimei"), &base.join("run")] {
        std::fs::create_dir_all(d).unwrap();
    }
    let mut env = crate::env::Env::lock();
    env.set("CLAUDE_CONFIG_DIR", base.join("agent"));
    env.set("XDG_CONFIG_HOME", base.join("cfg"));
    env.set("XDG_RUNTIME_DIR", base.join("run"));
    let rt = tokio::runtime::Builder::new_multi_thread().enable_all().build().unwrap();
    rt.block_on(rollover(state, work.canonicalize().unwrap(), fake));
    drop(rt);
    let _ = std::fs::remove_dir_all(&base);
}

/// Start the dispatcher and wait until its session says it is new.
async fn started(app: &seimei_server::App) -> tokio::task::JoinHandle<()> {
    let from = app.events.last_id();
    let task = tokio::spawn(app.dispatcher.clone().run());
    let new = |e: &Value| e["type"] == "system" && e["text"].as_str().is_some_and(|t| t.starts_with("A new session"));
    assert!(until(20, || after(app, from).iter().any(new)).await, "{:?}", after(app, from));
    task
}

async fn rollover(state: PathBuf, work: PathBuf, fake: PathBuf) {
    let first = app(&state, &work, &fake, true);
    let task = tokio::spawn(first.dispatcher.clone().run());
    turn(&first, "remember blue").await;
    let (_, old) = saved(&state);

    // A planned restart on an agent that cannot load the session: a turn of its own writes the handoff, in the trajectory.
    // Asked during a turn, it waits for that turn to end.
    let from = first.events.last_id();
    first.dispatcher.send("!slow", &[], vec![], &[], None, None);
    assert!(until(20, || first.dispatcher.busy()).await);
    let h = tokio::spawn({
        let d = first.dispatcher.clone();
        async move { d.handoff().await }
    });
    // Deferred handoff emits handoff=start right away while the slow turn still runs.
    assert!(until(20, || after(&first, from).iter().any(|e| e.get("handoff") == Some(&json!("start")))).await);
    tokio::time::timeout(Duration::from_secs(20), h).await.unwrap().unwrap();
    let evs = after(&first, from);
    let marks: Vec<&Value> = evs.iter().filter_map(|e| e.get("handoff")).collect();
    assert_eq!(marks, [&json!("start"), &json!("done")], "{evs:?}");
    let reply = evs.iter().find(|e| e["type"] == "assistant" && e["lane"] == "t").unwrap();
    assert_eq!(reply["lane"], "t");
    let handoff = std::fs::read_to_string(state.join("handoff.md")).unwrap();
    assert!(handoff.starts_with("You said: [seimei] seimei restarts now"), "{handoff}");
    task.abort();
    let _ = task.await;
    drop(first);

    // The restart opens a new session, whose first prompt holds the prompt, the handoff and the block, then the message.
    let second = app(&state, &work, &fake, true);
    let task = started(&second).await;
    turn(&second, "back again").await;
    assert_ne!(saved(&state).1, old);
    let (text, _) = prompts(&fake).pop().unwrap();
    let at = |s: &str| text.find(s).unwrap_or_else(|| panic!("no {s} in {text}"));
    assert_eq!(at(&second.dispatcher.prompt()), 0);
    assert!(at("[seimei] Your last session's handoff") < at("[seimei] After compaction"));
    assert!(at("[seimei] After compaction") < at("back again"));
    assert!(!state.join("handoff.md").exists());
    turn(&second, "and on").await;
    assert!(prompts(&fake).pop().unwrap().0.starts_with("and on"));
    task.abort();
    let _ = task.await;
    drop(second);

    // A switched harness starts fresh: the other harness's id is never loaded, and the new session is seeded.
    let other = json!({"harness": "claude", "session": "from-another-harness"}); // lint: allow scoped-name
    std::fs::write(state.join("session.json"), other.to_string()).unwrap();
    let third = app(&state, &work, &fake, false);
    let task = started(&third).await;
    turn(&third, "hello again").await;
    assert!(!log(&fake).iter().any(|m| m["method"] == "session/load"));
    let (text, _) = prompts(&fake).pop().unwrap();
    assert!(text.starts_with(&third.dispatcher.prompt()) && text.contains("[seimei] After compaction"), "{text}");
    assert_eq!(saved(&state).0, "acp:fake");

    // An agent that loads sessions needs no handoff.
    let from = third.events.last_id();
    tokio::time::timeout(Duration::from_secs(5), third.dispatcher.handoff()).await.unwrap();
    assert!(!after(&third, from).iter().any(|e| e.get("handoff").is_some()));
    task.abort();
    let _ = task.await;
}

#[test]
fn steer_mid_turn_on_antigravity_acp() {
    let base = std::env::temp_dir().join(format!("seimei-steer-acp-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    let (state, work, fake) = (base.join("state"), base.join("work"), base.join("fake"));
    for d in [&state, &work, &fake, &base.join("agent"), &base.join("cfg/seimei"), &base.join("run")] {
        std::fs::create_dir_all(d).unwrap();
    }
    let mut env = crate::env::Env::lock();
    env.set("CLAUDE_CONFIG_DIR", base.join("agent"));
    env.set("XDG_CONFIG_HOME", base.join("cfg"));
    env.set("XDG_RUNTIME_DIR", base.join("run"));
    let rt = tokio::runtime::Builder::new_multi_thread().enable_all().build().unwrap();
    rt.block_on(run_steer(state, work.canonicalize().unwrap(), fake));
    drop(rt);
    let _ = std::fs::remove_dir_all(&base);
}

async fn run_steer(state: PathBuf, work: PathBuf, fake: PathBuf) {
    let d = crate::dispatcher::app_on(&state, &work, "harness = \"acp:steer\"");
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..").canonicalize().unwrap();
    let agent = Agent {
        command: root.join("tests/fakes/acp.py").display().to_string(),
        args: vec![],
        env: vec![
            ("FAKE_ACP_DIR".into(), fake.display().to_string()),
            ("FAKE_ACP_LOG".into(), fake.join("log.jsonl").display().to_string()),
            ("FAKE_ACP_STEER".into(), "1".into()),
        ],
        protocol: "acp".into(),
        ..Agent::default()
    };
    d.pool.agents.set(BTreeMap::from([("steer".to_string(), agent)])).unwrap();
    let task = tokio::spawn(d.dispatcher.clone().run());

    let from = d.events.last_id();
    d.dispatcher.send("!steertool", &[], vec![], &[], None, None);
    assert!(until(20, || after(&d, from).iter().any(|e| e["type"] == "tool" && e["tool_id"] == "call_s1")).await);
    assert!(d.dispatcher.busy());

    d.dispatcher.send("focus on tests", &[], vec![], &[], None, None);
    assert!(
        until(20, || after(&d, from).iter().any(|e| e["type"] == "assistant") && !d.dispatcher.busy()).await,
        "{:?}",
        after(&d, from)
    );
    let evs = after(&d, from);
    let users: Vec<&Value> = evs.iter().filter(|e| e["type"] == "user").collect();
    let replies: Vec<&Value> = evs.iter().filter(|e| e["type"] == "assistant").collect();
    assert_eq!(replies.len(), 1, "{evs:?}");
    assert_eq!(replies[0]["text"], "Steered: focus on tests");
    assert_eq!(replies[0]["re"], users[1]["id"]);

    // The steer prompt went while the first prompt was still open (before its RPC response).
    let msgs = log(&fake);
    let first_idx = msgs.iter().position(|m| m["method"] == "session/prompt").unwrap();
    let first_id = &msgs[first_idx]["id"];
    let first_done = msgs.iter().position(|m| &m["id"] == first_id && m["result"].is_object()).unwrap();
    let second_idx = first_idx + 1 + msgs[first_idx + 1..].iter().position(|m| m["method"] == "session/prompt").unwrap();
    assert!(second_idx < first_done, "steer prompt waited for the first prompt to end");

    task.abort();
    let _ = task.await;
}

#[test]
fn dispatcher_and_shikigami_share_one_acp_process() {
    let base = std::env::temp_dir().join(format!("seimei-disp-mux-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    let (state, work, wwork, fake) =
        (base.join("state"), base.join("work"), base.join("worker-work"), base.join("fake"));
    for d in [&state, &work, &wwork, &fake, &base.join("agent"), &base.join("cfg/seimei"), &base.join("run")] {
        std::fs::create_dir_all(d).unwrap();
    }
    let mut env = crate::env::Env::lock();
    env.set("CLAUDE_CONFIG_DIR", base.join("agent"));
    env.set("XDG_CONFIG_HOME", base.join("cfg"));
    env.set("XDG_RUNTIME_DIR", base.join("run"));
    let rt = tokio::runtime::Builder::new_multi_thread().enable_all().build().unwrap();
    rt.block_on(run_shared(state, work.canonicalize().unwrap(), wwork.canonicalize().unwrap(), fake));
    drop(rt);
    let _ = std::fs::remove_dir_all(&base);
}

async fn run_shared(state: PathBuf, work: PathBuf, wwork: PathBuf, fake: PathBuf) {
    let app = crate::dispatcher::app_on(&state, &work, "harness = \"acp:mux\"");
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..").canonicalize().unwrap();
    let agent = Agent {
        command: root.join("tests/fakes/acp.py").display().to_string(),
        args: vec![],
        env: vec![
            ("FAKE_ACP_DIR".into(), fake.display().to_string()),
            ("FAKE_ACP_LOG".into(), fake.join("log.jsonl").display().to_string()),
            ("FAKE_ACP_MUX".into(), "1".into()),
        ],
        protocol: "acp".into(),
        ..Agent::default()
    };
    app.pool.agents.set(BTreeMap::from([("mux".to_string(), agent)])).unwrap();
    tokio::spawn(app.pool.plugins.clone().listen(app.approvals.clone()));
    let task = tokio::spawn(app.dispatcher.clone().run());

    // Start the dispatcher session first, then summon a shikigami in its folder and one in another folder.
    let evs = turn(&app, "dispatcher ready").await;
    assert!(evs.iter().any(|e| e["type"] == "assistant" && e["text"].as_str().unwrap().contains("dispatcher ready")));

    let summon = |name: &str, cwd: &Path| seimei_core::workers::Summon {
        account: None,
        name: name.into(),
        task: "!pwd".into(),
        cwd: cwd.display().to_string(),
        model: String::new(),
        effort: None,
        context: "256k".into(),
        subagents: String::new(),
        project: None,
        link: None,
        tools: vec![],
        mode: None,
        harness: Some("acp:mux".into()),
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
    };
    let (w, other) = tokio::join!(app.pool.summon(summon("muxw", &work)), app.pool.summon(summon("muxo", &wwork)));
    let (w, other) = (w.unwrap(), other.unwrap());
    let (w2, other2) = (w.clone(), other.clone());
    assert!(until(20, || w2.state() == "done" && other2.state() == "done").await, "{} {}", w.state(), other.state());
    // Each process runs in its sessions' folder, so the agent sees no other folder as a workspace.
    assert_eq!(w.rec().result, work.display().to_string());
    assert_eq!(other.rec().result, wwork.display().to_string());

    // Closing the shikigami sends session/close for the shikigami only; the dispatcher keeps working on the same process.
    let worker_sid = w.rec().session_id;
    w.let_go().await;
    let evs = turn(&app, "!call seimei tasks {}").await;
    let said = evs.iter().find(|e| e["type"] == "assistant").unwrap()["text"].as_str().unwrap().to_string();
    let result: Value = serde_json::from_str(&said).unwrap();
    assert!(result["content"].is_array() && result["isError"] != true, "{result}");

    let raw = std::fs::read_to_string(fake.join("log.jsonl")).unwrap();
    let lines: Vec<Value> = raw.lines().map(|l| serde_json::from_str(l).unwrap()).collect();
    let pids_in = |cwd: &Path| -> std::collections::HashSet<i64> {
        let opened = lines.iter().filter(|l| l["dir"] == "in" && l["msg"]["method"] == "session/new");
        opened
            .filter(|l| l["msg"]["params"]["cwd"] == cwd.display().to_string())
            .filter_map(|l| l["pid"].as_i64())
            .collect()
    };
    let (here, there) = (pids_in(&work), pids_in(&wwork));
    let opened = lines.iter().filter(|l| l["dir"] == "in" && l["msg"]["method"] == "session/new").count();
    assert_eq!(opened, 3, "the dispatcher and both shikigami opened a session");
    assert_eq!(here.len(), 1, "dispatcher and the shikigami in its folder share one ACP process");
    assert_eq!(there.len(), 1);
    assert!(here.is_disjoint(&there), "a shikigami in another folder runs on its own process");
    let inits = lines.iter().filter(|l| l["dir"] == "in" && l["msg"]["method"] == "initialize").count();
    assert_eq!(inits, 2);
    assert!(
        lines.iter().any(|l| {
            l["dir"] == "in"
                && l["msg"]["method"] == "session/close"
                && l["msg"]["params"]["sessionId"] == worker_sid
        }),
        "session/close sent for the shikigami"
    );

    app.dispatcher.close().await;
    app.pool.close_all().await;
    app.pool.acp.close_all().await;
    let _ = task.await;
}
