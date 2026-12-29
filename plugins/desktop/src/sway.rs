use super::backend::*;
use regex::Regex;
use seimei_core::util::*;
use serde_json::{Value, json};
use std::collections::HashMap;
use std::io::{Read, Write};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::sync::{LazyLock, Mutex};
use std::time::Duration;
const MAGIC: &[u8] = b"i3-ipc";
const RUN_COMMAND: u32 = 0;
const GET_WORKSPACES: u32 = 1;
const SUBSCRIBE: u32 = 2;
const GET_OUTPUTS: u32 = 3;
const GET_TREE: u32 = 4;
const GET_VERSION: u32 = 7;
const GET_INPUTS: u32 = 100;
const EVENT_WINDOW: u32 = 0x80000003;
const QS: [&str; 6] = ["windows", "workspaces", "outputs", "inputs", "tree", "version"];
static CID: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#"\[\s*con_id\s*=\s*"?(\d+)"?\s*\]"#).unwrap());
pub struct Sway {
    b: Base,
    displays: Mutex<HashMap<PathBuf, String>>,
}
fn send(s: &mut UnixStream, kind: u32, payload: &[u8]) -> Result<(), String> {
    let mut msg = MAGIC.to_vec();
    msg.extend((payload.len() as u32).to_le_bytes());
    msg.extend(kind.to_le_bytes());
    msg.extend(payload);
    s.write_all(&msg).map_err(|e| e.to_string())
}
fn recv(s: &mut UnixStream) -> Result<(u32, Value), String> {
    let mut head = [0u8; 14];
    s.read_exact(&mut head).map_err(|_| "sway closed the socket".to_string())?;
    let size = u32::from_le_bytes(head[6..10].try_into().unwrap()) as usize;
    let kind = u32::from_le_bytes(head[10..14].try_into().unwrap());
    let mut body = vec![0; size];
    s.read_exact(&mut body).map_err(|_| "sway closed the socket".to_string())?;
    Ok((kind, serde_json::from_slice(&body).map_err(|e| e.to_string())?))
}
fn tv(a: &Value, b: Value) -> Value {
    if truthy(a) { a.clone() } else { b }
}
fn leaves<'a>(n: &'a Value, ws: Option<&'a Value>, o: &mut Vec<(&'a Value, Option<&'a Value>)>) {
    let ws = if n["type"] == "workspace" { Some(n) } else { ws };
    let ks: Vec<&Value> = n["nodes"]
        .as_array()
        .into_iter()
        .flatten()
        .chain(n["floating_nodes"].as_array().into_iter().flatten())
        .collect();
    if ks.is_empty()
        && (n["type"] == "con" || n["type"] == "floating_con")
        && (truthy(&n["pid"]) || truthy(&n["window"]))
    {
        o.push((n, ws));
    }
    for k in ks {
        leaves(k, ws, o);
    }
}
fn win(n: &Value, ws: Option<&Value>, i: usize) -> Value {
    let p = &n["window_properties"];
    let app = tv(&n["app_id"], tv(&p["class"], json!("")));
    let wid = ws.filter(|w| w["name"] != "__i3_scratch").map_or(Value::Null, |w| w["id"].clone());
    let mut w = window(n["id"].clone(), app, tv(&n["name"], json!("")), n["pid"].clone(), wid);
    w["is_focused"] = json!(truthy(&n["focused"]));
    w["is_urgent"] = json!(truthy(&n["urgent"]));
    w["is_floating"] = json!(n["type"] == "floating_con");
    w["pos"] = json!([i]);
    w["rect"] = n["rect"].clone();
    w
}
impl Sway {
    pub fn new(c: Ctx) -> Sway {
        Sway { b: Base::new(c, &META, None), displays: Mutex::default() }
    }
    fn socket(&self) -> Option<PathBuf> {
        let env = std::env::var("SWAYSOCK").ok().filter(|s| !s.is_empty()).map(PathBuf::from);
        env.into_iter()
            .find(|p| listening(p) && !nested(&self.b.c, p))
            .or_else(|| session_socket(&self.b.c, "sway-ipc.", ".sock"))
    }
    fn sock(&self) -> Result<PathBuf, String> {
        self.socket().ok_or_else(|| "no desktop session (sway is not running)".to_string())
    }
    fn ipc(&self, kind: u32, payload: &str) -> Result<Value, String> {
        let mut s = UnixStream::connect(self.sock()?).map_err(|e| e.to_string())?;
        s.set_read_timeout(Some(Duration::from_secs(5))).ok();
        send(&mut s, kind, payload.as_bytes())?;
        Ok(recv(&mut s)?.1)
    }
    fn cmd(&self, c: &str) -> Result<String, String> {
        let r = self.ipc(RUN_COMMAND, c)?;
        let bad: Vec<String> = r
            .as_array()
            .into_iter()
            .flatten()
            .filter(|r| !truthy(&r["success"]))
            .map(|r| if truthy(&r["error"]) { as_text(&r["error"]) } else { "failed".into() })
            .collect();
        if !bad.is_empty() {
            return Err(bad.join("; "));
        }
        Ok(String::new())
    }
    fn display(&self, sock: &Path) -> Result<String, String> {
        if let Some(d) = self.displays.lock().unwrap().get(sock) {
            return Ok(d.clone());
        }
        let dir = sock.parent().unwrap_or(Path::new("/"));
        let mut d = display_in(dir).unwrap_or_default();
        if d.is_empty() {
            let out = std::env::temp_dir().join(format!("seimei-wl-{}", token_urlsafe(6)));
            std::fs::write(&out, "").map_err(|e| e.to_string())?;
            self.spawn_sh(&format!("echo \"$WAYLAND_DISPLAY\" > {}", out.display()))?;
            for _ in 0..40 {
                d = std::fs::read_to_string(&out).unwrap_or_default().trim().to_string();
                if !d.is_empty() {
                    break;
                }
                std::thread::sleep(Duration::from_millis(50));
            }
            let _ = std::fs::remove_file(&out);
        }
        if d.is_empty() {
            return Err("sway is running, but its Wayland display was not found".into());
        }
        self.displays.lock().unwrap().insert(sock.to_path_buf(), d.clone());
        Ok(d)
    }
}
const META: Meta =
    Meta { n: "sway", l: "sway", cli: "`swaymsg`, grim or ydotool", rs: "sway", ends: "exiting sway", cmd: "swaymsg" };
impl Backend for Sway {
    fn base(&self) -> &Base {
        &self.b
    }
    fn env(&self) -> Result<Env, String> {
        let sock = self.sock()?;
        // sway's socket sits in its runtime dir, next to its Wayland socket (grim and apps need both).
        let dir = sock.parent().unwrap_or(Path::new("/")).display().to_string();
        Ok(vec![
            ("SWAYSOCK".into(), sock.display().to_string()),
            ("XDG_RUNTIME_DIR".into(), dir),
            ("WAYLAND_DISPLAY".into(), self.display(&sock)?),
        ])
    }
    fn session(&self) -> Option<String> {
        Some(self.socket()?.file_name()?.to_str()?.to_string())
    }
    fn data(&self, what: &str) -> Result<Value, String> {
        match what {
            "windows" => {
                let t = self.ipc(GET_TREE, "")?;
                let mut f = vec![];
                leaves(&t, None, &mut f);
                Ok(Value::Array(f.into_iter().enumerate().map(|(i, (n, w))| win(n, w, i)).collect()))
            }
            "workspaces" => {
                let t = self.ipc(GET_TREE, "")?;
                let mut f = vec![];
                leaves(&t, None, &mut f);
                let mut foc: HashMap<String, Value> = HashMap::new();
                for (n, w) in f {
                    if let Some(w) = w {
                        let k = w["id"].to_string();
                        if truthy(&n["focused"]) || !foc.contains_key(&k) {
                            foc.insert(k, n["id"].clone());
                        }
                    }
                }
                let all = self.ipc(GET_WORKSPACES, "")?;
                Ok(Value::Array(
                    all.as_array()
                        .into_iter()
                        .flatten()
                        .map(|w| {
                            let num = w["num"].as_i64().unwrap_or(-1);
                            let name = if w["name"].as_str() == Some(&num.to_string()) {
                                Value::Null
                            } else {
                                w["name"].clone()
                            };
                            json!({"id": w["id"], "idx": if num >= 0 { json!(num) } else { Value::Null }, "name": name,
                           "output": w["output"], "is_active": truthy(&w["visible"]),
                           "active_window_id": foc.get(&w["id"].to_string()).cloned().unwrap_or(Value::Null)})
                        })
                        .collect(),
                ))
            }
            "outputs" => {
                let all = self.ipc(GET_OUTPUTS, "")?;
                Ok(Value::Object(
                    all.as_array()
                        .into_iter()
                        .flatten()
                        .filter(|o| truthy(&o["active"]))
                        .map(|o| {
                            let r = &o["rect"];
                            let s = if truthy(&o["scale"]) { o["scale"].clone() } else { json!(1) };
                            (
                                as_text(&o["name"]),
                                output(r["x"].clone(), r["y"].clone(), r["width"].clone(), r["height"].clone(), s),
                            )
                        })
                        .collect(),
                ))
            }
            "layouts" => {
                let i = self.ipc(GET_INPUTS, "")?;
                let kb = i
                    .as_array()
                    .into_iter()
                    .flatten()
                    .find(|i| i["type"] == "keyboard" && truthy(&i["xkb_layout_names"]));
                Ok(kb.map_or(Value::Null, |k| {
                    let idx = if truthy(&k["xkb_active_layout_index"]) {
                        k["xkb_active_layout_index"].clone()
                    } else {
                        json!(0)
                    };
                    json!({"names": k["xkb_layout_names"], "current_idx": idx})
                }))
            }
            _ => Err(one_of(&["windows", "workspaces", "outputs", "layouts"])),
        }
    }
    fn query(&self, w: &str) -> Result<String, String> {
        let t = match w {
            "outputs" => GET_OUTPUTS,
            "inputs" => GET_INPUTS,
            "tree" => GET_TREE,
            "version" => GET_VERSION,
            _ => return self.qm(w, "workspaces", &QS),
        };
        Ok(self.ipc(t, "")?.to_string())
    }
    fn act(&self, a: &[String]) -> Result<String, String> {
        self.cmd(&a.join(" "))
    }
    fn hit(&self, a: &[String], ours: &Ours) -> Option<String> {
        for p in a.join(" ").split([';', ',']) {
            let ws: Vec<&str> = p.split_whitespace().collect();
            if ws.iter().any(|w| ["exec", "exec_always"].contains(w)) {
                return hit_exec(&[p.trim().to_string()]);
            }
            if ws.contains(&"exit") {
                return hit_exit("exit sway");
            }
            if ws.contains(&"kill") {
                if let Some(m) = CID.captures(p) {
                    return self.close_hit(m[1].parse().ok(), ours);
                }
                if let (Some(x), Some(y)) = (p.find('['), p.find(']')) {
                    return Some(format!("close the windows matching {}", &p[x..(y + 1).max(x)]));
                }
                return self.close_hit(None, ours);
            }
        }
        None
    }
    fn ctl(&self, op: &str, w: i64, arg: &str) -> Result<(), String> {
        match op {
            "focus" => self.cmd(&format!("[con_id={w}] focus")).map(drop),
            "move" | "named" => {
                let ws = if digits(arg) { format!("number {arg}") } else { json!(arg).to_string() };
                self.cmd(&format!("[con_id={w}] move container to workspace {ws}")).map(drop)
            }
            "layout" => self.cmd(&format!("input type:keyboard xkb_switch_layout {arg}")).map(drop),
            _ => Err(op.into()),
        }
    }
    fn spawn_sh(&self, s: &str) -> Result<(), String> {
        self.cmd(&format!("exec sh {}", script_file(s)?.display())).map(drop)
    }
    fn events(&self, emit: Emit<'_>) -> Result<(), String> {
        let mut s = UnixStream::connect(self.sock()?).map_err(|e| e.to_string())?;
        send(&mut s, SUBSCRIBE, br#"["window"]"#)?;
        recv(&mut s)?;
        emit("up", Value::Null);
        emit("windows", Value::Array(self.wins()?));
        loop {
            if recv(&mut s)?.0 == EVENT_WINDOW {
                emit("windows", Value::Array(self.wins()?));
            }
        }
    }
}
