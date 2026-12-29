#![cfg(unix)]
//! The desktop plugin: drive the user's graphical session (windows, screenshots, keys, clicks, accessibility trees, the lock screen).
//! The window manager is a backend: niri, sway, Hyprland, KDE Plasma or GNOME.
//! Its tools run inside seimei, which follows the WM's events and knows which windows seimei opened; `seimei plugin desktop` forwards each call.
pub mod backend;
pub mod dbus;
pub mod gnome;
pub mod hyprland;
pub mod kde;
pub mod niri;
pub mod sway;
pub mod uinput;
pub mod wire;
pub use backend::{Backend, Ctx};
use seimei_core::approvals::Approvals;
use seimei_core::events::EventLog;
use seimei_core::plugins::args::{mcp_result, opt_i64, req, req_f64, req_i64, req_str, run_blocking};
use seimei_core::plugins::{Fut, Session, Windows, int, shot_file};
use seimei_core::tools::text;
use seimei_core::util::{as_text, b64, chars, now, truthy};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};
use tokio::sync::oneshot;
use uinput::Device;
pub const WORKSPACE: &str = "seimei";
const SHOT_EDGE: f64 = 1568.0;
const DOWN_GRACE: Duration = Duration::from_secs(8);
const REGION_MAX: usize = 800_000;
const HELPER: &str = include_str!("../a11y_helper.py");
const STOPPED: &str = "the user pressed the stop key at the desktop; ask them before driving the desktop again";
const PROMPT: &str = "## Desktop
Drive the {about} with your desktop tools (start with desktop), not {cli} in Bash: {restarts} can restart, and your shell keeps the old socket.
- Focus stealing is fine and you may use the user's workspaces, but apps you open for a task go to the \"seimei\" workspace (open_app does that).
- Closing a window you did not open{ends} {wait} for the user's OK on their phone; ask in chat first when the reason is not obvious.
- screenshot returns the image's path: Read it when you need to look (show=true puts it in the chat and returns the image).
- Never type into a window you have not just looked at. Prefer keyboard shortcuts and typing over clicks.
- The user has a stop key on the {about}. When they press it, your turn ends and desktop input is blocked for a minute: do not resume driving until they say so.";
seimei_core::builtin_factory! {
    name: "desktop", what: "the desktop: windows, workspaces, screenshots, keyboard and mouse",
    needs: "niri, sway, Hyprland, KDE Plasma or GNOME", found: || std::env::var_os("WAYLAND_DISPLAY").is_some(),
    hosted: true, prompt: "", spec: include_str!(concat!(env!("OUT_DIR"), "/tools.json")), make: |own, state| {
        let s = |k: &str| own.get(k).and_then(|v| v.as_str()).filter(|v| !v.is_empty());
        let d = Desktop::new(s("backend"), Ctx::system(), state, None)?;
        eprintln!("seimei: desktop backend: {}", d.b.meta().name); Ok(Arc::new(DesktopPlugin(Arc::new(d))))
    },
}
pub struct DesktopPlugin(pub Arc<Desktop>);
seimei_core::plugin! {
    DesktopPlugin, call: |this, tool, args, session| { this.0.call(tool, args, session).await },
    prompt: |this, about| { Some(this.0.prompt(about)) }, start: |this, host| {
        let (d, h) = (this.0.clone(), host.clone());
        d.attach(Hooks { events: host.events.clone(), note: Box::new(move |t| (h.note)(t)), approvals: host.approvals.clone() });
        tokio::spawn(d.run());
    }, variant: |this| { Some(this.0.b.meta().name.to_string()) }, halt: |this| { this.0.halt() },
    windows: |this| { Some(this as Arc<dyn Windows>) },
}
impl Windows for DesktopPlugin {
    fn window_open(&self, id: &Value) -> Option<bool> {
        self.0.window_open(id)
    }
    fn spawn<'a>(&'a self, command: &'a str, own_workspace: bool) -> Fut<'a, Result<Option<Value>, String>> {
        Box::pin(self.0.spawn(command, own_workspace))
    }
}
pub struct Hooks {
    pub events: Arc<EventLog>,
    pub note: Box<dyn Fn(&str) + Send + Sync>,
    pub approvals: Arc<Approvals>,
}
#[derive(Default)]
struct Seen {
    up: Option<bool>,
    windows: HashMap<i64, Value>,
    listed: bool,
}
#[derive(Default)]
struct Times {
    driving_until: f64,
    halted_until: f64,
}
pub struct Desktop {
    pub b: Box<dyn Backend>,
    state: PathBuf,
    secret: PathBuf,
    driving: PathBuf,
    hooks: OnceLock<Hooks>,
    ours: Mutex<HashMap<i64, Value>>,
    seen: Mutex<Seen>,
    waiting: Mutex<Vec<(i64, oneshot::Sender<Value>)>>,
    input: Mutex<(Device, Device)>,
    times: Mutex<Times>,
}
pub(crate) fn number(v: &Value) -> f64 {
    v.as_f64().unwrap_or(0.0)
}
fn sleep(s: f64) {
    std::thread::sleep(Duration::from_secs_f64(s));
}
fn label(w: &Value) -> String {
    format!("{}: {} \"{}\"", as_text(&w["id"]), as_text(&w["app_id"]), as_text(&w["title"]))
}
fn native_argv(action: &Value, args: &Value) -> Vec<String> {
    let mut argv = vec![as_text(action)];
    argv.extend(args.as_array().into_iter().flatten().map(as_text));
    argv
}
fn native(b: &dyn Backend, action: &Value, args: &Value) -> Result<String, String> {
    b.action(&native_argv(action, args)).map(|o| if o.is_empty() { "Done.".into() } else { o })
}
impl Desktop {
    pub fn new(name: Option<&str>, ctx: Ctx, state: &Path, sink: Option<PathBuf>) -> Result<Desktop, String> {
        let name = match name {
            Some(n) => n,
            None => backend::detect(&ctx, &|k| std::env::var(k).unwrap_or_default()).ok_or_else(|| {
                "no niri, sway, Hyprland, KDE Plasma or GNOME session found; set [plugins.desktop] backend".to_string()
            })?,
        };
        let driving = ctx.run.join("seimei-driving");
        let input = (Device::new(true, sink.clone()), Device::new(false, sink));
        Ok(Desktop {
            b: backend::make(name, ctx)?,
            state: state.into(),
            secret: state.join("unlock"),
            driving,
            hooks: OnceLock::new(),
            ours: Mutex::default(),
            seen: Mutex::default(),
            waiting: Mutex::default(),
            input: Mutex::new(input),
            times: Mutex::default(),
        })
    }
    pub fn attach(&self, hooks: Hooks) {
        let _ = self.hooks.set(hooks);
    }
    fn system(&self, ev: Value, note: Option<&str>) {
        if let Some(h) = self.hooks.get() {
            let _ = h.events.add(ev);
            if let Some(n) = note {
                (h.note)(n);
            }
        }
    }
    pub fn prompt(&self, about: &str) -> String {
        let m = self.b.meta();
        PROMPT
            .replace("{about}", about.split(" (").next().unwrap_or(about))
            .replace("{cli}", m.cli)
            .replace("{restarts}", m.restarts)
            .replace("{ends}", &if m.ends.is_empty() { String::new() } else { format!(" and {}", m.ends) })
            .replace("{wait}", if m.ends.is_empty() { "waits" } else { "wait" })
    }
    pub fn ours(&self) -> backend::Ours {
        self.ours.lock().unwrap().keys().copied().collect()
    }
    pub fn native_card(&self, tool: &str, inp: &Value) -> Option<Value> {
        let b = &self.b;
        if tool != b.meta().name {
            return None;
        }
        let args = native_argv(&inp["action"], &inp["args"]);
        let hit = b.action_hit(&args, &self.ours())?;
        Some(
            json!({"action": "desktop", "target": hit, "detail": format!("{} {}", b.meta().action_cmd, args.join(" "))}),
        )
    }
    pub fn own_window(&self, wid: i64, how: Value) {
        self.ours.lock().unwrap().insert(wid, how);
    }
    pub fn disown(&self, wid: i64) {
        self.ours.lock().unwrap().remove(&wid);
    }
    pub async fn run(self: Arc<Self>) {
        let mut down_since: Option<Instant> = None;
        let label = self.b.meta().label;
        loop {
            let me = self.clone();
            if !tokio::task::spawn_blocking(move || me.b.up()).await.unwrap_or(false) {
                let since = *down_since.get_or_insert_with(Instant::now);
                let went = {
                    let mut seen = self.seen.lock().unwrap();
                    let went = seen.up == Some(true) && since.elapsed() > DOWN_GRACE;
                    if went {
                        seen.up = Some(false);
                    }
                    went
                };
                if went {
                    self.ours.lock().unwrap().clear();
                    let text = format!("Desktop disconnected ({label} is not running).");
                    let note = format!(
                        "The desktop went down: {label} is not running, so desktop tools fail until it is back."
                    );
                    self.system(json!({"type": "system", "level": "warn", "text": text}), Some(&note));
                }
                tokio::time::sleep(Duration::from_secs(2)).await;
                continue;
            }
            down_since = None;
            let me = self.clone();
            let r = tokio::task::spawn_blocking(move || me.b.events(&mut |kind, body| me.event(kind, body))).await;
            if let Ok(Err(e)) = r {
                eprintln!("seimei: {label} event stream ended: {e}");
            }
            tokio::time::sleep(Duration::from_secs(1)).await;
        }
    }
    pub fn event(&self, kind: &str, body: Value) {
        let mut seen = self.seen.lock().unwrap();
        match kind {
            "up" => {
                seen.listed = false;
                if seen.up == Some(false) {
                    let label = self.b.meta().label;
                    self.system(
                        json!({"type": "system", "text": "Desktop reconnected."}),
                        Some(&format!("The desktop is back: {label} is running again.")),
                    );
                }
                seen.up = Some(true);
            }
            "windows" => {
                let list = body.as_array().cloned().unwrap_or_default();
                let new: Vec<Value> = list
                    .iter()
                    .filter(|w| !seen.windows.contains_key(&w["id"].as_i64().unwrap_or(-1)))
                    .cloned()
                    .collect();
                let first = !seen.listed;
                seen.listed = true;
                seen.windows = list.into_iter().filter_map(|w| Some((w["id"].as_i64()?, w))).collect();
                self.ours.lock().unwrap().retain(|wid, _| seen.windows.contains_key(wid));
                if !first {
                    new.iter().for_each(|w| self.matched(w));
                }
            }
            "opened" => {
                let Some(wid) = body["id"].as_i64() else { return };
                if seen.windows.insert(wid, body.clone()).is_none() {
                    self.matched(&body);
                }
            }
            "closed" => {
                if let Some(wid) = body.as_i64() {
                    seen.windows.remove(&wid);
                    self.ours.lock().unwrap().remove(&wid);
                }
            }
            "urgent" => {
                if let Some(w) = body[0].as_i64().and_then(|wid| seen.windows.get_mut(&wid)) {
                    w["is_urgent"] = body[1].clone();
                }
            }
            _ => {}
        }
    }
    fn matched(&self, w: &Value) {
        let tree = self.b.ctx().ancestors(w["pid"].as_i64().unwrap_or(0));
        let mut waiting = self.waiting.lock().unwrap();
        let (hit, rest): (Vec<_>, Vec<_>) = waiting.drain(..).partition(|(pid, _)| tree.contains(pid));
        *waiting = rest;
        for (_, tx) in hit {
            let _ = tx.send(w.clone());
        }
    }
    pub fn overview(&self) -> Result<String, String> {
        let b = &self.b;
        let (wins, mut spaces, outs) = (b.windows()?, b.workspaces()?, b.outputs()?);
        let layouts = b.layouts()?;
        let ours = self.ours();
        let mut lines: Vec<String> = outs
            .iter()
            .map(|(n, o)| {
                format!(
                    "Output {n}: {}x{} logical, scale {}",
                    as_text(&o["width"]),
                    as_text(&o["height"]),
                    as_text(&o["scale"])
                )
            })
            .collect();
        let focused = wins.iter().find(|w| truthy(&w["is_focused"])).map(|w| w["id"].clone());
        let out_of = |s: &Value| if truthy(&s["output"]) { as_text(&s["output"]) } else { String::new() };
        spaces.sort_by(|a, b| (out_of(a), a["idx"].as_f64()).partial_cmp(&(out_of(b), b["idx"].as_f64())).unwrap());
        let pos = |w: &Value| -> Vec<f64> {
            match w["pos"].as_array() {
                Some(p) if !p.is_empty() => p.iter().map(number).collect(),
                _ => vec![99.0, 99.0],
            }
        };
        for ws in &spaces {
            let mut here: Vec<&Value> = wins.iter().filter(|w| w["workspace_id"] == ws["id"]).collect();
            let mut head = format!("Workspace {}", as_text(&ws["idx"]));
            if truthy(&ws["name"]) {
                head += &format!(" \"{}\"", as_text(&ws["name"]));
            }
            head += &format!(" on {}", as_text(&ws["output"]));
            if truthy(&ws["is_active"]) {
                head += " (active)";
            }
            lines.push(head + if here.is_empty() { ": empty" } else { ":" });
            here.sort_by(|a, b| pos(a).partial_cmp(&pos(b)).unwrap_or(std::cmp::Ordering::Equal));
            for w in here {
                let flags: Vec<&str> = [
                    ("focused", focused.as_ref() == Some(&w["id"])),
                    ("urgent", truthy(&w["is_urgent"])),
                    ("floating", truthy(&w["is_floating"])),
                    ("opened by seimei", w["id"].as_i64().is_some_and(|i| ours.contains(&i))),
                ]
                .into_iter()
                .filter(|f| f.1)
                .map(|f| f.0)
                .collect();
                let flags = if flags.is_empty() { String::new() } else { format!(" [{}]", flags.join(", ")) };
                lines.push(format!("  window {}{flags}", label(w)));
            }
        }
        lines.extend(
            wins.iter()
                .filter(|w| w["workspace_id"].is_null())
                .map(|w| format!("  window {} (no workspace)", label(w))),
        );
        if let Some(l) = layouts.filter(|l| truthy(&l["names"])) {
            let names: Vec<String> = l["names"].as_array().unwrap().iter().map(as_text).collect();
            let cur = names.get(l["current_idx"].as_u64().unwrap_or(0) as usize).cloned().unwrap_or_default();
            lines.push(format!("Keyboard layout: {cur} (of {})", names.join(", ")));
        }
        lines.push(if b.locked() { "Screen locked" } else { "Screen unlocked" }.into());
        Ok(lines.join("\n"))
    }
    fn screen_scale(&self) -> Result<f64, String> {
        let outs = self.b.outputs()?;
        let right = outs.iter().map(|(_, o)| number(&o["x"]) + number(&o["width"])).fold(f64::MIN, f64::max);
        let bottom = outs.iter().map(|(_, o)| number(&o["y"]) + number(&o["height"])).fold(f64::MIN, f64::max);
        Ok((SHOT_EDGE / right.max(bottom)).min(1.0))
    }
    pub fn screenshot(&self, window: Option<i64>) -> Result<(Vec<u8>, &'static str), String> {
        match window {
            None => Ok((self.b.screen(self.screen_scale()?, 80)?, "image/jpeg")),
            Some(wid) => {
                self.b.window(wid)?.ok_or_else(|| format!("no window {wid}"))?;
                Ok((self.b.window_shot(wid)?, "image/png"))
            }
        }
    }
    pub fn region(&self, area: Option<&[f64]>, target: Option<&str>) -> Result<(Vec<u8>, String, String), String> {
        let outs = self.b.outputs()?;
        let o = &outs.first().ok_or("no outputs")?.1;
        let (ow, oh) = (number(&o["width"]) as i64, number(&o["height"]) as i64);
        let (x, y, w, h) = match target {
            Some(t) => {
                let half = oh.div_euclid(2);
                match t {
                    "top" => (0, 0, ow, half),
                    "bottom" => (0, half, ow, oh - half),
                    _ => return Err("target is top or bottom".into()),
                }
            }
            None => {
                let a = area.filter(|a| a.len() == 4 && a[2] > 0.0 && a[3] > 0.0);
                let a = a.ok_or("region is [x, y, w, h] with a positive width and height")?;
                let scale = self.screen_scale()?;
                let r = |v: f64| (v / scale).round_ties_even() as i64;
                (r(a[0]), r(a[1]), r(a[2]), r(a[3]))
            }
        };
        let (x, y) = (x.max(0), y.max(0));
        let w = w.min(number(&o["x"]) as i64 + ow - x);
        let h = h.min(number(&o["y"]) as i64 + oh - y);
        if w <= 0 || h <= 0 {
            return Err("the region is off the screen".into());
        }
        let geo = format!("{x},{y} {w}x{h}");
        let full = if truthy(&o["scale"]) { number(&o["scale"]) } else { 1.0 };
        let ladder = [
            ("png", 0, full),
            ("jpeg", 90, full),
            ("jpeg", 75, full),
            ("jpeg", 75, full * 0.7),
            ("jpeg", 70, full * 0.5),
        ];
        let mut out = vec![];
        for (kind, q, s) in ladder {
            out = self.b.region(&geo, s, kind, q)?;
            if out.len() <= REGION_MAX {
                return Ok((out, format!("image/{kind}"), geo));
            }
        }
        Ok((out, "image/jpeg".into(), geo))
    }
    pub async fn spawn(self: &Arc<Self>, command: &str, own_workspace: bool) -> Result<Option<Value>, String> {
        let wait = Duration::from_secs(15);
        let (me, cmd) = (self.clone(), command.to_string());
        let pid =
            tokio::task::spawn_blocking(move || backend::start(&*me.b, &cmd)).await.map_err(|e| e.to_string())??;
        let ctx = self.b.ctx().clone();
        let mine = |w: &Value| ctx.ancestors(w["pid"].as_i64().unwrap_or(0)).contains(&pid);
        let (known, rx) = {
            let seen = self.seen.lock().unwrap();
            let known = seen.windows.values().find(|w| mine(w)).cloned();
            let mut rx = None;
            if known.is_none() && seen.up == Some(true) {
                let (tx, r) = oneshot::channel();
                self.waiting.lock().unwrap().push((pid, tx));
                rx = Some(r);
            }
            (known, rx)
        };
        let w = match (known, rx) {
            (Some(w), _) => w,
            (None, Some(rx)) => {
                let got = tokio::time::timeout(wait, rx).await;
                self.waiting.lock().unwrap().retain(|(p, t)| *p != pid && !t.is_closed());
                match got {
                    Ok(Ok(w)) => w,
                    _ => return Ok(None),
                }
            }
            (None, None) => {
                let end = Instant::now() + wait;
                loop {
                    let me = self.clone();
                    let wins =
                        tokio::task::spawn_blocking(move || me.b.windows()).await.map_err(|e| e.to_string())??;
                    if let Some(w) = wins.into_iter().find(|w| mine(w)) {
                        break w;
                    }
                    if Instant::now() >= end {
                        return Ok(None);
                    }
                    tokio::time::sleep(Duration::from_millis(250)).await;
                }
            }
        };
        let wid = w["id"].as_i64().unwrap_or(-1);
        self.ours.lock().unwrap().insert(wid, json!({"command": command, "pid": pid, "opened": now()}));
        if own_workspace {
            let me = self.clone();
            tokio::task::spawn_blocking(move || me.b.to_named_workspace(wid, WORKSPACE))
                .await
                .map_err(|e| e.to_string())??;
        }
        Ok(Some(w))
    }
    fn halted(&self) -> bool {
        now() < self.times.lock().unwrap().halted_until
    }
    fn drive(&self) -> Result<(), String> {
        let mut t = self.times.lock().unwrap();
        if now() < t.halted_until {
            return Err(STOPPED.into());
        }
        t.driving_until = now() + 20.0;
        let _ = std::fs::write(&self.driving, json!({"until": t.driving_until}).to_string());
        Ok(())
    }
    pub fn halt(&self) -> String {
        let mut t = self.times.lock().unwrap();
        t.halted_until = now() + 60.0;
        t.driving_until = 0.0;
        let _ = std::fs::remove_file(&self.driving);
        "Desktop input is blocked for a minute: do not drive the desktop again until they say so.".into()
    }
    pub fn window_open(&self, wid: &Value) -> Option<bool> {
        self.b.window(wid.as_i64()?).ok().map(|w| w.is_some())
    }
    fn target(&self, wid: i64) -> Result<Value, String> {
        if self.halted() {
            return Err(STOPPED.into());
        }
        if self.b.locked() {
            return Err("the screen is locked; unlock it first".into());
        }
        if self.b.window(wid)?.is_none() {
            return Err(format!("no window {wid}"));
        }
        if self.b.focused_id() != Some(wid) {
            self.b.focus(wid)?;
            sleep(0.25);
        }
        match self.b.window(wid)? {
            Some(w) if truthy(&w["is_focused"]) => Ok(w),
            _ => Err(format!("window {wid} did not take focus, so nothing was sent")),
        }
    }
    fn us_layout(&self) -> Result<Option<i64>, String> {
        let Some(l) = self.b.layouts()? else { return Ok(None) };
        let cur = l["current_idx"].as_i64().unwrap_or(0);
        if cur == 0 || !l["names"][0].as_str().is_some_and(|n| n.starts_with("English (US)")) {
            return Ok(None);
        }
        self.b.switch_layout(0)?;
        sleep(0.05);
        Ok(Some(cur))
    }
    pub fn unlock(&self) -> Result<String, String> {
        let mut input = self.input.lock().unwrap();
        if !self.b.locked() {
            return Ok("The screen is not locked.".into());
        }
        if self.halted() {
            return Err("the user pressed the stop key at the desktop; ask them first".into());
        }
        if !self.secret.exists() {
            return Err(
                "no screen password saved; the user sets one with `seimei screen-password` in a terminal on the server"
                    .into(),
            );
        }
        self.drive()?;
        let back = self.us_layout()?;
        let typed = (|| {
            input.1.combo("esc")?;
            sleep(0.2);
            let secret = std::fs::read_to_string(&self.secret).map_err(|e| e.to_string())?;
            input.1.type_text(&secret, 0.02)?;
            input.1.combo("enter")
        })();
        if let Some(back) = back {
            sleep(0.5);
            let _ = self.b.switch_layout(back);
        }
        typed?;
        for _ in 0..30 {
            sleep(0.2);
            if !self.b.locked() {
                return Ok("Unlocked.".into());
            }
        }
        Ok("Typed the password, but the screen is still locked (wrong saved password, or the locker needs a moment)."
            .into())
    }
    fn keyboard(&self, wid: i64, send: impl FnOnce(&mut Device) -> Result<(), String>) -> Result<(), String> {
        let mut input = self.input.lock().unwrap();
        self.target(wid)?;
        self.drive()?;
        let back = self.us_layout()?;
        let sent = send(&mut input.1);
        if let Some(back) = back {
            self.b.switch_layout(back)?;
        }
        sent
    }
    pub fn type_into(&self, wid: i64, text: &str) -> Result<(), String> {
        let chars: Vec<char> = text.chars().collect();
        self.keyboard(wid, |kb| {
            for (i, chunk) in chars.chunks(64).enumerate() {
                if self.halted() {
                    return Err(STOPPED.to_string());
                }
                if self.b.focused_id() != Some(wid) {
                    return Err(format!("focus moved away from window {wid} after {} characters; stopped", i * 64));
                }
                kb.type_text(&chunk.iter().collect::<String>(), 0.008)?;
            }
            Ok(())
        })
    }
    pub fn keys(&self, wid: i64, combos: &[String]) -> Result<(), String> {
        self.keyboard(wid, |kb| {
            for c in combos {
                if self.halted() {
                    return Err(STOPPED.to_string());
                }
                if self.b.focused_id() != Some(wid) {
                    return Err(format!("focus moved away from window {wid}; stopped"));
                }
                kb.combo(c)?;
                sleep(0.05);
            }
            Ok(())
        })
    }
    pub fn click(&self, x: f64, y: f64, window: &Value, button: &str, count: i64, scroll: i64) -> Result<(), String> {
        let mut input = self.input.lock().unwrap();
        if self.b.locked() {
            return Err("the screen is locked; unlock it first".into());
        }
        if !window.is_null() && self.b.focused_id().map(|f| json!(f)).as_ref() != Some(window) {
            return Err(format!("window {} is no longer focused; focus it and take a new screenshot", as_text(window)));
        }
        let scale = self.screen_scale()?;
        let (sx, sy) = (x / scale, y / scale);
        let outs = self.b.outputs()?;
        if outs.len() > 1 {
            return Err("pointer input is only set up for a single display".into());
        }
        let o = &outs.first().ok_or("no outputs")?.1;
        self.drive()?;
        input.0.move_to((sx - number(&o["x"])) / number(&o["width"]), (sy - number(&o["y"])) / number(&o["height"]))?;
        sleep(0.05);
        if scroll != 0 {
            input.0.scroll(scroll)
        } else if count != 0 {
            let code = uinput::button(button).ok_or("button is left, right or middle")?;
            input.0.click(code, count)
        } else {
            Ok(())
        }
    }
    async fn blocking<T: Send + 'static>(self: &Arc<Self>, f: impl FnOnce(&Desktop) -> T + Send + 'static) -> T {
        let me = self.clone();
        run_blocking(move || f(&me)).await
    }
    pub async fn call(self: &Arc<Self>, tool: &str, args: &Value, session: &dyn Session) -> Value {
        let (t, a) = (tool.to_string(), args.clone());
        if let Some(card) = self.blocking(move |d| d.native_card(&t, &a)).await {
            match session.card(card.clone()).await {
                Ok(o) if o == "approved" => {}
                Ok(o) => return text(&format!("The user {o} it; nothing changed."), true),
                Err(e) => return text(&e, true),
            }
            let (t, a) = (tool.to_string(), args.clone());
            let now = self.blocking(move |d| d.native_card(&t, &a)).await;
            if now.as_ref().map(|c| &c["target"]) != Some(&card["target"]) {
                return text(
                    "The focus moved while the card waited, so nothing was closed. Name the window by its id.",
                    true,
                );
            }
        }
        match tool {
            "screenshot" => self.screenshot_tool(args).await,
            "clipboard_read" => self.clipboard(session).await,
            _ => mcp_result(self.text_tool(tool, args).await),
        }
    }
    async fn text_tool(self: &Arc<Self>, tool: &str, args: &Value) -> Result<String, String> {
        let name = self.b.meta().name;
        Ok(match tool {
            "desktop" => self.blocking(|d| d.overview()).await?,
            t if t == name => {
                let (action, rest) = (req(args, "action")?.clone(), args["args"].clone());
                self.blocking(move |d| native(&*d.b, &action, &rest)).await?
            }
            t if t == format!("{name}_query") => {
                let what = args.get("what").map_or(String::new(), as_text);
                let out = self.blocking(move |d| d.b.query(&what)).await?;
                if out.chars().count() <= 30_000 {
                    out
                } else {
                    format!("{} … (cut at 30000 characters)", chars(&out, 30_000))
                }
            }
            "open_app" => {
                let command = req_str(args, "command")?;
                let own = args.get("workspace").map_or("seimei".into(), as_text) == "seimei";
                match self.spawn(&command, own).await? {
                    Some(w) => format!("Opened window {}.", label(&w)),
                    None => "Started, but no new window of its own showed up within 15 s (apps like Firefox open new \
                             windows in their running process; find it with the desktop tool)."
                        .into(),
                }
            }
            "type_text" => {
                let (w, t) = (req_i64(args, "window")?, req_str(args, "text")?);
                self.blocking(move |d| d.type_into(w, &t)).await?;
                "Typed.".into()
            }
            "press_keys" => {
                let w = req_i64(args, "window")?;
                let keys: Vec<String> = req(args, "keys")?.as_array().into_iter().flatten().map(as_text).collect();
                self.blocking(move |d| d.keys(w, &keys)).await?;
                "Pressed.".into()
            }
            "click" | "scroll" => self.click_tool(tool, args).await?,
            "ui_tree" | "ui_action" => self.a11y_tool(tool, args).await?,
            "unlock_screen" => self.blocking(|d| d.unlock()).await?,
            _ => return Err(format!("no tool {tool}")),
        })
    }
    async fn screenshot_tool(self: &Arc<Self>, args: &Value) -> Value {
        let window = args.get("window").cloned().unwrap_or(Value::Null);
        let shot = async {
            if truthy(&args["region"]) || truthy(&args["target"]) {
                let area: Option<Vec<f64>> = args["region"].as_array().map(|a| a.iter().map(number).collect());
                let target = args["target"].as_str().filter(|t| !t.is_empty()).map(String::from);
                let (data, mime, geo) = self.blocking(move |d| d.region(area.as_deref(), target.as_deref())).await?;
                return Ok((
                    data,
                    mime,
                    format!("Region {geo} (logical pixels) at full resolution; not for click coordinates."),
                ));
            }
            let wid = if window.is_null() { None } else { Some(int(&window)?) };
            let (data, mime) = self.blocking(move |d| d.screenshot(wid)).await?;
            let note = match wid {
                None => "Whole screen; click coordinates are pixels of this image.".into(),
                Some(_) => format!("Window {}.", as_text(&window)),
            };
            Ok::<_, String>((data, mime.to_string(), note))
        };
        self.deliver(shot.await, args)
    }
    fn deliver(&self, shot: Result<(Vec<u8>, String, String), String>, args: &Value) -> Value {
        let (data, mime, mut note) = match shot {
            Ok(s) => s,
            Err(e) => return text(&e, true),
        };
        if truthy(&args["show"]) {
            let files = seimei_core::files::Files::new(&self.state);
            let name = match files.save(&data) {
                Ok((name, _)) => name,
                Err(e) => return text(&e, true),
            };
            let caption = chars(&if truthy(&args["caption"]) { as_text(&args["caption"]) } else { String::new() }, 300);
            self.system(json!({"type": "image", "file": name, "caption": caption}), None);
            note += " Shown to the user.";
            return json!({"content": [{"type": "image", "data": b64(&data), "mimeType": mime}, {"type": "text", "text": note}]});
        }
        match shot_file(&self.state.join("shots"), &data, &mime) {
            Ok(path) => text(&format!("{}\n{note}", path.display()), false),
            Err(e) => text(&e, true),
        }
    }
    async fn click_tool(self: &Arc<Self>, tool: &str, args: &Value) -> Result<String, String> {
        let (x, y) = (req_f64(args, "x")?, req_f64(args, "y")?);
        let window = args.get("window").cloned().unwrap_or(Value::Null);
        if tool == "scroll" {
            let amount = req_i64(args, "amount")?;
            return self.blocking(move |d| d.click(x, y, &window, "left", 0, amount)).await.map(|_| "Scrolled.".into());
        }
        let button = args.get("button").map_or("left".into(), as_text);
        let count = opt_i64(args, "count")?.unwrap_or(1);
        let moved = args.get("count").is_some_and(|c| !truthy(c));
        self.blocking(move |d| d.click(x, y, &window, &button, count, 0)).await?;
        Ok(if moved { "Moved." } else { "Clicked." }.into())
    }
    async fn clipboard(self: &Arc<Self>, session: &dyn Session) -> Value {
        let card = json!({"action": "desktop", "target": "read your clipboard",
                          "detail": "Reads your current clipboard once. Deny if it contains a password or secret."});
        match session.card(card).await {
            Ok(o) if o == "approved" => {}
            Ok(o) => return text(&format!("The user {o} it; the clipboard was not read."), true),
            Err(e) => return text(&e, true),
        }
        mcp_result(self.blocking(|d| read_clipboard(&d.b.env()?)).await)
    }
    async fn a11y_tool(self: &Arc<Self>, tool: &str, args: &Value) -> Result<String, String> {
        let wid = req_i64(args, "window")?;
        let found = self.blocking(move |d| d.b.window(wid)).await?;
        let pid = as_text(&found.ok_or_else(|| format!("no window {wid}"))?["pid"]);
        let r = if tool == "ui_tree" {
            let depth = opt_i64(args, "depth")?.unwrap_or(12).to_string();
            let filter = if truthy(&args["filter"]) { as_text(&args["filter"]) } else { String::new() };
            a11y(&["tree", &pid, &depth, &filter]).await
        } else if args.get("set_text").is_some_and(|t| !t.is_null()) {
            a11y(&["set-text", &pid, &req_str(args, "path")?, &as_text(&args["set_text"])]).await
        } else if args.get("action").is_some_and(|t| !t.is_null()) {
            a11y(&["act", &pid, &req_str(args, "path")?, &as_text(&args["action"])]).await
        } else {
            return Err("Give action or set_text.".into());
        };
        if let Some(e) = r.get("error") {
            return Err(as_text(e));
        }
        if tool == "ui_action" {
            return Ok(r.to_string());
        }
        let nodes = r["nodes"].as_array().cloned().unwrap_or_default();
        let mut head = format!("{}: {} elements", as_text(&r["app"]), nodes.len());
        if truthy(&r["truncated"]) {
            head += " (cut off)";
        }
        if truthy(&r["deeper"]) {
            head += &format!(", {} subtrees deeper than the depth", as_text(&r["deeper"]));
        }
        let mut lines = vec![head];
        for n in nodes {
            let mut extra = vec![];
            if truthy(&n["name"]) {
                extra.push(format!("\"{}\"", as_text(&n["name"])));
            }
            if truthy(&n["text"]) {
                extra.push(format!("text={:?}", chars(&as_text(&n["text"]), 120)));
            }
            let list = |k: &str| n[k].as_array().into_iter().flatten().map(as_text).collect::<Vec<_>>().join(",");
            if truthy(&n["actions"]) {
                extra.push(format!("actions={}", list("actions")));
            }
            if truthy(&n["states"]) {
                extra.push(format!("[{}]", list("states")));
            }
            let indent = "  ".repeat(n["depth"].as_u64().unwrap_or(0) as usize);
            lines.push(format!("{indent}{} {} {}", as_text(&n["path"]), as_text(&n["role"]), extra.join(" ")));
        }
        Ok(lines.join("\n"))
    }
}
async fn a11y(args: &[&str]) -> Value {
    let mut argv = vec!["/usr/bin/python3", "-I", "-W", "ignore", "-c", HELPER];
    argv.extend(args);
    let argv: Vec<String> = argv.into_iter().map(String::from).collect();
    let r = tokio::task::spawn_blocking(move || {
        let refs: Vec<&str> = argv.iter().map(String::as_str).collect();
        backend::exec(&refs, &[], None, 30.0)
    })
    .await
    .expect("a11y");
    let (code, out, err) = match r {
        Ok(o) => (o.code, o.text(), o.err()),
        Err(e) => (124, String::new(), e),
    };
    serde_json::from_str(&out).unwrap_or_else(|_| {
        let msg = if err.is_empty() { out } else { err };
        let msg: Vec<char> = msg.trim().chars().collect();
        let tail: String = msg[msg.len().saturating_sub(500)..].iter().collect();
        json!({"error": if tail.is_empty() { format!("exit {code}") } else { tail }})
    })
}
fn read_clipboard(env: &backend::Env) -> Result<String, String> {
    let types = backend::exec(&["wl-paste", "--list-types"], env, None, 3.0)?.text();
    if types.trim().is_empty() {
        return Ok("The clipboard is empty.".into());
    }
    let texty = |t: &str| t.starts_with("text/") || ["UTF8_STRING", "STRING", "TEXT"].contains(&t);
    if !types.lines().any(texty) {
        return Ok(format!(
            "The clipboard holds no text ({}).",
            types.split_whitespace().collect::<Vec<_>>().join(", ")
        ));
    }
    let all =
        String::from_utf8_lossy(&backend::exec(&["wl-paste", "-n", "-t", "text"], env, None, 3.0)?.stdout).into_owned();
    let n = all.chars().count();
    let cut = chars(&all, 20000);
    Ok(if n > 20000 { format!("{cut}\n[cut at 20000 of {n} characters]") } else { cut })
}
