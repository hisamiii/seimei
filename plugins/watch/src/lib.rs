//! The watch plugin: the user's Wear OS watch over adb, through the watch app's adb relay (docs/watch-adb.md).
//! Screen, input, apps and media keys are adb shell commands; elements, text and volume go to the watch app's accessibility service, on a socket adb forwards.

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt};

use seimei_core::plugins::{Builtin, Factory, Fut, Session, int, shot_file};
use seimei_core::tools::text;
use seimei_core::util::{as_text, b64, chars, on_path, sh_quote, truthy};

pub const PLUGIN: Factory = Factory {
    name: "watch",
    what: "the Wear OS watch: its screen, taps, elements, apps, media and volume",
    needs: "adb, the watch app's adb relay and its accessibility service",
    found: || on_path("adb"),
    manifest: include_str!("../plugin.toml"),
    prompt: include_str!("../prompt.md"),
    spec: include_str!("../tools.json"),
    hosted: false,
    make: |cfg, _| Ok(Arc::new(Watch::new(cfg))),
};

/// The relay's address on this computer, as config [server] adb sets it.
const SERIAL: &str = "127.0.0.1:5590";
/// The accessibility service's socket on the watch, in the abstract namespace.
const SOCKET: &str = "localabstract:seimei_watch";
/// How long the watch has to answer: the relay wakes it with a push and may run over bluetooth.
const WAKE: Duration = Duration::from_secs(45);
const SLOW: u64 = 90;

const NO_SERVICE: &str = "seimei's accessibility service on the watch is off. The user turns it on in the watch's \
                          Settings > Accessibility > seimei watch control (docs/plugins.md has the adb command).";

pub struct Watch {
    serial: String,
}

impl Builtin for Watch {
    fn call<'a>(&'a self, tool: &'a str, args: &'a Value, session: &'a dyn Session) -> Fut<'a, Value> {
        Box::pin(self.run(tool, args, session.state()))
    }
}

/// A command's stdout when it exits 0, else what it said on stderr.
async fn run(argv: &[String], secs: u64) -> Result<Vec<u8>, String> {
    let child = tokio::process::Command::new("adb").args(argv).kill_on_drop(true).output();
    let o = match tokio::time::timeout(Duration::from_secs(secs), child).await {
        Ok(Ok(o)) => o,
        Ok(Err(e)) => return Err(format!("adb: {e}")),
        Err(_) => return Err(format!("adb {} did not end in {secs} s", argv.join(" "))),
    };
    if o.status.success() {
        return Ok(o.stdout);
    }
    let said = if o.stderr.is_empty() { &o.stdout } else { &o.stderr };
    let said = String::from_utf8_lossy(said).trim().to_string();
    Err(if said.is_empty() { format!("adb {} failed", argv.join(" ")) } else { said })
}

fn lossy(b: &[u8]) -> String {
    String::from_utf8_lossy(b).trim().to_string()
}

/// A pixel coordinate argument, rounded.
fn pixel(a: &Value, k: &str) -> Result<i64, String> {
    a[k].as_f64().map(|f| f.round() as i64).ok_or(format!("{k} is a number of pixels"))
}

/// What a package name or component may hold; the rest could reach the watch's shell.
fn name_ok(s: &str, slash: bool) -> bool {
    !s.is_empty() && s.chars().all(|c| c.is_ascii_alphanumeric() || "._$".contains(c) || (slash && c == '/'))
}

/// A PNG's width and height, from its IHDR chunk.
fn png_size(b: &[u8]) -> Option<(u32, u32)> {
    if b.len() < 24 || &b[..8] != b"\x89PNG\r\n\x1a\n" {
        return None;
    }
    let be = |i: usize| u32::from_be_bytes([b[i], b[i + 1], b[i + 2], b[i + 3]]);
    Some((be(16), be(20)))
}

/// `wm size`: the override size when one is set, else the physical one.
pub fn screen_size(out: &str) -> Option<(i64, i64)> {
    let mut size = None;
    for line in out.lines() {
        let Some((what, wh)) = line.split_once(':') else { continue };
        let Some((w, h)) = wh.trim().split_once('x') else { continue };
        let (Ok(w), Ok(h)) = (w.parse(), h.parse()) else { continue };
        if what.contains("Override") || size.is_none() {
            size = Some((w, h));
        }
    }
    size
}

/// A swipe of the finger the given way across most of a w x h screen: x1, y1, x2, y2.
pub fn stroke(direction: &str, w: i64, h: i64) -> Option<[i64; 4]> {
    let (cx, cy) = (w / 2, h / 2);
    let (near, far) = (|n: i64| n * 3 / 4, |n: i64| n / 4);
    Some(match direction {
        "up" => [cx, near(h), cx, far(h)],
        "down" => [cx, far(h), cx, near(h)],
        "left" => [near(w), cy, far(w), cy],
        "right" => [far(w), cy, near(w), cy],
        _ => return None,
    })
}

/// ui_tree's text for the accessibility service's tree: one line per element, indented by depth.
pub fn describe_tree(r: &Value, filter: &str) -> String {
    let screen = if truthy(&r["screen"]) { "screen on" } else { "screen off" };
    let lock = if truthy(&r["locked"]) { "locked" } else { "unlocked" };
    let mut lines = vec![format!("{screen}, {lock}")];
    let want = filter.to_lowercase();
    for w in r["windows"].as_array().into_iter().flatten() {
        let mut head = format!("window {}", as_text(&w["package"]));
        if truthy(&w["title"]) {
            head += &format!(" \"{}\"", as_text(&w["title"]));
        }
        if truthy(&w["active"]) {
            head += " (active)";
        }
        lines.push(head);
        for n in w["nodes"].as_array().into_iter().flatten() {
            let (t, d, id) = (as_text(&n["text"]), as_text(&n["desc"]), as_text(&n["id"]));
            if !want.is_empty() && ![&t, &d, &id].iter().any(|s| s.to_lowercase().contains(&want)) {
                continue;
            }
            let depth = n["depth"].as_u64().unwrap_or(0) as usize;
            let mut line = format!("{}[{}] {}", "  ".repeat(depth + 1), as_text(&n["ref"]), as_text(&n["cls"]));
            if !t.is_empty() {
                line += &format!(" \"{}\"", chars(&t, 200));
            }
            if !d.is_empty() && d != t {
                line += &format!(" ({})", chars(&d, 200));
            }
            if !id.is_empty() {
                line += &format!(" id={id}");
            }
            for f in n["flags"].as_array().into_iter().flatten() {
                line += &format!(" {}", as_text(f));
            }
            if let Some([x, y]) = n["at"].as_array().map(|a| a.as_slice()) {
                line += &format!(" @{},{}", as_text(x), as_text(y));
            }
            lines.push(line);
        }
    }
    if lines.len() == 1 {
        lines.push("nothing on the screen".into());
    }
    lines.join("\n")
}

/// volume's text for the service's streams: each one's level and range.
pub fn describe_volume(r: &Value) -> String {
    let mut lines = vec![];
    for s in r["streams"].as_array().into_iter().flatten() {
        let muted = if truthy(&s["muted"]) { ", muted" } else { "" };
        let (min, max) = (as_text(&s["min"]), as_text(&s["max"]));
        lines.push(format!("{} {} ({min}..{max}{muted})", as_text(&s["stream"]), as_text(&s["level"])));
    }
    lines.join("\n")
}

/// The media sessions in `dumpsys media_session`, in its order: app, state and what plays.
pub fn describe_media(dump: &str) -> String {
    let mut sessions: Vec<(String, String, String, bool)> = vec![];
    let mut stack = false;
    for line in dump.lines() {
        let l = line.trim();
        if l.starts_with("Sessions Stack") {
            stack = true;
            continue;
        }
        if !stack {
            continue;
        }
        if let Some(p) = l.strip_prefix("package=") {
            sessions.push((p.to_string(), String::new(), String::new(), false));
            continue;
        }
        let Some(s) = sessions.last_mut() else { continue };
        if let Some(a) = l.strip_prefix("active=") {
            s.3 = a == "true";
        } else if let Some(st) = l.strip_prefix("state=PlaybackState {state=") {
            s.1 = playback(st.split(',').next().unwrap_or(""));
        } else if let Some(m) = l.strip_prefix("metadata:") {
            let d = m.split_once("description=").map_or("", |(_, d)| d);
            let parts: Vec<&str> = d.split(", ").map(str::trim).filter(|p| !p.is_empty() && *p != "null").collect();
            s.2 = parts.join(", ");
        }
    }
    if sessions.is_empty() {
        return "No media sessions on the watch.".into();
    }
    let line = |(p, st, what, active): &(String, String, String, bool)| {
        let mut out = format!("{p}: {}", if st.is_empty() { "no state" } else { st });
        if !what.is_empty() {
            out += &format!(" - {what}");
        }
        if !active {
            out += " (inactive)";
        }
        out
    };
    sessions.iter().map(line).collect::<Vec<_>>().join("\n")
}

/// PlaybackState's state, as a number (older Android) or a name like PLAYING(3).
fn playback(s: &str) -> String {
    let names = ["none", "stopped", "paused", "playing", "fast-forwarding", "rewinding", "buffering", "error"];
    if let Ok(n) = s.trim().parse::<usize>() {
        return names.get(n).map_or(format!("state {n}"), |n| n.to_string());
    }
    s.split('(').next().unwrap_or(s).trim().to_lowercase().replace('_', "-")
}

impl Watch {
    pub fn new(cfg: &toml::Table) -> Watch {
        let serial = cfg.get("serial").and_then(|s| s.as_str()).filter(|s| !s.is_empty()).unwrap_or(SERIAL);
        Watch { serial: serial.to_string() }
    }

    async fn adb(&self, args: &[&str], secs: u64) -> Result<Vec<u8>, String> {
        let mut argv = vec!["-s".to_string(), self.serial.clone()];
        argv.extend(args.iter().map(|a| a.to_string()));
        run(&argv, secs).await
    }

    /// A command in the watch's shell, each word quoted for it: adb joins them into one line.
    async fn shell(&self, words: &[&str]) -> Result<String, String> {
        let line: Vec<String> = words.iter().map(|w| sh_quote(w)).collect();
        self.adb(&["shell", &line.join(" ")], SLOW).await.map(|o| lossy(&o))
    }

    /// Connects adb to the watch when it is not yet: through the relay, that wakes the watch.
    async fn ready(&self) -> Result<(), String> {
        let state = || async { self.adb(&["get-state"], 20).await.map(|o| lossy(&o)) };
        if state().await.is_ok_and(|s| s == "device") {
            return Ok(());
        }
        if self.serial.contains(':') {
            let _ = run(&["connect".into(), self.serial.clone()], WAKE.as_secs()).await;
        }
        let end = tokio::time::Instant::now() + WAKE;
        let last = loop {
            let s = match state().await {
                Ok(s) if s == "device" => return Ok(()),
                Ok(s) | Err(s) => s,
            };
            // The watch shows its prompt for this computer's key: waiting does not help until the user answers.
            if s.contains("unauthorized") || tokio::time::Instant::now() >= end {
                break s;
            }
            tokio::time::sleep(Duration::from_secs(1)).await;
        };
        if last.contains("unauthorized") {
            return Err("The watch asks to allow this computer's adb key: the user accepts it on the watch.".into());
        }
        Err(format!(
            "The watch is not reachable over adb at {} ({}). docs/watch-adb.md lists why the relay ends.",
            self.serial,
            if last.is_empty() { "no answer" } else { &last }
        ))
    }

    /// One request to the accessibility service on the watch: its result, or its error.
    async fn service(&self, req: Value) -> Result<Value, String> {
        let port = lossy(&self.adb(&["forward", "tcp:0", SOCKET], 30).await?);
        let port: u16 = port.parse().map_err(|_| format!("adb forward: {port}"))?;
        let mut guard = ForwardGuard::new(self.serial.clone(), port);
        let got = ask(port, &req).await;
        guard.disarm();
        let _ = self.adb(&["forward", "--remove", &format!("tcp:{port}")], 20).await;
        got
    }

    /// One tool call; screenshots go to state/watch-shots.
    pub async fn run(&self, tool: &str, a: &Value, state: &Path) -> Value {
        let known = ["screen", "ui_tree", "tap", "swipe", "key", "set_text", "open", "media", "volume"];
        if !known.contains(&tool) {
            return text(&format!("no such tool: {tool}"), true);
        }
        if let Err(e) = self.ready().await {
            return text(&e, true);
        }
        let done = match tool {
            "screen" => return self.screen(a, state).await,
            "ui_tree" => self.service(json!({"cmd": "tree"})).await.map(|r| describe_tree(&r, &as_text(&a["filter"]))),
            "tap" => self.tap(a).await,
            "swipe" => self.swipe(a).await,
            "key" => self.key(a).await,
            "set_text" => self.set_text(a).await,
            "open" => self.open(a).await,
            "media" => self.media(a).await,
            _ => self.volume(a).await,
        };
        match done {
            Ok(t) => text(&t, false),
            Err(e) => text(&e, true),
        }
    }

    async fn screen(&self, a: &Value, state: &Path) -> Value {
        let png = match self.adb(&["exec-out", "screencap", "-p"], SLOW).await {
            Ok(b) => b,
            Err(e) => return text(&e, true),
        };
        let Some((w, h)) = png_size(&png) else {
            return text(&format!("screencap gave no PNG: {}", chars(&lossy(&png), 200)), true);
        };
        let path = match shot_file(&state.join("watch-shots"), &png, "image/png") {
            Ok(p) => p,
            Err(e) => return text(&e, true),
        };
        let note = format!("{}\nThe watch's screen, {w}x{h}; tap and swipe take pixels of this image.", path.display());
        if truthy(&a["show"]) {
            return json!({"content": [{"type": "image", "data": b64(&png), "mimeType": "image/png"},
                                      {"type": "text", "text": note}], "isError": false});
        }
        text(&note, false)
    }

    async fn tap(&self, a: &Value) -> Result<String, String> {
        let long = truthy(&a["long"]);
        if !a["ref"].is_null() {
            let r = self.service(json!({"cmd": "click", "ref": int(&a["ref"])?, "long": long})).await?;
            return Ok(as_text(&r));
        }
        let (x, y) = (pixel(a, "x")?.to_string(), pixel(a, "y")?.to_string());
        if long {
            self.shell(&["input", "swipe", &x, &y, &x, &y, "800"]).await?;
            return Ok(format!("Held at {x},{y}."));
        }
        self.shell(&["input", "tap", &x, &y]).await?;
        Ok(format!("Tapped {x},{y}."))
    }

    async fn swipe(&self, a: &Value) -> Result<String, String> {
        let dir = as_text(&a["direction"]);
        if !a["ref"].is_null() {
            if !["up", "down", "left", "right"].contains(&dir.as_str()) {
                return Err("scrolling an element needs a direction: up, down, left or right".into());
            }
            let r = self.service(json!({"cmd": "scroll", "ref": int(&a["ref"])?, "direction": dir})).await?;
            return Ok(as_text(&r));
        }
        let ms = if a["ms"].is_null() { 300 } else { int(&a["ms"])?.clamp(10, 5000) };
        let xy = if dir.is_empty() {
            [pixel(a, "x1")?, pixel(a, "y1")?, pixel(a, "x2")?, pixel(a, "y2")?]
        } else {
            let size = self.shell(&["wm", "size"]).await?;
            let (w, h) = screen_size(&size).ok_or(format!("wm size: {size}"))?;
            stroke(&dir, w, h).ok_or("direction is up, down, left or right")?
        };
        let mut words: Vec<String> = vec!["input".into(), "swipe".into()];
        words.extend(xy.iter().map(|n| n.to_string()));
        words.push(ms.to_string());
        self.shell(&words.iter().map(String::as_str).collect::<Vec<_>>()).await?;
        Ok(format!("Swiped from {},{} to {},{}.", xy[0], xy[1], xy[2], xy[3]))
    }

    async fn key(&self, a: &Value) -> Result<String, String> {
        let code = match as_text(&a["key"]).as_str() {
            "back" => "KEYCODE_BACK",
            "home" => "KEYCODE_HOME",
            "wake" => "KEYCODE_WAKEUP",
            "sleep" => "KEYCODE_SLEEP",
            _ => return Err("key is back, home, wake or sleep".into()),
        };
        self.shell(&["input", "keyevent", code]).await?;
        Ok(format!("Pressed {}.", as_text(&a["key"])))
    }

    async fn set_text(&self, a: &Value) -> Result<String, String> {
        let Some(t) = a["text"].as_str() else { return Err("set_text needs text".into()) };
        let mut req = json!({"cmd": "set_text", "text": t, "enter": truthy(&a["enter"])});
        if !a["ref"].is_null() {
            req["ref"] = json!(int(&a["ref"])?);
        }
        self.service(req).await.map(|r| as_text(&r))
    }

    async fn open(&self, a: &Value) -> Result<String, String> {
        let (pkg, comp, url) = (as_text(&a["package"]), as_text(&a["component"]), as_text(&a["url"]));
        let out = if !comp.is_empty() {
            if !name_ok(&comp, true) || !comp.contains('/') {
                return Err(format!("not a component (package/activity): {comp}"));
            }
            self.shell(&["am", "start", "-n", &comp]).await?
        } else if !pkg.is_empty() {
            if !name_ok(&pkg, false) {
                return Err(format!("not a package name: {pkg}"));
            }
            self.shell(&["monkey", "-p", &pkg, "-c", "android.intent.category.LAUNCHER", "1"]).await?
        } else if !url.is_empty() {
            self.shell(&["am", "start", "-a", "android.intent.action.VIEW", "-d", &url]).await?
        } else {
            let list = self.shell(&["pm", "list", "packages"]).await?;
            let want = as_text(&a["filter"]).to_lowercase();
            let mut pkgs: Vec<&str> = list.lines().filter_map(|l| l.trim().strip_prefix("package:")).collect();
            pkgs.retain(|p| p.to_lowercase().contains(&want));
            pkgs.sort();
            return Ok(if pkgs.is_empty() { "No such packages.".into() } else { pkgs.join("\n") });
        };
        // am and monkey say what went wrong on stdout and still exit 0.
        if out.contains("Error") || out.contains("monkey aborted") {
            return Err(out);
        }
        Ok(format!("Opened {}.", [comp, pkg, url].into_iter().find(|s| !s.is_empty()).unwrap_or_default()))
    }

    async fn media(&self, a: &Value) -> Result<String, String> {
        let act = as_text(&a["action"]);
        if act == "status" {
            return Ok(describe_media(&self.shell(&["dumpsys", "media_session"]).await?));
        }
        if !["play", "pause", "play-pause", "next", "previous", "stop"].contains(&act.as_str()) {
            return Err("action is status, play, pause, play-pause, next, previous or stop".into());
        }
        self.shell(&["cmd", "media_session", "dispatch", &act]).await?;
        Ok(format!("Pressed {act}."))
    }

    async fn volume(&self, a: &Value) -> Result<String, String> {
        let mut req = json!({"cmd": "volume", "stream": if truthy(&a["stream"]) { as_text(&a["stream"]) } else { "music".into() }});
        if !a["set"].is_null() {
            req["set"] = json!(int(&a["set"])?);
        }
        if truthy(&a["change"]) {
            req["change"] = a["change"].clone();
        }
        self.service(req).await.map(|r| describe_volume(&r))
    }
}

/// Removes a dynamic adb forward when the request future is cancelled mid-flight.
struct ForwardGuard {
    serial: String,
    port: u16,
    armed: bool,
    remove: fn(&str, u16),
}

impl ForwardGuard {
    fn new(serial: String, port: u16) -> ForwardGuard {
        ForwardGuard { serial, port, armed: true, remove: spawn_forward_remove }
    }

    fn disarm(&mut self) {
        self.armed = false;
    }
}

impl Drop for ForwardGuard {
    fn drop(&mut self) {
        if self.armed {
            (self.remove)(&self.serial, self.port);
        }
    }
}

fn spawn_forward_remove(serial: &str, port: u16) {
    let args = ["-s".to_string(), serial.to_string(), "forward".into(), "--remove".into(), format!("tcp:{port}")];
    if let Ok(rt) = tokio::runtime::Handle::try_current() {
        rt.spawn(async move {
            let _ = run(&args, 20).await;
        });
    } else {
        let _ = std::process::Command::new("adb")
            .args(&args)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn();
    }
}

/// One JSON line each way on the forwarded socket. adb closes it at once when nothing on the watch listens.
async fn ask(port: u16, req: &Value) -> Result<Value, String> {
    let conn = tokio::time::timeout(Duration::from_secs(10), tokio::net::TcpStream::connect(("127.0.0.1", port))).await;
    let Ok(Ok(conn)) = conn else { return Err(NO_SERVICE.into()) };
    let (rd, mut wr) = conn.into_split();
    wr.write_all(format!("{req}\n").as_bytes()).await.map_err(|_| NO_SERVICE.to_string())?;
    let mut line = String::new();
    let mut rd = tokio::io::BufReader::new(rd);
    match tokio::time::timeout(Duration::from_secs(SLOW), rd.read_line(&mut line)).await {
        Ok(Ok(_)) => {}
        Ok(Err(_)) => return Err(NO_SERVICE.into()),
        Err(_) => return Err(format!("The watch's accessibility service did not answer in {SLOW} s.")),
    }
    if line.trim().is_empty() {
        return Err(NO_SERVICE.into());
    }
    let out: Value = serde_json::from_str(&line).map_err(|e| format!("the service's answer: {e}"))?;
    if let Some(e) = out.get("error") {
        return Err(as_text(e));
    }
    Ok(out.get("result").cloned().unwrap_or(Value::Null))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn png_sizes_and_names() {
        let mut png = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR".to_vec();
        png.extend([0, 0, 1, 194, 0, 0, 1, 194]);
        assert_eq!(png_size(&png), Some((450, 450)));
        assert_eq!(png_size(b"error: closed"), None);
        assert!(name_ok("com.example.app", false));
        assert!(name_ok("com.example/.Main$Inner", true));
        assert!(!name_ok("com.x;reboot", false));
        assert!(!name_ok("com.x/.A", false));
        assert!(!name_ok("", true));
    }

    #[test]
    fn strokes_cross_most_of_the_screen() {
        assert_eq!(screen_size("Physical size: 450x450\n"), Some((450, 450)));
        assert_eq!(screen_size("Physical size: 480x480\nOverride size: 400x400"), Some((400, 400)));
        assert_eq!(screen_size("error"), None);
        assert_eq!(stroke("up", 400, 400), Some([200, 300, 200, 100]));
        assert_eq!(stroke("right", 400, 400), Some([100, 200, 300, 200]));
        assert_eq!(stroke("sideways", 400, 400), None);
        assert_eq!(playback("3"), "playing");
        assert_eq!(playback("PLAYING(3)"), "playing");
        assert_eq!(playback("FAST_FORWARDING(4)"), "fast-forwarding");
        assert_eq!(playback("11"), "state 11");
    }

    #[test]
    fn forward_guard_removes_port_only_when_cancelled() {
        use std::sync::Mutex;
        static REMOVED: Mutex<Vec<(String, u16)>> = Mutex::new(Vec::new());
        fn record(serial: &str, port: u16) {
            REMOVED.lock().unwrap().push((serial.to_string(), port));
        }
        REMOVED.lock().unwrap().clear();
        {
            let mut g = ForwardGuard { serial: "s1".into(), port: 41234, armed: true, remove: record };
            g.disarm();
        }
        assert!(REMOVED.lock().unwrap().is_empty());
        {
            let _g = ForwardGuard { serial: "s1".into(), port: 41235, armed: true, remove: record };
        }
        assert_eq!(*REMOVED.lock().unwrap(), vec![("s1".to_string(), 41235)]);
    }
}
