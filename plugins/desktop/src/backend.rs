//! Shared desktop backend contract and helpers: windows, workspaces, outputs, shots, events, input and session lookup.
pub use seimei_core::plugins::ipc::{Output as Out, exec, run_sync as run};
use seimei_core::util::as_text;
use serde_json::{Map, Value, json};
use std::collections::{HashMap, HashSet};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;
use zbus::blocking::Connection;
use zbus::blocking::connection::Builder;
use zbus::zvariant::{OwnedValue, Value as ZVal};
const LOCKERS: [&str; 8] = ["swaylock", "hyprlock", "gtklock", "waylock", "i3lock", "xsecurelock", "slock", "physlock"];
pub const NAMES: [&str; 5] = ["niri", "sway", "hyprland", "kde", "gnome"];
#[rustfmt::skip] #[derive(Clone, Debug)] pub struct Ctx { pub run: PathBuf, pub proc: PathBuf, pub home: PathBuf }
#[rustfmt::skip]
impl Ctx {
    pub fn system() -> Ctx { let uid = unsafe { libc::getuid() }; let run = std::env::var("XDG_RUNTIME_DIR").ok().filter(|r| !r.is_empty()); Ctx { run: run.map_or_else(|| format!("/run/user/{uid}").into(), PathBuf::from), proc: "/proc".into(), home: seimei_core::paths::home() } }
    pub fn ancestors(&self, pid: i64) -> Vec<i64> {
        let (mut out, mut pid) = (vec![], pid);
        for _ in 0..32 { out.push(pid); match std::fs::read_to_string(self.proc.join(pid.to_string()).join("stat")).ok().and_then(|s| s.rsplit_once(')').and_then(|(_, r)| r.split_whitespace().nth(1)?.parse().ok())) { Some(p) if p > 1 => pid = p, _ => break } } out
    }
}
pub type Env = Vec<(String, String)>;
pub type Ours = HashSet<i64>;
pub type Emit<'a> = &'a mut dyn FnMut(&str, Value);
#[rustfmt::skip] pub struct Meta { pub name: &'static str, pub label: &'static str, pub cli: &'static str, pub restarts: &'static str, pub ends: &'static str, pub action_cmd: &'static str }
#[rustfmt::skip]
pub trait Backend: Send + Sync {
    fn meta(&self) -> &'static Meta;
    fn ctx(&self) -> &Ctx;
    fn env(&self) -> Result<Env, String> { Err(format!("no desktop session ({} is not running)", self.meta().label)) }
    fn up(&self) -> bool { self.env().is_ok() }
    fn session(&self) -> Option<String> { None }
    fn locked(&self) -> bool { running(self.ctx(), |comm| LOCKERS.contains(&comm)) }
    fn windows(&self) -> Result<Vec<Value>, String>;
    fn workspaces(&self) -> Result<Vec<Value>, String>;
    fn outputs(&self) -> Result<Vec<(String, Value)>, String>;
    fn focused_id(&self) -> Option<i64> { self.windows().ok()?.iter().find(|w| w["is_focused"] == true).and_then(|w| w["id"].as_i64()) }
    fn window(&self, wid: i64) -> Result<Option<Value>, String> { Ok(self.windows()?.into_iter().find(|w| w["id"].as_i64() == Some(wid))) }
    fn layouts(&self) -> Result<Option<Value>, String> { Ok(None) }
    fn query(&self, what: &str) -> Result<String, String>;
    fn query_model(&self, what: &str, spaces: &str, queries: &[&str]) -> Result<String, String> where Self: Sized { Ok(model(self, what, spaces)?.ok_or_else(|| one_of(queries))?.to_string()) }
    fn action(&self, args: &[String]) -> Result<String, String>;
    fn action_hit(&self, args: &[String], ours: &Ours) -> Option<String> { if args.first()? != "close" { return None; } self.close_hit(args.get(1).and_then(|n| n.parse().ok()), ours) }
    fn close_hit(&self, wid: Option<i64>, ours: &Ours) -> Option<String> {
        let wid = wid.or_else(|| self.focused_id());
        if wid.is_some_and(|w| ours.contains(&w)) { return None; }
        match wid.and_then(|w| self.window(w).ok().flatten()) { Some(w) => Some(format!("close {} \"{}\"", as_text(&w["app_id"]), as_text(&w["title"]))), None => Some("close a window".into()) }
    }
    fn focus(&self, wid: i64) -> Result<(), String>;
    fn move_to_workspace(&self, wid: i64, workspace: &str) -> Result<(), String>;
    fn to_named_workspace(&self, wid: i64, name: &str) -> Result<(), String> { self.move_to_workspace(wid, name) }
    fn switch_layout(&self, _idx: i64) -> Result<(), String> { Ok(()) }
    fn spawn_sh(&self, script: &str) -> Result<(), String> { let mut c = Command::new("sh"); c.args(["-c", script]).envs(self.env()?).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()); detach(&mut c); let mut child = c.spawn().map_err(|e| format!("sh: {e}"))?; std::thread::spawn(move || child.wait()); Ok(()) }
    fn screen(&self, scale: f64, quality: i64) -> Result<Vec<u8>, String> { let (s, q) = (format!("{scale:.3}"), quality.to_string()); run(&["grim", "-s", &s, "-t", "jpeg", "-q", &q, "-"], &self.env()?, None, 20.0) }
    fn region(&self, geo: &str, scale: f64, kind: &str, quality: i64) -> Result<Vec<u8>, String> { let (s, q) = (format!("{scale:.3}"), quality.to_string()); let mut argv = vec!["grim", "-g", geo, "-s", &s, "-t", kind]; if kind == "jpeg" { argv.extend(["-q", &q]); } argv.push("-"); run(&argv, &self.env()?, None, 20.0) }
    fn window_shot(&self, wid: i64) -> Result<Vec<u8>, String>;
    fn events(&self, emit: Emit) -> Result<(), String>;
}
#[rustfmt::skip] pub fn detach(c: &mut Command) { /* SAFETY: setsid only moves the child into a session of its own; it runs between fork and exec. */ unsafe { std::os::unix::process::CommandExt::pre_exec(c, || { libc::setsid(); Ok(()) }); } }
#[rustfmt::skip] pub fn running(ctx: &Ctx, f: impl Fn(&str) -> bool) -> bool { let Ok(dir) = std::fs::read_dir(&ctx.proc) else { return false }; dir.flatten().any(|p| p.file_name().to_str().is_some_and(digits) && std::fs::read_to_string(p.path().join("comm")).is_ok_and(|c| f(c.trim()))) }
#[rustfmt::skip] pub fn private_file(path: &Path, data: &[u8]) -> Result<(), String> { use std::os::unix::fs::OpenOptionsExt; let mut f = std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(path); f.as_mut().map_err(|e| e.to_string())?.write_all(data).map_err(|e| e.to_string()) }
#[rustfmt::skip]
pub fn start(b: &dyn Backend, command: &str) -> Result<i64, String> {
    let pidfile = std::env::temp_dir().join(format!("seimei-spawn-{}", seimei_core::util::token_urlsafe(6))); private_file(&pidfile, b"")?;
    let started = b.spawn_sh(&format!("echo $$ > {}; exec {command}", pidfile.display())); let mut pid = None;
    if started.is_ok() { for _ in 0..40 { if let Ok(p) = std::fs::read_to_string(&pidfile).unwrap_or_default().trim().parse::<i64>() { pid = Some(p); break; } std::thread::sleep(Duration::from_millis(50)); } }
    let _ = std::fs::remove_file(&pidfile); started?; pid.ok_or_else(|| "the command did not start".into())
}
#[rustfmt::skip]
pub fn mako_rows(raw: &str) -> Option<Vec<Value>> {
    let rows: Value = serde_json::from_str(if raw.is_empty() { "[]" } else { raw }).ok()?;
    Some(match rows { Value::Array(a) => a, Value::Object(o) => o.get("data").and_then(|d| d.as_array()).into_iter().flatten().flat_map(|g| g.as_array().cloned().unwrap_or_default()).collect(), _ => vec![] })
}
#[rustfmt::skip] pub fn geometry(geo: &str) -> Result<(f64, f64, f64, f64), String> { let nums: Vec<f64> = geo.split([',', ' ', 'x']).filter_map(|n| n.trim().parse().ok()).collect(); match nums[..] { [x, y, w, h] => Ok((x, y, w, h)), _ => Err(format!("not a geometry: {geo}")) } }
#[rustfmt::skip] pub fn model(b: &dyn Backend, what: &str, spaces: &str) -> Result<Option<Value>, String> { Ok(Some(match what { "windows" => Value::Array(b.windows()?), w if w == spaces => Value::Array(b.workspaces()?), "outputs" => Value::Object(b.outputs()?.into_iter().collect()), _ => return Ok(None) })) }
#[rustfmt::skip] pub fn one_of(queries: &[&str]) -> String { format!("what is one of {}", queries.join(", ")) }
#[rustfmt::skip]
pub fn newest(dir: &Path, prefix: &str, suffix: &str) -> Vec<PathBuf> {
    let mut found: Vec<(std::time::SystemTime, PathBuf)> = std::fs::read_dir(dir).into_iter().flatten().flatten().filter(|e| e.file_name().to_str().is_some_and(|n| n.starts_with(prefix) && n.ends_with(suffix))).filter_map(|e| Some((e.metadata().ok()?.modified().ok()?, e.path()))).collect();
    found.sort_by_key(|f| std::cmp::Reverse(f.0)); found.into_iter().map(|(_, p)| p).collect()
}
#[rustfmt::skip] pub fn listening(path: &Path) -> bool { std::os::unix::net::UnixStream::connect(path).is_ok() }
#[rustfmt::skip] pub fn nested(ctx: &Ctx, sock: &Path) -> bool { let name = sock.file_name().and_then(|n| n.to_str()).unwrap_or(""); let Some(pid) = name.strip_suffix(".sock").and_then(|n| n.rsplit('.').next()).and_then(|p| p.parse::<i64>().ok()) else { return false }; let Some(env) = seimei_core::procfs::environ_in(&ctx.proc, pid) else { return false }; ["WAYLAND_DISPLAY", "DISPLAY", "WLR_BACKENDS"].iter().any(|k| env.get(*k).is_some_and(|v| !v.is_empty())) }
#[rustfmt::skip] pub fn session_socket(ctx: &Ctx, prefix: &str, suffix: &str) -> Option<PathBuf> { let socks: Vec<PathBuf> = newest(&ctx.run, prefix, suffix).into_iter().filter(|p| listening(p)).collect(); socks.iter().find(|p| !nested(ctx, p)).or(socks.first()).cloned() }
#[rustfmt::skip]
pub fn rect_shot(b: &dyn Backend, wid: i64) -> Result<Vec<u8>, String> {
    let w = b.window(wid)?.ok_or_else(|| format!("no window {wid}"))?;
    if !b.workspaces()?.iter().any(|s| s["id"] == w["workspace_id"] && s["is_active"] == true) { return Err(format!("window {wid} is on a workspace that is not shown; {} can only capture what is on screen (focus it first)", b.meta().label)); }
    let n = |k: &str| as_text(&w["rect"][k]); run(&["grim", "-g", &format!("{},{} {}x{}", n("x"), n("y"), n("width"), n("height")), "-t", "png", "-"], &b.env()?, None, 20.0)
}
#[rustfmt::skip] pub fn script_file(script: &str) -> Result<PathBuf, String> { let path = std::env::temp_dir().join(format!("seimei-exec-{}.sh", seimei_core::util::token_urlsafe(6))); std::fs::write(&path, format!("rm -f {}\n{script}\n", path.display())).map_err(|e| e.to_string())?; Ok(path) }
#[rustfmt::skip] pub fn digits(s: &str) -> bool { !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()) }
#[rustfmt::skip] pub fn var(env: &Env, k: &str) -> Option<String> { env.iter().find(|(n, _)| n == k).map(|(_, v)| v.clone()) }
#[rustfmt::skip] pub struct Wayland { pub run: PathBuf }
#[rustfmt::skip]
impl Wayland {
    pub fn new(ctx: &Ctx) -> Wayland { Wayland { run: ctx.run.clone() } }
    pub fn socket(&self, display: &str) -> PathBuf { if display.starts_with('/') { display.into() } else { self.run.join(display) } }
    pub fn env(&self, display: &str) -> Env { vec![("WAYLAND_DISPLAY".into(), display.into()), ("XDG_RUNTIME_DIR".into(), self.run.display().to_string())] }
    pub fn reach(&self, desk: &'static str, label: &'static str, pinned: Option<Env>) -> Reach { Reach::new(desk, label, pinned) }
    pub fn display_in(dir: &Path) -> Option<String> { let found: Vec<String> = std::fs::read_dir(dir).into_iter().flatten().flatten().filter_map(|e| e.file_name().to_str().map(String::from)).filter(|n| n.starts_with("wayland-") && !n.ends_with(".lock")).collect(); (found.len() == 1).then(|| found[0].clone()) }
}
#[rustfmt::skip] pub struct Reach { desk: &'static str, label: &'static str, pinned: Option<Env>, found: std::sync::Mutex<Option<Env>> }
#[rustfmt::skip]
impl Reach {
    pub fn new(desk: &'static str, label: &'static str, pinned: Option<Env>) -> Reach { Reach { desk, label, pinned, found: Default::default() } }
    pub fn down(&self) -> String { format!("no desktop session ({} on Wayland is not running)", self.label) }
    pub fn env(&self, ctx: &Ctx) -> Result<Env, String> {
        let wl = Wayland::new(ctx); let alive = |e: &Env| var(e, "WAYLAND_DISPLAY").is_some_and(|d| listening(&wl.socket(&d))); if let Some(e) = &self.pinned { return if alive(e) { Ok(e.clone()) } else { Err(self.down()) }; }
        let mut found = self.found.lock().unwrap(); if !found.as_ref().is_some_and(alive) { *found = desktop_env(ctx, self.desk); } found.clone().ok_or_else(|| self.down())
    }
    pub fn wayland(&self, ctx: &Ctx) -> Result<String, String> { var(&self.env(ctx)?, "WAYLAND_DISPLAY").ok_or_else(|| self.down()) }
    pub fn socket(&self, ctx: &Ctx) -> Result<PathBuf, String> { Ok(Wayland::new(ctx).socket(&self.wayland(ctx)?)) }
    pub fn session(&self, ctx: &Ctx, prefix: &str) -> Option<String> { Some(format!("{prefix}/{}", self.wayland(ctx).ok()?)) }
}
#[rustfmt::skip]
fn desktop_env(ctx: &Ctx, desk: &str) -> Option<Env> {
    const KEYS: [&str; 6] = ["WAYLAND_DISPLAY", "DBUS_SESSION_BUS_ADDRESS", "DISPLAY", "XDG_CURRENT_DESKTOP", "XDG_SESSION_TYPE", "XAUTHORITY"];
    let wl = Wayland::new(ctx);
    let pick = |vars: &dyn Fn(&str) -> Option<String>| -> Option<Env> { if !vars("XDG_CURRENT_DESKTOP")?.to_uppercase().split(':').any(|d| d == desk) { return None; } let display = vars("WAYLAND_DISPLAY")?; if !listening(&wl.socket(&display)) { return None; } Some(KEYS.iter().filter_map(|k| Some((k.to_string(), vars(k)?))).collect()) };
    if let Some(e) = pick(&|k| std::env::var(k).ok().filter(|v| !v.is_empty())) { return Some(e); }
    for pid in seimei_core::procfs::pids_in(&ctx.proc) { let Some(vars) = seimei_core::procfs::environ_in(&ctx.proc, pid) else { continue }; if let Some(e) = pick(&|k| vars.get(k).filter(|v| !v.is_empty()).cloned()) { return Some(e); } }
    None
}
#[rustfmt::skip]
pub fn encode(img: image::DynamicImage, scale: f64, kind: &str, quality: i64) -> Result<Vec<u8>, String> {
    let img = if (scale - 1.0).abs() > 1e-3 { let (w, h) = ((img.width() as f64 * scale).round().max(1.0), (img.height() as f64 * scale).round().max(1.0)); img.resize_exact(w as u32, h as u32, image::imageops::FilterType::Triangle) } else { img };
    let mut out = std::io::Cursor::new(vec![]); if kind == "jpeg" { let enc = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, quality.clamp(1, 100) as u8); img.to_rgb8().write_with_encoder(enc).map_err(|e| e.to_string())?; } else { img.write_to(&mut out, image::ImageFormat::Png).map_err(|e| e.to_string())?; } Ok(out.into_inner())
}
#[rustfmt::skip] pub fn window(id: Value, app: impl Into<Value>, title: impl Into<Value>, pid: Value, ws: Value) -> Value { json!({"id": id, "app_id": app.into(), "title": title.into(), "pid": pid, "workspace_id": ws, "is_focused": false, "is_urgent": false, "is_floating": false, "pos": []}) }
#[rustfmt::skip] pub fn output(x: impl Into<Value>, y: impl Into<Value>, w: impl Into<Value>, h: impl Into<Value>, scale: impl Into<Value>) -> Value { json!({"x": x.into(), "y": y.into(), "width": w.into(), "height": h.into(), "scale": scale.into()}) }
#[rustfmt::skip] pub fn emit_diff(emit: Emit, wins: &mut Vec<Value>, now: Vec<Value>) { if now != *wins { *wins = now; emit("windows", Value::Array(wins.clone())); } }
#[rustfmt::skip] pub fn poll_windows(b: &dyn Backend, emit: Emit, interval: Duration) -> Result<(), String> { let mut wins = b.windows()?; emit("up", Value::Null); emit("windows", Value::Array(wins.clone())); loop { std::thread::sleep(interval); emit_diff(emit, &mut wins, b.windows()?); } }
#[rustfmt::skip] pub fn hit_exec(args: &[String]) -> Option<String> { Some(format!("run {} on your desktop", args.join(" "))) }
#[rustfmt::skip] pub fn hit_exit(what: &str) -> Option<String> { Some(format!("{what} (ends the desktop session)")) }
#[rustfmt::skip]
pub fn make(name: &str, ctx: Ctx) -> Result<Box<dyn Backend>, String> {
    Ok(match name { "niri" => Box::new(super::niri::Niri::new(ctx)), "sway" => Box::new(super::sway::Sway::new(ctx)), "hyprland" => Box::new(super::hyprland::Hyprland::new(ctx)), "kde" => Box::new(super::kde::Kde::new(ctx)), "gnome" => Box::new(super::gnome::Gnome::new(ctx)), _ => return Err(format!("[plugins.desktop] backend is one of {}", NAMES.join(", "))) })
}
#[rustfmt::skip]
pub fn detect(ctx: &Ctx, env: &dyn Fn(&str) -> String) -> Option<&'static str> {
    let desk = env("XDG_CURRENT_DESKTOP").to_lowercase();
    if !env("NIRI_SOCKET").is_empty() || !newest(&ctx.run, "niri.", ".sock").is_empty() || desk == "niri" { return Some("niri"); }
    if !env("SWAYSOCK").is_empty() || !newest(&ctx.run, "sway-ipc.", ".sock").is_empty() || desk == "sway" { return Some("sway"); }
    let hypr = std::fs::read_dir(ctx.run.join("hypr")).into_iter().flatten().flatten().any(|d| d.path().join(".socket.sock").exists());
    if !env("HYPRLAND_INSTANCE_SIGNATURE").is_empty() || hypr || desk == "hyprland" { return Some("hyprland"); }
    let wayland = env("XDG_SESSION_TYPE") == "wayland" || !env("WAYLAND_DISPLAY").is_empty();
    if wayland && desk.contains("kde") { return Some("kde"); } if wayland && desk.contains("gnome") { return Some("gnome"); } None
}
#[rustfmt::skip] pub fn dbus_session(env: &Env, run: &Path) -> Result<Connection, String> { let addr = var(env, "DBUS_SESSION_BUS_ADDRESS").unwrap_or_else(|| format!("unix:path={}", run.join("bus").display())); Builder::address(addr.as_str()).map_err(|e| format!("the session bus: {e}"))?.build().map_err(|e| format!("the session bus: {e}")) }
#[rustfmt::skip]
pub fn dict_to_json(dict: HashMap<String, OwnedValue>) -> Value {
    let mut map = Map::new();
    for (k, v) in dict { let jv = match ZVal::from(v) { ZVal::U8(n) => json!(n), ZVal::Bool(b) => json!(b), ZVal::I16(n) => json!(n), ZVal::U16(n) => json!(n), ZVal::I32(n) => json!(n), ZVal::U32(n) => json!(n), ZVal::I64(n) => json!(n), ZVal::U64(n) => json!(n), ZVal::F64(n) => json!(n), ZVal::Str(s) => json!(s.as_str()), _ => continue }; map.insert(k, jv); }
    Value::Object(map)
}
#[macro_export]
macro_rules! impl_backend {
    ($this:ident, meta: $meta:expr, ctx: $ctx:expr, env: $env:expr, session: $session:expr $(, query: |$what:ident| $query:expr)? $(,)?) => {
        fn meta(&self) -> &'static $crate::backend::Meta { &$meta } fn ctx(&self) -> &$crate::backend::Ctx { let $this = self; $ctx }
        fn env(&self) -> Result<$crate::backend::Env, String> { let $this = self; $env } fn session(&self) -> Option<String> { let $this = self; $session }
        $(fn query(&self, $what: &str) -> Result<String, String> { let $this = self; $query })?
    };
}
