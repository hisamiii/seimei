//! `seimei setup`: first-run onboarding. Existing config, password and service stay untouched so re-runs are safe.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Command;

use seimei_core::auth::{Auth, password_problem};
use seimei_core::util::{OpenOptionsExt, config_file, config_home, data_dir};
use seimei_core::workers::harness;

pub use seimei_core::util::on_path;

const EXAMPLE: &str = include_str!("../../../config.example.toml");
const EXTENSION_ID: &str = "seimei@hisamiowo.xyz";

const TERMINALS: [(&str, &str); 8] = [
    ("kitty", "kitty -d {cwd} --title {title}"),
    ("foot", "foot -D {cwd} -T {title}"),
    ("alacritty", "alacritty --working-directory {cwd} --title {title} -e"),
    ("ghostty", "ghostty --working-directory={cwd} --title={title} -e"),
    ("wezterm", "wezterm start --cwd {cwd} --"),
    ("gnome-terminal", "gnome-terminal --working-directory={cwd} --title={title} --"),
    ("konsole", "konsole --workdir {cwd} -p tabtitle={title} -e"),
    ("xfce4-terminal", "xfce4-terminal --working-directory={cwd} -T {title} -x"),
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AgentPreset {
    pub name: &'static str,
    pub bins: &'static [&'static str],
    pub command: &'static str,
    pub args: &'static [&'static str],
    pub protocol: Option<&'static str>,
}

const AGENT_PRESETS: [AgentPreset; 4] = [
    AgentPreset { name: "agy", bins: &["agy"], command: "agy", args: &["acp"], protocol: None },
    AgentPreset { name: "codex", bins: &["codex"], command: "codex", args: &["app-server"], protocol: Some("codex") },
    AgentPreset { name: "vibe", bins: &["vibe-acp", "vibe"], command: "vibe-acp", args: &[], protocol: None },
    AgentPreset { name: "dsh", bins: &["dsh"], command: "dsh", args: &["--profile", "acp"], protocol: None },
];

pub fn terminal_default(env_terminal: Option<&str>, installed: impl Fn(&str) -> bool) -> &'static str {
    let named = env_terminal.and_then(|t| Path::new(t).file_name()).and_then(|n| n.to_str());
    let find = |pred: &dyn Fn(&str) -> bool| TERMINALS.iter().find(|(n, _)| pred(n)).map(|(_, c)| *c);
    named.and_then(|n| find(&|x| x == n)).or_else(|| find(&installed)).unwrap_or(TERMINALS[0].1)
}

pub fn remote_control_text(password: &str) -> String {
    format!(
        "# seimei's kitty remote control: only reading the screen and typing, with this password.\n\
         remote_control_password \"{password}\" ls send-text send-key get-text\n"
    )
}

fn fail(msg: &str) -> ! {
    eprintln!("seimei: {msg}");
    std::process::exit(2)
}
fn home_dir() -> PathBuf {
    PathBuf::from(std::env::var_os("HOME").unwrap_or_default())
}
fn all_ok(cmds: &[&[&str]]) -> bool {
    cmds.iter().all(|c| Command::new(c[0]).args(&c[1..]).status().is_ok_and(|s| s.success()))
}
fn read_toml(path: &Path) -> toml::Table {
    std::fs::read_to_string(path).ok().and_then(|s| s.parse().ok()).unwrap_or_default()
}

fn write_file(path: &Path, text: &str, mode: u32) {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).unwrap_or_else(|e| fail(&format!("{}: {e}", dir.display())));
    }
    let w = std::fs::OpenOptions::new().write(true).create(true).truncate(true).mode(mode).open(path);
    if let Err(e) = w.and_then(|mut f| f.write_all(text.as_bytes())) {
        fail(&format!("{}: {e}", path.display()));
    }
}

fn ask(question: &str, default: &str) -> String {
    if default.is_empty() {
        eprint!("{question}: ");
    } else {
        eprint!("{question} [{default}]: ");
    }
    let _ = std::io::stderr().flush();
    let mut line = String::new();
    if std::io::stdin().read_line(&mut line).unwrap_or(0) == 0 && default.is_empty() {
        fail("no answer (stdin closed)");
    }
    match line.trim() {
        "" => default.into(),
        a => a.into(),
    }
}

fn yes(question: &str, default: bool) -> bool {
    let shown = if default { "Y/n" } else { "y/N" };
    let a = ask(question, shown);
    if a == shown {
        default
    } else {
        match a.to_lowercase().chars().next() {
            Some('y') => true,
            Some('n') => false,
            _ => default,
        }
    }
}

fn ask_choice<'a>(prompt: &str, choices: &[&'a str], default: &'a str) -> &'a str {
    loop {
        let ans = ask(prompt, default).to_lowercase();
        if let Some(&c) = choices.iter().find(|&&c| c == ans) {
            return c;
        }
        println!("Pick one of: {}.", choices.join(", "));
    }
}

fn tailnet_name() -> Option<String> {
    let out = Command::new("tailscale").args(["status", "--json"]).output().ok().filter(|o| o.status.success())?;
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).ok()?;
    (v["BackendState"] == "Running")
        .then(|| v["Self"]["DNSName"].as_str())?
        .map(|n| n.trim_end_matches('.').to_string())
        .filter(|n| !n.is_empty())
}

pub fn reach_origin(answer: &str, port: u16, tailnet: Option<&str>) -> Result<String, String> {
    match answer.trim() {
        "tailscale" | "t" => tailnet
            .map(|n| format!("https://{n}"))
            .ok_or_else(|| "tailscale is not running here: start it and log in, or give an https address.".into()),
        "local" | "l" => Ok(format!("http://localhost:{port}")),
        a if a.starts_with("https://") || a.starts_with("http://") => Ok(a.trim_end_matches('/').to_string()),
        "" => Err("Pick one: tailscale, an https address, or local.".into()),
        a => Err(format!("{a} is not tailscale, local or an http(s) address.")),
    }
}

fn older(version: &str, than: (u32, u32)) -> bool {
    let mut n = version.split('.').map(|p| p.parse::<u32>().unwrap_or(0));
    (n.next().unwrap_or(0), n.next().unwrap_or(0)) < than
}

pub fn detected_agents(installed: impl Fn(&str) -> bool) -> Vec<&'static AgentPreset> {
    AGENT_PRESETS.iter().filter(|a| a.bins.iter().any(|b| installed(b))).collect()
}

pub fn agent_preset(name: &str) -> Option<&'static AgentPreset> {
    AGENT_PRESETS.iter().find(|a| a.name == name)
}

fn agent_block(a: &AgentPreset) -> String {
    let q = |s: &str| toml::Value::String(s.into()).to_string();
    let mut s = format!("[agents.{}]\ncommand = {}\n", a.name, q(a.command));
    if !a.args.is_empty() {
        s.push_str(&format!("args = [{}]\n", a.args.iter().map(|x| q(x)).collect::<Vec<_>>().join(", ")));
    }
    if let Some(proto) = a.protocol {
        s.push_str(&format!("protocol = {}\n", q(proto)));
    }
    s
}

pub fn plan_lines(plan: &str) -> &'static [(&'static str, &'static str)] {
    match plan {
        "pro" => &[
            ("model = ", "model = \"sonnet\""),
            ("compact_window = ", "compact_window = 160000"),
            ("work = ", "work = \"sonnet\""),
            ("context = ", "context = \"200k\""),
        ],
        _ => &[],
    }
}

#[cfg(test)]
pub fn config_text(
    port: u16,
    origin: &str,
    about: &str,
    plan: Option<&str>,
    agent: Option<&AgentPreset>,
    terminal: &str,
    enabled: &[&str],
) -> String {
    config_text_with(port, origin, about, plan, agent, "auto", terminal, enabled)
}

#[allow(clippy::too_many_arguments)]
pub fn config_text_with(
    port: u16,
    origin: &str,
    about: &str,
    plan: Option<&str>,
    agent: Option<&AgentPreset>,
    worker_permissions: &str,
    terminal: &str,
    enabled: &[&str],
) -> String {
    let q = |s: &str| toml::Value::String(s.into()).to_string();
    let keep = |l: &str, new: &str| match l.find('#') {
        Some(at) => format!("{new:<w$}{}", &l[at..], w = at.max(new.len() + 1)),
        None => new.into(),
    };
    let list = enabled.iter().map(|p| q(p)).collect::<Vec<_>>().join(", ");
    let mut out = String::new();
    let mut section = "";
    for line in EXAMPLE.lines() {
        if line == "[asr]"
            && let Some(a) = agent
        {
            out.push_str(&agent_block(a));
            out.push('\n');
        }
        if line.starts_with('[') {
            section = line;
        }
        let set = section == "[sessions]" || (plan.is_some() && matches!(section, "[dispatcher]" | "[models]"));
        let line = match line.strip_prefix("# ") {
            Some(b) if set && b.split_once(" = ").is_some_and(|(k, _)| !k.contains(' ')) => {
                b.replacen("  #", "    #", 1)
            }
            Some(b)
                if matches!(section, "[dispatcher]" | "[workers]")
                    && agent.is_some()
                    && b.starts_with("harness = ") =>
            {
                keep(&b.replacen("  #", "    #", 1), &format!("harness = {}", q(agent.unwrap().name)))
            }
            Some(b) if section == "[workers]" && b.starts_with("permissions = ") => {
                keep(&b.replacen("  #", "    #", 1), &format!("permissions = {}", q(worker_permissions)))
            }
            _ => line.to_string(),
        };
        let line = if let Some((_, new)) = plan.and_then(|p| plan_lines(p).iter().find(|(k, _)| line.starts_with(k))) {
            keep(&line, new)
        } else {
            match line.as_str() {
                l if l.starts_with("# Optional: copy to") => {
                    "# Written by `seimei init`; the example in the source has every option.".into()
                }
                l if l.starts_with("port = ") => l.replacen("port = 8417     ", &format!("port = {port:<9}"), 1),
                l if l.starts_with("origin = ") => {
                    format!("origin = {}{}", q(origin), &l[l.find("    #").unwrap_or(l.len())..])
                }
                l if l.starts_with("about = ") => {
                    format!("about = {}{}", q(about), &l[l.find("    #").unwrap_or(l.len())..])
                }
                l if l.starts_with("terminal = ") => {
                    format!("terminal = {}{}", q(terminal), &l[l.find("   #").unwrap_or(l.len())..])
                }
                "enabled = []" => format!("enabled = [{list}]"),
                _ => line,
            }
        };
        out.push_str(&line);
        out.push('\n');
    }
    out
}

pub fn unit_text(exe: &Path) -> String {
    format!(
        "[Unit]\nDescription=seimei, the phone-driven dispatcher\nAfter=network-online.target\n\
         Wants=network-online.target\n\n[Service]\nExecStart={} serve\n\
         # seimei closes its own agent sessions; anything left gets SIGKILL after it exits.\nKillMode=mixed\n\
         Restart=on-failure\nRestartSec=5\n\n[Install]\nWantedBy=default.target\n",
        exe.display()
    )
}

pub fn openrc_text(exe: &Path) -> String {
    OPENRC.replace("{exe}", &exe.display().to_string())
}

const OPENRC: &str = r#"#!/sbin/openrc-run
# Written by `seimei setup`.

description="seimei, the phone-driven dispatcher"
supervisor=supervise-daemon
directory="${HOME}"
command="{exe}"
command_args="serve"
respawn_delay=5
respawn_max=0
# A stop that hangs ends in SIGKILL, not in a server left running.
retry="TERM/15/KILL/5"
# What it prints; only the user reads it.
output_log="${XDG_STATE_HOME:-${HOME}/.local/state}/seimei/seimei.log"
error_log="$output_log"
# The key binding that ends a turn: rc-service --user seimei usr1
extra_started_commands="usr1"

usr1() {
	ebegin "Sending USR1 to seimei"
	supervise-daemon "${RC_SVCNAME}" --signal USR1
	eend $?
}

# The highest cgroup this user owns. seimei gets a leaf of its own under it: started from a shikigami's command, it
# would sit in another command's cgroup slice, and stopping that command would stop seimei.
user_cgroup() {
	local d top=
	d=$(sed -n 's/^0:://p' /proc/$$/cgroup)
	while [ -n "$d" ] && [ -O "/sys/fs/cgroup$d" ]; do
		top=$d
		d=${d%/*}
	done
	[ -n "$top" ] && echo "/sys/fs/cgroup$top"
}

# Moves this script into the leaf $1 of the user's cgroup.
enter_cgroup() {
	local root
	root=$(user_cgroup) || return 1
	mkdir -p "$root/$1" && echo $$ > "$root/$1/cgroup.procs"
}

start_pre() {
	mkdir -p "${output_log%/*}" && touch "$output_log" && chmod 600 "$output_log"
	enter_cgroup seimei || ewarn "seimei stays in $(sed -n 's/^0:://p' /proc/$$/cgroup)"
	return 0
}

# Whatever outlived the server (agent sessions, after a SIGKILL or a freeze) goes with it.
stop_post() {
	local root i
	root=$(user_cgroup) || return 0
	[ -e "$root/seimei/cgroup.kill" ] || return 0
	# Out of it first: the stop may come from one of seimei's own sessions.
	enter_cgroup seimei-ctl || return 0
	echo 1 > "$root/seimei/cgroup.kill"
	for i in 1 2 3 4 5 6 7 8 9 10; do
		grep -q '^populated 0' "$root/seimei/cgroup.events" && return 0
		sleep 0.5
	done
	ewarn "processes are left in $root/seimei"
	return 0
}
"#;

#[allow(clippy::too_many_arguments)]
fn install_service(
    existing: &[&Path],
    target: &Path,
    text: String,
    mode: Option<u32>,
    how: &str,
    cmds: &[&[&str]],
    status_hint: &str,
) {
    if let Some(have) = existing.iter().copied().find(|p| p.exists()) {
        println!("\n{} exists; leaving it as is.", have.display());
        return;
    }
    write_file(target, &text, mode.unwrap_or(0o644));
    if let Some(m) = mode {
        seimei_core::util::set_mode(target, m).unwrap_or_else(|e| fail(&format!("{}: {e}", target.display())));
    }
    println!("\nWrote {}.", target.display());
    if yes(&format!("Start seimei now and at every login ({how})"), true) {
        println!("{}", if all_ok(cmds) { "seimei is running." } else { status_hint });
    } else {
        println!("Start it later with `{how}`.");
    }
}

fn plugin_on(name: &str) -> Option<toml::Table> {
    let cfg = read_toml(&config_file());
    let plugins = cfg.get("plugins")?.as_table()?;
    plugins
        .get("enabled")?
        .as_array()?
        .iter()
        .any(|n| n.as_str() == Some(name))
        .then(|| plugins.get(name).and_then(|t| t.as_table()).cloned().unwrap_or_default())
}

fn browser_host(state: &Path, exe: &Path) {
    let Some(own) = plugin_on("browser") else { return };
    let id = own.get("extension_id").and_then(|i| i.as_str()).unwrap_or(EXTENSION_ID);
    let home = home_dir();
    let script = state.join("browser-host");
    write_file(
        &script,
        &format!("#!/bin/sh\nexec {} browser-host\n", seimei_core::util::sh_quote(&exe.to_string_lossy())),
        0o700,
    );
    let host =
        serde_json::json!({"name": "seimei", "description": "seimei connector", "type": "stdio", "path": script});
    let mut firefox = host.clone();
    firefox["allowed_extensions"] = serde_json::json!([id]);
    let mut chromium = host;
    chromium["allowed_origins"] =
        serde_json::json!([format!("chrome-extension://{}/", seimei_plugin_browser::CHROMIUM_ID)]);
    let mut dirs = vec![(home.join(".mozilla/native-messaging-hosts"), &firefox)];
    for (p, h) in [
        (".librewolf", ".librewolf/native-messaging-hosts"),
        (".config/mozilla", ".config/mozilla/native-messaging-hosts"),
    ] {
        if home.join(p).is_dir() {
            dirs.push((home.join(h), &firefox));
        }
    }
    let mut chromes = false;
    for p in [
        ".config/google-chrome",
        ".config/chromium",
        ".config/BraveSoftware/Brave-Browser",
        ".config/vivaldi",
        ".config/microsoft-edge",
    ] {
        if home.join(p).is_dir() {
            dirs.push((home.join(p).join("NativeMessagingHosts"), &chromium));
            chromes = true;
        }
    }
    println!();
    for (dir, manifest) in dirs {
        let (manifest, file) = (format!("{manifest}\n"), dir.join("seimei.json"));
        match std::fs::read_to_string(&file) {
            Ok(t) if t == manifest => println!("{} is set up.", file.display()),
            Ok(_) => println!("{} exists (another install of the host); leaving it.", file.display()),
            Err(_) => {
                write_file(&file, &manifest, 0o644);
                println!("Wrote {}.", file.display());
            }
        }
    }
    println!(
        "The browser plugin needs the seimei extension. Firefox: seimei.xpi from the release page, in about:addons, Install Add-on From File."
    );
    if chromes {
        let ext = state.join("chromium-extension");
        for (name, text) in seimei_plugin_browser::CHROMIUM_EXTENSION {
            write_file(&ext.join(name), text, 0o644);
        }
        println!(
            "Chromium browsers: in chrome://extensions turn on Developer mode, then Load unpacked and pick {}. Run setup again after an update to refresh it, then reload the extension there.",
            ext.display()
        );
    }
}

#[cfg(unix)]
fn gnome_extension() {
    let Some(own) = plugin_on("desktop") else { return };
    let gnome = match own.get("backend").and_then(|b| b.as_str()) {
        Some(b) => b == "gnome",
        None => std::env::var("XDG_CURRENT_DESKTOP").is_ok_and(|d| d.contains("GNOME")),
    };
    if !gnome {
        return;
    }
    use seimei_plugin_desktop::gnome::{UUID, install_extension};
    println!();
    match install_extension(&home_dir()) {
        Ok(dir) => println!("Wrote seimei's GNOME Shell extension to {}.", dir.display()),
        Err(e) => {
            println!("seimei's GNOME Shell extension: {e}");
            return;
        }
    }
    let key = ["org.gnome.shell", "enabled-extensions"];
    let list = Command::new("gsettings")
        .arg("get")
        .args(key)
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
        .unwrap_or_default();
    if list.contains(&format!("'{UUID}'")) {
        println!("It is enabled.");
        return;
    }
    let mut names: Vec<&str> = list.split('\'').skip(1).step_by(2).collect();
    names.push(UUID);
    let value = format!("[{}]", names.iter().map(|n| format!("'{n}'")).collect::<Vec<_>>().join(", "));
    if all_ok(&[&["gsettings", "set", key[0], key[1], &value]]) {
        println!("Enabled it; GNOME loads it at your next login (log out and back in).");
    } else {
        println!("Enable it with `gnome-extensions enable {UUID}` after logging out and back in.");
    }
}

fn terminal_bridge(state: &Path) {
    let rc = state.join("kitty-rc.conf");
    if rc.exists() {
        println!("\n{} exists; the kitty bridge is set up.", rc.display());
        return;
    }
    if !on_path("kitty") {
        println!(
            "\nNo kitty here: messages from the page to your own agent sessions go through seimei when supported, and their questions are answered on the server."
        );
        return;
    }
    if !yes(
        "\nkitty found. Let the page type into your agent sessions that run in kitty, and answer their questions",
        true,
    ) {
        return;
    }
    let text = remote_control_text(&seimei_core::util::token_urlsafe(24));
    std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&rc)
        .and_then(|mut f| f.write_all(text.as_bytes()))
        .unwrap_or_else(|e| fail(&format!("{}: {e}", rc.display())));
    println!(
        "Wrote {}. Add these lines to kitty.conf, then open a new kitty window:\n\n  allow_remote_control password\n  listen_on unix:${{XDG_RUNTIME_DIR}}/kitty-{{kitty_pid}}\n  include {}",
        rc.display(),
        rc.display()
    );
}

fn ask_plan() -> String {
    println!(
        "\nYour Claude plan sets the defaults: max (opus, up to 1m of context) or pro (sonnet and 200k, so the 5-hour window lasts). Other plans and API keys: pick the closer one and edit [models] later."
    );
    ask_choice("Plan", &["max", "pro"], "max").into()
}

pub fn run(read_secret: impl Fn(&str) -> String, builtins: &[seimei_core::plugins::Factory]) {
    println!("seimei setup: what is already set up stays as it is.\n");
    let others = detected_agents(on_path);
    let have_default = match harness::version() {
        None if others.is_empty() => {
            println!(
                "Warning: Claude Code was not found, and no ACP/Codex CLI (agy, codex, vibe, dsh) is on PATH. Install Claude Code (https://claude.com/claude-code) or configure an agent under [agents] in config.toml before starting seimei."
            );
            false
        }
        None => {
            println!(
                "Claude Code was not found; found {}.",
                others.iter().map(|a| a.name).collect::<Vec<_>>().join(", ")
            );
            false
        }
        Some(v) if older(&v, harness::TESTED) => {
            println!(
                "Claude Code {v} found; seimei is tested on {}.{} and later, so update it if something fails.",
                harness::TESTED.0,
                harness::TESTED.1
            );
            true
        }
        Some(v) => {
            println!("Claude Code {v} found. seimei uses its login: log in with `claude` if you have not.");
            true
        }
    };

    let cfg_path = config_file();
    let origin = if cfg_path.exists() {
        println!("\n{} exists; leaving it as is.", cfg_path.display());
        let cfg = read_toml(&cfg_path);
        let srv = cfg.get("server").and_then(|s| s.as_table());
        let port = srv.and_then(|s| s.get("port")).and_then(|p| p.as_integer()).unwrap_or(8417);
        srv.and_then(|s| s.get("origin"))
            .and_then(|o| o.as_str())
            .map_or(format!("http://localhost:{port}"), String::from)
    } else {
        println!();
        let port: u16 = loop {
            match ask("Port", "8417").parse() {
                Ok(p) => break p,
                Err(_) => println!("A port is a number up to 65535."),
            }
        };
        let tailnet = tailnet_name();
        println!(
            "\nHow will your phone reach this machine? seimei listens on this machine only; the phone needs HTTPS in front of it (passkeys and notifications too). docs/reach.md has the steps.\n  tailscale: `tailscale serve` on your tailnet{}\n  an https address you set up: a Cloudflare tunnel or a reverse proxy\n  local: this machine's browser only, for trying seimei out",
            tailnet.as_deref().map(|n| format!(" (found: https://{n})")).unwrap_or_default()
        );
        let origin = loop {
            match reach_origin(
                &ask("Reach", if tailnet.is_some() { "tailscale" } else { "" }),
                port,
                tailnet.as_deref(),
            ) {
                Ok(o) => break o,
                Err(e) => println!("{e}"),
            }
        };
        if origin.ends_with(".ts.net") {
            println!(
                "Then run once: tailscale serve --bg {port}  (the first time it may ask you to turn on HTTPS for the tailnet)"
            );
        } else if origin.starts_with("http://") && !origin.starts_with("http://localhost") {
            println!(
                "Without https, passkeys and notifications do not work, and the password crosses the network in clear."
            );
        }
        let about = ask("How should the prompts call this machine (e.g. \"desktop, a Linux workstation\")", "computer");
        let (plan, agent) = match (have_default, others.as_slice()) {
            (true, []) => (Some(ask_plan()), None),
            (false, []) => (None, None),
            (false, [a]) => {
                println!("\nUsing {} as the dispatcher and shikigami harness.", a.name);
                (None, Some(*a))
            }
            _ => {
                let mut choices: Vec<&str> =
                    have_default.then_some(harness::KIND).into_iter().chain(others.iter().map(|a| a.name)).collect();
                choices.dedup();
                println!("\nAgent harness to run the dispatcher and shikigami ({}).", choices.join(", "));
                let picked = ask_choice("Harness", &choices, choices[0]);
                if picked == harness::KIND { (Some(ask_plan()), None) } else { (None, agent_preset(picked)) }
            }
        };
        if agent.is_some_and(|a| a.name == "dsh") {
            println!("Note: for dsh, add contrib/dsh/ to its acp profile (see contrib/dsh/cordis.patch.yml).");
        }
        println!(
            "\nWorker permissions ([workers] permissions):\n  auto   - workspace-autonomous inside worker cwd/worktree; prompts on destructive or external actions (default)\n  bypass - recommended for hands-off multi-agent orchestration (no approval prompts; deny_paths still apply)\n  ask    - prompt before worker edits and commands"
        );
        let worker_perms =
            ask_choice("Worker permissions (auto/bypass/ask)", &seimei_core::permissions::WORKER_PERMISSIONS, "auto");
        println!(
            "\nA session you take over from a shikigami opens in a terminal here ({{cwd}} and {{title}} filled in)."
        );
        let terminal = ask("Terminal", terminal_default(std::env::var("TERMINAL").ok().as_deref(), on_path));
        println!(
            "\nPlugins: tool groups on top of the core, each with its own cards. You can change them in config later."
        );
        let enabled: Vec<&str> = builtins
            .iter()
            .filter(|f| {
                yes(
                    &format!(
                        "  {}: {}; needs {}{}. Enable",
                        f.name,
                        f.what,
                        f.needs,
                        if (f.found)() { " (found)" } else { "" }
                    ),
                    false,
                )
            })
            .map(|f| f.name)
            .collect();
        write_file(
            &cfg_path,
            &config_text_with(port, &origin, &about, plan.as_deref(), agent, worker_perms, &terminal, &enabled),
            0o644,
        );
        println!("Wrote {}.", cfg_path.display());
        origin
    };

    let state = data_dir();
    std::fs::create_dir_all(&state).unwrap_or_else(|e| fail(&format!("{}: {e}", state.display())));
    let auth = Auth::new(&state, &origin);
    if auth.has_password() {
        println!("\nA password is set; `seimei passwd` changes it.");
    } else {
        println!("\nThe password for the web page and the phone's first login (at least 8 characters).");
        loop {
            let pw = read_secret("Password: ");
            if let Some(problem) = password_problem(&pw) {
                println!("{problem}");
                continue;
            }
            if read_secret("Again: ") != pw {
                println!("The two entries differ.");
                continue;
            }
            auth.set_password(&pw);
            println!("Password set.");
            break;
        }
    }

    terminal_bridge(&state);
    let exe = std::env::current_exe().unwrap_or_else(|e| fail(&format!("this binary: {e}")));
    browser_host(&state, &exe);
    #[cfg(unix)]
    gnome_extension();

    if seimei_core::util::systemd() {
        let unit = config_home().join("systemd/user/seimei.service");
        install_service(
            &[&unit],
            &unit,
            unit_text(&exe),
            None,
            "systemctl --user enable --now seimei",
            &[&["systemctl", "--user", "daemon-reload"], &["systemctl", "--user", "enable", "--now", "seimei"]],
            "systemctl failed; see `systemctl --user status seimei`.",
        );
    } else if on_path("rc-service") {
        let script = config_home().join("rc/init.d/seimei");
        install_service(
            &[&script, Path::new("/etc/user/init.d/seimei")],
            &script,
            openrc_text(&exe),
            Some(0o755),
            "rc-update --user add seimei default; rc-service --user seimei start",
            &[&["rc-update", "--user", "add", "seimei", "default"], &["rc-service", "--user", "seimei", "start"]],
            "rc-service failed; see `rc-service --user seimei status`.",
        );
    } else {
        println!("\nNo systemd or OpenRC here: start `{} serve` at login yourself.", exe.display());
    }
    println!(
        "\nOpen {origin} and log in. For the phone: install the app, then run `seimei pair` and type the code into it."
    );
}

#[cfg(test)]
mod tests {
    use super::reach_origin;

    #[test]
    fn reach_answers() {
        let ts = Some("box.tail1234.ts.net");
        assert_eq!(reach_origin("tailscale", 8417, ts).unwrap(), "https://box.tail1234.ts.net");
        assert!(reach_origin("tailscale", 8417, None).is_err());
        assert_eq!(reach_origin("local", 9000, ts).unwrap(), "http://localhost:9000");
        assert_eq!(reach_origin(" https://seimei.example.net/ ", 8417, None).unwrap(), "https://seimei.example.net");
        assert!(reach_origin("", 8417, ts).is_err() && reach_origin("seimei.example.net", 8417, ts).is_err());
    }

    #[test]
    fn the_openrc_script_parses_and_empties_its_cgroup_on_stop() {
        let script = super::openrc_text(std::path::Path::new("/opt/seimei/bin/seimei"));
        assert!(script.contains("command=\"/opt/seimei/bin/seimei\"\n"), "{script}");
        assert!(script.contains("start_pre()") && script.contains("enter_cgroup seimei ||"), "{script}");
        assert!(script.contains("stop_post()") && script.contains("/seimei/cgroup.kill"), "{script}");
        let check = std::process::Command::new("sh").args(["-n", "-c", &script]).output().unwrap();
        assert!(check.status.success(), "{}", String::from_utf8_lossy(&check.stderr));
    }

    #[test]
    fn the_terminal_is_detected_and_written() {
        use super::terminal_default as t;
        assert_eq!(t(Some("/usr/bin/foot"), |_| false), "foot -D {cwd} -T {title}");
        assert_eq!(t(Some("st"), |n| n == "konsole"), "konsole --workdir {cwd} -p tabtitle={title} -e");
        assert_eq!(t(None, |_| false), "kitty -d {cwd} --title {title}");
        let cfg =
            super::config_text(8417, "http://localhost:8417", "pc", Some("pro"), None, "foot -D {cwd} -T {title}", &[]);
        let parsed: toml::Table = cfg.parse().unwrap();
        assert!(seimei_core::config::validate_table(&parsed).is_ok());
        assert_eq!(parsed["sessions"]["terminal"].as_str(), Some("foot -D {cwd} -T {title}"));
        assert_eq!(parsed["dispatcher"]["model"].as_str(), Some("sonnet"));
        assert_eq!(parsed["dispatcher"]["compact_window"].as_integer(), Some(160000));
        assert_eq!(parsed["models"]["work"].as_str(), Some("sonnet"));
        assert_eq!(parsed["models"]["context"].as_str(), Some("200k"));
        assert!(cfg.contains("compact_window = 160000             # tokens at which"), "{cfg}");
        let max: toml::Table =
            super::config_text(1, "http://localhost:1", "a", Some("max"), None, "t", &[]).parse().unwrap();
        assert!(seimei_core::config::validate_table(&max).is_ok());
        assert_eq!(max["dispatcher"]["model"].as_str(), Some("opus"));
        assert_eq!(max["models"]["context"].as_str(), Some("1m"));
        let rc = super::remote_control_text("pw");
        assert!(rc.lines().any(|l| l == "remote_control_password \"pw\" ls send-text send-key get-text"), "{rc}");
    }

    #[test]
    fn non_default_harness_config_writes_agents_and_skips_default_models() {
        let found = super::detected_agents(|b| matches!(b, "vibe-acp" | "codex"));
        assert_eq!(found.iter().map(|a| a.name).collect::<Vec<_>>(), vec!["codex", "vibe"]);
        for name in ["agy", "codex", "vibe", "dsh"] {
            let preset = super::agent_preset(name).unwrap();
            let cfg = super::config_text(8417, "https://box.tail1234.ts.net", "box", None, Some(preset), "kitty", &[]);
            let parsed: toml::Table = cfg.parse().unwrap();
            let valid = seimei_core::config::validate_table(&parsed).unwrap_or_else(|e| panic!("{name}: {e:?}\n{cfg}"));
            assert_eq!(parsed["dispatcher"]["harness"].as_str(), Some(name), "{name}");
            assert_eq!(parsed["workers"]["harness"].as_str(), Some(name), "{name}");
            assert_eq!(parsed["workers"]["permissions"].as_str(), Some("auto"), "{name}");
            assert!(parsed["dispatcher"].get("model").is_none(), "{name} should not set default model:\n{cfg}");
            assert!(parsed["dispatcher"].get("effort").is_none(), "{name} should not set effort:\n{cfg}");
            assert!(parsed["models"].as_table().unwrap().is_empty(), "{name} should leave [models] commented:\n{cfg}");
            let agents = seimei_core::workers::agents_from(valid.agents.as_ref());
            let a = agents.get(name).unwrap_or_else(|| panic!("missing [agents.{name}]:\n{cfg}"));
            assert_eq!(a.command, preset.command);
            assert_eq!(a.args, preset.args.iter().map(|s| (*s).to_string()).collect::<Vec<_>>());
            assert_eq!(a.protocol, preset.protocol.unwrap_or("acp"));
        }
        let empty = super::config_text(8417, "http://localhost:8417", "box", None, None, "kitty", &[]);
        let parsed: toml::Table = empty.parse().unwrap();
        assert!(seimei_core::config::validate_table(&parsed).is_ok());
        assert!(parsed["dispatcher"].get("model").is_none());
        assert!(parsed["models"].as_table().unwrap().is_empty());
    }
}
