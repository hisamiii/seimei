//! Adopting the user's `agy` sessions: a fake interactive `agy` holds a presence lock, and the shikigami runs on tests/fakes/acp.py as the configured `agy` agent.
//! Only the test's own processes are signalled; no real `agy` and no model.

use std::collections::BTreeMap;
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use seimei_core::adopt::{Adopter, Wish};
use seimei_core::agy;
use seimei_core::approvals::Approvals;
use seimei_core::audit::Audit;
use seimei_core::events::EventLog;
use seimei_core::plugins::Plugins;
use seimei_core::tasks::Board;
use seimei_core::usage::Usage;
use seimei_core::workers::{Agent, Parts, Pool};
use serde_json::{Value, json};

use crate::shikigami::{root, until};

/// An interactive `agy` as the session scan sees it: argv[0] `agy`, its presence lock open, in cwd.
fn tui(app: &Path, sid: &str, cwd: &Path) -> Child {
    let lock = app.join("presence").join(format!("{sid}.lock"));
    Command::new("bash")
        .args(["-c", "exec 3>>\"$0\"; exec -a agy sleep 600"])
        .arg(&lock)
        .current_dir(cwd)
        .env_remove("KITTY_WINDOW_ID")
        .env_remove("KITTY_LISTEN_ON")
        .stdin(Stdio::null())
        .spawn()
        .unwrap()
}

fn row(pool: &Pool, sid: &str) -> Option<Value> {
    pool.user_sessions().into_iter().find(|r| r["pid"] == json!(agy::key(sid)))
}

fn lines(path: &Path) -> Vec<Value> {
    let text = std::fs::read_to_string(path).unwrap_or_default();
    text.lines().map(|l| serde_json::from_str(l).unwrap()).collect()
}

/// A transcript step as `agy` writes it.
fn step(i: u64, kind: &str, text: &str) -> String {
    let at = format!("2026-11-28T12:00:{i:02}Z");
    json!({"step_index": i, "type": kind, "status": "DONE", "created_at": at, "content": text}).to_string() + "\n"
}

/// Ended by a signal (SIGTERM from adopt), as a child the test reaps.
async fn ended(c: &mut Child) -> Option<i32> {
    for _ in 0..200 {
        if let Some(st) = c.try_wait().unwrap() {
            return Some(std::os::unix::process::ExitStatusExt::signal(&st).unwrap_or(0));
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    None
}

#[tokio::test(flavor = "multi_thread")]
async fn adopt_agy_sessions() {
    let base = std::env::temp_dir().join(format!("seimei-adopt-agy-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    let (state, work, fake, app, bin) =
        (base.join("state"), base.join("work"), base.join("fake"), base.join("agy"), base.join("bin"));
    for d in [&state, &work, &fake, &app.join("presence"), &bin, &base.join("cfg/seimei"), &base.join("claude")] {
        std::fs::create_dir_all(d).unwrap();
    }
    let work = work.canonicalize().unwrap();
    // The agent is named agy, as the user's `agy acp` entry in config is.
    std::os::unix::fs::symlink(root().join("tests/fakes/acp.py"), bin.join("agy")).unwrap();
    // A terminal that notes what it was asked to open.
    let term = bin.join("term");
    std::fs::write(&term, format!("#!/bin/sh\nprintf '%s\\n' \"$@\" > {}\n", base.join("opened").display())).unwrap();
    std::fs::set_permissions(&term, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    let mut env = crate::env::Env::lock();
    env.set("XDG_CONFIG_HOME", base.join("cfg"));
    env.set("CLAUDE_CONFIG_DIR", base.join("claude"));
    env.set("ANTIGRAVITY_APP_DATA_DIR", &app);

    let events = Arc::new(EventLog::open(&state.join("events.jsonl")).unwrap());
    let approvals = Arc::new(Approvals::new(events.clone()));
    let parts = Parts {
        events: events.clone(),
        board: Arc::new(Mutex::new(Board::open(&state.join("tasks.json"), Some(events.clone())))),
        usage: Arc::new(Usage::new(&state, Some(events.clone()))),
        approvals: approvals.clone(),
        audit: Arc::new(Audit::new(&state)),
        terminal: format!("{} {{cwd}} {{title}}", term.display()),
        plugins: Arc::new(Plugins::load_at(&toml::Table::new(), &state, "seimei", &[])),
    };
    let pool = Pool::new(&state, "default", "test machine", parts).unwrap();
    let adopter = Adopter::new(pool.clone(), approvals.clone(), &state);

    // Cards: approved, each kept.
    let cards = Arc::new(Mutex::new(Vec::<Value>::new()));
    let (ev, a, got) = (events.clone(), approvals.clone(), cards.clone());
    tokio::spawn(async move {
        let mut q = ev.subscribe();
        while let Some(e) = q.recv().await {
            if e["type"] == "approval" && e["aid"].is_string() {
                got.lock().unwrap().push((*e).clone());
                tokio::time::sleep(Duration::from_millis(100)).await;
                a.decide(e["aid"].as_str().unwrap(), true, None, None);
            }
        }
    });

    // The user's session, and the conversation the agent has saved for it.
    let sid = "0a1b2c3d-0000-4000-8000-00000000a001";
    let history = json!({"cwd": work, "history": [["agent_message_chunk", "the earlier answer"]]});
    std::fs::create_dir_all(fake.join("sessions")).unwrap();
    std::fs::write(fake.join(format!("sessions/{sid}.json")), history.to_string()).unwrap();
    let mut user = tui(&app, sid, &work);
    let p = pool.clone();
    assert!(until(10, || row(&p, sid).is_some()).await, "the scan lists the fake agy session");
    let r = row(&pool, sid).unwrap();
    let (key, holder) = (agy::key(sid), user.id() as i64);
    assert_eq!(
        (r["kind"].as_str(), r["holder"].as_i64(), r["status"].as_str()),
        (Some("agy"), Some(holder), Some("idle"))
    );
    assert!(r["proc_start"].is_string(), "{r}");
    assert_ne!(key, holder, "the row's pid is a key, not the process");
    assert_eq!(r["adoptable"], false, "no agent runs agy yet");
    let on = |kind: &str| pool.adopt_harness(kind).map(|o| o.map(|(h, _)| h));
    assert_eq!(on("interactive"), Ok(None), "the harness's own sessions stay on it");
    assert!(on("vibe").is_err_and(|e| e.contains("cannot become a shikigami")));

    // No agent for agy in config: refused before any card, and the session runs on.
    let said = adopter.request(&key.to_string(), "now", Wish::default()).await.unwrap();
    assert!(said.contains("no ACP agent in config [agents] runs agy"), "{said}");
    assert!(cards.lock().unwrap().is_empty());
    assert!(user.try_wait().unwrap().is_none());

    let agent = Agent {
        command: bin.join("agy").display().to_string(),
        env: vec![
            ("FAKE_ACP_DIR".into(), fake.display().to_string()),
            ("FAKE_ACP_LOG".into(), fake.join("log.jsonl").display().to_string()),
            ("FAKE_ACP_PRESENCE".into(), app.join("presence").display().to_string()),
        ],
        protocol: "acp".into(),
        model: Some("fast-model".into()),
        models: vec!["fast-model".into(), "deep-model".into()],
        ..Agent::default()
    };
    pool.agents.set(BTreeMap::from([("agy".to_string(), agent)])).unwrap();
    assert_eq!(row(&pool, sid).unwrap()["adoptable"], true);
    assert_eq!(on("agy"), Ok(Some("acp:agy".into())));
    // A model the agent does not have: refused before the card too.
    let wish = Wish { model: "nope".into(), ..Wish::default() };
    let said = adopter.request(&key.to_string(), "now", wish).await.unwrap();
    assert_eq!(said, "Not adopted: model for acp:agy is one of fast-model, deep-model.");
    assert!(cards.lock().unwrap().is_empty());

    // Approved: the user's agy ends first (its real pid), then the agent loads the same conversation in its folder.
    let wish = Wish { model: "deep-model".into(), ..Wish::default() };
    let said = adopter.request(r["name"].as_str().unwrap(), "now", wish).await.unwrap();
    assert!(said.starts_with(&format!("adopted session \"{}\" as shikigami", r["name"].as_str().unwrap())), "{said}");
    assert!(said.contains(" on acp:agy") && said.contains(&format!("its Antigravity (pid {holder}) ended")), "{said}");
    let card = cards.lock().unwrap()[0].clone();
    let detail = card["detail"].as_str().unwrap_or_default().to_string() + &card.to_string();
    assert!(detail.contains(&format!("pid {holder}")) && !detail.contains(&key.to_string()), "{card}");
    assert!(detail.contains("on acp:agy"), "{card}");
    assert_eq!(ended(&mut user).await, Some(libc::SIGTERM), "the holder got SIGTERM");
    let loads = lines(&fake.join("loads.jsonl"));
    assert_eq!(loads, [json!({"sid": sid, "cwd": work, "held": false})], "loaded once, after the user's agy let go");
    let w = pool.all().into_iter().find(|w| w.rec().session_id == sid).expect("its shikigami");
    let rec = w.rec();
    assert_eq!((rec.harness.as_deref(), rec.model.as_str(), rec.started), (Some("acp:agy"), "deep-model", true));
    assert_eq!((rec.cwd.as_str(), rec.adopted.as_deref()), (work.to_str().unwrap(), r["name"].as_str()));
    let w2 = w.clone();
    assert!(until(20, || w2.state() == "done").await, "{}", w.state());
    // Its first prompt carries the shikigami prompt, which a loaded session never had.
    let prompts: Vec<String> = (lines(&fake.join("log.jsonl")).iter())
        .filter(|l| l["dir"] == "in" && l["msg"]["method"] == "session/prompt")
        .map(|l| l["msg"]["params"]["prompt"].to_string())
        .collect();
    assert!(prompts.len() == 1 && prompts[0].contains("seimei adopted you"), "{prompts:?}");
    assert!(prompts[0].contains(&format!("You are `{}`", w.name())), "{}", prompts[0]);
    // Its own now: the session list leaves it out, and adopting it again finds nothing.
    assert!(row(&pool, sid).is_none());
    let said = adopter.request(&key.to_string(), "now", Wish::default()).await.unwrap();
    assert!(said.starts_with("No session of the user's"), "{said}");

    // Take over: it opens in a terminal as `agy --conversation <id>` in its folder.
    let said = adopter.release(&w, false).await.unwrap();
    assert!(said.starts_with("released shikigami"), "{said}");
    assert_eq!(w.state(), "released");
    let opened = base.join("opened");
    assert!(until(10, || std::fs::read_to_string(&opened).is_ok_and(|t| t.ends_with('\n'))).await);
    let opened = std::fs::read_to_string(&opened).unwrap();
    let want = [work.to_str().unwrap(), &w.name(), &bin.join("agy").display().to_string(), "--conversation", sid];
    assert_eq!(opened.lines().collect::<Vec<_>>(), want);
    // The user's agy on it again (the fake terminal opened none): Hand off brings back the same shikigami.
    let mut back = tui(&app, sid, &work);
    let p = pool.clone();
    assert!(until(10, || row(&p, sid).is_some()).await, "a released session is the user's again");
    let said = adopter.request(&key.to_string(), "now", Wish::default()).await.unwrap();
    assert!(said.contains(&format!("as shikigami {} ({})", w.name(), w.id)), "{said}");
    assert_eq!(ended(&mut back).await, Some(libc::SIGTERM));
    assert_ne!(w.state(), "released");
    assert_eq!(lines(&fake.join("loads.jsonl")).len(), 2);

    // A busy session waits for its idle; adopt-pending.json keeps its real process for a restart.
    let busy = "0a1b2c3d-0000-4000-8000-00000000a002";
    std::fs::write(fake.join(format!("sessions/{busy}.json")), json!({"cwd": work, "history": []}).to_string())
        .unwrap();
    let logs = app.join(format!("brain/{busy}/.system_generated/logs"));
    std::fs::create_dir_all(&logs).unwrap();
    std::fs::write(logs.join("transcript.jsonl"), step(0, "USER_INPUT", "a long job")).unwrap();
    let mut slow = tui(&app, busy, &work);
    let p = pool.clone();
    assert!(until(10, || row(&p, busy).is_some_and(|r| r["status"] == "busy")).await);
    let (bkey, bholder) = (agy::key(busy), slow.id() as i64);
    let said = adopter.request(&bkey.to_string(), "idle", Wish::default()).await.unwrap();
    assert!(said.starts_with("Approved.") && said.contains("busy"), "{said}");
    let pending: Value =
        serde_json::from_str(&std::fs::read_to_string(state.join("adopt-pending.json")).unwrap()).unwrap();
    let kept = &pending[bkey.to_string()]["s"];
    assert_eq!((kept["holder"].as_i64(), kept["proc_start"].is_string()), (Some(bholder), true), "{pending}");
    assert!(slow.try_wait().unwrap().is_none(), "a busy session runs on");
    let mut done = step(0, "USER_INPUT", "a long job");
    done += &step(1, "PLANNER_RESPONSE", "All done.");
    std::fs::write(logs.join("transcript.jsonl"), done).unwrap();
    assert_eq!(ended(&mut slow).await, Some(libc::SIGTERM), "adopted at its idle");
    let p = pool.clone();
    assert!(until(20, || p.all().iter().any(|w| w.rec().session_id == busy)).await);
    let st = state.clone();
    assert!(until(10, || std::fs::read_to_string(st.join("adopt-pending.json")).is_ok_and(|t| t.trim() == "{}")).await);

    for w in pool.all() {
        w.stop().await;
    }
    drop(env);
    let _ = std::fs::remove_dir_all(&base);
}
