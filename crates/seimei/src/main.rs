//! seimei [serve] [--dev] [--no-login] [--model NAME] | setup | update [--check] | version | passwd [--keep-sessions]
//! | passkeys [--clear] | logout-all | lockdown | pair | devices [--revoke ID] | screen-password [--clear] | plugin NAME | mcp | browser-host

mod setup;
mod update;

#[cfg(target_os = "linux")]
#[global_allocator]
static ALLOC: tikv_jemallocator::Jemalloc = tikv_jemallocator::Jemalloc;

#[cfg(target_os = "linux")]
#[repr(transparent)]
struct MallocConf(*const std::ffi::c_char);
#[cfg(target_os = "linux")]
// SAFETY: points to a static NUL-terminated string read only by jemalloc at startup.
unsafe impl Sync for MallocConf {}

/// One arena, immediate dirty/muzzy decay, no tcache, no THP and no background threads.
#[cfg(target_os = "linux")]
#[used]
#[unsafe(export_name = "_rjem_malloc_conf")]
static MALLOC_CONF: MallocConf =
    MallocConf(c"narenas:1,dirty_decay_ms:0,muzzy_decay_ms:0,tcache:false,thp:never,background_thread:false".as_ptr());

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

#[cfg(target_os = "linux")]
fn purge_jemalloc() {
    // SAFETY: arena.4096.purge (`MALLCTL_ARENAS_ALL`) takes null pointers and is thread-safe.
    unsafe {
        _rjem_mallctl(
            c"arena.4096.purge".as_ptr(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            0,
        );
    }
}

use std::collections::HashSet;
use std::io::Write;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use seimei::BUILTINS;
use seimei_core::auth::Auth;
use seimei_core::config::Config;
use seimei_core::dispatcher;
use seimei_core::events::EventLog;
use seimei_core::permissions::configured;
use seimei_core::plugins::Plugins;
use seimei_core::push::{Fcm, Push, WebPush};
use seimei_core::util::{OpenOptionsExt, config_file, data_dir};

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

#[derive(Default)]
struct Args {
    command: String,
    dev: bool,
    no_login: bool,
    keep_sessions: bool,
    clear: bool,
    check: bool,
    revoke: Option<String>,
    model: Option<String>,
    plugin: Option<String>,
    wt_prune: bool,
    wt_into: Option<String>,
    wt_target: Option<String>,
    wt_dry_run: bool,
    wt_force: bool,
    wt_delete_branch: bool,
}

fn parse_args() -> Args {
    let mut a = Args { command: "serve".into(), ..Default::default() };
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
            "--revoke" => a.revoke = it.next(),
            "--model" => a.model = it.next(),
            "--version" => a.command = "version".into(),
            "-h" | "--help" | "help" => {
                print!("{USAGE}");
                std::process::exit(0);
            }
            "plugin" => {
                a.command = "plugin".into();
                a.plugin = it.next();
            }
            "list" if a.command == "worktrees" => a.wt_prune = false,
            "prune" if a.command == "worktrees" => a.wt_prune = true,
            c if COMMANDS.contains(&c) => a.command = c.into(),
            other => die(&format!("unknown argument {other}; `seimei --help` lists the commands")),
        }
    }
    a
}

fn die(msg: &str) -> ! {
    eprintln!("seimei: {msg}");
    std::process::exit(2)
}
fn date(t: Option<f64>, with_time: bool) -> String {
    t.map_or_else(
        || "never".into(),
        |s| seimei_core::util::local_time(s, if with_time { "%Y-%m-%d %H:%M" } else { "%Y-%m-%d" }),
    )
}
fn unreadable(state: &Path, why: &str) -> String {
    format!(
        "{} does not parse ({why}). Fix it, or move it away to start over with no password, passkeys or phones.",
        state.join("auth.json").display()
    )
}

fn secret(prompt: &str) -> String {
    eprint!("{prompt}");
    let _ = std::io::stderr().flush();
    let mut line = String::new();
    #[cfg(unix)]
    let restore = unsafe {
        let mut term: libc::termios = std::mem::zeroed();
        (libc::tcgetattr(0, &mut term) == 0).then(|| {
            let mut quiet = term;
            quiet.c_lflag &= !libc::ECHO;
            libc::tcsetattr(0, libc::TCSANOW, &quiet);
            term
        })
    };
    let _ = std::io::stdin().read_line(&mut line);
    #[cfg(unix)]
    if let Some(term) = restore {
        unsafe { libc::tcsetattr(0, libc::TCSANOW, &term) };
        eprintln!();
    }
    line.trim_end_matches(['\n', '\r']).to_string()
}

fn confirmed_secret(prompt: &str, check: impl Fn(&str) -> Option<String>) -> String {
    let pw = secret(prompt);
    if let Some(err) = check(&pw) {
        die(&err);
    }
    if secret("Again: ") != pw {
        die("the two entries differ");
    }
    pw
}

fn account(auth: &Auth, a: &Args, state: &Path) {
    if let Some(e) = auth.unreadable() {
        die(&unreadable(state, &e));
    }
    match a.command.as_str() {
        "passwd" => {
            let pw = confirmed_secret("New seimei password: ", seimei_core::auth::password_problem);
            auth.set_password(&pw);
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
                "Locked down: all sessions ended, passkeys removed, and devices unpaired.\nIf the password may have leaked, run `seimei passwd` too, then sign in and pair again."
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
            println!("Pairing code: {code} (enter in the app before {})", &date(Some(exp), true)[11..]);
        }
        "devices" => {
            if let Some(id) = &a.revoke {
                println!("{}", if auth.revoke(id) { "Revoked.".into() } else { format!("No device {id}.") });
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
            let path = state.join("unlock");
            if a.clear {
                let _ = std::fs::remove_file(&path);
                println!("Screen password removed; seimei can no longer unlock the screen.");
                return;
            }
            let pw = confirmed_secret("Your login (screen lock) password: ", |p| {
                if p.is_empty() {
                    Some("password cannot be empty".into())
                } else if !p.chars().all(|c| c.is_ascii_graphic() || c == ' ') {
                    Some("the unlock tool can only type printable ASCII".into())
                } else {
                    None
                }
            });
            std::fs::OpenOptions::new()
                .write(true)
                .create(true)
                .truncate(true)
                .mode(0o600)
                .open(&path)
                .and_then(|mut f| f.write_all(pw.as_bytes()))
                .unwrap_or_else(|e| die(&format!("{}: {e}", path.display())));
            let _ = seimei_core::util::set_mode(&path, 0o600);
            println!(
                "Saved to {} (only you can read it). seimei types it into the lock screen; it never reaches the model.",
                path.display()
            );
        }
        "worktrees" => stdio_runtime().block_on(worktrees_cli(state, a)),
        _ => unreachable!(),
    }
}

async fn worktrees_cli(state: &Path, a: &Args) {
    use seimei_core::workers::{ACTIVE, Record, worktree};
    let workers_path = state.join("workers.json");
    let mut recs: Vec<Record> =
        seimei_core::util::read_json(&workers_path).and_then(|v| serde_json::from_value(v).ok()).unwrap_or_default();
    let filter = a.wt_target.as_deref().map(str::trim).filter(|s| !s.is_empty());
    let matches = |st: &worktree::WorktreeStatus| {
        filter.is_none_or(|f| {
            st.worker_id.as_deref() == Some(f)
                || st.worker_name.as_deref() == Some(f)
                || st.branch == f
                || st.path == f
                || Path::new(&st.path).file_name().and_then(|n| n.to_str()) == Some(f)
        })
    };
    let (mut seen, mut items) = (HashSet::new(), Vec::new());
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
        if matches(&st) {
            items.push(st);
        }
    }
    if let Ok(rd) = std::fs::read_dir(state.join("worktrees")) {
        let mut dirs: Vec<_> = rd.flatten().map(|e| e.path()).filter(|p| p.is_dir()).collect();
        dirs.sort();
        for dir in dirs {
            if !seen.contains(&dir.display().to_string())
                && let Some(st) = worktree::inspect_orphan_dir(&dir, a.wt_into.as_deref()).await
                && matches(&st)
            {
                items.push(st);
            }
        }
    }
    if !a.wt_prune {
        println!("{}", worktree::format_list(&items));
        return;
    }

    let (mut changed, mut had_err) = (false, false);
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
                    match worktree::delete_branch(Path::new(&item.repo), &item.branch, a.wt_force).await {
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

fn runtime(workers: usize) -> tokio::runtime::Runtime {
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

async fn graceful_close(app: &seimei_server::App) {
    app.shutdown_streams();
    let sessions_budget = Duration::from_secs(7);
    let _ = tokio::time::timeout(sessions_budget, async { tokio::join!(app.dispatcher.close(), app.pool.close_all()) })
        .await;
    let _ = tokio::time::timeout(AGENTS_CLOSE.saturating_sub(sessions_budget), app.pool.acp.close_all()).await;
}

fn main() {
    #[cfg(target_os = "linux")]
    seimei_core::util::on_trim(purge_jemalloc);
    let a = parse_args();
    match a.command.as_str() {
        "plugin" => {
            let name = a.plugin.unwrap_or_else(|| die("usage: seimei plugin NAME"));
            return stdio_runtime()
                .block_on(seimei_core::plugins::serve_stdio(&name, &BUILTINS))
                .unwrap_or_else(|e| die(&e));
        }
        "mcp" => {
            return stdio_runtime()
                .block_on(seimei_core::plugins::serve_stdio("session", &BUILTINS))
                .unwrap_or_else(|e| die(&e));
        }
        "browser-host" => return seimei_plugin_browser::host::run(),
        "init" | "setup" => return setup::run(secret, &BUILTINS),
        "version" => return println!("seimei {}", env!("CARGO_PKG_VERSION")),
        _ => {}
    }

    let cfg: Config = std::fs::read_to_string(config_file())
        .ok()
        .map(|s| toml::from_str(&s).unwrap_or_else(|e| die(&format!("config.toml: {e}"))))
        .unwrap_or_default();
    seimei_core::plan::set(seimei_core::plan::from_config(cfg.models.as_ref()));
    let mut port = cfg.server.port;
    let brand = seimei_core::brand::normalize(cfg.server.name.as_deref());
    let origin = cfg.server.origin.clone().unwrap_or_else(|| format!("http://localhost:{port}"));
    let state = if a.dev { data_dir().join("dev") } else { data_dir() };
    std::fs::create_dir_all(&state).unwrap_or_else(|e| die(&format!("{}: {e}", state.display())));
    for dir in [data_dir(), state.clone()] {
        seimei_core::util::set_mode(&dir, 0o700).unwrap_or_else(|e| die(&format!("{}: {e}", dir.display())));
    }
    if a.command == "update" {
        return update::run(a.check, &state);
    }
    if a.command != "serve" {
        return account(&Auth::with_brand(&state, &origin, &brand), &a, &state);
    }

    let web_on = cfg.server.web;
    let (origins, auth): (HashSet<String>, Option<Arc<Auth>>) = if a.dev {
        port += 1;
        let auth =
            (!a.no_login).then(|| Arc::new(Auth::with_brand(&state, &format!("http://localhost:{port}"), &brand)));
        eprintln!(
            "WARNING seimei: DEV MODE ({}): http://localhost:{port}, state in {}",
            if auth.is_some() { "login on" } else { "no login" },
            state.display()
        );
        ([format!("http://localhost:{port}"), format!("http://127.0.0.1:{port}")].into(), auth)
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

    // Bind the port first so a second server exits before touching plugin sockets, events or workers.
    let rt = runtime(std::thread::available_parallelism().map_or(2, |n| n.get().min(2)));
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

    let mut disp = cfg.dispatcher.clone();
    if let Some(m) = &a.model {
        disp.insert("model".into(), toml::Value::String(m.clone()));
    }
    let about = cfg.host.about.as_str();
    let disp = dispatcher::Config::new(&disp, &configured(&cfg.approvals, "dispatcher"), about, a.dev);
    let (disp_harness, disp_model) = (disp.harness.clone(), disp.model.clone());
    let plugins = Arc::new(Plugins::load(&cfg.plugins, &state, &BUILTINS).about(about));
    if let Some(addr) = listener.as_ref().and_then(|l| l.local_addr().ok()) {
        plugins.set_http_base(format!("http://127.0.0.1:{}", addr.port()));
    }
    let asr_toml = cfg.asr.as_ref().or_else(|| cfg.voice.as_ref().and_then(|v| v.get("asr")));
    let terminal =
        cfg.sessions.terminal.clone().filter(|t| !t.is_empty()).unwrap_or_else(|| {
            setup::terminal_default(std::env::var("TERMINAL").ok().as_deref(), setup::on_path).into()
        });
    let app = Arc::new(
        seimei_server::App::new(seimei_server::Setup {
            events: events.clone(),
            auth,
            origins,
            web: std::env::var_os("SEIMEI_WEB").map(Into::into),
            state: state.clone(),
            push: push.clone(),
            dispatcher: disp,
            shikigami: seimei_core::permissions::worker_mode(cfg.workers.as_ref(), &cfg.approvals),
            terminal,
            plugins,
            asr: Some(seimei_core::asr::Asr::new(seimei_core::asr::Config::from_toml(asr_toml), &state)),
            voice: seimei_core::voice::Config::from_toml(cfg.voice.as_ref()),
            theme: seimei_core::theme::Config::from_toml(cfg.theme.as_ref()),
        })
        .unwrap_or_else(|e| die(&format!("workers: {e}"))),
    );

    let agents = seimei_core::workers::agents_from(cfg.agents.as_ref());
    let worker_str = |k: &str| cfg.workers.as_ref().and_then(|w| w.get(k)).and_then(|v| v.as_str());
    let worker_harness =
        worker_str("harness").map(seimei_core::harness::canonical_id).filter(|h| !h.is_empty()).map(String::from);
    let worker_brief_prefix = worker_str("brief_prefix").map(str::trim).filter(|s| !s.is_empty()).map(String::from);
    app.usage.set_primary(&seimei_core::usage::harness_key(Some(&disp_harness), Some(&agents)));
    app.usage.configure(seimei_core::usage::usage_config_from(
        &disp_harness,
        worker_harness.as_deref(),
        &agents,
        cfg.usage.as_ref(),
    ));
    if app.usage.is_harness_active(seimei_core::agy::KIND)
        && !app.usage.has_command(seimei_core::agy::KIND)
        && let Some(poll) =
            seimei_core::agy::quota_config(&disp_harness, &disp_model, worker_harness.as_deref(), &agents)
    {
        app.usage.enable_agy(poll);
    }
    let _ = app.pool.agents.set(agents);
    if let Some(h) = worker_harness {
        let _ = app.pool.default_harness.set(h);
    }
    if let Some(p) = worker_brief_prefix {
        let _ = app.pool.brief_prefix.set(p);
    }
    let _ = app.pool.deny_paths.set(seimei_core::permissions::deny_paths(&cfg.approvals));
    let _ = app.pool.locks.set(seimei_core::workers::locks_from(cfg.locks.as_ref()));
    let _ = app.watches.detach.set(seimei_core::util::detach_argv("seimei-watch"));
    let restart_cmd = cfg.server.restart_command.clone().filter(|c| !c.trim().is_empty());
    wire(&app);

    rt.block_on(async move {
        app.approvals.startup();
        events.close_open_tools("Interrupted by a restart");
        let (pool, disp) = (app.pool.clone(), app.dispatcher.clone());
        app.pool.plugins.start(Arc::new(seimei_core::plugins::Host {
            state: state.clone(), dev: a.dev, events: events.clone(), approvals: app.approvals.clone(),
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
                    tokio::select! { _ = term.recv() => {}, _ = tokio::signal::ctrl_c() => {} }
                }
                #[cfg(not(unix))]
                { let _ = tokio::signal::ctrl_c().await; }
                if app.dispatcher.busy() {
                    let _ = app.events.add(serde_json::json!({"type": "system", "level": "warn", "text": format!("{} restarted mid-reply; that turn was cut off.", app.brand)}));
                }
                graceful_close(&app).await;
                tokio::spawn(async { tokio::time::sleep(Duration::from_secs(5)).await; std::process::exit(0); });
            }
        };
        let server = match listener {
            Some(listener) => {
                let addr = listener.local_addr().ok();
                let router = seimei_server::router(app.clone());
                let handle = tokio::spawn(async move { axum::serve(listener, router).with_graceful_shutdown(stop).await.unwrap(); });
                if let Some(addr) = addr { wait_http_ready(addr).await; }
                handle
            }
            None => tokio::spawn(stop),
        };

        let mid_task = seimei_core::boot::mid_task(&app.pool);
        let resumed = app.pool.startup();
        if seimei_core::boot::rebooted(&state, Path::new(seimei_core::boot::BOOT_ID)) {
            tokio::spawn(seimei_core::boot::after(app.pool.clone(), app.watches.clone(), mid_task, resumed));
        }
        app.adopter.startup();
        tokio::spawn(deploy_note(state.clone(), app.dispatcher.clone(), app.watches.clone(), seimei_core::util::now()));
        tokio::spawn(app.dispatcher.clone().run());
        tokio::spawn(app.usage.clone().poll_loop());
        tokio::spawn(app.pool.clone().sweep());
        let board = app.board.clone();
        tokio::spawn(async move { loop { board.lock().unwrap().tidy(); tokio::time::sleep(Duration::from_secs(600)).await; } });
        tokio::spawn(app.watcher.clone().run());
        tokio::spawn(seimei_core::sessions::inboxes(app.pool.clone()));
        tokio::spawn(app.watcher.clone().follow());
        if web_on && app.auth.is_some() && cfg.server.adb != 0 {
            tokio::spawn(seimei_server::adb::listen(app.clone(), cfg.server.adb + u16::from(a.dev)));
        }
        if let Some(asr) = app.asr.clone() {
            tokio::spawn(asr.nightly());
            let (app, state) = (app.clone(), state.clone());
            tokio::spawn(async move { seimei_server::asr::serve_socket(app, &state).await });
        }
        tokio::spawn(app.watches.clone().run(events.clone()));
        tokio::spawn(seimei_core::wake::WakeWatch::new(events.clone(), app.pool.clone()).run(Duration::from_secs(10)));
        #[cfg(unix)]
        {
            let (ev, d, plugins) = (events.clone(), app.dispatcher.clone(), app.pool.plugins.clone());
            tokio::spawn(async move {
                let mut usr1 = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::user_defined1()).unwrap();
                while usr1.recv().await.is_some() {
                    let h = plugins.halt();
                    let suffix = if h.is_empty() { h } else { format!(" {h}") };
                    d.interrupt();
                    let _ = ev.add(serde_json::json!({"type": "system", "level": "warn", "text": "Stopped with the stop key."}));
                    d.note(&format!("The user pressed the stop key: your turn was interrupted.{suffix}"), None);
                }
            });
            let d = app.dispatcher.clone();
            tokio::spawn(async move {
                let mut usr2 = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::user_defined2()).unwrap();
                while usr2.recv().await.is_some() { d.handoff().await; }
            });
        }
        tokio::spawn(push.run());
        tokio::spawn(app.uploads.clone().run());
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
                    if let Some(asr) = &trim_app.asr { asr.evict_idle(); }
                    seimei_core::util::trim_heap();
                }
            }
        });
        let (d, pool, ev, update_brand) = (app.dispatcher.clone(), app.pool.clone(), events.clone(), app.brand.clone());
        let d2 = d.clone();
        tokio::spawn(update::restart_when_idle(state.clone(), move || !d.busy() && pool.running() == 0, async move |version: &str| {
            d2.handoff().await;
            let _ = ev.add(serde_json::json!({"type": "system", "text": format!("Restarting on {update_brand} {version}.")}));
            ev.close();
        }));
        let (restart_app, restart_handle) = (app.clone(), tokio::runtime::Handle::current());
        let _ = app.pool.on_restart.set(Arc::new(move || {
            let (app, cmd) = (restart_app.clone(), restart_cmd.clone());
            restart_handle.spawn(async move { deferred_restart(app, cmd).await; });
        }));
        server.await.unwrap();
    });
    // Plain drop waits for blocking plugin socket readers; bound shutdown so seimei always exits.
    rt.shutdown_timeout(Duration::from_secs(5));
}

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

fn wire(app: &Arc<seimei_server::App>) {
    let a = app.clone();
    let _ = app.dispatcher.drift.set(Box::new(move || {
        let mut board = a.board.lock().unwrap();
        let (workers, at) = (a.pool.drift_workers(&board), seimei_core::util::now());
        let lines: Vec<String> = [board.drift(&workers, at), board.stale_note(at)].into_iter().flatten().collect();
        (!lines.is_empty()).then(|| lines.join("\n"))
    }));
    let a = app.clone();
    let _ = app.dispatcher.recall.set(Box::new(move || {
        let live: Vec<String> = a
            .pool
            .all()
            .iter()
            .map(|w| w.rec())
            .filter(|r| matches!(r.state.as_str(), "running" | "asking" | "laptop"))
            .map(|r| {
                let (task, first) = match a.pool.current(&r.id) {
                    Some((id, title)) => (format!(", task {id}"), title),
                    None => (
                        String::new(),
                        r.task.trim().lines().next().map(|l| seimei_core::util::chars(l, 200)).unwrap_or_default(),
                    ),
                };
                format!("- {} ({}) {} in {}{task}: {first}", r.name, r.id, r.state, r.cwd)
            })
            .collect();
        let board = a.board.lock().unwrap();
        let mut block = format!("## Open board items\n{}", board.text(false));
        if let Some(paused) = board.paused_line() {
            block.push_str(&format!("\n\n## Paused board items\n{paused}"));
        }
        block.push_str(&format!(
            "\n\n## Shikigami at work\n{}",
            if live.is_empty() { "(none)".into() } else { live.join("\n") }
        ));
        Some(block)
    }));
}

async fn deploy_note(
    state: std::path::PathBuf,
    dispatcher: Arc<dispatcher::Dispatcher>,
    watches: Arc<seimei_core::watches::Watches>,
    started_at: f64,
) {
    use seimei_core::deploys;
    deploys::settled(&state, Duration::from_secs(30)).await;
    let deploy = deploys::last(&state)
        .filter(|d| {
            let fin = d["finished"].as_f64().or_else(|| d["finished"].as_str().and_then(|s| s.parse().ok()));
            d["state"] != "running" && seimei_core::util::now() - fin.unwrap_or(0.0) < 120.0
        })
        .map(|_| deploys::note(&state))
        .unwrap_or_default();
    let file_note = seimei_core::watches::take_after_restart_note(&state);
    if let Some(note) = &file_note {
        dispatcher.wake(&if deploy.is_empty() {
            format!("After restart: {note}")
        } else {
            format!("After restart: {note}\n{deploy}")
        });
    }
    if watches.fire_after_restart(started_at, &deploy) == 0 && file_note.is_none() && !deploy.is_empty() {
        dispatcher.note(&deploy, Some("deploy"));
    }
}

fn build_restart_argv(cmd: &str, detach: &[String]) -> Vec<String> {
    let mut argv = detach.to_vec();
    #[cfg(windows)]
    argv.extend(["cmd".into(), "/C".into(), cmd.into()]);
    #[cfg(not(windows))]
    argv.extend(["sh".into(), "-c".into(), cmd.into()]);
    argv
}

async fn deferred_restart(app: Arc<seimei_server::App>, restart_cmd: Option<String>) {
    tokio::time::sleep(Duration::from_millis(300)).await;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(120);
    while app.dispatcher.busy() && tokio::time::Instant::now() < deadline {
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    tokio::time::sleep(Duration::from_millis(400)).await;
    app.dispatcher.handoff().await;
    let _ = app.events.add(serde_json::json!({"type": "system", "text": format!("Restarting {}.", app.brand)}));
    if let Some(cmd) = restart_cmd.as_deref().map(str::trim).filter(|c| !c.is_empty())
        && let argv = build_restart_argv(cmd, &seimei_core::util::detach_argv("seimei-restart"))
        && let Some((prog, args)) = argv.split_first()
    {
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
    graceful_close(&app).await;
    app.events.close();
    tokio::time::sleep(Duration::from_millis(200)).await;
    std::process::exit(75);
}

#[cfg(test)]
mod restart_tests {
    use super::build_restart_argv;

    #[test]
    fn restart_argv_prepends_detach_prefix_before_shell_command() {
        #[cfg(not(windows))]
        {
            let detach = vec!["systemd-run".into(), "--user".into(), "--scope".into(), "--".into()];
            assert_eq!(
                build_restart_argv("systemctl --user restart seimei", &detach),
                vec!["systemd-run", "--user", "--scope", "--", "sh", "-c", "systemctl --user restart seimei"]
            );
            assert_eq!(
                build_restart_argv("rc-service seimei restart", &[]),
                vec!["sh", "-c", "rc-service seimei restart"]
            );
        }
        #[cfg(windows)]
        assert_eq!(
            build_restart_argv("sc stop seimei && sc start seimei", &[]),
            vec!["cmd", "/C", "sc stop seimei && sc start seimei"]
        );
    }
}

#[cfg(all(test, target_os = "linux"))]
mod alloc_tests {
    use super::_rjem_mallctl;
    use std::ffi::{CStr, c_char, c_void};

    fn read_opt<T: Default>(name: &CStr) -> T {
        let (mut val, mut len) = (T::default(), std::mem::size_of::<T>());
        let rc = unsafe {
            _rjem_mallctl(name.as_ptr(), (&mut val as *mut T).cast::<c_void>(), &mut len, std::ptr::null_mut(), 0)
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
            let (mut p, mut len) = (std::ptr::null::<c_char>(), std::mem::size_of::<*const c_char>());
            assert_eq!(
                unsafe {
                    _rjem_mallctl(
                        c"opt.thp".as_ptr(),
                        (&mut p as *mut *const c_char).cast::<c_void>(),
                        &mut len,
                        std::ptr::null_mut(),
                        0,
                    )
                },
                0
            );
            p
        };
        assert_eq!(
            (narenas, dirty, muzzy, tcache, bg, unsafe { CStr::from_ptr(thp_ptr) }.to_str().unwrap()),
            (1, 0, 0, false, false, "never")
        );
        assert_eq!(
            unsafe {
                _rjem_mallctl(
                    c"arena.4096.purge".as_ptr(),
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                    0,
                )
            },
            0
        );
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
