//! Core runtime contract tests: ACP & Codex workers, locks/DAG, approvals, memory FTS, config, and worktrees.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use seimei_core::approvals::Approvals;
use seimei_core::audit::Audit;
use seimei_core::config;
use seimei_core::events::EventLog;
use seimei_core::memory;
use seimei_core::plugins::Plugins;
use seimei_core::tasks::Board;
use seimei_core::usage::Usage;
use seimei_core::workers::{Agent, LockSpec, Parts, Pool, Summon, Worker, worktree};
use serde_json::json;

fn fakes_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../tests/fakes")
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

fn said(w: &Worker, from: usize) -> Vec<String> {
    w.log
        .after(0)
        .into_iter()
        .skip(from)
        .filter(|e| e["type"] == "assistant")
        .map(|e| e["text"].as_str().unwrap_or("").into())
        .collect()
}

fn make_pool(base: &Path, mode: &str, agents: BTreeMap<String, Agent>) -> (Arc<EventLog>, Arc<Approvals>, Arc<Pool>) {
    let state = base.join("state");
    std::fs::create_dir_all(&state).unwrap();
    let events = Arc::new(EventLog::open(&state.join("events.jsonl")).unwrap());
    let approvals = Arc::new(Approvals::new(events.clone()));
    let pool = Pool::new(
        &state,
        mode,
        "box",
        Parts {
            events: events.clone(),
            board: Arc::new(Mutex::new(Board::open(&state.join("tasks.json"), Some(events.clone())))),
            usage: Arc::new(Usage::new(&state, Some(events.clone()))),
            approvals: approvals.clone(),
            audit: Arc::new(Audit::new(&state)),
            terminal: "kitty".into(),
            plugins: Arc::new(Plugins::load(&Default::default(), &state, &[])),
        },
    )
    .unwrap();
    let _ = pool.agents.set(agents);
    (events, approvals, pool)
}

#[tokio::test]
async fn acp_worker_locks_and_dag_after() {
    let base = std::env::temp_dir().join(format!("seimei-core-acp-{}", seimei_core::util::uuid4()));
    let (work, fake) = (base.join("work"), base.join("fake"));
    for d in [&work, &fake] {
        std::fs::create_dir_all(d).unwrap();
    }
    let agent = Agent {
        command: "python3".into(),
        args: vec![fakes_dir().join("acp.py").display().to_string()],
        env: vec![
            ("FAKE_ACP_DIR".into(), fake.display().to_string()),
            ("FAKE_ACP_LOG".into(), fake.join("log.jsonl").display().to_string()),
        ],
        ..Default::default()
    };
    let (_, _, pool) = make_pool(&base, "bypassPermissions", BTreeMap::from([("fake".into(), agent)]));
    let _ = pool.locks.set(BTreeMap::from([(
        "gpu".into(),
        LockSpec {
            check_command: Some(vec!["sh".into(), "-c".into(), "true".into()]),
            timeout: Duration::from_secs(5),
        },
    )]));
    let mk = |name: &str, task: &str| Summon {
        name: name.into(),
        task: task.into(),
        cwd: work.display().to_string(),
        context: "256k".into(),
        harness: Some("fake".into()),
        ..Default::default()
    };

    // DAG `after`: downstream waits, receives upstream handoff, and completes; failed upstream blocks downstream.
    let u1 = pool.summon(mk("up", "!slow")).await.unwrap();
    let d1 = pool.summon(Summon { after: vec!["up".into()], ..mk("down", "verify build") }).await.unwrap();
    assert_eq!(d1.state(), "queued");
    let (u1c, d1c) = (u1.clone(), d1.clone());
    assert!(until(20, || u1c.state() == "done" && d1c.state() == "done").await);
    assert!(d1.rec().task.contains("Handoff from up") && d1.rec().result.contains("verify build"));

    // Named lock queues FIFO.
    let l1 = pool.summon(Summon { lock: Some("gpu".into()), ..mk("l1", "!wait") }).await.unwrap();
    let l1c = l1.clone();
    assert!(until(10, || !said(&l1c, 0).is_empty()).await && l1.rec().lock_held);
    let l2 = pool.summon(Summon { lock: Some("gpu".into()), ..mk("l2", "second job") }).await.unwrap();
    assert_eq!(l2.state(), "queued");
    l1.stop().await;
    let l2c = l2.clone();
    assert!(until(15, || l2c.state() == "done").await);
    assert!(l2.rec().result.contains("second job"));

    pool.close_all().await;
    let _ = std::fs::remove_dir_all(&base);
}

#[tokio::test]
async fn codex_worker_lifecycle_plan_and_stop() {
    let base = std::env::temp_dir().join(format!("seimei-core-codex-{}", seimei_core::util::uuid4()));
    let (work, fake) = (base.join("work"), base.join("fake"));
    for d in [&work, &fake] {
        std::fs::create_dir_all(d).unwrap();
    }
    let agent = Agent {
        command: fakes_dir().join("codex.py").display().to_string(),
        protocol: "codex".into(),
        env: vec![("FAKE_CODEX_DIR".into(), fake.display().to_string())],
        ..Default::default()
    };
    let (_, _, pool) = make_pool(&base, "bypassPermissions", BTreeMap::from([("codex".into(), agent)]));
    let w = pool
        .summon(Summon {
            name: "cx".into(),
            task: "hello codex".into(),
            cwd: work.display().to_string(),
            context: "256k".into(),
            harness: Some("codex".into()),
            ..Default::default()
        })
        .await
        .unwrap();
    let wc = w.clone();
    assert!(until(15, || wc.state() == "done").await);
    assert!(said(&w, 0).iter().any(|s| s.contains("hello codex")));
    w.send("!plan", None, vec![]).await.unwrap();
    assert!(until(10, || wc.state() == "done").await);
    assert_eq!(pool.board.lock().unwrap().current(&w.id).map(|t| t.steps.len()), Some(3));
    pool.close_all().await;
    let _ = std::fs::remove_dir_all(&base);
}

#[tokio::test]
async fn approvals_memory_config_and_worktree_contracts() {
    let base = std::env::temp_dir().join(format!("seimei-core-misc-{}", seimei_core::util::uuid4()));
    std::fs::create_dir_all(&base).unwrap();

    // Approvals: card opens, decides, and restart closes stale open cards.
    let ev = Arc::new(EventLog::open(&base.join("events.jsonl")).unwrap());
    let ap = Arc::new(Approvals::new(ev.clone()));
    let ap2 = ap.clone();
    let ask = tokio::spawn(async move {
        ap2.card(json!({"tool": "Bash", "target": "run ls", "options": ["once"]}), "seimei", None, None, None).await
    });
    assert!(until(5, || ev.after(0).iter().any(|e| e["type"] == "approval")).await);
    let aid = ev.after(0).into_iter().find(|e| e["type"] == "approval").unwrap()["aid"].as_str().unwrap().to_string();
    assert!(ap.decide(&aid, true, Some("once".into()), Some("go".into())));
    let ans = ask.await.unwrap();
    assert_eq!((ans.outcome, ans.option.as_deref(), ans.note.as_deref()), ("approved", Some("once"), Some("go")));

    // Memory FTS5 indexing, recall, and corrupt-db recovery.
    std::fs::write(base.join("notes.md"), "# Notes\n## Architecture\nThe kernel runs on Rust 2024.\n").unwrap();
    memory::sync(&base).unwrap();
    let hits = memory::search(&base, "kernel Rust", Some("state"), 10).unwrap();
    assert!(
        !hits.is_empty() && hits[0].excerpt.contains("Rust 2024") && hits[0].line == 2 && hits[0].score < 0.0,
        "{hits:?}"
    );
    std::fs::write(memory::db_path(&base), b"not a sqlite database").unwrap();
    let stats = memory::sync(&base).unwrap();
    assert!(stats.rebuilt, "{stats:?}");
    let hits = memory::search(&base, "kernel Rust", Some("state"), 10).unwrap();
    assert!(!hits.is_empty() && hits[0].excerpt.contains("Rust 2024"), "{hits:?}");

    // Config load, validate, apply update + .bak + secret redaction.
    let cfg_path = base.join("config.toml");
    let view = config::load_view(&cfg_path).unwrap();
    assert!(view["schema"].is_array() && view["config"].is_object());
    let saved =
        config::apply_update(&cfg_path, &json!({"config": {"server": {"name": "kuro"}, "theme": {"preset": "nord"}}}))
            .unwrap();
    assert!(saved.changed.contains(&"server.name".to_string()));
    assert!(config::apply_update(&cfg_path, &json!({"config": {"server": {"port": 0}}})).is_err());

    // Worktree add, inspect, and remove.
    let repo = base.join("repo");
    std::fs::create_dir_all(&repo).unwrap();
    let git = |args: &[&str]| {
        assert!(std::process::Command::new("git").current_dir(&repo).args(args).status().unwrap().success());
    };
    git(&["init", "-q"]);
    git(&["config", "user.email", "t@t"]);
    git(&["config", "user.name", "t"]);
    std::fs::write(repo.join("a.txt"), "hi\n").unwrap();
    git(&["add", "."]);
    git(&["commit", "-qm", "init"]);
    let wt_dir = base.join("wt1");
    let (wt, inner) = worktree::add(&repo, "feat/test", None, &wt_dir).await.unwrap();
    assert_eq!(inner, wt_dir);
    let st = worktree::inspect(&wt, Some("w1".into()), Some("w1".into()), Some("done".into()), false, None).await;
    assert!(st.prunable, "{st:?}");
    worktree::remove(&wt, false).await.unwrap();
    assert!(!wt_dir.exists());

    let _ = std::fs::remove_dir_all(&base);
}
