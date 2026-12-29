use super::backend::*;
use seimei_core::plugins::ipc;
use seimei_core::util::*;
use serde_json::{Value, json};
use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::net::UnixStream;
use std::time::Duration;
const QS: [&str; 8] =
    ["outputs", "workspaces", "windows", "focused-window", "focused-output", "layers", "keyboard-layouts", "version"];
fn win(mut w: Value) -> Value {
    w["pos"] = w["layout"]["pos_in_scrolling_layout"].clone();
    w
}
pub struct Niri {
    base: Base,
    pinned: Option<std::path::PathBuf>,
}
impl Niri {
    pub fn new(c: Ctx) -> Niri {
        Niri { base: Base::new(c, &META, None), pinned: None }
    }
    pub fn pinned(c: Ctx, socket: std::path::PathBuf) -> Niri {
        Niri { base: Base::new(c, &META, None), pinned: Some(socket) }
    }
    fn sock(&self) -> Option<std::path::PathBuf> {
        match &self.pinned {
            Some(p) => listening(p).then(|| p.clone()),
            None => session_socket(&self.base.c, "niri.", ".sock"),
        }
    }
    fn ipc(&self, req: &str) -> Result<Value, String> {
        let s = self.sock().ok_or("niri is not running")?;
        let r = ipc::request_blocking(&s, &json!(req), Duration::from_secs(5))?;
        if let Some(e) = r.get("Err") {
            return Err(as_text(e));
        }
        let ok = r["Ok"].clone();
        Ok(match ok.get(req) {
            Some(v) if ok.is_object() => v.clone(),
            _ => ok,
        })
    }
    fn act(&self, a: &[&str]) -> Result<String, String> {
        let mut v = vec!["niri", "msg", "action"];
        v.extend(a);
        let r = exec(&v, &self.env()?, None, 10.0)?;
        if r.code != 0 {
            let e = if r.err().is_empty() { r.text() } else { r.err() };
            let e = e.trim();
            return Err(if e.is_empty() { a[0].to_string() } else { e.into() });
        }
        Ok(r.text().trim().into())
    }
    fn save_clipboard(env: &Env) -> Option<(String, Vec<u8>)> {
        let types = exec(&["wl-paste", "--list-types"], env, None, 2.0).ok()?.text();
        let types: Vec<&str> = types.split_whitespace().collect();
        let kind = types.iter().find(|t| t.starts_with("text/plain;charset=utf-8")).or(types.first())?.to_string();
        let data = exec(&["wl-paste", "-n", "-t", &kind], env, None, 3.0).ok()?.stdout;
        (data.len() < 64 << 20).then_some((kind, data))
    }
    fn restore_clipboard(&self, saved: Option<(String, Vec<u8>)>) {
        let r = match saved {
            None => self.act(&["spawn", "--", "wl-copy", "--clear"]),
            Some((kind, data)) => (|| {
                let path = std::env::temp_dir().join(format!("seimei-clip-{}", token_urlsafe(6)));
                private_file(&path, &data)?;
                let p = path.display();
                self.act(&["spawn-sh", "--", &format!("wl-copy -t {} < {p}; rm -f {p}", sh_quote(&kind))])
            })(),
        };
        if r.is_err() {
            eprintln!("seimei: could not restore the clipboard");
        }
    }
    fn dismiss_shot_notice(env: &Env, path: &str) {
        for _ in 0..20 {
            let Ok(r) = exec(&["makoctl", "list", "-j"], env, None, 2.0) else { return };
            let Some(shown) = mako_rows(&r.text()) else { return };
            let mine: Vec<&Value> = shown.iter().filter(|n| n.to_string().contains(path)).collect();
            if !mine.is_empty() {
                for n in mine {
                    let id = if n["id"].is_object() { &n["id"]["data"] } else { &n["id"] };
                    let _ = exec(&["makoctl", "dismiss", "-n", &as_text(id), "--no-history"], env, None, 2.0);
                }
                return;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
    }
}
fn png(p: &std::path::Path) -> bool {
    let Ok(d) = fs::read(p) else { return false };
    d.len() >= 8 && d.ends_with(b"IEND\xaeB`\x82")
}
const META: Meta = Meta {
    n: "niri",
    l: "niri",
    cli: "`niri msg`, grim or ydotool",
    rs: "niri",
    ends: "quitting niri",
    cmd: "niri msg action",
};
impl Backend for Niri {
    fn base(&self) -> &Base {
        &self.base
    }
    fn env(&self) -> Result<Env, String> {
        let s = self.sock().ok_or("niri is not running")?;
        let mut e = vec![("NIRI_SOCKET".into(), s.display().to_string())];
        if let Some(w) = s
            .file_name()
            .and_then(|n| n.to_str())
            .and_then(|n| n.split('.').nth(1))
            .filter(|w| w.starts_with("wayland-"))
        {
            e.push(("WAYLAND_DISPLAY".into(), w.into()));
        }
        Ok(e)
    }
    fn up(&self) -> bool {
        self.sock().is_some()
    }
    fn session(&self) -> Option<String> {
        Some(self.sock()?.file_name()?.to_str()?.to_string())
    }
    fn fid(&self) -> Option<i64> {
        self.ipc("FocusedWindow").ok()?["id"].as_i64()
    }
    fn data(&self, w: &str) -> Result<Value, String> {
        Ok(match w {
            "windows" => {
                let mut v = self.ipc("Windows")?;
                if let Some(a) = v.as_array_mut() {
                    for w in a {
                        w["pos"] = w["layout"]["pos_in_scrolling_layout"].clone();
                    }
                }
                v
            }
            "workspaces" => self.ipc("Workspaces")?,
            "outputs" => {
                let mut o = self.ipc("Outputs")?;
                if let Some(m) = o.as_object_mut() {
                    m.retain(|_, v| truthy(&v["logical"]));
                    for v in m.values_mut() {
                        *v = v["logical"].clone();
                    }
                }
                o
            }
            "layouts" => self.ipc("KeyboardLayouts")?,
            _ => return Err(one_of(&["windows", "workspaces", "outputs", "layouts"])),
        })
    }
    fn query(&self, w: &str) -> Result<String, String> {
        if !QS.contains(&w) {
            return Err(one_of(&QS));
        }
        let r = exec(&["niri", "msg", "--json", w], &self.env()?, None, 10.0)?.ok(&format!("niri msg {w}"))?;
        let v: Value = serde_json::from_str(&r.text()).map_err(|e| e.to_string())?;
        Ok(v.to_string())
    }
    fn act(&self, a: &[String]) -> Result<String, String> {
        self.act(&a.iter().map(String::as_str).collect::<Vec<_>>())
    }
    fn hit(&self, a: &[String], ours: &Ours) -> Option<String> {
        match a.first()?.as_str() {
            "quit" => hit_exit("quit niri"),
            "spawn" | "spawn-sh" => hit_exec(&a[1..]),
            "close-window" => {
                let id = a.iter().enumerate().find_map(|(i, x)| {
                    if x == "--id" {
                        a.get(i + 1).filter(|n| digits(n)).and_then(|n| n.parse().ok())
                    } else {
                        x.strip_prefix("--id=").filter(|n| digits(n)).and_then(|n| n.parse().ok())
                    }
                });
                self.close_hit(id, ours)
            }
            _ => None,
        }
    }
    fn ctl(&self, op: &str, w: i64, arg: &str) -> Result<(), String> {
        match op {
            "focus" => self.act(&["focus-window", "--id", &w.to_string()]).map(drop),
            "move" => self
                .act(&["move-window-to-workspace", "--window-id", &w.to_string(), "--focus", "false", arg])
                .map(drop),
            "layout" => self.act(&["switch-layout", arg]).map(drop),
            "named" => {
                let ss = self.spaces()?;
                if !ss.iter().any(|s| s["name"] == arg) {
                    let win = self.win(w)?.ok_or_else(|| format!("no window {w}"))?;
                    let ws = ss.iter().find(|s| s["id"] == win["workspace_id"]).ok_or("no workspace")?;
                    let last = ss
                        .iter()
                        .filter(|s| s["output"] == ws["output"] && s["active_window_id"].is_null())
                        .max_by_key(|s| s["idx"].as_i64().unwrap_or(0))
                        .ok_or("no empty workspace")?;
                    self.act(&["set-workspace-name", "--workspace", &as_text(&last["idx"]), arg])?;
                }
                self.ctl("move", w, arg)
            }
            _ => Err(op.into()),
        }
    }
    fn spawn_sh(&self, s: &str) -> Result<(), String> {
        self.act(&["spawn-sh", "--", s]).map(drop)
    }
    fn shot(&self, w: i64) -> Result<Vec<u8>, String> {
        let e = self.env()?;
        let saved = Self::save_clipboard(&e);
        let d = std::env::temp_dir().join(format!("seimei-shot-{}", token_urlsafe(6)));
        fs::create_dir(&d).map_err(|e| e.to_string())?;
        let p = d.join("w.png");
        let s = p.display().to_string();
        let r = (|| {
            self.act(&["screenshot-window", "--id", &w.to_string(), "--write-to-disk", "true", "--path", &s])?;
            for _ in 0..60 {
                if png(&p) {
                    return fs::read(&p).map_err(|e| e.to_string());
                }
                std::thread::sleep(Duration::from_millis(50));
            }
            Err("niri did not write the window shot".into())
        })();
        self.restore_clipboard(saved);
        Self::dismiss_shot_notice(&e, &s);
        let _ = fs::remove_dir_all(&d);
        r
    }
    fn events(&self, emit: Emit<'_>) -> Result<(), String> {
        let sock = self.sock().ok_or("niri is not running")?;
        let mut s = UnixStream::connect(sock).map_err(|e| e.to_string())?;
        s.write_all(b"\"EventStream\"\n").map_err(|e| e.to_string())?;
        let mut lines = BufReader::new(s.try_clone().map_err(|e| e.to_string())?).lines();
        let first = lines.next().ok_or("niri closed the stream")?.map_err(|e| e.to_string())?;
        serde_json::from_str::<Value>(&first).map_err(|e| e.to_string())?;
        emit("up", Value::Null);
        for line in lines {
            let ev: Value = serde_json::from_str(&line.map_err(|e| e.to_string())?).map_err(|e| e.to_string())?;
            let Some((kind, body)) = ev.as_object().and_then(|o| o.iter().next()) else { continue };
            match kind.as_str() {
                "WindowsChanged" => {
                    let ws = body["windows"].as_array().cloned().unwrap_or_default();
                    emit("windows", Value::Array(ws.into_iter().map(win).collect()));
                }
                "WindowOpenedOrChanged" => emit("opened", win(body["window"].clone())),
                "WindowClosed" => emit("closed", body["id"].clone()),
                "WindowUrgencyChanged" => emit("urgent", json!([body["id"], body["urgent"]])),
                _ => {}
            }
        }
        let _ = s.read(&mut [0; 0]);
        Ok(())
    }
}
