#[cfg(not(unix))]
fn main() {}

#[cfg(unix)]
fn main() {
    unix::main()
}

#[cfg(unix)]
mod unix {
    use {
        seimei_core::{
            approvals::Approvals,
            events::EventLog,
            plugins::{Fut, Host, Plugins, Session},
        },
        seimei_plugin_desktop::{
            Ctx, Desktop as D, DesktopPlugin as DP, PLUGIN,
            uinput::{Device, button},
        },
        serde_json::{Value as V, from_str as u, json as j},
        std::{
            env, fs as f,
            io::{BufRead, BufReader as BR, Read, Write},
            os::unix::net::{UnixListener, UnixStream},
            path::{Path as P, PathBuf as PB},
            process::{Command as C, Stdio as St, id},
            sync::{
                Arc, Mutex,
                atomic::{AtomicBool, Ordering},
            },
            thread::{self, JoinHandle},
            time::Duration,
        },
    };

    const TOOLS: [&str; 8] = ["niri", "swaymsg", "hyprctl", "grim", "makoctl", "wl-copy", "wl-paste", "ydotool"];
    const NIRI_PROMPT: &str = concat!(
        "## Desktop\n",
        "Drive the workstation with your desktop tools (start with desktop), not `niri msg`, grim or ydotool in Bash: niri can restart, and your shell keeps the old socket.\n",
        "- Work in the agent display (display: \"agent\" on the desktop tools, browser: \"agent\" on the browser tools): it has its own screen, keyboard and pointer, so the user's focus and mouse stay theirs. Touch the user's display only when the task is about something there; then focus stealing is fine, and apps you open go to the \"seimei\" workspace (open_app does that).\n",
        "- Closing a window you did not open and quitting niri wait for the user's OK on their phone; ask in chat first when the reason is not obvious.\n",
        "- screenshot returns the image's path: Read it when you need to look (show=true puts it in the chat and returns the image).\n",
        "- Never type into a window you have not just looked at. Prefer keyboard shortcuts and typing over clicks.\n",
        "- The user has a stop key on the workstation. When they press it, your turn ends and desktop input is blocked for a minute: do not resume driving until they say so.\n",
        "- After niri restarts or the workstation reboots, {previous} lists what was open before: apps on their workspaces, kitty windows in their folders, Claude session ids. Reopen what the user asks for with open_app."
    );

    struct T(PB, PB, PB, PB, usize, usize);

    impl T {
        fn q(&mut self, name: &str, w: &V, g: V) {
            let g = self.unhome(&g);
            let ok = &g == w;
            self.4 += ok as usize;
            self.5 += (!ok) as usize;
            if !ok {
                println!("FAIL {name}: want={w} got={g}");
            }
        }
        fn home(&self, v: &V) -> V {
            u(&v.to_string().replace("{home}", &self.2.display().to_string())).unwrap()
        }
        fn unhome(&self, v: &V) -> V {
            u(&v.to_string().replace(&self.2.display().to_string(), "{home}")).unwrap()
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

    fn which(name: &str) -> Option<PB> {
        use std::os::unix::fs::PermissionsExt;
        env::var("PATH")
            .ok()?
            .split(':')
            .map(|d| P::new(d).join(name))
            .find(|p| f::metadata(p).is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0))
    }

    pub(crate) fn main() {
        let root = env::temp_dir().join(format!("d{}", id()));
        let (home, run, bin) = (root.join("h"), root.join("r"), root.join("b"));
        for d in ["h", "r", "b", "s", "p"] {
            f::create_dir_all(root.join(d)).unwrap();
        }
        let td = P::new(env!("CARGO_MANIFEST_DIR")).join("../../plugins/desktop/tests");
        for t in TOOLS {
            std::os::unix::fs::symlink(td.join("fakes/fakebin.py"), bin.join(t)).unwrap();
        }
        let ns = root.join("n");
        // SAFETY: no other thread runs yet.
        unsafe {
            for k in ["NIRI_SOCKET", "SWAYSOCK", "HYPRLAND_INSTANCE_SIGNATURE", "DISPLAY", "WAYLAND_DISPLAY", "I3SOCK"]
            {
                env::remove_var(k);
            }
            env::set_var("HOME", &home);
            env::set_var("XDG_RUNTIME_DIR", &run);
            env::set_var("PATH", format!("{}:/usr/bin", bin.display()));
            env::set_var("CLAUDE_CONFIG_DIR", root.join("claude"));
            env::set_var("FAKE_DESKTOP_LOG", root.join("l"));
            env::set_var("FAKE_DESKTOP_STATE", &ns);
        }
        for t in TOOLS {
            assert_eq!(which(t), Some(bin.join(t)), "{t} is not the fake");
        }
        assert_eq!(Ctx::system().run, run);
        assert_eq!(seimei_core::paths::home(), home.as_path());
        let mut t = T(root.join("k"), root, home, run, 0, 0);
        let cs: V = u(&f::read_to_string(td.join("cases.json")).unwrap()).unwrap();
        for (i, c) in a(&cs["checks"]).iter().enumerate() {
            let d = t.d(s(&c["backend"]), &c["ours"]);
            let inp = t.home(&c["input"]);
            t.q(
                &format!("check {i}"),
                &c["want"],
                j!(d.native_card(s(&c["tool"]).trim_start_matches("mcp__desktop__"), &inp)),
            );
        }
        for (i, c) in a(&cs["keys"]).iter().enumerate() {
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
            t.q(&format!("keys {i}"), &c["want"], j!({"events":t.k(),"error":r.err()}));
        }
        let g = &cs["niri"];
        f::write(&ns, g["state"].to_string()).unwrap();
        let np = td.join("fakes/niri.py");
        let sock = t.3.join("niri.wayland-1.4242.sock");
        let mut py = C::new("python3").arg(np).args([&sock, &ns]).stdout(St::piped()).spawn().unwrap();
        BR::new(py.stdout.take().unwrap()).lines().next().unwrap().unwrap();
        let rt = tokio::runtime::Runtime::new().unwrap();
        let d = Arc::new(t.d("niri", &g["ours"]));
        for (i, c) in a(&g["checks"]).iter().enumerate() {
            t.q(
                &format!("niri check {i}"),
                &c["want"],
                j!(d.native_card(s(&c["tool"]).trim_start_matches("mcp__desktop__"), &c["input"])),
            );
        }
        t.l();
        t.k();
        for (i, c) in a(&g["calls"]).iter().enumerate() {
            let r = rt.block_on(d.call(s(&c["tool"]), &c["args"], &S(PB::new(), true)));
            let text: Vec<_> = a(&r["content"]).iter().filter_map(|c| c["text"].as_str()).collect();
            t.q(
                &format!("niri call {i}"),
                &c["want"],
                j!({"text":text.join("\n"),"error":r["isError"]==true,"log":t.l(),"keys":t.k()}),
            );
        }
        e2e(&mut t, g, &rt);
        let _ = (py.kill(), py.wait());
        println!("{}/{}", t.4, t.4 + t.5);
        let _ = f::remove_dir_all(&t.1);
        std::process::exit(t.5.min(1) as i32);
    }

    fn e2e(t: &mut T, g: &V, rt: &tokio::runtime::Runtime) {
        let cfg: toml::Table = "enabled=['desktop']\n[desktop]\nbackend='niri'".parse().unwrap();
        let bx = env!("CARGO_BIN_EXE_seimei");
        let ps = Arc::new(Plugins::load_at(&cfg, &t.1, bx, &seimei::BUILTINS).about("workstation (Linux, niri)"));
        let d = ps.get::<DP>("desktop").unwrap().0.clone();
        assert_eq!(d.b.ctx().run, t.3, "the plugin's desktop is not the test's");
        let sp: V = u(PLUGIN.spec).unwrap();
        for w in ["niri", "sway", "hyprland", "kde", "gnome"] {
            let n: Vec<_> = a(&sp[w]["tools"]).iter().map(|t| s(&t["name"])).collect();
            let ag = if matches!(w, "niri" | "kde" | "gnome") { " agent_display" } else { "" };
            let mc = if matches!(w, "niri" | "sway" | "hyprland") { " notifications clipboard_read" } else { "" };
            let want = format!(
                "desktop screenshot {w} {w}_query open_app{ag} type_text press_keys click scroll ui_tree ui_action{mc} unlock_screen"
            );
            t.q(&format!("{w} spec"), &j!(want), j!(n.join(" ")));
        }
        let want_prompt = NIRI_PROMPT.replace("{previous}", &d.previous_path().display().to_string());
        t.q("desktop prompt", &j!(want_prompt), j!(ps.prompt(None)));
        let env = ps.servers("seimei", None, None)["desktop"]["env"].clone();
        t.q("SEIMEI_VARIANT", &env["SEIMEI_VARIANT"], j!("niri"));
        ps.root("seimei", None, Some(id()));
        let evs = Arc::new(EventLog::open(&t.1.join("e")).unwrap());
        let approvals = Arc::new(Approvals::new(evs.clone()));
        rt.spawn(ps.clone().listen(approvals.clone()));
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
        t.q("e2e tools", &sp["niri"]["tools"], tools["tools"].clone());
        let x = s(&g["calls"][0]["want"]["text"]).replace(", opened by seimei", "");
        let y = s(&ov["content"][0]["text"]).replace(" locked", " unlocked");
        t.q("e2e desktop", &j!(x), j!(y));
        t.q("e2e niri action", &act["content"][0]["text"], j!("Done."));
        t.q("e2e niri action sent", &g["calls"][1]["want"]["log"], t.l());
        let ci = &g["checks"][0]["input"];
        t.q("card for user window", &g["checks"][0]["want"], j!(d.native_card("niri", ci)));
        d.own_window(4, j!(0));
        t.q("no card for own window", &V::Null, j!(d.native_card("niri", ci)));
        d.disown(4);
        let r = rt.block_on(d.call("niri", &j!({"action":"close-window"}), &S(t.1.join("n"), false)));
        t.q(
            "focus moved during card",
            &j!(true),
            j!(r["isError"] == true && s(&r["content"][0]["text"]).starts_with("The focus moved")),
        );
        t.q("nothing closed", &j!([]), t.l());

        // Event loop state tracking and reconnect notice.
        let notes = Arc::new(Mutex::new(Vec::<String>::new()));
        let notes_cb = notes.clone();
        d.attach(Arc::new(Host {
            state: t.1.clone(),
            dev: false,
            events: evs.clone(),
            approvals,
            notify: Box::new(|_, _, _| {}),
            note: Box::new(move |n| notes_cb.lock().unwrap().push(n.to_string())),
        }));
        d.own_window(99, j!(0));
        d.event("up", V::Null);
        d.event("windows", j!([{"id": 99, "pid": 1, "app_id": "kitty", "title": "hi"}]));
        t.q("event window_open true", &j!(Some(true)), j!(d.window_open(&j!(99))));
        d.event("closed", j!(99));
        t.q("event window_open false", &j!(Some(false)), j!(d.window_open(&j!(99))));
        t.q(
            "event closed disowns",
            &j!(true),
            j!(d.native_card("niri", &j!({"action": "close-window", "args": ["--id", "99"]})).is_some()),
        );

        // Window shot saves/restores clipboard and checks makoctl notice.
        let _ = d.b.shot(3);
        let shot_log = t.l();
        let cmds: Vec<&str> = a(&shot_log).iter().filter_map(|x| x[0].as_str()).collect();
        t.q("niri shot calls wl-paste", &j!(true), j!(cmds.contains(&"wl-paste")));
        t.q("niri shot calls makoctl", &j!(true), j!(cmds.contains(&"makoctl")));
        t.q(
            "niri shot restores clipboard",
            &j!(true),
            j!(a(&shot_log).iter().any(|x| x[0] == "niri" && x.to_string().contains("wl-copy"))),
        );

        // Notifications tool reads makoctl list + history.
        let notif = rt.block_on(d.call("notifications", &j!({"limit": 10}), &S(PB::new(), true)));
        t.q("notifications ok", &j!(false), j!(notif["isError"] == true));
        let notif_log = t.l();
        t.q(
            "notifications calls makoctl list and history",
            &j!(true),
            j!(a(&notif_log).iter().any(|x| x[0] == "makoctl" && x[1] == "list")
                && a(&notif_log).iter().any(|x| x[0] == "makoctl" && x[1] == "history")),
        );

        // Agent display status + display="agent" dispatch when not running.
        let ag_status = rt.block_on(d.call("agent_display", &j!({"go": "status"}), &S(PB::new(), true)));
        t.q(
            "agent_display status",
            &j!(true),
            j!(ag_status["isError"] != true && s(&ag_status["content"][0]["text"]).contains("not running")),
        );
        let ag_desk = rt.block_on(d.call("desktop", &j!({"display": "agent"}), &S(PB::new(), true)));
        t.q("display=agent when stopped errors cleanly", &j!(true), j!(ag_desk["isError"] == true));
        t.q(
            "display=agent native_card skipped",
            &V::Null,
            j!(d.native_card("niri", &j!({"display": "agent", "action": "close-window", "args": ["--id", "4"]}))),
        );

        // Layout snapshot writes layout.json and rotates to layout-previous.json on a new WM session.
        let aside1 = rt.block_on(d.tick()).unwrap();
        t.q("layout first tick not aside", &j!(false), j!(aside1));
        let layout_file = t.1.join("layout.json");
        t.q("layout.json written", &j!(true), j!(layout_file.is_file()));
        let mut old: V = u(&f::read_to_string(&layout_file).unwrap()).unwrap();
        old["session"] = j!("niri.wayland-0.1111.sock");
        f::write(&layout_file, old.to_string()).unwrap();
        let aside2 = rt.block_on(d.tick()).unwrap();
        t.q("layout new session sets previous aside", &j!(true), j!(aside2));
        t.q("layout-previous.json exists", &j!(true), j!(d.previous_path().is_file()));

        // Hyprland and Sway session rediscovery and layout rotation across WM restarts.
        hyprland_and_sway_session_rotation(t, rt);
    }

    struct FakeSock {
        stop: Arc<AtomicBool>,
        join: Option<JoinHandle<()>>,
        path: PB,
    }

    impl FakeSock {
        fn start<F: Fn(UnixStream) + Send + 'static>(path: PB, handle: F) -> Self {
            if let Some(parent) = path.parent() {
                f::create_dir_all(parent).unwrap();
            }
            let _ = f::remove_file(&path);
            let listener = UnixListener::bind(&path).unwrap();
            listener.set_nonblocking(true).unwrap();
            let stop = Arc::new(AtomicBool::new(false));
            let flag = stop.clone();
            let join = thread::spawn(move || {
                while !flag.load(Ordering::Relaxed) {
                    match listener.accept() {
                        Ok((stream, _)) => {
                            let _ = stream.set_nonblocking(false);
                            handle(stream);
                        }
                        Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                            thread::sleep(Duration::from_millis(5));
                        }
                        Err(_) => break,
                    }
                }
            });
            Self { stop, join: Some(join), path }
        }
    }

    impl Drop for FakeSock {
        fn drop(&mut self) {
            self.stop.store(true, Ordering::Relaxed);
            if let Some(j) = self.join.take() {
                let _ = j.join();
            }
            let _ = f::remove_file(&self.path);
        }
    }

    fn handle_hyprland(mut s: UnixStream) {
        let mut buf = [0u8; 256];
        let Ok(n) = s.read(&mut buf) else { return };
        if n == 0 {
            return;
        }
        let req = String::from_utf8_lossy(&buf[..n]);
        let body = match req.trim() {
            "j/activewindow" => j!({"address": "0x10"}).to_string(),
            "j/clients" => j!([{
                "address": "0x10", "mapped": true, "hidden": false,
                "class": "kitty", "title": "shell", "pid": 1,
                "workspace": {"id": 1}, "at": [0, 0], "size": [800, 600], "floating": false
            }])
            .to_string(),
            "j/monitors" => j!([{"name": "eDP-1", "activeWorkspace": {"id": 1}}]).to_string(),
            "j/workspaces" => j!([{"id": 1, "name": "1", "monitor": "eDP-1", "lastwindow": "0x10"}]).to_string(),
            _ => "ok".to_string(),
        };
        let _ = s.write_all(body.as_bytes());
    }

    fn handle_sway(mut s: UnixStream) {
        let mut head = [0u8; 14];
        if s.read_exact(&mut head).is_err() {
            return;
        }
        let size = u32::from_le_bytes(head[6..10].try_into().unwrap()) as usize;
        let kind = u32::from_le_bytes(head[10..14].try_into().unwrap());
        let mut payload = vec![0u8; size];
        if size > 0 && s.read_exact(&mut payload).is_err() {
            return;
        }
        let body = match kind {
            4 => j!({
                "type": "root",
                "nodes": [{
                    "type": "workspace", "id": 1, "name": "1",
                    "nodes": [{
                        "type": "con", "id": 10, "app_id": "kitty", "name": "shell", "pid": 1,
                        "focused": true, "urgent": false,
                        "rect": {"x": 0, "y": 0, "width": 800, "height": 600},
                        "nodes": [], "floating_nodes": []
                    }],
                    "floating_nodes": []
                }],
                "floating_nodes": []
            })
            .to_string(),
            1 => j!([{"id": 1, "num": 1, "name": "1", "output": "eDP-1", "visible": true}]).to_string(),
            _ => "[]".to_string(),
        };
        let mut msg = b"i3-ipc".to_vec();
        msg.extend((body.len() as u32).to_le_bytes());
        msg.extend(kind.to_le_bytes());
        msg.extend(body.as_bytes());
        let _ = s.write_all(&msg);
    }

    fn hyprland_and_sway_session_rotation(t: &mut T, rt: &tokio::runtime::Runtime) {
        // Hyprland: discover under $XDG_RUNTIME_DIR/hypr/<sig>/.socket.sock and rotate on restart.
        let hypr_run = t.1.join("r-hypr");
        let hypr_state = t.1.join("s-hypr");
        f::create_dir_all(&hypr_run).unwrap();
        f::create_dir_all(&hypr_state).unwrap();
        let hypr_ctx = Ctx { run: hypr_run.clone(), proc: t.1.join("p"), home: t.2.clone() };
        let hypr = Arc::new(D::new(Some("hyprland"), hypr_ctx, &hypr_state, Some(t.0.clone())).unwrap());
        t.q("hyprland session none when stopped", &V::Null, j!(hypr.b.session()));

        let sig1 = hypr_run.join("hypr/sig-one");
        f::create_dir_all(&sig1).unwrap();
        f::write(sig1.join("hyprland.lock"), "1000 wayland-1\n").unwrap();
        let sock1 = FakeSock::start(sig1.join(".socket.sock"), handle_hyprland);
        t.q("hyprland session first", &j!("sig-one"), j!(hypr.b.session()));
        let hypr_aside1 = rt.block_on(hypr.tick()).unwrap();
        t.q("hyprland first tick not aside", &j!(false), j!(hypr_aside1));
        let hypr_layout: V = u(&f::read_to_string(hypr_state.join("layout.json")).unwrap()).unwrap();
        t.q("hyprland layout records session", &j!("sig-one"), hypr_layout["session"].clone());

        drop(sock1);
        thread::sleep(Duration::from_millis(20));
        let sig2 = hypr_run.join("hypr/sig-two");
        f::create_dir_all(&sig2).unwrap();
        f::write(sig2.join("hyprland.lock"), "2000 wayland-2\n").unwrap();
        let _sock2 = FakeSock::start(sig2.join(".socket.sock"), handle_hyprland);
        t.q("hyprland session rediscovered after restart", &j!("sig-two"), j!(hypr.b.session()));
        let hypr_aside2 = rt.block_on(hypr.tick()).unwrap();
        t.q("hyprland restart rotates layout", &j!(true), j!(hypr_aside2));
        let hypr_prev: V = u(&f::read_to_string(hypr.previous_path()).unwrap()).unwrap();
        let hypr_curr: V = u(&f::read_to_string(hypr_state.join("layout.json")).unwrap()).unwrap();
        t.q("hyprland previous session preserved", &j!("sig-one"), hypr_prev["session"].clone());
        t.q("hyprland current session updated", &j!("sig-two"), hypr_curr["session"].clone());

        // Sway: discover under $XDG_RUNTIME_DIR/sway-ipc.*.sock and rotate on restart.
        let sway_run = t.1.join("r-sway");
        let sway_state = t.1.join("s-sway");
        f::create_dir_all(&sway_run).unwrap();
        f::create_dir_all(&sway_state).unwrap();
        f::write(sway_run.join("wayland-1"), b"").unwrap();
        let sway_ctx = Ctx { run: sway_run.clone(), proc: t.1.join("p"), home: t.2.clone() };
        let sway = Arc::new(D::new(Some("sway"), sway_ctx, &sway_state, Some(t.0.clone())).unwrap());
        t.q("sway session none when stopped", &V::Null, j!(sway.b.session()));

        let s1 = FakeSock::start(sway_run.join("sway-ipc.1000.100.sock"), handle_sway);
        t.q("sway session first", &j!("sway-ipc.1000.100.sock"), j!(sway.b.session()));
        let sway_aside1 = rt.block_on(sway.tick()).unwrap();
        t.q("sway first tick not aside", &j!(false), j!(sway_aside1));
        let sway_layout: V = u(&f::read_to_string(sway_state.join("layout.json")).unwrap()).unwrap();
        t.q("sway layout records session", &j!("sway-ipc.1000.100.sock"), sway_layout["session"].clone());

        drop(s1);
        thread::sleep(Duration::from_millis(20));
        let _s2 = FakeSock::start(sway_run.join("sway-ipc.1000.200.sock"), handle_sway);
        t.q("sway session rediscovered after restart", &j!("sway-ipc.1000.200.sock"), j!(sway.b.session()));
        let sway_aside2 = rt.block_on(sway.tick()).unwrap();
        t.q("sway restart rotates layout", &j!(true), j!(sway_aside2));
        let sway_prev: V = u(&f::read_to_string(sway.previous_path()).unwrap()).unwrap();
        let sway_curr: V = u(&f::read_to_string(sway_state.join("layout.json")).unwrap()).unwrap();
        t.q("sway previous session preserved", &j!("sway-ipc.1000.100.sock"), sway_prev["session"].clone());
        t.q("sway current session updated", &j!("sway-ipc.1000.200.sock"), sway_curr["session"].clone());
    }
}
