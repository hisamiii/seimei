use super::backend::*;
use regex::Regex;
use seimei_core::util::*;
use serde_json::{Value, json};
use std::collections::HashMap;
use std::sync::LazyLock;
const QS: [&str; 6] = ["windows", "workspaces", "outputs", "inputs", "tree", "version"];
static CID: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#"\[\s*con_id\s*=\s*"?(\d+)"?\s*\]"#).unwrap());
pub struct Sway(Base);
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
        Sway(Base::new(c, &META, None))
    }
    fn env(&self) -> Result<Env, String> {
        let mut e: Env = std::env::vars()
            .filter(|(k, v)| {
                !v.is_empty() && ["WAYLAND_DISPLAY", "SWAYSOCK", "XDG_RUNTIME_DIR", "DISPLAY"].contains(&k.as_str())
            })
            .collect();
        if var(&e, "WAYLAND_DISPLAY").is_none() {
            let s = var(&e, "SWAYSOCK").unwrap_or_default();
            if let Some(d) = display_in(std::path::Path::new(&s).parent().unwrap_or(std::path::Path::new("/"))) {
                e.push(("WAYLAND_DISPLAY".into(), d));
            }
        }
        Ok(e)
    }
    fn msg(&self, a: &[&str]) -> Result<String, String> {
        let mut v = vec!["swaymsg"];
        v.extend(a);
        exec(&v, &self.env()?, None, 10.0)?.ok("swaymsg").map(|o| o.text())
    }
    fn json(&self, a: &[&str]) -> Result<Value, String> {
        serde_json::from_str(&self.msg(a)?).map_err(|e| e.to_string())
    }
    fn cmd(&self, c: &str) -> Result<String, String> {
        let r = self.json(&[c])?;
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
}
const META: Meta =
    Meta { n: "sway", l: "sway", cli: "`swaymsg`, grim or ydotool", rs: "sway", ends: "exiting sway", cmd: "swaymsg" };
impl Backend for Sway {
    fn base(&self) -> &Base {
        &self.0
    }
    fn env(&self) -> Result<Env, String> {
        Sway::env(self)
    }
    fn data(&self, what: &str) -> Result<Value, String> {
        match what {
            "windows" => {
                let t = self.json(&["-t", "get_tree"])?;
                let mut f = vec![];
                leaves(&t, None, &mut f);
                Ok(Value::Array(f.into_iter().enumerate().map(|(i, (n, w))| win(n, w, i)).collect()))
            }
            "workspaces" => {
                let t = self.json(&["-t", "get_tree"])?;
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
                let all = self.json(&["-t", "get_workspaces"])?;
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
                let all = self.json(&["-t", "get_outputs"])?;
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
                let i = self.json(&["-t", "get_inputs"])?;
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
            "outputs" => "get_outputs",
            "inputs" => "get_inputs",
            "tree" => "get_tree",
            "version" => "get_version",
            _ => return self.qm(w, "workspaces", &QS),
        };
        Ok(self.json(&["-t", t])?.to_string())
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
}
