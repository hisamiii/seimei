use super::backend::*;
use super::vinput::{MOD_KEYS, Op, char_sym, combo};
use super::wire::{A as P, C, S, W as U, fixed};
use serde_json::{Map, Value, Value::Null, json};
use std::collections::HashMap;
use std::sync::Mutex;
use std::time::Duration;
use zbus::zvariant::{OwnedFd as ZFd, OwnedValue, Value as ZVal};
const QS: [&str; 3] = ["windows", "desktops", "outputs"];
const WN: &str = "org_kde_plasma_window_management";
const DN: &str = "org_kde_plasma_virtual_desktop_management";
const A: u32 = 1;
const M: u32 = 2;
const MX: u32 = 4;
const FS: u32 = 8;
const AB: u32 = 0x10;
const AD: u32 = 0x40;
const AT: u32 = 0x80;
const SK: u32 = 0x1000;
#[derive(Default, Clone)]
struct W {
    i: String,
    t: String,
    a: String,
    s: u32,
    p: u32,
    d: Vec<String>,
    r: (i32, i32, u32, u32),
}
#[derive(Default, Clone)]
struct D {
    i: String,
    n: String,
    p: u32,
    o: bool,
}
pub struct Kde {
    b: Base,
    pinned: Option<Env>,
    u: Mutex<Vec<String>>,
    fake: Mutex<Option<(C, u32)>>,
}
impl Kde {
    pub fn new(c: Ctx) -> Kde {
        Kde { b: Base::new(c, &META, None), pinned: None, u: Mutex::default(), fake: Mutex::default() }
    }
    pub fn pinned(c: Ctx, env: Env) -> Kde {
        Kde { b: Base::new(c, &META, None), pinned: Some(env), u: Mutex::default(), fake: Mutex::default() }
    }
    fn send_input(c: &mut C, fi: u32, ops: &[Op]) -> Result<(), String> {
        let key = |c: &mut C, sym: u32, down: bool| c.w(fi, 12, &U(&[sym, down as u32]));
        for op in ops {
            match op {
                Op::Text(t) => {
                    for ch in t.chars() {
                        key(c, char_sym(ch), true)?;
                        key(c, char_sym(ch), false)?;
                    }
                }
                Op::Combo(spec) => {
                    let (mods, sym) = combo(spec)?;
                    let held: Vec<u32> = MOD_KEYS.iter().filter(|m| mods & m.0 != 0).map(|m| m.1).collect();
                    for k in &held {
                        key(c, *k, true)?;
                    }
                    key(c, sym, true)?;
                    key(c, sym, false)?;
                    for k in held.iter().rev() {
                        key(c, *k, false)?;
                    }
                }
                Op::Click { x, y, button, count, .. } => {
                    c.w(fi, 9, &U(&[fixed(*x), fixed(*y)]))?;
                    c.y(|_, _, _| {})?;
                    for _ in 0..*count {
                        for state in [1, 0] {
                            c.w(fi, 2, &U(&[*button as u32, state]))?;
                            c.y(|_, _, _| {})?;
                        }
                    }
                }
                Op::Scroll { x, y, amount, .. } => {
                    c.w(fi, 9, &U(&[fixed(*x), fixed(*y)]))?;
                    c.w(fi, 3, &U(&[0, fixed(15.0 * *amount as f64)]))?;
                }
            }
            c.y(|_, _, _| {})?;
        }
        Ok(())
    }
    fn cn(&self) -> Result<C, String> {
        C::open(&wl_socket(&self.b.c.run, &var(&self.env()?, "WAYLAND_DISPLAY").unwrap_or_default()))
    }
    fn id(&self, u: &str) -> i64 {
        let mut v = self.u.lock().unwrap();
        match v.iter().position(|x| x == u) {
            Some(i) => i as i64 + 1,
            None => {
                v.push(u.into());
                v.len() as i64
            }
        }
    }
    fn uid(&self, w: i64) -> Result<String, String> {
        let v = self.u.lock().unwrap();
        v.get((w - 1).max(0) as usize).filter(|_| w > 0).cloned().ok_or(format!("no window {w}"))
    }
    fn sn(&self) -> Result<(Vec<W>, Vec<D>), String> {
        let mut c = self.cn()?;
        let (wm, _) = c.b(WN, 16)?;
        let (vd, _) = c.b(DN, 2)?;
        let (mut us, mut ord, mut ds): (Vec<String>, Vec<String>, Vec<(String, u32)>) = (vec![], vec![], vec![]);
        c.y(|o, op, b| {
            let mut a = P(b, 0);
            if o == wm && op == 4 {
                a.u();
                us.push(a.s());
            } else if o == wm && op == 3 {
                ord = a.s().split(';').filter(|s| !s.is_empty()).map(String::from).collect();
            } else if o == vd && op == 0 {
                ds.push((a.s(), a.u()));
            }
        })?;
        let mut ws: HashMap<u32, W> = HashMap::new();
        for u in us {
            ws.insert(c.c(wm, 2, &u)?, W { i: u, ..W::default() });
        }
        let mut dk: HashMap<u32, D> = HashMap::new();
        for (i, p) in ds {
            dk.insert(c.c(vd, 0, &i)?, D { i, p, ..D::default() });
        }
        c.y(|o, op, b| {
            let mut a = P(b, 0);
            if let Some(w) = ws.get_mut(&o) {
                match op {
                    0 => w.t = a.s(),
                    1 => w.a = a.s(),
                    2 => w.s = a.u(),
                    8 => w.r = (a.u() as i32, a.u() as i32, a.u(), a.u()),
                    10 => w.p = a.u(),
                    11 => w.d.push(a.s()),
                    12 => {
                        let g = a.s();
                        w.d.retain(|d| *d != g);
                    }
                    _ => {}
                }
            } else if let Some(d) = dk.get_mut(&o) {
                match op {
                    1 => d.n = a.s(),
                    2 => d.o = true,
                    3 => d.o = false,
                    6 => d.p = a.u(),
                    _ => {}
                }
            }
        })?;
        let mut ws: Vec<W> = ws.into_values().collect();
        ws.sort_by_key(|w| ord.iter().position(|u| *u == w.i).unwrap_or(usize::MAX));
        let mut dk: Vec<D> = dk.into_values().collect();
        dk.sort_by_key(|d| d.p);
        Ok((ws, dk))
    }
    fn wv(&self, w: &W, i: usize, ds: &[D]) -> Value {
        let on = if w.s & AD != 0 || w.d.is_empty() {
            ds.iter().find(|d| d.o)
        } else {
            ds.iter().find(|d| w.d.contains(&d.i))
        };
        let (x, y, ww, hh) = w.r;
        let mut v =
            window(json!(self.id(&w.i)), w.a.clone(), w.t.clone(), json!(w.p), on.map_or(Null, |d| json!(d.p + 1)));
        v["is_focused"] = json!(w.s & A != 0);
        v["is_urgent"] = json!(w.s & AT != 0);
        v["is_floating"] = json!(true);
        v["is_minimized"] = json!(w.s & M != 0);
        v["pos"] = json!([i]);
        v["rect"] = json!({"x": x, "y": y, "width": ww, "height": hh});
        v
    }
    fn w(&self, w: i64, f: impl FnOnce(&mut C, u32) -> Result<(), String>) -> Result<(), String> {
        let u = self.uid(w)?;
        let mut c = self.cn()?;
        let (wm, _) = c.b(WN, 16)?;
        let o = c.c(wm, 2, &u)?;
        f(&mut c, o)?;
        c.y(|_, _, _| {})
    }
    fn set(&self, w: i64, fl: u32, on: bool) -> Result<(), String> {
        self.w(w, |c, o| c.w(o, 0, &U(&[fl, if on { fl } else { 0 }])))
    }
    fn dk(&self, s: &str) -> Result<D, String> {
        let (_, ds) = self.sn()?;
        ds.iter().find(|d| d.n == s || (d.p + 1).to_string() == s).cloned().ok_or(format!("no desktop {s}"))
    }
    fn ud(&self, d: &D) -> Result<(), String> {
        let mut c = self.cn()?;
        let (vd, _) = c.b(DN, 2)?;
        let o = c.c(vd, 0, &d.i)?;
        c.w(o, 0, &[])?;
        c.y(|_, _, _| {})
    }
    fn ad(&self, n: &str) -> Result<(), String> {
        let (_, ds) = self.sn()?;
        let mut c = self.cn()?;
        let (vd, _) = c.b(DN, 2)?;
        let mut a = S(n);
        a.extend(U(&[ds.len() as u32]));
        c.w(vd, 1, &a)?;
        c.y(|_, _, _| {})?;
        for _ in 0..20 {
            if self.sn()?.1.iter().any(|d| d.n == n) {
                return Ok(());
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        Err("no desktop".into())
    }
    fn cp<B: serde::Serialize + zbus::zvariant::DynamicType>(
        &self,
        m: &str,
        body: impl FnOnce(ZFd) -> B,
    ) -> Result<image::DynamicImage, String> {
        let (rd, wr) = seimei_core::sys::cloexec_pipe().map_err(|e| e.to_string())?;
        let c = dbus_session(&self.env()?, &self.b.c.run)?;
        let b = body(ZFd::from(wr));
        let r = c
            .call_method(Some("org.kde.KWin"), "/org/kde/KWin/ScreenShot2", Some("org.kde.KWin.ScreenShot2"), m, &b)
            .map_err(|e| e.to_string());
        drop(b);
        let d: HashMap<String, OwnedValue> = r?.body().deserialize().map_err(|e| e.to_string())?;
        let mut px = vec![];
        std::io::Read::read_to_end(&mut std::fs::File::from(rd), &mut px).map_err(|e| e.to_string())?;
        let g = |k: &str| {
            d.get(k)
                .and_then(|v| match &**v {
                    ZVal::U32(n) => Some(*n as usize),
                    ZVal::I32(n) => Some(*n as usize),
                    ZVal::U64(n) => Some(*n as usize),
                    ZVal::I64(n) => Some(*n as usize),
                    _ => None,
                })
                .unwrap_or(0)
        };
        raw(g("width"), g("height"), g("stride"), g("format"), px)
    }
    fn ar(&self, x: f64, y: f64, w: f64, h: f64) -> Result<image::DynamicImage, String> {
        let o = HashMap::from([("include-cursor", ZVal::Bool(false))]);
        self.cp("CaptureArea", |fd| (x as i32, y as i32, w as u32, h as u32, o, fd))
    }
    fn bx(&self) -> Result<(f64, f64, f64, f64), String> {
        let o = self.outs()?;
        if o.is_empty() {
            return Err("no outputs".into());
        }
        let n = |v: &Value, k: &str| v[k].as_f64().unwrap_or(0.0);
        let (mut x0, mut y0, mut x1, mut y1) = (f64::MAX, f64::MAX, f64::MIN, f64::MIN);
        for (_, v) in &o {
            let (x, y) = (n(v, "x"), n(v, "y"));
            x0 = x0.min(x);
            y0 = y0.min(y);
            x1 = x1.max(x + n(v, "width"));
            y1 = y1.max(y + n(v, "height"));
        }
        Ok((x0, y0, x1 - x0, y1 - y0))
    }
    fn od(&self) -> Result<Value, String> {
        let mut c = self.cn()?;
        let outs: Vec<(u32, u32)> = c.g.iter().filter(|g| g.1 == "wl_output").map(|g| (g.0, g.2.min(4))).collect();
        let xdg = c.has("zxdg_output_manager_v1").then(|| c.b("zxdg_output_manager_v1", 3)).transpose()?;
        let mut f: Vec<(u32, u32, String, Value)> = vec![];
        for (n, v) in outs {
            let o = c.bn(n, "wl_output", v)?;
            let x = match xdg {
                Some((m, _)) => {
                    let x = c.id();
                    c.w(m, 1, &U(&[x, o]))?;
                    x
                }
                None => 0,
            };
            f.push((o, x, String::new(), output(0, 0, 0, 0, 1)));
        }
        c.y(|obj, op, b| {
            let mut a = P(b, 0);
            for (o, x, n, v) in f.iter_mut() {
                if obj == *o {
                    match op {
                        0 if xdg.is_none() => {
                            v["x"] = json!(a.u() as i32);
                            v["y"] = json!(a.u() as i32);
                        }
                        1 if xdg.is_none() => {
                            let (_, w, h) = (a.u(), a.u() as i32, a.u() as i32);
                            v["width"] = json!(w);
                            v["height"] = json!(h);
                        }
                        3 => v["scale"] = json!(a.u() as i32),
                        4 => *n = a.s(),
                        _ => {}
                    }
                } else if obj == *x && *x != 0 {
                    match op {
                        0 => {
                            v["x"] = json!(a.u() as i32);
                            v["y"] = json!(a.u() as i32);
                        }
                        1 => {
                            v["width"] = json!(a.u() as i32);
                            v["height"] = json!(a.u() as i32);
                        }
                        3 => *n = a.s(),
                        _ => {}
                    }
                }
            }
        })?;
        let mut m = Map::new();
        for (i, (_, _, mut n, mut v)) in f.into_iter().enumerate() {
            if n.is_empty() {
                n = format!("output-{i}");
            }
            if xdg.is_none() {
                let s = v["scale"].as_f64().unwrap_or(1.0).max(1.0);
                v["width"] = json!((v["width"].as_f64().unwrap_or(0.0) / s).round());
                v["height"] = json!((v["height"].as_f64().unwrap_or(0.0) / s).round());
            }
            m.insert(n, v);
        }
        Ok(Value::Object(m))
    }
}
fn raw(w: usize, h: usize, st: usize, f: usize, d: Vec<u8>) -> Result<image::DynamicImage, String> {
    if w == 0 || h == 0 || d.len() < st * h || st < w * 4 {
        return Err("bad image".into());
    }
    let bg = match f {
        4..=6 => true,
        16..=18 => false,
        _ => return Err("bad format".into()),
    };
    let mut px = Vec::with_capacity(w * h * 4);
    for row in d.chunks(st).take(h) {
        for p in row[..w * 4].chunks_exact(4) {
            px.extend(if bg { [p[2], p[1], p[0], 255] } else { [p[0], p[1], p[2], 255] });
        }
    }
    Ok(image::DynamicImage::ImageRgba8(image::RgbaImage::from_raw(w as u32, h as u32, px).ok_or("bad image")?))
}
const META: Meta = Meta {
    n: "kde",
    l: "KDE Plasma",
    cli: "`qdbus`, `kdotool` or `spectacle`",
    rs: "KWin",
    ends: "logout",
    cmd: "kde",
};
impl Backend for Kde {
    fn base(&self) -> &Base {
        &self.b
    }
    fn input(&self, ops: &[Op]) -> Result<(), String> {
        let mut held = self.fake.lock().unwrap();
        let r = match held.as_mut() {
            Some((c, fi)) => Self::send_input(c, *fi, ops),
            None => Err(String::new()),
        };
        if r.is_ok() {
            return r;
        }
        *held = None;
        let mut c = self.cn()?;
        let (fi, v) = c.b("org_kde_kwin_fake_input", 6)?;
        if v < 6 {
            return Err(format!("KWin's fake input is version {v}; typing needs 6 (Plasma 6.1 or later)"));
        }
        let mut args = S("seimei");
        args.extend(S("the desktop plugin drives this display"));
        c.w(fi, 0, &args)?;
        c.y(|_, _, _| {})?;
        std::thread::sleep(Duration::from_millis(300));
        let r = Self::send_input(&mut c, fi, ops);
        *held = Some((c, fi));
        r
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
            && let Some(d) = display_in(&self.b.c.run)
        {
            e.push(("WAYLAND_DISPLAY".into(), d));
        }
        Ok(e)
    }
    fn session(&self) -> Option<String> {
        Some(format!("kde/{}", var(&self.env().ok()?, "WAYLAND_DISPLAY")?))
    }
    fn locked(&self) -> bool {
        running(&self.b.c, |c| c.starts_with("kscreenlocker_g"))
    }
    fn data(&self, what: &str) -> Result<Value, String> {
        match what {
            "windows" => {
                let (ws, ds) = self.sn()?;
                Ok(Value::Array(
                    ws.iter().filter(|w| w.s & SK == 0).enumerate().map(|(i, w)| self.wv(w, i, &ds)).collect(),
                ))
            }
            "workspaces" => {
                let (ws, ds) = self.sn()?;
                let foc = ws.iter().find(|w| w.s & A != 0);
                Ok(Value::Array(
                    ds.iter()
                        .map(|d| {
                            let h = foc.filter(|w| w.d.contains(&d.i) || w.s & AD != 0);
                            json!({"id": d.p + 1, "idx": d.p + 1, "name": d.n, "output": Null, "is_active": d.o,
                           "active_window_id": h.filter(|_| d.o).map_or(Null, |w| json!(self.id(&w.i)))})
                        })
                        .collect(),
                ))
            }
            "outputs" => self.od(),
            _ => Err(one_of(&["windows", "workspaces", "outputs"])),
        }
    }
    fn query(&self, w: &str) -> Result<String, String> {
        self.qm(w, "desktops", &QS)
    }
    fn act(&self, a: &[String]) -> Result<String, String> {
        let v: Vec<&str> = a.iter().map(String::as_str).collect();
        let w = |i: usize| -> Result<i64, String> {
            v.get(i).and_then(|n| n.parse().ok()).ok_or_else(|| format!("{} takes a window id", v[0]))
        };
        let tog = |fl: u32| -> Result<(), String> {
            let x = w(1)?;
            let on = match v.get(2) {
                Some(&"on") => true,
                Some(&"off") => false,
                _ => {
                    let (ws, _) = self.sn()?;
                    let u = self.uid(x)?;
                    ws.iter().find(|y| y.i == u).is_none_or(|y| y.s & fl == 0)
                }
            };
            self.set(x, fl, on)
        };
        match v.first().copied().unwrap_or("") {
            "activate" => self.ctl("focus", w(1)?, ""),
            "close" => self.w(w(1)?, |c, o| c.w(o, 4, &[])),
            "minimize" => tog(M),
            "maximize" => tog(MX),
            "fullscreen" => tog(FS),
            "keep-above" => tog(AB),
            "to-desktop" => self.ctl("move", w(1)?, v.get(2).ok_or("to-desktop needs a desktop")?),
            "desktop" => self.ud(&self.dk(v.get(1).ok_or("desktop needs a number or name")?)?),
            "new-desktop" => self.ad(v.get(1).ok_or("new-desktop needs a name")?),
            o => Err(format!("unknown action {o}")),
        }
        .map(|_| String::new())
    }
    fn ctl(&self, op: &str, w: i64, arg: &str) -> Result<(), String> {
        match op {
            "focus" => {
                let (ws, ds) = self.sn()?;
                let u = self.uid(w)?;
                let x = ws.iter().find(|x| x.i == u).ok_or_else(|| format!("no window {w}"))?;
                if x.s & AD == 0
                    && let Some(d) = ds.iter().find(|d| x.d.contains(&d.i) && !d.o)
                {
                    self.ud(d)?;
                }
                self.set(w, A | M, false)?;
                self.set(w, A, true)
            }
            "move" | "named" => {
                if op == "named" && self.dk(arg).is_err() {
                    self.ad(arg)?;
                }
                let t = self.dk(arg)?;
                let (ws, _) = self.sn()?;
                let u = self.uid(w)?;
                let on: Vec<String> = ws.iter().find(|x| x.i == u).map(|x| x.d.clone()).unwrap_or_default();
                self.w(w, |c, o| {
                    c.w(o, 9, &S(&t.i))?;
                    for d in on.iter().filter(|d| **d != t.i) {
                        c.w(o, 11, &S(d))?;
                    }
                    Ok(())
                })
            }
            _ => Err(op.into()),
        }
    }
    fn screen(&self, s: f64, q: i64) -> Result<Vec<u8>, String> {
        let (x, y, w, h) = self.bx()?;
        encode(self.ar(x, y, w, h)?, s, "jpeg", q)
    }
    fn region(&self, g: &str, s: f64, k: &str, q: i64) -> Result<Vec<u8>, String> {
        let (x, y, w, h) = geometry(g)?;
        encode(self.ar(x, y, w, h)?, s, k, q)
    }
    fn shot(&self, w: i64) -> Result<Vec<u8>, String> {
        let u = self.uid(w)?;
        let o = HashMap::from([("include-decoration", ZVal::Bool(true)), ("include-cursor", ZVal::Bool(false))]);
        encode(self.cp("CaptureWindow", |fd| (u.as_str(), o, fd))?, 1.0, "png", 0)
    }
    fn events(&self, emit: Emit<'_>) -> Result<(), String> {
        let mut c = self.cn()?;
        let (wm, _) = c.b(WN, 16)?;
        let (vd, _) = c.b(DN, 2)?;
        c.y(|_, _, _| {})?;
        emit("up", Null);
        let mut wins = self.wins()?;
        emit("windows", Value::Array(wins.clone()));
        c.wait_forever();
        let (now, desks) = self.sn()?;
        for w in now {
            c.c(wm, 2, &w.i)?;
        }
        for d in desks {
            c.c(vd, 0, &d.i)?;
        }
        loop {
            let mut next = Some(c.ev()?);
            while let Some((obj, op, body)) = next {
                if obj == wm && op == 4 {
                    let mut a = P(&body, 0);
                    let (_, uuid) = (a.u(), a.s());
                    c.c(wm, 2, &uuid)?;
                }
                next = c.ev_within(std::time::Duration::from_millis(50))?;
            }
            emit_diff(emit, &mut wins, self.wins()?);
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn raw_pixels_and_geometry() {
        let img = raw(2, 1, 8, 16, vec![1, 2, 3, 0, 4, 5, 6, 0]).unwrap().to_rgba8();
        assert_eq!(img.get_pixel(1, 0).0, [4, 5, 6, 255]);
        assert_eq!(raw(1, 1, 4, 5, vec![1, 2, 3, 9]).unwrap().to_rgba8().get_pixel(0, 0).0, [3, 2, 1, 255]);
        assert!(raw(1, 1, 4, 13, vec![0; 4]).is_err());
        assert_eq!(geometry("10,20 300x40"), Ok((10.0, 20.0, 300.0, 40.0)));
    }
}
