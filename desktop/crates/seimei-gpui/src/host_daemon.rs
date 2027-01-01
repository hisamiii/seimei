//! Desktop chrome: tray icon, autostart, single-instance guard, presence reporting, and brand sync.

use std::fs::{self, File, OpenOptions};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;
#[cfg(windows)]
use std::time::Instant;

use auto_launch::AutoLaunchBuilder;
use seimei_client::device::{self, Error, Session};
use serde_json::json;
use tokio::sync::{broadcast, oneshot, watch};
use tokio::task::JoinHandle;
use tray_icon::menu::{IsMenuItem, Menu, MenuEvent, MenuItem, PredefinedMenuItem};
use tray_icon::{Icon as TrayIconImage, TrayIcon, TrayIconBuilder};

const FRESH_INTERVAL: Duration = Duration::from_secs(600);
const PRESENCE_DEBOUNCE: Duration = Duration::from_millis(120);
const UNPAIRED: &str = "not paired";
const TRAY_ICON_PNG: &[u8] = include_bytes!("../assets/icons/tray.png");

static GLOBAL_HOST: OnceLock<Arc<GpuiHost>> = OnceLock::new();

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PresenceState {
    pub view: String,
    pub focused: bool,
}

impl Default for PresenceState {
    fn default() -> Self {
        PresenceState { view: "chat".into(), focused: true }
    }
}

/// Lifecycle and daemon events broadcast to `main.rs` and `SeimeiApp`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum HostEvent {
    /// Open or focus the main window (tray Open, notification click, or second-instance launch).
    ShowWindow,
    /// Terminate the entire process (tray Quit).
    Quit,
    /// Pairing ended via server revocation (`Error::Unpaired`) or user-initiated unpair.
    Forgotten { note: String },
    /// Server brand name changed (e.g. from `/api/hello`).
    BrandChanged { brand: String },
}

pub struct GpuiHost {
    dir: PathBuf,
    session: Mutex<Option<Arc<Session>>>,
    tasks: Mutex<Vec<JoinHandle<()>>>,
    status: Mutex<String>,
    brand: Mutex<String>,
    note: Mutex<Option<String>>,
    presence_tx: watch::Sender<PresenceState>,
    events_tx: broadcast::Sender<HostEvent>,
    shutdown_flag: AtomicBool,
}

impl GpuiHost {
    /// Creates and registers the process-wide `GpuiHost` owned by `main.rs`.
    pub fn init_global(dir: PathBuf) -> Arc<Self> {
        GLOBAL_HOST.get_or_init(|| Self::new_isolated(dir)).clone()
    }

    /// Returns the process-wide `GpuiHost`, if initialized by `main.rs`.
    pub fn global() -> Option<Arc<Self>> {
        GLOBAL_HOST.get().cloned()
    }

    /// Returns the process-wide `GpuiHost` when initialized, or creates a standalone instance.
    pub fn new(dir: PathBuf) -> Arc<Self> {
        if let Some(existing) = GLOBAL_HOST.get() {
            return existing.clone();
        }
        Self::new_isolated(dir)
    }

    /// Creates a fresh non-global `GpuiHost` (useful in tests).
    pub fn new_isolated(dir: PathBuf) -> Arc<Self> {
        let initial_brand = device::load_pairing(&dir)
            .and_then(|p| p.brand)
            .map(|b| device::normalize_brand(Some(&b)))
            .unwrap_or_else(|| device::DEFAULT_BRAND.into());
        let (presence_tx, _) = watch::channel(PresenceState::default());
        let (events_tx, _) = broadcast::channel(64);
        Arc::new(GpuiHost {
            dir,
            session: Mutex::new(None),
            tasks: Mutex::new(Vec::new()),
            status: Mutex::new(UNPAIRED.into()),
            brand: Mutex::new(initial_brand),
            note: Mutex::new(None),
            presence_tx,
            events_tx,
            shutdown_flag: AtomicBool::new(false),
        })
    }

    pub fn subscribe(&self) -> broadcast::Receiver<HostEvent> {
        self.events_tx.subscribe()
    }

    pub fn request_show(&self) {
        let _ = self.events_tx.send(HostEvent::ShowWindow);
    }

    pub fn request_quit(&self) {
        let _ = self.events_tx.send(HostEvent::Quit);
    }

    pub fn is_shutting_down(&self) -> bool {
        self.shutdown_flag.load(Ordering::SeqCst)
    }

    pub fn status(&self) -> String {
        self.status.lock().unwrap().clone()
    }

    pub fn brand(&self) -> String {
        self.brand.lock().unwrap().clone()
    }

    pub fn set_brand(&self, raw: &str) {
        let next = device::normalize_brand(Some(raw));
        let mut cur = self.brand.lock().unwrap();
        if *cur == next {
            return;
        }
        *cur = next.clone();
        drop(cur);
        let _ = self.events_tx.send(HostEvent::BrandChanged { brand: next });
    }

    pub fn take_note(&self) -> Option<String> {
        self.note.lock().unwrap().take()
    }

    pub fn clear_note(&self) {
        self.note.lock().unwrap().take();
    }

    pub fn session(&self) -> Option<Arc<Session>> {
        self.session.lock().unwrap().clone()
    }

    pub fn is_paired(&self) -> bool {
        self.session.lock().unwrap().is_some()
    }

    pub fn device_id(&self) -> Option<String> {
        self.session.lock().unwrap().as_ref().map(|s| s.pairing.device.clone())
    }

    pub fn autostart(&self) -> bool {
        autostart_enabled()
    }

    pub fn set_autostart(&self, enabled: bool) -> Result<(), String> {
        set_autostart(enabled)
    }

    pub fn set_window_focused(&self, focused: bool) {
        self.presence_tx.send_if_modified(|cur| {
            if cur.focused == focused {
                false
            } else {
                cur.focused = focused;
                true
            }
        });
    }

    pub fn set_view(&self, view: impl Into<String>) {
        let view = view.into();
        self.presence_tx.send_if_modified(|cur| {
            if cur.view == view {
                false
            } else {
                cur.view = view;
                true
            }
        });
    }

    pub fn set_presence(&self, view: impl Into<String>, focused: bool) {
        let next = PresenceState { view: view.into(), focused };
        self.presence_tx.send_if_modified(|cur| {
            if *cur == next {
                false
            } else {
                *cur = next;
                true
            }
        });
    }

    pub fn current_presence(&self) -> PresenceState {
        self.presence_tx.borrow().clone()
    }

    /// Starts presence reporter, 10-min token refresh, and `/api/hello` brand sync.
    pub fn start(self: &Arc<Self>, rt: &crate::runtime::AppRuntime, session: Arc<Session>) {
        self.stop_tasks();
        if let Some(b) = session.pairing.brand.as_deref() {
            self.set_brand(b);
        }
        self.clear_note();
        *self.session.lock().unwrap() = Some(session.clone());
        *self.status.lock().unwrap() = "connected".into();
        let h_presence = rt.spawn(self.clone().presence_loop(session.clone()));
        let h_fresh = rt.spawn(self.clone().fresh_loop(session.clone()));
        let h_brand = rt.spawn(self.clone().refresh_brand(session));
        *self.tasks.lock().unwrap() = vec![h_presence, h_fresh, h_brand];
    }

    async fn refresh_brand(self: Arc<Self>, session: Arc<Session>) {
        if let Ok(b) = session.server.hello().await {
            self.set_brand(&b);
        }
    }

    async fn presence_loop(self: Arc<Self>, session: Arc<Session>) {
        let mut rx = self.presence_tx.subscribe();
        let initial = rx.borrow_and_update().clone();
        let _ = session.post("api/presence", json!({"view": initial.view, "focused": initial.focused})).await;
        while rx.changed().await.is_ok() {
            tokio::time::sleep(PRESENCE_DEBOUNCE).await;
            let state = rx.borrow_and_update().clone();
            let _ = session.post("api/presence", json!({"view": state.view, "focused": state.focused})).await;
        }
    }

    /// Renews the 12h device token proactively and catches background unpairings even when idle.
    async fn fresh_loop(self: Arc<Self>, session: Arc<Session>) {
        loop {
            tokio::time::sleep(FRESH_INTERVAL).await;
            if let Err(Error::Unpaired) = session.token().await {
                self.forget_local(&Error::Unpaired.to_string());
                return;
            }
        }
    }

    /// Aborts all background host tasks and drops the active session.
    pub fn stop_tasks(&self) {
        for task in self.tasks.lock().unwrap().drain(..) {
            task.abort();
        }
        *self.session.lock().unwrap() = None;
    }

    /// Cleanly shuts down background tasks on process exit. Idempotent.
    pub fn shutdown(&self) {
        if self.shutdown_flag.swap(true, Ordering::SeqCst) {
            return;
        }
        self.stop_tasks();
        *self.status.lock().unwrap() = "offline".into();
    }

    /// Clears local pairing credentials (`seimei.json`, `device.pem`), resets state, and notifies UI.
    pub fn forget_local(self: &Arc<Self>, note: &str) {
        self.stop_tasks();
        device::forget(&self.dir);
        self.set_brand(device::DEFAULT_BRAND);
        *self.status.lock().unwrap() = UNPAIRED.into();
        *self.note.lock().unwrap() = if note.is_empty() { None } else { Some(note.into()) };
        let _ = self.events_tx.send(HostEvent::Forgotten { note: note.into() });
    }

    /// Revokes this device on the server (when paired), removes local pairing files, and notifies UI.
    pub fn unpair_and_forget(
        self: &Arc<Self>,
        rt: &crate::runtime::AppRuntime,
    ) -> oneshot::Receiver<Result<String, String>> {
        let host = self.clone();
        rt.dispatch(async move {
            let Some(session) = host.session() else {
                let note = "This computer was unpaired.".to_string();
                host.forget_local(&note);
                return Ok(note);
            };
            let path = format!("api/devices/{}/revoke", session.pairing.device);
            let note = match session.post(&path, json!({})).await {
                Ok(_) | Err(Error::Unpaired) => Error::Unpaired.to_string(),
                Err(e) => {
                    format!("Unpaired here only: the server wasn't told ({e}). Remove this computer there too.")
                }
            };
            host.forget_local(&note);
            Ok(note)
        })
    }
}

// ---------- autostart (XDG .desktop / macOS LaunchAgent / Windows Run key) ----------

fn build_auto_launch() -> Result<auto_launch::AutoLaunch, String> {
    let exe = std::env::current_exe().map_err(|e| format!("couldn't locate executable: {e}"))?;
    let exe_str = exe.to_str().ok_or_else(|| "executable path is not valid UTF-8".to_string())?;
    let mut b = AutoLaunchBuilder::new();
    b.set_app_name("seimei").set_app_path(exe_str).set_args(&["--hidden"]);
    #[cfg(target_os = "linux")]
    b.set_linux_launch_mode(auto_launch::LinuxLaunchMode::XdgAutostart);
    #[cfg(target_os = "macos")]
    b.set_macos_launch_mode(auto_launch::MacOSLaunchMode::LaunchAgent);
    #[cfg(target_os = "windows")]
    b.set_windows_enable_mode(auto_launch::WindowsEnableMode::CurrentUser);
    b.build().map_err(|e| e.to_string())
}

pub fn autostart_enabled() -> bool {
    build_auto_launch().and_then(|a| a.is_enabled().map_err(|e| e.to_string())).unwrap_or(false)
}

pub fn set_autostart(enabled: bool) -> Result<(), String> {
    let auto = build_auto_launch()?;
    if enabled { auto.enable() } else { auto.disable() }.map_err(|e| e.to_string())
}

// ---------- single-instance lock & IPC show signal ----------

pub struct SingleInstanceGuard {
    _lock_file: File,
    ipc_path: PathBuf,
    stop: Arc<AtomicBool>,
}

impl Drop for SingleInstanceGuard {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        let _ = fs::remove_file(&self.ipc_path);
    }
}

pub enum SingleInstance {
    Primary(SingleInstanceGuard),
    Secondary,
}

#[cfg(unix)]
fn unix_socket_path(data_dir: &Path) -> PathBuf {
    let direct = data_dir.join("instance.sock");
    if direct.as_os_str().len() <= 95 {
        return direct;
    }
    let mut h = DefaultHasher::new();
    data_dir.hash(&mut h);
    std::env::temp_dir().join(format!("seimei-inst-{:016x}.sock", h.finish()))
}

#[cfg(unix)]
fn signal_primary_unix(sock_path: &Path) -> bool {
    use std::os::unix::net::UnixStream;
    for _ in 0..10 {
        if let Ok(mut stream) = UnixStream::connect(sock_path) {
            let _ = stream.write_all(b"show\n");
            let _ = stream.flush();
            return true;
        }
        std::thread::sleep(Duration::from_millis(30));
    }
    false
}

#[cfg(windows)]
fn signal_primary_windows(port_path: &Path) -> bool {
    use std::net::TcpStream;
    for _ in 0..10 {
        if let Ok(text) = fs::read_to_string(port_path) {
            let mut parts = text.split_whitespace();
            if let (Some(port_str), Some(nonce)) = (parts.next(), parts.next())
                && let Ok(port) = port_str.parse::<u16>()
                && let Ok(mut stream) = TcpStream::connect(("127.0.0.1", port))
            {
                let _ = write!(stream, "show {nonce}\n");
                let _ = stream.flush();
                return true;
            }
        }
        std::thread::sleep(Duration::from_millis(30));
    }
    false
}

/// Acquires an exclusive per-data-dir instance lock.
/// A second launch signals the running instance to show/focus its window and returns `Secondary`.
pub fn acquire_single_instance(data_dir: &Path, on_show: Arc<dyn Fn() + Send + Sync>) -> SingleInstance {
    let _ = fs::create_dir_all(data_dir);
    let lock_path = data_dir.join("instance.lock");
    let lock_file = match OpenOptions::new().read(true).write(true).create(true).truncate(false).open(&lock_path) {
        Ok(f) => f,
        Err(e) => {
            eprintln!("seimei: single-instance lock open failed: {e}");
            return SingleInstance::Primary(SingleInstanceGuard {
                _lock_file: File::open(&lock_path).unwrap_or_else(|_| {
                    OpenOptions::new()
                        .read(true)
                        .write(true)
                        .create(true)
                        .truncate(false)
                        .open(std::env::temp_dir().join("seimei-fallback.lock"))
                        .expect("fallback lock")
                }),
                ipc_path: PathBuf::new(),
                stop: Arc::new(AtomicBool::new(false)),
            });
        }
    };

    if lock_file.try_lock().is_err() {
        #[cfg(unix)]
        {
            let sock_path = unix_socket_path(data_dir);
            let _ = signal_primary_unix(&sock_path);
        }
        #[cfg(windows)]
        {
            let port_path = data_dir.join("instance.port");
            let _ = signal_primary_windows(&port_path);
        }
        return SingleInstance::Secondary;
    }

    let stop = Arc::new(AtomicBool::new(false));

    #[cfg(unix)]
    let ipc_path = {
        use std::os::unix::fs::PermissionsExt;
        use std::os::unix::net::UnixListener;
        let sock_path = unix_socket_path(data_dir);
        let _ = fs::remove_file(&sock_path);
        if let Ok(listener) = UnixListener::bind(&sock_path) {
            let _ = fs::set_permissions(&sock_path, fs::Permissions::from_mode(0o600));
            let stop_c = stop.clone();
            let _ = std::thread::Builder::new().name("seimei-instance".into()).spawn(move || {
                for incoming in listener.incoming() {
                    if stop_c.load(Ordering::SeqCst) {
                        break;
                    }
                    if let Ok(mut stream) = incoming {
                        let mut buf = [0u8; 32];
                        let n = stream.read(&mut buf).unwrap_or(0);
                        if std::str::from_utf8(&buf[..n]).is_ok_and(|s| s.trim() == "show") {
                            on_show();
                        }
                    }
                }
            });
        }
        sock_path
    };

    #[cfg(windows)]
    let ipc_path = {
        use std::net::TcpListener;
        let port_path = data_dir.join("instance.port");
        if let Ok(listener) = TcpListener::bind("127.0.0.1:0")
            && let Ok(addr) = listener.local_addr()
        {
            let mut h = DefaultHasher::new();
            std::process::id().hash(&mut h);
            Instant::now().hash(&mut h);
            let nonce = format!("{:016x}", h.finish());
            let _ = device::write(&port_path, format!("{} {nonce}\n", addr.port()).as_bytes(), true);
            let stop_c = stop.clone();
            let _ = std::thread::Builder::new().name("seimei-instance".into()).spawn(move || {
                let want = format!("show {nonce}");
                for incoming in listener.incoming() {
                    if stop_c.load(Ordering::SeqCst) {
                        break;
                    }
                    if let Ok(mut stream) = incoming {
                        let mut buf = [0u8; 64];
                        let n = stream.read(&mut buf).unwrap_or(0);
                        if std::str::from_utf8(&buf[..n]).is_ok_and(|s| s.trim() == want) {
                            on_show();
                        }
                    }
                }
            });
        }
        port_path
    };

    SingleInstance::Primary(SingleInstanceGuard { _lock_file: lock_file, ipc_path, stop })
}

// ---------- system tray icon & menu ----------

fn load_tray_icon() -> Result<TrayIconImage, String> {
    static CACHED: OnceLock<(Vec<u8>, u32, u32)> = OnceLock::new();
    let (rgba, w, h) = CACHED.get_or_init(|| {
        if let Ok(img) = image::load_from_memory(TRAY_ICON_PNG) {
            let rgba = img.to_rgba8();
            let (w, h) = rgba.dimensions();
            return (rgba.into_raw(), w, h);
        }
        let mut px = Vec::with_capacity(16 * 16 * 4);
        for _ in 0..(16 * 16) {
            px.extend_from_slice(&[92, 74, 114, 255]);
        }
        (px, 16, 16)
    });
    TrayIconImage::from_rgba(rgba.clone(), *w, *h).map_err(|e| e.to_string())
}

struct TrayHandles {
    tray: TrayIcon,
    state: MenuItem,
    open: MenuItem,
    login: tray_icon::menu::CheckMenuItem,
    last_text: String,
    last_brand: String,
}

fn build_tray_handles(host: &GpuiHost) -> Result<TrayHandles, String> {
    let at_login = host.autostart();
    let b = host.brand();
    let state = MenuItem::with_id("state", format!("{b}: {}", host.status()), false, None);
    let open = MenuItem::with_id("open", format!("Open {b}"), true, None);
    let sep1 = PredefinedMenuItem::separator();
    let login = tray_icon::menu::CheckMenuItem::with_id("login", "Start at login", true, at_login, None);
    let sep2 = PredefinedMenuItem::separator();
    let unpair = MenuItem::with_id("unpair", "Unpair", true, None);
    let quit = MenuItem::with_id("quit", "Quit", true, None);

    let items: [&dyn IsMenuItem; 7] = [&state, &open, &sep1, &login, &sep2, &unpair, &quit];
    let menu = Menu::with_items(&items).map_err(|e| e.to_string())?;
    let icon = load_tray_icon()?;
    let tray = TrayIconBuilder::new()
        .with_id("main")
        .with_icon(icon)
        .with_tooltip(&b)
        .with_menu(Box::new(menu))
        .build()
        .map_err(|e| e.to_string())?;

    Ok(TrayHandles { tray, state, open, login, last_text: String::new(), last_brand: b })
}

fn handle_tray_menu_event(
    event: MenuEvent,
    handles: &TrayHandles,
    host: &Arc<GpuiHost>,
    rt: &Arc<crate::runtime::AppRuntime>,
) {
    match event.id().as_ref() {
        "open" => host.request_show(),
        "login" => {
            let on = handles.login.is_checked();
            if let Err(e) = host.set_autostart(on) {
                eprintln!("seimei: start at login: {e}");
                handles.login.set_checked(!on);
            }
        }
        "unpair" => {
            if host.is_paired() {
                drop(host.unpair_and_forget(rt));
            } else {
                host.request_show();
            }
        }
        "quit" => host.request_quit(),
        _ => {}
    }
}

fn refresh_tray_indicator(handles: &mut TrayHandles, host: &GpuiHost) {
    let b = host.brand();
    if b != handles.last_brand {
        handles.open.set_text(format!("Open {b}"));
        handles.last_brand = b.clone();
    }
    let text = format!("{b}: {}", host.status());
    if text != handles.last_text {
        handles.state.set_text(&text);
        let _ = handles.tray.set_tooltip(Some(&text));
        handles.last_text = text;
    }
}

/// Starts the OS system tray icon and menu.
/// Degrades gracefully without crashing in headless or trayless desktop sessions.
pub fn start_tray(host: Arc<GpuiHost>, rt: Arc<crate::runtime::AppRuntime>, cx: &gpui::App) {
    #[cfg(target_os = "linux")]
    {
        let _ = cx;
        if std::env::var_os("DISPLAY").is_none() && std::env::var_os("WAYLAND_DISPLAY").is_none() {
            eprintln!("seimei: tray disabled in headless session");
            return;
        }
        let _ = std::thread::Builder::new().name("seimei-tray".into()).spawn(move || {
            if gtk::init().is_err() {
                eprintln!("seimei: tray unavailable (GTK init failed)");
                return;
            }
            let handles = match build_tray_handles(&host) {
                Ok(h) => std::rc::Rc::new(std::cell::RefCell::new(h)),
                Err(e) => {
                    eprintln!("seimei: tray unavailable: {e}");
                    return;
                }
            };
            refresh_tray_indicator(&mut handles.borrow_mut(), &host);

            let h_menu = handles.clone();
            let host_menu = host.clone();
            let rt_menu = rt.clone();
            glib::timeout_add_local(Duration::from_millis(100), move || {
                if host_menu.is_shutting_down() {
                    gtk::main_quit();
                    return glib::ControlFlow::Break;
                }
                while let Ok(ev) = MenuEvent::receiver().try_recv() {
                    handle_tray_menu_event(ev, &h_menu.borrow(), &host_menu, &rt_menu);
                }
                glib::ControlFlow::Continue
            });

            let h_ind = handles.clone();
            let host_ind = host.clone();
            glib::timeout_add_local(Duration::from_secs(2), move || {
                if host_ind.is_shutting_down() {
                    return glib::ControlFlow::Break;
                }
                refresh_tray_indicator(&mut h_ind.borrow_mut(), &host_ind);
                glib::ControlFlow::Continue
            });

            gtk::main();
        });
    }

    #[cfg(not(target_os = "linux"))]
    {
        cx.spawn(async move |cx| {
            let mut handles = match build_tray_handles(&host) {
                Ok(h) => h,
                Err(e) => {
                    eprintln!("seimei: tray unavailable: {e}");
                    return;
                }
            };
            refresh_tray_indicator(&mut handles, &host);
            let mut ticks: u32 = 0;
            loop {
                cx.background_executor().timer(Duration::from_millis(100)).await;
                if host.is_shutting_down() {
                    break;
                }
                while let Ok(ev) = MenuEvent::receiver().try_recv() {
                    handle_tray_menu_event(ev, &handles, &host, &rt);
                }
                ticks = ticks.wrapping_add(1);
                if ticks.is_multiple_of(20) {
                    refresh_tray_indicator(&mut handles, &host);
                }
            }
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicUsize;

    fn temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("seimei-gpui-host-test-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn forget_local_deletes_files_and_notifies_subscribers() {
        let dir = temp_dir("forget");
        let key = device::new_key();
        let pairing = device::Pairing {
            server: "https://h.example".into(),
            device: "dev1".into(),
            name: "desk".into(),
            brand: Some("kuro".into()),
        };
        device::save(&dir, &pairing, &key).unwrap();
        assert!(device::load(&dir).is_some());

        let host = GpuiHost::new_isolated(dir.clone());
        assert_eq!(host.brand(), "kuro");
        let mut rx = host.subscribe();

        host.forget_local("This computer was unpaired.");
        assert!(device::load(&dir).is_none());
        assert_eq!(host.brand(), device::DEFAULT_BRAND);
        assert_eq!(host.status(), UNPAIRED);
        assert_eq!(host.take_note().as_deref(), Some("This computer was unpaired."));
        assert_eq!(host.take_note(), None);

        let mut saw_brand = false;
        let mut saw_forgotten = false;
        while let Ok(ev) = rx.try_recv() {
            match ev {
                HostEvent::BrandChanged { brand } if brand == device::DEFAULT_BRAND => saw_brand = true,
                HostEvent::Forgotten { note } if note == "This computer was unpaired." => saw_forgotten = true,
                _ => {}
            }
        }
        assert!(saw_brand);
        assert!(saw_forgotten);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn single_instance_signals_primary_and_releases_on_drop() {
        let dir = temp_dir("single-inst");
        let hits = Arc::new(AtomicUsize::new(0));
        let hits_cb = hits.clone();
        let first = acquire_single_instance(
            &dir,
            Arc::new(move || {
                hits_cb.fetch_add(1, Ordering::SeqCst);
            }),
        );
        let guard = match first {
            SingleInstance::Primary(g) => g,
            SingleInstance::Secondary => panic!("first instance must be primary"),
        };

        let second = acquire_single_instance(&dir, Arc::new(|| {}));
        assert!(matches!(second, SingleInstance::Secondary));

        for _ in 0..40 {
            if hits.load(Ordering::SeqCst) > 0 {
                break;
            }
            std::thread::sleep(Duration::from_millis(15));
        }
        assert_eq!(hits.load(Ordering::SeqCst), 1);

        drop(guard);
        let third = acquire_single_instance(&dir, Arc::new(|| {}));
        assert!(matches!(third, SingleInstance::Primary(_)));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn tray_icon_decodes() {
        assert!(load_tray_icon().is_ok());
    }

    #[test]
    fn presence_updates_view_and_focus() {
        let dir = temp_dir("presence");
        let host = GpuiHost::new_isolated(dir.clone());
        assert_eq!(host.current_presence(), PresenceState { view: "chat".into(), focused: true });

        host.set_view("agents");
        assert_eq!(host.current_presence(), PresenceState { view: "agents".into(), focused: true });

        host.set_window_focused(false);
        assert_eq!(host.current_presence(), PresenceState { view: "agents".into(), focused: false });

        host.set_presence("hidden", false);
        assert_eq!(host.current_presence(), PresenceState { view: "hidden".into(), focused: false });
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn shutdown_is_idempotent() {
        let dir = temp_dir("shutdown");
        let host = GpuiHost::new_isolated(dir.clone());
        host.shutdown();
        host.shutdown();
        assert!(host.is_shutting_down());
        assert_eq!(host.status(), "offline");
        let _ = fs::remove_dir_all(&dir);
    }
}
