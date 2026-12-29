use super::backend::*;
use regex::Regex;
use seimei_core::util::*;
use serde_json::{Value, Value::Null, json};
use std::collections::HashSet;
use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::sync::{LazyLock, Mutex};
use std::time::Duration;
const QS: [&str; 7] = ["clients", "workspaces", "monitors", "activewindow", "devices", "layers", "version"];
const CLOSE: [&str; 5] = ["killactive", "forcekillactive", "closewindow", "killwindow", "forcekillwindow"];
const WINDOW_EVENTS: [&str; 8] = [
    "openwindow",
    "closewindow",
    "windowtitle",
    "windowtitlev2",
    "movewindow",
    "movewindowv2",
    "activewindowv2",
    "changefloatingmode",
];
static ADDR: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"address:(0x[0-9a-fA-F]+)").unwrap());
pub struct Hyprland {
    b: Base,
    urgent: Mutex<HashSet<i64>>,
}
fn id(a: &str) -> i64 {
    i64::from_str_radix(a.trim_start_matches("0x").trim_start_matches("0X"), 16).unwrap_or(0)
}
fn addr(w: i64) -> String {
    format!("address:0x{w:x}")
}
fn tv(a: &Value, b: Value) -> Value {
    if truthy(a) { a.clone() } else { b }
}
impl Hyprland {
    pub fn new(c: Ctx) -> Hyprland {
        Hyprland { b: Base::new(c, &META, None), urgent: Mutex::default() }
    }
    fn dirs(&self) -> Vec<PathBuf> {
        let roots = [self.b.c.run.join("hypr"), PathBuf::from("/tmp/hypr")];
        let mut out = vec![];
        if let Some(sig) = std::env::var("HYPRLAND_INSTANCE_SIGNATURE").ok().filter(|s| !s.is_empty()) {
            out.extend(roots.iter().map(|r| r.join(&sig)));
        }
        let mut found: Vec<(std::time::SystemTime, PathBuf)> = roots
            .iter()
            .flat_map(|r| std::fs::read_dir(r).into_iter().flatten().flatten())
            .filter_map(|d| Some((d.path().join(".socket.sock").metadata().ok()?.modified().ok()?, d.path())))
            .collect();
        found.sort_by_key(|f| std::cmp::Reverse(f.0));
        for (_, d) in found {
            if !out.contains(&d) {
                out.push(d);
            }
        }
        out
    }
    fn find_dir(&self) -> Option<PathBuf> {
        self.dirs().into_iter().find(|d| listening(&d.join(".socket.sock")))
    }
    fn dir(&self) -> Result<PathBuf, String> {
        self.find_dir().ok_or_else(|| "no desktop session (Hyprland is not running)".to_string())
    }
    fn request(&self, cmd: &str) -> Result<String, String> {
        let mut s = UnixStream::connect(self.dir()?.join(".socket.sock")).map_err(|e| e.to_string())?;
        s.set_read_timeout(Some(Duration::from_secs(5))).ok();
        s.write_all(cmd.as_bytes()).map_err(|e| e.to_string())?;
        let mut buf = vec![];
        s.read_to_end(&mut buf).map_err(|e| e.to_string())?;
        Ok(String::from_utf8_lossy(&buf).into_owned())
    }
    fn get(&self, w: &str) -> Result<Value, String> {
        serde_json::from_str(&self.request(&format!("j/{w}"))?).map_err(|e| format!("hyprctl {w} is not JSON: {e}"))
    }
    fn disp(&self, a: &[&str]) -> Result<String, String> {
        let out = self.request(&format!("dispatch {}", a.join(" ")))?;
        let o = out.trim();
        if !o.is_empty() && o != "ok" {
            return Err(o.into());
        }
        Ok(String::new())
    }
}
const META: Meta = Meta {
    n: "hyprland",
    l: "Hyprland",
    cli: "`hyprctl`, grim or ydotool",
    rs: "Hyprland",
    ends: "exiting Hyprland",
    cmd: "hyprctl dispatch",
};
impl Backend for Hyprland {
    fn base(&self) -> &Base {
        &self.b
    }
    fn env(&self) -> Result<Env, String> {
        let d = self.dir()?;
        let name = d.file_name().and_then(|n| n.to_str()).unwrap_or("").to_string();
        let mut e = vec![("HYPRLAND_INSTANCE_SIGNATURE".to_string(), name)];
        let run = d.parent().and_then(Path::parent).unwrap_or(Path::new("/"));
        if run != Path::new("/tmp") {
            e.push(("XDG_RUNTIME_DIR".into(), run.display().to_string()));
        }
        // The compositor's own WAYLAND_DISPLAY, from the lock file in its folder (pid, then the display).
        let lock = std::fs::read_to_string(d.join("hyprland.lock")).unwrap_or_default();
        if let Some(wl) = lock.split_whitespace().nth(1) {
            e.push(("WAYLAND_DISPLAY".into(), wl.into()));
        }
        Ok(e)
    }
    fn session(&self) -> Option<String> {
        Some(self.find_dir()?.file_name()?.to_str()?.to_string())
    }
    fn data(&self, what: &str) -> Result<Value, String> {
        match what {
            "windows" => {
                let foc = self.get("activewindow")?.get("address").cloned().unwrap_or(Null);
                let mut out = vec![];
                for c in self.get("clients")?.as_array().into_iter().flatten() {
                    if c.get("mapped").is_some_and(|m| !truthy(m)) || truthy(&c["hidden"]) {
                        continue;
                    }
                    let w = id(c["address"].as_str().unwrap_or(""));
                    let ws = &c["workspace"];
                    let at = tv(&c["at"], json!([0, 0]));
                    let mut pos = vec![tv(&ws["id"], json!(0))];
                    pos.extend(at.as_array().cloned().unwrap_or_default());
                    let mut v = window(
                        json!(w),
                        tv(&c["class"], tv(&c["initialClass"], json!(""))),
                        tv(&c["title"], json!("")),
                        c["pid"].clone(),
                        ws["id"].clone(),
                    );
                    v["is_focused"] = json!(c["address"] == foc);
                    v["is_urgent"] = json!(self.urgent.lock().unwrap().contains(&w));
                    v["is_floating"] = json!(truthy(&c["floating"]));
                    v["pos"] = json!(pos);
                    v["rect"] =
                        json!({"x": c["at"][0], "y": c["at"][1], "width": c["size"][0], "height": c["size"][1]});
                    out.push(v);
                }
                Ok(Value::Array(out))
            }
            "workspaces" => {
                let active: Vec<Value> = self
                    .get("monitors")?
                    .as_array()
                    .into_iter()
                    .flatten()
                    .map(|m| m["activeWorkspace"]["id"].clone())
                    .collect();
                Ok(Value::Array(
                    self.get("workspaces")?
                        .as_array()
                        .into_iter()
                        .flatten()
                        .map(|w| {
                            let n = w["id"].as_i64().unwrap_or(0);
                            let name =
                                if w["name"].as_str() == Some(&n.to_string()) { Null } else { w["name"].clone() };
                            let last = w["lastwindow"].as_str().filter(|l| !l.is_empty() && id(l) != 0);
                            json!({"id": w["id"], "idx": json!((n > 0).then_some(n)), "name": name,
                                   "output": w["monitor"], "is_active": active.contains(&w["id"]),
                                   "active_window_id": last.map_or(Null, |l| json!(id(l)))})
                        })
                        .collect(),
                ))
            }
            "outputs" => {
                let mut m = serde_json::Map::new();
                for x in self.get("monitors")?.as_array().into_iter().flatten() {
                    let s = x["scale"].as_f64().filter(|s| *s != 0.0).unwrap_or(1.0);
                    let port = x["transform"].as_i64().unwrap_or(0).rem_euclid(2) == 1;
                    let (w, h) = (x["width"].as_f64().unwrap_or(0.0), x["height"].as_f64().unwrap_or(0.0));
                    let (w, h) = if port { (h, w) } else { (w, h) };
                    let r = |v: f64| (v / s).round_ties_even() as i64;
                    m.insert(
                        as_text(&x["name"]),
                        output(x["x"].clone(), x["y"].clone(), r(w), r(h), tv(&x["scale"], json!(1))),
                    );
                }
                Ok(Value::Object(m))
            }
            _ => Err(one_of(&["windows", "workspaces", "outputs"])),
        }
    }
    fn query(&self, w: &str) -> Result<String, String> {
        if !QS.contains(&w) {
            return Err(one_of(&QS));
        }
        Ok(self.get(w)?.to_string())
    }
    fn act(&self, a: &[String]) -> Result<String, String> {
        self.disp(&a.iter().map(String::as_str).collect::<Vec<_>>())
    }
    fn hit(&self, a: &[String], ours: &Ours) -> Option<String> {
        let f = a.first()?.as_str();
        if f == "exit" {
            return hit_exit("exit Hyprland");
        }
        if f == "exec" || f == "execr" {
            return hit_exec(&a[1..]);
        }
        if CLOSE.contains(&f) {
            let rest = a[1..].join(" ");
            if let Some(m) = ADDR.captures(&rest) {
                return self.close_hit(Some(id(&m[1])), ours);
            }
            if f == "killactive" || f == "forcekillactive" || rest.is_empty() {
                return self.close_hit(None, ours);
            }
            return Some(format!("close the windows matching {rest}"));
        }
        None
    }
    fn ctl(&self, op: &str, w: i64, arg: &str) -> Result<(), String> {
        match op {
            "focus" => self.disp(&["focuswindow", &addr(w)]).map(drop),
            "move" | "named" => {
                let ws = if digits(arg) { arg.to_string() } else { format!("name:{arg}") };
                self.disp(&["movetoworkspacesilent", &format!("{ws},{}", addr(w))]).map(drop)
            }
            _ => Err(op.into()),
        }
    }
    fn spawn_sh(&self, s: &str) -> Result<(), String> {
        self.disp(&["exec", &format!("sh {}", script_file(s)?.display())]).map(drop)
    }
    fn events(&self, emit: Emit<'_>) -> Result<(), String> {
        let s = UnixStream::connect(self.dir()?.join(".socket2.sock")).map_err(|e| e.to_string())?;
        emit("up", Null);
        emit("windows", Value::Array(self.wins()?));
        for line in BufReader::new(s).lines() {
            let line = line.map_err(|e| e.to_string())?;
            let (kind, data) = line.split_once(">>").unwrap_or((&line, ""));
            if kind == "urgent" {
                let wid = id(data);
                self.urgent.lock().unwrap().insert(wid);
                emit("urgent", json!([wid, true]));
            } else if WINDOW_EVENTS.contains(&kind) {
                if kind == "activewindowv2" && !data.is_empty() && data != "," {
                    let wid = id(data);
                    if self.urgent.lock().unwrap().remove(&wid) {
                        emit("urgent", json!([wid, false]));
                    }
                }
                if kind == "closewindow" {
                    self.urgent.lock().unwrap().remove(&id(data));
                }
                emit("windows", Value::Array(self.wins()?));
            }
        }
        Ok(())
    }
}
