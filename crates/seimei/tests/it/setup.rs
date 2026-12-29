//! `seimei setup` and `seimei screen-password` on a temp HOME: answers on stdin, a fake agent CLI `--version` and fake systemctl, rc-update and rc-service that only log.
//! Nothing reaches the user's config, state or services.

use std::io::Write;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

struct Home {
    base: PathBuf,
    /// SEIMEI_INIT: which service manager setup writes for.
    init: &'static str,
}

impl Home {
    fn new(name: &str) -> Home {
        let base = std::env::temp_dir().join(format!("seimei-setup-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let bin = base.join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        let script = |name: &str, body: &str| {
            let p = bin.join(name);
            std::fs::write(&p, format!("#!/bin/sh\n{body}\n")).unwrap();
            std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
        };
        script("claude", "echo '2.1.296 (Claude Code)'");
        // Found first on PATH whatever the machine has: setup offers it as the terminal and the bridge.
        script("kitty", "exit 0");
        // A tailnet, so the reach question has its default; a real one on the machine is never asked.
        script(
            "tailscale",
            r#"echo '{"BackendState": "Running", "Self": {"DNSName": "box.tail1234.ts.net."}}'"#,
        );
        for tool in ["systemctl", "rc-update", "rc-service"] {
            script(tool, &format!("echo \"{tool} $@\" >> {}", base.join("services.log").display()));
        }
        Home { base, init: "systemd" }
    }

    fn run(&self, args: &[&str], stdin: &str) -> Output {
        let path = format!("{}:/usr/bin:/bin", self.base.join("bin").display());
        let mut c = Command::new(env!("CARGO_BIN_EXE_seimei"))
            .args(args)
            .env_clear()
            .env("HOME", &self.base)
            .env("XDG_CONFIG_HOME", self.base.join("cfg"))
            .env("XDG_DATA_HOME", self.base.join("data"))
            .env("SEIMEI_CLAUDE", self.base.join("bin/claude"))
            .env("SEIMEI_INIT", self.init)
            .env("PATH", path)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        c.stdin.take().unwrap().write_all(stdin.as_bytes()).unwrap();
        c.wait_with_output().unwrap()
    }

    fn read(&self, rel: &str) -> String {
        std::fs::read_to_string(self.base.join(rel)).unwrap_or_default()
    }

    fn exists(&self, rel: &str) -> bool {
        Path::new(&self.base.join(rel)).exists()
    }
}

impl Drop for Home {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.base);
    }
}

fn text(o: &Output) -> String {
    format!("{}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr))
}

#[test]
fn setup_first_run_then_again() {
    let h = Home::new("first");
    // port, origin, about, plan, worker permissions, terminal, six plugins (desktop, browser, music, queue, watch, peers: only music), a too-short password, then a good one twice, the terminal bridge, start now.
    let answers = "9100\nhttps://seimei.example.net\ntest box\npro\nbypass\nfoot -D {cwd} -T {title}\nn\nn\ny\n\n\n\nshort\nshort\n\
                   correct horse\ncorrect horse\ny\ny\n";
    let o = h.run(&["init"], answers);
    let out = text(&o);
    assert!(o.status.success(), "{out}");
    assert!(out.contains("Claude Code 2.1.296 found"), "{out}");
    assert!(out.contains("at least 8"), "the short one is refused: {out}");

    let cfg: toml::Table = h.read("cfg/seimei/config.toml").parse().unwrap();
    assert_eq!(cfg["server"]["port"].as_integer(), Some(9100));
    assert_eq!(cfg["server"]["origin"].as_str(), Some("https://seimei.example.net"));
    assert_eq!(cfg["host"]["about"].as_str(), Some("test box"));
    assert_eq!(cfg["workers"]["permissions"].as_str(), Some("bypass"));
    assert_eq!(cfg["plugins"]["enabled"].as_array().unwrap(), &[toml::Value::String("music".into())]);
    assert_eq!(cfg["sessions"]["terminal"].as_str(), Some("foot -D {cwd} -T {title}"));
    assert_eq!(cfg["dispatcher"]["model"].as_str(), Some("sonnet"), "the plan's");
    assert_eq!(cfg["models"]["context"].as_str(), Some("200k"));
    assert_eq!(cfg["dispatcher"]["cwd"].as_str(), Some("~"), "the rest of the example stays");
    let rc = h.base.join("data/seimei/kitty-rc.conf");
    assert!(h.read("data/seimei/kitty-rc.conf").contains("remote_control_password \""), "the bridge's password");
    assert_eq!(std::fs::metadata(&rc).unwrap().permissions().mode() & 0o777, 0o600);
    assert!(out.contains(&format!("include {}", rc.display())), "the kitty.conf lines: {out}");

    let unit = h.read("cfg/systemd/user/seimei.service");
    assert!(unit.contains(&format!("ExecStart={} serve", env!("CARGO_BIN_EXE_seimei"))), "{unit}");
    assert!(unit.contains("KillMode=mixed"), "{unit}");
    assert_eq!(h.read("services.log"), "systemctl --user daemon-reload\nsystemctl --user enable --now seimei\n");
    assert!(h.exists("data/seimei/auth.json"), "a password is stored");

    // Again: everything is there, so nothing is asked or changed.
    let before = h.read("cfg/seimei/config.toml");
    let o = h.run(&["setup"], "");
    let out = text(&o);
    assert!(o.status.success(), "{out}");
    assert!(
        out.contains("config.toml exists")
            && out.contains("A password is set")
            && out.contains("seimei.service exists")
            && out.contains("the kitty bridge is set up")
    );
    assert_eq!(h.read("cfg/seimei/config.toml"), before);
    assert_eq!(h.read("services.log").lines().count(), 2, "systemctl is not run again");
    assert!(out.contains("Open https://seimei.example.net"), "{out}");
}

#[test]
fn setup_defaults_and_no_agent_cli() {
    let h = Home::new("defaults");
    // Every default (end of input) but the password, no terminal bridge and no start.
    let o = h.run(&["setup"], "\n\n\n\n\n\n\n\n\n\n\n\nlong enough\nlong enough\nn\nn\n");
    let out = text(&o);
    assert!(o.status.success(), "{out}");
    let cfg: toml::Table = h.read("cfg/seimei/config.toml").parse().unwrap();
    assert_eq!(cfg["server"]["port"].as_integer(), Some(8417));
    assert_eq!(cfg["server"]["origin"].as_str(), Some("https://box.tail1234.ts.net"), "the tailnet's");
    assert_eq!(cfg["workers"]["permissions"].as_str(), Some("auto"));
    assert!(out.contains("tailscale serve --bg 8417"), "{out}");
    assert!(cfg["plugins"]["enabled"].as_array().unwrap().is_empty());
    assert_eq!(cfg["sessions"]["terminal"].as_str(), Some("kitty -d {cwd} --title {title}"), "the one found");
    assert!(!h.exists("data/seimei/kitty-rc.conf"));
    assert!(!h.exists("services.log"), "not started");
    assert!(out.contains("systemctl --user enable --now seimei"), "{out}");

    // No tailnet: the reach question has no default, and a closed stdin ends setup instead of asking forever.
    let h = Home::new("notailnet");
    std::fs::write(h.base.join("bin/tailscale"), "#!/bin/sh\nexit 1\n").unwrap();
    let o = h.run(&["setup"], "9100\n\nnope\n");
    assert_eq!(o.status.code(), Some(2), "{}", text(&o));
    assert!(text(&o).contains("Pick one") && text(&o).contains("nope is not"), "{}", text(&o));
    assert!(!h.exists("cfg/seimei/config.toml"));

    // Without the default harness CLI, setup warns, skips the plan prompt, and still completes.
    let h = Home::new("noclaude");
    std::fs::remove_file(h.base.join("bin/claude")).unwrap();
    let o = h.run(&["setup"], "\n\n\n\n\n\n\n\n\n\n\nlong enough\nlong enough\nn\nn\n");
    let out = text(&o);
    assert!(o.status.success(), "{out}");
    assert!(out.contains("Warning: Claude Code was not found"), "{out}");
    assert!(!out.contains("Plan [max]"), "{out}");
    assert!(h.exists("cfg/seimei/config.toml"));

    // With an ACP/Codex binary on PATH, setup wires [agents.<name>] and [dispatcher] harness cleanly.
    let h = Home::new("acp_only");
    std::fs::remove_file(h.base.join("bin/claude")).unwrap();
    let agy = h.base.join("bin/agy");
    std::fs::write(&agy, "#!/bin/sh\nexit 0\n").unwrap();
    std::fs::set_permissions(&agy, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    let o = h.run(&["setup"], "\n\n\n\n\n\n\n\n\n\n\nlong enough\nlong enough\nn\nn\n");
    let out = text(&o);
    assert!(o.status.success(), "{out}");
    assert!(out.contains("Claude Code was not found; found agy."), "{out}");
    assert!(!out.contains("Plan [max]"), "{out}");
    let cfg: toml::Table = h.read("cfg/seimei/config.toml").parse().unwrap();
    assert_eq!(cfg["dispatcher"]["harness"].as_str(), Some("agy"));
    assert!(cfg["dispatcher"].get("model").is_none());
    assert_eq!(cfg["workers"]["harness"].as_str(), Some("agy"));
    assert_eq!(cfg["agents"]["agy"]["command"].as_str(), Some("agy"));
    assert_eq!(cfg["agents"]["agy"]["args"].as_array().unwrap(), &[toml::Value::String("acp".into())]);

    // When both the default harness and another CLI exist, the user can pick the non-default harness.
    let h = Home::new("pick_codex");
    let codex = h.base.join("bin/codex");
    std::fs::write(&codex, "#!/bin/sh\nexit 0\n").unwrap();
    std::fs::set_permissions(&codex, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    // port, reach, about, harness=codex, worker_perms, terminal, 6 plugins, password x2, bridge=n, start=n.
    let o = h.run(&["setup"], "\n\n\ncodex\n\n\n\n\n\n\n\n\nlong enough\nlong enough\nn\nn\n");
    let out = text(&o);
    assert!(o.status.success(), "{out}");
    assert!(!out.contains("Plan [max]"), "{out}");
    let cfg: toml::Table = h.read("cfg/seimei/config.toml").parse().unwrap();
    assert_eq!(cfg["dispatcher"]["harness"].as_str(), Some("codex"));
    assert!(cfg["dispatcher"].get("model").is_none());
    assert_eq!(cfg["workers"]["harness"].as_str(), Some("codex"));
    assert_eq!(cfg["agents"]["codex"]["command"].as_str(), Some("codex"));
    assert_eq!(cfg["agents"]["codex"]["protocol"].as_str(), Some("codex"));
}

#[test]
fn setup_openrc_service() {
    let mut h = Home::new("openrc");
    h.init = "openrc";
    let o = h.run(&["setup"], "\n\n\n\n\n\n\n\n\n\n\n\nlong enough\nlong enough\nn\ny\n");
    let out = text(&o);
    assert!(o.status.success(), "{out}");
    if Path::new("/etc/user/init.d/seimei").exists() {
        // This machine's own service comes first: setup leaves it alone and writes nothing.
        assert!(out.contains("/etc/user/init.d/seimei exists"), "{out}");
        assert!(!h.exists("cfg/rc/init.d/seimei") && !h.exists("services.log"));
        return;
    }
    let script = h.read("cfg/rc/init.d/seimei");
    assert!(script.starts_with("#!/sbin/openrc-run\n"), "{script}");
    assert!(script.contains(&format!("command=\"{}\"", env!("CARGO_BIN_EXE_seimei"))), "{script}");
    assert!(script.contains("command_args=\"serve\"") && script.contains("usr1()"), "{script}");
    assert!(script.contains("retry=\"TERM/15/KILL/5\""), "a hung stop is killed: {script}");
    let mode = std::fs::metadata(h.base.join("cfg/rc/init.d/seimei")).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o755);
    assert_eq!(h.read("services.log"), "rc-update --user add seimei default\nrc-service --user seimei start\n");
    assert!(!h.exists("cfg/systemd"), "no systemd unit");
}

#[test]
fn screen_password() {
    let h = Home::new("screen");
    let o = h.run(&["screen-password"], "pass word 1\npass word 1\n");
    assert!(o.status.success(), "{}", text(&o));
    let f = h.base.join("data/seimei/unlock");
    assert_eq!(std::fs::read_to_string(&f).unwrap(), "pass word 1");
    assert_eq!(std::fs::metadata(&f).unwrap().permissions().mode() & 0o777, 0o600);
    let o = h.run(&["screen-password"], "one\ntwo\n");
    assert!(!o.status.success() && text(&o).contains("differ"));
    let o = h.run(&["screen-password"], "caf\u{e9}\ncaf\u{e9}\n");
    assert!(!o.status.success() && text(&o).contains("printable ASCII"));
    let o = h.run(&["screen-password", "--clear"], "");
    assert!(o.status.success() && !f.exists());
}

#[test]
fn help_lists_the_commands() {
    let out = Command::new(env!("CARGO_BIN_EXE_seimei")).arg("--help").output().unwrap();
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(out.status.success(), "{out:?}");
    for c in ["setup", "update", "passwd", "lockdown", "pair"] {
        assert!(text.contains(c), "{c}: {text}");
    }
    let bad = Command::new(env!("CARGO_BIN_EXE_seimei")).arg("--nope").output().unwrap();
    assert_eq!(bad.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&bad.stderr).contains("seimei --help"));
}

#[test]
fn setup_browser_host() {
    let h = Home::new("browser");
    std::fs::create_dir_all(h.base.join(".librewolf")).unwrap();
    std::fs::create_dir_all(h.base.join(".config/chromium")).unwrap();
    // port, reach, about, plan, worker_perms, terminal; plugins: only the browser; the password twice, no bridge, no start.
    let answers = "\n\n\n\n\n\nn\ny\nn\nn\nn\nn\nlong enough\nlong enough\nn\nn\n";
    let o = h.run(&["setup"], answers);
    let out = text(&o);
    assert!(o.status.success(), "{out}");
    let script = h.base.join("data/seimei/browser-host");
    assert!(h.read("data/seimei/browser-host").contains(&format!("{} browser-host", env!("CARGO_BIN_EXE_seimei"))));
    assert_eq!(std::fs::metadata(&script).unwrap().permissions().mode() & 0o777, 0o700);
    for dir in [".mozilla", ".librewolf"] {
        let m: serde_json::Value =
            serde_json::from_str(&h.read(&format!("{dir}/native-messaging-hosts/seimei.json"))).unwrap();
        assert_eq!(m["path"].as_str(), Some(script.to_str().unwrap()), "{dir}");
        assert_eq!(m["allowed_extensions"][0].as_str(), Some("seimei@hisamiowo.xyz"));
    }
    assert!(!h.exists(".config/mozilla/native-messaging-hosts"), "only where a profile is");
    let m: serde_json::Value =
        serde_json::from_str(&h.read(".config/chromium/NativeMessagingHosts/seimei.json")).unwrap();
    assert_eq!(m["path"].as_str(), Some(script.to_str().unwrap()));
    assert_eq!(m["allowed_origins"][0].as_str(), Some("chrome-extension://kcccbpncfdoejafmognmlmhhpolcndif/"));
    assert!(!h.exists(".config/google-chrome/NativeMessagingHosts"), "only where a profile is");
    let ext: serde_json::Value = serde_json::from_str(&h.read("data/seimei/chromium-extension/manifest.json")).unwrap();
    assert_eq!(ext["manifest_version"].as_i64(), Some(3));
    assert!(
        h.exists("data/seimei/chromium-extension/background.js") && h.exists("data/seimei/chromium-extension/page.js")
    );
    assert!(out.contains("Load unpacked"), "{out}");
    assert!(out.contains("seimei.xpi"), "{out}");

    // A manifest of another install stays as it is.
    std::fs::write(h.base.join(".mozilla/native-messaging-hosts/seimei.json"), "{}\n").unwrap();
    let o = h.run(&["setup"], "");
    assert!(text(&o).contains("exists (another install"), "{}", text(&o));
    assert_eq!(h.read(".mozilla/native-messaging-hosts/seimei.json"), "{}\n");
}
