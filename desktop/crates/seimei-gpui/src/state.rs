//! Pure UI state mirroring web/util.js `S` and web/app.js navigation state.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Instant;

use seimei_client::models::{
    AuditCall, ConfigResponse, DeviceInfo, DispatcherState, EventRecord, LiveStream, LocalFileResponse, SearchHit,
    SecretInfo, SlashCommand, ThemeDefaults, ThemeSeedRecord, ThreadInfo, UserSessionInfo, WatchItem, WorkerInfo,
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
            Tab::Threads => "Side threads".into(),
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
    DeleteThread(String),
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
    pub mode: Option<String>,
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

pub struct UiState {
    pub authenticated: bool,
    pub auth_enabled: bool,
    pub auth_mode: AuthScreenMode,
    pub auth_error: Option<String>,
    pub auth_busy: bool,
    pub brand: String,
    pub online: bool,
    pub connecting: bool,
    pub away_since_ms: Option<u64>,
    pub stream_error: Option<String>,
    pub session: DispatcherState,

    pub tab: Tab,
    pub lane: ChatLane,
    pub drawer_open: bool,
    pub scrolled: bool,
    pub unread: u32,

    pub events: Vec<EventRecord>,
    pub events_rev: u64,
    pub last_id: u64,
    pub live_main: String,
    pub live_quick: String,
    pub live_streams: Vec<(String, LiveStream)>,
    pub chat_loading_earlier: bool,
    pub chat_has_more: bool,
    pub chat_pinned: bool,
    pub chat_missed: usize,
    pub offscreen_ping: Option<OffscreenPing>,
    pub chat_context_menu: Option<MessageContextMenu>,
    pub expanded_timestamps: HashSet<u64>,
    pub flash_event_id: Option<u64>,
    pub flash_until: Option<Instant>,
    pub stop_pending: bool,
    pub stop_retry_at: Option<Instant>,
    pub chat_draft_saved_at: Option<Instant>,
    pub lane_anim_gen: u64,
    pub slash_active: usize,
    pub slash_dismissed: bool,
    pub pending_messages: Vec<PendingMessage>,
    pub commands: Vec<SlashCommand>,
    pub harnesses: Option<Value>,
    pub approval_outcomes: HashMap<String, Value>,
    pub approval_inflight: HashSet<String>,
    pub approval_errors: HashMap<String, String>,
    pub secret_revealed: HashSet<String>,
    pub quote: Option<QuoteReply>,
    pub attachments: Vec<PendingAttachment>,
    pub expanded_cards: HashSet<u64>,
    pub expanded_traces: HashSet<u64>,
    pub expanded_activities: HashSet<u64>,
    pub expanded_hops: HashSet<String>,
    pub timestamp_visible: HashSet<u64>,
    pub deny_note_card: Option<String>,
    pub audio_playing: Option<AudioPlaybackState>,
    pub voice_call: Option<VoiceCallState>,
    pub asr_recording: Option<AsrRecordingState>,

    pub workers: Vec<WorkerInfo>,
    pub workers_all: Vec<WorkerInfo>,
    pub sessions: Vec<UserSessionInfo>,
    pub threads: Vec<ThreadInfo>,
    pub threads_all: Vec<ThreadInfo>,
    pub threads_archived_count: usize,
    pub threads_last_cwd: Option<String>,
    pub agents_show_archived: bool,
    pub agents_show_all_finished: bool,
    pub agents_archive_query: String,
    pub threads_show_archived: bool,
    pub threads_archive_query: String,
    pub agent_row_menu: Option<RowContextMenu>,
    pub detail_drafts: HashMap<String, String>,
    pub tasks_view_all: bool,
    pub tasks: Option<Value>,
    pub tasks_error: Option<String>,
    pub tasks_loading: bool,
    pub tasks_refreshing: bool,
    pub tasks_show_archived: bool,
    pub tasks_archive: Option<Value>,
    pub tasks_archive_loading: bool,
    pub tasks_archive_refreshing: bool,
    pub tasks_archive_query: String,
    pub tasks_paused_open: bool,
    pub tasks_needs_expanded: bool,
    pub tasks_clear_since: Option<f64>,
    pub tasks_swipe_tid: Option<String>,
    pub tasks_swipe_dx: f32,
    pub tasks_done_open: HashSet<String>,
    pub open_projects: HashSet<String>,
    pub open_done_projects: HashSet<String>,
    pub show_all_needs: bool,

    pub watches: Vec<WatchItem>,
    pub watches_loading: bool,
    pub gallery: Vec<Value>,
    pub search_hits: Vec<SearchHit>,
    pub search_more: bool,
    pub search_loading: bool,
    pub search_gen: u64,
    pub search_error: Option<String>,

    pub usage: Option<Value>,
    pub usage_today: Option<Value>,
    pub cost: Option<Value>,
    pub usage_harness: String,
    pub usage_sessions_week: bool,
    pub usage_cache_week: bool,
    pub usage_open_sections: HashSet<String>,
    pub usage_refreshing: bool,
    pub usage_last_fetched: Option<Instant>,
    pub usage_error: Option<String>,
    pub usage_today_error: Option<String>,
    pub cost_error: Option<String>,
    pub usage_open_session: Option<String>,
    pub usage_show_all_sessions: bool,
    pub usage_open_today_models: bool,
    pub usage_open_week_models: bool,
    pub usage_open_all_models: bool,
    pub usage_open_invalidations: bool,
    pub usage_open_flagged: bool,
    pub usage_open_extra_pools: bool,

    pub server_theme: Option<ThemeDefaults>,
    pub phone_seed: Option<ThemeSeedRecord>,
    pub server_config: Option<Value>,
    pub config_resp: Option<ConfigResponse>,
    pub config_saving: bool,
    pub config_error: Option<String>,
    pub config_mode_raw: bool,
    pub config_open_sections: HashSet<String>,
    pub config_dirty: bool,
    pub config_form_draft: Value,
    pub config_status_msg: Option<(String, bool)>,
    pub audit_entries: Vec<Value>,
    pub audit_calls: Vec<AuditCall>,
    pub audit_expanded: HashSet<usize>,
    pub app_info: Option<Value>,
    pub sheet_req_gen: u64,
    pub devices: Vec<DeviceInfo>,
    pub pair_code: Option<(String, String)>,
    pub pair_expires_at: Option<f64>,
    pub pair_error: Option<String>,
    pub secrets: Vec<SecretInfo>,
    pub local_file_data: Option<Value>,
    pub local_file_resp: Option<LocalFileResponse>,
    pub artifact_source: Option<String>,
    pub artifact_temp_path: Option<PathBuf>,

    pub detail: Option<DetailPageState>,
    pub detail_open_gen: u64,
    pub summary_loading: bool,
    pub summary_error: Option<String>,
    pub sheet: Option<ActiveSheet>,
    pub lightbox: Option<LightboxState>,
    pub confirm: Option<ConfirmDialog>,
    pub snack: Option<SnackMessage>,
    pub asr_enabled: bool,
    pub voice_enabled: bool,
    pub dictating: bool,
}

impl Default for UiState {
    fn default() -> Self {
        UiState {
            authenticated: false,
            auth_enabled: true,
            auth_mode: AuthScreenMode::Password,
            auth_error: None,
            auth_busy: false,
            brand: "seimei".into(),
            online: false,
            connecting: true,
            away_since_ms: None,
            stream_error: None,
            session: DispatcherState::default(),
            tab: Tab::Chat,
            lane: ChatLane::Chat,
            drawer_open: false,
            scrolled: false,
            unread: 0,
            events: Vec::new(),
            events_rev: 0,
            last_id: 0,
            live_main: String::new(),
            live_quick: String::new(),
            live_streams: Vec::new(),
            chat_loading_earlier: false,
            chat_has_more: true,
            chat_pinned: true,
            chat_missed: 0,
            offscreen_ping: None,
            chat_context_menu: None,
            expanded_timestamps: HashSet::new(),
            flash_event_id: None,
            flash_until: None,
            stop_pending: false,
            stop_retry_at: None,
            chat_draft_saved_at: None,
            lane_anim_gen: 0,
            slash_active: 0,
            slash_dismissed: false,
            pending_messages: Vec::new(),
            commands: Vec::new(),
            harnesses: None,
            approval_outcomes: HashMap::new(),
            approval_inflight: HashSet::new(),
            approval_errors: HashMap::new(),
            secret_revealed: HashSet::new(),
            quote: None,
            attachments: Vec::new(),
            expanded_cards: HashSet::new(),
            expanded_traces: HashSet::new(),
            expanded_activities: HashSet::new(),
            expanded_hops: HashSet::new(),
            timestamp_visible: HashSet::new(),
            deny_note_card: None,
            audio_playing: None,
            voice_call: None,
            asr_recording: None,
            workers: Vec::new(),
            workers_all: Vec::new(),
            sessions: Vec::new(),
            threads: Vec::new(),
            threads_all: Vec::new(),
            threads_archived_count: 0,
            threads_last_cwd: None,
            agents_show_archived: false,
            agents_show_all_finished: false,
            agents_archive_query: String::new(),
            threads_show_archived: false,
            threads_archive_query: String::new(),
            agent_row_menu: None,
            detail_drafts: HashMap::new(),
            tasks_view_all: false,
            tasks: None,
            tasks_error: None,
            tasks_loading: false,
            tasks_refreshing: false,
            tasks_show_archived: false,
            tasks_archive: None,
            tasks_archive_loading: false,
            tasks_archive_refreshing: false,
            tasks_archive_query: String::new(),
            tasks_paused_open: false,
            tasks_needs_expanded: false,
            tasks_clear_since: None,
            tasks_swipe_tid: None,
            tasks_swipe_dx: 0.0,
            tasks_done_open: HashSet::new(),
            open_projects: HashSet::new(),
            open_done_projects: HashSet::new(),
            show_all_needs: false,
            watches: Vec::new(),
            watches_loading: false,
            gallery: Vec::new(),
            search_hits: Vec::new(),
            search_more: false,
            search_loading: false,
            search_gen: 0,
            search_error: None,
            usage: None,
            usage_today: None,
            cost: None,
            usage_harness: String::new(),
            usage_sessions_week: false,
            usage_cache_week: false,
            usage_open_sections: HashSet::new(),
            usage_refreshing: false,
            usage_last_fetched: None,
            usage_error: None,
            usage_today_error: None,
            cost_error: None,
            usage_open_session: None,
            usage_show_all_sessions: false,
            usage_open_today_models: false,
            usage_open_week_models: false,
            usage_open_all_models: false,
            usage_open_invalidations: false,
            usage_open_flagged: false,
            usage_open_extra_pools: false,
            server_theme: None,
            phone_seed: None,
            server_config: None,
            config_resp: None,
            config_saving: false,
            config_error: None,
            config_mode_raw: false,
            config_open_sections: HashSet::new(),
            config_dirty: false,
            config_form_draft: Value::Null,
            config_status_msg: None,
            audit_entries: Vec::new(),
            audit_calls: Vec::new(),
            audit_expanded: HashSet::new(),
            app_info: None,
            sheet_req_gen: 0,
            devices: Vec::new(),
            pair_code: None,
            pair_expires_at: None,
            pair_error: None,
            secrets: Vec::new(),
            local_file_data: None,
            local_file_resp: None,
            artifact_source: None,
            artifact_temp_path: None,
            detail: None,
            detail_open_gen: 0,
            summary_loading: false,
            summary_error: None,
            sheet: None,
            lightbox: None,
            confirm: None,
            snack: None,
            asr_enabled: false,
            voice_enabled: false,
            dictating: false,
        }
    }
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
