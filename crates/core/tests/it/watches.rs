//! tests/cases/watches.json: watch rules added, fired by the worker and session listings on the event stream, by times and by commands that end, expired and removed, and what the dispatcher hears.

use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use seimei_core::events::EventLog;
use seimei_core::push::{Fcm, Push, WebPush};
use seimei_core::watches::{NewRule, TRIGGERS, Watches};
use serde_json::{Value, json};

struct WatchFx {
    dir: PathBuf,
    told: Arc<Mutex<Vec<String>>>,
    brand: Option<String>,
    w: Watches,
}

impl WatchFx {
    fn new(tag: &str, brand: Option<&str>, seed: Option<&str>) -> Self {
        let dir = std::env::temp_dir().join(format!("seimei-watch-{tag}-{}", seimei_core::util::uuid4()));
        std::fs::create_dir_all(&dir).unwrap();
        if let Some(s) = seed {
            std::fs::write(dir.join("watches.json"), s).unwrap();
        }
        let told: Arc<Mutex<Vec<String>>> = Arc::default();
        let w = Self::open(&dir, &told, brand);
        Self { dir, told, brand: brand.map(String::from), w }
    }

    fn open(dir: &std::path::Path, told: &Arc<Mutex<Vec<String>>>, brand: Option<&str>) -> Watches {
        let ev = Arc::new(EventLog::open(&dir.join("events.jsonl")).unwrap());
        let (fcm, wp) = (Fcm::new(dir.join("fcm.json")), WebPush::new(dir.join("vapid.pem"), "x"));
        let push = match brand {
            Some(b) => Push::with_brand(ev, None, fcm, wp, b),
            None => Push::new(ev, None, fcm, wp),
        };
        let t = told.clone();
        Watches::new(&dir.join("watches.json"), push, Box::new(move |line| t.lock().unwrap().push(line.into())))
    }

    fn reopen(&mut self) {
        self.w = Self::open(&self.dir, &self.told, self.brand.as_deref());
    }

    fn said(&self) -> Vec<String> {
        std::mem::take(&mut *self.told.lock().unwrap())
    }
}

impl Drop for WatchFx {
    fn drop(&mut self) { let _ = std::fs::remove_dir_all(&self.dir); }
}

fn with_rt(f: impl FnOnce()) {
    let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
    let _g = rt.enter();
    f();
}

#[test]
fn watch_cases() {
    with_rt(|| {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/cases/watches.json");
        let doc: Value = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
        let fx = WatchFx::new("cases", None, Some(&doc["start"].to_string()));
        let mut ids: Vec<String> = vec![];
        let clock = regex::Regex::new(r"\b(Mon|Tue|Wed|Thu|Fri|Sat|Sun)( \d{4}-\d{2}-\d{2})? \d{2}:\d{2}\b").unwrap();
        let secs = regex::Regex::new(r"\b\d+s\b").unwrap();
        let dir_text = fx.dir.display().to_string();
        let norm = |ids: &[String], x: &str| {
            let mut x = secs.replace_all(&clock.replace_all(x, "TIME").replace(&dir_text, "DIR"), "Ns").into_owned();
            for (i, id) in ids.iter().enumerate() { x = x.replace(id, &format!("W{i}")); }
            x
        };
        let mut fails = vec![];
        for (i, step) in doc["steps"].as_array().unwrap().iter().enumerate() {
            let before = fx.told.lock().unwrap().len();
            let mut got = json!({});
            if let Some(a) = step.get("add") {
                let s = |k: &str| a[k].as_str().unwrap_or("").to_string();
                let rule = NewRule {
                    trigger: s("trigger"), target: s("target"), title: s("title"), body: s("body"), level: s("level"),
                    key: a["key"].clone(), reply: a["reply"] == true, hours: a["hours"].as_f64().unwrap(),
                    repeat: a["repeat"] == true, note: s("note"), every: s("every"), session: a["session"].clone(),
                    by: s("by"), ..Default::default()
                };
                match fx.w.add(rule) {
                    Ok(r) => { ids.push(r["id"].as_str().unwrap().into()); got["added"] = json!(true); }
                    Err(e) => got["error"] = json!(e),
                }
            } else if let Some(ev) = step.get("event") {
                fx.w.handle(ev);
            } else if let Some(n) = step["tick"].as_f64() {
                fx.w.tick_at(seimei_core::util::now() + n);
            } else if step.get("tick").is_some() {
                fx.w.tick();
            } else if step.get("ended").is_some() {
                for _ in 0..100 {
                    if !fx.w.rules().iter().filter(|r| r["trigger"] == "command_exits").any(|r| !std::path::Path::new(r["exit"].as_str().unwrap()).exists()) { break; }
                    std::thread::sleep(std::time::Duration::from_millis(50));
                }
                fx.w.check_commands();
            } else if let Some(r) = step["remove"].as_str() {
                let real = r[1..].parse::<usize>().ok().and_then(|n| ids.get(n).cloned()).unwrap_or(r.into());
                got["removed"] = json!(fx.w.remove(&real));
            } else if step.get("listing").is_some() {
                got["text"] = json!(norm(&ids, &fx.w.listing()));
            } else if step.get("page").is_some() {
                got["rows"] = json!(fx.w.rows().into_iter().map(|mut r| { r.as_object_mut().unwrap().shift_remove("at"); json!(norm(&ids, &r.to_string())) }).collect::<Vec<_>>());
            }
            got["told"] = json!(fx.told.lock().unwrap()[before..].iter().map(|t| norm(&ids, t)).collect::<Vec<_>>());
            got["rules"] = json!(fx.w.rules().into_iter().map(|mut r| {
                let o = r.as_object_mut().unwrap();
                for k in ["created", "expires", "due", "started", "pid", "start", "boot", "out", "exit"] { o.shift_remove(k); }
                for v in o.values_mut() { if let Some(x) = v.as_str() { *v = json!(norm(&ids, x)); } }
                r
            }).collect::<Vec<_>>());
            for k in ["added", "error", "removed", "text", "rows", "told", "rules"] {
                if got.get(k) != step.get(k) { fails.push(format!("step {i} {k}: {}\n  want: {}", got[k], step[k])); }
            }
        }
        assert!(fails.is_empty(), "{} failures:\n{}", fails.len(), fails.join("\n"));
    });
}

#[test]
fn a_command_outlives_a_restart_and_remove_stops_it() {
    with_rt(|| {
        let mut fx = WatchFx::new("cmd", None, None);
        let r = fx.w.add(NewRule { trigger: "command_exits".into(), target: "sleep 30 & wait".into(), ..Default::default() }).unwrap();
        let pid = r["pid"].as_i64().unwrap();
        fx.reopen();
        fx.w.check_commands();
        assert!(fx.said().is_empty() && std::path::Path::new(&format!("/proc/{pid}")).exists());
        assert!(fx.w.listing().contains("command_exits `sleep 30 & wait`, running for"));
        let mut sleeper = vec![];
        for _ in 0..100 {
            sleeper = seimei_core::procfs::children(pid);
            if !sleeper.is_empty() { break; }
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        assert!(!sleeper.is_empty() && fx.w.remove(r["id"].as_str().unwrap()));
        let gone = |p: i64| !seimei_core::procfs::alive(p);
        for _ in 0..100 {
            if gone(pid) && sleeper.iter().all(|p| gone(*p)) { break; }
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        assert!(gone(pid) && sleeper.iter().all(|p| gone(*p)) && fx.w.rules().is_empty());
    });
}

#[test]
fn all_done_fires_once_when_every_listed_shikigami_ended() {
    with_rt(|| {
        let mut fx = WatchFx::new("alldone", None, None);
        let them = |st: &[(&str, &str, &str)]| st.iter().map(|(i, n, s)| (i.to_string(), n.to_string(), s.to_string())).collect::<Vec<_>>();
        let rule = |shikigami, note: &str, title: &str| NewRule {
            trigger: "shikigami_all_done".into(), target: "ignored".into(), note: note.into(), title: title.into(),
            level: "normal".into(), hours: 24.0, shikigami, ..Default::default()
        };
        let list = |rows: &[(&str, &str, &str)]| json!({"type": "workers", "list": rows.iter().map(|(i, n, s)| json!({"id": i, "name": n, "state": s})).collect::<Vec<_>>()});

        assert!(fx.w.add(rule(vec![], "n", "")).unwrap_err().contains("names or ids in target"));
        assert!(fx.w.add(rule(them(&[("i1", "alpha", "running")]), "", "")).unwrap_err().contains("a note for you, or a title"));

        let r = fx.w.add(rule(them(&[("i1", "alpha", "running"), ("i2", "beta", "done"), ("i3", "gamma", "asking")]), "merge", "")).unwrap();
        let id = r["id"].as_str().unwrap().to_string();
        assert_eq!((r["target"].as_str(), r.get("fired")), (Some("alpha,beta,gamma"), None));
        let line = fx.w.listing();
        assert!(line.contains("shikigami_all_done alpha,beta,gamma, waiting on alpha (running), gamma (asking)") && line.contains("note: merge"));

        fx.w.handle(&list(&[("i1", "alpha", "failed"), ("i2", "beta", "running"), ("i3", "gamma", "asking")]));
        fx.w.handle(&list(&[("i1", "alpha", "failed"), ("i2", "beta", "running"), ("i3", "gamma", "stopped")]));
        assert!(fx.said().is_empty() && fx.w.rules().len() == 1);
        fx.w.handle(&list(&[("i1", "alpha", "failed")]));
        assert!(fx.said().is_empty());
        fx.w.handle(&list(&[("i2", "beta", "interrupted")]));
        assert_eq!(fx.said(), [format!("watch {id} fired: every shikigami you listed has ended: alpha failed, beta interrupted, gamma stopped.\nYour note: merge")]);
        assert!(fx.w.rules().is_empty());
        fx.w.handle(&list(&[("i2", "beta", "running")]));
        fx.w.handle(&list(&[("i2", "beta", "done")]));
        assert!(fx.said().is_empty());

        let r = fx.w.add(rule(them(&[("i1", "alpha", "failed"), ("i2", "beta", "done")]), "", "{name} all ended")).unwrap();
        assert_eq!(r["fired"], json!(true));
        let got = fx.said();
        assert!(got.len() == 1 && got[0].contains("alpha failed, beta done.\nPinged the user \"alpha,beta all ended\"") && fx.w.rules().is_empty());

        let r = fx.w.add(rule(them(&[("i1", "alpha", "running")]), "go on", "")).unwrap();
        fx.reopen();
        fx.w.handle(&list(&[("i1", "alpha", "done")]));
        let got = fx.said();
        assert!(got.len() == 1 && got[0].starts_with(&format!("watch {} fired", r["id"].as_str().unwrap())));
    });
}

#[test]
fn the_watch_tool_lists_every_trigger() {
    let tools: Value = serde_json::from_str(include_str!("../../data/tools.json")).unwrap();
    let watch = tools["tools"].as_array().unwrap().iter().find(|t| t["name"] == "watch").unwrap();
    let listed: Vec<String> = TRIGGERS.iter().map(|(k, v)| format!("{k}: {v}")).collect();
    assert!(watch["description"].as_str().unwrap().contains(&listed.join("; ")));
    assert_eq!(watch["inputSchema"]["properties"]["trigger"]["enum"], json!(TRIGGERS.iter().map(|(k, _)| *k).collect::<Vec<_>>()));
}

#[tokio::test]
async fn session_asks_reads_bool_question_and_ask_text() {
    let fx = WatchFx::new("ask", None, None);
    fx.w.add(NewRule {
        trigger: "session_asks".into(), target: "*".into(), title: "{name}: {detail}".into(),
        body: "{detail}".into(), level: "normal".into(), repeat: true, hours: 1.0, ..Default::default()
    }).unwrap();
    let ev = |q: bool, ask: Value, wt: &str| json!({"type": "sessions", "list": [{"session_id": "s1", "pid": 1, "name": "box", "status": "busy", "question": q, "ask": ask, "waiting_text": wt}]});
    fx.w.handle(&ev(false, Value::Null, ""));
    assert!(fx.said().is_empty());
    fx.w.handle(&ev(true, json!("Deploy now?\nExtra line"), "Waiting on the server"));
    assert!(fx.said().first().is_some_and(|s| s.contains("\"box: Deploy now?\"")));
    fx.w.handle(&ev(false, Value::Null, ""));
    fx.w.handle(&ev(true, Value::Null, ""));
    assert!(fx.said().first().is_some_and(|s| s.contains("\"box: Waiting on the server\"")));
}

#[test]
fn shikigami_all_done_observes_released_and_add_race() {
    let fx = WatchFx::new("rel", None, None);
    let states: Arc<Mutex<std::collections::HashMap<String, String>>> = Arc::new(Mutex::new([("i1".into(), "done".into()), ("i2".into(), "running".into())].into()));
    let st = states.clone();
    let _ = fx.w.worker_state.set(Box::new(move |id| st.lock().unwrap().get(id).cloned()));

    let r = fx.w.add(NewRule { trigger: "shikigami_all_done".into(), note: "all done".into(), hours: 1.0, shikigami: vec![("i1".into(), "alpha".into(), "running".into())], ..Default::default() }).unwrap();
    assert_eq!((&r["fired"], fx.said().len()), (&json!(true), 1));

    fx.w.add(NewRule { trigger: "shikigami_all_done".into(), note: "after release".into(), hours: 1.0, shikigami: vec![("i2".into(), "beta".into(), "running".into())], ..Default::default() }).unwrap();
    assert!(fx.said().is_empty());
    states.lock().unwrap().insert("i2".into(), "released".into());
    fx.w.handle(&json!({"type": "workers", "list": []}));
    assert!(fx.said().first().is_some_and(|s| s.contains("beta released")) && fx.w.rules().is_empty());
}

#[tokio::test]
async fn after_restart_wakes_on_next_start_and_keeps_newer_rules() {
    let mut fx = WatchFx::new("restart", None, None);
    assert!(fx.w.add(NewRule { trigger: "after_restart".into(), ..Default::default() }).unwrap_err().contains("a note for you, or a title"));
    let r1 = fx.w.add(NewRule { trigger: "after_restart".into(), note: "confirm deploy".into(), title: "deploy: {detail}".into(), level: "normal".into(), hours: 1.0, ..Default::default() }).unwrap();
    let id1 = r1["id"].as_str().unwrap().to_string();
    assert!(fx.w.listing().contains(&format!("{id1}: after_restart, expires in")));
    assert_eq!((&fx.w.rows()[0]["group"], &fx.w.rows()[0]["title"]), (&json!("reboot"), &json!("confirm deploy")));
    let started_at = r1["created"].as_f64().unwrap() + 1.0;

    fx.reopen();
    let r2 = fx.w.add(NewRule { trigger: "after_restart".into(), note: "next restart".into(), level: "normal".into(), hours: 1.0, ..Default::default() }).unwrap();
    let id2 = r2["id"].as_str().unwrap().to_string();
    let mut rules: Vec<Value> = serde_json::from_str(&std::fs::read_to_string(fx.dir.join("watches.json")).unwrap()).unwrap();
    rules.iter_mut().find(|r| r["id"] == id2).unwrap()["created"] = json!(started_at + 2.0);
    std::fs::write(fx.dir.join("watches.json"), serde_json::to_string(&rules).unwrap()).unwrap();
    fx.reopen();

    assert_eq!(fx.w.fire_after_restart(started_at, "The deploy started at 21:20 finished: deployed abc1234."), 1);
    let got = fx.said();
    assert!(got.len() == 1 && got[0].contains(&format!("watch {id1} fired: seimei restarted. The deploy started at 21:20 finished: deployed abc1234.")) && got[0].contains("Your note: confirm deploy") && got[0].contains("Pinged the user \"deploy: seimei restarted."));
    assert!(fx.w.rules().len() == 1 && fx.w.rules()[0]["id"] == id2);

    assert_eq!(fx.w.fire_after_restart(started_at + 10.0, ""), 1);
    assert_eq!(fx.said(), [format!("watch {id2} fired: seimei restarted.\nYour note: next restart")]);
    assert!(fx.w.rules().is_empty());
}

#[tokio::test]
async fn watches_use_configured_brand_in_rows_and_restart_notes() {
    let fx = WatchFx::new("brand", Some("kuro"), None);
    fx.w.add(NewRule { trigger: "time".into(), target: "in 10m".into(), note: "check build".into(), ..Default::default() }).unwrap();
    let r = fx.w.add(NewRule { trigger: "after_restart".into(), note: "verify".into(), hours: 1.0, ..Default::default() }).unwrap();
    assert_eq!(fx.w.rows().iter().find(|x| x["group"] == "time").unwrap()["sub"], "kuro");
    assert_eq!(fx.w.fire_after_restart(r["created"].as_f64().unwrap() + 1.0, ""), 1);
    assert!(fx.said()[0].contains("kuro restarted."));
}

#[test]
fn bundled_all_done_inlines_reports_and_tracks_suppression() {
    with_rt(|| {
        let fx = WatchFx::new("bundle", None, None);
        let long_report = format!("Alpha finished: {}", "x".repeat(800));
        let _ = fx.w.worker_report.set(Box::new(move |id| match id {
            "w1" => Some(long_report.clone()),
            "w2" => Some("Beta hit compile error in parser.rs".into()),
            _ => None,
        }));
        let r = fx.w.add(NewRule {
            trigger: "shikigami_all_done".into(), target: "alpha,beta".into(), note: "summarize both".into(),
            level: "normal".into(), hours: 24.0, bundle: true,
            shikigami: vec![("w1".into(), "alpha".into(), "running".into()), ("w2".into(), "beta".into(), "running".into())],
            ..Default::default()
        }).unwrap();
        assert_eq!(r["bundle"], json!(true));
        assert!(fx.w.listing().contains(", bundled") && fx.w.bundles_worker("w1") && fx.w.bundles_worker("w2") && !fx.w.bundles_worker("w3"));

        fx.w.handle(&json!({"type": "workers", "list": [{"id": "w1", "name": "alpha", "state": "done"}]}));
        assert!(fx.said().is_empty() && fx.w.bundles_worker("w2"));
        fx.w.handle(&json!({"type": "workers", "list": [{"id": "w2", "name": "beta", "state": "failed"}]}));
        let got = fx.said();
        assert!(got.len() == 1 && got[0].contains("Your note: summarize both") && got[0].contains("\nReports:\n- alpha (done): Alpha finished:") && got[0].contains("...") && got[0].contains("\n- beta (failed): Beta hit compile error in parser.rs"));
        assert!(fx.w.bundles_worker("w2") && !fx.w.bundles_worker("w2"));
    });
}

#[test]
fn one_shot_after_restart_file_saves_and_consumes_atomically() {
    let fx = WatchFx::new("ar-file", None, None);
    assert_eq!(seimei_core::watches::take_after_restart_note(&fx.dir), None);
    assert!(seimei_core::watches::save_after_restart_note(&fx.dir, "  verify deploy & run smoke  ").unwrap());
    assert!(fx.dir.join("after_restart").exists());
    assert_eq!(seimei_core::watches::take_after_restart_note(&fx.dir).as_deref(), Some("verify deploy & run smoke"));
    assert!(!fx.dir.join("after_restart").exists() && seimei_core::watches::take_after_restart_note(&fx.dir).is_none());
    assert!(seimei_core::watches::save_after_restart_note(&fx.dir, "temp").unwrap());
    assert!(!seimei_core::watches::save_after_restart_note(&fx.dir, "   ").unwrap() && !fx.dir.join("after_restart").exists());
}
