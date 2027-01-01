//! Native Material 3 Expressive GPUI desktop app for seimei.

mod app;
mod assets;
mod components;
mod host_daemon;
mod memory;
mod motion;
mod runtime;
mod shapes;
mod smooth_scroll;
mod state;
mod theme;
#[cfg(target_os = "linux")]
mod tray_linux;
mod views;

use std::cell::RefCell;
use std::io::Write;
use std::rc::Rc;
use std::sync::Arc;

use gpui::{
    App, AppContext, Bounds, Entity, QuitMode, Subscription, TextRenderingMode, TitlebarOptions, WindowBounds,
    WindowHandle, WindowOptions, px, size,
};
use seimei_client::device::{self, Session};

use crate::app::{LaunchConfig, SeimeiApp};
use crate::assets::{EmbeddedAssets, load_fonts};
use crate::host_daemon::{GpuiHost, HostEvent, SingleInstance};
use crate::runtime::AppRuntime;
use crate::state::ChatLane;

#[global_allocator]
static GLOBAL: mimalloc::MiMalloc = mimalloc::MiMalloc;

const APP_ID: &str = "com.hisamiowo.seimei.desktop";

struct CliLaunch {
    cfg: LaunchConfig,
    hidden: bool,
}

struct WindowFocusWatcher {
    _sub: Subscription,
}

struct ActiveWindow {
    handle: WindowHandle<SeimeiApp>,
    _focus_watcher: Entity<WindowFocusWatcher>,
}

/// Normalizes a CLI `--server` URL through `seimei_client::device::normalize()`.
/// Falls back to stripping whitespace, query, fragment, and trailing slash for LAN `http://` dev overrides.
/// plain `http://` for non-loopback hosts returns `Err` unless
/// `--allow-insecure-http` is passed. Loopback hosts (127.0.0.1, localhost, ::1) are always allowed.
fn normalize_cli_server(raw: &str, allow_insecure_http: bool) -> Result<String, String> {
    if let Ok(norm) = device::normalize(raw) {
        return Ok(norm);
    }
    let trimmed = raw.trim();
    if let Ok(u) = url::Url::parse(trimmed)
        && matches!(u.scheme(), "http" | "https")
    {
        // restrict plain http:// to loopback unless explicitly allowed.
        if u.scheme() == "http" && !allow_insecure_http {
            let host = u.host_str().unwrap_or("");
            let is_loopback = matches!(host, "127.0.0.1" | "localhost" | "::1" | "[::1]") || host.starts_with("127.");
            if !is_loopback {
                return Err(format!(
                    "refusing plain http:// for non-loopback host '{host}'; \
                     use https:// or pass --allow-insecure-http to override"
                ));
            }
        }
        let origin = u.origin().ascii_serialization();
        if origin != "null" {
            return Ok(format!("{origin}{}", u.path().trim_end_matches('/')));
        }
    }
    Ok(trimmed.trim_end_matches('/').to_string())
}

fn parse_args() -> CliLaunch {
    let mut cfg = LaunchConfig { window_size: (1100.0, 800.0), ..Default::default() };
    let mut hidden = false;
    let mut allow_insecure_http = false;
    // read password from env var as a safer alternative to --password.
    if let Ok(pw) = std::env::var("SEIMEI_PASSWORD")
        && !pw.is_empty()
    {
        cfg.password = Some(pw);
    }
    let args: Vec<String> = std::env::args().skip(1).collect();
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--server" if i + 1 < args.len() => {
                i += 1;
                match normalize_cli_server(&args[i], allow_insecure_http) {
                    Ok(s) => cfg.server = Some(s),
                    Err(e) => {
                        eprintln!("seimei: {e}");
                        std::process::exit(2);
                    }
                }
            }
            "--allow-insecure-http" => {
                allow_insecure_http = true;
                // Re-normalize server if it was already set.
                if let Some(s) = cfg.server.take()
                    && let Ok(normalized) = normalize_cli_server(&s, true)
                {
                    cfg.server = Some(normalized);
                }
            }
            "--password" if i + 1 < args.len() => {
                i += 1;
                eprintln!(
                    "seimei: warning: --password is deprecated and insecure (visible in ps); use --password-stdin, --password-file, or SEIMEI_PASSWORD env var"
                );
                cfg.password = Some(args[i].clone());
            }
            "--password-stdin" => {
                use std::io::Read;
                let mut buf = String::new();
                if std::io::stdin().read_to_string(&mut buf).is_ok() {
                    let pw = buf.trim_end_matches(['\r', '\n']).to_string();
                    if !pw.is_empty() {
                        cfg.password = Some(pw);
                    }
                }
            }
            "--password-file" if i + 1 < args.len() => {
                i += 1;
                match std::fs::read_to_string(&args[i]) {
                    Ok(content) => {
                        let pw = content.trim_end_matches(['\r', '\n']).to_string();
                        if !pw.is_empty() {
                            cfg.password = Some(pw);
                        }
                    }
                    Err(e) => {
                        eprintln!("seimei: failed to read password file '{}': {e}", args[i]);
                    }
                }
            }
            "--route" if i + 1 < args.len() => {
                i += 1;
                cfg.initial_route = Some(args[i].clone());
            }
            "--lane" if i + 1 < args.len() => {
                i += 1;
                cfg.initial_lane = match args[i].as_str() {
                    "trajectory" | "t" => Some(ChatLane::Trajectory),
                    "tasks" | "k" => Some(ChatLane::Tasks),
                    _ => Some(ChatLane::Chat),
                };
            }
            "--theme" if i + 1 < args.len() => {
                i += 1;
                if let Some((preset, mode)) = args[i].split_once(':') {
                    cfg.theme_override = Some(preset.to_string());
                    cfg.mode_override = Some(mode.to_string());
                } else {
                    cfg.theme_override = Some(args[i].clone());
                }
            }
            "--size" if i + 1 < args.len() => {
                i += 1;
                if let Some((w, h)) = args[i].split_once('x')
                    && let (Ok(wf), Ok(hf)) = (w.parse::<f32>(), h.parse::<f32>())
                {
                    cfg.window_size = (wf, hf);
                }
            }
            "--open-sheet" if i + 1 < args.len() => {
                i += 1;
                cfg.initial_sheet = Some(args[i].clone());
            }
            "--open-first-agent" => cfg.open_first_agent = true,
            "--tasks-view" if i + 1 < args.len() => {
                i += 1;
                cfg.tasks_view_all = args[i] == "all";
            }
            "--open-drawer" => cfg.open_drawer = true,
            "--freeze-motion" => cfg.freeze_motion = true,
            "--hidden" => hidden = true,
            _ => {}
        }
        i += 1;
    }
    CliLaunch { cfg, hidden }
}

fn open_main_window(cfg: LaunchConfig, host: &Arc<GpuiHost>, slot: &Rc<RefCell<Option<ActiveWindow>>>, cx: &mut App) {
    let (win_w, win_h) = cfg.window_size;
    let bounds = Bounds::centered(None, size(px(win_w), px(win_h)), cx);
    let opts = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        app_id: Some(APP_ID.into()),
        titlebar: Some(TitlebarOptions { title: Some(host.brand().into()), ..Default::default() }),
        window_min_size: Some(size(px(380.0), px(480.0))),
        ..Default::default()
    };

    let host_close = host.clone();
    let slot_close = slot.clone();
    let host_focus = host.clone();
    let watcher_cell: Rc<RefCell<Option<Entity<WindowFocusWatcher>>>> = Rc::new(RefCell::new(None));
    let watcher_out = watcher_cell.clone();

    let opened = cx.open_window(opts, move |window, cx| {
        let watcher = cx.new(|cx| {
            let sub = cx.observe_window_activation(window, move |_, window, _| {
                host_focus.set_window_focused(window.is_window_active());
            });
            WindowFocusWatcher { _sub: sub }
        });
        *watcher_out.borrow_mut() = Some(watcher);
        let app = cx.new(|cx| SeimeiApp::new(cfg, window, cx));
        let weak_app = app.downgrade();
        window.on_window_should_close(cx, move |window, cx| {
            if let Some(app) = weak_app.upgrade() {
                app.update(cx, |app, cx| app.clear_before_close(window, cx));
            } else {
                memory::clear_window_caches(window, cx);
            }
            host_close.set_presence("hidden", false);
            slot_close.borrow_mut().take();
            // Purge allocator pages after GPUI finishes dropping the window and root entity.
            cx.spawn(async move |cx| {
                cx.background_executor().timer(std::time::Duration::from_millis(150)).await;
                memory::trim_heaps();
            })
            .detach();
            true
        });
        app
    });

    match opened {
        Ok(handle) => {
            if let Some(watcher) = watcher_cell.borrow_mut().take() {
                *slot.borrow_mut() = Some(ActiveWindow { handle, _focus_watcher: watcher });
            }
            host.set_presence("chat", true);
            cx.activate(true);
        }
        Err(e) => eprintln!("seimei: failed to open window: {e}"),
    }
}

fn show_or_open_window(
    cfg: &LaunchConfig,
    host: &Arc<GpuiHost>,
    slot: &Rc<RefCell<Option<ActiveWindow>>>,
    cx: &mut App,
) {
    let existing = slot.borrow().as_ref().map(|w| w.handle);
    if let Some(handle) = existing {
        if handle
            .update(cx, |_, window, cx| {
                window.activate();
                cx.activate(true);
            })
            .is_ok()
        {
            host.set_window_focused(true);
            return;
        }
        slot.borrow_mut().take();
    }
    open_main_window(cfg.clone(), host, slot, cx);
}

/// Tunes gpui_ce_wgpu's glyph shader to match Linux browser (Skia) text weight instead of Zed's heavy defaults.
/// Must run single-threaded at process startup before spawning background runtimes or opening windows.
fn configure_font_rasterization_env() {
    for (key, val) in [
        ("ZED_FONTS_GAMMA", "1.2"),
        ("ZED_FONTS_GRAYSCALE_ENHANCED_CONTRAST", "0.0"),
        ("ZED_FONTS_SUBPIXEL_ENHANCED_CONTRAST", "0.0"),
    ] {
        if std::env::var_os(key).is_none() {
            // SAFETY: called at the start of main() before any worker threads are spawned.
            unsafe { std::env::set_var(key, val) };
        }
    }
}

fn install_panic_log_hook(data_dir: std::path::PathBuf) {
    let prev = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let log_path = data_dir.join("crash.log");
        let _ = std::fs::create_dir_all(&data_dir);
        if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(&log_path) {
            let secs =
                std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
            let thread = std::thread::current();
            let tname = thread.name().unwrap_or("<unnamed>");
            let loc = info
                .location()
                .map(|l| format!("{}:{}:{}", l.file(), l.line(), l.column()))
                .unwrap_or_else(|| "<unknown>".into());
            let payload = if let Some(s) = info.payload().downcast_ref::<&str>() {
                (*s).to_string()
            } else if let Some(s) = info.payload().downcast_ref::<String>() {
                s.clone()
            } else {
                "<non-string panic payload>".into()
            };
            let bt = std::backtrace::Backtrace::force_capture();
            let _ = writeln!(f, "=== panic t={secs} thread={tname} at {loc} ===\n{payload}\n{bt}\n");
        }
        prev(info);
    }));
}

fn main() {
    memory::configure_allocator();
    configure_font_rasterization_env();
    let CliLaunch { cfg, hidden } = parse_args();
    let data_dir = seimei_client::cache::default_data_dir();
    install_panic_log_hook(data_dir.clone());

    // Enforce single-instance per data dir before booting GPUI so a second launch exits immediately.
    let instance_guard = if std::env::var_os("SEIMEI_ALLOW_MULTI").is_some() {
        None
    } else {
        match host_daemon::acquire_single_instance(
            &data_dir,
            Arc::new(|| {
                if let Some(host) = GpuiHost::global() {
                    host.request_show();
                }
            }),
        ) {
            SingleInstance::Primary(guard) => Some(guard),
            SingleInstance::Secondary => return,
        }
    };

    // Overlap device login and initial history fetch with GPUI/Vulkan/font initialization.
    if !hidden && cfg.server.is_none() {
        app::prewarm_paired_session(&data_dir);
    }

    let app = gpui_platform::application().with_assets(EmbeddedAssets).with_quit_mode(QuitMode::Explicit);
    app.on_reopen(|_cx| {
        if let Some(host) = GpuiHost::global() {
            host.request_show();
        }
    });

    app.run(move |cx| {
        load_fonts(cx);
        // Match web/Wayland grayscale text antialiasing instead of RGB subpixel fringes on dark surfaces.
        cx.set_text_rendering_mode(TextRenderingMode::Grayscale);

        let rt = AppRuntime::shared(data_dir.join("media"));
        let host = GpuiHost::init_global(data_dir.clone());
        let paired = device::load(&data_dir);
        let open_initially = !(hidden && paired.is_some());

        if let Some((pairing, key)) = paired
            && !open_initially
        {
            let session = Arc::new(Session::new(pairing, key, Box::new(|_, _| {})));
            host.set_presence("hidden", false);
            host.start(&rt, session);
        }

        let host_quit = host.clone();
        let rt_quit = rt.clone();
        cx.on_app_quit(move |_| {
            rt_quit.flush_chat_cache();
            host_quit.shutdown();
            async {}
        })
        .detach();

        let active_window: Rc<RefCell<Option<ActiveWindow>>> = Rc::new(RefCell::new(None));
        if open_initially {
            open_main_window(cfg.clone(), &host, &active_window, cx);
        }

        // Start tray after the initial window opens so GTK/X11 grabs do not delay first paint.
        if !open_initially && !cfg.freeze_motion {
            host_daemon::start_tray(host.clone(), rt.clone(), cx);
            memory::trim_heaps();
        }

        let mut rx = host.subscribe();
        let cfg_loop = cfg.clone();
        let host_loop = host.clone();
        let rt_loop = rt.clone();
        let slot_loop = active_window.clone();
        cx.spawn(async move |cx| {
            // Keep process-lifetime OS guards alive until quit.
            let _instance_guard = instance_guard;
            if open_initially && !cfg_loop.freeze_motion {
                cx.background_executor().timer(std::time::Duration::from_millis(120)).await;
                cx.update(|cx| {
                    host_daemon::start_tray(host_loop.clone(), rt_loop.clone(), cx);
                });
            }
            loop {
                match rx.recv().await {
                    Ok(HostEvent::ShowWindow | HostEvent::Forgotten { .. }) => {
                        cx.update(|cx| show_or_open_window(&cfg_loop, &host_loop, &slot_loop, cx));
                    }
                    Ok(HostEvent::BrandChanged { brand }) => {
                        cx.update(|cx| {
                            if let Some(handle) = slot_loop.borrow().as_ref().map(|w| w.handle) {
                                let _ = handle.update(cx, |_, window, _| window.set_window_title(&brand));
                            }
                        });
                    }
                    Ok(HostEvent::Quit) => {
                        cx.update(|cx| {
                            slot_loop.borrow_mut().take();
                            cx.quit();
                        });
                        break;
                    }
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {}
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                }
            }
        })
        .detach();
    });
}

#[cfg(test)]
mod tests {
    use super::normalize_cli_server;

    #[test]
    fn normalizes_cli_server_urls() {
        // HTTPS and bare hostnames always work.
        assert_eq!(normalize_cli_server("seimei.example.com", false).unwrap(), "https://seimei.example.com");
        assert_eq!(
            normalize_cli_server("  https://seimei.example.com:8443/seimei/#chat  ", false).unwrap(),
            "https://seimei.example.com:8443/seimei"
        );
        // Loopback http:// is allowed without the flag.
        assert_eq!(normalize_cli_server("http://127.0.0.1:8431/", false).unwrap(), "http://127.0.0.1:8431");
        assert_eq!(normalize_cli_server("http://localhost:8431/", false).unwrap(), "http://localhost:8431");
        assert_eq!(normalize_cli_server("http://[::1]:8431/", false).unwrap(), "http://[::1]:8431");
        assert_eq!(normalize_cli_server("http://127.0.0.2:8431/", false).unwrap(), "http://127.0.0.2:8431");
        // Non-loopback http:// returns Err without --allow-insecure-http.
        assert!(normalize_cli_server("http://192.168.1.10:8431/app/?foo=1#chat", false).is_err());
        assert!(normalize_cli_server("http://example.com:8431/", false).is_err());
        assert!(normalize_cli_server("http://10.0.0.5/", false).is_err());
        // With --allow-insecure-http, non-loopback http:// is normalized.
        assert_eq!(
            normalize_cli_server("http://192.168.1.10:8431/app/?foo=1#chat", true).unwrap(),
            "http://192.168.1.10:8431/app"
        );
        assert_eq!(normalize_cli_server("http://example.com:8431/", true).unwrap(), "http://example.com:8431");
    }
}
