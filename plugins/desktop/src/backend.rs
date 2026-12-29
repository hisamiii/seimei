pub use seimei_core::plugins::ipc::{exec, run_sync as run};
use seimei_core::util::as_text;
use serde_json::{Value, json};
use std::collections::HashSet;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;
use zbus::blocking::Connection;
use zbus::blocking::connection::Builder;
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
        let uid = seimei_core::sys::uid();
        let r = std::env::var("XDG_RUNTIME_DIR").ok().filter(|r| !r.is_empty());
        Ctx {
            run: r.map_or_else(|| format!("/run/user/{uid}").into(), PathBuf::from),
            proc: "/proc".into(),
            home: seimei_core::paths::home(),
        }
    }
    pub fn ancestors(&self, pid: i64) -> Vec<i64> {
        let (mut o, mut p) = (vec![], pid);
        for _ in 0..32 {
            o.push(p);
            match seimei_core::procfs::stat_in(&self.proc, p).map(|s| s.ppid) {
                Some(x) if x > 1 => p = x,
                _ => break,
            }
        }
        o
    }
}
pub type Env = Vec<(String, String)>;
pub type Ours = HashSet<i64>;
pub type Emit<'a> = &'a mut dyn FnMut(&str, Value);
pub struct Meta {
    pub n: &'static str,
    pub l: &'static str,
    pub cli: &'static str,
    pub rs: &'static str,
    pub ends: &'static str,
    pub cmd: &'static str,
}
pub struct Base {
    pub c: Ctx,
    pub m: &'static Meta,
}
impl Base {
    pub fn new(c: Ctx, m: &'static Meta, _d: Option<&'static str>) -> Base {
        Base { c, m }
    }
}
pub trait Backend: Send + Sync {
    fn base(&self) -> &Base;
    fn meta(&self) -> &'static Meta {
        self.base().m
    }
    fn ctx(&self) -> &Ctx {
        &self.base().c
    }
    fn data(&self, what: &str) -> Result<Value, String>;
    fn input(&self, ops: &[super::vinput::Op]) -> Result<(), String> {
        let env = self.env()?;
        let wl = var(&env, "WAYLAND_DISPLAY").ok_or("no Wayland display")?;
        super::vinput::run(&wl_socket(&self.ctx().run, &wl), ops)
    }
    fn query(&self, what: &str) -> Result<String, String>;
    fn act(&self, args: &[String]) -> Result<String, String>;
    fn hit(&self, args: &[String], ours: &Ours) -> Option<String> {
        if args.first()? != "close" {
            return None;
        }
        self.close_hit(args.get(1).and_then(|n| n.parse().ok()), ours)
    }
    fn ctl(&self, op: &str, _wid: i64, _arg: &str) -> Result<(), String> {
        Err(format!("{op} is not supported"))
    }
    fn shot(&self, wid: i64) -> Result<Vec<u8>, String> {
        rect_shot(self, wid)
    }
    fn env(&self) -> Result<Env, String> {
        Err(format!("no desktop session ({} is not running)", self.base().m.l))
    }
    fn up(&self) -> bool {
        self.env().is_ok() && self.wins().is_ok()
    }
    fn session(&self) -> Option<String> {
        None
    }
    fn locked(&self) -> bool {
        running(&self.base().c, |c| LOCKERS.contains(&c))
    }
    fn wins(&self) -> Result<Vec<Value>, String> {
        Ok(match self.data("windows")? {
            Value::Array(a) => a,
            _ => vec![],
        })
    }
    fn spaces(&self) -> Result<Vec<Value>, String> {
        Ok(match self.data("workspaces")? {
            Value::Array(a) => a,
            _ => vec![],
        })
    }
    fn outs(&self) -> Result<Vec<(String, Value)>, String> {
        Ok(match self.data("outputs")? {
            Value::Object(m) => m.into_iter().collect(),
            _ => vec![],
        })
    }
    fn layouts(&self) -> Result<Option<Value>, String> {
        Ok(Some(self.data("layouts")?).filter(|v| !v.is_null()))
    }
    fn fid(&self) -> Option<i64> {
        self.wins().ok()?.iter().find(|w| w["is_focused"] == true).and_then(|w| w["id"].as_i64())
    }
    fn win(&self, wid: i64) -> Result<Option<Value>, String> {
        Ok(self.wins()?.into_iter().find(|w| w["id"].as_i64() == Some(wid)))
    }
    fn close_hit(&self, wid: Option<i64>, ours: &Ours) -> Option<String> {
        let wid = wid.or_else(|| self.fid());
        if wid.is_some_and(|w| ours.contains(&w)) {
            return None;
        }
        match wid.and_then(|w| self.win(w).ok().flatten()) {
            Some(w) => Some(format!("close {} \"{}\"", as_text(&w["app_id"]), as_text(&w["title"]))),
            None => Some("close a window".into()),
        }
    }
    fn qm(&self, what: &str, spaces: &str, qs: &[&str]) -> Result<String, String> {
        let v = match what {
            "windows" => Value::Array(self.wins()?),
            w if w == spaces => Value::Array(self.spaces()?),
            "outputs" => Value::Object(self.outs()?.into_iter().collect()),
            _ => return Err(one_of(qs)),
        };
        Ok(v.to_string())
    }
    fn spawn_sh(&self, script: &str) -> Result<(), String> {
        let mut c = Command::new("sh");
        c.args(["-c", script]).envs(self.env()?).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
        detach(&mut c);
        let mut ch = c.spawn().map_err(|e| format!("sh: {e}"))?;
        std::thread::spawn(move || ch.wait());
        Ok(())
    }
    fn screen(&self, s: f64, q: i64) -> Result<Vec<u8>, String> {
        run(&["grim", "-s", &format!("{s:.3}"), "-t", "jpeg", "-q", &q.to_string(), "-"], &self.env()?, None, 20.0)
    }
    fn region(&self, g: &str, s: f64, k: &str, q: i64) -> Result<Vec<u8>, String> {
        let (s, q) = (format!("{s:.3}"), q.to_string());
        let mut a = vec!["grim", "-g", g, "-s", &s, "-t", k];
        if k == "jpeg" {
            a.extend(["-q", &q]);
        }
        a.push("-");
        run(&a, &self.env()?, None, 20.0)
    }
    fn events(&self, emit: Emit<'_>) -> Result<(), String> {
        poll_windows(self, emit, Duration::from_secs(1))
    }
}
pub fn private_file(path: &Path, data: &[u8]) -> Result<(), String> {
    use std::os::unix::fs::OpenOptionsExt;
    let mut f = std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(path);
    f.as_mut().map_err(|e| e.to_string())?.write_all(data).map_err(|e| e.to_string())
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
pub fn emit_diff(emit: Emit<'_>, wins: &mut Vec<Value>, now: Vec<Value>) {
    if now != *wins {
        *wins = now;
        emit("windows", Value::Array(wins.clone()));
    }
}
pub fn poll_windows<B: Backend + ?Sized>(b: &B, emit: Emit<'_>, interval: Duration) -> Result<(), String> {
    let mut wins = b.wins()?;
    emit("up", Value::Null);
    emit("windows", Value::Array(wins.clone()));
    loop {
        std::thread::sleep(interval);
        emit_diff(emit, &mut wins, b.wins()?);
    }
}
pub fn detach(c: &mut Command) {
    seimei_core::sys::detach_command(c);
}
pub fn running(ctx: &Ctx, f: impl Fn(&str) -> bool) -> bool {
    let Ok(d) = std::fs::read_dir(&ctx.proc) else { return false };
    d.flatten().any(|p| {
        p.file_name().to_str().is_some_and(digits)
            && std::fs::read_to_string(p.path().join("comm")).is_ok_and(|c| f(c.trim()))
    })
}
pub fn start(b: &dyn Backend, cmd: &str) -> Result<i64, String> {
    let mut c = Command::new("sh");
    c.args(["-c", &format!("echo $$; exec {cmd}")])
        .envs(b.env()?)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    detach(&mut c);
    let mut ch = c.spawn().map_err(|e| format!("sh: {e}"))?;
    let mut s = String::new();
    std::io::BufRead::read_line(&mut std::io::BufReader::new(ch.stdout.take().ok_or("sh stdout")?), &mut s)
        .map_err(|e| e.to_string())?;
    std::thread::spawn(move || {
        let _ = ch.wait();
    });
    s.trim().parse().map_err(|_| "the command did not start".into())
}
pub fn geometry(g: &str) -> Result<(f64, f64, f64, f64), String> {
    let n: Vec<f64> = g.split([',', ' ', 'x']).filter_map(|n| n.trim().parse().ok()).collect();
    match n[..] {
        [x, y, w, h] => Ok((x, y, w, h)),
        _ => Err(format!("not a geometry: {g}")),
    }
}
pub fn one_of(q: &[&str]) -> String {
    format!("what is one of {}", q.join(", "))
}
pub fn newest(dir: &Path, pre: &str, suf: &str) -> Vec<PathBuf> {
    let mut f: Vec<(std::time::SystemTime, PathBuf)> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.file_name().to_str().is_some_and(|n| n.starts_with(pre) && n.ends_with(suf)))
        .filter_map(|e| Some((e.metadata().ok()?.modified().ok()?, e.path())))
        .collect();
    f.sort_by_key(|x| std::cmp::Reverse(x.0));
    f.into_iter().map(|(_, p)| p).collect()
}
pub fn listening(p: &Path) -> bool {
    std::os::unix::net::UnixStream::connect(p).is_ok()
}
pub fn nested(ctx: &Ctx, sock: &Path) -> bool {
    let n = sock.file_name().and_then(|n| n.to_str()).unwrap_or("");
    let pid = n.strip_suffix(".sock").and_then(|n| n.rsplit('.').next()).and_then(|p| p.parse::<i64>().ok());
    let Some(e) = pid.and_then(|p| seimei_core::procfs::environ_in(&ctx.proc, p)) else { return false };
    ["WAYLAND_DISPLAY", "DISPLAY", "WLR_BACKENDS"].iter().any(|k| e.get(*k).is_some_and(|v| !v.is_empty()))
}
pub fn session_socket(ctx: &Ctx, pre: &str, suf: &str) -> Option<PathBuf> {
    let s: Vec<PathBuf> = newest(&ctx.run, pre, suf).into_iter().filter(|p| listening(p)).collect();
    s.iter().find(|p| !nested(ctx, p)).or(s.first()).cloned()
}
pub fn rect_shot<B: Backend + ?Sized>(b: &B, wid: i64) -> Result<Vec<u8>, String> {
    let w = b.win(wid)?.ok_or_else(|| format!("no window {wid}"))?;
    if !b.spaces()?.iter().any(|s| s["id"] == w["workspace_id"] && s["is_active"] == true) {
        return Err(format!(
            "window {wid} is on a workspace that is not shown; {} can only capture what is on screen (focus it first)",
            b.base().m.l
        ));
    }
    let n = |k: &str| as_text(&w["rect"][k]);
    run(
        &["grim", "-g", &format!("{},{} {}x{}", n("x"), n("y"), n("width"), n("height")), "-t", "png", "-"],
        &b.env()?,
        None,
        20.0,
    )
}
pub fn script_file(s: &str) -> Result<PathBuf, String> {
    let p = std::env::temp_dir().join(format!("seimei-exec-{}.sh", seimei_core::util::token_urlsafe(6)));
    std::fs::write(&p, format!("rm -f {}\n{s}\n", p.display())).map_err(|e| e.to_string())?;
    Ok(p)
}
pub fn digits(s: &str) -> bool {
    !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit())
}
pub fn var(env: &Env, k: &str) -> Option<String> {
    env.iter().find(|(n, _)| n == k).map(|(_, v)| v.clone())
}
pub fn wl_socket(run: &Path, d: &str) -> PathBuf {
    if d.starts_with('/') { d.into() } else { run.join(d) }
}
pub fn display_in(dir: &Path) -> Option<String> {
    let f: Vec<String> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| e.file_name().to_str().map(String::from))
        .filter(|n| n.starts_with("wayland-") && !n.ends_with(".lock"))
        .collect();
    (f.len() == 1).then(|| f[0].clone())
}
pub fn encode(img: image::DynamicImage, s: f64, k: &str, q: i64) -> Result<Vec<u8>, String> {
    let img = if (s - 1.0).abs() > 1e-3 {
        let (w, h) = ((img.width() as f64 * s).round().max(1.0), (img.height() as f64 * s).round().max(1.0));
        img.resize_exact(w as u32, h as u32, image::imageops::FilterType::Triangle)
    } else {
        img
    };
    let mut o = std::io::Cursor::new(vec![]);
    if k == "jpeg" {
        let e = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut o, q.clamp(1, 100) as u8);
        img.to_rgb8().write_with_encoder(e).map_err(|e| e.to_string())?;
    } else {
        img.write_to(&mut o, image::ImageFormat::Png).map_err(|e| e.to_string())?;
    }
    Ok(o.into_inner())
}
pub fn window(id: Value, app: impl Into<Value>, title: impl Into<Value>, pid: Value, ws: Value) -> Value {
    json!({"id": id, "app_id": app.into(), "title": title.into(), "pid": pid, "workspace_id": ws, "is_focused": false, "is_urgent": false, "is_floating": false, "pos": []})
}
pub fn output(
    x: impl Into<Value>,
    y: impl Into<Value>,
    w: impl Into<Value>,
    h: impl Into<Value>,
    s: impl Into<Value>,
) -> Value {
    json!({"x": x.into(), "y": y.into(), "width": w.into(), "height": h.into(), "scale": s.into()})
}
pub fn hit_exec(a: &[String]) -> Option<String> {
    Some(format!("run {} on your desktop", a.join(" ")))
}
pub fn hit_exit(w: &str) -> Option<String> {
    Some(format!("{w} (ends the desktop session)"))
}
pub fn make(n: &str, c: Ctx) -> Result<Box<dyn Backend>, String> {
    Ok(match n {
        "niri" => Box::new(super::niri::Niri::new(c)),
        "sway" => Box::new(super::sway::Sway::new(c)),
        "hyprland" => Box::new(super::hyprland::Hyprland::new(c)),
        "kde" => Box::new(super::kde::Kde::new(c)),
        "gnome" => Box::new(super::gnome::Gnome::new(c)),
        _ => return Err(format!("[plugins.desktop] backend is one of {}", NAMES.join(", "))),
    })
}
pub fn detect(ctx: &Ctx, env: &dyn Fn(&str) -> String) -> Option<&'static str> {
    let d = env("XDG_CURRENT_DESKTOP").to_lowercase();
    if !env("NIRI_SOCKET").is_empty() || !newest(&ctx.run, "niri.", ".sock").is_empty() || d == "niri" {
        return Some("niri");
    }
    if !env("SWAYSOCK").is_empty() || !newest(&ctx.run, "sway-ipc.", ".sock").is_empty() || d == "sway" {
        return Some("sway");
    }
    let hy = std::fs::read_dir(ctx.run.join("hypr"))
        .into_iter()
        .flatten()
        .flatten()
        .any(|x| x.path().join(".socket.sock").exists());
    if !env("HYPRLAND_INSTANCE_SIGNATURE").is_empty() || hy || d == "hyprland" {
        return Some("hyprland");
    }
    let wl = env("XDG_SESSION_TYPE") == "wayland" || !env("WAYLAND_DISPLAY").is_empty();
    if wl && d.contains("kde") {
        return Some("kde");
    }
    if wl && d.contains("gnome") {
        return Some("gnome");
    }
    None
}
pub fn dbus_session(env: &Env, run: &Path) -> Result<Connection, String> {
    let a = var(env, "DBUS_SESSION_BUS_ADDRESS").unwrap_or_else(|| format!("unix:path={}", run.join("bus").display()));
    Builder::address(a.as_str())
        .map_err(|e| format!("the session bus: {e}"))?
        .build()
        .map_err(|e| format!("the session bus: {e}"))
}
