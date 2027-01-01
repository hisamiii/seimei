//! Pure D-Bus Linux system tray implementing `org.kde.StatusNotifierItem` and `com.canonical.dbusmenu`.
//! Replaces GTK3 / libayatana-appindicator so the desktop binary does not link or initialize GTK or GLib.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use futures_util::StreamExt;
use zbus::connection::Builder as ConnectionBuilder;
use zbus::fdo::DBusProxy;
use zbus::object_server::SignalEmitter;
use zbus::{OwnedObjectPath, OwnedVariant, Variant};

use crate::host_daemon::{GpuiHost, HostSettings, TRAY_ICON_PNG};
use crate::runtime::AppRuntime;

const SNI_PATH: &str = "/StatusNotifierItem";
const MENU_PATH: &str = "/MenuBar";
const WATCHER_NAME: &str = "org.kde.StatusNotifierWatcher";
const WATCHER_PATH: &str = "/StatusNotifierWatcher";
const WATCHER_IFACE: &str = "org.kde.StatusNotifierWatcher";

const ID_ROOT: i32 = 0;
const ID_STATE: i32 = 1;
const ID_OPEN: i32 = 2;
const ID_SEP1: i32 = 3;
const ID_CONTROL: i32 = 4;
const ID_COMMANDS: i32 = 5;
const ID_LOGIN: i32 = 6;
const ID_SEP2: i32 = 7;
const ID_STOP: i32 = 8;
const ID_UNPAIR: i32 = 9;
const ID_QUIT: i32 = 10;

type Pixmap = (i32, i32, Vec<u8>);
type ToolTip = (String, Vec<Pixmap>, String, String);
type MenuProps = HashMap<String, OwnedVariant>;
type MenuLayoutNode = (i32, MenuProps, Vec<OwnedVariant>);

/// Converts RGBA8 pixels into SNI ARGB32 network-byte-order pixels (`[A, R, G, B]`).
fn rgba_to_argb_be(rgba: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(rgba.len());
    for px in rgba.as_chunks::<4>().0 {
        out.extend_from_slice(&[px[3], px[0], px[1], px[2]]);
    }
    out
}

pub(crate) fn load_icon_pixmap() -> Pixmap {
    static CACHED: OnceLock<Pixmap> = OnceLock::new();
    CACHED
        .get_or_init(|| {
            if let Ok(img) = image::load_from_memory(TRAY_ICON_PNG) {
                let rgba = img.to_rgba8();
                let (w, h) = rgba.dimensions();
                return (w as i32, h as i32, rgba_to_argb_be(rgba.as_raw()));
            }
            let mut argb = Vec::with_capacity(16 * 16 * 4);
            for _ in 0..(16 * 16) {
                argb.extend_from_slice(&[255, 92, 74, 114]);
            }
            (16, 16, argb)
        })
        .clone()
}

fn owned_str(s: &str) -> OwnedVariant {
    Variant::from(s).try_into().expect("string converts to OwnedVariant")
}

fn owned_bool(b: bool) -> OwnedVariant {
    OwnedVariant::from(b)
}

fn owned_i32(n: i32) -> OwnedVariant {
    OwnedVariant::from(n)
}

fn filter_props(props: MenuProps, requested: &[String]) -> MenuProps {
    if requested.is_empty() {
        return props;
    }
    props.into_iter().filter(|(k, _)| requested.iter().any(|r| r == k)).collect()
}

fn item_props(id: i32, host: &GpuiHost) -> Option<MenuProps> {
    let mut m = HashMap::new();
    match id {
        ID_ROOT => {
            m.insert("children-display".into(), owned_str("submenu"));
        }
        ID_STATE => {
            m.insert("label".into(), owned_str(&host.indicator_text()));
            m.insert("enabled".into(), owned_bool(false));
        }
        ID_OPEN => {
            m.insert("label".into(), owned_str(&format!("Open {}", host.brand())));
            m.insert("enabled".into(), owned_bool(true));
        }
        ID_SEP1 | ID_SEP2 => {
            m.insert("type".into(), owned_str("separator"));
        }
        ID_CONTROL => {
            m.insert("label".into(), owned_str("Allow control"));
            m.insert("enabled".into(), owned_bool(true));
            m.insert("toggle-type".into(), owned_str("checkmark"));
            m.insert("toggle-state".into(), owned_i32(i32::from(host.settings().control)));
        }
        ID_COMMANDS => {
            m.insert("label".into(), owned_str("Allow commands"));
            m.insert("enabled".into(), owned_bool(true));
            m.insert("toggle-type".into(), owned_str("checkmark"));
            m.insert("toggle-state".into(), owned_i32(i32::from(host.settings().commands)));
        }
        ID_LOGIN => {
            m.insert("label".into(), owned_str("Start at login"));
            m.insert("enabled".into(), owned_bool(true));
            m.insert("toggle-type".into(), owned_str("checkmark"));
            m.insert("toggle-state".into(), owned_i32(i32::from(host.autostart())));
        }
        ID_STOP => {
            m.insert("label".into(), owned_str("Stop the agent"));
            m.insert("enabled".into(), owned_bool(true));
        }
        ID_UNPAIR => {
            m.insert("label".into(), owned_str("Unpair"));
            m.insert("enabled".into(), owned_bool(true));
        }
        ID_QUIT => {
            m.insert("label".into(), owned_str("Quit"));
            m.insert("enabled".into(), owned_bool(true));
        }
        _ => return None,
    }
    Some(m)
}

fn build_layout(parent_id: i32, recursion_depth: i32, property_names: &[String], host: &GpuiHost) -> MenuLayoutNode {
    let props = item_props(parent_id, host).map(|p| filter_props(p, property_names)).unwrap_or_default();
    if parent_id != ID_ROOT || recursion_depth == 0 {
        return (parent_id, props, Vec::new());
    }
    let child_ids =
        [ID_STATE, ID_OPEN, ID_SEP1, ID_CONTROL, ID_COMMANDS, ID_LOGIN, ID_SEP2, ID_STOP, ID_UNPAIR, ID_QUIT];
    let mut children = Vec::with_capacity(child_ids.len());
    for cid in child_ids {
        if let Some(cprops) = item_props(cid, host) {
            let filtered = filter_props(cprops, property_names);
            let node: MenuLayoutNode = (cid, filtered, Vec::new());
            if let Ok(val) = OwnedVariant::try_from(Variant::from(node)) {
                children.push(val);
            }
        }
    }
    (parent_id, props, children)
}

fn dispatch_menu_click(id: i32, host: &Arc<GpuiHost>, rt: &Arc<AppRuntime>) -> bool {
    match id {
        ID_OPEN => {
            host.request_show();
            false
        }
        ID_CONTROL => {
            let next = !host.settings().control;
            host.set_control(next);
            true
        }
        ID_COMMANDS => {
            let next = !host.settings().commands;
            host.set_commands(next);
            true
        }
        ID_LOGIN => {
            let next = !host.autostart();
            if let Err(e) = host.set_autostart(next) {
                eprintln!("seimei: start at login: {e}");
            }
            true
        }
        ID_STOP => {
            host.emergency_stop();
            true
        }
        ID_UNPAIR => {
            if host.is_paired() {
                drop(host.unpair_and_forget(rt));
            } else {
                host.request_show();
            }
            true
        }
        ID_QUIT => {
            host.request_quit();
            false
        }
        _ => false,
    }
}

struct StatusNotifierItem {
    host: Arc<GpuiHost>,
    pixmap: Pixmap,
}

#[zbus::interface(name = "org.kde.StatusNotifierItem")]
impl StatusNotifierItem {
    #[zbus(property)]
    fn category(&self) -> &'static str {
        "ApplicationStatus"
    }

    #[zbus(property)]
    fn id(&self) -> &'static str {
        "seimei-desktop"
    }

    #[zbus(property)]
    fn title(&self) -> String {
        self.host.brand()
    }

    #[zbus(property)]
    fn status(&self) -> &'static str {
        "Active"
    }

    #[zbus(property)]
    fn window_id(&self) -> i32 {
        0
    }

    #[zbus(property)]
    fn icon_name(&self) -> &'static str {
        ""
    }

    #[zbus(property)]
    fn icon_pixmap(&self) -> Vec<Pixmap> {
        vec![self.pixmap.clone()]
    }

    #[zbus(property)]
    fn overlay_icon_name(&self) -> &'static str {
        ""
    }

    #[zbus(property)]
    fn overlay_icon_pixmap(&self) -> Vec<Pixmap> {
        Vec::new()
    }

    #[zbus(property)]
    fn attention_icon_name(&self) -> &'static str {
        ""
    }

    #[zbus(property)]
    fn attention_icon_pixmap(&self) -> Vec<Pixmap> {
        Vec::new()
    }

    #[zbus(property)]
    fn attention_movie_name(&self) -> &'static str {
        ""
    }

    #[zbus(property)]
    fn icon_theme_path(&self) -> &'static str {
        ""
    }

    #[zbus(property)]
    fn tool_tip(&self) -> ToolTip {
        (String::new(), Vec::new(), self.host.brand(), self.host.indicator_text())
    }

    #[zbus(property)]
    fn item_is_menu(&self) -> bool {
        false
    }

    #[zbus(property)]
    fn menu(&self) -> OwnedObjectPath {
        OwnedObjectPath::try_from(MENU_PATH).expect("valid menu path")
    }

    fn activate(&self, _x: i32, _y: i32) {
        self.host.request_show();
    }

    fn secondary_activate(&self, _x: i32, _y: i32) {
        self.host.request_show();
    }

    fn context_menu(&self, _x: i32, _y: i32) {}

    fn scroll(&self, _delta: i32, _orientation: &str) {}

    #[zbus(signal)]
    async fn new_title(emitter: &SignalEmitter<'_>) -> zbus::Result<()>;

    #[zbus(signal)]
    async fn new_icon(emitter: &SignalEmitter<'_>) -> zbus::Result<()>;

    #[zbus(signal)]
    async fn new_tool_tip(emitter: &SignalEmitter<'_>) -> zbus::Result<()>;

    #[zbus(signal)]
    async fn new_status(emitter: &SignalEmitter<'_>, status: &str) -> zbus::Result<()>;
}

struct DbusMenu {
    host: Arc<GpuiHost>,
    rt: Arc<AppRuntime>,
    revision: Arc<AtomicU32>,
}

#[zbus::interface(name = "com.canonical.dbusmenu")]
impl DbusMenu {
    #[zbus(property)]
    fn version(&self) -> u32 {
        3
    }

    #[zbus(property)]
    fn text_direction(&self) -> &'static str {
        "ltr"
    }

    #[zbus(property)]
    fn status(&self) -> &'static str {
        "normal"
    }

    #[zbus(property)]
    fn icon_theme_path(&self) -> Vec<String> {
        Vec::new()
    }

    fn get_layout(&self, parent_id: i32, recursion_depth: i32, property_names: Vec<String>) -> (u32, MenuLayoutNode) {
        let rev = self.revision.load(Ordering::Relaxed);
        (rev, build_layout(parent_id, recursion_depth, &property_names, &self.host))
    }

    fn get_group_properties(&self, ids: Vec<i32>, property_names: Vec<String>) -> Vec<(i32, MenuProps)> {
        let mut out = Vec::new();
        for id in ids {
            if let Some(props) = item_props(id, &self.host) {
                out.push((id, filter_props(props, &property_names)));
            }
        }
        out
    }

    fn get_property(&self, id: i32, name: String) -> zbus::fdo::Result<OwnedVariant> {
        item_props(id, &self.host)
            .and_then(|mut props| props.remove(&name))
            .ok_or_else(|| zbus::fdo::Error::Failed(format!("unknown menu property {id}.{name}")))
    }

    async fn event(
        &self,
        #[zbus(signal_emitter)] emitter: SignalEmitter<'_>,
        id: i32,
        event_id: String,
        _data: OwnedVariant,
        _timestamp: u32,
    ) {
        if event_id == "clicked" && dispatch_menu_click(id, &self.host, &self.rt) {
            let rev = self.revision.fetch_add(1, Ordering::Relaxed).wrapping_add(1);
            let _ = Self::layout_updated(&emitter, rev, ID_ROOT).await;
        }
    }

    async fn event_group(
        &self,
        #[zbus(signal_emitter)] emitter: SignalEmitter<'_>,
        events: Vec<(i32, String, OwnedVariant, u32)>,
    ) -> Vec<i32> {
        let mut changed = false;
        let mut unknown = Vec::new();
        for (id, event_id, _, _) in events {
            if item_props(id, &self.host).is_none() {
                unknown.push(id);
                continue;
            }
            if event_id == "clicked" {
                changed |= dispatch_menu_click(id, &self.host, &self.rt);
            }
        }
        if changed {
            let rev = self.revision.fetch_add(1, Ordering::Relaxed).wrapping_add(1);
            let _ = Self::layout_updated(&emitter, rev, ID_ROOT).await;
        }
        unknown
    }

    fn about_to_show(&self, _id: i32) -> bool {
        true
    }

    fn about_to_show_group(&self, ids: Vec<i32>) -> (Vec<i32>, Vec<i32>) {
        let mut updates = Vec::new();
        let mut errors = Vec::new();
        for id in ids {
            if item_props(id, &self.host).is_some() {
                updates.push(id);
            } else {
                errors.push(id);
            }
        }
        (updates, errors)
    }

    #[zbus(signal)]
    async fn layout_updated(emitter: &SignalEmitter<'_>, revision: u32, parent: i32) -> zbus::Result<()>;

    #[zbus(signal)]
    async fn items_properties_updated(
        emitter: &SignalEmitter<'_>,
        updated_props: Vec<(i32, MenuProps)>,
        removed_props: Vec<(i32, Vec<String>)>,
    ) -> zbus::Result<()>;

    #[zbus(signal)]
    async fn item_activation_requested(emitter: &SignalEmitter<'_>, id: i32, timestamp: u32) -> zbus::Result<()>;
}

async fn register_with_watcher(conn: &zbus::Connection) {
    let Some(unique) = conn.unique_name() else {
        return;
    };
    let service = unique.as_str();
    let _ = conn
        .call_method(Some(WATCHER_NAME), WATCHER_PATH, Some(WATCHER_IFACE), "RegisterStatusNotifierItem", &(service,))
        .await;
}

/// Runs the Linux StatusNotifierItem tray service inside the shared Tokio runtime.
pub fn start(host: Arc<GpuiHost>, rt: Arc<AppRuntime>) {
    if std::env::var_os("DISPLAY").is_none() && std::env::var_os("WAYLAND_DISPLAY").is_none() {
        eprintln!("seimei: tray disabled in headless session");
        return;
    }

    let rt_handle = rt.clone();
    rt.spawn(async move {
        let revision = Arc::new(AtomicU32::new(1));
        let sni = StatusNotifierItem { host: host.clone(), pixmap: load_icon_pixmap() };
        let menu = DbusMenu { host: host.clone(), rt: rt_handle, revision: revision.clone() };

        let conn = match ConnectionBuilder::session().serve_at(SNI_PATH, sni).serve_at(MENU_PATH, menu).build().await {
            Ok(c) => c,
            Err(e) => {
                eprintln!("seimei: tray unavailable (D-Bus session failed): {e}");
                return;
            }
        };

        register_with_watcher(&conn).await;

        let mut owner_stream = match DBusProxy::new(&conn).await {
            Ok(proxy) => proxy.receive_name_owner_changed().await.ok(),
            Err(_) => None,
        };

        let mut last_brand = host.brand();
        let mut last_text = host.indicator_text();
        let mut last_settings: HostSettings = host.settings();
        let mut last_autostart = host.autostart();
        let mut tick = tokio::time::interval(Duration::from_secs(2));
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);

        loop {
            tokio::select! {
                _ = tick.tick() => {
                    if host.is_shutting_down() {
                        break;
                    }
                    let brand = host.brand();
                    let text = host.indicator_text();
                    let settings = host.settings();
                    let autostart = host.autostart();
                    let brand_changed = brand != last_brand;
                    let text_changed = text != last_text;
                    let toggles_changed = settings != last_settings || autostart != last_autostart;

                    if (brand_changed || text_changed)
                        && let Ok(iface) = conn.object_server().interface::<_, StatusNotifierItem>(SNI_PATH).await
                    {
                        let emitter = iface.signal_emitter();
                        if brand_changed {
                            let _ = StatusNotifierItem::new_title(emitter).await;
                        }
                        let _ = StatusNotifierItem::new_tool_tip(emitter).await;
                    }

                    if brand_changed || text_changed || toggles_changed {
                        last_brand = brand;
                        last_text = text;
                        last_settings = settings;
                        last_autostart = autostart;
                        let rev = revision.fetch_add(1, Ordering::Relaxed).wrapping_add(1);
                        if let Ok(iface) = conn.object_server().interface::<_, DbusMenu>(MENU_PATH).await {
                            let _ = DbusMenu::layout_updated(iface.signal_emitter(), rev, ID_ROOT).await;
                        }
                    }
                }
                ev = async {
                    match owner_stream.as_mut() {
                        Some(s) => s.next().await,
                        None => std::future::pending().await,
                    }
                } => {
                    let Some(sig) = ev else {
                        owner_stream = None;
                        continue;
                    };
                    if let Ok(args) = sig.args()
                        && args.name().as_str() == WATCHER_NAME
                        && args.new_owner().is_some()
                    {
                        register_with_watcher(&conn).await;
                    }
                }
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::path::PathBuf;

    fn temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("seimei-gpui-tray-test-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn icon_pixmap_converts_rgba_to_argb_big_endian() {
        assert_eq!(rgba_to_argb_be(&[10, 20, 30, 40, 1, 2, 3, 255]), vec![40, 10, 20, 30, 255, 1, 2, 3]);
        let (w, h, bytes) = load_icon_pixmap();
        assert!(w > 0 && h > 0);
        assert_eq!(bytes.len(), (w as usize) * (h as usize) * 4);
    }

    #[test]
    fn dbusmenu_layout_contains_expected_items_and_toggle_states() {
        let dir = temp_dir("layout");
        let host = GpuiHost::new_isolated(dir.clone());
        host.set_brand("kuro");

        let (id, props, children) = build_layout(ID_ROOT, -1, &[], &host);
        assert_eq!(id, ID_ROOT);
        assert!(props.contains_key("children-display"));
        assert_eq!(children.len(), 10);

        let state = item_props(ID_STATE, &host).unwrap();
        assert_eq!(state.get("enabled"), Some(&owned_bool(false)));
        assert_eq!(state.get("label"), Some(&owned_str("kuro: not paired")));

        let open = item_props(ID_OPEN, &host).unwrap();
        assert_eq!(open.get("label"), Some(&owned_str("Open kuro")));

        let control = item_props(ID_CONTROL, &host).unwrap();
        assert_eq!(control.get("toggle-type"), Some(&owned_str("checkmark")));
        assert_eq!(control.get("toggle-state"), Some(&owned_i32(1)));

        let commands = item_props(ID_COMMANDS, &host).unwrap();
        assert_eq!(commands.get("toggle-state"), Some(&owned_i32(0)));

        let sep = item_props(ID_SEP1, &host).unwrap();
        assert_eq!(sep.get("type"), Some(&owned_str("separator")));

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn menu_clicks_toggle_host_settings_and_emit_events() {
        let dir = temp_dir("clicks");
        let host = GpuiHost::new_isolated(dir.clone());
        let rt = Arc::new(AppRuntime::boot(dir.join("media")));
        let mut rx = host.subscribe();

        assert!(host.settings().control);
        assert!(dispatch_menu_click(ID_CONTROL, &host, &rt));
        assert!(!host.settings().control);

        assert!(!host.settings().commands);
        assert!(dispatch_menu_click(ID_COMMANDS, &host, &rt));
        assert!(host.settings().commands);

        assert!(!dispatch_menu_click(ID_OPEN, &host, &rt));
        assert!(!dispatch_menu_click(ID_QUIT, &host, &rt));

        let mut saw_show = false;
        let mut saw_quit = false;
        while let Ok(ev) = rx.try_recv() {
            match ev {
                crate::host_daemon::HostEvent::ShowWindow => saw_show = true,
                crate::host_daemon::HostEvent::Quit => saw_quit = true,
                _ => {}
            }
        }
        assert!(saw_show);
        assert!(saw_quit);
        let _ = fs::remove_dir_all(&dir);
    }
}
