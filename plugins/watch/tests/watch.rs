#![cfg(unix)]
#![allow(clippy::possible_missing_else)]
//! tests/cases.json: the watch tools' text and calls against a fake adb and accessibility service.
#[path = "../../../crates/core/tests/it/env.rs"]
mod env;
use seimei_plugin_watch::{self as w, Watch};
use serde_json::{Value, json};
use std::{
    io::{BufRead, BufReader, Write},
    net::TcpListener,
    path::PathBuf,
    sync::{Arc, Mutex},
};
fn txt(r: &Value) -> (String, bool) {
    let s = r["content"][1]["text"].as_str().or(r["content"][0]["text"].as_str()).unwrap().to_string();
    (s, r["isError"] == true)
}
fn fake(e: &mut env::Env, n: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("seimei-watch-{n}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    let f = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fakes");
    e.set("PATH", format!("{}:{}", f.display(), std::env::var("PATH").unwrap_or_default()));
    e.set("FAKE_ADB", &d);
    d
}
fn ran(d: &std::path::Path) -> Vec<String> {
    let mut o = vec![];
    for l in std::fs::read_to_string(d.join("log")).unwrap_or_default().lines() {
        let mut a: Vec<String> = serde_json::from_str(l).unwrap();
        if a[0] == "-s" {
            a.drain(..2);
        }
        if a[0] != "get-state" && a[0] != "forward" {
            o.push(a.join(" "));
        }
    }
    o
}
#[tokio::test]
async fn cases() {
    let doc: Value = serde_json::from_str(include_str!("cases.json")).unwrap();
    let mut f = vec![];
    for c in doc["tree"].as_array().unwrap() {
        let g = w::describe_tree(&c["result"], c["filter"].as_str().unwrap());
        if g != c["want"] {
            f.push(format!("{}: {g}", c["name"]));
        }
    }
    for c in doc["media"].as_array().unwrap() {
        let g = w::describe_media(c["dump"].as_str().unwrap());
        if g != c["want"] {
            f.push(format!("{}: {g}", c["name"]));
        }
    }
    for c in doc["volume"].as_array().unwrap() {
        let g = w::describe_volume(&c["result"]);
        if g != c["want"] {
            f.push(format!("{}: {g}", c["name"]));
        }
    }
    {
        let mut e = env::Env::lock();
        let d = fake(&mut e, "calls");
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        std::fs::write(d.join("port"), l.local_addr().unwrap().port().to_string()).unwrap();
        let rep = Arc::new(Mutex::new(Vec::<Value>::new()));
        let ask = Arc::new(Mutex::new(Vec::<Value>::new()));
        let (r, a) = (rep.clone(), ask.clone());
        std::thread::spawn(move || {
            for c in l.incoming().flatten() {
                let mut s = String::new();
                BufReader::new(&c).read_line(&mut s).unwrap();
                a.lock().unwrap().push(serde_json::from_str::<Value>(&s).unwrap());
                let y = r.lock().unwrap().remove(0);
                if !y.is_null() {
                    (&c).write_all(format!("{y}\n").as_bytes()).unwrap();
                }
            }
        });
        let watch = Watch::new(&toml::Table::new());
        for c in doc["calls"].as_array().unwrap() {
            for n in ["log", "state", "after_connect", "shell.json"] {
                let _ = std::fs::remove_file(d.join(n));
            }
            for n in ["state", "after_connect"] {
                if let Some(s) = c[n].as_str() {
                    std::fs::write(d.join(n), s).unwrap();
                }
            }
            std::fs::write(d.join("shell.json"), c.get("shell").unwrap_or(&json!({})).to_string()).unwrap();
            *rep.lock().unwrap() = c["service"].as_array().cloned().unwrap_or_default();
            ask.lock().unwrap().clear();
            let got = txt(&watch.run(c["tool"].as_str().unwrap(), &c["args"], &d).await);
            let want = (c["want"].as_str().unwrap().to_string(), c["error"] == true);
            if got != want {
                f.push(format!("{}: got {got:?}", c["name"]));
            }
            if let Some(cmds) = c["ran"].as_array() {
                let cmds: Vec<String> = cmds.iter().map(|s| s.as_str().unwrap().to_string()).collect();
                if ran(&d) != cmds {
                    f.push(format!("{}: ran {:?}", c["name"], ran(&d)));
                }
            }
            let wa = c["asked"].as_array().cloned().unwrap_or_default();
            if *ask.lock().unwrap() != wa {
                f.push(format!("{}: asked {:?}", c["name"], ask.lock().unwrap()));
            }
        }
        let _ = std::fs::remove_dir_all(&d);
    }
    {
        let mut e = env::Env::lock();
        let d = fake(&mut e, "screen");
        let mut png = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR".to_vec();
        png.extend([0, 0, 1, 194, 0, 0, 1, 194, 8, 6, 0, 0, 0]);
        std::fs::write(d.join("screen.png"), &png).unwrap();
        let watch = Watch::new(&toml::Table::new());
        let (t, err) = txt(&watch.run("screen", &json!({}), &d).await);
        assert!(!err, "{t}");
        let (path, note) = t.split_once('\n').unwrap();
        assert!(path.starts_with(&d.join("watch-shots").display().to_string()) && path.ends_with(".png"), "{path}");
        assert_eq!(std::fs::read(path).unwrap(), png);
        assert_eq!(note, "The watch's screen, 450x450; tap and swipe take pixels of this image.");
        assert_eq!(ran(&d), ["exec-out screencap -p"]);
        let r = watch.run("screen", &json!({"show": true}), &d).await;
        assert_eq!(r["content"][0]["type"], "image");
        assert_eq!(r["content"][0]["mimeType"], "image/png");
        std::fs::write(d.join("screen.png"), b"error: closed").unwrap();
        let (t, err) = txt(&watch.run("screen", &json!({}), &d).await);
        assert!(err && t == "screencap gave no PNG: error: closed", "{t}");
        let _ = std::fs::remove_dir_all(&d);
    }
    {
        let mut e = env::Env::lock();
        let d = fake(&mut e, "serial");
        let watch = Watch::new(&"serial = \"R3CT1234\"".parse().unwrap());
        let r = watch.run("key", &json!({"key": "home"}), &d).await;
        assert_eq!(txt(&r), ("Pressed home.".into(), false));
        let l = std::fs::read_to_string(d.join("log")).unwrap();
        assert!(l.lines().all(|x| x.starts_with("[\"-s\", \"R3CT1234\"")), "{l}");
        let _ = std::fs::remove_dir_all(&d);
    }
    for x in &f {
        eprintln!("FAIL {x}");
    }
    assert!(f.is_empty(), "{} text cases failed", f.len());
}
