use super::backend::*;
use super::vinput::{MOD_KEYS, Op, char_sym, combo};
use serde_json::{Value, json};
use std::fs;
const QS: [&str; 3] = ["windows", "workspaces", "outputs"];
pub const UUID: &str = "seimei@hisamiowo.xyz";
const M: &str = include_str!("../gnome/metadata.json");
const E: &str = include_str!("../gnome/extension.js");
const D: &str = "org.seimei.Desktop";
fn e(x: impl ToString) -> String {
    x.to_string()
}
pub fn install_extension(home: &std::path::Path) -> Result<std::path::PathBuf, String> {
    let d = home.join(".local/share/gnome-shell/extensions").join(UUID);
    fs::create_dir_all(&d).map_err(e)?;
    fs::write(d.join("metadata.json"), M).map_err(e)?;
    fs::write(d.join("extension.js"), E).map_err(e)?;
    Ok(d)
}
pub struct Gnome {
    base: Base,
    pinned: Option<Env>,
}
impl Gnome {
    pub fn new(c: Ctx) -> Gnome {
        Gnome { base: Base::new(c, &META, Some("GNOME")), pinned: None }
    }
    pub fn pinned(c: Ctx, env: Env) -> Gnome {
        Gnome { base: Base::new(c, &META, Some("GNOME")), pinned: Some(env) }
    }
    fn call(&self, req: Value) -> Result<Value, String> {
        let r = dbus_session(&self.env()?, &self.base.c.run)?
            .call_method(Some(D), "/org/seimei/Desktop", Some(D), "Call", &(req.to_string(),))
            .map_err(e)?;
        let t: String = r.body().deserialize().map_err(e)?;
        let o: Value = serde_json::from_str(&t).map_err(e)?;
        if let Some(e) = o.get("error").and_then(Value::as_str) { Err(e.to_string()) } else { Ok(o) }
    }
    fn shot(&self, mut req: Value) -> Result<Vec<u8>, String> {
        let p = self.base.c.run.join(format!("{}.png", seimei_core::util::token_urlsafe(6)));
        req["op"] = json!("shot");
        req["path"] = json!(p.display().to_string());
        let r = self.call(req);
        let d = fs::read(&p);
        let _ = fs::remove_file(&p);
        r?;
        d.map_err(e)
    }
    fn act(&self, a: &[&str]) -> Result<(), String> {
        self.call(json!({"op": "act", "args": a})).map(drop)
    }
}
const META: Meta = Meta {
    n: "gnome",
    l: "GNOME",
    cli: "`gdbus`, `gnome-screenshot` or `gnome-extensions`",
    rs: "GNOME Shell",
    ends: "logout",
    cmd: "gnome",
};
impl Backend for Gnome {
    fn base(&self) -> &Base {
        &self.base
    }
    fn input(&self, ops: &[Op]) -> Result<(), String> {
        let mut events = vec![];
        for op in ops {
            let event = match op {
                Op::Text(t) => {
                    let mut run = String::new();
                    for c in t.chars() {
                        if c != '\n' && c != '\t' {
                            run.push(c);
                            continue;
                        }
                        if !run.is_empty() {
                            events.push(json!(["text", std::mem::take(&mut run)]));
                        }
                        events.push(json!(["key", char_sym(c), []]));
                    }
                    if run.is_empty() {
                        continue;
                    }
                    json!(["text", run])
                }
                Op::Combo(spec) => {
                    let (mods, sym) = combo(spec)?;
                    let names: Vec<&str> = MOD_KEYS.iter().filter(|m| mods & m.0 != 0).map(|m| m.2).collect();
                    json!(["key", sym, names])
                }
                Op::Click { x, y, button, count, .. } => {
                    let b = match button {
                        0x111 => 3,
                        0x112 => 2,
                        _ => 1,
                    };
                    json!(["click", x, y, b, count])
                }
                Op::Scroll { x, y, amount, .. } => json!(["scroll", x, y, amount]),
            };
            events.push(event);
        }
        self.call(json!({"op": "input", "events": events})).map(drop)
    }
    fn env(&self) -> Result<Env, String> {
        if let Some(e) = &self.pinned {
            return Ok(e.clone());
        }
        let mut e: Env = std::env::vars()
            .filter(|(k, v)| {
                !v.is_empty()
                    && [
                        "WAYLAND_DISPLAY",
                        "DBUS_SESSION_BUS_ADDRESS",
                        "XDG_RUNTIME_DIR",
                        "DISPLAY",
                        "XDG_CURRENT_DESKTOP",
                    ]
                    .contains(&k.as_str())
            })
            .collect();
        if var(&e, "WAYLAND_DISPLAY").is_none()
            && let Some(d) = display_in(&self.base.c.run)
        {
            e.push(("WAYLAND_DISPLAY".into(), d));
        }
        Ok(e)
    }
    fn session(&self) -> Option<String> {
        Some(format!("gnome/{}", var(&self.env().ok()?, "WAYLAND_DISPLAY")?))
    }
    fn locked(&self) -> bool {
        self.call(json!({"op": "locked"})).is_ok_and(|v| v == true)
    }
    fn data(&self, w: &str) -> Result<Value, String> {
        if QS.contains(&w) { self.call(json!({"op": w})) } else { Err(one_of(&QS)) }
    }
    fn query(&self, w: &str) -> Result<String, String> {
        self.qm(w, "workspaces", &QS)
    }
    fn act(&self, a: &[String]) -> Result<String, String> {
        self.act(&a.iter().map(String::as_str).collect::<Vec<_>>()).map(|_| String::new())
    }
    fn ctl(&self, op: &str, w: i64, arg: &str) -> Result<(), String> {
        match op {
            "focus" => self.act(&["activate", &w.to_string()]),
            "move" | "named" => self.act(&["to-workspace", &w.to_string(), arg]),
            _ => Err(op.into()),
        }
    }
    fn screen(&self, s: f64, q: i64) -> Result<Vec<u8>, String> {
        encode(image::load_from_memory(&self.shot(json!({}))?).map_err(e)?, s, "jpeg", q)
    }
    fn region(&self, g: &str, s: f64, k: &str, q: i64) -> Result<Vec<u8>, String> {
        let (x, y, w, h) = geometry(g)?;
        let r = json!({"area": {"x": x as i64, "y": y as i64, "width": w as i64, "height": h as i64}});
        encode(image::load_from_memory(&self.shot(r)?).map_err(e)?, s, k, q)
    }
    fn shot(&self, w: i64) -> Result<Vec<u8>, String> {
        self.shot(json!({"window": w}))
    }
}
