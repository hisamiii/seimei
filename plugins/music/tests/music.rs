#![cfg(unix)]
#[path = "../../../crates/core/tests/it/env.rs"]
mod env;
use seimei_plugin_music as m;
use serde_json::{Value as V, json as j};
use std::{
    io::{BufRead, BufReader, Write},
    os::unix::net::UnixListener,
    sync::Mutex,
};
static SH: Mutex<(V, Vec<V>)> = Mutex::new((V::Null, Vec::new()));
#[tokio::test]
async fn cases() {
    let d: V = serde_json::from_str(include_str!("cases.json")).unwrap();
    let (ds, cs) = (d["describe"].as_array().unwrap(), d["calls"].as_array().unwrap());
    let mut f = Vec::new();
    for c in ds {
        let g = m::describe(c["cmd"].as_str().unwrap(), &c["result"]);
        f.extend((g != c["want"]).then(|| format!("{}: {g}", c["name"])));
    }
    let s = std::env::temp_dir().join(format!("seimei-ql-{}.sock", std::process::id()));
    let _ = std::fs::remove_file(&s);
    let l = UnixListener::bind(&s).unwrap();
    let mut e = env::Env::lock();
    e.set("SEIMEI_QL_SOCK", &s);
    std::thread::spawn(move || {
        for c in l.incoming().flatten() {
            let mut ln = String::new();
            BufReader::new(&c).read_line(&mut ln).unwrap();
            let q: V = serde_json::from_str(&ln).unwrap();
            let mut sh = SH.lock().unwrap();
            sh.1.extend((q["cmd"] != "search").then(|| q.clone()));
            let r = j!({"result": if q["cmd"] == "search" { j!({"songs": sh.0.clone()}) } else { j!({}) }});
            (&c).write_all(format!("{r}\n").as_bytes()).unwrap();
        }
    });
    for c in cs {
        *SH.lock().unwrap() = (c["found"].clone(), vec![]);
        m::call("music", &j!({"command": c["command"], "args": c["args"]})).await;
        let g = SH.lock().unwrap().1.clone();
        f.extend((g != [c["sent"].clone()]).then(|| format!("{}: sent {g:?}", c["command"])));
    }
    let _ = std::fs::remove_file(&s);
    f.iter().for_each(|x| eprintln!("FAIL {x}"));
    assert!(f.is_empty(), "music.json: {} of {} failed", f.len(), ds.len() + cs.len());
}
