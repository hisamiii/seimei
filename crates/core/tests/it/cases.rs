//! Golden JSON case runners covering all shared `tests/cases/*.json` files.

use std::io::Write;
use std::net::IpAddr;
use std::path::Path;
use std::sync::{Arc, Mutex};

use seimei_core::auth::password_problem;
use seimei_core::cost::{PRICES, Spend, Tokens, cost, week_start};
use seimei_core::dispatcher::{Class, class, head, quoted, why};
use seimei_core::events::EventLog;
use seimei_core::push::{Fcm, Push, WebPush};
use seimei_core::sessions::{self, SessionEvents};
use seimei_core::tasks::{Board, Fields, NewTask};
use seimei_core::terminal::{dialog, draft, permission, question, survey, visible};
use seimei_core::tools::{PEEK_FULL_MAX, capped, summon_problem, whole};
use seimei_core::util::now;
use seimei_core::watches::{NewRule, Watches};
use seimei_core::workers::{
    Batch, Out, Record, first_line, flushed, queue, slug, split_title, stoppable, thread_name, title_of,
};
use seimei_core::{archive, boot, metrics, permissions};
use serde_json::{Value, json};

fn load(name: &str) -> Value {
    let p = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/cases").join(name);
    serde_json::from_str(&std::fs::read_to_string(p).unwrap()).unwrap()
}

fn check_fails(name: &str, fails: &[String]) {
    for f in fails {
        eprintln!("FAIL {f}");
    }
    assert!(fails.is_empty(), "{name}: {} failed", fails.len());
}

#[test]
fn permission_password_and_voice_cases() {
    let mut fails = vec![];
    for c in load("permissions.json")["cases"].as_array().unwrap() {
        let (o, u) = permissions::options(
            c["tool"].as_str().unwrap(),
            c["suggestions"].as_array().unwrap(),
            c["ceiling"].as_str().unwrap(),
        );
        if Value::from(o) != c["options"] || Value::Object(u) != c["updates"] {
            fails.push(format!("perm {}", c["what"]));
        }
    }
    for c in load("password.json")["cases"].as_array().unwrap() {
        let got = password_problem(c["password"].as_str().unwrap());
        if got.is_some() != (c["ok"] == false) {
            fails.push(format!("pw {}: {got:?}", c["password"]));
        }
    }
    for c in load("voice.json")["private"].as_array().unwrap() {
        let ip: IpAddr = c[0].as_str().unwrap().parse().unwrap();
        if seimei_core::util::private_ip(ip) != c[1].as_bool().unwrap() {
            fails.push(format!("ip {ip}"));
        }
    }
    check_fails("perm/pw/voice", &fails);
}

#[test]
fn marker_screen_and_boot_cases() {
    let doc = load("markers.json");
    let mut fails = vec![];
    for c in doc["head"].as_array().unwrap() {
        let got = head(c["text"].as_str().unwrap(), c["final"] == true)
            .map(|(l, q, r)| json!({"lanes": l, "quote": q, "rest": r}))
            .unwrap_or(Value::Null);
        if got != c["head"] {
            fails.push(format!("head {}", c["text"]));
        }
    }
    for c in doc["why"].as_array().unwrap() {
        if why(c["text"].as_str().unwrap()) != c["why"] {
            fails.push(format!("why {}", c["text"]));
        }
    }
    for c in doc["class"].as_array().unwrap() {
        let want = match c["class"].as_str().unwrap() {
            "user" => Class::User,
            "noise" => Class::Noise,
            _ => Class::Other,
        };
        if class(c["text"].as_str().unwrap()) != want {
            fails.push(format!("class {}", c["text"]));
        }
    }
    for c in doc["quoted"].as_array().unwrap() {
        let (chip, line) = quoted(&c["event"]);
        if chip != c["chip"] || line != c["line"] {
            fails.push(format!("quoted {}", c["event"]));
        }
    }
    let sc = load("screens.json");
    for c in sc["screens"].as_array().unwrap() {
        let (name, text) = (c["name"].as_str().unwrap(), c["screen"].as_str().unwrap());
        let mut q = question(text).unwrap_or(Value::Null);
        if let Some(o) = q.as_object_mut() {
            let id = o.shift_remove("tool_id").unwrap_or_default();
            if !id.as_str().is_some_and(|i| i.starts_with("screen:") && i.len() == 23) {
                fails.push(format!("screen {name} id"));
            }
        }
        let got = json!({"dialog": dialog(text), "survey": survey(text), "draft": draft(text), "question": q, "permission": permission(text)});
        for k in ["dialog", "survey", "draft", "question", "permission"] {
            if got[k] != c[k] {
                fails.push(format!("screen {name} {k}"));
            }
        }
    }
    let screens: Vec<&Value> = sc["screens"].as_array().unwrap().iter().collect();
    for v in sc["visible"].as_array().unwrap() {
        let text = screens.iter().find(|s| s["name"] == v["screen"]).unwrap()["screen"].as_str().unwrap();
        if visible(text, v["question"].as_str().unwrap(), v["n"].as_i64().unwrap(), v["label"].as_str().unwrap())
            != v["visible"]
        {
            fails.push(format!("visible {}", v["screen"]));
        }
    }
    for c in load("boot.json")["cases"].as_array().unwrap() {
        let workers: Vec<(String, String)> = c["workers"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|p| (p[0].as_str().unwrap().into(), p[1].as_str().unwrap().into()))
            .collect();
        let resumed: Vec<String> =
            c["resumed"].as_array().into_iter().flatten().map(|v| v.as_str().unwrap().into()).collect();
        let sessions: Vec<Value> = c["sessions"].as_array().cloned().unwrap_or_default();
        let notes: Vec<Value> = c["notes"].as_array().cloned().unwrap_or_default();
        let got = boot::report(&workers, &resumed, &sessions, &notes);
        if got != c["text"].as_str().unwrap_or("") {
            fails.push(format!("boot {}", c["name"]));
        }
    }
    check_fails("markers/screens/boot", &fails);
}

#[test]
fn view_and_worker_cases() {
    let mut env = crate::env::Env::lock();
    env.set("TZ", "UTC");
    let doc = load("views.json");
    let mut fails = vec![];
    let mut priced = vec![];
    for c in doc["cost"].as_array().unwrap() {
        let (usd, key) = cost(c["model"].as_str().unwrap(), &Tokens::from_json(&c["usage"]));
        if (usd - c["usd"].as_f64().unwrap()).abs() > 1e-6 || key != c["key"].as_str() {
            fails.push(format!("cost {c}"));
        }
        priced.extend(key);
    }
    for (k, _) in PRICES {
        if !priced.contains(&k) {
            fails.push(format!("missing price {k}"));
        }
    }
    for c in doc["week_start"].as_array().unwrap() {
        if week_start(c["now"].as_f64().unwrap(), c["resets_at"].as_f64()) != c["start"].as_f64().unwrap() {
            fails.push(format!("week {c}"));
        }
    }
    for c in doc["metrics"].as_array().unwrap() {
        let s = &c["spend"];
        let n = |k: &str| s[k].as_u64().unwrap_or(0);
        let spend = s.is_object().then(|| Spend {
            usd: s["usd"].as_f64().unwrap_or(0.0),
            input: n("input"),
            cache_read: n("cache_read"),
            cache_write: n("cache_write"),
            output: n("output"),
            calls: n("calls"),
            context: n("context"),
        });
        let rec = Record::parse(c["rec"].clone()).unwrap();
        let got = metrics::worker(
            &rec,
            c["log"].as_array().unwrap(),
            c["events"].as_array().unwrap(),
            spend.as_ref(),
            c["now"].as_f64().unwrap(),
        );
        if got != c["metrics"] {
            fails.push(format!("metrics {}", c["what"]));
        }
    }
    for c in doc["archive"].as_array().unwrap() {
        let got =
            archive::hidden(&c["mark"], c["last"].as_f64().unwrap(), c["active"] == true, c["now"].as_f64().unwrap());
        if got != (c["hidden"] == true) {
            fails.push(format!("archive {}", c["what"]));
        }
    }

    let wd = load("workers.json");
    let s = |v: &Value| v.as_str().unwrap().to_string();
    for c in wd["slug"].as_array().unwrap() {
        if json!(slug(&s(&c["name"]))) != c["slug"] {
            fails.push(format!("slug {}", c["name"]));
        }
    }
    for c in wd["title_of"].as_array().unwrap() {
        if json!(title_of(&s(&c["task"]), &s(&c["name"]))) != c["title"] {
            fails.push(format!("title_of {}", c["task"]));
        }
    }
    for c in wd["thread_name"].as_array().unwrap() {
        if json!(thread_name(&s(&c["text"]))) != c["name"] {
            fails.push(format!("thread_name {}", c["text"]));
        }
    }
    for c in wd["split_title"].as_array().unwrap() {
        let (t, r) = split_title(&s(&c["text"]));
        if json!([t, r]) != json!([c["title"], c["rest"]]) {
            fails.push(format!("split_title {}", c["text"]));
        }
    }
    for c in wd["first_line"].as_array().unwrap() {
        if json!(first_line(&s(&c["text"]), c["n"].as_u64().unwrap() as usize)) != c["line"] {
            fails.push("first_line".into());
        }
    }
    for c in wd["summon_problem"].as_array().unwrap() {
        if json!(summon_problem(&c["args"])) != c["problem"] {
            fails.push(format!("summon {}", c["args"]));
        }
    }
    for c in wd["batch"].as_array().unwrap() {
        let mut b: Batch = vec![];
        for call in c["calls"].as_array().unwrap() {
            let (kind, line, urgent, key) = match call[0].as_str().unwrap() {
                "tell" => {
                    let (id, text) = (s(&call[1]), s(&call[2]));
                    let line = match id.as_str() {
                        "w1" => format!("shikigami runner (w1) {text}"),
                        "w2" => format!("shikigami app-tester (w2) {text}"),
                        _ => text,
                    };
                    ("tell", line, call[3] == true, call[4].as_str())
                }
                _ => ("notify", s(&call[1]), call[2] == true, call[3].as_str()),
            };
            let _ = kind;
            queue(&mut b, &line, urgent, key);
        }
        let got: Vec<Value> = flushed(&b)
            .into_iter()
            .map(|o| match o {
                Out::Wake(t) => json!(["wake", t, Value::Null]),
                Out::Note(t, k) => json!(["note", t, k]),
            })
            .collect();
        if json!(got) != c["dispatcher"] {
            fails.push(format!("batch {c}"));
        }
    }
    for c in wd["capped"].as_array().unwrap() {
        let ls: Vec<String> = c["lines"].as_array().unwrap().iter().map(s).collect();
        if capped(&s(&c["head"]), &ls, &s(&c["full"])) != s(&c["text"]) {
            fails.push(format!("capped {}", c["head"]));
        }
    }
    assert!(whole("h", Some(&"y".repeat(PEEK_FULL_MAX + 10)), "f").contains("10 more characters left out"));
    assert_eq!(whole("h", None, "f"), "h\nIt has sent no message yet.");
    assert!(stoppable("starting") && stoppable("running") && stoppable("asking") && !stoppable("done"));
    check_fails("views/workers", &fails);
}

#[test]
fn session_event_and_timeline_cases() {
    let doc = load("sessionevents.json");
    let dir = std::env::temp_dir().join(format!("seimei-sessev-{}", std::process::id()));
    let folder = dir.join("projects/-qa-proj");
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::create_dir_all(dir.join("jobs")).unwrap();
    let mut env = crate::env::Env::lock();
    env.set("CLAUDE_CONFIG_DIR", &dir);
    env.remove("SEIMEI_TEST_SESSIONS");
    let (mut ev, mut fails) = (SessionEvents::default(), vec![]);
    for (i, step) in doc["steps"].as_array().unwrap().iter().enumerate() {
        for (sid, rows) in step["write"].as_object().unwrap() {
            let mut f = std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(folder.join(format!("{sid}.jsonl")))
                .unwrap();
            for r in rows.as_array().unwrap() {
                writeln!(f, "{r}").unwrap();
            }
        }
        let rows: Vec<Value> = step["rows"]
            .as_array()
            .unwrap()
            .iter()
            .map(|r| {
                let mut r = r.clone();
                r["cwd"] = json!(r["cwd"].as_str().unwrap().replace("{claude}", &dir.display().to_string()));
                r
            })
            .collect();
        let got: Vec<Value> = ev.scan(&rows).into_iter().map(|(l, u, k)| json!([l, u, k])).collect();
        if json!(got) != step["lines"] {
            fails.push(format!("step {i}"));
        }
    }
    let file = dir.join("timeline.jsonl");
    for c in doc["timeline"].as_array().unwrap() {
        let whole: String = c["rows"].as_array().unwrap().iter().map(|r| format!("{r}\n")).collect();
        std::fs::write(&file, format!("{whole}{}", c["partial"].as_str().unwrap_or(""))).unwrap();
        let tl = sessions::timeline(&file, Some(0), 400);
        let got: Vec<Value> =
            tl["events"].as_array().unwrap().iter().map(|e| json!([e["id"], e["type"], e.get("text")])).collect();
        if json!(got) != c["events"] || tl["next"] != json!(whole.len()) {
            fails.push(format!("tl {}", c["what"]));
        }
    }
    let _ = std::fs::remove_dir_all(&dir);
    check_fails("sessionevents", &fails);
}

fn fits(want: &Value, got: &Value) -> bool {
    match want {
        Value::Null => got.is_null(),
        Value::String(s) if s == "<set>" => !got.is_null(),
        Value::Object(m) => got.is_object() && m.iter().all(|(k, v)| fits(v, &got[k])),
        _ => want == got,
    }
}

#[test]
fn board_cases() {
    let doc = load("tasks.json");
    let mut fails = vec![];
    for (si, s) in doc["scenarios"].as_array().unwrap().iter().enumerate() {
        let dir = std::env::temp_dir().join(format!("seimei-board-{}-{si}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("tasks.json");
        std::fs::write(&path, s.get("start").unwrap_or(&doc["seed"]).to_string()).unwrap();
        let mut b = Board::open(&path, None);
        for (i, step) in s["steps"].as_array().unwrap().iter().enumerate() {
            let (a, want, do_) = (&step["args"], &step["expect"], step["do"].as_str().unwrap());
            let name = format!("{} [{i}] {do_}", s["what"]);
            let st = |k: &str| a[k].as_str();
            let txt = |k: &str| a[k].as_str().map(String::from);
            let task = |r: Result<seimei_core::tasks::Task, _>| r.map(|t| json!(t));
            let out: Result<Value, seimei_core::tasks::Error> = match do_ {
                "look" => Ok(Value::Null),
                "reload" => {
                    b = Board::open(&path, None);
                    Ok(Value::Null)
                }
                "add" => task(b.add(NewTask {
                    state: st("state").unwrap_or("open"),
                    worker: st("worker"),
                    numbered: a["numbered"].as_bool().unwrap_or(true),
                    tid: st("tid"),
                    ..NewTask::new(st("title").unwrap(), st("project").unwrap(), st("owner").unwrap())
                })),
                "add_many" => {
                    for n in 0..a["n"].as_u64().unwrap() {
                        let t = format!("{} {n}", st("title").unwrap());
                        b.add(NewTask {
                            state: st("state").unwrap(),
                            ..NewTask::new(&t, st("project").unwrap(), st("owner").unwrap())
                        })
                        .unwrap();
                    }
                    Ok(Value::Null)
                }
                "update" => task(b.update(
                    st("id").unwrap(),
                    &Fields {
                        title: txt("title"),
                        project: txt("project"),
                        owner: txt("owner"),
                        worker: txt("worker"),
                        state: txt("state"),
                        note: txt("note"),
                    },
                )),
                "remove" => task(b.remove(st("id").unwrap())),
                "tick" => task(b.tick(st("id").unwrap(), a["done"] == true)),
                "order" => b
                    .order(
                        &a["ids"]
                            .as_array()
                            .unwrap()
                            .iter()
                            .map(|v| v.as_str().unwrap().into())
                            .collect::<Vec<String>>(),
                    )
                    .map(|ts| json!(ts)),
                "attach" => task(b.attach(
                    st("worker").unwrap(),
                    st("owner").unwrap(),
                    st("task").unwrap(),
                    st("project").unwrap(),
                    st("title").unwrap(),
                    st("link"),
                )),
                "follow" => {
                    b.follow(st("worker").unwrap(), st("wstate").unwrap());
                    Ok(Value::Null)
                }
                "start" => {
                    task(b.start(st("worker").unwrap(), st("name").unwrap(), st("wstate").unwrap(), st("id").unwrap()))
                }
                "give" => task(b.give(st("worker").unwrap(), st("owner").unwrap(), st("id").unwrap())),
                "ship" => task(b.ship(st("worker").unwrap(), st("name").unwrap(), st("id").unwrap())),
                "step" => {
                    b.step(st("worker").unwrap(), st("sid").unwrap(), st("title"), st("state"));
                    Ok(Value::Null)
                }
                "age" => {
                    let mut data: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
                    for t in data["tasks"].as_array_mut().unwrap() {
                        if t["id"] == a["id"] {
                            for (f, ago) in [
                                ("since", "since_ago"),
                                ("updated", "updated_ago"),
                                ("done_at", "done_ago"),
                                ("asked", "asked_ago"),
                            ] {
                                if let Some(sec) = a[ago].as_f64() {
                                    t[f] = json!(now() - sec);
                                }
                            }
                        }
                    }
                    std::fs::write(&path, data.to_string()).unwrap();
                    b = Board::open(&path, None);
                    Ok(Value::Null)
                }
                "drift" => {
                    let ws: Vec<(String, String, String)> = a["workers"]
                        .as_object()
                        .unwrap()
                        .iter()
                        .map(|(id, v)| (id.clone(), v[0].as_str().unwrap().into(), v[1].as_str().unwrap().into()))
                        .collect();
                    Ok(json!(b.drift(&ws, now())))
                }
                "stale" => Ok(json!(b.stale_note(now()))),
                "archived" => {
                    let h = b.archived(st("q").unwrap_or(""), 100);
                    Ok(json!({"n": h.len(), "first": h.first().map(|t| t.id.clone())}))
                }
                "tool" => {
                    let (t, e) = b.tool(a);
                    Ok(json!({"text": t, "error": e}))
                }
                o => panic!("unknown step {o}"),
            };
            let out = match (out, want.get("error")) {
                (Err(e), Some(w)) => {
                    if e.to_string() != *w {
                        fails.push(format!("{name}: err {e}"));
                    }
                    Value::Null
                }
                (Ok(_), Some(_)) => {
                    fails.push(format!("{name}: no err"));
                    continue;
                }
                (Err(e), None) => {
                    fails.push(format!("{name}: {e}"));
                    continue;
                }
                (Ok(v), None) => v,
            };
            if let Some(r) = want.get("result")
                && !fits(r, &out)
            {
                fails.push(format!("{name} result"));
            }
            let tasks = json!(b.tasks());
            for (id, sub) in want["tasks"].as_object().into_iter().flatten() {
                let got =
                    tasks.as_array().unwrap().iter().find(|t| t["id"] == id.as_str()).cloned().unwrap_or(Value::Null);
                if !(if sub.is_null() { got.is_null() } else { fits(sub, &got) }) {
                    fails.push(format!("{name} task {id}"));
                }
            }
            let text = out["text"].as_str().or(out.as_str()).unwrap_or("");
            for p in want["text_has"].as_array().into_iter().flatten() {
                if !text.contains(p.as_str().unwrap()) {
                    fails.push(format!("{name} has {p}"));
                }
            }
            for p in want["text_lacks"].as_array().into_iter().flatten() {
                if text.contains(p.as_str().unwrap()) {
                    fails.push(format!("{name} lacks {p}"));
                }
            }
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
    check_fails("tasks.json", &fails);
}

#[test]
fn watch_cases() {
    let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
    let _g = rt.enter();
    let doc = load("watches.json");
    let dir = std::env::temp_dir().join(format!("seimei-watch-cases-{}", seimei_core::util::uuid4()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("watches.json"), doc["start"].to_string()).unwrap();
    let told: Arc<Mutex<Vec<String>>> = Arc::default();
    let ev = Arc::new(EventLog::open(&dir.join("events.jsonl")).unwrap());
    let push = Push::new(ev, None, Fcm::new(dir.join("fcm.json")), WebPush::new(dir.join("vapid.pem"), "x"));
    let t = told.clone();
    let w = Watches::new(&dir.join("watches.json"), push, Box::new(move |l| t.lock().unwrap().push(l.into())));
    let mut ids: Vec<String> = vec![];
    let clock = regex::Regex::new(r"\b(Mon|Tue|Wed|Thu|Fri|Sat|Sun)( \d{4}-\d{2}-\d{2})? \d{2}:\d{2}\b").unwrap();
    let secs = regex::Regex::new(r"\b\d+s\b").unwrap();
    let dt = dir.display().to_string();
    let norm = |ids: &[String], x: &str| {
        let mut x = secs.replace_all(&clock.replace_all(x, "TIME").replace(&dt, "DIR"), "Ns").into_owned();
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
            let nr = NewRule {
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
                ..Default::default()
            };
            match w.add(nr) {
                Ok(r) => {
                    ids.push(r["id"].as_str().unwrap().into());
                    got["added"] = json!(true);
                }
                Err(e) => got["error"] = json!(e),
            }
        } else if let Some(ev) = step.get("event") {
            w.handle(ev);
        } else if let Some(n) = step["tick"].as_f64() {
            w.tick_at(now() + n);
        } else if step.get("tick").is_some() {
            w.tick();
        } else if step.get("ended").is_some() {
            for _ in 0..100 {
                if !w
                    .rules()
                    .iter()
                    .filter(|r| r["trigger"] == "command_exits")
                    .any(|r| !Path::new(r["exit"].as_str().unwrap()).exists())
                {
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
            got["rows"] = json!(
                w.rows()
                    .into_iter()
                    .map(|mut r| {
                        r.as_object_mut().unwrap().shift_remove("at");
                        json!(norm(&ids, &r.to_string()))
                    })
                    .collect::<Vec<_>>()
            );
        }
        got["told"] = json!(told.lock().unwrap()[before..].iter().map(|x| norm(&ids, x)).collect::<Vec<_>>());
        got["rules"] = json!(
            w.rules()
                .into_iter()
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
                .collect::<Vec<_>>()
        );
        for k in ["added", "error", "removed", "text", "rows", "told", "rules"] {
            if got.get(k) != step.get(k) {
                fails.push(format!("step {i} {k}: {}", got[k]));
            }
        }
    }
    let _ = std::fs::remove_dir_all(&dir);
    check_fails("watches.json", &fails);
}
