//! tests/cases/watches.json: watch rules added, fired by the worker and session listings on the event stream, by times and by commands that end, expired and removed, and what the dispatcher hears.

use std::sync::{Arc, Mutex};

use seimei_core::events::EventLog;
use seimei_core::push::{Fcm, Push, WebPush};
use seimei_core::watches::{NewRule, TRIGGERS, Watches};
use serde_json::{Value, json};

#[test]
fn watch_cases() {
    // A ping hands its sending to a task.
    let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
    let _rt = rt.enter();
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/cases/watches.json");
    let doc: Value = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
    let dir = std::env::temp_dir().join(format!("seimei-watches-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("watches.json"), doc["start"].to_string()).unwrap();
    let events = Arc::new(EventLog::open(&dir.join("events.jsonl")).unwrap());
    let push = Push::new(events, None, Fcm::new(dir.join("fcm.json")), WebPush::new(dir.join("vapid.pem"), "x"));
    let told = Arc::new(Mutex::new(Vec::<String>::new()));
    let t = told.clone();
    let w = Watches::new(&dir.join("watches.json"), push, Box::new(move |line| t.lock().unwrap().push(line.into())));
    let mut ids: Vec<String> = vec![];
    // Local times and the temp folder vary from run to run.
    let clock = regex::Regex::new(r"\b(Mon|Tue|Wed|Thu|Fri|Sat|Sun)( \d{4}-\d{2}-\d{2})? \d{2}:\d{2}\b").unwrap();
    let secs = regex::Regex::new(r"\b\d+s\b").unwrap();
    let dir_text = dir.display().to_string();
    let norm = |ids: &[String], x: &str| {
        let mut x = clock.replace_all(x, "TIME").replace(&dir_text, "DIR");
        x = secs.replace_all(&x, "Ns").into_owned();
        for (i, id) in ids.iter().enumerate() {
            x = x.replace(id, &format!("W{i}"));
        }
        x
    };
    let mut fails = vec![];
    for (i, step) in doc["steps"].as_array().unwrap().iter().enumerate() {
        let before = told.lock().unwrap().len();
        let mut got = json!({});
        if let Some(a) = step.get("add") {
            let s = |k: &str| a[k].as_str().unwrap_or("").to_string();
            let rule = NewRule {
                trigger: s("trigger"),
                target: s("target"),
                title: s("title"),
                body: s("body"),
                level: s("level"),
                key: a["key"].clone(),
                reply: a["reply"] == true,
                hours: a["hours"].as_f64().unwrap(),
                repeat: a["repeat"] == true,
                note: s("note"),
                every: s("every"),
                session: a["session"].clone(),
                by: s("by"),
                shikigami: vec![],
                bundle: false,
            };
            match w.add(rule) {
                Ok(r) => {
                    ids.push(r["id"].as_str().unwrap().into());
                    got["added"] = json!(true);
                }
                Err(e) => got["error"] = json!(e),
            }
        } else if let Some(ev) = step.get("event") {
            w.handle(ev);
        } else if let Some(n) = step["tick"].as_f64() {
            // Seconds from now: the clock a time rule sees.
            w.tick_at(seimei_core::util::now() + n);
        } else if step.get("tick").is_some() {
            w.tick();
        } else if step.get("ended").is_some() {
            // The commands end on their own: wait for each one's exit file, then look.
            for _ in 0..100 {
                let open = w
                    .rules()
                    .iter()
                    .filter(|r| r["trigger"] == "command_exits")
                    .any(|r| !std::path::Path::new(r["exit"].as_str().unwrap()).exists());
                if !open {
                    break;
                }
                std::thread::sleep(std::time::Duration::from_millis(50));
            }
            w.check_commands();
        } else if let Some(r) = step["remove"].as_str() {
            let real = r[1..].parse::<usize>().ok().and_then(|n| ids.get(n).cloned()).unwrap_or(r.into());
            got["removed"] = json!(w.remove(&real));
        } else if step.get("listing").is_some() {
            got["text"] = json!(norm(&ids, &w.listing()));
        } else if step.get("page").is_some() {
            // The Watches page's rows, without their times.
            let rows: Vec<Value> = (w.rows().into_iter())
                .map(|mut r| {
                    r.as_object_mut().unwrap().shift_remove("at");
                    json!(norm(&ids, &r.to_string()))
                })
                .collect();
            got["rows"] = json!(rows);
        }
        let said: Vec<String> = told.lock().unwrap()[before..].iter().map(|t| norm(&ids, t)).collect();
        got["told"] = json!(said);
        let rules: Vec<Value> = (w.rules().into_iter())
            .map(|mut r| {
                let o = r.as_object_mut().unwrap();
                for k in ["created", "expires", "due", "started", "pid", "start", "boot", "out", "exit"] {
                    o.shift_remove(k);
                }
                for v in o.values_mut() {
                    if let Some(x) = v.as_str() {
                        *v = json!(norm(&ids, x));
                    }
                }
                r
            })
            .collect();
        got["rules"] = json!(rules);
        for k in ["added", "error", "removed", "text", "rows", "told", "rules"] {
            if got.get(k) != step.get(k) {
                fails.push(format!("step {i} {k}: {}\n  want: {}", got[k], step[k]));
            }
        }
    }
    let _ = std::fs::remove_dir_all(&dir);
    assert!(fails.is_empty(), "{} failures:\n{}", fails.len(), fails.join("\n"));
}

/// A command outlives the Watches that started it (a restart of seimei), and remove stops it with all it started.
#[test]
fn a_command_outlives_a_restart_and_remove_stops_it() {
    let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
    let _rt = rt.enter();
    let dir = std::env::temp_dir().join(format!("seimei-watchcmd-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let events = Arc::new(EventLog::open(&dir.join("events.jsonl")).unwrap());
    let push = Push::new(events, None, Fcm::new(dir.join("fcm.json")), WebPush::new(dir.join("vapid.pem"), "x"));
    let told = Arc::new(Mutex::new(Vec::<String>::new()));
    let watches = |told: &Arc<Mutex<Vec<String>>>| {
        let t = told.clone();
        Watches::new(&dir.join("watches.json"), push.clone(), Box::new(move |line| t.lock().unwrap().push(line.into())))
    };
    let w = watches(&told);
    let rule = NewRule { trigger: "command_exits".into(), target: "sleep 30 & wait".into(), ..Default::default() };
    let r = w.add(rule).unwrap();
    let pid = r["pid"].as_i64().unwrap();
    drop(w);

    // A new start reads the rule back, and the command still runs: nothing fires.
    let w = watches(&told);
    w.check_commands();
    assert!(told.lock().unwrap().is_empty(), "{:?}", told.lock().unwrap());
    assert!(std::path::Path::new(&format!("/proc/{pid}")).exists());
    let listing = w.listing();
    assert!(listing.contains("command_exits `sleep 30 & wait`, running for"), "{listing}");

    // Remove ends the shell and the sleep it started, and the rule goes without a word.
    let mut sleeper = vec![];
    for _ in 0..100 {
        sleeper = seimei_core::procfs::children(pid);
        if !sleeper.is_empty() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    assert!(!sleeper.is_empty());
    assert!(w.remove(r["id"].as_str().unwrap()));
    let gone = |p: i64| !seimei_core::procfs::alive(p);
    for _ in 0..100 {
        if gone(pid) && sleeper.iter().all(|p| gone(*p)) {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    assert!(gone(pid) && sleeper.iter().all(|p| gone(*p)), "{pid} {sleeper:?}");
    assert!(w.rules().is_empty());
    let _ = std::fs::remove_dir_all(&dir);
}

/// shikigami_all_done fires once, when every listed shikigami has ended: those that ended before the rule count, and one that runs again is waited for.
#[test]
fn all_done_fires_once_when_every_listed_shikigami_ended() {
    let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
    let _rt = rt.enter();
    let dir = std::env::temp_dir().join(format!("seimei-alldone-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let events = Arc::new(EventLog::open(&dir.join("events.jsonl")).unwrap());
    let push = Push::new(events, None, Fcm::new(dir.join("fcm.json")), WebPush::new(dir.join("vapid.pem"), "x"));
    let told = Arc::new(Mutex::new(Vec::<String>::new()));
    let t = told.clone();
    let w = Watches::new(&dir.join("watches.json"), push, Box::new(move |line| t.lock().unwrap().push(line.into())));
    let them = |states: &[(&str, &str, &str)]| -> Vec<(String, String, String)> {
        states.iter().map(|(i, n, s)| (i.to_string(), n.to_string(), s.to_string())).collect()
    };
    let rule = |shikigami, note: &str, title: &str| NewRule {
        trigger: "shikigami_all_done".into(),
        target: "ignored".into(),
        note: note.into(),
        title: title.into(),
        level: "normal".into(),
        hours: 24.0,
        shikigami,
        ..Default::default()
    };
    let list = |rows: &[(&str, &str, &str)]| {
        let rows: Vec<Value> = rows.iter().map(|(i, n, s)| json!({"id": i, "name": n, "state": s})).collect();
        json!({"type": "workers", "list": rows})
    };
    let said = || std::mem::take(&mut *told.lock().unwrap());

    // It needs names, and a note or a title.
    let e = w.add(rule(vec![], "n", "")).unwrap_err();
    assert!(e.contains("names or ids in target"), "{e}");
    let e = w.add(rule(them(&[("i1", "alpha", "running")]), "", "")).unwrap_err();
    assert!(e.contains("a note for you, or a title"), "{e}");

    // beta ended before the rule; alpha and gamma still run.
    let r = w
        .add(rule(them(&[("i1", "alpha", "running"), ("i2", "beta", "done"), ("i3", "gamma", "asking")]), "merge", ""))
        .unwrap();
    let id = r["id"].as_str().unwrap().to_string();
    assert_eq!((r["target"].as_str(), r.get("fired")), (Some("alpha,beta,gamma"), None));
    let line = w.listing();
    assert!(line.contains("shikigami_all_done alpha,beta,gamma, waiting on alpha (running), gamma (asking)"), "{line}");
    assert!(line.contains("note: merge"), "{line}");

    // alpha fails and gamma is stopped, beta runs again meanwhile: nothing yet.
    w.handle(&list(&[("i1", "alpha", "failed"), ("i2", "beta", "running"), ("i3", "gamma", "asking")]));
    w.handle(&list(&[("i1", "alpha", "failed"), ("i2", "beta", "running"), ("i3", "gamma", "stopped")]));
    assert!(said().is_empty());
    assert_eq!(w.rules().len(), 1);

    // A listing without beta changes nothing; then beta ends: it fires, once, with each one's end.
    w.handle(&list(&[("i1", "alpha", "failed")]));
    assert!(said().is_empty());
    w.handle(&list(&[("i2", "beta", "interrupted")]));
    let want = format!(
        "watch {id} fired: every shikigami you listed has ended: alpha failed, beta interrupted, gamma stopped.\nYour note: merge"
    );
    assert_eq!(said(), [want]);
    assert!(w.rules().is_empty());
    w.handle(&list(&[("i2", "beta", "running")]));
    w.handle(&list(&[("i2", "beta", "done")]));
    assert!(said().is_empty());

    // All of them ended before the rule: it fires as it is added, and pings with a title.
    let r = w.add(rule(them(&[("i1", "alpha", "failed"), ("i2", "beta", "done")]), "", "{name} all ended")).unwrap();
    assert_eq!(r["fired"], json!(true));
    let got = said();
    assert_eq!(got.len(), 1, "{got:?}");
    assert!(got[0].contains("alpha failed, beta done.\nPinged the user \"alpha,beta all ended\""), "{got:?}");
    assert!(w.rules().is_empty());

    // A rule kept over a restart still fires.
    let r = w.add(rule(them(&[("i1", "alpha", "running")]), "go on", "")).unwrap();
    drop(w);
    let t = told.clone();
    let push = Push::new(
        Arc::new(EventLog::open(&dir.join("events.jsonl")).unwrap()),
        None,
        Fcm::new(dir.join("fcm.json")),
        WebPush::new(dir.join("vapid.pem"), "x"),
    );
    let w = Watches::new(&dir.join("watches.json"), push, Box::new(move |line| t.lock().unwrap().push(line.into())));
    w.handle(&list(&[("i1", "alpha", "done")]));
    let got = said();
    assert!(got.len() == 1 && got[0].starts_with(&format!("watch {} fired", r["id"].as_str().unwrap())), "{got:?}");
    let _ = std::fs::remove_dir_all(&dir);
}

/// The watch tool's description lists every trigger as TRIGGERS words it: the plugins' triggers are spliced in there.
#[test]
fn the_watch_tool_lists_every_trigger() {
    let tools: Value = serde_json::from_str(include_str!("../../data/tools.json")).unwrap();
    let watch = tools["tools"].as_array().unwrap().iter().find(|t| t["name"] == "watch").unwrap();
    let listed: Vec<String> = TRIGGERS.iter().map(|(k, v)| format!("{k}: {v}")).collect();
    assert!(watch["description"].as_str().unwrap().contains(&listed.join("; ")));
    let names: Vec<&str> = TRIGGERS.iter().map(|(k, _)| *k).collect();
    assert_eq!(watch["inputSchema"]["properties"]["trigger"]["enum"], json!(names));
}

#[tokio::test]
async fn session_asks_reads_bool_question_and_ask_text() {
    let dir = std::env::temp_dir().join(format!("seimei-watch-ask-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let push = Push::new(
        Arc::new(EventLog::open(&dir.join("events.jsonl")).unwrap()),
        None,
        Fcm::new(dir.join("fcm.json")),
        WebPush::new(dir.join("vapid.pem"), "x"),
    );
    let told: Arc<Mutex<Vec<String>>> = Arc::default();
    let t = told.clone();
    let w = Watches::new(&dir.join("watches.json"), push, Box::new(move |line| t.lock().unwrap().push(line.into())));
    w.add(NewRule {
        trigger: "session_asks".into(),
        target: "*".into(),
        title: "{name}: {detail}".into(),
        body: "{detail}".into(),
        level: "normal".into(),
        repeat: true,
        hours: 1.0,
        ..Default::default()
    })
    .unwrap();
    // Seed initial state: not asking.
    w.handle(&json!({"type": "sessions", "list": [
        {"session_id": "s1", "pid": 1, "name": "box", "status": "busy", "question": false, "ask": null, "waiting_text": ""}
    ]}));
    assert!(told.lock().unwrap().is_empty());
    // Boolean question=true with ask text and non-waiting status must fire with the ask text.
    w.handle(&json!({"type": "sessions", "list": [
        {"session_id": "s1", "pid": 1, "name": "box", "status": "busy", "question": true, "ask": "Deploy now?\nExtra line", "waiting_text": "Waiting on the server"}
    ]}));
    let got: Vec<String> = std::mem::take(&mut *told.lock().unwrap());
    assert_eq!(got.len(), 1, "{got:?}");
    assert!(got[0].contains("\"box: Deploy now?\""), "{got:?}");
    // Clear question, then test question=true with null ask and non-waiting status still fires.
    w.handle(&json!({"type": "sessions", "list": [
        {"session_id": "s1", "pid": 1, "name": "box", "status": "busy", "question": false, "ask": null, "waiting_text": ""}
    ]}));
    w.handle(&json!({"type": "sessions", "list": [
        {"session_id": "s1", "pid": 1, "name": "box", "status": "busy", "question": true, "ask": null, "waiting_text": ""}
    ]}));
    let got: Vec<String> = std::mem::take(&mut *told.lock().unwrap());
    assert_eq!(got.len(), 1, "{got:?}");
    assert!(got[0].contains("\"box: Waiting on the server\""), "{got:?}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn shikigami_all_done_observes_released_and_add_race() {
    let dir = std::env::temp_dir().join(format!("seimei-watch-rel-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let push = Push::new(
        Arc::new(EventLog::open(&dir.join("events.jsonl")).unwrap()),
        None,
        Fcm::new(dir.join("fcm.json")),
        WebPush::new(dir.join("vapid.pem"), "x"),
    );
    let states: Arc<Mutex<std::collections::HashMap<String, String>>> = Arc::default();
    states.lock().unwrap().insert("i1".into(), "running".into());
    states.lock().unwrap().insert("i2".into(), "running".into());
    let told: Arc<Mutex<Vec<String>>> = Arc::default();
    let t = told.clone();
    let w = Watches::new(&dir.join("watches.json"), push, Box::new(move |line| t.lock().unwrap().push(line.into())));
    let st = states.clone();
    let _ = w.worker_state.set(Box::new(move |id| st.lock().unwrap().get(id).cloned()));

    // Startup race: caller snapshots "running", worker finishes before add() runs.
    states.lock().unwrap().insert("i1".into(), "done".into());
    let r = w
        .add(NewRule {
            trigger: "shikigami_all_done".into(),
            note: "all done".into(),
            hours: 1.0,
            shikigami: vec![("i1".into(), "alpha".into(), "running".into())],
            ..Default::default()
        })
        .unwrap();
    assert_eq!(r["fired"], json!(true));
    assert_eq!(std::mem::take(&mut *told.lock().unwrap()).len(), 1);

    // Released worker omitted from workers flash event still fires via lookup callback.
    states.lock().unwrap().insert("i2".into(), "running".into());
    w.add(NewRule {
        trigger: "shikigami_all_done".into(),
        note: "after release".into(),
        hours: 1.0,
        shikigami: vec![("i2".into(), "beta".into(), "running".into())],
        ..Default::default()
    })
    .unwrap();
    assert!(told.lock().unwrap().is_empty());
    states.lock().unwrap().insert("i2".into(), "released".into());
    // listing() omits released workers, so list is empty.
    w.handle(&json!({"type": "workers", "list": []}));
    let got: Vec<String> = std::mem::take(&mut *told.lock().unwrap());
    assert_eq!(got.len(), 1, "{got:?}");
    assert!(got[0].contains("beta released"), "{got:?}");
    assert!(w.rules().is_empty());
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn after_restart_wakes_on_next_start_and_keeps_newer_rules() {
    let dir = std::env::temp_dir().join(format!("seimei-watch-restart-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let make = |told: Arc<Mutex<Vec<String>>>| {
        let push = Push::new(
            Arc::new(EventLog::open(&dir.join("events.jsonl")).unwrap()),
            None,
            Fcm::new(dir.join("fcm.json")),
            WebPush::new(dir.join("vapid.pem"), "x"),
        );
        Watches::new(&dir.join("watches.json"), push, Box::new(move |line| told.lock().unwrap().push(line.into())))
    };
    let told: Arc<Mutex<Vec<String>>> = Arc::default();
    let w = make(told.clone());

    // Needs a note or a title.
    let err = w.add(NewRule { trigger: "after_restart".into(), ..Default::default() }).unwrap_err();
    assert!(err.contains("a note for you, or a title"), "{err}");

    let r1 = w
        .add(NewRule {
            trigger: "after_restart".into(),
            note: "confirm deploy".into(),
            title: "deploy: {detail}".into(),
            level: "normal".into(),
            hours: 1.0,
            ..Default::default()
        })
        .unwrap();
    let id1 = r1["id"].as_str().unwrap().to_string();
    assert!(w.listing().contains(&format!("{id1}: after_restart, expires in")), "{}", w.listing());
    assert_eq!(w.rows()[0]["group"], "reboot");
    assert_eq!(w.rows()[0]["title"], "confirm deploy");
    let started_at = r1["created"].as_f64().unwrap() + 1.0;

    // A rule created after startup must not fire for this startup.
    drop(w);
    let w = make(told.clone());
    let r2 = w
        .add(NewRule {
            trigger: "after_restart".into(),
            note: "next restart".into(),
            level: "normal".into(),
            hours: 1.0,
            ..Default::default()
        })
        .unwrap();
    let id2 = r2["id"].as_str().unwrap().to_string();
    // Simulate r2 having been created after started_at.
    let mut rules: Vec<Value> = serde_json::from_str(&std::fs::read_to_string(dir.join("watches.json")).unwrap()).unwrap();
    rules.iter_mut().find(|r| r["id"] == id2).unwrap()["created"] = json!(started_at + 2.0);
    std::fs::write(dir.join("watches.json"), serde_json::to_string(&rules).unwrap()).unwrap();
    let w = make(told.clone());

    let n = w.fire_after_restart(started_at, "The deploy started at 21:20 finished: deployed abc1234.");
    assert_eq!(n, 1);
    let got = std::mem::take(&mut *told.lock().unwrap());
    assert_eq!(got.len(), 1, "{got:?}");
    assert!(
        got[0].contains(&format!("watch {id1} fired: seimei restarted. The deploy started at 21:20 finished: deployed abc1234."))
            && got[0].contains("Your note: confirm deploy")
            && got[0].contains("Pinged the user \"deploy: seimei restarted."),
        "{got:?}"
    );
    // Only r2 remains for the following restart.
    assert_eq!(w.rules().len(), 1);
    assert_eq!(w.rules()[0]["id"], id2);

    // On a later plain restart (no deploy), r2 fires with just "seimei restarted.".
    let n2 = w.fire_after_restart(started_at + 10.0, "");
    assert_eq!(n2, 1);
    let got2 = std::mem::take(&mut *told.lock().unwrap());
    assert_eq!(got2, [format!("watch {id2} fired: seimei restarted.\nYour note: next restart")]);
    assert!(w.rules().is_empty());
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn watches_use_configured_brand_in_rows_and_restart_notes() {
    let dir = std::env::temp_dir().join(format!("seimei-watch-brand-{}", seimei_core::util::uuid4()));
    std::fs::create_dir_all(&dir).unwrap();
    let told: Arc<Mutex<Vec<String>>> = Arc::default();
    let told_c = told.clone();
    let push = Push::with_brand(
        Arc::new(EventLog::open(&dir.join("events.jsonl")).unwrap()),
        None,
        Fcm::new(dir.join("fcm.json")),
        WebPush::new(dir.join("vapid.pem"), "x"),
        "kuro",
    );
    let w = Watches::new(&dir.join("watches.json"), push, Box::new(move |line| told_c.lock().unwrap().push(line.into())));

    w.add(NewRule { trigger: "time".into(), target: "in 10m".into(), note: "check build".into(), ..Default::default() })
        .unwrap();
    let r = w
        .add(NewRule { trigger: "after_restart".into(), note: "verify".into(), hours: 1.0, ..Default::default() })
        .unwrap();
    let rows = w.rows();
    assert_eq!(rows.iter().find(|x| x["group"] == "time").unwrap()["sub"], "kuro");

    let started_at = r["created"].as_f64().unwrap() + 1.0;
    assert_eq!(w.fire_after_restart(started_at, ""), 1);
    let got = std::mem::take(&mut *told.lock().unwrap());
    assert!(got[0].contains("kuro restarted."), "{got:?}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn bundled_all_done_inlines_reports_and_tracks_suppression() {
    let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
    let _rt = rt.enter();
    let dir = std::env::temp_dir().join(format!("seimei-watch-bundle-{}", seimei_core::util::uuid4()));
    std::fs::create_dir_all(&dir).unwrap();
    let events = Arc::new(EventLog::open(&dir.join("events.jsonl")).unwrap());
    let push = Push::new(events, None, Fcm::new(dir.join("fcm.json")), WebPush::new(dir.join("vapid.pem"), "x"));
    let told: Arc<Mutex<Vec<String>>> = Arc::default();
    let t = told.clone();
    let w = Watches::new(&dir.join("watches.json"), push, Box::new(move |line| t.lock().unwrap().push(line.into())));
    let long_report = format!("Alpha finished: {}", "x".repeat(800));
    let long_c = long_report.clone();
    let _ = w.worker_report.set(Box::new(move |id| match id {
        "w1" => Some(long_c.clone()),
        "w2" => Some("Beta hit compile error in parser.rs".into()),
        _ => None,
    }));

    let r = w
        .add(NewRule {
            trigger: "shikigami_all_done".into(),
            target: "alpha,beta".into(),
            note: "summarize both".into(),
            level: "normal".into(),
            hours: 24.0,
            shikigami: vec![("w1".into(), "alpha".into(), "running".into()), ("w2".into(), "beta".into(), "running".into())],
            bundle: true,
            ..Default::default()
        })
        .unwrap();
    assert_eq!(r["bundle"], json!(true));
    assert!(w.listing().contains(", bundled"), "{}", w.listing());
    assert!(w.bundles_worker("w1"));
    assert!(w.bundles_worker("w2"));
    assert!(!w.bundles_worker("w3"));

    w.handle(&json!({"type": "workers", "list": [{"id": "w1", "name": "alpha", "state": "done"}]}));
    assert!(told.lock().unwrap().is_empty());
    assert!(w.bundles_worker("w2"));

    w.handle(&json!({"type": "workers", "list": [{"id": "w2", "name": "beta", "state": "failed"}]}));
    let got = std::mem::take(&mut *told.lock().unwrap());
    assert_eq!(got.len(), 1, "{got:?}");
    assert!(got[0].contains("Your note: summarize both"), "{}", got[0]);
    assert!(got[0].contains("\nReports:\n- alpha (done): Alpha finished:"), "{}", got[0]);
    assert!(got[0].contains("..."), "long report should be truncated: {}", got[0]);
    assert!(got[0].contains("\n- beta (failed): Beta hit compile error in parser.rs"), "{}", got[0]);

    // Just-fired grace window suppresses one trailing report per worker, then clears.
    assert!(w.bundles_worker("w2"));
    assert!(!w.bundles_worker("w2"));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn one_shot_after_restart_file_saves_and_consumes_atomically() {
    let dir = std::env::temp_dir().join(format!("seimei-after-restart-file-{}", seimei_core::util::uuid4()));
    std::fs::create_dir_all(&dir).unwrap();
    assert_eq!(seimei_core::watches::take_after_restart_note(&dir), None);

    assert!(seimei_core::watches::save_after_restart_note(&dir, "  verify deploy & run smoke  ").unwrap());
    assert!(dir.join("after_restart").exists());
    assert_eq!(
        seimei_core::watches::take_after_restart_note(&dir).as_deref(),
        Some("verify deploy & run smoke")
    );
    assert!(!dir.join("after_restart").exists());
    assert_eq!(seimei_core::watches::take_after_restart_note(&dir), None);

    assert!(seimei_core::watches::save_after_restart_note(&dir, "temp").unwrap());
    assert!(!seimei_core::watches::save_after_restart_note(&dir, "   ").unwrap());
    assert!(!dir.join("after_restart").exists());

    let _ = std::fs::remove_dir_all(&dir);
}
