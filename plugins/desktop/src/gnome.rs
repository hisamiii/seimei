//! GNOME on Wayland hands its window list, workspaces and screenshots only to code inside the shell.
//! So seimei ships a small GNOME Shell extension (gnome/) and asks it over the session bus (dbus.rs): one method, JSON in and out.
//! `seimei setup` installs it; GNOME on Wayland loads it at the next login.
//! Input on the user's display is uinput, as on the other compositors; the extension's virtual devices drive a headless shell.
use super::backend::{Backend, Ctx, Emit, Meta, Reach, Wayland, geometry, poll_windows};
use super::dbus;
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::time::Duration;
const QUERIES: [&str; 3] = ["windows", "workspaces", "outputs"];
pub const UUID: &str = "seimei@hisamiowo.xyz";
const METADATA: &str = include_str!("../gnome/metadata.json");
const EXTENSION: &str = include_str!("../gnome/extension.js");
fn missing() -> String {
    format!(
        "seimei's GNOME Shell extension ({UUID}) is not running: `seimei setup` installs and enables it, and GNOME \
         loads it at the next login"
    )
}
pub fn install_extension(home: &Path) -> Result<PathBuf, String> {
    let dir = home.join(".local/share/gnome-shell/extensions").join(UUID);
    std::fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    for (name, text) in [("metadata.json", METADATA), ("extension.js", EXTENSION)] {
        std::fs::write(dir.join(name), text).map_err(|e| format!("{}: {e}", dir.join(name).display()))?;
    }
    Ok(dir)
}
pub struct Gnome {
    ctx: Ctx,
    reach: Reach,
}
impl Gnome {
    pub fn new(ctx: Ctx) -> Gnome {
        let reach = Wayland::new(&ctx).reach("GNOME", META.label, None);
        Gnome { ctx, reach }
    }
    pub fn call(&self, req: Value) -> Result<Value, String> {
        let conn = dbus::session(&self.env()?, &self.ctx.run)?;
        let reply = conn
            .call_method(
                Some("org.seimei.Desktop"),
                "/org/seimei/Desktop",
                Some("org.seimei.Desktop"),
                "Call",
                &(req.to_string(),),
            )
            .map_err(|e| {
                let s = e.to_string();
                if s.contains("ServiceUnknown") || s.contains("UnknownMethod") { missing() } else { s }
            })?;
        let text: String = reply.body().deserialize().map_err(|e| e.to_string())?;
        let out: Value = serde_json::from_str(&text).map_err(|e| e.to_string())?;
        match out.get("error").and_then(|e| e.as_str()) {
            Some(e) => Err(e.to_string()),
            None => Ok(out),
        }
    }
    fn shot(&self, mut req: Value) -> Result<Vec<u8>, String> {
        let path = self.ctx.run.join(format!("seimei-gnome-{}.png", seimei_core::util::token_urlsafe(6)));
        req["op"] = json!("shot");
        req["path"] = json!(path.display().to_string());
        let r = self.call(req);
        let data = std::fs::read(&path);
        let _ = std::fs::remove_file(&path);
        r?;
        data.map_err(|e| format!("the extension's screenshot: {e}"))
    }
    fn image(&self, req: Value) -> Result<image::DynamicImage, String> {
        image::load_from_memory(&self.shot(req)?).map_err(|e| e.to_string())
    }
    fn act(&self, args: &[&str]) -> Result<(), String> {
        self.call(json!({"op": "act", "args": args})).map(drop)
    }
    fn list(&self, op: &str) -> Result<Vec<Value>, String> {
        Ok(self.call(json!({"op": op}))?.as_array().cloned().unwrap_or_default())
    }
}
const META: Meta = Meta {
    name: "gnome",
    label: "GNOME",
    cli: "`gdbus`, `gnome-screenshot` or `gnome-extensions`",
    restarts: "GNOME Shell",
    ends: "logout",
    action_cmd: "gnome",
};
impl Backend for Gnome {
    crate::impl_backend! {
        this, meta: META, ctx: &this.ctx, env: this.reach.env(&this.ctx),
        session: this.reach.session(&this.ctx, "gnome"), query: |what| this.query_model(what, "workspaces", &QUERIES),
    }
    fn locked(&self) -> bool {
        self.call(json!({"op": "locked"})).is_ok_and(|v| v == true)
    }
    fn windows(&self) -> Result<Vec<Value>, String> {
        self.list("windows")
    }
    fn workspaces(&self) -> Result<Vec<Value>, String> {
        self.list("workspaces")
    }
    fn outputs(&self) -> Result<Vec<(String, Value)>, String> {
        let o = self.call(json!({"op": "outputs"}))?;
        Ok(o.as_object().map(|m| m.iter().map(|(k, v)| (k.clone(), v.clone())).collect()).unwrap_or_default())
    }
    fn action(&self, args: &[String]) -> Result<String, String> {
        self.act(&args.iter().map(String::as_str).collect::<Vec<_>>()).map(|_| String::new())
    }
    fn focus(&self, wid: i64) -> Result<(), String> {
        self.act(&["activate", &wid.to_string()])
    }
    fn move_to_workspace(&self, wid: i64, workspace: &str) -> Result<(), String> {
        self.act(&["to-workspace", &wid.to_string(), workspace])
    }
    fn screen(&self, scale: f64, quality: i64) -> Result<Vec<u8>, String> {
        super::backend::Shot::encode(self.image(json!({}))?, scale, "jpeg", quality)
    }
    fn region(&self, geo: &str, scale: f64, kind: &str, quality: i64) -> Result<Vec<u8>, String> {
        let (x, y, w, h) = geometry(geo)?;
        let img = self.image(json!({"area": {"x": x as i64, "y": y as i64, "width": w as i64, "height": h as i64}}))?;
        super::backend::Shot::encode(img, scale, kind, quality)
    }
    fn window_shot(&self, wid: i64) -> Result<Vec<u8>, String> {
        self.shot(json!({"window": wid}))
    }
    fn events(&self, emit: Emit) -> Result<(), String> {
        poll_windows(self, emit, Duration::from_secs(1))
    }
}
