//! What the desktop plugin needs from a window manager, one implementation per WM, and what they share.
//! Windows and workspaces are plain JSON objects, the same for every backend:
//! window {id, app_id, title, pid, workspace_id, is_focused, is_urgent, is_floating, pos}; workspace {id, idx, name, output, is_active, active_window_id}.
//! Outputs: name to {x, y, width, height, scale}, in logical pixels. Layouts: {names, current_idx}, or None when the backend cannot switch layouts.
pub use seimei_core::plugins::ipc::{Output as Out, exec, run_sync as run};
use serde_json::{Value, json};
use std::collections::HashSet;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;
const LOCKERS: [&str; 8] = ["swaylock", "hyprlock", "gtklock", "waylock", "i3lock", "xsecurelock", "slock", "physlock"];
pub const NAMES: [&str; 5] = ["niri", "sway", "hyprland", "kde", "gnome"];
#[derive(Clone, Debug)]
pub struct Ctx {
    pub run: PathBuf,
    pub proc: PathBuf,
    pub home: PathBuf,
}
impl Ctx {
    pub fn system() -> Ctx {
        let uid = unsafe { libc::getuid() };
        let run = std::env::var("XDG_RUNTIME_DIR").ok().filter(|r| !r.is_empty());
        Ctx {
            run: run.map_or_else(|| PathBuf::from(format!("/run/user/{uid}")), PathBuf::from),
            proc: "/proc".into(),
            home: seimei_core::paths::home(),
        }
    }
    pub fn ancestors(&self, pid: i64) -> Vec<i64> {
        let mut out = vec![];
        let mut pid = pid;
        for _ in 0..32 {
            out.push(pid);
            match std::fs::read_to_string(self.proc.join(pid.to_string()).join("stat"))
                .ok()
                .and_then(|s| s.rsplit_once(')').and_then(|(_, r)| r.split_whitespace().nth(1)?.parse().ok()))
            {
                Some(p) if p > 1 => pid = p,
                _ => break,
            }
        }
        out
    }
}
pub type Env = Vec<(String, String)>;
pub type Ours = HashSet<i64>;
pub type Emit<'a> = &'a mut dyn FnMut(&str, Value);
pub struct Meta {
    pub name: &'static str,
    pub label: &'static str,
    pub cli: &'static str,
    pub restarts: &'static str,
    pub ends: &'static str,
    pub action_cmd: &'static str,
}
pub trait Backend: Send + Sync {
    fn meta(&self) -> &'static Meta;
    fn ctx(&self) -> &Ctx;
    fn env(&self) -> Result<Env, String> {
        Err(format!("no desktop session ({} is not running)", self.meta().label))
    }
    fn up(&self) -> bool {
        self.env().is_ok()
    }
    fn session(&self) -> Option<String> {
        None
    }
    fn locked(&self) -> bool {
        running(self.ctx(), |comm| LOCKERS.contains(&comm))
    }
    fn windows(&self) -> Result<Vec<Value>, String>;
    fn workspaces(&self) -> Result<Vec<Value>, String>;
    fn outputs(&self) -> Result<Vec<(String, Value)>, String>;
    fn focused_id(&self) -> Option<i64> {
        self.windows().ok()?.iter().find(|w| w["is_focused"] == true).and_then(|w| w["id"].as_i64())
    }
    fn window(&self, wid: i64) -> Result<Option<Value>, String> {
        Ok(self.windows()?.into_iter().find(|w| w["id"].as_i64() == Some(wid)))
    }
    fn layouts(&self) -> Result<Option<Value>, String> {
        Ok(None)
    }
    fn query(&self, what: &str) -> Result<String, String>;
    fn query_model(&self, what: &str, spaces: &str, queries: &[&str]) -> Result<String, String>
    where
        Self: Sized,
    {
        Ok(model(self, what, spaces)?.ok_or_else(|| one_of(queries))?.to_string())
    }
    fn action(&self, args: &[String]) -> Result<String, String>;
    fn action_hit(&self, args: &[String], ours: &Ours) -> Option<String> {
        if args.first()? != "close" {
            return None;
        }
        self.close_hit(args.get(1).and_then(|n| n.parse().ok()), ours)
    }
    fn close_hit(&self, wid: Option<i64>, ours: &Ours) -> Option<String> {
        let wid = wid.or_else(|| self.focused_id());
        if wid.is_some_and(|w| ours.contains(&w)) {
            return None;
        }
        match wid.and_then(|w| self.window(w).ok().flatten()) {
            Some(w) => Some(format!("close {} \"{}\"", super::as_text(&w["app_id"]), super::as_text(&w["title"]))),
            None => Some("close a window".into()),
        }
    }
    fn focus(&self, wid: i64) -> Result<(), String>;
    fn move_to_workspace(&self, wid: i64, workspace: &str) -> Result<(), String>;
    fn to_named_workspace(&self, wid: i64, name: &str) -> Result<(), String> {
        self.move_to_workspace(wid, name)
    }
    fn switch_layout(&self, _idx: i64) -> Result<(), String> {
        Ok(())
    }
    fn spawn_sh(&self, script: &str) -> Result<(), String> {
        let mut c = Command::new("sh");
        c.args(["-c", script]).envs(self.env()?).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
        detach(&mut c);
        let mut child = c.spawn().map_err(|e| format!("sh: {e}"))?;
        std::thread::spawn(move || child.wait());
        Ok(())
    }
    fn screen(&self, scale: f64, quality: i64) -> Result<Vec<u8>, String> {
        let (s, q) = (format!("{scale:.3}"), quality.to_string());
        run(&["grim", "-s", &s, "-t", "jpeg", "-q", &q, "-"], &self.env()?, None, 20.0)
    }
    fn region(&self, geo: &str, scale: f64, kind: &str, quality: i64) -> Result<Vec<u8>, String> {
        let (s, q) = (format!("{scale:.3}"), quality.to_string());
        let mut argv = vec!["grim", "-g", geo, "-s", &s, "-t", kind];
        if kind == "jpeg" {
            argv.extend(["-q", &q]);
        }
        argv.push("-");
        run(&argv, &self.env()?, None, 20.0)
    }
    fn window_shot(&self, wid: i64) -> Result<Vec<u8>, String>;
    fn events(&self, emit: Emit) -> Result<(), String>;
}
pub fn detach(c: &mut Command) {
    // SAFETY: setsid only moves the child into a session of its own; it runs between fork and exec.
    unsafe {
        std::os::unix::process::CommandExt::pre_exec(c, || {
            libc::setsid();
            Ok(())
        });
    }
}
pub fn running(ctx: &Ctx, f: impl Fn(&str) -> bool) -> bool {
    let Ok(dir) = std::fs::read_dir(&ctx.proc) else { return false };
    dir.flatten().any(|p| {
        p.file_name().to_str().is_some_and(digits)
            && std::fs::read_to_string(p.path().join("comm")).is_ok_and(|c| f(c.trim()))
    })
}
pub fn private_file(path: &Path, data: &[u8]) -> Result<(), String> {
    use std::os::unix::fs::OpenOptionsExt;
    let mut f = std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(path);
    f.as_mut().map_err(|e| e.to_string())?.write_all(data).map_err(|e| e.to_string())
}
pub fn start(b: &dyn Backend, command: &str) -> Result<i64, String> {
    let pidfile = std::env::temp_dir().join(format!("seimei-spawn-{}", seimei_core::util::token_urlsafe(6)));
    private_file(&pidfile, b"")?;
    let started = b.spawn_sh(&format!("echo $$ > {}; exec {command}", pidfile.display()));
    let mut pid = None;
    if started.is_ok() {
        for _ in 0..40 {
            if let Ok(p) = std::fs::read_to_string(&pidfile).unwrap_or_default().trim().parse::<i64>() {
                pid = Some(p);
                break;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
    }
    let _ = std::fs::remove_file(&pidfile);
    started?;
    pid.ok_or_else(|| "the command did not start".into())
}
pub fn mako_rows(raw: &str) -> Option<Vec<Value>> {
    let rows: Value = serde_json::from_str(if raw.is_empty() { "[]" } else { raw }).ok()?;
    Some(match rows {
        Value::Array(a) => a,
        Value::Object(o) => o
            .get("data")
            .and_then(|d| d.as_array())
            .into_iter()
            .flatten()
            .flat_map(|g| g.as_array().cloned().unwrap_or_default())
            .collect(),
        _ => vec![],
    })
}
pub fn geometry(geo: &str) -> Result<(f64, f64, f64, f64), String> {
    let nums: Vec<f64> = geo.split([',', ' ', 'x']).filter_map(|n| n.trim().parse().ok()).collect();
    match nums[..] {
        [x, y, w, h] => Ok((x, y, w, h)),
        _ => Err(format!("not a geometry: {geo}")),
    }
}
pub fn model(b: &dyn Backend, what: &str, spaces: &str) -> Result<Option<Value>, String> {
    Ok(Some(match what {
        "windows" => Value::Array(b.windows()?),
        w if w == spaces => Value::Array(b.workspaces()?),
        "outputs" => Value::Object(b.outputs()?.into_iter().collect()),
        _ => return Ok(None),
    }))
}
pub fn one_of(queries: &[&str]) -> String {
    format!("what is one of {}", queries.join(", "))
}
pub fn newest(dir: &Path, prefix: &str, suffix: &str) -> Vec<PathBuf> {
    let mut found: Vec<(std::time::SystemTime, PathBuf)> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.file_name().to_str().is_some_and(|n| n.starts_with(prefix) && n.ends_with(suffix)))
        .filter_map(|e| Some((e.metadata().ok()?.modified().ok()?, e.path())))
        .collect();
    found.sort_by_key(|f| std::cmp::Reverse(f.0));
    found.into_iter().map(|(_, p)| p).collect()
}
pub fn listening(path: &Path) -> bool {
    std::os::unix::net::UnixStream::connect(path).is_ok()
}
pub fn nested(ctx: &Ctx, sock: &Path) -> bool {
    let name = sock.file_name().and_then(|n| n.to_str()).unwrap_or("");
    let Some(pid) = name.strip_suffix(".sock").and_then(|n| n.rsplit('.').next()).and_then(|p| p.parse::<i64>().ok())
    else {
        return false;
    };
    let Some(env) = seimei_core::procfs::environ_in(&ctx.proc, pid) else { return false };
    ["WAYLAND_DISPLAY", "DISPLAY", "WLR_BACKENDS"].iter().any(|k| env.get(*k).is_some_and(|v| !v.is_empty()))
}
pub fn session_socket(ctx: &Ctx, prefix: &str, suffix: &str) -> Option<PathBuf> {
    let socks: Vec<PathBuf> = newest(&ctx.run, prefix, suffix).into_iter().filter(|p| listening(p)).collect();
    socks.iter().find(|p| !nested(ctx, p)).or(socks.first()).cloned()
}
pub fn rect_shot(b: &dyn Backend, wid: i64) -> Result<Vec<u8>, String> {
    let w = b.window(wid)?.ok_or_else(|| format!("no window {wid}"))?;
    if !b.workspaces()?.iter().any(|s| s["id"] == w["workspace_id"] && s["is_active"] == true) {
        return Err(format!(
            "window {wid} is on a workspace that is not shown; {} can only capture what is on screen (focus it first)",
            b.meta().label
        ));
    }
    let n = |k: &str| super::as_text(&w["rect"][k]);
    let geo = format!("{},{} {}x{}", n("x"), n("y"), n("width"), n("height"));
    run(&["grim", "-g", &geo, "-t", "png", "-"], &b.env()?, None, 20.0)
}
pub fn script_file(script: &str) -> Result<PathBuf, String> {
    let path = std::env::temp_dir().join(format!("seimei-exec-{}.sh", seimei_core::util::token_urlsafe(6)));
    std::fs::write(&path, format!("rm -f {}\n{script}\n", path.display())).map_err(|e| e.to_string())?;
    Ok(path)
}
pub fn digits(s: &str) -> bool {
    !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit())
}
pub fn var(env: &Env, k: &str) -> Option<String> {
    env.iter().find(|(n, _)| n == k).map(|(_, v)| v.clone())
}
pub struct Wayland {
    pub run: PathBuf,
}
impl Wayland {
    pub fn new(ctx: &Ctx) -> Wayland {
        Wayland { run: ctx.run.clone() }
    }
    pub fn socket(&self, display: &str) -> PathBuf {
        if display.starts_with('/') { display.into() } else { self.run.join(display) }
    }
    pub fn env(&self, display: &str) -> Env {
        vec![("WAYLAND_DISPLAY".into(), display.into()), ("XDG_RUNTIME_DIR".into(), self.run.display().to_string())]
    }
    pub fn reach(&self, desk: &'static str, label: &'static str, pinned: Option<Env>) -> Reach {
        Reach::new(desk, label, pinned)
    }
    pub fn display_in(dir: &Path) -> Option<String> {
        let found: Vec<String> = std::fs::read_dir(dir)
            .into_iter()
            .flatten()
            .flatten()
            .filter_map(|e| e.file_name().to_str().map(String::from))
            .filter(|n| n.starts_with("wayland-") && !n.ends_with(".lock"))
            .collect();
        (found.len() == 1).then(|| found[0].clone())
    }
}
pub struct Reach {
    desk: &'static str,
    label: &'static str,
    pinned: Option<Env>,
    found: std::sync::Mutex<Option<Env>>,
}
impl Reach {
    pub fn new(desk: &'static str, label: &'static str, pinned: Option<Env>) -> Reach {
        Reach { desk, label, pinned, found: Default::default() }
    }
    pub fn down(&self) -> String {
        format!("no desktop session ({} on Wayland is not running)", self.label)
    }
    pub fn env(&self, ctx: &Ctx) -> Result<Env, String> {
        let wl = Wayland::new(ctx);
        let alive = |e: &Env| var(e, "WAYLAND_DISPLAY").is_some_and(|d| listening(&wl.socket(&d)));
        if let Some(e) = &self.pinned {
            return if alive(e) { Ok(e.clone()) } else { Err(self.down()) };
        }
        let mut found = self.found.lock().unwrap();
        if !found.as_ref().is_some_and(alive) {
            *found = desktop_env(ctx, self.desk);
        }
        found.clone().ok_or_else(|| self.down())
    }
    pub fn wayland(&self, ctx: &Ctx) -> Result<String, String> {
        var(&self.env(ctx)?, "WAYLAND_DISPLAY").ok_or_else(|| self.down())
    }
    pub fn socket(&self, ctx: &Ctx) -> Result<PathBuf, String> {
        Ok(Wayland::new(ctx).socket(&self.wayland(ctx)?))
    }
    pub fn session(&self, ctx: &Ctx, prefix: &str) -> Option<String> {
        Some(format!("{prefix}/{}", self.wayland(ctx).ok()?))
    }
}
fn desktop_env(ctx: &Ctx, desk: &str) -> Option<Env> {
    const KEYS: [&str; 6] = [
        "WAYLAND_DISPLAY",
        "DBUS_SESSION_BUS_ADDRESS",
        "DISPLAY",
        "XDG_CURRENT_DESKTOP",
        "XDG_SESSION_TYPE",
        "XAUTHORITY",
    ];
    let wl = Wayland::new(ctx);
    let pick = |vars: &dyn Fn(&str) -> Option<String>| -> Option<Env> {
        if !vars("XDG_CURRENT_DESKTOP")?.to_uppercase().split(':').any(|d| d == desk) {
            return None;
        }
        let display = vars("WAYLAND_DISPLAY")?;
        if !listening(&wl.socket(&display)) {
            return None;
        }
        Some(KEYS.iter().filter_map(|k| Some((k.to_string(), vars(k)?))).collect())
    };
    if let Some(e) = pick(&|k| std::env::var(k).ok().filter(|v| !v.is_empty())) {
        return Some(e);
    }
    for pid in seimei_core::procfs::pids_in(&ctx.proc) {
        let Some(vars) = seimei_core::procfs::environ_in(&ctx.proc, pid) else { continue };
        let get = |k: &str| vars.get(k).filter(|v| !v.is_empty()).cloned();
        if let Some(e) = pick(&get) {
            return Some(e);
        }
    }
    None
}
pub fn encode(img: image::DynamicImage, scale: f64, kind: &str, quality: i64) -> Result<Vec<u8>, String> {
    let img = if (scale - 1.0).abs() > 1e-3 {
        let (w, h) = ((img.width() as f64 * scale).round().max(1.0), (img.height() as f64 * scale).round().max(1.0));
        img.resize_exact(w as u32, h as u32, image::imageops::FilterType::Triangle)
    } else {
        img
    };
    let mut out = std::io::Cursor::new(vec![]);
    if kind == "jpeg" {
        let enc = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, quality.clamp(1, 100) as u8);
        img.to_rgb8().write_with_encoder(enc).map_err(|e| e.to_string())?;
    } else {
        img.write_to(&mut out, image::ImageFormat::Png).map_err(|e| e.to_string())?;
    }
    Ok(out.into_inner())
}
pub struct Window {
    v: Value,
}
impl Window {
    pub fn new(
        id: impl Into<Value>,
        app_id: impl Into<Value>,
        title: impl Into<Value>,
        pid: impl Into<Value>,
        workspace_id: impl Into<Value>,
    ) -> Window {
        Window {
            v: json!({"id": id.into(), "app_id": app_id.into(), "title": title.into(), "pid": pid.into(),
                "workspace_id": workspace_id.into(), "is_focused": false, "is_urgent": false, "is_floating": false, "pos": []}),
        }
    }
    pub fn set(mut self, k: &str, v: impl Into<Value>) -> Self {
        self.v[k] = v.into();
        self
    }
    pub fn build(self) -> Value {
        self.v
    }
}
pub fn output(
    x: impl Into<Value>,
    y: impl Into<Value>,
    width: impl Into<Value>,
    height: impl Into<Value>,
    scale: impl Into<Value>,
) -> Value {
    json!({"x": x.into(), "y": y.into(), "width": width.into(), "height": height.into(), "scale": scale.into()})
}
pub struct Shot;
impl Shot {
    pub fn encode(img: image::DynamicImage, scale: f64, kind: &str, quality: i64) -> Result<Vec<u8>, String> {
        encode(img, scale, kind, quality)
    }
}
pub fn emit_diff(emit: Emit, wins: &mut Vec<Value>, now: Vec<Value>) {
    if now != *wins {
        *wins = now;
        emit("windows", Value::Array(wins.clone()));
    }
}
pub fn poll_windows(b: &dyn Backend, emit: Emit, interval: Duration) -> Result<(), String> {
    let mut wins = b.windows()?;
    emit("up", Value::Null);
    emit("windows", Value::Array(wins.clone()));
    loop {
        std::thread::sleep(interval);
        emit_diff(emit, &mut wins, b.windows()?);
    }
}
pub fn hit_exec(args: &[String]) -> Option<String> {
    Some(format!("run {} on your desktop", args.join(" ")))
}
pub fn hit_exit(what: &str) -> Option<String> {
    Some(format!("{what} (ends the desktop session)"))
}
pub fn make(name: &str, ctx: Ctx) -> Result<Box<dyn Backend>, String> {
    Ok(match name {
        "niri" => Box::new(super::niri::Niri::new(ctx)),
        "sway" => Box::new(super::sway::Sway::new(ctx)),
        "hyprland" => Box::new(super::hyprland::Hyprland::new(ctx)),
        "kde" => Box::new(super::kde::Kde::new(ctx)),
        "gnome" => Box::new(super::gnome::Gnome::new(ctx)),
        _ => return Err(format!("[plugins.desktop] backend is one of {}", NAMES.join(", "))),
    })
}
pub fn detect(ctx: &Ctx, env: &dyn Fn(&str) -> String) -> Option<&'static str> {
    let desk = env("XDG_CURRENT_DESKTOP").to_lowercase();
    if !env("NIRI_SOCKET").is_empty() || !newest(&ctx.run, "niri.", ".sock").is_empty() || desk == "niri" {
        return Some("niri");
    }
    if !env("SWAYSOCK").is_empty() || !newest(&ctx.run, "sway-ipc.", ".sock").is_empty() || desk == "sway" {
        return Some("sway");
    }
    let hypr = std::fs::read_dir(ctx.run.join("hypr"))
        .into_iter()
        .flatten()
        .flatten()
        .any(|d| d.path().join(".socket.sock").exists());
    if !env("HYPRLAND_INSTANCE_SIGNATURE").is_empty() || hypr || desk == "hyprland" {
        return Some("hyprland");
    }
    let wayland = env("XDG_SESSION_TYPE") == "wayland" || !env("WAYLAND_DISPLAY").is_empty();
    if wayland && desk.contains("kde") {
        return Some("kde");
    }
    if wayland && desk.contains("gnome") {
        return Some("gnome");
    }
    None
}
#[macro_export]
macro_rules! impl_backend {
    (
        $this:ident, meta: $meta:expr, ctx: $ctx:expr, env: $env:expr, session: $session:expr
        $(, query: |$what:ident| $query:expr)?
        $(,)?
    ) => {
        fn meta(&self) -> &'static $crate::backend::Meta {
            &$meta
        }
        fn ctx(&self) -> &$crate::backend::Ctx {
            let $this = self; $ctx
        }
        fn env(&self) -> Result<$crate::backend::Env, String> {
            let $this = self; $env
        }
        fn session(&self) -> Option<String> {
            let $this = self; $session
        }
        $(
            fn query(&self, $what: &str) -> Result<String, String> {
                let $this = self; $query
            }
        )?
    };
}
