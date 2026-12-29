#![forbid(unsafe_code)]
#![cfg(unix)]
//! Desktop plugin: windows, workspaces, screenshots, input, accessibility and lock screen.
pub mod agent;
pub mod backend;
pub mod gnome;
mod hyprland;
mod kde;
mod layout;
mod niri;
mod sway;
pub mod uinput;
pub mod vinput;
mod wire;
use backend::*;
pub use backend::{Backend, Ctx};
use seimei_core::plugins::args::*;
use seimei_core::plugins::{Fut, Host, Session, Windows, int, shot_file};
use seimei_core::tools::text;
use seimei_core::util::*;
use serde_json::{Value, json};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};
use tokio::sync::oneshot;
use uinput::Device;
pub const WORKSPACE: &str = "seimei";
const EDGE: f64 = 1568.0;
const RMAX: usize = 800_000;
const DOWN_GRACE: Duration = Duration::from_secs(5);
const HELPER: &str = include_str!("../a11y_helper.py");
const STOPPED: &str = "the user pressed the stop key at the desktop; ask them before driving the desktop again";
const LOCKED: &str = "the screen is locked; unlock it first";
const PROMPT: &str = concat!(
    "## Desktop\n",
    "Drive the {about} with your desktop tools (start with desktop), not {cli} in Bash: {restarts} can restart, and your shell keeps the old socket.\n",
    "{focus}\n",
    "- Closing a window you did not open{ends} {wait} for the user's OK on their phone; ask in chat first when the reason is not obvious.\n",
    "- screenshot returns the image's path: Read it when you need to look (show=true puts it in the chat and returns the image).\n",
    "- Never type into a window you have not just looked at. Prefer keyboard shortcuts and typing over clicks.\n",
    "- The user has a stop key on the {about}. When they press it, your turn ends and desktop input is blocked for a minute: do not resume driving until they say so.\n",
    "- After {restarts} restarts or the {about} reboots, {previous} lists what was open before: apps on their workspaces, kitty windows in their folders, Claude session ids. Reopen what the user asks for with open_app."
);
seimei_core::builtin_factory! {
    name: "desktop", what: "the desktop: windows, workspaces, screenshots, keyboard and mouse",
    needs: "niri, sway, Hyprland, KDE Plasma or GNOME", found: || std::env::var_os("WAYLAND_DISPLAY").is_some(),
    hosted: true, prompt: "", spec: include_str!(concat!(env!("OUT_DIR"), "/tools.json")), make: |own, state| {
        let s = |k: &str| own.get(k).and_then(|v| v.as_str()).filter(|v| !v.is_empty());
        let d = Desktop::new(s("backend"), Ctx::system(), state, None)?;
        if let Some(m) = own.get("agent_idle_minutes").and_then(|v| v.as_float().or(v.as_integer().map(|i| i as f64))) {
            d.agent.set_idle(m);
        }
        if let Some(b) = s("browser") {
            d.agent.set_browser(b);
        }
        eprintln!("seimei: desktop backend: {}", d.b.meta().n); Ok(Arc::new(DesktopPlugin(Arc::new(d))))
    },
}
pub struct DesktopPlugin(pub Arc<Desktop>);
seimei_core::plugin! {
    DesktopPlugin, call: |this, tool, args, session| { this.0.call(tool, args, session).await },
    prompt: |this, about| { Some(this.0.prompt(about)) },
    start: |this, host| {
        this.0.attach(host);
        tokio::spawn(this.0.clone().run());
        tokio::spawn(this.0.clone().layout());
        tokio::spawn(this.0.clone().agent_idle());
    },
    variant: |this| { Some(this.0.b.meta().n.to_string()) },
    halt: |this| { this.0.halt() }, windows: |this| { Some(this as Arc<dyn Windows>) },
}
impl Windows for DesktopPlugin {
    fn window_open(&self, id: &Value) -> Option<bool> {
        self.0.window_open(id)
    }
    fn spawn<'a>(&'a self, cmd: &'a str, own: bool) -> Fut<'a, Result<Option<Value>, String>> {
        Box::pin(self.0.spawn(cmd, own))
    }
}
#[derive(Default)]
struct Seen {
    up: Option<bool>,
    listed: bool,
    windows: HashMap<i64, Value>,
}
pub struct Desktop {
    pub b: Box<dyn Backend>,
    pub agent: agent::Agent,
    st: PathBuf,
    sec: PathBuf,
    drv: PathBuf,
    host: OnceLock<Arc<Host>>,
    ours: Mutex<HashMap<i64, Value>>,
    seen: Mutex<Seen>,
    waiting: Mutex<Vec<(i64, oneshot::Sender<Value>)>>,
    inp: Mutex<(Device, Device)>,
    times: Mutex<(f64, f64)>,
}
fn num(v: &Value) -> f64 {
    v.as_f64().unwrap_or(0.0)
}
fn sleep(s: f64) {
    std::thread::sleep(Duration::from_secs_f64(s));
}
fn label(w: &Value) -> String {
    format!("{}: {} \"{}\"", as_text(&w["id"]), as_text(&w["app_id"]), as_text(&w["title"]))
}
fn argv(a: &Value, args: &Value) -> Vec<String> {
    let mut v = vec![as_text(a)];
    v.extend(args.as_array().into_iter().flatten().map(as_text));
    v
}
fn native(b: &dyn Backend, a: &Value, args: &Value) -> Result<String, String> {
    let v = argv(a, args);
    b.act(&v).map(|o| if o.is_empty() { "Done.".into() } else { o })
}
impl Desktop {
    pub fn new(name: Option<&str>, ctx: Ctx, state: &Path, sink: Option<PathBuf>) -> Result<Desktop, String> {
        let name = match name {
            Some(n) => n,
            None => backend::detect(&ctx, &|k| std::env::var(k).unwrap_or_default())
                .ok_or("no niri, sway, Hyprland, KDE Plasma or GNOME session found; set [plugins.desktop] backend")?,
        };
        let drv = ctx.run.join("seimei-driving");
        let agent = agent::Agent::new(state, ctx.clone(), 30.0);
        let inp = (Device::new(true, sink.clone()), Device::new(false, sink));
        Ok(Desktop {
            b: backend::make(name, ctx)?,
            agent,
            st: state.into(),
            sec: state.join("unlock"),
            drv,
            host: OnceLock::new(),
            ours: Mutex::default(),
            seen: Mutex::default(),
            waiting: Mutex::default(),
            inp: Mutex::new(inp),
            times: Mutex::default(),
        })
    }
    pub fn attach(&self, host: Arc<Host>) {
        let _ = self.host.set(host);
    }
    fn system(&self, ev: Value, note: Option<&str>) {
        if let Some(h) = self.host.get() {
            let _ = h.events.add(ev);
            if let Some(n) = note {
                (h.note)(n);
            }
        }
    }
    pub async fn run(self: Arc<Self>) {
        let mut down_since: Option<Instant> = None;
        let label = self.b.meta().l;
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
                    let label = self.b.meta().l;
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
    pub fn prompt(&self, about: &str) -> String {
        let m = self.b.meta();
        let focus = if matches!(m.n, "niri" | "kde" | "gnome") {
            "- Work in the agent display (display: \"agent\" on the desktop tools, browser: \"agent\" on the browser tools): it has its own screen, keyboard and pointer, so the user's focus and mouse stay theirs. Touch the user's display only when the task is about something there; then focus stealing is fine, and apps you open go to the \"seimei\" workspace (open_app does that)."
        } else {
            "- Focus stealing is fine and you may use the user's workspaces, but apps you open for a task go to the \"seimei\" workspace (open_app does that)."
        };
        PROMPT
            .replace("{about}", about.split(" (").next().unwrap_or(about))
            .replace("{cli}", m.cli)
            .replace("{restarts}", m.rs)
            .replace("{focus}", focus)
            .replace("{previous}", &self.previous_path().display().to_string())
            .replace("{ends}", &if m.ends.is_empty() { String::new() } else { format!(" and {}", m.ends) })
            .replace("{wait}", if m.ends.is_empty() { "waits" } else { "wait" })
    }
    fn ours(&self) -> Ours {
        self.ours.lock().unwrap().keys().copied().collect()
    }
    pub fn native_card(&self, tool: &str, inp: &Value) -> Option<Value> {
        if tool != self.b.meta().n || inp["display"] == "agent" {
            return None;
        }
        let a = argv(&inp["action"], &inp["args"]);
        let hit = self.b.hit(&a, &self.ours())?;
        Some(json!({"action": "desktop", "target": hit, "detail": format!("{} {}", self.b.meta().cmd, a.join(" "))}))
    }
    pub fn own_window(&self, w: i64, how: Value) {
        self.ours.lock().unwrap().insert(w, how);
    }
    pub fn disown(&self, w: i64) {
        self.ours.lock().unwrap().remove(&w);
    }
    fn overview(&self) -> Result<String, String> {
        let (wins, mut ss, outs) = (self.b.wins()?, self.b.spaces()?, self.b.outs()?);
        let layouts = self.b.layouts()?;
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
        let foc = wins.iter().find(|w| truthy(&w["is_focused"])).map(|w| w["id"].clone());
        let out_of = |s: &Value| if truthy(&s["output"]) { as_text(&s["output"]) } else { String::new() };
        ss.sort_by(|a, b| (out_of(a), a["idx"].as_f64()).partial_cmp(&(out_of(b), b["idx"].as_f64())).unwrap());
        let pos = |w: &Value| match w["pos"].as_array() {
            Some(p) if !p.is_empty() => p.iter().map(num).collect(),
            _ => vec![99.0, 99.0],
        };
        for ws in &ss {
            let mut here: Vec<&Value> = wins.iter().filter(|w| w["workspace_id"] == ws["id"]).collect();
            let mut h = format!("Workspace {}", as_text(&ws["idx"]));
            if truthy(&ws["name"]) {
                h += &format!(" \"{}\"", as_text(&ws["name"]));
            }
            h += &format!(" on {}", as_text(&ws["output"]));
            if truthy(&ws["is_active"]) {
                h += " (active)";
            }
            lines.push(h + if here.is_empty() { ": empty" } else { ":" });
            here.sort_by(|a, b| pos(a).partial_cmp(&pos(b)).unwrap_or(std::cmp::Ordering::Equal));
            for w in here {
                let fl: Vec<&str> = [
                    ("focused", foc.as_ref() == Some(&w["id"])),
                    ("urgent", truthy(&w["is_urgent"])),
                    ("floating", truthy(&w["is_floating"])),
                    ("opened by seimei", w["id"].as_i64().is_some_and(|i| ours.contains(&i))),
                ]
                .into_iter()
                .filter(|f| f.1)
                .map(|f| f.0)
                .collect();
                lines.push(format!(
                    "  window {}{}",
                    label(w),
                    if fl.is_empty() { String::new() } else { format!(" [{}]", fl.join(", ")) }
                ));
            }
        }
        lines.extend(
            wins.iter()
                .filter(|w| w["workspace_id"].is_null())
                .map(|w| format!("  window {} (no workspace)", label(w))),
        );
        if let Some(l) = layouts.filter(|l| truthy(&l["names"])) {
            let ns: Vec<String> = l["names"].as_array().unwrap().iter().map(as_text).collect();
            lines.push(format!(
                "Keyboard layout: {} (of {})",
                ns.get(l["current_idx"].as_u64().unwrap_or(0) as usize).cloned().unwrap_or_default(),
                ns.join(", ")
            ));
        }
        lines.push(if self.b.locked() { "Screen locked" } else { "Screen unlocked" }.into());
        Ok(lines.join("\n"))
    }
    fn scale(&self) -> Result<f64, String> {
        let o = self.b.outs()?;
        let r = o.iter().map(|(_, v)| num(&v["x"]) + num(&v["width"])).fold(f64::MIN, f64::max);
        let b = o.iter().map(|(_, v)| num(&v["y"]) + num(&v["height"])).fold(f64::MIN, f64::max);
        Ok((EDGE / r.max(b)).min(1.0))
    }
    fn region(&self, area: Option<&[f64]>, target: Option<&str>) -> Result<(Vec<u8>, String, String), String> {
        let o = self.b.outs()?.into_iter().next().ok_or("no outputs")?.1;
        let (ow, oh) = (num(&o["width"]) as i64, num(&o["height"]) as i64);
        let (x, y, w, h) = match target {
            Some("top") => (0, 0, ow, oh / 2),
            Some("bottom") => (0, oh / 2, ow, oh - oh / 2),
            Some(_) => return Err("target is top or bottom".into()),
            None => {
                let a = area
                    .filter(|a| a.len() == 4 && a[2] > 0.0 && a[3] > 0.0)
                    .ok_or("region is [x, y, w, h] with a positive width and height")?;
                let s = self.scale()?;
                let r = |v: f64| (v / s).round_ties_even() as i64;
                (r(a[0]), r(a[1]), r(a[2]), r(a[3]))
            }
        };
        let (x, y) = (x.max(0), y.max(0));
        let (w, h) = (w.min(num(&o["x"]) as i64 + ow - x), h.min(num(&o["y"]) as i64 + oh - y));
        if w <= 0 || h <= 0 {
            return Err("the region is off the screen".into());
        }
        let geo = format!("{x},{y} {w}x{h}");
        let s = if truthy(&o["scale"]) { num(&o["scale"]) } else { 1.0 };
        let mut out = self.b.region(&geo, s, "jpeg", 75)?;
        if out.len() > RMAX {
            out = self.b.region(&geo, s * 0.5, "jpeg", 70)?;
        }
        Ok((out, "image/jpeg".into(), geo))
    }
    async fn spawn(self: &Arc<Self>, cmd: &str, own: bool) -> Result<Option<Value>, String> {
        let (me, c) = (self.clone(), cmd.to_string());
        let pid =
            tokio::task::spawn_blocking(move || backend::start(&*me.b, &c)).await.map_err(|e| e.to_string())??;
        let (tx, mut rx) = oneshot::channel();
        self.waiting.lock().unwrap().push((pid, tx));
        let ctx = self.b.base().c.clone();
        let mine = |w: &Value| ctx.ancestors(w["pid"].as_i64().unwrap_or(0)).contains(&pid);
        let end = Instant::now() + Duration::from_secs(15);
        let w = loop {
            if let Ok(w) = rx.try_recv() {
                break w;
            }
            let me = self.clone();
            let ws = tokio::task::spawn_blocking(move || me.b.wins()).await.map_err(|e| e.to_string())??;
            if let Some(w) = ws.into_iter().find(|w| mine(w)) {
                break w;
            }
            if Instant::now() >= end {
                return Ok(None);
            }
            tokio::select! {
                Ok(w) = &mut rx => break w,
                _ = tokio::time::sleep(Duration::from_millis(250)) => {}
            }
        };
        let wid = w["id"].as_i64().unwrap_or(-1);
        self.ours.lock().unwrap().insert(wid, json!({"command": cmd, "pid": pid, "opened": now()}));
        if own {
            let me = self.clone();
            tokio::task::spawn_blocking(move || me.b.ctl("named", wid, WORKSPACE))
                .await
                .map_err(|e| e.to_string())??;
        }
        Ok(Some(w))
    }
    fn drive(&self) -> Result<(), String> {
        let mut t = self.times.lock().unwrap();
        if now() < t.1 {
            return Err(STOPPED.into());
        }
        t.0 = now() + 20.0;
        let _ = std::fs::write(&self.drv, json!({"until": t.0}).to_string());
        Ok(())
    }
    pub fn halt(&self) -> String {
        let mut t = self.times.lock().unwrap();
        t.1 = now() + 60.0;
        t.0 = 0.0;
        let _ = std::fs::remove_file(&self.drv);
        "Desktop input is blocked for a minute: do not drive the desktop again until they say so.".into()
    }
    pub fn halted(&self) -> bool {
        now() < self.times.lock().unwrap().1
    }
    pub fn window_open(&self, id: &Value) -> Option<bool> {
        let wid = id.as_i64()?;
        let seen = self.seen.lock().unwrap();
        if seen.listed {
            return Some(seen.windows.contains_key(&wid));
        }
        drop(seen);
        self.b.win(wid).ok().map(|w| w.is_some())
    }
    fn target(&self, w: i64) -> Result<Value, String> {
        if now() < self.times.lock().unwrap().1 {
            return Err(STOPPED.into());
        }
        if self.b.locked() {
            return Err(LOCKED.into());
        }
        if self.b.win(w)?.is_none() {
            return Err(format!("no window {w}"));
        }
        if self.b.fid() != Some(w) {
            self.b.ctl("focus", w, "")?;
            sleep(0.25);
        }
        match self.b.win(w)? {
            Some(x) if truthy(&x["is_focused"]) => Ok(x),
            _ => Err(format!("window {w} did not take focus, so nothing was sent")),
        }
    }
    fn unlock(&self) -> Result<String, String> {
        let mut input = self.inp.lock().unwrap();
        if !self.b.locked() {
            return Ok("The screen is not locked.".into());
        }
        if now() < self.times.lock().unwrap().1 {
            return Err("the user pressed the stop key at the desktop; ask them first".into());
        }
        if !self.sec.exists() {
            return Err(
                "no screen password saved; the user sets one with `seimei screen-password` in a terminal on the server"
                    .into(),
            );
        }
        self.drive()?;
        input.1.combo("esc")?;
        sleep(0.2);
        input.1.type_text(&std::fs::read_to_string(&self.sec).map_err(|e| e.to_string())?, 0.02)?;
        input.1.combo("enter")?;
        for _ in 0..30 {
            sleep(0.2);
            if !self.b.locked() {
                return Ok("Unlocked.".into());
            }
        }
        Ok("Typed the password, but the screen is still locked (wrong saved password, or the locker needs a moment)."
            .into())
    }
    fn keyboard(&self, w: i64, f: impl FnOnce(&mut Device) -> Result<(), String>) -> Result<(), String> {
        let mut input = self.inp.lock().unwrap();
        self.target(w)?;
        self.drive()?;
        f(&mut input.1)
    }
    fn type_into(&self, w: i64, t: &str) -> Result<(), String> {
        let cs: Vec<char> = t.chars().collect();
        self.keyboard(w, |kb| {
            for (i, ch) in cs.chunks(64).enumerate() {
                if now() < self.times.lock().unwrap().1 {
                    return Err(STOPPED.into());
                }
                if self.b.fid() != Some(w) {
                    return Err(format!("focus moved away from window {w} after {} characters; stopped", i * 64));
                }
                kb.type_text(&ch.iter().collect::<String>(), 0.008)?;
            }
            Ok(())
        })
    }
    fn keys(&self, w: i64, cs: &[String]) -> Result<(), String> {
        self.keyboard(w, |kb| {
            for c in cs {
                if now() < self.times.lock().unwrap().1 {
                    return Err(STOPPED.into());
                }
                if self.b.fid() != Some(w) {
                    return Err(format!("focus moved away from window {w}; stopped"));
                }
                kb.combo(c)?;
                sleep(0.05);
            }
            Ok(())
        })
    }
    fn click(&self, x: f64, y: f64, win: &Value, btn: &str, n: i64, scroll: i64) -> Result<(), String> {
        let mut input = self.inp.lock().unwrap();
        if self.b.locked() {
            return Err(LOCKED.into());
        }
        if !win.is_null() && self.b.fid().map(|f| json!(f)).as_ref() != Some(win) {
            return Err(format!("window {} is no longer focused; focus it and take a new screenshot", as_text(win)));
        }
        let s = self.scale()?;
        let outs = self.b.outs()?;
        if outs.len() > 1 {
            return Err("pointer input is only set up for a single display".into());
        }
        let o = &outs.first().ok_or("no outputs")?.1;
        self.drive()?;
        input.0.move_to((x / s - num(&o["x"])) / num(&o["width"]), (y / s - num(&o["y"])) / num(&o["height"]))?;
        sleep(0.05);
        if scroll != 0 {
            input.0.scroll(scroll)
        } else if n != 0 {
            input.0.click(uinput::button(btn).ok_or("button is left, right or middle")?, n)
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
        if tool == "agent_display" || args["display"] == "agent" {
            return self.agent_tool(tool, args, session).await;
        }
        match tool {
            "screenshot" => self.shot_tool(args).await,
            "notifications" if matches!(self.b.meta().n, "niri" | "sway" | "hyprland") => notifications(args).await,
            "clipboard_read" => self.clipboard(None, session).await,
            _ => mcp_result(self.text_tool(tool, args).await),
        }
    }
    async fn text_tool(self: &Arc<Self>, tool: &str, args: &Value) -> Result<String, String> {
        let n = self.b.meta().n;
        Ok(match tool {
            "desktop" => self.blocking(|d| d.overview()).await?,
            t if t == n => {
                let (a, r) = (req(args, "action")?.clone(), args["args"].clone());
                self.blocking(move |d| native(&*d.b, &a, &r)).await?
            }
            t if t == format!("{n}_query") => {
                let what = args.get("what").map_or(String::new(), as_text);
                let out = self.blocking(move |d| d.b.query(&what)).await?;
                if out.chars().count() <= 30_000 {
                    out
                } else {
                    format!("{} … (cut at 30000 characters)", chars(&out, 30_000))
                }
            }
            "open_app" => {
                let cmd = req_str(args, "command")?;
                let own = args.get("workspace").map_or("seimei".into(), as_text) == "seimei";
                match self.spawn(&cmd, own).await? {
                    Some(w) => format!("Opened window {}.", label(&w)),
                    None => "Started, but no new window of its own showed up within 15 s (apps like Firefox open new windows in their running process; find it with the desktop tool).".into(),
                }
            }
            "type_text" => {
                let (w, t) = (req_i64(args, "window")?, req_str(args, "text")?);
                self.blocking(move |d| d.type_into(w, &t)).await?;
                "Typed.".into()
            }
            "press_keys" => {
                let w = req_i64(args, "window")?;
                let ks: Vec<String> = req(args, "keys")?.as_array().into_iter().flatten().map(as_text).collect();
                self.blocking(move |d| d.keys(w, &ks)).await?;
                "Pressed.".into()
            }
            "click" | "scroll" => {
                let (x, y) = (req_f64(args, "x")?, req_f64(args, "y")?);
                let win = args.get("window").cloned().unwrap_or(Value::Null);
                if tool == "scroll" {
                    let n = req_i64(args, "amount")?;
                    self.blocking(move |d| d.click(x, y, &win, "left", 0, n)).await?;
                    "Scrolled.".into()
                } else {
                    let btn = args.get("button").map_or("left".into(), as_text);
                    let n = opt_i64(args, "count")?.unwrap_or(1);
                    let moved = args.get("count").is_some_and(|c| !truthy(c));
                    self.blocking(move |d| d.click(x, y, &win, &btn, n, 0)).await?;
                    if moved { "Moved." } else { "Clicked." }.into()
                }
            }
            "ui_tree" | "ui_action" => self.a11y_tool(tool, args, None).await?,
            "unlock_screen" => self.blocking(|d| d.unlock()).await?,
            _ => return Err(format!("no tool {tool}")),
        })
    }
    fn deliver(&self, shot: Result<(Vec<u8>, String, String), String>, args: &Value) -> Value {
        let (data, mime, mut note) = match shot {
            Ok(s) => s,
            Err(e) => return text(&e, true),
        };
        if truthy(&args["show"]) {
            let files = seimei_core::files::Files::new(&self.st);
            if let Err(e) = files.save(&data) {
                return text(&e, true);
            }
            note += " Shown to the user.";
            return json!({"content": [{"type": "image", "data": b64(&data), "mimeType": mime}, {"type": "text", "text": note}]});
        }
        match shot_file(&self.st.join("shots"), &data, &mime) {
            Ok(p) => text(&format!("{}\n{note}", p.display()), false),
            Err(e) => text(&e, true),
        }
    }
    async fn shot_tool(self: &Arc<Self>, args: &Value) -> Value {
        let win = args.get("window").cloned().unwrap_or(Value::Null);
        let shot = async {
            if truthy(&args["region"]) || truthy(&args["target"]) {
                let area: Option<Vec<f64>> = args["region"].as_array().map(|a| a.iter().map(num).collect());
                let target = args["target"].as_str().filter(|t| !t.is_empty()).map(String::from);
                let (d, m, g) = self.blocking(move |x| x.region(area.as_deref(), target.as_deref())).await?;
                return Ok((
                    d,
                    m,
                    format!("Region {g} (logical pixels) at full resolution; not for click coordinates."),
                ));
            }
            let wid = if win.is_null() { None } else { Some(int(&win)?) };
            let (d, m) = self
                .blocking(move |x| -> Result<(Vec<u8>, &'static str), String> {
                    match wid {
                        None => Ok((x.b.screen(x.scale()?, 80)?, "image/jpeg")),
                        Some(w) => {
                            x.b.win(w)?.ok_or_else(|| format!("no window {w}"))?;
                            Ok((x.b.shot(w)?, "image/png"))
                        }
                    }
                })
                .await?;
            let note = match wid {
                None => "Whole screen; click coordinates are pixels of this image.".into(),
                Some(_) => format!("Window {}.", as_text(&win)),
            };
            Ok::<_, String>((d, m.to_string(), note))
        };
        self.deliver(shot.await, args)
    }
    async fn a11y_tool(
        self: &Arc<Self>,
        tool: &str,
        args: &Value,
        over: Option<Arc<dyn Backend>>,
    ) -> Result<String, String> {
        let w = req_i64(args, "window")?;
        let pid = as_text(
            &self
                .blocking(move |d| match over {
                    Some(b) => b.win(w),
                    None => d.b.win(w),
                })
                .await?
                .ok_or_else(|| format!("no window {w}"))?["pid"],
        );
        let r = if tool == "ui_tree" {
            let depth = opt_i64(args, "depth")?.unwrap_or(12).to_string();
            let f = if truthy(&args["filter"]) { as_text(&args["filter"]) } else { String::new() };
            a11y(&["tree", &pid, &depth, &f]).await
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
        Ok(r.to_string())
    }
}
/// Recent mako notifications: what is showing, then the history.
async fn notifications(args: &Value) -> Value {
    let limit = match args.get("limit").map_or(Ok(20), int) {
        Ok(l) => l.max(0) as usize,
        Err(e) => return text(&e, true),
    };
    let mut out = vec![];
    for (label, cmd) in [("showing", "list"), ("earlier", "history")] {
        let r = tokio::task::spawn_blocking(move || backend::exec(&["makoctl", cmd, "-j"], &[], None, 20.0))
            .await
            .expect("makoctl");
        let (raw, err) = match r {
            Ok(o) => (o.text(), o.err()),
            Err(e) => (String::new(), e),
        };
        let Some(rows) = backend::mako_rows(&raw) else {
            return text(if err.trim().is_empty() { "Could not read mako." } else { err.trim() }, true);
        };
        // niri's own "Screenshot captured" notices, mostly from seimei's window shots, are noise.
        let rows = rows.into_iter().filter(|n| !(n["app_name"] == "niri" && n["summary"] == "Screenshot captured"));
        for n in rows.take(limit) {
            let app = if truthy(&n["app_name"]) { as_text(&n["app_name"]) } else { "?".into() };
            let summary = n.get("summary").map_or(String::new(), as_text);
            let body =
                if truthy(&n["body"]) { format!(" | {}", chars(&as_text(&n["body"]), 300)) } else { String::new() };
            out.push(format!("[{label}] {app}: {summary}{body}"));
        }
    }
    out.truncate(limit * 2);
    if out.is_empty() { text("No notifications.", false) } else { text(&out.join("\n"), false) }
}
async fn a11y(args: &[&str]) -> Value {
    let mut a: Vec<String> =
        vec!["/usr/bin/python3".into(), "-I".into(), "-W".into(), "ignore".into(), "-c".into(), HELPER.into()];
    a.extend(args.iter().map(|s| s.to_string()));
    let r = tokio::task::spawn_blocking(move || {
        let r: Vec<&str> = a.iter().map(String::as_str).collect();
        backend::exec(&r, &[], None, 30.0)
    })
    .await
    .expect("a11y");
    let (code, out, err) = match r {
        Ok(o) => (o.code, o.text(), o.err()),
        Err(e) => (124, String::new(), e),
    };
    serde_json::from_str(&out).unwrap_or_else(|_| {
        let m = if err.is_empty() { out } else { err };
        json!({"error": if m.trim().is_empty() { format!("exit {code}") } else { chars(&m, 500) }})
    })
}
