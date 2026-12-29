#![forbid(unsafe_code)]
//! The watch plugin: the user's Wear OS watch over adb.
#![allow(non_local_definitions)]
#![allow(unused_must_use)]
#![allow(
    clippy::possible_missing_else,
    clippy::double_ended_iterator_last,
    clippy::short_circuit_statement,
    clippy::diverging_sub_expression
)]
use seimei_core::plugins::args::{mcp_result, mcp_value, opt_i64};
use seimei_core::plugins::{int, ipc, shot_file};
use seimei_core::tools::text;
use seimei_core::util::{as_text as t, b64, chars, on_path, sh_quote, truthy as ty};
use serde_json::{Value as V, json as j};
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;
type S = String;
type R<T> = Result<T, S>;
const SERIAL: &str = "127.0.0.1:5590";
const SOCKET: &str = "localabstract:seimei_watch";
const WAKE: Duration = Duration::from_secs(45);
const SLOW: u64 = 90;
const NO_SERVICE: &str = "seimei's accessibility service on the watch is off. The user turns it on in the watch's Settings > Accessibility > seimei watch control (docs/plugins.md has the adb command).";
pub struct Watch(S);
seimei_core::builtin_factory! {
    name: "watch", what: "the Wear OS watch: its screen, taps, elements, apps, media and volume",
    needs: "adb, the watch app's adb relay and its accessibility service", found: || on_path("adb"),
    hosted: false, make: |c, _| Ok(Arc::new(Watch::new(c))),
}
seimei_core::plugin! { Watch, call: |this, tool, args, session| { this.run(tool, args, session.state()).await } }
fn lossy(b: &[u8]) -> S {
    String::from_utf8_lossy(b).trim().to_string()
}
fn sv(v: &V, k: &str) -> S {
    t(&v[k])
}
fn tv(v: &V, k: &str) -> bool {
    ty(&v[k])
}
fn px(a: &V, k: &str) -> R<i64> {
    a[k].as_f64().map(|f| f.round() as i64).ok_or(format!("{k} is a number of pixels"))
}
fn name_ok(s: &str, slash: bool) -> bool {
    !s.is_empty() && s.chars().all(|c| c.is_ascii_alphanumeric() || "._$".contains(c) || (slash && c == '/'))
}
fn png_size(b: &[u8]) -> Option<(u32, u32)> {
    let be = |i: usize| u32::from_be_bytes([b[i], b[i + 1], b[i + 2], b[i + 3]]);
    (b.len() >= 24 && &b[..8] == b"\x89PNG\r\n\x1a\n").then(|| (be(16), be(20)))
}
fn playback(s: &str) -> S {
    let n = ["none", "stopped", "paused", "playing", "fast-forwarding", "rewinding", "buffering", "error"];
    match s.trim().parse::<usize>() {
        Ok(i) => n.get(i).map_or(format!("state {i}"), |x| x.to_string()),
        Err(_) => s.split('(').next().unwrap_or(s).trim().to_lowercase().replace('_', "-"),
    }
}
fn node(n: &V) -> S {
    let (tx, d, id) = (sv(n, "text"), sv(n, "desc"), sv(n, "id"));
    let q = if tx.is_empty() { S::new() } else { format!(" \"{}\"", chars(&tx, 200)) };
    let dd = if d.is_empty() || d == tx { S::new() } else { format!(" ({})", chars(&d, 200)) };
    let id = if id.is_empty() { S::new() } else { format!(" id={id}") };
    let fl: S = n["flags"].as_array().into_iter().flatten().map(|f| format!(" {}", t(f))).collect();
    let at = n["at"].as_array().filter(|a| a.len() == 2);
    let at = at.map_or(S::new(), |a| format!(" @{},{}", t(&a[0]), t(&a[1])));
    let z = "  ".repeat(n["depth"].as_u64().unwrap_or(0) as usize + 1);
    format!("{z}[{}] {}{q}{dd}{id}{fl}{at}", sv(n, "ref"), sv(n, "cls"))
}
struct ForwardGuard(S, u16, bool, fn(&str, u16));
impl Drop for ForwardGuard {
    fn drop(&mut self) {
        if self.2 {
            (self.3)(&self.0, self.1);
        }
    }
}
fn spawn_forward_remove(s: &str, p: u16) {
    ipc::spawn_detached(&[
        "adb".into(),
        "-s".into(),
        s.into(),
        "forward".into(),
        "--remove".into(),
        format!("tcp:{p}"),
    ]);
}
async fn run(argv: &[S], secs: u64) -> R<Vec<u8>> {
    let mut a = argv.to_vec();
    a.insert(0, "adb".into());
    let j = argv.join(" ");
    let f = |e: S| if e.ends_with("timed out") { format!("adb {j} did not end in {secs} s") } else { e };
    let o = ipc::run(&a, Duration::from_secs(secs)).await.map_err(f)?;
    let s = String::from_utf8_lossy(if o.stderr.is_empty() { &o.stdout } else { &o.stderr }).trim().to_string();
    if o.code == 0 {
        Ok(o.stdout)
    } else if s.is_empty() {
        Err(format!("adb {j} failed"))
    } else {
        Err(s)
    }
}
async fn ask(port: u16, req: &V) -> R<V> {
    let out = ipc::request_tcp(&format!("127.0.0.1:{port}"), req, Duration::from_secs(SLOW)).await.map_err(|e| {
        if e == "timeout" {
            format!("The watch's accessibility service did not answer in {SLOW} s.")
        } else if let Some(p) = e.strip_prefix("parse: ") {
            format!("the service's answer: {p}")
        } else {
            NO_SERVICE.into()
        }
    })?;
    match out.get("error") {
        Some(e) => Err(t(e)),
        None => Ok(out.get("result").cloned().unwrap_or(V::Null)),
    }
}
pub fn screen_size(o: &str) -> Option<(i64, i64)> {
    let p = |l: &str| {
        let (k, v) = l.split_once(':')?;
        let (w, h) = v.trim().split_once('x')?;
        Some((k.contains("Override"), (w.parse().ok()?, h.parse().ok()?)))
    };
    let v: Vec<_> = o.lines().filter_map(p).collect();
    v.iter().rev().find(|x| x.0).or(v.first()).map(|x| x.1)
}
pub fn stroke(d: &str, w: i64, h: i64) -> Option<[i64; 4]> {
    let (x, y, a, b, c, e) = (w / 2, h / 2, w * 3 / 4, w / 4, h * 3 / 4, h / 4);
    Some(match d {
        "up" => [x, c, x, e],
        "down" => [x, e, x, c],
        "left" => [a, y, b, y],
        "right" => [b, y, a, y],
        _ => return None,
    })
}
pub fn describe_tree(r: &V, filter: &str) -> S {
    let s = if tv(r, "screen") { "screen on" } else { "screen off" };
    let l = if tv(r, "locked") { "locked" } else { "unlocked" };
    let mut v = vec![format!("{s}, {l}")];
    let w = filter.to_lowercase();
    for win in r["windows"].as_array().into_iter().flatten() {
        let ti = if tv(win, "title") { format!(" \"{}\"", sv(win, "title")) } else { S::new() };
        let ac = if tv(win, "active") { " (active)" } else { "" };
        v.push(format!("window {}{ti}{ac}", sv(win, "package")));
        let ns = win["nodes"].as_array().into_iter().flatten().filter(|n| {
            let (a, b, c) = (sv(n, "text"), sv(n, "desc"), sv(n, "id"));
            w.is_empty() || [a, b, c].iter().any(|x| x.to_lowercase().contains(&w))
        });
        v.extend(ns.map(node));
    }
    if v.len() == 1 {
        v.push("nothing on the screen".into());
    }
    v.join("\n")
}
pub fn describe_volume(r: &V) -> S {
    let mut v = vec![];
    for s in r["streams"].as_array().into_iter().flatten() {
        let m = if tv(s, "muted") { ", muted" } else { "" };
        v.push(format!("{} {} ({}..{}{m})", sv(s, "stream"), sv(s, "level"), sv(s, "min"), sv(s, "max")));
    }
    v.join("\n")
}
pub fn describe_media(d: &str) -> S {
    let rest = d.split("Sessions Stack").nth(1).unwrap_or("");
    let mut v = vec![];
    for g in rest.split("package=").skip(1) {
        let p = g.lines().next().unwrap_or("").trim();
        let a = g.lines().filter_map(|l| l.trim().strip_prefix("active=")).last() == Some("true");
        let st = g.lines().filter_map(|l| l.trim().strip_prefix("state=PlaybackState {state=")).last();
        let st = st.map_or("no state".into(), |x| playback(x.split(',').next().unwrap_or("")));
        let w = g.lines().filter_map(|l| l.trim().strip_prefix("metadata:")).last().unwrap_or("");
        let w = w.split_once("description=").map_or("", |x| x.1);
        let w = w.split(", ").map(str::trim).filter(|p| !p.is_empty() && *p != "null").collect::<Vec<_>>().join(", ");
        let d = if w.is_empty() { S::new() } else { format!(" - {w}") };
        v.push(format!("{p}: {st}{d}{}", if a { "" } else { " (inactive)" }));
    }
    if v.is_empty() { "No media sessions on the watch.".into() } else { v.join("\n") }
}
impl Watch {
    pub fn new(cfg: &toml::Table) -> Watch {
        let s = cfg.get("serial").and_then(|v| v.as_str()).filter(|s| !s.is_empty()).unwrap_or(SERIAL);
        Watch(s.into())
    }
    async fn adb(&self, a: &[&str], secs: u64) -> R<Vec<u8>> {
        let v: Vec<S> = ["-s", self.0.as_str()].into_iter().chain(a.iter().copied()).map(S::from).collect();
        run(&v, secs).await
    }
    async fn sh(&self, c: &str) -> R<S> {
        self.adb(&["shell", c], SLOW).await.map(|o| lossy(&o))
    }
    async fn go(&self, c: &str, m: S) -> R<S> {
        self.sh(c).await?;
        Ok(m)
    }
    async fn ready(&self) -> R<()> {
        let st = || async { self.adb(&["get-state"], 20).await.map(|o| lossy(&o)) };
        let first = st().await.unwrap_or_else(|e| e);
        if first == "device" {
            return Ok(());
        }
        if self.0.contains(':') {
            let _ = run(&["connect".into(), self.0.clone()], WAKE.as_secs()).await;
        }
        let end = tokio::time::Instant::now() + WAKE;
        let last = loop {
            let s = st().await.unwrap_or_else(|e| e);
            if s == "device" {
                return Ok(());
            }
            if s.contains("unauthorized") || tokio::time::Instant::now() >= end {
                break s;
            }
            tokio::time::sleep(Duration::from_secs(1)).await;
        };
        if last.contains("unauthorized") {
            return Err("The watch asks to allow this computer's adb key: the user accepts it on the watch.".into());
        }
        let w = if last.is_empty() { "no answer" } else { &last };
        Err(format!(
            "The watch is not reachable over adb at {} ({w}). docs/watch-adb.md lists why the relay ends.",
            self.0
        ))
    }
    async fn service(&self, req: V) -> R<V> {
        let p = lossy(&self.adb(&["forward", "tcp:0", SOCKET], 30).await?);
        let port: u16 = p.parse().map_err(|_| format!("adb forward: {p}"))?;
        let mut g = ForwardGuard(self.0.clone(), port, true, spawn_forward_remove);
        let got = ask(port, &req).await;
        g.2 = false;
        let _ = self.adb(&["forward", "--remove", &format!("tcp:{port}")], 20).await;
        got
    }
    pub async fn run(&self, tool: &str, a: &V, state: &Path) -> V {
        let known = ["screen", "ui_tree", "tap", "swipe", "key", "set_text", "open", "media", "volume"];
        if !known.contains(&tool) {
            return text(&format!("no such tool: {tool}"), true);
        }
        if let Err(e) = self.ready().await {
            return text(&e, true);
        }
        if tool == "screen" {
            return mcp_value(self.screen(a, state).await);
        }
        let f = sv(a, "filter");
        let r = match tool {
            "ui_tree" => self.service(j!({"cmd": "tree"})).await.map(|r| describe_tree(&r, &f)),
            "tap" => self.tap(a).await,
            "swipe" => self.swipe(a).await,
            "key" => self.key(a).await,
            "set_text" => self.set_text(a).await,
            "open" => self.open(a).await,
            "media" => self.media(a).await,
            _ => self.volume(a).await,
        };
        mcp_result(r)
    }
    async fn screen(&self, a: &V, state: &Path) -> R<V> {
        let png = self.adb(&["exec-out", "screencap", "-p"], SLOW).await?;
        let (w, h) = png_size(&png).ok_or_else(|| format!("screencap gave no PNG: {}", chars(&lossy(&png), 200)))?;
        let path = shot_file(&state.join("watch-shots"), &png, "image/png")?;
        let p = path.display();
        let note = format!("{p}\nThe watch's screen, {w}x{h}; tap and swipe take pixels of this image.");
        if !tv(a, "show") {
            return Ok(text(&note, false));
        }
        let img = j!({"type": "image", "data": b64(&png), "mimeType": "image/png"});
        let txt = j!({"type": "text", "text": note});
        Ok(j!({"content": [img, txt], "isError": false}))
    }
    async fn tap(&self, a: &V) -> R<S> {
        let long = tv(a, "long");
        if !a["ref"].is_null() {
            let req = j!({"cmd": "click", "ref": int(&a["ref"])?, "long": long});
            return self.service(req).await.map(|r| t(&r));
        }
        let (x, y) = (px(a, "x")?.to_string(), px(a, "y")?.to_string());
        if long {
            return self.go(&format!("input swipe {x} {y} {x} {y} 800"), format!("Held at {x},{y}.")).await;
        }
        self.go(&format!("input tap {x} {y}"), format!("Tapped {x},{y}.")).await
    }
    async fn swipe(&self, a: &V) -> R<S> {
        let d = sv(a, "direction");
        if !a["ref"].is_null() {
            if !["up", "down", "left", "right"].contains(&d.as_str()) {
                return Err("scrolling an element needs a direction: up, down, left or right".into());
            }
            let req = j!({"cmd": "scroll", "ref": int(&a["ref"])?, "direction": d});
            return self.service(req).await.map(|r| t(&r));
        }
        let ms = opt_i64(a, "ms")?.map_or(300, |m| m.clamp(10, 5000));
        let xy = if d.is_empty() {
            [px(a, "x1")?, px(a, "y1")?, px(a, "x2")?, px(a, "y2")?]
        } else {
            let s = self.sh("wm size").await?;
            let (w, h) = screen_size(&s).ok_or(format!("wm size: {s}"))?;
            stroke(&d, w, h).ok_or("direction is up, down, left or right")?
        };
        let c = format!("input swipe {} {} {} {} {ms}", xy[0], xy[1], xy[2], xy[3]);
        let m = format!("Swiped from {},{} to {},{}.", xy[0], xy[1], xy[2], xy[3]);
        self.go(&c, m).await
    }
    async fn key(&self, a: &V) -> R<S> {
        let k = sv(a, "key");
        let c = match k.as_str() {
            "back" => "KEYCODE_BACK",
            "home" => "KEYCODE_HOME",
            "wake" => "KEYCODE_WAKEUP",
            "sleep" => "KEYCODE_SLEEP",
            _ => return Err("key is back, home, wake or sleep".into()),
        };
        self.go(&format!("input keyevent {c}"), format!("Pressed {k}.")).await
    }
    async fn set_text(&self, a: &V) -> R<S> {
        let txt = a["text"].as_str().ok_or("set_text needs text")?;
        let mut r = j!({"cmd": "set_text", "text": txt, "enter": tv(a, "enter")});
        if let Some(n) = opt_i64(a, "ref")? {
            r["ref"] = j!(n);
        }
        self.service(r).await.map(|x| t(&x))
    }
    async fn open(&self, a: &V) -> R<S> {
        let (p, c, u) = (sv(a, "package"), sv(a, "component"), sv(a, "url"));
        if c.is_empty() && p.is_empty() && u.is_empty() {
            let l = self.sh("pm list packages").await?;
            let w = sv(a, "filter").to_lowercase();
            let mut ps: Vec<&str> = l
                .lines()
                .filter_map(|x| x.trim().strip_prefix("package:"))
                .filter(|x| x.to_lowercase().contains(&w))
                .collect();
            ps.sort();
            return Ok(if ps.is_empty() { "No such packages.".into() } else { ps.join("\n") });
        }
        let (out, n) = if !c.is_empty() {
            if !name_ok(&c, true) || !c.contains('/') {
                return Err(format!("not a component (package/activity): {c}"));
            }
            (self.sh(&format!("am start -n {}", sh_quote(&c))).await?, c)
        } else if !p.is_empty() {
            if !name_ok(&p, false) {
                return Err(format!("not a package name: {p}"));
            }
            (self.sh(&format!("monkey -p {} -c android.intent.category.LAUNCHER 1", sh_quote(&p))).await?, p)
        } else {
            (self.sh(&format!("am start -a android.intent.action.VIEW -d {}", sh_quote(&u))).await?, u)
        };
        if out.contains("Error") || out.contains("monkey aborted") {
            return Err(out);
        }
        Ok(format!("Opened {n}."))
    }
    async fn media(&self, a: &V) -> R<S> {
        let act = sv(a, "action");
        if act == "status" {
            return Ok(describe_media(&self.sh("dumpsys media_session").await?));
        }
        if !["play", "pause", "play-pause", "next", "previous", "stop"].contains(&act.as_str()) {
            return Err("action is status, play, pause, play-pause, next, previous or stop".into());
        }
        self.go(&format!("cmd media_session dispatch {act}"), format!("Pressed {act}.")).await
    }
    async fn volume(&self, a: &V) -> R<S> {
        let mut r = j!({"cmd": "volume", "stream": if tv(a, "stream") { sv(a, "stream") } else { "music".into() }});
        if let Some(s) = opt_i64(a, "set")? {
            r["set"] = j!(s);
        }
        if tv(a, "change") {
            r["change"] = a["change"].clone();
        }
        self.service(r).await.map(|x| describe_volume(&x))
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn helpers() {
        let mut png = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR".to_vec();
        png.extend([0, 0, 1, 194, 0, 0, 1, 194]);
        assert_eq!(png_size(&png), Some((450, 450)));
        assert_eq!(png_size(b"error: closed"), None);
        for (s, sl, ok) in [
            ("com.example.app", false, true),
            ("com.example/.Main$Inner", true, true),
            ("com.x;reboot", false, false),
            ("com.x/.A", false, false),
            ("", true, false),
        ] {
            assert_eq!(name_ok(s, sl), ok, "{s}");
        }
        assert_eq!(screen_size("Physical size: 450x450\n"), Some((450, 450)));
        assert_eq!(screen_size("Physical size: 480x480\nOverride size: 400x400"), Some((400, 400)));
        assert_eq!(screen_size("error"), None);
        assert_eq!(stroke("up", 400, 400), Some([200, 300, 200, 100]));
        assert_eq!(stroke("right", 400, 400), Some([100, 200, 300, 200]));
        assert_eq!(stroke("sideways", 400, 400), None);
        for (s, wa) in
            [("3", "playing"), ("PLAYING(3)", "playing"), ("FAST_FORWARDING(4)", "fast-forwarding"), ("11", "state 11")]
        {
            assert_eq!(playback(s), wa);
        }
        use std::sync::Mutex;
        static REMOVED: Mutex<Vec<(S, u16)>> = Mutex::new(Vec::new());
        fn record(s: &str, p: u16) {
            REMOVED.lock().unwrap().push((s.to_string(), p));
        }
        REMOVED.lock().unwrap().clear();
        {
            let mut g = ForwardGuard("s1".into(), 41234, true, record);
            g.2 = false;
        }
        assert!(REMOVED.lock().unwrap().is_empty());
        {
            let _g = ForwardGuard("s1".into(), 41235, true, record);
        }
        assert_eq!(*REMOVED.lock().unwrap(), vec![("s1".to_string(), 41235)]);
    }
}
