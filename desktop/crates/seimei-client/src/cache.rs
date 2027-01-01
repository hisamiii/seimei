//! Local disk cache for recent chat events, detail pages, and UI preferences.

use std::collections::HashMap;
use std::fs;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio::sync::Notify;

use crate::format::now_ms;
use crate::models::{EventRecord, UserSessionInfo, null_default};

/// Platform application identifier for the desktop shell.
pub const APP_DATA_ID: &str = "com.hisamiowo.seimei.desktop";
const LEGACY_DATA_DIR_NAME: &str = "seimei-desktop";
const SESSION_FILE: &str = "session.json";

pub const KEEP_CHAT: usize = 300;
pub const KEEP_PAGES: usize = 20;
const KEEP_SESSION_SEEN: usize = 500;
pub const CHAT_CACHE_DEBOUNCE: Duration = Duration::from_millis(2500);
const KEPT_FOR_MS: u64 = 4 * 3600 * 1000;

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct CachedChat {
    pub at: u64,
    pub events: Vec<EventRecord>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct CachedPage {
    pub at: u64,
    #[serde(default)]
    pub meta: Value,
    #[serde(default)]
    pub events: Vec<EventRecord>,
}

/// Persisted UI preferences.
/// `theme`, `mode`, `accent`, and `seed` stay sparse (empty / `None`) until the user picks a local override so server `[theme]` defaults apply.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct UiPrefs {
    #[serde(default, deserialize_with = "null_default", skip_serializing_if = "String::is_empty")]
    pub theme: String,
    #[serde(default, deserialize_with = "null_default", skip_serializing_if = "String::is_empty")]
    pub mode: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub accent: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub seed: Option<String>,
    #[serde(default, deserialize_with = "null_default")]
    pub tasks_view: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub usage_harness: Option<String>,
    #[serde(default, deserialize_with = "null_default", skip_serializing_if = "HashMap::is_empty")]
    pub session_seen: HashMap<String, f64>,
    #[serde(default, deserialize_with = "null_default", skip_serializing_if = "Vec::is_empty")]
    pub open_projects: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_server: Option<String>,
    #[serde(default, deserialize_with = "null_default", skip_serializing_if = "Vec::is_empty")]
    pub closed_thread_groups: Vec<String>,
    #[serde(default, deserialize_with = "null_default", skip_serializing_if = "String::is_empty")]
    pub agents_view: String,
    #[serde(default, deserialize_with = "null_default", skip_serializing_if = "HashMap::is_empty")]
    pub agents_collapsed: HashMap<String, bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub summon_harness: Option<String>,
}

impl Default for UiPrefs {
    fn default() -> Self {
        UiPrefs {
            theme: String::new(),
            mode: String::new(),
            accent: None,
            seed: None,
            tasks_view: "now".into(),
            usage_harness: None,
            session_seen: HashMap::new(),
            open_projects: Vec::new(),
            last_server: None,
            closed_thread_groups: Vec::new(),
            agents_view: "project".into(),
            agents_collapsed: HashMap::new(),
            summon_harness: None,
        }
    }
}

impl UiPrefs {
    pub fn theme_override(&self) -> Option<&str> {
        (!self.theme.trim().is_empty()).then_some(self.theme.as_str())
    }

    fn prune_session_seen(&mut self) {
        if self.session_seen.len() <= KEEP_SESSION_SEEN {
            return;
        }
        let mut entries: Vec<(String, f64)> = self.session_seen.iter().map(|(k, &v)| (k.clone(), v)).collect();
        entries.sort_by(|a, b| b.1.total_cmp(&a.1));
        for (old_k, _) in entries.into_iter().skip(KEEP_SESSION_SEEN) {
            self.session_seen.remove(&old_k);
        }
    }

    /// Initializes `session_seen` entries for first-seen sessions matching `setSessions` in web/agents.js.
    /// Returns true if any new entry was added.
    pub fn seed_sessions_seen(&mut self, sessions: &[UserSessionInfo]) -> bool {
        let mut changed = false;
        for s in sessions {
            let Some(sid) = s.session_id.as_deref().filter(|id| !id.is_empty()) else { continue };
            if !self.session_seen.contains_key(sid) {
                let initial = if s.state == "busy" { 0.0 } else { s.active.unwrap_or(0.0) };
                self.session_seen.insert(sid.to_string(), initial);
                changed = true;
            }
        }
        if changed {
            self.prune_session_seen();
        }
        changed
    }

    /// Marks a user session seen up to `active_ts`, returning true if the stored value changed.
    pub fn mark_session_seen(&mut self, session_id: &str, active_ts: f64) -> bool {
        if session_id.is_empty() {
            return false;
        }
        let prev = self.session_seen.get(session_id).copied();
        if prev == Some(active_ts) {
            return false;
        }
        self.session_seen.insert(session_id.to_string(), active_ts);
        self.prune_session_seen();
        true
    }

    /// Returns true when an idle session has a turn newer than the last seen timestamp.
    pub fn is_session_fresh(&self, session_id: &str, active_ts: f64) -> bool {
        if session_id.is_empty() {
            return false;
        }
        let seen = self.session_seen.get(session_id).copied().unwrap_or(0.0);
        active_ts > seen + 1.0
    }
}

/// Resolves the platform local app data root (`com.hisamiowo.seimei.desktop`).
/// Never falls back to `std::env::temp_dir()` so private keys (`device.pem`) are never placed in a shared temp directory.
fn resolve_platform_data_root(
    os: &str,
    xdg_data_home: Option<&str>,
    home: Option<&str>,
    local_appdata: Option<&str>,
    appdata: Option<&str>,
    userprofile: Option<&str>,
    cwd: Option<&Path>,
) -> PathBuf {
    fn non_empty(v: Option<&str>) -> Option<&str> {
        v.map(str::trim).filter(|s| !s.is_empty())
    }
    let root = match os {
        "macos" => non_empty(home).map(|h| PathBuf::from(h).join("Library/Application Support")),
        "windows" => non_empty(local_appdata).map(PathBuf::from).or_else(|| {
            non_empty(appdata)
                .map(PathBuf::from)
                .or_else(|| non_empty(userprofile).map(|up| PathBuf::from(up).join("AppData").join("Local")))
        }),
        _ => non_empty(xdg_data_home)
            .map(PathBuf::from)
            .or_else(|| non_empty(home).map(|h| PathBuf::from(h).join(".local/share"))),
    };
    root.unwrap_or_else(|| cwd.map(PathBuf::from).unwrap_or_else(|| PathBuf::from(".")).join(".seimei-data"))
}

/// Migrates existing files from the legacy `seimei-desktop` sibling directory when the target directory has none yet.
fn migrate_legacy_dir(legacy: &Path, target: &Path) {
    if !legacy.is_dir() || legacy == target {
        return;
    }
    const MIGRATE: [(&str, bool); 4] =
        [("device.pem", true), ("seimei.json", false), ("settings.json", false), ("ui-prefs.json", false)];
    let target_has_state = MIGRATE.iter().any(|(name, _)| target.join(name).exists());
    if target_has_state {
        return;
    }
    let legacy_has_state = MIGRATE.iter().any(|(name, _)| legacy.join(name).exists());
    if !legacy_has_state {
        return;
    }
    if fs::create_dir_all(target).is_err() {
        return;
    }
    for (name, private) in MIGRATE {
        let src = legacy.join(name);
        let dst = target.join(name);
        if src.is_file()
            && !dst.exists()
            && let Ok(bytes) = fs::read(&src)
        {
            let _ = crate::device::write(&dst, &bytes, private);
        }
    }
}

pub fn default_data_dir() -> PathBuf {
    let xdg = std::env::var("XDG_DATA_HOME").ok();
    let home = std::env::var("HOME").ok();
    let local_appdata = std::env::var("LOCALAPPDATA").ok();
    let appdata = std::env::var("APPDATA").ok();
    let userprofile = std::env::var("USERPROFILE").ok();
    let cwd = std::env::current_dir().ok();
    let root = resolve_platform_data_root(
        std::env::consts::OS,
        xdg.as_deref(),
        home.as_deref(),
        local_appdata.as_deref(),
        appdata.as_deref(),
        userprofile.as_deref(),
        cwd.as_deref(),
    );
    let target = root.join(APP_DATA_ID);
    let legacy = root.join(LEGACY_DATA_DIR_NAME);
    migrate_legacy_dir(&legacy, &target);
    target
}

/// Returns true when cached chat history is missing or has drifted too far behind the server's `last` event ID.
/// Matches `r.last < lastId || r.last - lastId > KEEP_CHAT` in web/app.js.
pub fn cache_needs_full_reload(cached_last_id: u64, server_last_id: u64) -> bool {
    cached_last_id == 0
        || server_last_id < cached_last_id
        || server_last_id.saturating_sub(cached_last_id) > KEEP_CHAT as u64
}

pub fn read_cached_chat(dir: &Path) -> Option<Vec<EventRecord>> {
    let bytes = fs::read(dir.join("chat-cache.json")).ok()?;
    let cached: CachedChat = serde_json::from_slice(&bytes).ok()?;
    if now_ms().saturating_sub(cached.at) >= KEPT_FOR_MS || cached.events.is_empty() {
        return None;
    }
    Some(cached.events)
}

#[derive(Serialize)]
struct CachedChatRef<'a> {
    at: u64,
    events: &'a [EventRecord],
}

#[derive(Serialize)]
struct CachedPageRef<'a> {
    at: u64,
    meta: &'a Value,
    events: &'a [EventRecord],
}

pub fn write_cached_chat(dir: &Path, events: &[EventRecord]) {
    let start = events.len().saturating_sub(KEEP_CHAT);
    let cached = CachedChatRef { at: now_ms(), events: &events[start..] };
    if let Ok(bytes) = serde_json::to_vec(&cached) {
        let _ = fs::create_dir_all(dir);
        // Conversation history is private to the user (0600 on Unix).
        let _ = crate::device::write(&dir.join("chat-cache.json"), &bytes, true);
    }
}

pub fn clear_cached_chat(dir: &Path) {
    let _ = fs::remove_file(dir.join("chat-cache.json"));
}

type PendingChatWrite = (PathBuf, Arc<[EventRecord]>);

/// Debounced background writer for `chat-cache.json`, avoiding synchronous per-event `fsync` on the UI thread.
#[derive(Clone, Default)]
pub struct ChatCacheWriter {
    pending: Arc<Mutex<Option<PendingChatWrite>>>,
    notify: Arc<Notify>,
    worker_started: Arc<std::sync::atomic::AtomicBool>,
}

impl ChatCacheWriter {
    /// Schedules a debounced write on `handle` (2.5s after the last call).
    pub fn schedule(&self, handle: &tokio::runtime::Handle, dir: PathBuf, events: Arc<[EventRecord]>) {
        *self.pending.lock().unwrap() = Some((dir, events));
        if !self.worker_started.swap(true, std::sync::atomic::Ordering::AcqRel) {
            let pending = self.pending.clone();
            let notify = self.notify.clone();
            handle.spawn(async move {
                loop {
                    notify.notified().await;
                    loop {
                        tokio::select! {
                            _ = tokio::time::sleep(CHAT_CACHE_DEBOUNCE) => break,
                            _ = notify.notified() => continue,
                        }
                    }
                    let job = pending.lock().unwrap().take();
                    if let Some((dir, events)) = job {
                        let _ = tokio::task::spawn_blocking(move || write_cached_chat(&dir, &events)).await;
                    }
                }
            });
        }
        self.notify.notify_one();
    }

    /// Synchronously flushes any pending chat cache snapshot (for app quit).
    pub fn flush(&self) {
        let job = self.pending.lock().unwrap().take();
        if let Some((dir, events)) = job {
            write_cached_chat(&dir, &events);
        }
    }
}

// ---------- bounded 20-page detail log cache (`keep`) ----------

fn pages_dir(dir: &Path) -> PathBuf {
    dir.join("pages")
}

fn page_filename(key: &str) -> String {
    let mut h = DefaultHasher::new();
    key.hash(&mut h);
    format!("page-{:016x}.json", h.finish())
}

fn read_page_index(dir: &Path) -> HashMap<String, u64> {
    fs::read(pages_dir(dir).join("index.json")).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
}

fn write_page_index(dir: &Path, index: &HashMap<String, u64>) {
    let pdir = pages_dir(dir);
    if let Ok(bytes) = serde_json::to_vec(index) {
        let _ = fs::create_dir_all(&pdir);
        let _ = crate::device::write(&pdir.join("index.json"), &bytes, true);
    }
}

pub fn read_cached_page(dir: &Path, key: &str) -> Option<CachedPage> {
    if key.is_empty() {
        return None;
    }
    let bytes = fs::read(pages_dir(dir).join(page_filename(key))).ok()?;
    let cached: CachedPage = serde_json::from_slice(&bytes).ok()?;
    if now_ms().saturating_sub(cached.at) >= KEPT_FOR_MS {
        return None;
    }
    Some(cached)
}

/// Writes one worker/thread/session page cache (`0600`) and evicts the oldest pages beyond `KEEP_PAGES` (20).
pub fn write_cached_page(dir: &Path, key: &str, meta: Value, events: &[EventRecord]) {
    if key.is_empty() {
        return;
    }
    let pdir = pages_dir(dir);
    let _ = fs::create_dir_all(&pdir);
    let at = now_ms();
    let start = events.len().saturating_sub(KEEP_CHAT);
    let cached = CachedPageRef { at, meta: &meta, events: &events[start..] };
    let Ok(bytes) = serde_json::to_vec(&cached) else { return };
    let _ = crate::device::write(&pdir.join(page_filename(key)), &bytes, true);

    let mut index = read_page_index(dir);
    index.insert(key.to_string(), at);
    if index.len() > KEEP_PAGES {
        let mut entries: Vec<(String, u64)> = index.iter().map(|(k, &ts)| (k.clone(), ts)).collect();
        entries.sort_by_key(|entry| std::cmp::Reverse(entry.1));
        for (old_key, _) in entries.into_iter().skip(KEEP_PAGES) {
            index.remove(&old_key);
            let _ = fs::remove_file(pdir.join(page_filename(&old_key)));
        }
    }
    write_page_index(dir, &index);
}

pub async fn write_cached_page_async(dir: PathBuf, key: String, meta: Value, events: Vec<EventRecord>) {
    let _ = tokio::task::spawn_blocking(move || write_cached_page(&dir, &key, meta, &events)).await;
}

pub fn clear_cached_pages(dir: &Path) {
    let _ = fs::remove_dir_all(pages_dir(dir));
}

/// Persisted server URL and optional session cookie (never a plaintext password).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SavedSession {
    pub server: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cookie: Option<String>,
}

pub fn session_file_path(dir: &Path) -> PathBuf {
    dir.join(SESSION_FILE)
}

pub fn load_saved_session(dir: &Path) -> Option<SavedSession> {
    let bytes = fs::read(session_file_path(dir)).ok()?;
    let mut session: SavedSession = serde_json::from_slice(&bytes).ok()?;
    let server = session.server.trim();
    if server.is_empty() {
        return None;
    }
    session.server = server.to_string();
    session.cookie = session.cookie.map(|c| c.trim().to_string()).filter(|c| !c.is_empty());
    Some(session)
}

pub fn save_session(dir: &Path, session: &SavedSession) -> Result<(), String> {
    let server = session.server.trim();
    if server.is_empty() {
        return Err("server address is empty".into());
    }
    let clean = SavedSession {
        server: server.to_string(),
        cookie: session.cookie.as_deref().map(str::trim).filter(|c| !c.is_empty()).map(String::from),
    };
    let bytes = serde_json::to_vec(&clean).map_err(|e| e.to_string())?;
    fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    // Session cookie is bearer-equivalent secret material (0600 on Unix).
    crate::device::write(&session_file_path(dir), &bytes, true)
}

pub fn clear_saved_session(dir: &Path) {
    let _ = fs::remove_file(session_file_path(dir));
}

pub fn read_prefs(dir: &Path) -> UiPrefs {
    fs::read(dir.join("ui-prefs.json")).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
}

pub fn write_prefs(dir: &Path, prefs: &UiPrefs) {
    if let Ok(bytes) = serde_json::to_vec_pretty(prefs) {
        let _ = fs::create_dir_all(dir);
        let _ = crate::device::write(&dir.join("ui-prefs.json"), &bytes, false);
    }
}

pub fn write_prefs_async(handle: &tokio::runtime::Handle, dir: PathBuf, prefs: UiPrefs) {
    handle.spawn_blocking(move || write_prefs(&dir, &prefs));
}

#[cfg(test)]
mod tests {
    use super::*;
    fn temp_test_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("seimei-cache-test-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }
    #[cfg(unix)]
    fn mode(path: &Path) -> u32 {
        use std::os::unix::fs::PermissionsExt;
        fs::metadata(path).unwrap().permissions().mode() & 0o777
    }
    #[test]
    fn platform_data_root_matches_app_id_and_avoids_temp_dir() {
        let linux_xdg = resolve_platform_data_root("linux", Some("/xdg"), Some("/home/u"), None, None, None, None);
        assert_eq!(linux_xdg.join(APP_DATA_ID), PathBuf::from("/xdg/com.hisamiowo.seimei.desktop"));
        let linux_home = resolve_platform_data_root("linux", None, Some("/home/u"), None, None, None, None);
        assert_eq!(linux_home.join(APP_DATA_ID), PathBuf::from("/home/u/.local/share/com.hisamiowo.seimei.desktop"));
        let mac = resolve_platform_data_root("macos", Some("/xdg"), Some("/Users/u"), None, None, None, None);
        assert_eq!(
            mac.join(APP_DATA_ID),
            PathBuf::from("/Users/u/Library/Application Support/com.hisamiowo.seimei.desktop")
        );
        let win =
            resolve_platform_data_root("windows", None, None, Some("C:\\Users\\u\\AppData\\Local"), None, None, None);
        assert_eq!(win.join(APP_DATA_ID), PathBuf::from("C:\\Users\\u\\AppData\\Local/com.hisamiowo.seimei.desktop"));
        let fallback = resolve_platform_data_root("linux", None, None, None, None, None, Some(Path::new("/work")));
        assert!(!fallback.starts_with(std::env::temp_dir()));
        assert_eq!(fallback, PathBuf::from("/work/.seimei-data"));
    }
    #[test]
    fn migrates_legacy_seimei_desktop_files_preserving_private_key_mode() {
        let root = temp_test_dir("migrate");
        let legacy = root.join(LEGACY_DATA_DIR_NAME);
        let target = root.join(APP_DATA_ID);
        fs::create_dir_all(&legacy).unwrap();
        crate::device::write(&legacy.join("device.pem"), b"KEYDATA", true).unwrap();
        crate::device::write(&legacy.join("seimei.json"), b"{\"server\":\"https://a\"}", false).unwrap();
        crate::device::write(&legacy.join("ui-prefs.json"), b"{\"theme\":\"nord\"}", false).unwrap();
        migrate_legacy_dir(&legacy, &target);
        assert_eq!(fs::read(target.join("device.pem")).unwrap(), b"KEYDATA");
        assert_eq!(fs::read(target.join("seimei.json")).unwrap(), b"{\"server\":\"https://a\"}");
        assert_eq!(fs::read(target.join("ui-prefs.json")).unwrap(), b"{\"theme\":\"nord\"}");
        #[cfg(unix)]
        assert_eq!(mode(&target.join("device.pem")), 0o600);
        // Subsequent runs never overwrite newer target files.
        crate::device::write(&target.join("ui-prefs.json"), b"{\"theme\":\"gruvbox\"}", false).unwrap();
        migrate_legacy_dir(&legacy, &target);
        assert_eq!(fs::read(target.join("ui-prefs.json")).unwrap(), b"{\"theme\":\"gruvbox\"}");
        let _ = fs::remove_dir_all(&root);
    }
    #[test]
    fn ui_prefs_sparse_defaults_backwards_compat_and_session_seen() {
        let def = UiPrefs::default();
        assert_eq!(def.theme_override(), None);
        assert!(def.mode.is_empty());
        assert_eq!(def.accent, None);
        assert_eq!(def.seed, None);
        assert_eq!(def.tasks_view, "now");
        // Sparse default omits theme/mode/accent/seed/empty collections on disk.
        let serialized = serde_json::to_value(&def).unwrap();
        for key in ["theme", "mode", "accent", "seed", "session_seen", "open_projects", "last_server"] {
            assert!(serialized.get(key).is_none(), "unexpected default field {key}");
        }
        // Legacy ui-prefs.json still deserializes cleanly.
        let legacy: UiPrefs = serde_json::from_str(
            r#"{"theme":"catppuccin","mode":"dark","accent":"mauve","seed":null,"tasks_view":"all","usage_harness":"claude"}"#,
        )
        .unwrap();
        assert_eq!(legacy.theme_override(), Some("catppuccin"));
        assert_eq!(legacy.mode, "dark");
        assert_eq!(legacy.accent.as_deref(), Some("mauve"));
        assert_eq!(legacy.tasks_view, "all");
        assert_eq!(legacy.usage_harness.as_deref(), Some("claude"));
        // New fields round-trip cleanly.
        let mut prefs = UiPrefs {
            open_projects: vec!["seimei".into(), "docs".into()],
            last_server: Some("https://seimei.example".into()),
            ..Default::default()
        };
        let sessions = vec![
            UserSessionInfo {
                pid: 1,
                session_id: Some("s1".into()),
                state: "idle".into(),
                active: Some(100.0),
                ..Default::default()
            },
            UserSessionInfo {
                pid: 2,
                session_id: Some("s2".into()),
                state: "busy".into(),
                active: Some(100.0),
                ..Default::default()
            },
        ];
        assert!(prefs.seed_sessions_seen(&sessions));
        assert!(!prefs.is_session_fresh("s1", 100.0));
        assert!(prefs.is_session_fresh("s1", 105.0));
        assert!(prefs.is_session_fresh("s2", 100.0));
        assert!(prefs.mark_session_seen("s2", 100.0));
        assert!(!prefs.is_session_fresh("s2", 100.0));
        let roundtrip: UiPrefs = serde_json::from_slice(&serde_json::to_vec(&prefs).unwrap()).unwrap();
        assert_eq!(roundtrip, prefs);
    }
    #[test]
    fn drift_check_and_bounded_page_cache() {
        assert!(cache_needs_full_reload(0, 10));
        assert!(cache_needs_full_reload(50, 40));
        assert!(cache_needs_full_reload(10, 10 + KEEP_CHAT as u64 + 1));
        assert!(!cache_needs_full_reload(10, 10 + KEEP_CHAT as u64));
        assert!(!cache_needs_full_reload(10, 10));
        let dir = temp_test_dir("pages");
        for i in 0..(KEEP_PAGES + 5) {
            let key = format!("worker:w{i}");
            write_cached_page(&dir, &key, serde_json::json!({"id": format!("w{i}")}), &[]);
            // Ensure strictly increasing timestamps for deterministic eviction order.
            let mut idx = read_page_index(&dir);
            idx.insert(key, 1_000 + i as u64);
            write_page_index(&dir, &idx);
        }
        // One more write triggers eviction of oldest entries beyond KEEP_PAGES.
        write_cached_page(&dir, "worker:latest", serde_json::json!({"id": "latest"}), &[]);
        let idx = read_page_index(&dir);
        assert_eq!(idx.len(), KEEP_PAGES);
        assert!(read_cached_page(&dir, "worker:latest").is_some());
        assert!(read_cached_page(&dir, "worker:w0").is_none());
        clear_cached_pages(&dir);
        assert!(read_cached_page(&dir, "worker:latest").is_none());
        let _ = fs::remove_dir_all(&dir);
    }
    #[test]
    fn saved_session_roundtrip_clear_and_private_permissions() {
        let dir = temp_test_dir("session");
        assert_eq!(load_saved_session(&dir), None);
        let with_cookie =
            SavedSession { server: "https://seimei.example".into(), cookie: Some("__Host-seimei=secret-token".into()) };
        save_session(&dir, &with_cookie).unwrap();
        assert_eq!(load_saved_session(&dir), Some(with_cookie));
        let path = session_file_path(&dir);
        #[cfg(unix)]
        {
            let mode = mode(&path);
            assert_eq!(mode, 0o600, "session.json must be owner-only (0600), got {mode:o}");
        }
        // Overwriting with an unauthenticated (--dev) server omits the cookie field and stays private.
        let dev_session = SavedSession { server: "http://127.0.0.1:8431".into(), cookie: None };
        save_session(&dir, &dev_session).unwrap();
        assert_eq!(load_saved_session(&dir), Some(dev_session));
        let raw = fs::read_to_string(&path).unwrap();
        assert!(!raw.contains("cookie"), "expected None cookie to be omitted: {raw}");
        #[cfg(unix)]
        {
            let mode = mode(&path);
            assert_eq!(mode, 0o600, "overwritten session.json must remain 0600, got {mode:o}");
        }
        // Empty server is rejected on save and ignored on load.
        assert!(save_session(&dir, &SavedSession { server: "  ".into(), cookie: None }).is_err());
        crate::device::write(&path, br#"{"server":"  ","cookie":"seimei=x"}"#, true).unwrap();
        assert_eq!(load_saved_session(&dir), None);
        clear_saved_session(&dir);
        assert!(!path.exists());
        assert_eq!(load_saved_session(&dir), None);
        // AuthMode::cookie_value exposes the stored cookie pair cleanly.
        assert_eq!(crate::auth::AuthMode::none().cookie_value(), None);
        assert_eq!(crate::auth::AuthMode::cookie("seimei=abc".into()).cookie_value(), Some("seimei=abc".into()));
        let _ = fs::remove_dir_all(&dir);
    }
}
