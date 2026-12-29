//! seimei [serve] [--dev] [--no-login] [--model NAME] | setup | update [--check] | version | passwd [--keep-sessions]
//! | passkeys [--clear] | logout-all | lockdown | pair | devices [--revoke ID] | screen-password [--clear] | plugin NAME | mcp | browser-host

mod setup;
mod update;

#[cfg(target_os = "linux")]
#[global_allocator]
static ALLOC: tikv_jemallocator::Jemalloc = tikv_jemallocator::Jemalloc;

/// C-ABI `const char *` wrapper so `_rjem_malloc_conf` exports a thin pointer with Sync.
#[cfg(target_os = "linux")]
#[repr(transparent)]
struct MallocConf(*const std::ffi::c_char);

#[cfg(target_os = "linux")]
// SAFETY: points to a static NUL-terminated string read only by jemalloc at startup.
unsafe impl Sync for MallocConf {}

/// Keep jemalloc to one arena, immediate dirty/muzzy decay, no tcache, no THP and no background threads.
#[cfg(target_os = "linux")]
#[used]
#[unsafe(export_name = "_rjem_malloc_conf")]
static MALLOC_CONF: MallocConf = MallocConf(
    c"narenas:1,dirty_decay_ms:0,muzzy_decay_ms:0,tcache:false,thp:never,background_thread:false".as_ptr(),
);

#[cfg(target_os = "linux")]
unsafe extern "C" {
    fn _rjem_mallctl(
        name: *const std::ffi::c_char,
        oldp: *mut std::ffi::c_void,
        oldlenp: *mut libc::size_t,
        newp: *mut std::ffi::c_void,
        newlen: libc::size_t,
    ) -> libc::c_int;
}

/// Purges unused dirty pages across all jemalloc arenas (`MALLCTL_ARENAS_ALL` = 4096).
#[cfg(target_os = "linux")]
fn purge_jemalloc() {
    // SAFETY: arena.4096.purge takes null pointers and is thread-safe in jemalloc.
    unsafe {
        _rjem_mallctl(c"arena.4096.purge".as_ptr(), std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null_mut(), 0);
    }
}

use std::collections::HashSet;
use std::io::Write;
use std::sync::Arc;
use std::time::Duration;

use seimei::BUILTINS;
use seimei_core::auth::Auth;
use seimei_core::dispatcher;
use seimei_core::events::EventLog;
use seimei_core::permissions::configured;
use seimei_core::plugins::Plugins;
use seimei_core::push::{Fcm, Push, WebPush};
use seimei_core::util::{config_file, data_dir};

/// How long a stop waits for the agents to close: each gets 5 s after its stdin closes, then 5 s after a SIGTERM.
const AGENTS_CLOSE: Duration = Duration::from_secs(12);

const COMMANDS: [&str; 16] = [
    "serve",
    "init",
    "setup",
    "update",
    "version",
    "passwd",
    "passkeys",
    "logout-all",
    "lockdown",
    "pair",
    "devices",
    "screen-password",
    "worktrees",
    "plugin",
    "mcp",
    "browser-host",
];

const USAGE: &str = "\
usage: seimei [COMMAND] [OPTIONS]

  (none), serve                 run the server (--dev: port + 1 with its own state; --no-login with --dev)
  --model NAME                  with serve: the dispatcher's model for this run
  init, setup                   first-run onboarding: harness, worker permissions, config, password, service
  update [--check]              install the latest signed release over this binary
  version                       print the version
  passwd [--keep-sessions]      set the password; ends every session unless --keep-sessions
  passkeys [--clear]            list or remove passkeys
  pair                          a pairing code for a phone or watch app
  devices [--revoke ID]         list or unpair paired devices
  logout-all                    end every session
  lockdown                      end every session, remove every passkey, unpair every device
  screen-password [--clear]     the screen lock password the desktop plugin types
  worktrees [list|prune]        list or safely prune merged/stale seimei worktrees (--into REF --target NAME --dry-run --force --delete-branch)
  mcp                           an MCP server for your own agent sessions: show_image and send_file to seimei's chat
  browser-host                  native-messaging host for the browser plugin extension

Config: ~/.config/seimei/config.toml. Docs: docs/config.md in the source.
";

struct Args {
    command: String,
    dev: bool,
    no_login: bool,
    keep_sessions: bool,
    clear: bool,
    /// `seimei update --check`: only say whether there is one.
    check: bool,
    revoke: Option<String>,
    model: Option<String>,
    /// `seimei plugin <name>`: which one.
    plugin: Option<String>,
    /// `seimei worktrees [list|prune]` options.
    wt_action: String,
    wt_into: Option<String>,
    wt_target: Option<String>,
    wt_dry_run: bool,
    wt_force: bool,
    wt_delete_branch: bool,
}

fn args() -> Args {
    let mut a = Args {
        command: "serve".into(),
        dev: false,
        no_login: false,
        keep_sessions: false,
        clear: false,
        check: false,
        revoke: None,
        model: None,
        plugin: None,
        wt_action: "list".into(),
        wt_into: None,
        wt_target: None,
        wt_dry_run: false,
        wt_force: false,
        wt_delete_branch: false,
    };
    let mut it = std::env::args().skip(1);
    while let Some(x) = it.next() {
        match x.as_str() {
            "--dev" => a.dev = true,
            "--no-login" => a.no_login = true,
            "--keep-sessions" => a.keep_sessions = true,
            "--clear" => a.clear = true,
            "--check" => a.check = true,
            "--dry-run" => a.wt_dry_run = true,
            "--force" => a.wt_force = true,
            "--delete-branch" => a.wt_delete_branch = true,
            "--into" => a.wt_into = it.next(),
            "--target" => a.wt_target = it.next(),
            "--version" => a.command = "version".into(),
            "-h" | "--help" | "help" => {
                print!("{USAGE}");
                std::process::exit(0);
            }
            "--revoke" => a.revoke = it.next(),
            "--model" => a.model = it.next(),
            "plugin" => {
                a.command = "plugin".into();
                a.plugin = it.next();
            }
            "list" | "prune" if a.command == "worktrees" => a.wt_action = x,
            c if COMMANDS.contains(&c) => a.command = c.into(),
            other => die(&format!("unknown argument {other}; `seimei --help` lists the commands")),
        }
    }
    a
}

/// What runs a watched command apart from seimei's service, so a restart of seimei does not end it.
fn detach() -> Vec<String> {
    seimei_core::util::detach_argv("seimei-watch")
}

fn die(msg: &str) -> ! {
    eprintln!("seimei: {msg}");
    std::process::exit(2)
}

/// A line from the terminal with echo off (Unix); Windows reads the line with echo on.
fn secret(prompt: &str) -> String {
    eprint!("{prompt}");
    let _ = std::io::stderr().flush();
    let mut line = String::new();
    #[cfg(unix)]
    let mut restore: Option<libc::termios> = None;
    #[cfg(unix)]
    {
        let fd = 0;
        let mut term: libc::termios = unsafe { std::mem::zeroed() };
        if unsafe { libc::tcgetattr(fd, &mut term) } == 0 {
            let mut quiet = term;
            quiet.c_lflag &= !libc::ECHO;
            unsafe { libc::tcsetattr(fd, libc::TCSANOW, &quiet) };
            restore = Some(term);
        }
    }
    let _ = std::io::stdin().read_line(&mut line);
    #[cfg(unix)]
    if let Some(term) = restore {
        unsafe { libc::tcsetattr(0, libc::TCSANOW, &term) };
        eprintln!();
    }
    line.trim_end_matches(['\n', '\r']).to_string()
}

fn date(t: Option<f64>, with_time: bool) -> String {
    let Some(secs) = t else { return "never".into() };
    seimei_core::util::local_time(secs, if with_time { "%Y-%m-%d %H:%M" } else { "%Y-%m-%d" })
}

/// auth.json is there but does not parse: a new password would replace every passkey and phone in it.
fn unreadable(state: &std::path::Path, why: &str) -> String {
    format!(
        "{} does not parse ({why}). Fix it, or move it away to start over with no password, passkeys or phones.",
        state.join("auth.json").display()
    )
}

/// Recovery lives on the server: these never go through the web page.
fn account(auth: &Auth, a: &Args, state: &std::path::Path) {
    if let Some(e) = auth.unreadable() {
        die(&unreadable(state, &e));
    }
    match a.command.as_str() {
        "passwd" => {
            let pw = secret("New seimei password: ");
            if let Some(problem) = seimei_core::auth::password_problem(&pw) {
                die(&problem);
            }
            if secret("Again: ") != pw {
                die("the two entries differ");
            }
            auth.set_password(&pw);
            // A new password usually means the old one leaked: whoever used it is logged out too.
            if a.keep_sessions {
                println!("Password set. Logged-in devices stay logged in; `logout-all` ends them.");
            } else {
                auth.end_all_sessions();
                println!("Password set. All devices signed out (paired devices and passkeys can sign back in).");
            }
        }
        "lockdown" => {
            auth.lockdown();
            println!(
                "Locked down: all sessions ended, passkeys removed, and devices unpaired.\nIf the password may \
                 have leaked, run `seimei passwd` too, then sign in and pair again."
            );
        }
        "logout-all" => {
            auth.end_all_sessions();
            println!("Every device is logged out.");
        }
        "passkeys" => {
            if a.clear {
                auth.clear_passkeys();
                println!("All passkeys removed.");
            }
            let keys = auth.passkeys();
            for k in &keys {
                let name = if k.name.is_empty() { "unnamed" } else { &k.name };
                println!("{name:30} added {}, last used {}", date(Some(k.created), false), date(k.used, true));
            }
            if keys.is_empty() {
                println!("No passkeys.");
            }
        }
        "pair" => {
            let (code, exp) = auth.pair_code();
            let t = date(Some(exp), true);
            println!("Pairing code: {code} (enter in the app before {})", &t[11..]);
        }
        "devices" => {
            if let Some(id) = &a.revoke {
                println!("{}", if auth.revoke(id) { "Revoked.".to_string() } else { format!("No device {id}.") });
            }
            let list = auth.devices();
            for d in &list {
                println!(
                    "{}  {:24} paired {}, last login {}",
                    d["id"].as_str().unwrap_or(""),
                    d["name"].as_str().unwrap_or(""),
                    date(d["created"].as_f64(), false),
                    date(d["used"].as_f64(), true)
                );
            }
            if list.is_empty() {
                println!("No paired devices.");
            }
        }
        "screen-password" => {
            // The desktop plugin's unlock_screen types it; the command lives here, with recovery.
            let path = state.join("unlock");
            if a.clear {
                let _ = std::fs::remove_file(&path);
                println!("Screen password removed; seimei can no longer unlock the screen.");
                return;
            }
            let pw = secret("Your login (screen lock) password: ");
            if pw.is_empty() {
                die("password cannot be empty");
            }
            if secret("Again: ") != pw {
                die("the two entries differ");
            }
            if !pw.chars().all(|c| c.is_ascii_graphic() || c == ' ') {
                die("the unlock tool can only type printable ASCII");
            }
            use seimei_core::util::OpenOptionsExt;
            let f = std::fs::OpenOptions::new().write(true).create(true).truncate(true).mode(0o600).open(&path);
            let written = f.and_then(|mut f| f.write_all(pw.as_bytes()));
            written.unwrap_or_else(|e| die(&format!("{}: {e}", path.display())));
            let _ = seimei_core::util::set_mode(&path, 0o600);
            println!(
                "Saved to {} (only you can read it). seimei types it into the lock screen; it never reaches the model.",
                path.display()
            );
        }
        "worktrees" => {
            let rt = stdio_runtime();
            rt.block_on(worktrees_cli(state, a));
        }
        _ => unreachable!(),
    }
}

async fn worktrees_cli(state: &std::path::Path, a: &Args) {
    use seimei_core::workers::{ACTIVE, Record, worktree};
    let workers_path = state.join("workers.json");
    let mut recs: Vec<Record> = seimei_core::util::read_json(&workers_path)
        .and_then(|v| serde_json::from_value(v).ok())
        .unwrap_or_default();
    let filter = a.wt_target.as_deref().map(str::trim).filter(|s| !s.is_empty());
    let matches_filter = |st: &worktree::WorktreeStatus| -> bool {
        let Some(f) = filter else { return true };
        st.worker_id.as_deref() == Some(f)
            || st.worker_name.as_deref() == Some(f)
            || st.branch == f
            || st.path == f
            || std::path::Path::new(&st.path).file_name().and_then(|n| n.to_str()) == Some(f)
    };
    let mut seen = std::collections::HashSet::new();
    let mut items = Vec::new();
    for r in &recs {
        let Some(wt) = r.worktree.as_ref().filter(|t| !t.removed) else { continue };
        seen.insert(wt.path.clone());
        let active = ACTIVE.contains(&r.state.as_str()) || matches!(r.state.as_str(), "starting" | "queued");
        let st = worktree::inspect(
            wt,
            Some(r.id.clone()),
            Some(r.name.clone()),
            Some(r.state.clone()),
            active,
            a.wt_into.as_deref(),
        )
        .await;
        if matches_filter(&st) {
            items.push(st);
        }
    }
    let wt_root = state.join("worktrees");
    if let Ok(rd) = std::fs::read_dir(&wt_root) {
        let mut dirs: Vec<std::path::PathBuf> = rd.flatten().map(|e| e.path()).filter(|p| p.is_dir()).collect();
        dirs.sort();
        for dir in dirs {
            let pstr = dir.display().to_string();
            if seen.contains(&pstr) {
                continue;
            }
            if let Some(st) = worktree::inspect_orphan_dir(&dir, a.wt_into.as_deref()).await
                && matches_filter(&st)
            {
                items.push(st);
            }
        }
    }

    if a.wt_action != "prune" {
        println!("{}", worktree::format_list(&items));
        return;
    }

    let mut changed = false;
    let mut had_err = false;
    for item in items {
        let label = match (&item.worker_name, &item.worker_id) {
            (Some(n), Some(id)) => format!("{n} ({id}, {})", item.branch),
            _ => format!("{} ({})", item.path, item.branch),
        };
        if item.active_worker || (!item.prunable && !a.wt_force) {
            println!("skip  {label}: {}", item.reason);
            continue;
        }
        if a.wt_dry_run {
            println!("would prune {label}: {} ({})", item.path, item.reason);
            continue;
        }
        let wt = worktree::Worktree {
            path: item.path.clone(),
            repo: item.repo.clone(),
            branch: item.branch.clone(),
            removed: false,
        };
        match worktree::remove(&wt, a.wt_force).await {
            Ok(()) => {
                if let Some(wid) = item.worker_id.as_deref()
                    && let Some(rec) = recs.iter_mut().find(|r| r.id == wid)
                {
                    if let Some(t) = rec.worktree.as_mut() {
                        t.removed = true;
                    }
                    changed = true;
                }
                let mut note = format!("pruned {label}: {}", item.path);
                if a.wt_delete_branch && !item.branch.is_empty() && item.branch != "HEAD" {
                    match worktree::delete_branch(std::path::Path::new(&item.repo), &item.branch, a.wt_force).await {
                        Ok(()) => note.push_str(&format!(" (deleted branch {})", item.branch)),
                        Err(e) => note.push_str(&format!(" (branch kept: {e})")),
                    }
                }
                println!("{note}");
            }
            Err(e) => {
                eprintln!("error {label}: {e}");
                had_err = true;
            }
        }
    }
    if changed {
        seimei_core::util::save_json(&workers_path, &recs);
    }
    if had_err {
        std::process::exit(1);
    }
}

use seimei_core::config::Config;

fn runtime(workers: usize) -> tokio::runtime::Runtime {
    // Cap async threads, keep blocking stacks lean, and retire idle blocking threads quickly so bursts do not starve or bloat RSS.
    tokio::runtime::Builder::new_multi_thread()
        .worker_threads(workers)
        .max_blocking_threads(16)
        .thread_keep_alive(Duration::from_secs(5))
        .thread_stack_size(512 * 1024)
        .enable_all()
        .build()
        .expect("a runtime")
}

fn stdio_runtime() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_current_thread().enable_all().build().expect("a runtime")
}

fn main() {
    #[cfg(target_os = "linux")]
    seimei_core::util::on_trim(purge_jemalloc);
    let a = args();
    if a.command == "plugin" {
        // The agent's CLI starts it for a session: an MCP server on stdin and stdout.
        let name = a.plugin.clone().unwrap_or_else(|| die("usage: seimei plugin NAME"));
        let rt = stdio_runtime();
        return rt.block_on(seimei_core::plugins::serve_stdio(&name, &BUILTINS)).unwrap_or_else(|e| die(&e));
    }
    if a.command == "mcp" {
        // One of the user's own agent sessions starts it: its process tree tells seimei which session it is.
        let rt = stdio_runtime();
        return rt.block_on(seimei_core::plugins::serve_stdio("session", &BUILTINS)).unwrap_or_else(|e| die(&e));
    }
    if a.command == "browser-host" {
        return seimei_plugin_browser::host::run();
    }
    if matches!(a.command.as_str(), "init" | "setup") {
        return setup::run(secret, &BUILTINS);
    }
    if a.command == "version" {
        return println!("seimei {}", env!("CARGO_PKG_VERSION"));
    }
    let cfg: Config = std::fs::read_to_string(config_file())
        .ok()
        .map(|s| toml::from_str(&s).unwrap_or_else(|e| die(&format!("config.toml: {e}"))))
        .unwrap_or_default();
    seimei_core::plan::set(seimei_core::plan::from_config(cfg.models.as_ref()));
    let mut port = cfg.server.port;
    let brand = seimei_core::brand::normalize(cfg.server.name.as_deref());
    // The address phones and browsers use (also the passkey domain): set it when seimei sits behind a tunnel.
    let origin = cfg.server.origin.clone().unwrap_or(format!("http://localhost:{port}"));
    let state = if a.dev { data_dir().join("dev") } else { data_dir() };
    std::fs::create_dir_all(&state).unwrap_or_else(|e| die(&format!("{}: {e}", state.display())));
    // The chat, notes and board are the user's only, also on older installs made 755.
    for dir in [data_dir(), state.clone()] {
        seimei_core::util::set_mode(&dir, 0o700).unwrap_or_else(|e| die(&format!("{}: {e}", dir.display())));
    }

    if a.command == "update" {
        return update::run(a.check, &state);
    }
    if a.command != "serve" {
        return account(&Auth::with_brand(&state, &origin, &brand), &a, &state);
    }
    // `[server] web = false`: the plugins without the phone server.
    let web_on = cfg.server.web;

    let (origins, auth): (HashSet<String>, Option<Arc<Auth>>) = if a.dev {
        port += 1;
        let origins = [format!("http://localhost:{port}"), format!("http://127.0.0.1:{port}")].into();
        // The login stays on unless --no-login (any local process could drive a login-free server).
        let auth =
            (!a.no_login).then(|| Arc::new(Auth::with_brand(&state, &format!("http://localhost:{port}"), &brand)));
        eprintln!(
            "WARNING seimei: DEV MODE ({}): http://localhost:{port}, state in {}",
            if auth.is_some() { "login on" } else { "no login" },
            state.display()
        );
        (origins, auth)
    } else {
        let auth = Arc::new(Auth::with_brand(&state, &origin, &brand));
        if let Some(e) = auth.unreadable() {
            die(&unreadable(&state, &e));
        }
        if !auth.has_password() {
            die("no password yet, run `seimei passwd` first");
        }
        ([origin.clone()].into(), Some(auth))
    };
    // Bind the port first: a second server (a respawn while one runs) must stop here, before it replaces the plugin sockets, writes the event log or resumes the running server's shikigami.
    let workers = std::thread::available_parallelism().map_or(2, |n| n.get().min(2));
    let rt = runtime(workers);
    let listener = web_on.then(|| {
        rt.block_on(tokio::net::TcpListener::bind(("127.0.0.1", port)))
            .unwrap_or_else(|e| die(&format!("port {port}: {e}")))
    });
    let events = Arc::new(EventLog::open(&state.join("events.jsonl")).unwrap_or_else(|e| die(&format!("events: {e}"))));
    let push = Push::with_brand(
        events.clone(),
        auth.clone(),
        Fcm::new(data_dir().join("firebase/service-account.json")),
        WebPush::new(state.join("push-vapid.pem"), &origin),
        &brand,
    );
    let hooks = seimei_core::hooks::HookDispatcher::from_toml(cfg.notify.as_ref(), cfg.hooks.as_ref());
    if !hooks.is_empty() {
        push.set_hooks(hooks);
    }
    if let Some(auth) = &auth {
        let (ev, p) = (events.clone(), push.clone());
        auth.set_alarm(Box::new(move |title, text| seimei_server::App::alarm(&ev, &p, title, text)));
    }
    // The web UI is built in; SEIMEI_WEB serves a folder instead (to try page edits without a build).
    let web = std::env::var_os("SEIMEI_WEB").map(std::path::PathBuf::from);
    let mut disp = cfg.dispatcher.clone();
    if let Some(m) = &a.model {
        disp.insert("model".into(), toml::Value::String(m.clone()));
    }
    let about = cfg.host.about.as_str();
    let disp = dispatcher::Config::new(&disp, &configured(&cfg.approvals, "dispatcher"), about, a.dev);
    let (disp_harness, disp_model) = (disp.harness.clone(), disp.model.clone());
    let plugins = Arc::new(Plugins::load(&cfg.plugins, &state, &BUILTINS).about(about));
    if let Some(l) = &listener
        && let Ok(addr) = l.local_addr()
    {
        plugins.set_http_base(format!("http://127.0.0.1:{}", addr.port()));
    }
    let asr_toml = cfg.asr.as_ref().or_else(|| cfg.voice.as_ref().and_then(|v| v.get("asr")));
    let setup = seimei_server::Setup {
        events: events.clone(),
        auth,
        origins,
        web,
        state: state.clone(),
        push: push.clone(),
        dispatcher: disp,
        shikigami: seimei_core::permissions::worker_mode(cfg.workers.as_ref(), &cfg.approvals),
        terminal: cfg.sessions.terminal.clone().filter(|t| !t.is_empty()).unwrap_or_else(|| {
            setup::terminal_default(std::env::var("TERMINAL").ok().as_deref(), setup::on_path).into()
        }),
        plugins,
        asr: Some(seimei_core::asr::Asr::new(seimei_core::asr::Config::from_toml(asr_toml), &state)),
        voice: seimei_core::voice::Config::from_toml(cfg.voice.as_ref()),
        theme: seimei_core::theme::Config::from_toml(cfg.theme.as_ref()),
    };
    let app = Arc::new(seimei_server::App::new(setup).unwrap_or_else(|e| die(&format!("workers: {e}"))));
    let agents = seimei_core::workers::agents_from(cfg.agents.as_ref());
    let worker_harness = cfg
        .workers
        .as_ref()
        .and_then(|w| w.get("harness"))
        .and_then(|v| v.as_str())
        .map(seimei_core::harness::canonical_id)
        .filter(|h| !h.is_empty())
        .map(String::from);
    let worker_brief_prefix = cfg
        .workers
        .as_ref()
        .and_then(|w| w.get("brief_prefix"))
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(String::from);
    app.usage.set_primary(&seimei_core::usage::harness_key(Some(&disp_harness), Some(&agents)));
    let usage_cfg = seimei_core::usage::usage_config_from(
        &disp_harness,
        worker_harness.as_deref(),
        &agents,
        cfg.usage.as_ref(),
    );
    app.usage.configure(usage_cfg);
    if app.usage.is_harness_active(seimei_core::agy::KIND)
        && !app.usage.has_command(seimei_core::agy::KIND)
        && let Some(poll) = seimei_core::agy::quota_config(&disp_harness, &disp_model, worker_harness.as_deref(), &agents)
    {
        app.usage.enable_agy(poll);
    }
    let _ = app.pool.agents.set(agents);
    if let Some(h) = worker_harness {
        let _ = app.pool.default_harness.set(h);
    }
    if let Some(prefix) = worker_brief_prefix {
        let _ = app.pool.brief_prefix.set(prefix);
    }
    let _ = app.pool.deny_paths.set(seimei_core::permissions::deny_paths(&cfg.approvals));
    let _ = app.pool.locks.set(seimei_core::workers::locks_from(cfg.locks.as_ref()));
    let _ = app.watches.detach.set(detach());
    let restart_cmd = cfg.server.restart_command.clone().filter(|c| !c.trim().is_empty());
    wire(&app);

    rt.block_on(async move {
        app.approvals.startup();
        events.close_open_tools("Interrupted by a restart");
        // Wire plugins and serve HTTP before launching any agent so `/_mcp/{plugin}` and plugins.sock are live at boot.
        seimei::link(&app.pool.plugins);
        let (pool, disp) = (app.pool.clone(), app.dispatcher.clone());
        app.pool.plugins.start(Arc::new(seimei_core::plugins::Host {
            state: state.clone(),
            dev: a.dev,
            events: events.clone(),
            approvals: app.approvals.clone(),
            notify: Box::new(move |line, urgent, key| pool.notify(line, urgent, Some(key))),
            note: Box::new(move |t| disp.note(t, None)),
        }));
        if let Some(sock) = app.pool.plugins.bind_socket() {
            tokio::spawn(app.pool.plugins.clone().listen_on(sock, app.approvals.clone()));
        }
        let stop = {
            let app = app.clone();
            async move {
                #[cfg(unix)]
                {
                    let mut term = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()).unwrap();
                    tokio::select! {
                        _ = term.recv() => {},
                        _ = tokio::signal::ctrl_c() => {},
                    }
                }
                #[cfg(not(unix))]
                {
                    let _ = tokio::signal::ctrl_c().await;
                }
                // A reply cut off mid-stream would vanish without a word.
                if app.dispatcher.busy() {
                    let text = format!("{} restarted mid-reply; that turn was cut off.", app.brand);
                    let _ = app.events.add(serde_json::json!({"type": "system", "level": "warn", "text": text}));
                }
                // End every open SSE and WebSocket stream so graceful shutdown does not hang on open connections.
                app.shutdown_streams();
                // The agents close as on any session end, so they finish their transcripts; dropped, they would be killed.
                // Reserve part of the close budget for shared ACP daemons so a stuck solo worker cannot skip them.
                let sessions_budget = Duration::from_secs(7);
                let acp_budget = AGENTS_CLOSE.saturating_sub(sessions_budget);
                let _ = tokio::time::timeout(
                    sessions_budget,
                    async { tokio::join!(app.dispatcher.close(), app.pool.close_all()) },
                )
                .await;
                let _ = tokio::time::timeout(acp_budget, app.pool.acp.close_all()).await;
                tokio::spawn(async {
                    tokio::time::sleep(Duration::from_secs(5)).await;
                    std::process::exit(0);
                });
            }
        };
        let server = match listener {
            Some(listener) => {
                let addr = listener.local_addr().ok();
                let router = seimei_server::router(app.clone());
                let handle = tokio::spawn(async move {
                    axum::serve(listener, router).with_graceful_shutdown(stop).await.unwrap();
                });
                if let Some(addr) = addr {
                    wait_http_ready(addr).await;
                }
                handle
            }
            None => tokio::spawn(stop),
        };
        let mid_task = seimei_core::boot::mid_task(&app.pool);
        let resumed = app.pool.startup();
        if seimei_core::boot::rebooted(&state, std::path::Path::new(seimei_core::boot::BOOT_ID)) {
            tokio::spawn(seimei_core::boot::after(app.pool.clone(), app.watches.clone(), mid_task, resumed));
        }
        app.adopter.startup();
        let started_at = seimei_core::util::now();
        tokio::spawn(deploy_note(state.clone(), app.dispatcher.clone(), app.watches.clone(), started_at));
        tokio::spawn(app.dispatcher.clone().run());
        tokio::spawn(app.usage.clone().poll_loop());
        tokio::spawn(app.pool.clone().sweep());
        // Done tasks leave the board a day after they are done, even when nothing else changes it.
        let board = app.board.clone();
        tokio::spawn(async move {
            loop {
                board.lock().unwrap().tidy();
                tokio::time::sleep(Duration::from_secs(600)).await;
            }
        });
        tokio::spawn(app.watcher.clone().run());
        tokio::spawn(seimei_core::sessions::inboxes(app.pool.clone()));
        tokio::spawn(app.watcher.clone().follow());
        if web_on && app.auth.is_some() && cfg.server.adb != 0 {
            // --dev moves it too, as it moves the port.
            tokio::spawn(seimei_server::adb::listen(app.clone(), cfg.server.adb + u16::from(a.dev)));
        }
        if let Some(asr) = app.asr.clone() {
            tokio::spawn(asr.nightly());
            tokio::spawn({
                let (app, state) = (app.clone(), state.clone());
                async move { seimei_server::asr::serve_socket(app, &state).await }
            });
        }
        tokio::spawn(app.watches.clone().run(events.clone()));
        let wake = seimei_core::wake::WakeWatch::new(events.clone(), app.pool.clone());
        tokio::spawn(wake.run(std::time::Duration::from_secs(10)));
        // `systemctl --user kill -s USR1 seimei` from a key binding: end the turn.
        // Windows has no USR1/USR2 signals, so the stop key and the deploy handoff do not exist there.
        #[cfg(unix)]
        {
            let (ev, d, plugins) = (events.clone(), app.dispatcher.clone(), app.pool.plugins.clone());
            tokio::spawn(async move {
                let mut usr1 = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::user_defined1()).unwrap();
                while usr1.recv().await.is_some() {
                    // The plugins stop driving too.
                    let halted = plugins.halt();
                    let halted = if halted.is_empty() { halted } else { format!(" {halted}") };
                    d.interrupt();
                    let _ = ev.add(serde_json::json!({"type": "system", "level": "warn", "text": "Stopped with the stop key."}));
                    d.note(&format!("The user pressed the stop key: your turn was interrupted.{halted}"), None);
                }
            });
            // USR2 from deploy.sh before it restarts seimei: a session its harness cannot resume hands off first.
            let d = app.dispatcher.clone();
            tokio::spawn(async move {
                let mut usr2 = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::user_defined2()).unwrap();
                while usr2.recv().await.is_some() {
                    d.handoff().await;
                }
            });
        }
        tokio::spawn(push.run());
        tokio::spawn(app.uploads.clone().run());
        // Release startup churn right away, again once boot tasks settle, and every minute while idle.
        seimei_core::util::trim_heap();
        let trim_app = app.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_secs(5)).await;
            seimei_core::util::trim_heap();
            let mut tick = tokio::time::interval(Duration::from_secs(60));
            tick.tick().await;
            loop {
                tick.tick().await;
                if !trim_app.dispatcher.busy() && trim_app.pool.running() == 0 {
                    trim_app.cost.evict_idle();
                    trim_app.usage.evict_idle();
                    trim_app.worker_events.evict_idle();
                    trim_app.files.evict_idle();
                    seimei_core::agy::evict_idle();
                    seimei_core::vibe::evict_idle();
                    seimei_core::transcripts::evict_idle();
                    seimei_core::sessions::evict_idle();
                    seimei_core::workers::harness::evict_idle();
                    if let Some(asr) = &trim_app.asr {
                        asr.evict_idle();
                    }
                    seimei_core::util::trim_heap();
                }
            }
        });
        let (d, pool, ev, update_brand) = (app.dispatcher.clone(), app.pool.clone(), events.clone(), app.brand.clone());
        let d2 = d.clone();
        tokio::spawn(update::restart_when_idle(
            state.clone(),
            move || !d.busy() && pool.running() == 0,
            async move |version: &str| {
                d2.handoff().await;
                let text = format!("Restarting on {update_brand} {version}.");
                let _ = ev.add(serde_json::json!({"type": "system", "text": text}));
                ev.close();
            },
        ));
        let restart_app = app.clone();
        let restart_handle = tokio::runtime::Handle::current();
        let _ = app.pool.on_restart.set(Arc::new(move || {
            let app = restart_app.clone();
            let cmd = restart_cmd.clone();
            restart_handle.spawn(async move {
                deferred_restart(app, cmd).await;
            });
        }));
        server.await.unwrap();
    });
    // A plain drop waits for every blocking thread, and a plugin's socket reader blocks until the plugin hangs up, so seimei would never exit.
    // Tasks still drop here (their children are killed); stuck readers end with the process.
    rt.shutdown_timeout(Duration::from_secs(5));
}

/// Waits until the HTTP server accepts and answers a request, so agents started next can reach `/_mcp/{plugin}`.
async fn wait_http_ready(addr: std::net::SocketAddr) -> bool {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let probe = async {
        let mut s = tokio::net::TcpStream::connect(addr).await.ok()?;
        s.write_all(b"GET /api/hello HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n").await.ok()?;
        let mut buf = [0u8; 32];
        let n = s.read(&mut buf).await.ok()?;
        (n > 0 && buf[..n].starts_with(b"HTTP/1.1 200")).then_some(())
    };
    tokio::time::timeout(Duration::from_secs(2), probe).await.ok().flatten().is_some()
}

/// What the dispatcher reads from the rest at the start of a turn: where the task board and the shikigami disagree, and after a compaction the open board items and the shikigami at work.
fn wire(app: &Arc<seimei_server::App>) {
    let a = app.clone();
    let _ = app.dispatcher.drift.set(Box::new(move || {
        let mut board = a.board.lock().unwrap();
        let workers = a.pool.drift_workers(&board);
        let at = seimei_core::util::now();
        let lines: Vec<String> = [board.drift(&workers, at), board.stale_note(at)].into_iter().flatten().collect();
        (!lines.is_empty()).then(|| lines.join("\n"))
    }));
    let a = app.clone();
    let _ = app.dispatcher.recall.set(Box::new(move || {
        let live: Vec<String> = (a.pool.all().iter())
            .map(|w| w.rec())
            .filter(|rec| matches!(rec.state.as_str(), "running" | "asking" | "laptop"))
            .map(|rec| {
                // What it works on now; the summon's first line only when the board has nothing.
                let (task, first) = match a.pool.current(&rec.id) {
                    Some((id, title)) => (format!(", task {id}"), title),
                    None => {
                        let first = rec.task.trim().lines().next().map(|l| seimei_core::util::chars(l, 200));
                        (String::new(), first.unwrap_or_default())
                    }
                };
                format!("- {} ({}) {} in {}{task}: {first}", rec.name, rec.id, rec.state, rec.cwd)
            })
            .collect();
        let live = if live.is_empty() { "(none)".to_string() } else { live.join("\n") };
        let board = a.board.lock().unwrap();
        let mut block = format!("## Open board items\n{}", board.text(false));
        if let Some(paused) = board.paused_line() {
            block.push_str(&format!("\n\n## Paused board items\n{paused}"));
        }
        block.push_str(&format!("\n\n## Shikigami at work\n{live}"));
        Some(block)
    }));
}

/// seimei hears how the deploy that restarted it went, and any armed after_restart watches wake it once it settles.
async fn deploy_note(
    state: std::path::PathBuf,
    dispatcher: Arc<dispatcher::Dispatcher>,
    watches: Arc<seimei_core::watches::Watches>,
    started_at: f64,
) {
    use seimei_core::deploys;
    deploys::settled(&state, std::time::Duration::from_secs(30)).await;
    let deploy = deploys::last(&state)
        .filter(|d| {
            let finished = d["finished"].as_f64().or_else(|| d["finished"].as_str().and_then(|s| s.parse().ok()));
            d["state"] != "running" && seimei_core::util::now() - finished.unwrap_or(0.0) < 120.0
        })
        .map(|_| deploys::note(&state))
        .unwrap_or_default();
    let file_note = seimei_core::watches::take_after_restart_note(&state);
    if let Some(note) = &file_note {
        let msg = if deploy.is_empty() { format!("After restart: {note}") } else { format!("After restart: {note}\n{deploy}") };
        dispatcher.wake(&msg);
    }
    let woken = watches.fire_after_restart(started_at, &deploy);
    if woken == 0 && file_note.is_none() && !deploy.is_empty() {
        dispatcher.note(&deploy, Some("deploy"));
    }
}

#[cfg(test)]
mod restart_tests {
    use super::build_restart_argv;

    #[test]
    fn restart_argv_prepends_detach_prefix_before_shell_command() {
        #[cfg(not(windows))]
        {
            let detach = vec!["systemd-run".into(), "--user".into(), "--scope".into(), "--".into()];
            let argv = build_restart_argv("systemctl --user restart seimei", &detach);
            assert_eq!(
                argv,
                vec!["systemd-run", "--user", "--scope", "--", "sh", "-c", "systemctl --user restart seimei"]
            );
            let bare = build_restart_argv("rc-service seimei restart", &[]);
            assert_eq!(bare, vec!["sh", "-c", "rc-service seimei restart"]);
        }
        #[cfg(windows)]
        {
            let bare = build_restart_argv("sc stop seimei && sc start seimei", &[]);
            assert_eq!(bare, vec!["cmd", "/C", "sc stop seimei && sc start seimei"]);
        }
    }
}

/// Builds the argv to invoke a configured restart command detached outside seimei's cgroup.
fn build_restart_argv(cmd: &str, detach: &[String]) -> Vec<String> {
    let mut argv = detach.to_vec();
    #[cfg(windows)]
    argv.extend(["cmd".into(), "/C".into(), cmd.to_string()]);
    #[cfg(not(windows))]
    argv.extend(["sh".into(), "-c".into(), cmd.to_string()]);
    argv
}

/// Waits for the current dispatcher turn to finish delivering its reply, then triggers a clean server restart.
async fn deferred_restart(app: Arc<seimei_server::App>, restart_cmd: Option<String>) {
    // Allow the restart tool's response to reach the dispatcher before polling idle.
    tokio::time::sleep(Duration::from_millis(300)).await;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(120);
    while app.dispatcher.busy() && tokio::time::Instant::now() < deadline {
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    // Brief flush window so SSE streams deliver the dispatcher's closing reply.
    tokio::time::sleep(Duration::from_millis(400)).await;
    app.dispatcher.handoff().await;
    let text = format!("Restarting {}.", app.brand);
    let _ = app.events.add(serde_json::json!({"type": "system", "text": text}));
    if let Some(cmd) = restart_cmd.as_deref().map(str::trim).filter(|c| !c.is_empty()) {
        let detach = seimei_core::util::detach_argv("seimei-restart");
        let argv = build_restart_argv(cmd, &detach);
        if let Some((prog, args)) = argv.split_first() {
            let mut proc = std::process::Command::new(prog);
            proc.args(args)
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null());
            seimei_core::sys::detach_command(&mut proc);
            match proc.spawn() {
                Ok(_) => return,
                Err(e) => eprintln!("seimei: restart_command failed ({e}); falling back to supervisor exit"),
            }
        }
    }
    app.shutdown_streams();
    let sessions_budget = Duration::from_secs(7);
    let acp_budget = AGENTS_CLOSE.saturating_sub(sessions_budget);
    let _ = tokio::time::timeout(
        sessions_budget,
        async { tokio::join!(app.dispatcher.close(), app.pool.close_all()) },
    )
    .await;
    let _ = tokio::time::timeout(acp_budget, app.pool.acp.close_all()).await;
    app.events.close();
    tokio::time::sleep(Duration::from_millis(200)).await;
    std::process::exit(75);
}

#[cfg(all(test, target_os = "linux"))]
mod alloc_tests {
    use super::_rjem_mallctl;
    use std::ffi::{CStr, c_char, c_void};

    fn read_opt<T: Default>(name: &CStr) -> T {
        let mut val = T::default();
        let mut len = std::mem::size_of::<T>();
        let rc = unsafe {
            _rjem_mallctl(
                name.as_ptr(),
                (&mut val as *mut T).cast::<c_void>(),
                &mut len,
                std::ptr::null_mut(),
                0,
            )
        };
        assert_eq!(rc, 0, "mallctl {name:?} failed: {rc}");
        val
    }

    #[test]
    fn jemalloc_conf_takes_effect() {
        let narenas: u32 = read_opt(c"opt.narenas");
        let dirty: isize = read_opt(c"opt.dirty_decay_ms");
        let muzzy: isize = read_opt(c"opt.muzzy_decay_ms");
        let tcache: bool = read_opt(c"opt.tcache");
        let bg: bool = read_opt(c"opt.background_thread");
        let thp_ptr: *const c_char = {
            let mut p: *const c_char = std::ptr::null();
            let mut len = std::mem::size_of::<*const c_char>();
            let rc = unsafe {
                _rjem_mallctl(
                    c"opt.thp".as_ptr(),
                    (&mut p as *mut *const c_char).cast::<c_void>(),
                    &mut len,
                    std::ptr::null_mut(),
                    0,
                )
            };
            assert_eq!(rc, 0, "mallctl opt.thp failed: {rc}");
            p
        };
        let thp = unsafe { CStr::from_ptr(thp_ptr) }.to_str().unwrap();
        assert_eq!(narenas, 1);
        assert_eq!(dirty, 0);
        assert_eq!(muzzy, 0);
        assert!(!tcache);
        assert_eq!(thp, "never");
        assert!(!bg);
        let purge_rc = unsafe {
            _rjem_mallctl(
                c"arena.4096.purge".as_ptr(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                0,
            )
        };
        assert_eq!(purge_rc, 0, "mallctl arena.4096.purge failed: {purge_rc}");
        super::purge_jemalloc();
    }
}

#[cfg(test)]
mod startup_tests {
    use axum::{Router, routing::get};

    #[tokio::test]
    async fn wait_http_ready_waits_for_serve_and_shuts_down() {
        let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let addr = listener.local_addr().unwrap();
        let (tx, rx) = tokio::sync::oneshot::channel::<()>();
        let server = tokio::spawn(async move {
            tokio::time::sleep(std::time::Duration::from_millis(30)).await;
            let app = Router::new().route("/api/hello", get(|| async { "{\"seimei\":1}" }));
            axum::serve(listener, app)
                .with_graceful_shutdown(async move {
                    let _ = rx.await;
                })
                .await
                .unwrap();
        });
        assert!(super::wait_http_ready(addr).await);
        let _ = tx.send(());
        tokio::time::timeout(std::time::Duration::from_secs(2), server).await.unwrap().unwrap();
    }

    #[test]
    fn server_brand_config_defaults_and_overrides() {
        let def: super::Config = toml::from_str("").unwrap();
        assert_eq!(seimei_core::brand::normalize(def.server.name.as_deref()), "seimei");
        let blank: super::Config = toml::from_str("[server]\nname = \"  \"\n").unwrap();
        assert_eq!(seimei_core::brand::normalize(blank.server.name.as_deref()), "seimei");
        let custom: super::Config = toml::from_str("[server]\nname = \"kuro\"\n").unwrap();
        assert_eq!(seimei_core::brand::normalize(custom.server.name.as_deref()), "kuro");
    }

    #[test]
    fn server_theme_config_defaults_and_custom_colors() {
        let def: super::Config = toml::from_str("").unwrap();
        assert!(seimei_core::theme::Config::from_toml(def.theme.as_ref()).is_empty());
        let cfg: super::Config = toml::from_str("[theme]\npreset = \"nord\"\naccent = \"#39f\"\n").unwrap();
        let resolved = seimei_core::theme::Config::from_toml(cfg.theme.as_ref());
        assert_eq!(resolved.preset.as_deref(), Some("custom"));
        assert_eq!(resolved.custom.as_ref().unwrap().dark.tokens["primary"], "#3399ff");
    }
}
