use {
    seimei_core::{
        approvals::Approvals,
        events::EventLog,
        plugins::{Fut, Plugins, Session},
    },
    seimei_plugin_desktop::{
        Ctx, Desktop as D, DesktopPlugin as DP, PLUGIN,
        uinput::{Device, button},
    },
    serde_json::{Value as V, from_str as u, json as j},
    std::{
        env, fs as f,
        io::{BufRead, BufReader as BR, Write},
        path::{Path as P, PathBuf as PB},
        process::{Command as C, Stdio as St, id},
        sync::Arc,
        time::Duration,
    },
};

const PR: &str = "Drive the workstation\0\"seimei\" workspace\0Closing a window you did not open\0stop key";

struct T(PB, PB, PB, PB, usize, usize);

impl T {
    fn q(&mut self, w: &V, g: V) {
        let ok = &g == w;
        self.4 += ok as usize;
        self.5 += (!ok) as usize;
    }
    fn d(&self, b: &str, o: &V) -> D {
        let c = Ctx { run: self.3.clone(), proc: self.1.join("p"), home: self.2.clone() };
        let d = D::new(Some(b), c, &self.1.join("s"), Some(self.0.clone())).unwrap();
        for w in o.as_array().into_iter().flatten() {
            d.own_window(w.as_i64().unwrap(), j!(0));
        }
        d
    }
    fn k(&self) -> V {
        let d = f::read(&self.0).unwrap_or_default();
        f::write(&self.0, b"").unwrap();
        let mut r = vec![];
        for e in d.chunks(24) {
            let (t, c) = (u16::from_ne_bytes([e[16], e[17]]), u16::from_ne_bytes([e[18], e[19]]));
            let v = i32::from_ne_bytes([e[20], e[21], e[22], e[23]]);
            if t != 0 {
                r.push(j!([t, c, v]));
            }
        }
        j!(r)
    }
    fn l(&self) -> V {
        let p = self.1.join("l");
        let s = f::read_to_string(&p).unwrap_or_default();
        let _ = f::remove_file(p);
        j!(s.lines().map(|l| u(l).unwrap()).collect::<Vec<V>>())
    }
}

fn a(v: &V) -> &[V] {
    v.as_array().unwrap()
}

fn s(v: &V) -> &str {
    v.as_str().unwrap_or("")
}

struct S(PB, bool);

impl Session for S {
    fn state(&self) -> &P {
        P::new("")
    }
    fn card(&self, _: V) -> Fut<'_, Result<String, String>> {
        Box::pin(async move {
            if self.1 {
                return Ok("denied".into());
            }
            let mut s: V = u(&f::read_to_string(&self.0).unwrap()).unwrap();
            s["focused"] = a(&s["windows"])[0]["id"].clone();
            f::write(&self.0, s.to_string()).unwrap();
            Ok("approved".into())
        })
    }
}

fn main() {
    let root = env::temp_dir().join(format!("d{}", id()));
    let (home, run, bin) = (root.join("h"), root.join("r"), root.join("b"));
    for d in ["h", "r", "b", "s", "p"] {
        f::create_dir_all(root.join(d)).unwrap();
    }
    let td = P::new(env!("CARGO_MANIFEST_DIR")).join("../../plugins/desktop/tests");
    for t in ["niri", "swaymsg", "hyprctl", "grim", "makoctl", "wl-copy", "wl-paste", "ydotool"] {
        std::os::unix::fs::symlink(td.join("fakes/fakebin.py"), bin.join(t)).unwrap();
    }
    let ns = root.join("n");
    // SAFETY: no other thread runs yet.
    unsafe {
        for k in ["NIRI_SOCKET", "SWAYSOCK", "HYPRLAND_INSTANCE_SIGNATURE", "DISPLAY", "WAYLAND_DISPLAY", "I3SOCK"] {
            env::remove_var(k);
        }
        env::set_var("HOME", &home);
        env::set_var("XDG_RUNTIME_DIR", &run);
        env::set_var("PATH", format!("{}:/usr/bin", bin.display()));
        env::set_var("CLAUDE_CONFIG_DIR", root.join("claude"));
        env::set_var("FAKE_DESKTOP_LOG", root.join("l"));
        env::set_var("FAKE_DESKTOP_STATE", &ns);
    }
    let mut t = T(root.join("k"), root, home, run, 0, 0);
    let cs: V = u(&f::read_to_string(td.join("cases.json")).unwrap()).unwrap();
    for c in a(&cs["checks"]).iter() {
        let d = t.d(s(&c["backend"]), &c["ours"]);
        t.q(&c["want"], j!(d.native_card(s(&c["tool"]).trim_start_matches("mcp__desktop__"), &c["input"])));
    }
    for c in a(&cs["keys"]).iter() {
        let mut v = Device::new(c["device"] == "pointer", Some(t.0.clone()));
        let x = &c["args"];
        let r = match s(&c["op"]) {
            "type" => v.type_text(s(&x[0]), 0.0),
            "combo" => v.combo(s(&x[0])),
            "move" => v.move_to(x[0].as_f64().unwrap(), x[1].as_f64().unwrap()),
            "click" => v.click(button(s(&x[0])).unwrap(), x[1].as_i64().unwrap()),
            "scroll" => v.scroll(x[0].as_i64().unwrap()),
            op => panic!("no op {op}"),
        };
        t.q(&c["want"], j!({"events":t.k(),"error":r.err()}));
    }
    let g = &cs["niri"];
    f::write(&ns, g["state"].to_string()).unwrap();
    let np = td.join("fakes/niri.py");
    let mut py = C::new("python3").arg(np).args([&t.3.join("niri.sock"), &ns]).stdout(St::piped()).spawn().unwrap();
    BR::new(py.stdout.take().unwrap()).lines().next().unwrap().unwrap();
    let rt = tokio::runtime::Runtime::new().unwrap();
    let d = Arc::new(t.d("niri", &g["ours"]));
    for c in a(&g["checks"]).iter() {
        t.q(&c["want"], j!(d.native_card(s(&c["tool"]).trim_start_matches("mcp__desktop__"), &c["input"])));
    }
    t.l();
    t.k();
    for c in a(&g["calls"]).iter() {
        let r = rt.block_on(d.call(s(&c["tool"]), &c["args"], &S(PB::new(), true)));
        let text: Vec<_> = a(&r["content"]).iter().filter_map(|c| c["text"].as_str()).collect();
        t.q(&c["want"], j!({"text":text.join("\n"),"error":r["isError"]==true,"log":t.l(),"keys":t.k()}));
    }
    e2e(&mut t, g, &rt);
    let _ = (py.kill(), py.wait());
    println!("{}/68", t.4);
    let _ = f::remove_dir_all(&t.1);
    std::process::exit(t.5.min(1) as i32);
}

fn e2e(t: &mut T, g: &V, rt: &tokio::runtime::Runtime) {
    let cfg: toml::Table = "enabled=['desktop']\n[desktop]\nbackend='niri'".parse().unwrap();
    let bx = env!("CARGO_BIN_EXE_seimei");
    let ps = Arc::new(Plugins::load_at(&cfg, &t.1, bx, &seimei::BUILTINS).about("workstation"));
    let d = ps.get::<DP>("desktop").unwrap().0.clone();
    let sp: V = u(PLUGIN.spec).unwrap();
    for w in ["niri", "sway", "hyprland", "kde", "gnome"] {
        let n: Vec<_> = a(&sp[w]["tools"]).iter().map(|t| s(&t["name"])).collect();
        let c = if w == "kde" || w == "gnome" { "" } else { " clipboard_read" };
        let want = format!(
            "desktop screenshot {w} {w}_query open_app type_text press_keys click scroll ui_tree ui_action{c} unlock_screen"
        );
        t.q(&j!(want), j!(n.join(" ")));
    }
    t.q(&j!(true), j!(PR.split('\0').all(|s| ps.prompt(None).contains(s))));
    let env = ps.servers("seimei", None, None)["desktop"]["env"].clone();
    t.q(&env["SEIMEI_VARIANT"], j!("niri"));
    ps.root("seimei", None, Some(id()));
    rt.spawn(ps.clone().listen(Approvals::new(EventLog::open(&t.1.join("e")).unwrap().into()).into()));
    for _ in 0..100 {
        if t.1.join("plugins.sock").exists() {
            break;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    let mut c = C::new(bx);
    c.args(["plugin", "desktop"]).stdin(St::piped()).stdout(St::piped());
    c.envs(env.as_object().unwrap().iter().map(|(k, v)| (k, s(v))));
    let mut ch = c.spawn().unwrap();
    let mut i = ch.stdin.take().unwrap();
    let mut ls = BR::new(ch.stdout.take().unwrap()).lines();
    let mut ask = |m: &str, p: V| -> V {
        writeln!(i, "{}", j!({"jsonrpc":"2.0","id":1,"method":m,"params":p})).unwrap();
        u::<V>(&ls.next().unwrap().unwrap()).unwrap()["result"].clone()
    };
    let (tools, ov, act) = (
        ask("tools/list", j!({})),
        ask("tools/call", j!({"name":"desktop","arguments":{}})),
        ask("tools/call", j!({"name":"niri","arguments":{"action":"focus-workspace","args":["2"]}})),
    );
    let _ = (ch.kill(), ch.wait());
    t.q(&sp["niri"]["tools"], tools["tools"].clone());
    let x = s(&g["calls"][0]["want"]["text"]).replace(", opened by seimei", "");
    let y = s(&ov["content"][0]["text"]).replace(" locked", " unlocked");
    t.q(&j!(x), j!(y));
    t.q(&act["content"][0]["text"], j!("Done."));
    t.q(&g["calls"][1]["want"]["log"], t.l());
    let ci = &g["checks"][0]["input"];
    t.q(&g["checks"][0]["want"], j!(d.native_card("niri", ci)));
    d.own_window(4, j!(0));
    t.q(&V::Null, j!(d.native_card("niri", ci)));
    d.disown(4);
    let r = rt.block_on(d.call("niri", &j!({"action":"close-window"}), &S(t.1.join("n"), false)));
    t.q(&j!(true), j!(r["isError"] == true && s(&r["content"][0]["text"]).starts_with("The focus moved")));
    t.q(&j!([]), t.l());
}
