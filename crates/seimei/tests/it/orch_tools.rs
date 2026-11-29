//! The dispatcher's tools for running shikigami, called as the harness calls them, on the fake CLI: peek in full, and a watch on all of a group ending.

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
}
