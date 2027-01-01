//! Pure UI state mirroring web/util.js `S` and web/app.js navigation state.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Instant;

use seimei_client::models::{
    AuditCall, ConfigResponse, DeviceInfo, DispatcherState, EventRecord, HarnessAccount, LiveStream, LocalFileResponse,
    SearchHit, SecretInfo, SlashCommand, ThemeDefaults, ThemeSeedRecord, ThreadInfo, UserSessionInfo, WatchItem,
    WorkerInfo,
};
use serde_json::Value;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tab {
    Chat,
    Search,
    Threads,
    Agents,
    Watches,
    Files,
    Usage,
    Settings,
}

impl Tab {
    pub fn from_slug(s: &str) -> Self {
        match s.trim_start_matches('#') {
            "search" => Tab::Search,
            "threads" => Tab::Threads,
            "agents" => Tab::Agents,
            "watches" => Tab::Watches,
            "files" => Tab::Files,
            "usage" => Tab::Usage,
            "settings" => Tab::Settings,
            _ => Tab::Chat,
        }
    }

    pub fn slug(&self) -> &'static str {
        match self {
            Tab::Chat => "chat",
            Tab::Search => "search",
            Tab::Threads => "threads",
            Tab::Agents => "agents",
            Tab::Watches => "watches",
            Tab::Files => "files",
            Tab::Usage => "usage",
            Tab::Settings => "settings",
        }
    }

    pub fn title(&self, brand: &str) -> String {
        match self {
            Tab::Chat => brand.to_string(),
            Tab::Search => "Search".into(),
            Tab::Threads => "Projects".into(),
            Tab::Agents => "Agents".into(),
            Tab::Watches => "Watches".into(),
            Tab::Files => "Files".into(),
            Tab::Usage => "Usage".into(),
            Tab::Settings => "Settings".into(),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChatLane {
    Chat,
    Trajectory,
    Tasks,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DetailKind {
    Worker(String),
    Session(u64),
    Thread(String),
    DraftThread { quote: Option<QuoteReply> },
}

#[derive(Clone, Debug)]
pub struct DetailPageState {
    pub kind: DetailKind,
    pub events: Vec<EventRecord>,
    pub live: String,
    pub quote: Option<QuoteReply>,
    pub attachments: Vec<PendingAttachment>,
    pub metrics: Option<Value>,
    pub loading: bool,
    pub meta: Value,
    pub diff_open: bool,
    pub ask: Option<Value>,
    pub diff: Option<Value>,
    pub next_cursor: Option<String>,
    pub session_id: Option<String>,
    pub error: Option<String>,
    pub pinned: bool,
    pub missed: usize,
    pub loading_earlier: bool,
    pub has_more: bool,
    pub stop_pending: bool,
    pub laptop_confirm_pending: bool,
    pub expanded_timestamps: HashSet<String>,
    pub flash_key: Option<String>,
    pub detail_context_menu: Option<DetailContextMenu>,
    pub detail_slash_active: usize,
    pub detail_slash_dismissed: bool,
    pub shikigami_model: String,
    pub shikigami_effort: String,
    pub shikigami_submitting: bool,
    pub tune_model: String,
    pub tune_effort: String,
    pub tune_mode: String,
    pub tune_saving: bool,
    pub shikigami_harness: String,
    pub shikigami_account: String,
}

impl DetailPageState {
    pub fn new(kind: DetailKind, loading: bool, meta: Value) -> Self {
        DetailPageState {
            kind,
            events: Vec::new(),
            live: String::new(),
            quote: None,
            attachments: Vec::new(),
            metrics: None,
            loading,
            meta,
            diff_open: false,
            ask: None,
            diff: None,
            next_cursor: None,
            session_id: None,
            error: None,
            pinned: true,
            missed: 0,
            loading_earlier: false,
            has_more: true,
            stop_pending: false,
            laptop_confirm_pending: false,
            expanded_timestamps: HashSet::new(),
            flash_key: None,
            detail_context_menu: None,
            detail_slash_active: 0,
            detail_slash_dismissed: false,
            shikigami_model: String::new(),
            shikigami_effort: String::new(),
            shikigami_submitting: false,
            tune_model: String::new(),
            tune_effort: String::new(),
            tune_mode: String::new(),
            tune_saving: false,
            shikigami_harness: String::new(),
            shikigami_account: "auto".into(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ActiveSheet {
    ThemePicker,
    ServerConfig,
    AuditLog,
    Devices,
    Secrets,
    WatchDetail(String),
    DetailInfo,
    RenameThread { thread_id: String },
    SendThreadSummary { thread_id: String, summary: String },
    MakeShikigami { thread_id: String },
    ThreadTune { kind: DetailKind },
    LocalFile { path: String, start: usize, end: usize },
    ArtifactModal { id: String, title: String, kind: String, size: u64 },
    TableOverlay { headers: Arc<[String]>, rows: Arc<[Vec<String>]>, zoom_pct: u32 },
}

#[derive(Clone, Debug)]
pub struct LightboxState {
    pub src_path: String,
    pub thumb_path: Option<String>,
    pub download_path: String,
    pub zoom: f32,
    pub pan_x: f32,
    pub pan_y: f32,
    pub dragging: bool,
    pub drag_start: (f32, f32),
    pub full_url: Option<String>,
}

impl LightboxState {
    pub fn new(src_path: String, thumb_path: Option<String>, download_path: String) -> Self {
        LightboxState {
            src_path,
            thumb_path,
            download_path,
            zoom: 1.0,
            pan_x: 0.0,
            pan_y: 0.0,
            dragging: false,
            drag_start: (0.0, 0.0),
            full_url: None,
        }
    }
}

#[derive(Clone, Debug)]
pub struct ConfirmDialog {
    pub headline: String,
    pub body: String,
    pub confirm_label: String,
    pub danger: bool,
    pub action: ConfirmAction,
}

#[derive(Clone, Debug)]
pub enum ConfirmAction {
    Logout,
    RevokeDevice(String),
    DeleteSecret(String),
    RemoveWatch(String),
    ReleaseWorker(String),
    AdoptSession(u64),
    StopWorker(String),
}

#[derive(Clone, Debug)]
pub struct SnackMessage {
    pub text: String,
    pub action_label: Option<String>,
    pub undo_task: Option<(String, bool)>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct QuoteReply {
    pub event_id: u64,
    pub preview: String,
    pub lane: String,
}

#[derive(Clone, Debug)]
pub struct PendingAttachment {
    pub name: String,
    pub upload_id: Option<String>,
    pub image_b64: Option<String>,
}

#[derive(Clone, Debug)]
pub struct PendingMessage {
    pub cid: String,
    pub text: String,
    pub files: Vec<String>,
    pub failed: Option<String>,
}

#[derive(Clone, Debug)]
pub struct AudioPlaybackState {
    pub event_id: u64,
    pub playing: bool,
    pub elapsed_secs: f32,
    pub duration_secs: f32,
}

#[derive(Clone, Debug)]
pub struct VoiceCallState {
    pub active: bool,
    pub muted: bool,
    pub status: String,
}

#[derive(Clone, Debug)]
pub struct AsrRecordingState {
    pub target_detail: bool,
    pub transcribing: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OffscreenPing {
    pub label: String,
    pub target_event_id: u64,
    pub target_lane: ChatLane,
}

#[derive(Clone, Debug, PartialEq)]
pub struct MessageContextMenu {
    pub event_id: u64,
    pub text: String,
    pub x: f32,
    pub y: f32,
    pub can_reply: bool,
    pub can_quote_side: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct RowContextMenu {
    pub kind: DetailKind,
    pub title: String,
    pub archived: bool,
    pub x: f32,
    pub y: f32,
}

#[derive(Clone, Debug, PartialEq)]
pub struct DetailContextMenu {
    pub event_id: u64,
    pub text: String,
    pub x: f32,
    pub y: f32,
    pub can_reply: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AuthScreenMode {
    Password,
    Pair,
}

macro_rules! ui_state {
    ($($name:ident: $ty:ty = $default:expr),* $(,)?) => {
        pub struct UiState {
            $(pub $name: $ty,)*
        }
        impl Default for UiState {
            fn default() -> Self {
                Self { $($name: $default,)* }
            }
        }
    };
}

ui_state! {
    authenticated: bool = false,
    auth_enabled: bool = true,
    auth_mode: AuthScreenMode = AuthScreenMode::Password,
    auth_error: Option<String> = None,
    auth_busy: bool = false,
    brand: String = "seimei".into(),
    online: bool = false,
    connecting: bool = true,
    away_since_ms: Option<u64> = None,
    stream_error: Option<String> = None,
    session: DispatcherState = DispatcherState::default(),
    tab: Tab = Tab::Chat,
    lane: ChatLane = ChatLane::Chat,
    drawer_open: bool = false,
    scrolled: bool = false,
    unread: u32 = 0,
    events: Vec<EventRecord> = Vec::new(),
    events_rev: u64 = 0,
    last_id: u64 = 0,
    live_main: String = String::new(),
    live_streams: Vec<(String, LiveStream)> = Vec::new(),
    chat_loading_earlier: bool = false,
    chat_has_more: bool = true,
    chat_pinned: bool = true,
    chat_missed: usize = 0,
    offscreen_ping: Option<OffscreenPing> = None,
    chat_context_menu: Option<MessageContextMenu> = None,
    expanded_timestamps: HashSet<u64> = HashSet::new(),
    flash_event_id: Option<u64> = None,
    flash_until: Option<Instant> = None,
    stop_pending: bool = false,
    stop_retry_at: Option<Instant> = None,
    chat_draft_saved_at: Option<Instant> = None,
    lane_anim_gen: u64 = 0,
    slash_active: usize = 0,
    slash_dismissed: bool = false,
    pending_messages: Vec<PendingMessage> = Vec::new(),
    commands: Vec<SlashCommand> = Vec::new(),
    harnesses: Option<Value> = None,
    harness_accounts: HashMap<String, Vec<HarnessAccount>> = HashMap::new(),
    harness_accounts_loading: HashSet<String> = HashSet::new(),
    account_menu: Option<String> = None,
    approval_outcomes: HashMap<String, Value> = HashMap::new(),
    approval_inflight: HashSet<String> = HashSet::new(),
    approval_errors: HashMap<String, String> = HashMap::new(),
    secret_revealed: HashSet<String> = HashSet::new(),
    quote: Option<QuoteReply> = None,
    attachments: Vec<PendingAttachment> = Vec::new(),
    expanded_cards: HashSet<u64> = HashSet::new(),
    expanded_traces: HashSet<u64> = HashSet::new(),
    expanded_activities: HashSet<u64> = HashSet::new(),
    expanded_hops: HashSet<String> = HashSet::new(),
    timestamp_visible: HashSet<u64> = HashSet::new(),
    deny_note_card: Option<String> = None,
    audio_playing: Option<AudioPlaybackState> = None,
    voice_call: Option<VoiceCallState> = None,
    asr_recording: Option<AsrRecordingState> = None,
    workers: Vec<WorkerInfo> = Vec::new(),
    workers_all: Vec<WorkerInfo> = Vec::new(),
    sessions: Vec<UserSessionInfo> = Vec::new(),
    threads: Vec<ThreadInfo> = Vec::new(),
    threads_all: Vec<ThreadInfo> = Vec::new(),
    threads_archived_count: usize = 0,
    threads_last_cwd: Option<String> = None,
    agents_show_archived: bool = false,
    agents_archive_query: String = String::new(),
    agents_view: String = "project".into(),
    agents_collapsed: HashMap<String, bool> = HashMap::new(),
    agents_selected: HashSet<String> = HashSet::new(),
    agents_selecting: bool = false,
    agents_peek: HashSet<String> = HashSet::new(),
    agents_focus_key: Option<String> = None,
    agents_stop_menu_open: bool = false,
    threads_show_archived: bool = false,
    threads_archive_query: String = String::new(),
    agent_row_menu: Option<RowContextMenu> = None,
    detail_drafts: HashMap<String, String> = HashMap::new(),
    tasks_view: String = "now".into(),
    tasks: Option<Value> = None,
    tasks_error: Option<String> = None,
    tasks_loading: bool = false,
    tasks_refreshing: bool = false,
    tasks_show_archived: bool = false,
    tasks_archive: Option<Value> = None,
    tasks_archive_loading: bool = false,
    tasks_archive_refreshing: bool = false,
    tasks_archive_query: String = String::new(),
    tasks_paused_open: bool = false,
    tasks_needs_expanded: bool = false,
    tasks_clear_since: Option<f64> = None,
    tasks_swipe_tid: Option<String> = None,
    tasks_swipe_dx: f32 = 0.0,
    tasks_done_open: HashSet<String> = HashSet::new(),
    open_projects: HashSet<String> = HashSet::new(),
    closed_thread_groups: HashSet<String> = HashSet::new(),
    open_done_projects: HashSet<String> = HashSet::new(),
    show_all_needs: bool = false,
    watches: Vec<WatchItem> = Vec::new(),
    watches_loading: bool = false,
    gallery: Vec<Value> = Vec::new(),
    search_mode: String = "messages".into(),
    search_hits: Vec<SearchHit> = Vec::new(),
    search_more: bool = false,
    search_loading: bool = false,
    search_gen: u64 = 0,
    search_error: Option<String> = None,
    usage: Option<Value> = None,
    usage_today: Option<Value> = None,
    cost: Option<Value> = None,
    usage_harness: String = String::new(),
    usage_picker_model: String = String::new(),
    usage_picker_effort: String = String::new(),
    usage_picker_account: String = "auto".into(),
    usage_sessions_week: bool = false,
    usage_cache_week: bool = false,
    usage_open_sections: HashSet<String> = HashSet::new(),
    usage_refreshing: bool = false,
    usage_last_fetched: Option<Instant> = None,
    usage_error: Option<String> = None,
    usage_today_error: Option<String> = None,
    cost_error: Option<String> = None,
    usage_open_session: Option<String> = None,
    usage_show_all_sessions: bool = false,
    usage_open_today_models: bool = false,
    usage_open_week_models: bool = false,
    usage_open_all_models: bool = false,
    usage_open_invalidations: bool = false,
    usage_open_flagged: bool = false,
    usage_open_extra_pools: bool = false,
    server_theme: Option<ThemeDefaults> = None,
    phone_seed: Option<ThemeSeedRecord> = None,
    server_config: Option<Value> = None,
    config_resp: Option<ConfigResponse> = None,
    config_saving: bool = false,
    config_error: Option<String> = None,
    config_mode_raw: bool = false,
    config_open_sections: HashSet<String> = HashSet::new(),
    config_folds: HashSet<String> = HashSet::new(),
    config_dirty: bool = false,
    config_form_draft: Value = Value::Null,
    config_status_msg: Option<(String, bool)> = None,
    audit_entries: Vec<Value> = Vec::new(),
    audit_calls: Vec<AuditCall> = Vec::new(),
    audit_expanded: HashSet<usize> = HashSet::new(),
    app_info: Option<Value> = None,
    sheet_req_gen: u64 = 0,
    devices: Vec<DeviceInfo> = Vec::new(),
    pair_code: Option<(String, String)> = None,
    pair_expires_at: Option<f64> = None,
    pair_error: Option<String> = None,
    secrets: Vec<SecretInfo> = Vec::new(),
    local_file_data: Option<Value> = None,
    local_file_resp: Option<LocalFileResponse> = None,
    artifact_source: Option<String> = None,
    artifact_temp_path: Option<PathBuf> = None,
    detail: Option<DetailPageState> = None,
    detail_open_gen: u64 = 0,
    summary_loading: bool = false,
    summary_error: Option<String> = None,
    sheet: Option<ActiveSheet> = None,
    lightbox: Option<LightboxState> = None,
    confirm: Option<ConfirmDialog> = None,
    snack: Option<SnackMessage> = None,
    asr_enabled: bool = false,
    voice_enabled: bool = false,
    dictating: bool = false,
    palette_open: bool = false,
    palette_active: usize = 0,
    rail_projects_open: bool = true,
    rail_agents_open: bool = true,
}

impl UiState {
    /// Extracts the 5-hour usage utilization and tone (`""`, `"warn"`, `"bad"`) for the drawer ring.
    pub fn drawer_usage_ring(&self) -> Option<(f32, String, &'static str)> {
        let u = self.usage.as_ref()?;
        let win = u.get("windows")?.get("five_hour")?;
        let util = win.get("utilization")?.as_f64()? as f32;
        let pct = seimei_client::format::fmt_pct(f64::from(util));
        let status = u.get("status").and_then(Value::as_str).unwrap_or("");
        let tone = if status == "rejected" || util >= 0.90 {
            "bad"
        } else if util >= 0.80 {
            "warn"
        } else {
            ""
        };
        Some((util.clamp(0.0, 1.0), pct, tone))
    }
}
