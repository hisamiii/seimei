//! The dispatcher's tools for running shikigami, called as the harness calls them, on the fake CLI: peek in full, a watch on all of a group ending, and a shikigami in a worktree of its own that archive removes.

use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::{Value, json};

use crate::dispatcher::{app, until};

/// One tools/call to the dispatcher's own server: its text, and whether it is an error.
async fn call(app: &seimei_server::App, tool: &str, args: Value) -> (String, bool) {
    let msg = json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": {"name": tool, "arguments": args}});
    let serve = app.pool.plugins.seimei.get().expect("the dispatcher's tools");
    let reply = tokio::time::timeout(Duration::from_secs(20), serve(msg)).await.unwrap().unwrap();
    let r = &reply["result"];
    (r["content"][0]["text"].as_str().unwrap_or("").to_string(), r["isError"] == true)
}

/// git in `dir`, which must work: its trimmed stdout.
fn git(dir: &Path, args: &[&str]) -> String {
    let out = std::process::Command::new("git").arg("-C").arg(dir).args(args).output().unwrap();
    assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

/// A summon with every pick made.
fn summon(name: &str, task: &str, cwd: &Path) -> Value {
    json!({"name": name, "task": task, "cwd": cwd, "model": "sonnet", "effort": "low", "context": "256k"})
}

#[test]
fn orchestration_tools_on_the_fake_cli() {
    let base = std::env::temp_dir().join(format!("seimei-orch-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    let (state, work, agent) = (base.join("state"), base.join("work"), base.join("agent"));
    for d in [&state, &work, &agent, &base.join("cfg/seimei"), &base.join("run")] {
        std::fs::create_dir_all(d).unwrap();
    }
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let mut env = crate::env::Env::lock();
    env.set("SEIMEI_CLAUDE", root.join("tests/fakes/claude.py"));
    env.set("CLAUDE_CONFIG_DIR", &agent);
    env.set("XDG_CONFIG_HOME", base.join("cfg"));
    env.set("XDG_RUNTIME_DIR", base.join("run"));
    // The user's own git config (signing, hooks) stays out of the test repo.
    env.set("GIT_CONFIG_GLOBAL", "/dev/null");
    env.set("GIT_CONFIG_NOSYSTEM", "1");
    env.set("GIT_AUTHOR_NAME", "test");
    env.set("GIT_AUTHOR_EMAIL", "test@example.invalid");
    env.set("GIT_COMMITTER_NAME", "test");
    env.set("GIT_COMMITTER_EMAIL", "test@example.invalid");
    env.set("SEIMEI_TIMEOUT_UNIT", "0.25");
    env.set("SEIMEI_TIMEOUT_GRACE", "0.25");
    let rt = tokio::runtime::Builder::new_multi_thread().enable_all().build().unwrap();
    rt.block_on(run(state, work.canonicalize().unwrap()));
    drop(rt);
    drop(env);
    let _ = std::fs::remove_dir_all(&base);
}

async fn run(state: PathBuf, work: PathBuf) {
    let app = app(&state, &work);

    // peek cuts each message at 1500 characters; full gives the last one whole.
    let (said, error) = call(&app, "summon", summon("reporter", "!longreport", &work)).await;
    assert!(!error, "{said}");
    let w = app.pool.find("reporter").unwrap();
    let w2 = w.clone();
    assert!(until(20, || w2.state() == "done").await, "{}", w.state());
    let said = w.log.after(0).iter().rev().find(|e| e["type"] == "assistant").map(|e| e["text"].clone());
    let report = said.unwrap().as_str().unwrap().to_string();
    assert!(report.chars().count() > 1500 && report.starts_with("Paragraph 0:"), "{report}");
    let (short, _) = call(&app, "peek", json!({"worker": "reporter"})).await;
    assert!(!short.contains(&report), "{short}");
    assert!(short.contains(&format!("[assistant] {}", report.chars().take(1500).collect::<String>())), "{short}");
    let (whole, error) = call(&app, "peek", json!({"worker": "reporter", "full": true})).await;
    assert!(!error, "{whole}");
    assert!(whole.ends_with(&format!("Its last message, in full:\n{report}")), "{whole}");
    assert!(!whole.contains("[user]"), "{whole}");

    // shikigami_all_done: names must be known, and the rule waits for the one still running.
    tokio::spawn(app.watches.clone().run(app.events.clone()));
    let (said, error) = call(&app, "summon", summon("runner", "!run", &work)).await;
    assert!(!error, "{said}");
    let runner = app.pool.find("runner").unwrap();
    let r2 = runner.clone();
    assert!(until(20, || r2.state() == "running").await, "{}", runner.state());
    let all =
        |target: &str| json!({"action": "add", "trigger": "shikigami_all_done", "target": target, "note": "merge"});
    let (said, error) = call(&app, "watch", all("reporter, ghost")).await;
    assert!(error && said == "Could not add: no shikigami \"ghost\".", "{said}");
    let (said, error) = call(&app, "watch", all(&format!("reporter,{}", runner.id))).await;
    assert!(!error && said.contains("shikigami_all_done reporter,runner, waiting on runner (running)"), "{said}");
    assert_eq!(app.watches.rules().len(), 1);
    // The runner is stopped: every one has ended, and the rule fires and goes.
    let (said, _) = call(&app, "stop", json!({"worker": "runner"})).await;
    assert!(said.starts_with("Stopping runner"), "{said}");
    assert!(until(20, || app.watches.rules().is_empty()).await, "{:?}", app.watches.rules());
    assert_eq!(runner.state(), "stopped");

    // All of them ended already: it fires as it is added.
    let (said, error) = call(&app, "watch", all("reporter,runner")).await;
    assert!(!error && said.ends_with("they have all ended already, so it fired now."), "{said}");
    assert!(app.watches.rules().is_empty());

    // summon with worktree: a checkout of its own on a new branch, at the same subfolder, under the state folder.
    let repo = work.join("repo");
    std::fs::create_dir_all(repo.join("sub")).unwrap();
    git(&repo, &["init", "-q"]);
    std::fs::write(repo.join("sub/readme.txt"), "hi\n").unwrap();
    git(&repo, &["add", "."]);
    git(&repo, &["commit", "-qm", "first"]);
    let tree = |name: &str, task: &str, cwd: &Path, branch: &str| {
        let mut a = summon(name, task, cwd);
        a["worktree"] = json!(branch);
        a
    };
    let (said, error) = call(&app, "summon", tree("builder", "!run", &repo.join("sub"), "feat/orch")).await;
    assert!(!error && said.contains("in its own worktree on branch feat/orch"), "{said}");
    let b = app.pool.find("builder").unwrap();
    let wt = b.rec().worktree.expect("its worktree in the record");
    let path = state.join("worktrees").join(format!("{}-builder", b.id));
    assert_eq!(
        (wt.path.as_str(), wt.repo.as_str(), wt.branch.as_str()),
        (path.to_str().unwrap(), repo.to_str().unwrap(), "feat/orch")
    );
    assert_eq!(b.rec().cwd, path.join("sub").display().to_string());
    assert_eq!(git(&path, &["rev-parse", "--abbrev-ref", "HEAD"]), "feat/orch");
    assert_eq!(git(&path, &["rev-parse", "HEAD"]), git(&repo, &["rev-parse", "HEAD"]));
    assert_eq!(app.pool.info(&b.rec())["worktree"]["branch"], json!("feat/orch"));
    assert!(b.prompt().contains(&format!("You work in a git worktree of your own, {}, on branch feat/orch", wt.path)));
    let (list, _) = call(&app, "workers", json!({})).await;
    assert!(list.contains(&format!("(worktree on feat/orch of {})", repo.display())), "{list}");

    // A branch git refuses, or a folder in no checkout: an error, and no record.
    let (said, error) = call(&app, "summon", tree("bad", "t", &repo, "no..dots")).await;
    assert!(error && said.contains("not a branch name"), "{said}");
    let (said, error) = call(&app, "summon", tree("bad", "t", &state, "feat/x")).await;
    assert!(error && said.contains("needs a git checkout"), "{said}");
    assert!(app.pool.find("bad").is_none());

    // archive refuses a shikigami that still works.
    let b2 = b.clone();
    assert!(until(20, || b2.state() == "running").await, "{}", b.state());
    let (said, error) = call(&app, "archive", json!({"worker": "builder", "remove_worktree": true})).await;
    assert!(error && said.contains("has not ended (running)"), "{said}");
    call(&app, "stop", json!({"worker": "builder"})).await;
    let b2 = b.clone();
    assert!(until(20, || b2.state() == "stopped").await, "{}", b.state());

    // A commit there stays on the branch; a file not committed keeps the worktree, and nothing is archived.
    std::fs::write(path.join("done.txt"), "done\n").unwrap();
    git(&path, &["add", "done.txt"]);
    git(&path, &["commit", "-qm", "work"]);
    std::fs::write(path.join("scratch.txt"), "draft\n").unwrap();
    let (said, error) = call(&app, "archive", json!({"worker": "builder", "remove_worktree": true})).await;
    assert!(error && said.contains("has changes not committed (?? scratch.txt)"), "{said}");
    assert!(path.join("scratch.txt").exists() && !app.pool.archive.worker(&b.rec()));

    // force drops them: the folder goes, the branch and its commit stay, and it is archived.
    let (said, error) =
        call(&app, "archive", json!({"worker": "builder", "remove_worktree": true, "force": true})).await;
    assert!(!error && said.starts_with("Archived builder. Removed its worktree"), "{said}");
    assert!(said.contains("the branch feat/orch stays in"), "{said}");
    assert!(!path.exists());
    assert!(git(&repo, &["worktree", "list"]).lines().count() == 1);
    assert_eq!(git(&repo, &["log", "-1", "--format=%s", "feat/orch"]), "work");
    assert!(b.rec().worktree.unwrap().removed && app.pool.archive.worker(&b.rec()));
    assert_eq!(b.rec().cwd, repo.join("sub").display().to_string());
    // Follow-up message after removing the worktree still runs in the repo instead of failing with ENOENT.
    assert!(b.send("!longreport", None, vec![]).await.is_ok());
    let b2 = b.clone();
    assert!(until(20, || b2.state() == "done").await, "{}", b.state());

    // A branch that exists is checked out as it is, never reset; a clean worktree goes without force.
    let (said, error) = call(&app, "summon", tree("again", "!longreport", &repo, "feat/orch")).await;
    assert!(!error, "{said}");
    let g = app.pool.find("again").unwrap();
    let g2 = g.clone();
    assert!(until(20, || g2.state() == "done").await, "{}", g.state());
    let path = PathBuf::from(g.rec().worktree.unwrap().path);
    assert!(path.join("done.txt").exists());
    let (said, error) = call(&app, "archive", json!({"worker": "again"})).await;
    assert!(!error && said.contains("Its worktree") && said.contains("stays; remove_worktree removes it"), "{said}");
    assert!(path.exists());
    let (said, error) = call(&app, "archive", json!({"worker": "again", "remove_worktree": true})).await;
    assert!(!error && said.contains("Removed its worktree"), "{said}");
    assert!(!path.exists());
    assert_eq!(g.rec().cwd, repo.display().to_string());
    let (said, error) = call(&app, "archive", json!({"worker": "reporter", "remove_worktree": true})).await;
    assert!(error && said.contains("reporter has no worktree of its own"), "{said}");

    // ephemeral: true files no board card, never triggers board drift, and refuses task_id.
    let mut bad_eph = summon("bad-eph", "!longreport", &work);
    bad_eph["ephemeral"] = json!(true);
    bad_eph["task_id"] = json!("#1");
    let (said, error) = call(&app, "summon", bad_eph).await;
    assert!(error && said.contains("ephemeral shikigami cannot be linked"), "{said}");

    let before_tasks = app.board.lock().unwrap().tasks().len();
    let mut eph = summon("scout", "!run", &work);
    eph["ephemeral"] = json!(true);
    let (said, error) = call(&app, "summon", eph).await;
    assert!(!error && said.contains("Ephemeral (not on the board)."), "{said}");
    let scout = app.pool.find("scout").unwrap();
    let s2 = scout.clone();
    assert!(until(20, || s2.state() == "running").await, "{}", scout.state());
    assert_eq!(app.board.lock().unwrap().tasks().len(), before_tasks);
    assert!(app.pool.current(&scout.id).is_none());
    {
        let mut board = app.board.lock().unwrap();
        let ws = app.pool.drift_workers(&board);
        assert!(!ws.iter().any(|(id, _, _)| id == &scout.id), "ephemeral worker must stay out of drift: {ws:?}");
        let drift = board.drift(&ws, seimei_core::util::now());
        assert!(drift.as_deref().is_none_or(|d| !d.contains("scout")), "{drift:?}");
    }
    let (list, _) = call(&app, "workers", json!({})).await;
    assert!(list.contains("scout") && list.contains(", ephemeral"), "{list}");
    call(&app, "stop", json!({"worker": "scout"})).await;
    let s2 = scout.clone();
    assert!(until(20, || s2.state() == "stopped").await, "{}", scout.state());

    // peek local .jsonl fallback: orphaned worker log on disk and 404 stub recovery both work.
    let orphan_log = state.join("workers/deadbeef.jsonl");
    std::fs::write(
        &orphan_log,
        format!(
            "{}\n{}\n",
            json!({"id": 1, "type": "user", "text": "check status"}),
            json!({"id": 2, "type": "assistant", "text": "Recovered full report from local jsonl."}),
        ),
    )
    .unwrap();
    let (got, error) = call(&app, "peek", json!({"worker": "deadbeef", "full": true})).await;
    assert!(!error && got.contains("Recovered full report from local jsonl."), "{got}");
    let (got, error) = call(&app, "peek", json!({"worker": "deadbeef"})).await;
    assert!(!error && got.contains("[user] check status") && got.contains("[assistant] Recovered full report"), "{got}");

    // If a known worker's latest assistant entry is an upstream 404 stub, peek(full=true) recovers the prior report.
    let _ = w.log.add(json!({"type": "assistant", "text": "⚠ NOT_FOUND (code 404)"}));
    let (got, error) = call(&app, "peek", json!({"worker": "reporter", "full": true})).await;
    assert!(!error && got.contains(&report), "{got}");

    // Auto-populated task note on reporter's board task, plus bundled watch with inlined reports.
    {
        let board = app.board.lock().unwrap();
        let t = board.current(&w.id).expect("reporter task");
        assert!(t.note.as_deref().is_some_and(|n| n.starts_with("Paragraph 0:")), "{:?}", t.note);
    }
    let (said, error) = call(
        &app,
        "watch",
        json!({"action": "add", "trigger": "shikigami_all_done", "target": "reporter,scout", "note": "all in", "bundle": true}),
    )
    .await;
    assert!(!error && said.ends_with("they have all ended already, so it fired now."), "{said}");

    // One-shot after_restart note via watch tool persists and consumes atomically.
    let (said, error) = call(&app, "watch", json!({"action": "after_restart", "note": "verify rollout"})).await;
    assert!(!error && said.contains("Saved one-shot after_restart note"), "{said}");
    assert_eq!(seimei_core::watches::take_after_restart_note(&state).as_deref(), Some("verify rollout"));
    assert_eq!(seimei_core::watches::take_after_restart_note(&state), None);

    // handoff_from prepends compact summary + edited files while keeping board title from the new task.
    let handoff_src = state.join("workers/feedface.jsonl");
    std::fs::write(
        &handoff_src,
        format!(
            "{}\n{}\n{}\n",
            json!({"id": 1, "type": "tool", "name": "Edit", "summary": "crates/core/src/tasks.rs"}),
            json!({"id": 2, "type": "tool", "name": "Read", "summary": "README.md"}),
            json!({"id": 3, "type": "assistant", "text": "Implemented step 1 and verified unit tests."}),
        ),
    )
    .unwrap();
    let mut bad_ho = summon("bad-ho", "continue", &work);
    bad_ho["handoff_from"] = json!("missing-worker");
    let (said, error) = call(&app, "summon", bad_ho).await;
    assert!(error && said.contains("to hand off from"), "{said}");

    // Seed cached quota >= 75% to verify non-blocking inline quota heads-up on summon.
    let mut qwins = serde_json::Map::new();
    qwins.insert(
        "five_hour".into(),
        json!({"label": "5-hour", "utilization": 0.84, "resets_at": seimei_core::util::now() + 3600.0}),
    );
    app.usage.set_windows(seimei_core::workers::harness::KIND, qwins, "allowed", "test");

    let mut ho = summon("followup", "Finish integration checks.", &work);
    ho["handoff_from"] = json!("feedface");
    let (said, error) = call(&app, "summon", ho).await;
    assert!(!error, "{said}");
    assert!(said.contains("Quota heads-up: 5-hour window 84.00% used"), "{said}");
    let fu = app.pool.find("followup").unwrap();
    let fu_rec = fu.rec();
    assert!(fu_rec.task.starts_with("## Handoff from feedface (feedface)\nFinal summary:\nImplemented step 1"), "{}", fu_rec.task);
    assert!(fu_rec.task.contains("- crates/core/src/tasks.rs") && !fu_rec.task.contains("README.md"), "{}", fu_rec.task);
    assert_eq!(app.pool.current(&fu.id).map(|(_, t)| t).as_deref(), Some("Finish integration checks"));
    let fu2 = fu.clone();
    assert!(until(20, || fu2.state() == "done").await, "{}", fu.state());

    // timeout_mins validates >= 1, nudges on deadline, then stops after grace if still running.
    let mut bad_to = summon("bad-to", "!run", &work);
    bad_to["timeout_mins"] = json!(0);
    let (said, error) = call(&app, "summon", bad_to).await;
    assert!(error && said.contains("positive integer"), "{said}");

    let mut timed = summon("timed", "!run", &work);
    timed["timeout_mins"] = json!(1);
    timed["ephemeral"] = json!(true);
    let (said, error) = call(&app, "summon", timed).await;
    assert!(!error && said.contains("Timeout 1 min."), "{said}");
    let tw = app.pool.find("timed").unwrap();
    let tw2 = tw.clone();
    assert!(until(10, || tw2.state() == "stopped").await, "{}", tw.state());
    assert_eq!(tw.rec().summary, "Stopped (time budget reached).");
    assert!(
        tw.log.after(0).iter().any(|e| e["type"] == "system" && e["text"] == "Time budget reached; nudging to wrap up."),
        "{:?}",
        tw.log.after(0)
    );

    // session_spawn / session_close validation stays hermetic (never spawns or kills real desktop sessions).
    let (said, error) = call(&app, "session_spawn", json!({})).await;
    assert!(error && said.contains("needs cwd"), "{said}");
    let (said, error) = call(&app, "session_spawn", json!({"cwd": work.join("does-not-exist")})).await;
    assert!(error && said.contains("No such folder"), "{said}");
    let (said, error) = call(&app, "session_spawn", json!({"cwd": &work, "effort": "bogus"})).await;
    assert!(error && said.contains("effort is one of"), "{said}");
    let (said, error) = call(&app, "session_close", json!({"session": "no-such-session-xyz"})).await;
    assert!(error && said.contains("No single running session matches"), "{said}");
}
