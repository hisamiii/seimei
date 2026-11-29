//! tests/cases.json: the watch tools' text, and what a call runs on a fake adb and asks a fake accessibility service.

#[path = "../../../crates/core/tests/it/env.rs"]
mod env;

use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use seimei_plugin_watch::{self as watch, Watch};
use serde_json::{Value, json};

fn cases() -> Value {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/cases.json");
    serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap()
}

fn text(r: &Value) -> (String, bool) {
    (r["content"][1]["text"].as_str().or(r["content"][0]["text"].as_str()).unwrap().to_string(), r["isError"] == true)
}

/// A folder for the fake adb, with the fake first on PATH.
fn fake_adb(env: &mut env::Env, name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("seimei-watch-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let fakes = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fakes");
    env.set("PATH", format!("{}:{}", fakes.display(), std::env::var("PATH").unwrap_or_default()));
    env.set("FAKE_ADB", &dir);
    dir
}

/// The adb commands in the fake's log, without the serial and without the state checks and forwards around each call.
fn ran(dir: &Path) -> Vec<String> {
    let log = std::fs::read_to_string(dir.join("log")).unwrap_or_default();
    let mut out = vec![];
    for line in log.lines() {
        let mut args: Vec<String> = serde_json::from_str(line).unwrap();
        if args[0] == "-s" {
            args.drain(..2);
        }
        if args[0] != "get-state" && args[0] != "forward" {
            out.push(args.join(" "));
        }
    }
    out
}

#[test]
fn text_cases() {
    let doc = cases();
    let mut fails = vec![];
    for c in doc["tree"].as_array().unwrap() {
        let got = watch::describe_tree(&c["result"], c["filter"].as_str().unwrap());
        if got != c["want"] {
            fails.push(format!("{}: {got}", c["name"]));
        }
    }
    for c in doc["media"].as_array().unwrap() {
        let got = watch::describe_media(c["dump"].as_str().unwrap());
        if got != c["want"] {
            fails.push(format!("{}: {got}", c["name"]));
        }
    }
    for c in doc["volume"].as_array().unwrap() {
        let got = watch::describe_volume(&c["result"]);
        if got != c["want"] {
            fails.push(format!("{}: {got}", c["name"]));
        }
    }
    for f in &fails {
        eprintln!("FAIL {f}");
    }
    assert!(fails.is_empty(), "{} text cases failed", fails.len());
}

#[tokio::test]
async fn call_cases() {
    let doc = cases();
    let mut env = env::Env::lock();
    let dir = fake_adb(&mut env, "calls");
    // The accessibility service: each connection gets the next reply, and null closes without one, as adb does when nothing listens.
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    std::fs::write(dir.join("port"), listener.local_addr().unwrap().port().to_string()).unwrap();
    let replies: Arc<Mutex<Vec<Value>>> = Arc::default();
    let asked: Arc<Mutex<Vec<Value>>> = Arc::default();
    let (r, a) = (replies.clone(), asked.clone());
    std::thread::spawn(move || {
        for conn in listener.incoming().flatten() {
            let mut line = String::new();
            BufReader::new(&conn).read_line(&mut line).unwrap();
            a.lock().unwrap().push(serde_json::from_str::<Value>(&line).unwrap());
            let reply = r.lock().unwrap().remove(0);
            if !reply.is_null() {
                (&conn).write_all(format!("{reply}\n").as_bytes()).unwrap();
            }
        }
    });
    let w = Watch::new(&toml::Table::new());
    let calls = doc["calls"].as_array().unwrap();
    let mut fails = vec![];
    for c in calls {
        for f in ["log", "state", "after_connect", "shell.json"] {
            let _ = std::fs::remove_file(dir.join(f));
        }
        for f in ["state", "after_connect"] {
            if let Some(s) = c[f].as_str() {
                std::fs::write(dir.join(f), s).unwrap();
            }
        }
        std::fs::write(dir.join("shell.json"), c.get("shell").unwrap_or(&json!({})).to_string()).unwrap();
        *replies.lock().unwrap() = c["service"].as_array().cloned().unwrap_or_default();
        asked.lock().unwrap().clear();

        let got = text(&w.run(c["tool"].as_str().unwrap(), &c["args"], &dir).await);
        let want = (c["want"].as_str().unwrap().to_string(), c["error"] == true);
        if got != want {
            fails.push(format!("{}: got {got:?}", c["name"]));
        }
        if let Some(cmds) = c["ran"].as_array() {
            let cmds: Vec<String> = cmds.iter().map(|s| s.as_str().unwrap().to_string()).collect();
            if ran(&dir) != cmds {
                fails.push(format!("{}: ran {:?}", c["name"], ran(&dir)));
            }
        }
        let want_asked = c["asked"].as_array().cloned().unwrap_or_default();
        if *asked.lock().unwrap() != want_asked {
            fails.push(format!("{}: asked {:?}", c["name"], asked.lock().unwrap()));
        }
    }
    let _ = std::fs::remove_dir_all(&dir);
    for f in &fails {
        eprintln!("FAIL {f}");
    }
    assert!(fails.is_empty(), "{} of {} call cases failed", fails.len(), calls.len());
}

/// screen keeps the PNG for a later Read, and show=true returns the image too.
#[tokio::test]
async fn screen_saves_the_png() {
    let mut env = env::Env::lock();
    let dir = fake_adb(&mut env, "screen");
    let mut png = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR".to_vec();
    png.extend([0, 0, 1, 194, 0, 0, 1, 194, 8, 6, 0, 0, 0]);
    std::fs::write(dir.join("screen.png"), &png).unwrap();
    let w = Watch::new(&toml::Table::new());

    let (t, err) = text(&w.run("screen", &json!({}), &dir).await);
    assert!(!err, "{t}");
    let (path, note) = t.split_once('\n').unwrap();
    assert!(path.starts_with(&dir.join("watch-shots").display().to_string()) && path.ends_with(".png"), "{path}");
    assert_eq!(std::fs::read(path).unwrap(), png);
    assert_eq!(note, "The watch's screen, 450x450; tap and swipe take pixels of this image.");
    assert_eq!(ran(&dir), ["exec-out screencap -p"]);

    let r = w.run("screen", &json!({"show": true}), &dir).await;
    assert_eq!(r["content"][0]["type"], "image");
    assert_eq!(r["content"][0]["mimeType"], "image/png");

    // A watch whose screencap fails says why.
    std::fs::write(dir.join("screen.png"), b"error: closed").unwrap();
    let (t, err) = text(&w.run("screen", &json!({}), &dir).await);
    assert!(err && t == "screencap gave no PNG: error: closed", "{t}");
    let _ = std::fs::remove_dir_all(&dir);
}

/// [plugins.watch] serial picks another adb device, which adb does not connect to when it is not a network address.
#[tokio::test]
async fn a_configured_serial() {
    let mut env = env::Env::lock();
    let dir = fake_adb(&mut env, "serial");
    let cfg: toml::Table = "serial = \"R3CT1234\"".parse().unwrap();
    let w = Watch::new(&cfg);
    let r = w.run("key", &json!({"key": "home"}), &dir).await;
    assert_eq!(text(&r), ("Pressed home.".into(), false));
    let log = std::fs::read_to_string(dir.join("log")).unwrap();
    assert!(log.lines().all(|l| l.starts_with("[\"-s\", \"R3CT1234\"")), "{log}");
    let _ = std::fs::remove_dir_all(&dir);
}
