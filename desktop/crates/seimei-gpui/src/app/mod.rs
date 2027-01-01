//! Root GPUI application entity, Tokio task dispatch, SSE stream pump, and global keybindings.

mod agents_actions;
mod board_usage_actions;
pub(crate) mod chat_actions;
mod detail_actions;
pub mod drawer;
pub mod header;
mod picker_actions;
mod secondary_actions;

use std::collections::{HashMap, HashSet};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use gpui::prelude::*;
use gpui::{
    Context, Div, Entity, FocusHandle, Focusable, KeyDownEvent, Render, ScrollHandle, Subscription, Task, WeakEntity,
    Window, div, point, px,
};
use seimei_client::api::{ApiError, SeimeiClient};
use seimei_client::auth::AuthMode;
use seimei_client::cache::{self, UiPrefs};
use seimei_client::device::{self, Session};
use seimei_client::format::now_ms;
use seimei_client::models::{EventRecord, LiveStream, StreamEvent, StreamStatus};
use serde_json::Value;

use crate::components::input::TextInput;
use crate::components::widgets::{
    AutofocusAction, AutofocusContext, OverlayFocus, confirm_dialog_view_responsive, has_open_secret_card,
    should_autofocus_key, snack_timeout_ms, snackbar_bottom_offset, snackbar_view_positioned,
};
use crate::host_daemon::{GpuiHost, HostEvent};
use crate::motion;
use crate::runtime::{AppRuntime, MediaMap, await_task};
use crate::state::{ActiveSheet, AuthScreenMode, ChatLane, ConfirmAction, DetailKind, SnackMessage, Tab, UiState};
use crate::theme::{SeimeiTheme, ThemeConfig, sans_font};
use crate::views::{self, DeepLink, TopOverlay};

macro_rules! clear_fields {
    ($($field:expr),* $(,)?) => { $( $field.clear(); )* };
}

macro_rules! set_none_fields {
    ($($field:expr),* $(,)?) => { $( $field = None; )* };
}

#[derive(Clone, Debug, Default)]
pub struct LaunchConfig {
    pub data_dir: Option<PathBuf>,
    pub server: Option<String>,
    pub password: Option<String>,
    pub initial_route: Option<String>,
    pub initial_lane: Option<ChatLane>,
    pub initial_sheet: Option<String>,
    pub open_first_agent: bool,
    pub tasks_view_all: bool,
    pub open_drawer: bool,
    pub theme_override: Option<String>,
    pub mode_override: Option<String>,
    pub freeze_motion: bool,
    pub window_size: (f32, f32),
}

type HistoryPrefetchRx = tokio::sync::oneshot::Receiver<Result<(seimei_client::models::HistoryResponse, bool), String>>;
type MetaPrefetchTuple = (
    Option<seimei_client::models::AuthMe>,
    Option<Value>,
    Option<Vec<seimei_client::models::WatchItem>>,
    Option<Value>,
    Option<seimei_client::models::AsrStatus>,
    Option<seimei_client::models::VoiceStatus>,
);
type MetaPrefetchRx = tokio::sync::oneshot::Receiver<Result<MetaPrefetchTuple, String>>;

struct StartupPrefetch {
    server: String,
    brand: Option<String>,
    session: Arc<Session>,
    client: SeimeiClient,
    cached_events: Option<Vec<EventRecord>>,
    rx: HistoryPrefetchRx,
    meta_rx: MetaPrefetchRx,
}

static STARTUP_PREFETCH: std::sync::OnceLock<std::sync::Mutex<Option<StartupPrefetch>>> = std::sync::OnceLock::new();

async fn fetch_history(
    client: &SeimeiClient,
    cached_last: u64,
) -> Result<(seimei_client::models::HistoryResponse, bool), String> {
    let map_err = |e: ApiError| match e {
        ApiError::Unpaired => "UNPAIRED".to_string(),
        ApiError::Unauthorized => "UNAUTHORIZED".to_string(),
        other => other.to_string(),
    };
    if cached_last > 0 {
        let (probe, needs_reload) = client.history_drift_check(cached_last).await.map_err(map_err)?;
        if needs_reload { Ok((client.history(None, 200).await.map_err(map_err)?, true)) } else { Ok((probe, false)) }
    } else {
        Ok((client.history(None, 200).await.map_err(map_err)?, true))
    }
}

fn spawn_meta_prefetch(client: SeimeiClient, runtime: &AppRuntime) -> MetaPrefetchRx {
    runtime.dispatch(async move {
        let (me, tasks, watches, usage, asr, voice) = tokio::join!(
            client.me(),
            client.tasks(),
            client.watches_or_panels(),
            client.usage(),
            client.asr_status(),
            client.voice_status(),
        );
        Ok((me.ok(), tasks.ok(), watches.ok(), usage.ok(), asr.ok(), voice.ok()))
    })
}

/// Starts device login, `/api/history`, and secondary metadata on a background thread before GPUI init.
pub fn prewarm_paired_session(data_dir: &std::path::Path) {
    let dir = data_dir.to_path_buf();
    let _ = std::thread::Builder::new().name("seimei-prewarm".into()).spawn(move || {
        let Some((pairing, key)) = device::load(&dir) else { return };
        let server = pairing.server.clone();
        let brand = pairing.brand.clone();
        let cached_events = cache::read_cached_chat(&dir).filter(|v| !v.is_empty());
        let cached_last = cached_events.as_ref().and_then(|v| v.last()).map(|e| e.id).unwrap_or(0);
        let runtime = AppRuntime::shared(dir.join("media"));
        let session = Arc::new(Session::new(pairing, key, Box::new(|_, _| {})));
        let client = SeimeiClient::new(server.clone(), AuthMode::device(session.clone()));
        let client_req = client.clone();
        let rx = runtime.dispatch(async move { fetch_history(&client_req, cached_last).await });
        // Session::token() serializes the single login handshake, then all secondary calls fly concurrently.
        let meta_rx = spawn_meta_prefetch(client.clone(), &runtime);
        if let Ok(mut slot) = STARTUP_PREFETCH.get_or_init(|| std::sync::Mutex::new(None)).lock() {
            *slot = Some(StartupPrefetch { server, brand, session, client, cached_events, rx, meta_rx });
        }
    });
}

fn take_startup_prefetch() -> Option<StartupPrefetch> {
    STARTUP_PREFETCH.get()?.lock().ok()?.take()
}

/// Retained sidebar view so chat scrolling reuses cached sidebar layout and paint output.
struct RailView {
    app: WeakEntity<SeimeiApp>,
}

impl Render for RailView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(app) = self.app.upgrade() else {
            return div().w(px(280.0)).flex_none().h_full();
        };
        app.update(cx, |app, app_cx| drawer::render_rail(app, app_cx))
    }
}

/// Retained active-screen view so isolated sidebar badge animations replay cached chat layout and paint output.
struct ActiveScreenView {
    app: WeakEntity<SeimeiApp>,
}

impl Render for ActiveScreenView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(app) = self.app.upgrade() else {
            return div().flex_1().min_h_0();
        };
        app.update(cx, |app, app_cx| views::render_active_screen(app, window, app_cx))
    }
}

/// Retained full-screen detail overlay view isolated from sidebar animations and active-screen repaints.
struct DetailOverlayView {
    app: WeakEntity<SeimeiApp>,
}

impl Render for DetailOverlayView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(app) = self.app.upgrade() else {
            return div().absolute().inset_0();
        };
        app.update(cx, |app, app_cx| views::render_detail_overlay(app, window, app_cx))
    }
}

/// Isolated zero-size view that pumps smooth-scroll frames without dirtying `SeimeiApp` or `RailView`.
struct ScrollPumpView {
    app: WeakEntity<SeimeiApp>,
}

impl Render for ScrollPumpView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let scroll_step = crate::smooth_scroll::pump(window);
        if (scroll_step.chat_changed || scroll_step.traj_changed)
            && let Some(app) = self.app.upgrade()
        {
            app.update(cx, |app, app_cx| {
                let mut changed = false;
                if scroll_step.chat_changed {
                    changed |= app.sync_chat_pin_no_notify(false);
                }
                if scroll_step.traj_changed {
                    changed |= app.sync_chat_pin_no_notify(true);
                }
                let prev_scrolled = app.state.scrolled;
                app.update_scrolled_flag();
                if changed || app.state.scrolled != prev_scrolled {
                    app_cx.notify();
                }
            });
        }
        div().absolute().size_0()
    }
}

pub struct SeimeiApp {
    pub runtime: Arc<AppRuntime>,
    pub host: Arc<GpuiHost>,
    pub data_dir: PathBuf,
    pub client: Option<SeimeiClient>,
    pub device_session: Option<Arc<Session>>,
    pub theme: SeimeiTheme,
    pub prefs: UiPrefs,
    pub state: UiState,
    pub media: MediaMap,
    media_inflight: HashSet<String>,
    pub freeze_motion: bool,
    pending_open_first_agent: bool,
    pending_deep_link: Option<DeepLink>,
    pub(crate) theme_dirty: bool,
    pub(crate) window_title_dirty: bool,
    pending_search_focus: bool,
    last_was_rail: bool,

    pub root_focus: FocusHandle,
    pub overlay_focus: OverlayFocus,
    pub chat_scroll: ScrollHandle,
    pub traj_scroll: ScrollHandle,
    pub detail_scroll: ScrollHandle,
    pub page_scroll: ScrollHandle,
    rail_view: Entity<RailView>,
    screen_view: Entity<ActiveScreenView>,
    detail_overlay_view: Entity<DetailOverlayView>,
    scroll_pump_view: Entity<ScrollPumpView>,
    pub image_cache: Entity<crate::memory::LruImageCache>,

    pub login_server_input: Entity<TextInput>,
    pub login_password_input: Entity<TextInput>,
    pub login_code_input: Entity<TextInput>,
    pub login_name_input: Entity<TextInput>,
    pub composer_input: Entity<TextInput>,
    pub detail_composer_input: Entity<TextInput>,
    pub search_input: Entity<TextInput>,
    pub seed_input: Entity<TextInput>,
    pub deny_note_input: Entity<TextInput>,
    pub thread_rename_input: Entity<TextInput>,
    pub summary_input: Entity<TextInput>,
    pub config_toml_input: Entity<TextInput>,
    pub agents_archive_input: Entity<TextInput>,
    pub threads_archive_input: Entity<TextInput>,
    pub shikigami_name_input: Entity<TextInput>,
    pub shikigami_cwd_input: Entity<TextInput>,
    pub shikigami_task_input: Entity<TextInput>,
    pub palette_input: Entity<TextInput>,
    pub tasks_archive_input: Entity<TextInput>,
    pub approval_notes: HashMap<String, Entity<TextInput>>,
    pub secret_inputs: HashMap<String, Entity<TextInput>>,

    pub session_poll_task: Option<Task<()>>,
    pub thread_seen_task: Option<Task<()>>,
    pub search_debounce_task: Option<Task<()>>,
    last_id_atomic: Arc<AtomicU64>,
    /// Bumped on every login/logout/auth-loss so stale async completions are discarded.
    pub auth_gen: u64,
    stream_abort: Option<tokio::task::JoinHandle<()>>,
    _stream_pump: Option<Task<()>>,
    _bootstrap_retry_task: Option<Task<()>>,
    _host_events_task: Option<Task<()>>,
    _snack_task: Option<Task<()>>,
    _tick_task: Option<Task<()>>,
    _appearance_sub: Subscription,
    _activation_sub: Subscription,
}

impl Drop for SeimeiApp {
    fn drop(&mut self) {
        if let Some(h) = self.stream_abort.take() {
            h.abort();
        }
        self.runtime.flush_chat_cache();
        // Shut down host daemon when exiting or running standalone; keep tray daemon alive on close-to-tray.
        if self.host.is_shutting_down() || GpuiHost::global().is_none() {
            self.host.shutdown();
        }
    }
}

impl SeimeiApp {
    pub fn new(cfg: LaunchConfig, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let reduced = motion::init_reduced_motion(cfg.freeze_motion);
        let data_dir = cfg.data_dir.unwrap_or_else(cache::default_data_dir);
        let runtime = AppRuntime::shared(data_dir.join("media"));
        let host = GpuiHost::new(data_dir.clone());
        let mut prefs = cache::read_prefs(&data_dir);
        if let Some(t) = &cfg.theme_override {
            prefs.theme = t.clone();
        }
        if let Some(m) = &cfg.mode_override {
            prefs.mode = m.clone();
        }

        let theme = SeimeiTheme::resolve_for_app(&prefs, None, None, window.appearance());

        let weak = cx.entity().downgrade();
        let weak_srv = weak.clone();
        let weak_pw = weak.clone();
        let weak_code = weak.clone();
        let weak_name = weak.clone();
        let weak_chat = weak.clone();
        let weak_chat_change = weak.clone();
        let weak_detail = weak.clone();
        let weak_detail_change = weak.clone();
        let weak_search = weak.clone();
        let weak_search_submit = weak.clone();
        let weak_seed_change = weak.clone();
        let weak_seed = weak.clone();
        let weak_summary_change = weak.clone();
        let weak_config_change = weak.clone();
        let weak_ag_arch = weak.clone();
        let weak_th_arch = weak.clone();
        let weak_shiki_name = weak.clone();
        let weak_shiki_cwd = weak.clone();
        let weak_shiki_task = weak.clone();
        let weak_tasks_arch = weak.clone();
        let weak_palette = weak.clone();

        let saved_session = cache::load_saved_session(&data_dir);
        let initial_server = cfg
            .server
            .clone()
            .or_else(|| saved_session.as_ref().map(|s| s.server.clone()))
            .or_else(|| prefs.last_server.clone());
        let login_server_input = cx.new(|cx| {
            let mut i = TextInput::new("https://seimei.example", cx).on_submit(move |_, window, cx| {
                let _ = weak_srv.update(cx, |app, cx| match app.state.auth_mode {
                    AuthScreenMode::Password => app.submit_password_login(window, cx),
                    AuthScreenMode::Pair => app.submit_device_pair(window, cx),
                });
            });
            if let Some(srv) = &initial_server {
                i.set_value(srv.clone(), cx);
            }
            i
        });
        let login_password_input = cx.new(|cx| {
            TextInput::new("Password", cx).masked(true).on_submit(move |_, window, cx| {
                let _ = weak_pw.update(cx, |app, cx| app.submit_password_login(window, cx));
            })
        });
        let login_code_input = cx.new(|cx| {
            TextInput::new("XXXX-XXXX", cx).monospace(true).on_submit(move |_, window, cx| {
                let _ = weak_code.update(cx, |app, cx| app.submit_device_pair(window, cx));
            })
        });
        let login_name_input = cx.new(|cx| {
            TextInput::new("This computer's name", cx).on_submit(move |_, window, cx| {
                let _ = weak_name.update(cx, |app, cx| app.submit_device_pair(window, cx));
            })
        });
        let composer_input = cx.new(|cx| {
            TextInput::new("Message seimei", cx)
                .multiline(true)
                .on_change(move |_, _, cx| {
                    let _ = weak_chat_change.update(cx, |app, cx| {
                        app.state.slash_dismissed = false;
                        app.schedule_save_chat_draft(cx);
                        cx.notify();
                    });
                })
                .on_submit(move |_, window, cx| {
                    let _ = weak_chat.update(cx, |app, cx| app.send_chat_message(window, cx));
                })
        });
        let detail_composer_input = cx.new(|cx| {
            TextInput::new("Message", cx)
                .multiline(true)
                .on_change(move |_, _, cx| {
                    let _ = weak_detail_change.update(cx, |app, cx| {
                        if let Some(d) = &mut app.state.detail {
                            d.detail_slash_dismissed = false;
                        }
                        cx.notify();
                    });
                })
                .on_submit(move |_, window, cx| {
                    let _ = weak_detail.update(cx, |app, cx| app.send_detail_message(window, cx));
                })
        });
        let search_input = cx.new(|cx| {
            TextInput::new("Search", cx)
                .on_change(move |q, _, cx| {
                    let q = q.to_string();
                    let _ = weak_search.update(cx, |app, cx| app.schedule_search(q, cx));
                })
                .on_submit(move |q, _, cx| {
                    let q = q.to_string();
                    let _ = weak_search_submit.update(cx, |app, cx| app.run_search(q, None, cx));
                })
        });
        let seed_input = cx.new(|cx| {
            TextInput::new("#6750a4", cx)
                .monospace(true)
                .font_size(14.0, 20.0)
                .on_change(move |v, window, cx| {
                    if let Some(hex) = crate::theme::normalize_hex_seed(v) {
                        let _ = weak_seed_change.update(cx, |app, cx| app.set_material_seed(hex, window, cx));
                    }
                })
                .on_submit(move |v, window, cx| {
                    let v = v.trim().to_string();
                    let _ = weak_seed.update(cx, |app, cx| app.set_material_seed(v, window, cx));
                })
        });
        let deny_note_input = cx.new(|cx| TextInput::new("Reason (optional)", cx).font_size(14.0, 20.0));
        let weak_rename = weak.clone();
        let thread_rename_input = cx.new(|cx| {
            TextInput::new("Thread name", cx).font_size(14.0, 20.0).on_submit(move |v, _, cx| {
                let name = v.trim().to_string();
                let _ = weak_rename.update(cx, |app, cx| {
                    if let Some(ActiveSheet::RenameThread { thread_id }) = app.state.sheet.clone() {
                        app.rename_thread(thread_id, name, cx);
                    }
                });
            })
        });
        let summary_input = cx.new(|cx| {
            TextInput::new("Summary", cx).multiline(true).font_size(14.0, 20.0).on_change(move |_, _, cx| {
                let _ = weak_summary_change.update(cx, |_, cx| cx.notify());
            })
        });
        let config_toml_input = cx.new(|cx| {
            TextInput::new("Server config (TOML)", cx).multiline(true).monospace(true).font_size(12.5, 19.0).on_change(
                move |_, _, cx| {
                    let _ = weak_config_change.update(cx, |_, cx| cx.notify());
                },
            )
        });
        let agents_archive_input = cx.new(|cx| {
            TextInput::new("Filter archived agents", cx).font_size(14.0, 20.0).on_change(move |v, _, cx| {
                let q = v.to_string();
                let _ = weak_ag_arch.update(cx, |app, cx| {
                    app.state.agents_archive_query = q;
                    cx.notify();
                });
            })
        });
        let threads_archive_input = cx.new(|cx| {
            TextInput::new("Filter archived threads", cx).font_size(14.0, 20.0).on_change(move |v, _, cx| {
                let q = v.to_string();
                let _ = weak_th_arch.update(cx, |app, cx| {
                    app.state.threads_archive_query = q;
                    cx.notify();
                });
            })
        });
        let shikigami_name_input = cx.new(|cx| {
            TextInput::new("Shikigami name", cx).font_size(14.0, 20.0).on_change(move |_, _, cx| {
                let _ = weak_shiki_name.update(cx, |_, cx| cx.notify());
            })
        });
        let shikigami_cwd_input = cx.new(|cx| {
            TextInput::new("Working directory", cx).monospace(true).font_size(13.0, 19.0).on_change(move |_, _, cx| {
                let _ = weak_shiki_cwd.update(cx, |_, cx| cx.notify());
            })
        });
        let shikigami_task_input = cx.new(|cx| {
            TextInput::new("Task instructions", cx).multiline(true).font_size(14.0, 20.0).on_change(move |_, _, cx| {
                let _ = weak_shiki_task.update(cx, |_, cx| cx.notify());
            })
        });
        let tasks_archive_input = cx.new(|cx| {
            TextInput::new("Filter archived tasks", cx).font_size(14.0, 20.0).on_change(move |v, _, cx| {
                let q = v.to_string();
                let _ = weak_tasks_arch.update(cx, |app, cx| {
                    app.state.tasks_archive_query = q;
                    cx.notify();
                });
            })
        });
        let palette_input = cx.new(|cx| {
            TextInput::new("Filter harnesses and commands", cx).font_size(14.0, 20.0).on_change(move |_, _, cx| {
                let _ = weak_palette.update(cx, |app, cx| {
                    app.state.palette_active = 0;
                    cx.notify();
                });
            })
        });

        let mut state = UiState {
            tasks_view: if cfg.tasks_view_all || prefs.tasks_view == "all" {
                "all".into()
            } else if prefs.tasks_view == "watches" {
                "watches".into()
            } else {
                "now".into()
            },
            search_mode: "messages".into(),
            drawer_open: cfg.open_drawer,
            open_projects: prefs.open_projects.iter().cloned().collect(),
            closed_thread_groups: prefs.closed_thread_groups.iter().cloned().collect(),
            usage_harness: prefs.usage_harness.clone().unwrap_or_default(),
            agents_view: match prefs.agents_view.as_str() {
                "swarm" => "swarm".into(),
                "status" => "status".into(),
                _ => "project".into(),
            },
            agents_collapsed: prefs.agents_collapsed.clone(),
            ..Default::default()
        };
        let mut pending_deep_link = None;
        if let Some(r) = &cfg.initial_route {
            let with_hash = if r.starts_with('#') { r.clone() } else { format!("#{r}") };
            if let Some(dl) = views::parse_seimei_deep_link(&with_hash) {
                pending_deep_link = Some(dl);
            } else {
                state.tab = Tab::from_slug(r);
            }
        }
        if let Some(l) = cfg.initial_lane {
            state.lane = l;
        }
        if cfg.initial_sheet.as_deref() == Some("theme") {
            state.sheet = Some(ActiveSheet::ThemePicker);
        }

        let _appearance_sub = cx.observe_window_appearance(window, |app, window, cx| {
            let eff_mode = ThemeConfig::from_app(
                &app.prefs,
                app.state.server_theme.as_ref(),
                app.state.phone_seed.as_ref(),
                window.appearance(),
            )
            .mode;
            if crate::theme::should_rebuild_on_appearance_change(&eff_mode) {
                app.rebuild_theme(window, cx);
            }
        });
        let _activation_sub = cx.observe_window_activation(window, |app, window, _cx| {
            let active = window.is_window_active();
            app.update_presence(Some(active));
            if active && app.state.authenticated && !app.state.online {
                app.runtime.wake_stream();
            }
        });

        let overlay_focus = OverlayFocus::new(cx);
        let initial_w: f32 = window.viewport_size().width.into();
        let rail_view = cx.new(|_| RailView { app: weak.clone() });
        let screen_view = cx.new(|_| ActiveScreenView { app: weak.clone() });
        let detail_overlay_view = cx.new(|_| DetailOverlayView { app: weak.clone() });
        let scroll_pump_view = cx.new(|cx| {
            crate::smooth_scroll::register_pump(cx.entity_id());
            ScrollPumpView { app: weak.clone() }
        });

        let mut app = SeimeiApp {
            runtime,
            host,
            data_dir: data_dir.clone(),
            client: None,
            device_session: None,
            theme,
            prefs,
            state,
            media: MediaMap::default(),
            media_inflight: HashSet::new(),
            freeze_motion: reduced,
            pending_open_first_agent: cfg.open_first_agent,
            pending_deep_link,
            theme_dirty: false,
            window_title_dirty: false,
            pending_search_focus: false,
            last_was_rail: initial_w >= header::RAIL_BREAKPOINT_PX,
            root_focus: cx.focus_handle(),
            overlay_focus,
            chat_scroll: ScrollHandle::new(),
            traj_scroll: ScrollHandle::new(),
            detail_scroll: ScrollHandle::new(),
            page_scroll: ScrollHandle::new(),
            rail_view,
            screen_view,
            detail_overlay_view,
            scroll_pump_view,
            image_cache: crate::memory::LruImageCache::new(cx),
            login_server_input,
            login_password_input,
            login_code_input,
            login_name_input,
            composer_input,
            detail_composer_input,
            search_input,
            seed_input,
            deny_note_input,
            thread_rename_input,
            summary_input,
            config_toml_input,
            agents_archive_input,
            threads_archive_input,
            shikigami_name_input,
            shikigami_cwd_input,
            shikigami_task_input,
            tasks_archive_input,
            palette_input,
            approval_notes: HashMap::new(),
            secret_inputs: HashMap::new(),
            session_poll_task: None,
            thread_seen_task: None,
            search_debounce_task: None,
            last_id_atomic: Arc::new(AtomicU64::new(0)),
            auth_gen: 0,
            stream_abort: None,
            _stream_pump: None,
            _bootstrap_retry_task: None,
            _host_events_task: None,
            _snack_task: None,
            _tick_task: None,
            _appearance_sub,
            _activation_sub,
        };
        app.sync_input_colors(cx);
        app.restore_chat_draft(cx);
        app.start_relative_clock_ticker(cx);
        app.start_host_event_pump(cx);

        // Surface any background unpair note recorded while the window was hidden in the tray.
        if let Some(note) = app.host.take_note() {
            app.state.auth_error = Some(note);
        }

        // Boot connection: CLI --server takes precedence, then saved device pairing, then saved password session.
        if let Some(server) = cfg.server {
            if let Some(pw) = cfg.password {
                app.state.auth_busy = true;
                let server_save = server.clone();
                let rx = app.runtime.dispatch(async move {
                    SeimeiClient::login_password(&server, &pw).await.map_err(|e| e.to_string())
                });
                app.spawn_bg(rx, cx, move |app, res, cx| match res {
                    Ok(client) => {
                        app.auth_gen = app.auth_gen.wrapping_add(1);
                        app.state.authenticated = true;
                        app.state.auth_busy = false;
                        app.client = Some(client.clone());
                        app.remember_last_server(&server_save);
                        app.persist_session(&client);
                        app.load_initial_after_auth(client, cx);
                    }
                    Err(e) => {
                        app.state.auth_busy = false;
                        app.state.auth_error = Some(e);
                        cx.notify();
                    }
                });
            } else {
                app.remember_last_server(&server);
                let auth = saved_session
                    .as_ref()
                    .filter(|s| s.server == server)
                    .and_then(|s| s.cookie.clone())
                    .map(AuthMode::cookie)
                    .unwrap_or_else(AuthMode::none);
                let client = SeimeiClient::new(server, auth);
                app.attach_client(client, None, window, cx);
            }
        } else if let Some(pre) = take_startup_prefetch() {
            if let Some(b) = pre.brand.as_deref() {
                app.apply_brand(b, window, cx);
            }
            app.remember_last_server(&pre.server);
            app.attach_prefetched_client(pre, cx);
        } else if let Some((pairing, key)) = device::load(&data_dir) {
            let base = pairing.server.clone();
            if let Some(b) = pairing.brand.as_deref() {
                app.apply_brand(b, window, cx);
            }
            app.remember_last_server(&base);
            let session = Arc::new(Session::new(pairing, key, Box::new(|_, _| {})));
            let client = SeimeiClient::new(base, AuthMode::device(session.clone()));
            app.attach_client(client, Some(session), window, cx);
        } else if let Some(saved) = saved_session {
            app.remember_last_server(&saved.server);
            let auth = saved.cookie.map(AuthMode::cookie).unwrap_or_else(AuthMode::none);
            let client = SeimeiClient::new(saved.server, auth);
            app.attach_client(client, None, window, cx);
        } else {
            app.state.connecting = false;
        }

        window.focus(&app.root_focus, cx);
        app
    }

    pub fn remember_last_server(&mut self, server: &str) {
        let trimmed = server.trim();
        if trimmed.is_empty() || self.prefs.last_server.as_deref() == Some(trimmed) {
            return;
        }
        self.prefs.last_server = Some(trimmed.to_string());
        self.runtime.write_prefs(self.data_dir.clone(), self.prefs.clone());
    }

    /// Saves the active server URL and optional session cookie (never a password) in `data_dir`.
    pub(crate) fn persist_session(&self, client: &SeimeiClient) {
        let session = cache::SavedSession { server: client.base().to_string(), cookie: client.auth().cookie_value() };
        let _ = cache::save_session(&self.data_dir, &session);
    }

    /// Wakes a sleeping SSE reconnect loop immediately (for `"Try now"` buttons or manual retry).
    pub fn wake_stream_now(&mut self, cx: &mut Context<Self>) {
        self.state.connecting = true;
        self.runtime.wake_stream();
        cx.notify();
    }

    /// Navigates to an in-app deep link (`#thread=<id>`, `#worker/<id>`, `#session/<pid>`).
    pub fn open_deep_link(&mut self, link: DeepLink, cx: &mut Context<Self>) {
        match link {
            DeepLink::Thread(id) => self.open_thread_detail(id, cx),
            DeepLink::Worker(id) => self.open_worker_detail(id, cx),
            DeepLink::Session(pid) => self.open_session_detail(pid, cx),
        }
    }

    pub fn spawn_bg<T: Send + 'static>(
        &self,
        rx: tokio::sync::oneshot::Receiver<Result<T, String>>,
        cx: &mut Context<Self>,
        on_done: impl FnOnce(&mut Self, Result<T, String>, &mut Context<Self>) + 'static,
    ) {
        cx.spawn(async move |weak, cx| {
            let res = await_task(rx).await;
            let _ = weak.update(cx, |app, cx| on_done(app, res, cx));
        })
        .detach();
    }

    fn start_relative_clock_ticker(&mut self, cx: &mut Context<Self>) {
        if self.freeze_motion {
            return;
        }
        self._tick_task = Some(cx.spawn(async move |weak, cx| {
            loop {
                cx.background_executor().timer(Duration::from_secs(30)).await;
                let alive = weak.update(cx, |app, cx| {
                    if app.state.authenticated && app.host.current_presence().focused {
                        cx.notify();
                    }
                });
                if alive.is_err() {
                    break;
                }
            }
        }));
    }

    fn start_host_event_pump(&mut self, cx: &mut Context<Self>) {
        let mut rx = self.host.subscribe();
        self._host_events_task = Some(cx.spawn(async move |weak, cx| {
            loop {
                match rx.recv().await {
                    Ok(ev) => {
                        if weak.update(cx, |app, cx| app.handle_host_event(ev, cx)).is_err() {
                            break;
                        }
                    }
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                }
            }
        }));
    }

    fn handle_host_event(&mut self, ev: HostEvent, cx: &mut Context<Self>) {
        match ev {
            HostEvent::Forgotten { note } => {
                let reason = (!note.is_empty()).then_some(note);
                self.handle_auth_loss(reason, false, cx);
            }
            HostEvent::BrandChanged { brand } => {
                self.apply_brand_state(&brand, cx);
            }
            HostEvent::ShowWindow | HostEvent::Quit => {}
        }
    }

    fn all_text_inputs(&self) -> [&Entity<TextInput>; 19] {
        [
            &self.login_server_input,
            &self.login_password_input,
            &self.login_code_input,
            &self.login_name_input,
            &self.composer_input,
            &self.detail_composer_input,
            &self.search_input,
            &self.seed_input,
            &self.deny_note_input,
            &self.thread_rename_input,
            &self.summary_input,
            &self.config_toml_input,
            &self.agents_archive_input,
            &self.threads_archive_input,
            &self.shikigami_name_input,
            &self.shikigami_cwd_input,
            &self.shikigami_task_input,
            &self.tasks_archive_input,
            &self.palette_input,
        ]
    }

    pub fn sync_input_colors(&self, cx: &mut Context<Self>) {
        let (t, p, pr) = (self.theme.text, self.theme.text_3, self.theme.primary);
        for inp in self.all_text_inputs() {
            inp.update(cx, |i, _| i.set_colors(t, p, pr));
        }
        for inp in self.approval_notes.values().chain(self.secret_inputs.values()) {
            inp.update(cx, |i, _| i.set_colors(t, p, pr));
        }
    }

    fn is_editable_focused(&self, window: &Window, cx: &Context<Self>) -> bool {
        let Some(focused) = window.focused(cx) else { return false };
        if self
            .all_text_inputs()
            .into_iter()
            .chain(self.approval_notes.values())
            .chain(self.secret_inputs.values())
            .any(|inp| inp.read(cx).focus_handle(cx) == focused)
        {
            return true;
        }
        crate::views::config_editor::config_field_input_focused(&focused, cx)
    }

    /// Returns true when a modal sheet, lightbox, confirm dialog, or narrow modal drawer owns the screen.
    fn has_palette_modal(&self, is_rail: bool) -> bool {
        self.state.sheet.is_some()
            || self.state.lightbox.is_some()
            || self.state.confirm.is_some()
            || (!is_rail && self.state.drawer_open)
    }

    fn effective_preset(&self) -> &str {
        self.prefs
            .theme_override()
            .or_else(|| self.state.server_theme.as_ref().and_then(|s| s.preset.as_deref()))
            .unwrap_or("catppuccin")
    }

    pub fn rebuild_theme(&mut self, window: &Window, cx: &mut Context<Self>) {
        self.theme = SeimeiTheme::resolve_for_app(
            &self.prefs,
            self.state.server_theme.as_ref(),
            self.state.phone_seed.as_ref(),
            window.appearance(),
        );
        self.theme_dirty = false;
        self.sync_input_colors(cx);
        self.runtime.write_prefs(self.data_dir.clone(), self.prefs.clone());
        cx.notify();
    }

    pub fn set_theme_preset(&mut self, preset: String, window: &Window, cx: &mut Context<Self>) {
        self.prefs.theme = preset;
        self.rebuild_theme(window, cx);
        let eff_preset = ThemeConfig::from_app(
            &self.prefs,
            self.state.server_theme.as_ref(),
            self.state.phone_seed.as_ref(),
            window.appearance(),
        )
        .preset;
        if crate::theme::should_fetch_phone_seed(&eff_preset, self.state.phone_seed.as_ref()) {
            self.fetch_phone_seed(cx);
        }
    }

    pub fn set_theme_mode(&mut self, mode: String, window: &Window, cx: &mut Context<Self>) {
        self.prefs.mode = mode;
        self.rebuild_theme(window, cx);
    }

    pub fn set_catppuccin_accent(&mut self, accent: String, window: &Window, cx: &mut Context<Self>) {
        self.prefs.accent = Some(accent);
        self.rebuild_theme(window, cx);
    }

    pub fn set_material_seed(&mut self, seed: String, window: &Window, cx: &mut Context<Self>) {
        if let Some(clean) = crate::theme::normalize_hex_seed(&seed) {
            self.prefs.seed = Some(clean);
            self.rebuild_theme(window, cx);
        }
    }

    pub(crate) fn fetch_phone_seed(&mut self, cx: &mut Context<Self>) {
        let Some(c) = self.client.clone() else { return };
        let rx = self.runtime.dispatch(async move { c.theme_get().await.map_err(|e| e.to_string()) });
        self.spawn_bg(rx, cx, |app, res, cx| {
            if let Ok(rec) = res {
                if crate::theme::should_rebuild_on_phone_seed(
                    app.effective_preset(),
                    app.state.phone_seed.as_ref(),
                    &rec,
                ) {
                    app.theme_dirty = true;
                }
                app.state.phone_seed = Some(rec);
                cx.notify();
            }
        });
    }

    fn set_brand_fields(&mut self, name: &str, cx: &mut Context<Self>) -> String {
        let clean = device::normalize_brand(Some(name));
        self.state.brand = clean.clone();
        self.host.set_brand(&clean);
        self.composer_input.update(cx, |i, cx| i.set_placeholder(format!("Message {clean}"), cx));
        clean
    }

    pub fn apply_brand(&mut self, name: &str, window: &mut Window, cx: &mut Context<Self>) {
        let clean = self.set_brand_fields(name, cx);
        self.window_title_dirty = false;
        window.set_window_title(&clean);
    }

    pub(crate) fn apply_brand_state(&mut self, name: &str, cx: &mut Context<Self>) {
        self.set_brand_fields(name, cx);
        self.window_title_dirty = true;
        cx.notify();
    }

    /// Central auth-loss reset invoked on 401/Unpaired, SSE Unauthorized, host unpair, or logout.
    pub(crate) fn handle_auth_loss(&mut self, reason: Option<String>, unpair: bool, cx: &mut Context<Self>) {
        // Bump auth generation so in-flight completions from the previous session are discarded.
        self.auth_gen = self.auth_gen.wrapping_add(1);

        if let Some(h) = self.stream_abort.take() {
            h.abort();
        }
        self._stream_pump = None;
        self._bootstrap_retry_task = None;
        self.session_poll_task = None;
        self.thread_seen_task = None;
        self.search_debounce_task = None;

        if unpair {
            drop(self.host.unpair_and_forget(&self.runtime));
        } else {
            self.host.stop_tasks();
        }

        if self.login_server_input.read(cx).value().trim().is_empty()
            && let Some(server) =
                self.client.as_ref().map(|c| c.base().to_string()).or_else(|| self.prefs.last_server.clone())
        {
            self.login_server_input.update(cx, |i, cx| i.set_value(server, cx));
        }

        if let Some(c) = &self.client {
            c.clear_etag_cache();
        }
        self.client = None;
        self.device_session = None;
        cache::clear_saved_session(&self.data_dir);
        cache::clear_cached_chat(&self.data_dir);
        cache::clear_cached_pages(&self.data_dir);
        views::login::request_password_refocus();
        self.media = MediaMap::default();
        self.media_inflight.clear();
        self.last_id_atomic.store(0, Ordering::SeqCst);

        self.state.authenticated = false;
        self.state.auth_busy = false;
        self.state.auth_error = reason;
        self.state.online = false;
        self.state.connecting = false;
        set_none_fields!(self.state.away_since_ms, self.state.stream_error);
        self.state.unread = 0;

        self.state.events.clear();
        self.state.events_rev = self.state.events_rev.wrapping_add(1);
        self.state.last_id = 0;
        clear_fields!(self.state.live_main, self.state.live_streams, self.state.pending_messages);
        clear_fields!(self.state.approval_outcomes, self.state.approval_inflight, self.state.approval_errors);
        clear_fields!(self.state.secret_revealed, self.approval_notes, self.secret_inputs);
        clear_fields!(self.state.expanded_cards, self.state.expanded_traces, self.state.expanded_activities);
        clear_fields!(self.state.expanded_timestamps, self.state.timestamp_visible);
        views::config_editor::clear_form_input_cache();
        self.state.config_form_draft = Value::Null;
        self.state.quote = None;
        self.state.attachments.clear();
        set_none_fields!(self.state.audio_playing, self.state.voice_call, self.state.asr_recording);

        clear_fields!(self.state.workers, self.state.workers_all, self.state.sessions);
        clear_fields!(self.state.threads, self.state.threads_all, self.state.watches);
        clear_fields!(self.state.gallery, self.state.search_hits, self.state.audit_entries);
        clear_fields!(self.state.audit_calls, self.state.devices, self.state.secrets);
        self.state.threads_archived_count = 0;
        self.state.tasks = None;
        self.state.search_more = false;
        self.state.search_loading = false;

        set_none_fields!(self.state.usage, self.state.usage_today, self.state.cost);
        set_none_fields!(self.state.server_config, self.state.config_resp, self.state.pair_code);
        set_none_fields!(self.state.local_file_data, self.state.local_file_resp, self.state.artifact_source);
        set_none_fields!(self.state.detail, self.state.sheet, self.state.lightbox, self.state.confirm);
        cx.notify();
    }

    fn reset_stream_tasks(&mut self) {
        if let Some(h) = self.stream_abort.take() {
            h.abort();
        }
        self._bootstrap_retry_task = None;
        if let Some(old) = &self.client {
            old.clear_etag_cache();
        }
    }

    fn load_cached_chat(&mut self, cached: Option<Vec<EventRecord>>, cx: &mut Context<Self>) -> bool {
        let Some(cached) = cached.filter(|c| !c.is_empty()) else { return false };
        self.record_approval_outcomes(&cached);
        let cached_imgs = collect_event_images(&cached);
        self.state.last_id = cached.last().map(|e| e.id).unwrap_or(0);
        self.last_id_atomic.store(self.state.last_id, Ordering::SeqCst);
        self.state.events = cached;
        self.state.events_rev = self.state.events_rev.wrapping_add(1);
        self.prefetch_media(cached_imgs, cx);
        self.scroll_chat_to_bottom_soon(cx);
        self.state.last_id > 0
    }

    pub fn attach_client(
        &mut self,
        client: SeimeiClient,
        device_session: Option<Arc<Session>>,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.reset_stream_tasks();
        // Bump auth generation on login so completions from any prior session are discarded.
        self.auth_gen = self.auth_gen.wrapping_add(1);
        self.client = Some(client.clone());
        if let Some(sess) = &device_session {
            self.host.start(&self.runtime, sess.clone());
        }
        self.device_session = device_session;
        self.state.authenticated = true;
        self.state.auth_busy = false;
        self.state.auth_error = None;
        self.state.connecting = true;

        if self.load_cached_chat(cache::read_cached_chat(&self.data_dir), cx) {
            // Start SSE immediately so deltas replay while the lightweight drift check runs.
            self.start_sse_pump(cx);
        }
        self.bootstrap_session_attempt(client, 0, cx);
        cx.notify();
    }

    fn attach_prefetched_client(&mut self, mut pre: StartupPrefetch, cx: &mut Context<Self>) {
        self.reset_stream_tasks();
        let client = pre.client;
        self.client = Some(client.clone());
        self.host.start(&self.runtime, pre.session.clone());
        self.device_session = Some(pre.session);
        self.state.authenticated = true;
        self.state.auth_busy = false;
        self.state.auth_error = None;
        self.state.connecting = true;

        if self.load_cached_chat(pre.cached_events, cx) {
            self.start_sse_pump(cx);
        }

        // If the prefetched history already arrived during GPU/font init, apply it before the very first frame paints.
        let mut meta_rx = Some(pre.meta_rx);
        match pre.rx.try_recv() {
            Ok(res) => self.finish_bootstrap_history(res, client, 0, meta_rx.take(), cx),
            Err(tokio::sync::oneshot::error::TryRecvError::Empty) => {
                self.spawn_bg(pre.rx, cx, move |app, res, cx| {
                    app.finish_bootstrap_history(res, client, 0, meta_rx.take(), cx);
                });
            }
            Err(tokio::sync::oneshot::error::TryRecvError::Closed) => {
                self.bootstrap_session_attempt(client, 0, cx);
            }
        }
        cx.notify();
    }

    /// Unified session bootstrap shared by `attach_client` and `load_initial_after_auth`.
    pub(crate) fn bootstrap_session(&mut self, client: SeimeiClient, cx: &mut Context<Self>) {
        self._bootstrap_retry_task = None;
        self.bootstrap_session_attempt(client, 0, cx);
    }

    fn bootstrap_session_attempt(&mut self, client: SeimeiClient, attempt: u32, cx: &mut Context<Self>) {
        self.state.connecting = true;
        let auth_gen_at_start = self.auth_gen;
        let cached_last = self.state.last_id;
        let client_done = client.clone();
        // Critical path: fetch history first so the chat renders in one round-trip without waiting on secondary tabs.
        let rx = self.runtime.dispatch(async move { fetch_history(&client, cached_last).await });

        self.spawn_bg(rx, cx, move |app, res, cx| {
            if app.auth_gen != auth_gen_at_start {
                return;
            }
            app.finish_bootstrap_history(res, client_done, attempt, None, cx);
        });
    }

    fn apply_bootstrap_metadata(&mut self, meta: MetaPrefetchTuple, cx: &mut Context<Self>) {
        if !self.state.authenticated {
            return;
        }
        let (me, tasks, watches, usage, asr, voice) = meta;
        if let Some(m) = &me {
            self.state.auth_enabled = m.auth;
            if self.state.brand.is_empty()
                && let Some(name) = m.name.as_deref()
            {
                self.apply_brand_state(name, cx);
            }
            if self.state.server_theme.is_none()
                && let Some(server_theme) = m.theme.clone()
            {
                self.state.server_theme = Some(server_theme);
                self.theme_dirty = true;
            }
        }
        if let Some(t) = tasks {
            self.apply_tasks_snapshot(t, cx);
        }
        if let Some(w) = watches {
            self.state.watches = w;
        }
        if let Some(u) = usage {
            self.state.usage = Some(u);
        }
        if let Some(a) = asr {
            self.state.asr_enabled = a.enabled;
        }
        if let Some(v) = voice {
            self.state.voice_enabled = v.enabled;
        }
    }

    fn spawn_meta_result(&mut self, rx: MetaPrefetchRx, auth_gen_at_start: u64, cx: &mut Context<Self>) {
        self.spawn_bg(rx, cx, move |app, res, cx| {
            if app.auth_gen != auth_gen_at_start {
                return;
            }
            if let Ok(meta) = res {
                app.apply_bootstrap_metadata(meta, cx);
                cx.notify();
            }
        });
    }

    fn finish_bootstrap_history(
        &mut self,
        res: Result<(seimei_client::models::HistoryResponse, bool), String>,
        client: SeimeiClient,
        attempt: u32,
        prefetched_meta: Option<MetaPrefetchRx>,
        cx: &mut Context<Self>,
    ) {
        let client_retry = client.clone();
        let client_meta = client;
        match res {
            Ok((hist, replace_events)) => {
                self._bootstrap_retry_task = None;
                if let Some(name) = hist.name.as_deref() {
                    self.apply_brand_state(name, cx);
                }
                if !hist.commands.is_empty() {
                    self.state.commands = hist.commands;
                }
                if hist.harnesses.is_some() {
                    self.state.harnesses = hist.harnesses;
                    self.preload_harness_accounts(cx);
                }
                if let Some(server_theme) = hist.theme {
                    self.state.server_theme = Some(server_theme);
                    self.theme_dirty = true;
                }
                if crate::theme::should_fetch_phone_seed(self.effective_preset(), self.state.phone_seed.as_ref()) {
                    self.fetch_phone_seed(cx);
                }
                if replace_events && !hist.events.is_empty() {
                    self.record_approval_outcomes(&hist.events);
                    let imgs = collect_event_images(&hist.events);
                    self.state.events = hist.events;
                    self.state.events_rev = self.state.events_rev.wrapping_add(1);
                    self.state.last_id = hist.last;
                    self.last_id_atomic.store(hist.last, Ordering::SeqCst);
                    self.runtime.schedule_chat_cache(self.data_dir.clone(), Arc::from(self.state.events.as_slice()));
                    self.prefetch_media(imgs, cx);
                    self.scroll_chat_to_bottom_soon(cx);
                }
                self.state.session = hist.state;
                self.state.workers = hist.workers;
                if !hist.sessions.is_empty() {
                    if self.prefs.seed_sessions_seen(&hist.sessions) {
                        self.runtime.write_prefs(self.data_dir.clone(), self.prefs.clone());
                    }
                    self.state.sessions = hist.sessions;
                }
                if let Some(th) = hist.threads {
                    self.apply_threads_value(&th);
                }
                self.state.connecting = false;
                self.state.online = true;
                self.state.away_since_ms = None;
                self.state.stream_error = None;
                if self.state.chat_pinned {
                    self.scroll_chat_to_bottom_soon(cx);
                    crate::smooth_scroll::scroll_to_bottom(crate::smooth_scroll::TRAJ, &self.traj_scroll);
                }
                if self.stream_abort.is_none() {
                    self.start_sse_pump(cx);
                }
                self.on_tab_entered(self.state.tab, cx);
                self.update_presence(None);
                if let Some(dl) = self.pending_deep_link.take() {
                    self.open_deep_link(dl, cx);
                } else if self.pending_open_first_agent {
                    self.pending_open_first_agent = false;
                    self.open_priority_first_agent(cx);
                }
                cx.notify();

                // Secondary metadata runs concurrently in one parallel batch so it never blocks first chat render.
                let auth_gen_at_start = self.auth_gen;
                if let Some(mut rx) = prefetched_meta {
                    match rx.try_recv() {
                        Ok(Ok(meta)) => self.apply_bootstrap_metadata(meta, cx),
                        Err(tokio::sync::oneshot::error::TryRecvError::Empty) => {
                            self.spawn_meta_result(rx, auth_gen_at_start, cx)
                        }
                        _ => {}
                    }
                } else {
                    let meta_rx = spawn_meta_prefetch(client_meta, &self.runtime);
                    self.spawn_meta_result(meta_rx, auth_gen_at_start, cx);
                }
            }
            Err(e) if e == "UNPAIRED" => {
                self.handle_auth_loss(Some(ApiError::Unpaired.to_string()), true, cx);
            }
            Err(e) if e == "UNAUTHORIZED" || e.contains("Session expired") || e.contains("401") => {
                self.handle_auth_loss(Some("Sign in to continue.".into()), false, cx);
            }
            Err(e) => {
                self.state.connecting = false;
                self.state.online = false;
                if self.state.away_since_ms.is_none() {
                    self.state.away_since_ms = Some(now_ms());
                }
                if attempt == 0 {
                    self.show_snack(e, None, cx);
                }
                // Schedule bounded exponential backoff retry (2s..30s, up to 10 tries).
                if attempt < 10 {
                    let delay_secs = (2u64 << attempt.min(4)).min(30);
                    let next_attempt = attempt.saturating_add(1);
                    self._bootstrap_retry_task = Some(cx.spawn(async move |weak, cx| {
                        cx.background_executor().timer(Duration::from_secs(delay_secs)).await;
                        let _ = weak.update(cx, |app, cx| {
                            if app.state.authenticated && app.client.is_some() && !app.state.online {
                                app.bootstrap_session_attempt(client_retry, next_attempt, cx);
                            }
                        });
                    }));
                }
                cx.notify();
            }
        }
    }

    pub(super) fn start_sse_pump(&mut self, cx: &mut Context<Self>) {
        let Some(client) = self.client.clone() else { return };
        if let Some(h) = self.stream_abort.take() {
            h.abort();
        }
        let auth_gen_at_start = self.auth_gen;
        let (mut rx, abort, _wake) = self.runtime.start_stream_with_wake(client, self.last_id_atomic.clone());
        self.stream_abort = Some(abort);
        self._stream_pump = Some(cx.spawn(async move |weak, cx| {
            while let Some(first) = rx.recv().await {
                let mut batch = vec![first];
                while let Ok(more) = rx.try_recv() {
                    batch.push(more);
                }
                let alive = weak.update(cx, |app, cx| {
                    if app.auth_gen != auth_gen_at_start {
                        return false;
                    }
                    for ev in batch {
                        if app.auth_gen != auth_gen_at_start {
                            return false;
                        }
                        app.handle_stream_event(ev, cx);
                    }
                    cx.notify();
                    true
                });
                if !alive.unwrap_or(false) {
                    break;
                }
            }
        }));
    }

    pub(super) fn record_approval_outcomes(&mut self, events: &[EventRecord]) {
        for ev in events {
            if ev.kind == "approval_done"
                && let Some(aid) = ev.str_field("aid")
                && !aid.is_empty()
                && let Ok(v) = serde_json::to_value(ev)
            {
                self.state.approval_outcomes.insert(aid.to_string(), v);
            }
        }
    }

    fn apply_detail_patch(&mut self, patch: Option<(Value, bool)>) {
        if let Some((patch, clear_live)) = patch
            && let Some(detail) = &mut self.state.detail
        {
            merge_json_object(&mut detail.meta, patch);
            if clear_live {
                detail.live.clear();
            }
        }
    }

    fn handle_stream_event(&mut self, ev: StreamEvent, cx: &mut Context<Self>) {
        match ev {
            StreamEvent::Stored(rec) => {
                if rec.id <= self.state.last_id {
                    return;
                }
                if self.state.events.is_empty() && rec.id > 1 {
                    // A reset replay starts at the newest cap window; keep earlier history reachable.
                    self.state.chat_has_more = true;
                }
                self.state.last_id = rec.id;
                self.record_approval_outcomes(std::slice::from_ref(&rec));
                let imgs = collect_event_images(std::slice::from_ref(&rec));
                if !imgs.is_empty() {
                    self.prefetch_media(imgs, cx);
                }
                if rec.kind == "assistant" {
                    self.clear_matching_live_stream(&rec);
                }
                let replaced_in_place = if let Some(rep) = rec.replaces
                    && let Some(slot) = self.state.events.iter_mut().find(|e| e.id == rep)
                {
                    *slot = rec.clone();
                    true
                } else {
                    self.state.events.push(rec.clone());
                    false
                };
                self.state.events_rev = self.state.events_rev.wrapping_add(1);
                self.on_chat_event_added(&rec, replaced_in_place, cx);
                if (self.state.tab != Tab::Chat || self.state.detail.is_some())
                    && !rec.is_trajectory()
                    && matches!(rec.kind.as_str(), "assistant" | "approval" | "worker" | "image" | "file" | "artifact")
                {
                    self.state.unread += 1;
                }
                self.runtime.schedule_chat_cache(self.data_dir.clone(), Arc::from(self.state.events.as_slice()));
            }
            StreamEvent::State(s) => {
                let was_busy = self.state.session.busy;
                if !s.busy {
                    self.state.live_main.clear();
                    self.state.live_streams.retain(|(k, _)| k != "main");
                }
                self.state.session = s;
                self.on_chat_state_updated(was_busy, cx);
            }
            StreamEvent::Delta { text, lane, stream, re } => {
                self.push_active_live_delta(text, lane, stream, re);
            }
            StreamEvent::Workers { list, .. } => {
                let patch = self.state.detail.as_ref().and_then(|d| {
                    let DetailKind::Worker(id) = &d.kind else { return None };
                    let w = list.iter().find(|w| &w.id == id)?;
                    let clear = !matches!(w.state.as_str(), "starting" | "running" | "asking");
                    Some((serde_json::to_value(w).ok()?, clear))
                });
                self.apply_detail_patch(patch);
                self.state.workers = list;
            }
            StreamEvent::Sessions(list) => {
                if self.prefs.seed_sessions_seen(&list) {
                    self.runtime.write_prefs(self.data_dir.clone(), self.prefs.clone());
                }
                let patch = self.state.detail.as_ref().and_then(|d| {
                    let DetailKind::Session(pid) = &d.kind else { return None };
                    let s = list.iter().find(|s| s.pid == *pid)?;
                    Some((serde_json::to_value(s).ok()?, false))
                });
                self.apply_detail_patch(patch);
                self.state.sessions = list;
            }
            StreamEvent::Threads(v) => {
                self.apply_threads_value(&v);
                self.on_threads_sse_updated(cx);
                let patch = self.state.detail.as_ref().and_then(|d| {
                    let DetailKind::Thread(id) = &d.kind else { return None };
                    let th = self.state.threads.iter().find(|t| &t.id == id)?;
                    let clear = !matches!(th.state.as_str(), "starting" | "running" | "asking");
                    Some((serde_json::to_value(th).ok()?, clear))
                });
                self.apply_detail_patch(patch);
            }
            StreamEvent::Tasks(v) => {
                self.apply_tasks_snapshot(v, cx);
            }
            StreamEvent::Panels(panels) => {
                if panels.iter().any(|p| p.id == "watches") {
                    self.state.watches = seimei_client::models::watches_from_panels(&panels);
                }
                cx.notify();
            }
            StreamEvent::Usage(v) => {
                self.state.usage = Some(v);
            }
            StreamEvent::Theme(rec) => {
                if crate::theme::should_rebuild_on_phone_seed(
                    self.effective_preset(),
                    self.state.phone_seed.as_ref(),
                    &rec,
                ) {
                    self.theme_dirty = true;
                }
                self.state.phone_seed = Some(rec);
            }
            StreamEvent::Notify { title, body } => {
                let text = if body.is_empty() { title } else { format!("{title}: {body}") };
                if !text.is_empty() {
                    self.show_snack(text, None, cx);
                }
                if self.state.tab == Tab::Watches {
                    self.refresh_watches(cx);
                }
            }
            StreamEvent::WorkerEvent(v) => {
                self.on_worker_event(&v, cx);
            }
            StreamEvent::WorkerDelta { worker, text } => {
                self.on_worker_delta(&worker, &text, cx);
            }
            StreamEvent::SessionEvent(v) => {
                self.on_session_event(&v, cx);
            }
            StreamEvent::Status(st) => match st {
                StreamStatus::Connecting => self.state.connecting = true,
                StreamStatus::Online => {
                    let was_connecting = self.state.connecting;
                    let was_offline = !self.state.online || self.state.away_since_ms.is_some();
                    self.state.connecting = false;
                    self.state.online = true;
                    self.state.away_since_ms = None;
                    self.state.stream_error = None;
                    if was_connecting && self.state.chat_pinned {
                        self.scroll_chat_to_bottom_soon(cx);
                        crate::smooth_scroll::scroll_to_bottom(crate::smooth_scroll::TRAJ, &self.traj_scroll);
                    }
                    if was_offline {
                        self.on_stream_reconnected(cx);
                    } else {
                        // Opening /api/stream resets server-side view and focus, so re-send current presence.
                        self.update_presence(None);
                    }
                }
                StreamStatus::Away { since_ms } => {
                    self.state.connecting = false;
                    self.state.online = false;
                    self.state.away_since_ms = Some(since_ms);
                    self.state.stream_error = self.runtime.last_stream_error();
                }
                StreamStatus::Unauthorized => {
                    self.handle_auth_loss(Some("Session expired. Sign in again.".into()), false, cx);
                }
            },
            StreamEvent::Reset => {
                // Server truncated the event log: drop local state and reload from id 0.
                self.state.last_id = 0;
                self.state.events.clear();
                self.state.events_rev = self.state.events_rev.wrapping_add(1);
                self.state.unread = 0;
                // Replayed events after reset restore has_more from their earliest id.
                self.state.chat_has_more = false;
                self.state.chat_missed = 0;
                clear_fields!(self.state.live_main, self.state.live_streams, self.state.approval_outcomes);
                self.runtime.schedule_chat_cache(self.data_dir.clone(), Arc::from(self.state.events.as_slice()));
                self.on_stream_reconnected(cx);
                cx.notify();
            }
        }
    }

    /// Reconciles stale views and metadata when SSE transitions from away back to online
    fn on_stream_reconnected(&mut self, cx: &mut Context<Self>) {
        self.update_presence(None);
        if self.state.tab == Tab::Chat && self.state.lane == ChatLane::Tasks {
            self.refresh_tasks(cx);
        }
        if self.state.commands.is_empty()
            && let Some(c) = self.client.clone()
        {
            let rx = self.runtime.dispatch(async move { c.commands().await.map_err(|e| e.to_string()) });
            self.spawn_bg(rx, cx, |app, res, cx| {
                if let Ok(cmds) = res
                    && !cmds.is_empty()
                {
                    app.state.commands = cmds;
                    cx.notify();
                }
            });
        }
        self.refresh_open_detail_incremental(cx);
        if let Some(c) = self.client.clone() {
            let rx = self.runtime.dispatch(async move { c.state_snapshot().await.map_err(|e| e.to_string()) });
            self.spawn_bg(rx, cx, |app, res, cx| {
                if let Ok(v) = res {
                    if v["harnesses"].is_object() {
                        app.state.harnesses = Some(v["harnesses"].clone());
                        app.preload_harness_accounts(cx);
                    }
                    if let Some(arr) = v["panels"].as_array() {
                        let panels: Vec<seimei_client::models::Panel> =
                            arr.iter().filter_map(|p| serde_json::from_value(p.clone()).ok()).collect();
                        if panels.iter().any(|p| p.id == "watches") {
                            app.state.watches = seimei_client::models::watches_from_panels(&panels);
                        }
                    }
                    cx.notify();
                }
            });
        }
    }

    fn push_active_live_delta(&mut self, text: String, lane: Option<String>, stream: String, re: Option<u64>) {
        let is_traj_delta = lane.as_deref() == Some("t");
        let key = if stream.is_empty() { "main".to_string() } else { stream };
        if key != "main" {
            return;
        }
        self.state.live_main.push_str(&text);
        if let Some((_, entry)) = self.state.live_streams.iter_mut().find(|(k, _)| k == &key) {
            entry.text.push_str(&text);
            if lane.is_some() {
                entry.lane = lane;
            }
            if re.is_some() {
                entry.re = re;
            }
        } else {
            self.state.live_streams.push((key, LiveStream { text, lane, re }));
        }
        self.on_chat_delta_received(is_traj_delta);
    }

    fn clear_matching_live_stream(&mut self, _rec: &EventRecord) {
        self.state.live_streams.retain(|(k, _)| k != "main");
        self.state.live_main.clear();
    }

    // ---------- navigation, presence & media ----------

    pub(crate) fn current_presence_view(&self) -> String {
        if let Some(detail) = &self.state.detail {
            return match &detail.kind {
                DetailKind::Worker(id) => format!("worker:{id}"),
                DetailKind::Session(pid) => format!("session:{pid}"),
                DetailKind::Thread(id) => format!("thread:{id}"),
                DetailKind::DraftThread { .. } => "threads".into(),
            };
        }
        self.state.tab.slug().to_string()
    }

    pub(crate) fn update_presence(&self, focused: Option<bool>) {
        let view = self.current_presence_view();
        self.host.set_view(view.clone());
        if self.device_session.is_none()
            && let Some(client) = self.client.clone()
        {
            let is_focused = focused.unwrap_or_else(|| self.host.current_presence().focused);
            self.runtime.report_presence(client, view, is_focused);
        }
    }

    pub fn navigate_tab(&mut self, tab: Tab, cx: &mut Context<Self>) {
        if self.state.detail.is_some() {
            self.close_detail(cx);
        }
        self.state.drawer_open = false;
        self.state.tab = tab;
        if tab == Tab::Chat && self.state.lane != ChatLane::Chat {
            self.state.lane = ChatLane::Chat;
            self.on_chat_lane_changed(ChatLane::Chat, cx);
        }
        crate::smooth_scroll::cancel(crate::smooth_scroll::PAGE);
        self.page_scroll.set_offset(point(px(0.0), px(0.0)));
        if tab == Tab::Chat {
            self.state.unread = 0;
            if self.state.chat_pinned {
                match self.state.lane {
                    ChatLane::Chat => self.scroll_chat_to_bottom_soon(cx),
                    ChatLane::Trajectory => self.scroll_traj_to_bottom_soon(cx),
                    ChatLane::Tasks => {}
                }
            }
        } else if tab == Tab::Threads {
            self.state.threads_show_archived = false;
        } else if tab == Tab::Search && self.search_input.read(cx).value().trim().is_empty() {
            self.pending_search_focus = true;
        }
        self.on_tab_entered(tab, cx);
        self.update_presence(None);
        cx.notify();
    }

    /// Opens a Chat lane as a top-level destination, closing any detail page first.
    pub fn navigate_chat_lane(&mut self, lane: ChatLane, cx: &mut Context<Self>) {
        if self.state.detail.is_some() {
            self.close_detail(cx);
        }
        self.state.drawer_open = false;
        if self.state.tab == Tab::Chat && self.state.lane == lane {
            crate::app::drawer::scroll_active_tab_to_rest(self, cx);
            return;
        }
        self.state.tab = Tab::Chat;
        self.state.unread = 0;
        self.set_lane(lane, cx);
        self.update_presence(None);
        cx.notify();
    }

    pub fn set_lane(&mut self, lane: ChatLane, cx: &mut Context<Self>) {
        self.state.lane = lane;
        crate::smooth_scroll::cancel(crate::smooth_scroll::PAGE);
        self.page_scroll.set_offset(point(px(0.0), px(0.0)));
        self.on_chat_lane_changed(lane, cx);
        match lane {
            ChatLane::Chat if self.state.chat_pinned => self.scroll_chat_to_bottom_soon(cx),
            ChatLane::Trajectory if self.state.chat_pinned => self.scroll_traj_to_bottom_soon(cx),
            ChatLane::Tasks => self.refresh_tasks(cx),
            _ => {}
        }
        cx.notify();
    }

    pub(super) fn on_tab_entered(&mut self, tab: Tab, cx: &mut Context<Self>) {
        match tab {
            Tab::Chat if self.state.lane == ChatLane::Tasks => self.refresh_tasks(cx),
            Tab::Watches => self.refresh_watches(cx),
            Tab::Files => self.refresh_gallery(cx),
            Tab::Usage => self.refresh_usage(cx),
            Tab::Threads => self.refresh_threads(cx),
            Tab::Agents => self.refresh_workers(cx),
            _ => {}
        }
    }

    pub fn prefetch_media(&mut self, paths: Vec<String>, cx: &mut Context<Self>) {
        let Some(c) = self.client.clone() else { return };
        let cache_dir = self.runtime.cache_dir().clone();
        let mut todo = Vec::new();
        for p in paths {
            if p.is_empty() || self.media.get(&p).is_some() || !self.media_inflight.insert(p.clone()) {
                continue;
            }
            todo.push(p);
        }
        if todo.is_empty() {
            return;
        }
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<(String, Option<PathBuf>)>();
        let sem = Arc::new(tokio::sync::Semaphore::new(6));
        for p in todo {
            let c = c.clone();
            let cache_dir = cache_dir.clone();
            let tx = tx.clone();
            let sem = sem.clone();
            self.runtime.spawn(async move {
                let disk = cache_dir.join(media_cache_filename(&p));
                if disk.metadata().is_ok_and(|m| m.len() > 0) {
                    let _ = tx.send((p, Some(disk)));
                    return;
                }
                let _permit = sem.acquire_owned().await;
                let res = match c.get_bytes(&p).await {
                    Ok(bytes) if !bytes.is_empty() && std::fs::write(&disk, &bytes).is_ok() => Some(disk),
                    _ => None,
                };
                let _ = tx.send((p, res));
            });
        }
        drop(tx);
        cx.spawn(async move |weak, cx| {
            while let Some(first) = rx.recv().await {
                let mut batch = vec![first];
                while let Ok(more) = rx.try_recv() {
                    batch.push(more);
                }
                let ok = weak.update(cx, |app, cx| {
                    let mut changed = false;
                    {
                        let map = Arc::make_mut(&mut app.media.0);
                        for (k, v) in batch {
                            app.media_inflight.remove(&k);
                            if let Some(path) = v {
                                map.insert(k, path);
                                changed = true;
                            } else {
                                // Remove failed prefetch so the image is retried on next render.
                                crate::components::markdown::remove_from_prefetched(&k);
                            }
                        }
                    }
                    if changed {
                        if app.state.tab == Tab::Chat && app.state.detail.is_none() && app.state.chat_pinned {
                            match app.state.lane {
                                ChatLane::Chat => {
                                    crate::smooth_scroll::follow_bottom(crate::smooth_scroll::CHAT, &app.chat_scroll);
                                }
                                ChatLane::Trajectory => {
                                    crate::smooth_scroll::follow_bottom(crate::smooth_scroll::TRAJ, &app.traj_scroll);
                                }
                                ChatLane::Tasks => {}
                            }
                        }
                        cx.notify();
                    }
                });
                if ok.is_err() {
                    break;
                }
            }
        })
        .detach();
    }

    // ---------- snackbar, confirm dispatch & keybindings ----------

    pub fn show_snack(&mut self, text: String, action_label: Option<String>, cx: &mut Context<Self>) {
        let timeout_ms = snack_timeout_ms(action_label.is_some());
        self.state.snack = Some(SnackMessage { text, action_label, undo_task: None });
        self.schedule_snack_dismiss(timeout_ms, cx);
        cx.notify();
    }

    pub fn show_snack_undo(&mut self, text: String, tid: String, undo_done: bool, cx: &mut Context<Self>) {
        self.state.snack =
            Some(SnackMessage { text, action_label: Some("Undo".into()), undo_task: Some((tid, undo_done)) });
        self.schedule_snack_dismiss(snack_timeout_ms(true), cx);
        cx.notify();
    }

    fn schedule_snack_dismiss(&mut self, ms: u64, cx: &mut Context<Self>) {
        self._snack_task = Some(cx.spawn(async move |weak, cx| {
            cx.background_executor().timer(Duration::from_millis(ms)).await;
            let _ = weak.update(cx, |app, cx| {
                app.state.snack = None;
                cx.notify();
            });
        }));
    }

    pub fn run_confirm_action(&mut self, action: ConfirmAction, cx: &mut Context<Self>) {
        self.state.confirm = None;
        let Some(c) = self.client.clone() else { return };
        match action {
            ConfirmAction::Logout => {
                // Remove the saved cookie before the network call so quitting mid-logout still clears it.
                if let Some(old) = &self.client {
                    old.clear_etag_cache();
                }
                cache::clear_saved_session(&self.data_dir);
                let paired = self.device_session.is_some();
                if paired {
                    self.handle_auth_loss(None, true, cx);
                } else {
                    let auth_gen_at_start = self.auth_gen;
                    let rx = self.runtime.dispatch(async move {
                        let _ = c.logout().await;
                        Ok(())
                    });
                    self.spawn_bg(rx, cx, move |app, _, cx| {
                        if app.auth_gen == auth_gen_at_start {
                            app.handle_auth_loss(None, false, cx);
                        }
                    });
                }
            }
            ConfirmAction::RemoveWatch(id) => {
                self.remove_watch_now(id, cx);
            }
            ConfirmAction::RevokeDevice(id) => {
                let is_self = self.host.device_id().as_deref() == Some(id.as_str())
                    || self.state.devices.iter().any(|d| d.id == id && d.this);
                if is_self {
                    self.handle_auth_loss(Some(ApiError::Unpaired.to_string()), true, cx);
                } else {
                    let is_device_auth = self.device_session.is_some();
                    let rx = self.runtime.dispatch(async move { Ok(c.device_revoke(&id).await) });
                    self.spawn_bg(rx, cx, move |app, res, cx| match res {
                        Ok(Ok(_)) => {
                            app.state.pair_error = None;
                            app.open_sheet(ActiveSheet::Devices, cx);
                        }
                        Ok(Err(ApiError::Status(403, server_msg))) => {
                            let msg = secondary_actions::pair_403_message(is_device_auth, &server_msg);
                            app.state.pair_error = Some(msg.clone());
                            app.show_snack(msg, None, cx);
                            cx.notify();
                        }
                        Ok(Err(err)) => {
                            if let Some(msg) = app.handle_api_error(err, cx) {
                                app.state.pair_error = Some(msg.clone());
                                app.show_snack(msg, None, cx);
                                cx.notify();
                            }
                        }
                        Err(e) => {
                            app.state.pair_error = Some(e.clone());
                            app.show_snack(e, None, cx);
                            cx.notify();
                        }
                    });
                }
            }
            ConfirmAction::DeleteSecret(name) => {
                let rx = self.runtime.dispatch(async move { c.secret_delete(&name).await.map_err(|e| e.to_string()) });
                self.spawn_bg(rx, cx, move |app, res, cx| match res {
                    Ok(_) => app.open_sheet(ActiveSheet::Secrets, cx),
                    Err(_) => app.show_snack("Couldn't delete it".into(), None, cx),
                });
            }
            ConfirmAction::ReleaseWorker(id) => {
                let rx = self.runtime.dispatch(async move { c.worker_release(&id).await.map_err(|e| e.to_string()) });
                self.spawn_bg(rx, cx, |app, res, cx| match res {
                    Ok(_) => {
                        app.close_detail(cx);
                        app.show_snack("Handed over to terminal".into(), None, cx);
                    }
                    Err(e) => app.show_snack(e, None, cx),
                });
            }
            ConfirmAction::AdoptSession(pid) => {
                let rx = self.runtime.dispatch(async move { c.session_adopt(pid).await.map_err(|e| e.to_string()) });
                self.spawn_bg(rx, cx, |app, res, cx| match res {
                    Ok(_) => app.show_snack("Approval card sent to chat".into(), None, cx),
                    Err(e) => app.show_snack(e, None, cx),
                });
            }
            ConfirmAction::StopWorker(id) => {
                let rx = self.runtime.dispatch(async move { c.worker_stop(&id).await.map_err(|e| e.to_string()) });
                self.spawn_bg(rx, cx, move |app, res, cx| {
                    if let Err(e) = res {
                        app.show_snack(e, None, cx);
                    }
                });
            }
        }
        cx.notify();
    }

    fn handle_root_capture_key_down(&mut self, ev: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        // Copy non-input selections even inside overlays that stop key propagation in bubble phase.
        if self.state.authenticated
            && ev.keystroke.key.eq_ignore_ascii_case("k")
            && (ev.keystroke.modifiers.control || ev.keystroke.modifiers.platform)
            && !ev.keystroke.modifiers.alt
        {
            let vw: f32 = window.viewport_size().width.into();
            let modal_open = self.has_palette_modal(vw >= header::RAIL_BREAKPOINT_PX);
            cx.stop_propagation();
            if modal_open {
                if self.state.palette_open {
                    self.close_command_palette(cx);
                }
                return;
            }
            if self.state.palette_open {
                self.close_command_palette(cx);
            } else {
                self.open_command_palette(window, cx);
            }
            return;
        }
        if crate::components::markdown::is_copy_shortcut(ev)
            && !self.is_editable_focused(window, cx)
            && crate::components::markdown::copy_active_selection(cx)
        {
            cx.stop_propagation();
        }
    }

    fn handle_root_key_down(&mut self, ev: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let palette_is_rail = f32::from(window.viewport_size().width) >= header::RAIL_BREAKPOINT_PX;
        if self.state.palette_open && !self.has_palette_modal(palette_is_rail) {
            match ev.keystroke.key.as_str() {
                "escape" => {
                    self.close_command_palette(cx);
                    cx.stop_propagation();
                    return;
                }
                "down" => {
                    self.move_palette_active(1, cx);
                    cx.stop_propagation();
                    return;
                }
                "up" => {
                    self.move_palette_active(-1, cx);
                    cx.stop_propagation();
                    return;
                }
                "enter" => {
                    self.activate_palette_active(cx);
                    cx.stop_propagation();
                    return;
                }
                _ => {}
            }
        }
        if crate::components::markdown::is_copy_shortcut(ev) && crate::components::markdown::copy_active_selection(cx) {
            cx.stop_propagation();
            return;
        }
        if self.handle_chat_slash_key(ev, window, cx) {
            return;
        }
        if self.handle_detail_slash_key(ev, window, cx) {
            return;
        }
        let vw: f32 = window.viewport_size().width.into();
        let is_rail = vw >= header::RAIL_BREAKPOINT_PX;
        if ev.keystroke.key.as_str() == "escape" {
            if self.state.agents_stop_menu_open {
                self.state.agents_stop_menu_open = false;
                cx.stop_propagation();
                cx.notify();
                return;
            }
            if self.state.chat_context_menu.take().is_some()
                || self.state.agent_row_menu.take().is_some()
                || self.state.detail.as_mut().and_then(|d| d.detail_context_menu.take()).is_some()
            {
                cx.stop_propagation();
                cx.notify();
                return;
            }
            if crate::components::markdown::clear_active_selection() {
                cx.stop_propagation();
                cx.notify();
                return;
            }
            if !views::dismiss_top_overlay(self, is_rail, cx) {
                let _ = self.handle_tasks_escape(cx);
            }
            return;
        }

        if !self.is_editable_focused(window, cx) && self.handle_agents_triage_key(ev, window, cx) {
            cx.stop_propagation();
            return;
        }

        // Type-to-focus routing (): printable keys or paste refocus the active composer.
        if self.state.authenticated && (self.state.tab == Tab::Chat || self.state.detail.is_some()) {
            let top = views::topmost_overlay(&self.state, is_rail);
            let has_overlay = !matches!(top, TopOverlay::None | TopOverlay::Detail);
            let evs = self.state.detail.as_ref().map(|d| d.events.as_slice()).unwrap_or(&self.state.events);
            let af_ctx = AutofocusContext {
                has_overlay,
                editable_focused: self.is_editable_focused(window, cx),
                on_tasks: self.state.detail.is_none()
                    && self.state.tab == Tab::Chat
                    && self.state.lane == ChatLane::Tasks,
                voice_call_active: self.state.voice_call.as_ref().is_some_and(|v| v.active),
                offline: !self.state.online,
                has_open_secret_card: has_open_secret_card(evs, &self.state.approval_outcomes),
            };
            if let Some(action) = should_autofocus_key(ev, &af_ctx) {
                let target = if self.state.detail.is_some() {
                    self.detail_composer_input.clone()
                } else {
                    self.composer_input.clone()
                };
                let fh = target.read(cx).focus_handle(cx);
                window.focus(&fh, cx);
                match action {
                    AutofocusAction::InsertText(ch) => {
                        window.defer(cx, move |window, cx| target.update(cx, |i, cx| i.insert_text(&ch, window, cx)));
                    }
                    AutofocusAction::Paste => {
                        let snapshot = chat_actions::read_clipboard_for_paste(cx);
                        match chat_actions::clipboard_paste::decide_paste(snapshot.has_image, snapshot.text.as_deref())
                        {
                            chat_actions::clipboard_paste::PasteDecision::PasteImage => {
                                if self.state.detail.is_none()
                                    && let Some(img) = snapshot.image
                                {
                                    self.attach_pasted_clipboard_image(img, cx);
                                }
                            }
                            chat_actions::clipboard_paste::PasteDecision::PasteText => {
                                if let Some(text) = snapshot.text {
                                    window.defer(cx, move |window, cx| {
                                        target.update(cx, |i, cx| i.insert_text(&text, window, cx))
                                    });
                                }
                            }
                            chat_actions::clipboard_paste::PasteDecision::Nothing => {}
                        }
                    }
                }
                cx.stop_propagation();
                cx.notify();
            }
        }
    }
    fn update_scrolled_flag(&mut self) {
        let chat_near_bottom = if self.state.tab == Tab::Chat && self.state.lane != ChatLane::Tasks {
            let handle = if self.state.lane == ChatLane::Trajectory { &self.traj_scroll } else { &self.chat_scroll };
            let max_y: f32 = handle.max_offset().y.into();
            let cur_y: f32 = (-handle.offset().y).into();
            self.state.chat_pinned || max_y <= 1.0 || (max_y - cur_y) <= 96.0
        } else {
            true
        };
        let page_scroll_top_px: f32 = (-self.page_scroll.offset().y).into();
        self.state.scrolled =
            header::compute_scrolled(self.state.tab, self.state.lane, chat_near_bottom, page_scroll_top_px);
    }
    fn voice_callbar(&self, absolute: bool, wide_margins: bool, cx: &mut Context<Self>) -> Div {
        let el = if absolute { div().absolute().left_0().right_0().bottom_0().pt(px(28.0)) } else { div().flex_none() };
        el.mx(px(if wide_margins { 24.0 } else { 0.0 })).child(views::chat::render_voice_callbar(self, cx))
    }
    pub(crate) fn clear_before_close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(h) = self.stream_abort.take() {
            h.abort();
        }
        if let Some(client) = self.client.clone() {
            self.runtime.report_presence(client, "hidden", false);
        }
        self.image_cache.update(cx, |cache, cx| cache.clear(window, cx));
        self.media_inflight.clear();
        crate::memory::clear_window_caches(window, cx);
    }
}

impl Render for SeimeiApp {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        crate::memory::drain_dropped_render_images(window, cx);
        if crate::smooth_scroll::has_active() {
            crate::smooth_scroll::wake_pump(cx);
        }
        if self.theme_dirty {
            self.theme_dirty = false;
            self.theme = SeimeiTheme::resolve_for_app(
                &self.prefs,
                self.state.server_theme.as_ref(),
                self.state.phone_seed.as_ref(),
                window.appearance(),
            );
            self.sync_input_colors(cx);
        }
        if self.window_title_dirty {
            self.window_title_dirty = false;
            window.set_window_title(&self.state.brand);
        }
        if self.pending_search_focus && self.state.authenticated && self.state.tab == Tab::Search {
            self.pending_search_focus = false;
            let fh = self.search_input.read(cx).focus_handle(cx);
            window.focus(&fh, cx);
        }

        let viewport = window.viewport_size();
        let width: f32 = viewport.width.into();
        let is_rail = width >= header::RAIL_BREAKPOINT_PX;
        let wide_margins = header::has_wide_margins(width);
        let theme = self.theme.clone();

        if is_rail && !self.last_was_rail {
            drawer::maybe_refresh_watches_throttled(self, cx);
        }
        self.last_was_rail = is_rail;

        // Drive `state.scrolled` (`body.lifted`) from active Chat/Trajectory scroll offset
        self.update_scrolled_flag();

        let sheet_z = self.state.sheet.as_ref().map(views::overlay_z_order_for_sheet);
        let overlay_layer = OverlayFocus::layer_for_stack(
            self.state.confirm.is_some(),
            sheet_z == Some(TopOverlay::TableOrChart),
            self.state.lightbox.is_some(),
            sheet_z == Some(TopOverlay::Artifact),
            sheet_z == Some(TopOverlay::Sheet),
            !is_rail && self.state.drawer_open,
        );
        self.overlay_focus.sync(overlay_layer, &self.root_focus, window, cx);

        crate::components::markdown::set_root_focus(self.root_focus.clone());

        let mut root = div()
            .id("seimei-root")
            .relative()
            .size_full()
            .bg(theme.surface)
            .text_color(theme.text)
            .font(sans_font())
            .text_size(px(14.0))
            .track_focus(&self.root_focus)
            .capture_key_down(cx.listener(Self::handle_root_capture_key_down))
            .on_key_down(cx.listener(Self::handle_root_key_down));

        if !self.state.authenticated {
            return gpui::image_cache(self.image_cache.clone())
                .size_full()
                .child(root.child(views::login::render_login_with_window(self, window, cx)));
        }

        let voice_call_active = self.state.voice_call.as_ref().is_some_and(|v| v.active);
        let chat_shows_callbar =
            self.state.tab == Tab::Chat && self.state.lane != ChatLane::Tasks && self.state.detail.is_none();

        let content_pane = div()
            .relative()
            .flex_1()
            .min_w_0()
            .h_full()
            .flex()
            .flex_col()
            .bg(theme.surface)
            // Omit occluded header and active screen while the full-screen detail overlay covers the pane.
            .when(self.state.detail.is_none(), |el| {
                el.child(header::render_header_responsive(self, viewport, cx))
                    .child(self.screen_view.clone())
                    .when(voice_call_active && !chat_shows_callbar, |el| {
                        el.child(self.voice_callbar(false, wide_margins, cx))
                    })
            })
            .when(self.state.detail.is_some(), |el| el.child(self.detail_overlay_view.clone()))
            .when(voice_call_active && self.state.detail.is_some(), |el| {
                el.child(self.voice_callbar(true, wide_margins, cx))
            });

        let shell = div()
            .size_full()
            .flex()
            .flex_row()
            .when(is_rail, |el| el.child(self.rail_view.clone()))
            .child(content_pane);

        // Mount scroll pump before the shell so smooth-scroll offsets advance before ActiveScreenView lays out.
        root = root.child(self.scroll_pump_view.clone()).child(shell);

        if self.state.palette_open && !self.has_palette_modal(is_rail) {
            root = root.child(views::palette::render_command_palette(self, is_rail, cx));
        }

        // Floating right-click context menus mounted at root so window cursor coordinates align regardless of sidebar/header offsets.
        if let Some(detail) = &self.state.detail {
            if let Some(menu) = &detail.detail_context_menu {
                root = root.child(views::agents::render_detail_context_menu(self, menu, viewport, cx));
            }
        } else if self.state.tab == Tab::Chat && self.state.lane != ChatLane::Tasks {
            if let Some(menu) = &self.state.chat_context_menu {
                let is_traj = self.state.lane == ChatLane::Trajectory;
                root = root.child(views::chat::render_message_context_menu(menu, is_traj, viewport, &theme, cx));
            }
        } else if matches!(self.state.tab, Tab::Agents | Tab::Threads)
            && let Some(menu) = &self.state.agent_row_menu
        {
            root = root.child(views::threads::render_row_context_menu(self, menu, viewport, cx));
        }

        // Stackable overlay z-order (`drawer -> sheet -> artifact -> lightbox -> table/chart -> confirm`).
        if !is_rail && self.state.drawer_open {
            root = root.child(drawer::render_modal_drawer_focused(self, &self.overlay_focus.drawer, width, cx));
        }

        if let Some(sheet) = &self.state.sheet
            && matches!(views::overlay_z_order_for_sheet(sheet), TopOverlay::Sheet | TopOverlay::Artifact)
        {
            let fh = if views::overlay_z_order_for_sheet(sheet) == TopOverlay::Artifact {
                &self.overlay_focus.artifact
            } else {
                &self.overlay_focus.sheet
            };
            root = root.child(views::render_sheet_focused(self, sheet, Some(fh), window, cx));
        }

        if let Some(lb) = &self.state.lightbox {
            root = root.child(
                views::secondary::render_lightbox_with_window(self, lb, window, cx)
                    .track_focus(&self.overlay_focus.lightbox)
                    .on_key_down(cx.listener(|app, ev: &KeyDownEvent, _, cx| {
                        if ev.keystroke.key.as_str() == "escape" {
                            cx.stop_propagation();
                            app.state.lightbox = None;
                            cx.notify();
                            return;
                        }
                        cx.stop_propagation();
                    })),
            );
        }

        if let Some(sheet) = &self.state.sheet
            && views::overlay_z_order_for_sheet(sheet) == TopOverlay::TableOrChart
        {
            root = root.child(views::render_sheet_focused(
                self,
                sheet,
                Some(&self.overlay_focus.table_or_chart),
                window,
                cx,
            ));
        }

        if let Some(confirm) = self.state.confirm.clone() {
            let weak_cancel = cx.entity().downgrade();
            let weak_confirm = cx.entity().downgrade();
            root = root.child(confirm_dialog_view_responsive(
                confirm,
                Some(width),
                &theme,
                &self.overlay_focus.confirm,
                move |_, cx| {
                    let _ = weak_cancel.update(cx, |app, cx| {
                        app.state.confirm = None;
                        cx.notify();
                    });
                },
                move |_, cx| {
                    let _ = weak_confirm.update(cx, |app, cx| {
                        if let Some(c) = app.state.confirm.clone() {
                            app.run_confirm_action(c.action, cx);
                        }
                    });
                },
            ));
        }

        if let Some(snack) = self.state.snack.clone() {
            let has_composer =
                self.state.detail.is_some() || (self.state.tab == Tab::Chat && self.state.lane != ChatLane::Tasks);
            let bottom_px = snackbar_bottom_offset(has_composer, None, voice_call_active);
            root = root.child(snackbar_view_positioned(
                snack,
                bottom_px,
                Some(width),
                is_rail,
                true,
                &theme,
                cx.listener(|app, _, _, cx| {
                    if app.handle_detail_snack_action(cx) {
                        return;
                    }
                    let snack_snap = app.state.snack.take();
                    if let Some(undo) = snack_snap.as_ref().and_then(|s| s.undo_task.clone()) {
                        app.tick_task_with_undo(undo.0, undo.1, false, cx);
                    } else if snack_snap.as_ref().and_then(|s| s.action_label.as_deref()) == Some("Show") {
                        app.show_home_chat(cx);
                    } else {
                        cx.notify();
                    }
                }),
                cx.listener(|app, _, _, cx| {
                    app.state.snack = None;
                    cx.notify();
                }),
            ));
        }

        gpui::image_cache(self.image_cache.clone()).size_full().child(root.child(crate::smooth_scroll::capture_layer()))
    }
}

pub(super) fn merge_json_object(target: &mut Value, patch: Value) {
    match (target, patch) {
        (Value::Object(dst), Value::Object(src)) => {
            for (k, v) in src {
                if !v.is_null() {
                    dst.insert(k, v);
                }
            }
        }
        (dst, src) => *dst = src,
    }
}

pub fn local_image_api_path(path: &str) -> String {
    let enc: String = url::form_urlencoded::byte_serialize(path.as_bytes()).collect();
    format!("api/local?raw=1&path={enc}")
}

/// Local image URL with `?w=thumb`, matching `/api/files/{f}?w=thumb` for chat images.
pub fn local_image_thumb_api_path(path: &str) -> String {
    let enc: String = url::form_urlencoded::byte_serialize(path.as_bytes()).collect();
    format!("api/local?raw=1&w=thumb&path={enc}")
}

fn media_cache_filename(key: &str) -> String {
    let mut h = DefaultHasher::new();
    key.hash(&mut h);
    let digest = h.finish();
    let base = key.split('?').next().unwrap_or(key);
    let ext = base
        .rsplit('.')
        .next()
        .filter(|e| e.len() <= 5 && e.chars().all(|c| c.is_ascii_alphanumeric()))
        .unwrap_or("img");
    format!("{digest:016x}.{ext}")
}

fn collect_inline_local_images(inlines: &[seimei_client::markdown::Inline], out: &mut Vec<String>) {
    use seimei_client::markdown::Inline;
    for item in inlines {
        match item {
            Inline::LocalImage { path, .. } if !path.is_empty() => out.push(local_image_thumb_api_path(path)),
            Inline::Strong(v) | Inline::Em(v) | Inline::Strike(v) => collect_inline_local_images(v, out),
            _ => {}
        }
    }
}

fn collect_block_local_images(blocks: &[seimei_client::markdown::Block], out: &mut Vec<String>) {
    use seimei_client::markdown::Block;
    for b in blocks {
        match b {
            Block::Paragraph(v) | Block::Heading { content: v, .. } => collect_inline_local_images(v, out),
            Block::Blockquote(inner) => collect_block_local_images(inner, out),
            Block::List { items, .. } => {
                for item in items {
                    collect_block_local_images(item, out);
                }
            }
            Block::Table { headers, rows } => {
                for h in headers {
                    collect_inline_local_images(h, out);
                }
                for r in rows {
                    for c in r {
                        collect_inline_local_images(c, out);
                    }
                }
            }
            _ => {}
        }
    }
}

pub(super) fn collect_event_images(events: &[EventRecord]) -> Vec<String> {
    let mut imgs = Vec::new();
    for ev in events {
        if ev.kind == "image"
            && let Some(f) = ev.str_field("file")
        {
            imgs.push(format!("api/files/{f}?w=thumb"));
        }
        if let Some(arr) = ev.extra.get("images").and_then(Value::as_array) {
            for n in arr.iter().filter_map(Value::as_str) {
                imgs.push(format!("api/files/{n}?w=thumb"));
            }
        }
        if let Some(atts) = ev.extra.get("attachments").and_then(Value::as_array) {
            for a in atts {
                if a["kind"].as_str() == Some("image")
                    && let Some(p) = a["path"].as_str()
                    && !p.is_empty()
                {
                    imgs.push(local_image_thumb_api_path(p));
                }
            }
        }
        if matches!(ev.kind.as_str(), "assistant" | "worker")
            && let Some(text) = ev.text.as_deref()
            && text.contains("![")
        {
            let blocks = seimei_client::markdown::parse_markdown(text, false);
            collect_block_local_images(&blocks, &mut imgs);
        }
    }
    imgs
}

#[cfg(test)]
mod tests {
    use gpui::{Focusable, ScrollDelta, ScrollWheelEvent, TestApp, TouchPhase, point, px};
    use seimei_client::models::{ConfigResponse, EventRecord, SlashCommand};

    use super::*;
    use crate::state::{ActiveSheet, ConfirmAction, ConfirmDialog, DetailKind, DetailPageState};

    static WINDOW_TEST_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

    struct TempDir(PathBuf);

    impl TempDir {
        fn new(tag: &str) -> Self {
            let dir = std::env::temp_dir().join(format!("seimei-gpui-{tag}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            let _ = std::fs::create_dir_all(&dir);
            Self(dir)
        }
        fn as_path(&self) -> &std::path::Path {
            &self.0
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn open_app(
        cx: &mut TestApp,
        dir: &std::path::Path,
        freeze_motion: bool,
        init: impl FnOnce(&mut SeimeiApp, &mut gpui::Window, &mut gpui::Context<SeimeiApp>),
    ) -> gpui::TestAppWindow<SeimeiApp> {
        let data_dir = dir.to_path_buf();
        cx.open_window(move |window, cx| {
            let mut app = SeimeiApp::new(
                LaunchConfig { data_dir: Some(data_dir), freeze_motion, ..Default::default() },
                window,
                cx,
            );
            init(&mut app, window, cx);
            app
        })
    }

    fn ready_chat(app: &mut SeimeiApp) {
        app.state.authenticated = true;
        app.state.online = true;
        app.state.connecting = false;
        app.state.tab = Tab::Chat;
        app.state.lane = ChatLane::Chat;
    }

    fn detail_page(kind: DetailKind, meta: serde_json::Value) -> DetailPageState {
        DetailPageState::new(kind, false, meta)
    }

    fn event(id: u64, t: f64, kind: &str, text: impl Into<String>) -> EventRecord {
        EventRecord::from_value(serde_json::json!({ "id": id, "t": t, "type": kind, "text": text.into() }))
            .expect("valid event")
    }

    fn msg(id: u64, kind: &str, text: impl Into<String>) -> EventRecord {
        event(id, 1700000000.0 + id as f64, kind, text)
    }

    fn event_extra(id: u64, t: f64, kind: &str, extra: serde_json::Value) -> EventRecord {
        let mut v = serde_json::json!({ "id": id, "t": t, "type": kind });
        if let (Some(obj), serde_json::Value::Object(extra)) = (v.as_object_mut(), extra) {
            obj.extend(extra);
        }
        EventRecord::from_value(v).expect("valid event")
    }

    fn push_live_event(app: &mut SeimeiApp, ev: EventRecord, cx: &mut gpui::Context<SeimeiApp>) {
        app.state.events.push(ev.clone());
        app.state.last_id = ev.id;
        app.state.events_rev = app.state.events_rev.wrapping_add(1);
        app.on_chat_event_added(&ev, false, cx);
        cx.notify();
    }

    fn wheel(x: f32, y: f32, dy: f32) -> ScrollWheelEvent {
        wheel_delta(x, y, ScrollDelta::Lines(point(0.0, dy)))
    }

    fn wheel_delta(x: f32, y: f32, delta: ScrollDelta) -> ScrollWheelEvent {
        ScrollWheelEvent {
            position: point(px(x), px(y)),
            delta,
            modifiers: Default::default(),
            touch_phase: TouchPhase::Moved,
        }
    }

    fn type_keys<'a>(win: &mut gpui::TestAppWindow<SeimeiApp>, keys: impl IntoIterator<Item = &'a str>) {
        for k in keys {
            win.simulate_keystroke(k);
        }
    }

    fn focus_input(input: &Entity<TextInput>, window: &mut gpui::Window, cx: &mut gpui::Context<SeimeiApp>) {
        let fh = input.read(cx).focus_handle(cx);
        window.focus(&fh, cx);
    }

    fn tick(win: &mut gpui::TestAppWindow<SeimeiApp>, cx: &mut TestApp, ms: u64) {
        cx.background_executor().advance_clock(Duration::from_millis(ms));
        cx.run_until_parked();
        win.draw();
    }

    fn frames(win: &mut gpui::TestAppWindow<SeimeiApp>, cx: &mut TestApp, count: usize, ms: u64) {
        for _ in 0..count {
            tick(win, cx, ms);
        }
    }

    fn scroll_tick(
        win: &mut gpui::TestAppWindow<SeimeiApp>,
        cx: &mut TestApp,
        clock: &crate::smooth_scroll::TestClockGuard,
    ) {
        clock.advance(Duration::from_millis(16));
        cx.run_until_parked();
        win.draw();
    }

    fn settle_scroll(
        win: &mut gpui::TestAppWindow<SeimeiApp>,
        cx: &mut TestApp,
        clock: &crate::smooth_scroll::TestClockGuard,
        frames: usize,
    ) {
        for _ in 0..frames {
            scroll_tick(win, cx, clock);
            if !crate::smooth_scroll::has_active() {
                break;
            }
        }
    }

    fn running_worker(id: &str, name: &str) -> seimei_client::models::WorkerInfo {
        seimei_client::models::WorkerInfo {
            id: id.into(),
            name: name.into(),
            state: "running".into(),
            ..Default::default()
        }
    }

    fn tool_event(id: u64, t: f64, tool: &str, summary: &str) -> EventRecord {
        EventRecord::from_value(serde_json::json!({
            "id": id, "t": t, "type": "tool", "tool": tool, "summary": summary
        }))
        .expect("valid tool event")
    }

    fn drag(win: &mut gpui::TestAppWindow<SeimeiApp>, cx: &mut TestApp, x: f32, y: f32) {
        let pos = point(px(x), px(y));
        let end = point(px(x + 40.0), px(y + 10.0));
        win.simulate_event(gpui::MouseMoveEvent { position: pos, pressed_button: None, modifiers: Default::default() });
        tick(win, cx, 35);
        win.simulate_event(gpui::MouseDownEvent {
            button: gpui::MouseButton::Left,
            position: pos,
            modifiers: Default::default(),
            click_count: 1,
            first_mouse: false,
        });
        win.simulate_event(gpui::MouseMoveEvent {
            position: end,
            pressed_button: Some(gpui::MouseButton::Left),
            modifiers: Default::default(),
        });
        win.simulate_event(gpui::MouseUpEvent {
            button: gpui::MouseButton::Left,
            position: end,
            modifiers: Default::default(),
            click_count: 1,
        });
        tick(win, cx, 35);
    }

    fn drag_between(
        win: &mut gpui::TestAppWindow<SeimeiApp>,
        start: gpui::Point<gpui::Pixels>,
        end: gpui::Point<gpui::Pixels>,
    ) {
        win.simulate_event(gpui::MouseMoveEvent {
            position: start,
            pressed_button: None,
            modifiers: Default::default(),
        });
        win.simulate_event(gpui::MouseDownEvent {
            button: gpui::MouseButton::Left,
            position: start,
            modifiers: Default::default(),
            click_count: 1,
            first_mouse: false,
        });
        win.simulate_event(gpui::MouseMoveEvent {
            position: end,
            pressed_button: Some(gpui::MouseButton::Left),
            modifiers: Default::default(),
        });
        win.simulate_event(gpui::MouseUpEvent {
            button: gpui::MouseButton::Left,
            position: end,
            modifiers: Default::default(),
            click_count: 1,
        });
    }

    #[test]
    fn random_keyboard_inputs_and_scrolling_across_screens_never_panic() {
        let mut cx = TestApp::new();
        let tmp = TempDir::new("keytest");
        let mut win = open_app(&mut cx, tmp.as_path(), true, |app, _, _| {
            assert!(app.client.is_none(), "offline test must not connect to a paired server");
            assert!(app.device_session.is_none(), "offline test must not load a real device pairing");
            ready_chat(app);
            app.state.commands = vec![
                SlashCommand { name: "help".into(), summary: "Show help".into(), args: String::new() },
                SlashCommand { name: "clear".into(), summary: "Clear".into(), args: String::new() },
            ];
            for i in 1..=25u64 {
                let kind = if i % 2 == 0 { "assistant" } else { "user" };
                app.state.events.push(msg(
                    i,
                    kind,
                    format!("Message {i} with enough content to fill the viewport nicely."),
                ));
            }
            app.state.events_rev = 1;
        });
        let keys = concat!(
            "a b shift-z 1 space / h e l p down up tab escape backspace delete left right home end ",
            "shift-enter enter ctrl-a ctrl-c ctrl-x ctrl-v ctrl-z ctrl-y ctrl-shift-z alt-x f1 f12 ctrl-alt-shift-escape"
        );
        win.draw();
        type_keys(&mut win, keys.split_whitespace());
        win.simulate_input("\u{3053}\u{3093}\u{306b}\u{3061}\u{306f} \u{1F680}");
        win.simulate_keystroke("backspace");
        win.simulate_keystroke("enter");
        win.update(|app, _, _| app.chat_scroll.scroll_to_bottom());
        win.draw();
        for delta in [
            ScrollDelta::Lines(point(0.0, -3.0)),
            ScrollDelta::Lines(point(0.0, -3.0)),
            ScrollDelta::Lines(point(0.0, 3.0)),
            ScrollDelta::Pixels(point(px(0.0), px(-20.0))),
        ] {
            win.simulate_event(wheel_delta(300.0, 300.0, delta));
            win.draw();
        }
        win.update(|app, window, cx| {
            app.state.detail = Some(detail_page(DetailKind::Thread("t1".into()), serde_json::json!({ "name": "T" })));
            focus_input(&app.detail_composer_input, window, cx);
            cx.notify();
        });
        win.draw();
        type_keys(&mut win, keys.split_whitespace());
        win.update(|app, window, cx| {
            app.state.detail = None;
            app.state.authenticated = false;
            app.state.auth_mode = AuthScreenMode::Password;
            focus_input(&app.login_password_input, window, cx);
            cx.notify();
        });
        win.draw();
        type_keys(&mut win, "p w tab a enter escape backspace".split_whitespace());
        win.update(|app, window, cx| {
            app.state.auth_mode = AuthScreenMode::Pair;
            focus_input(&app.login_code_input, window, cx);
            cx.notify();
        });
        win.draw();
        type_keys(&mut win, "1 2 tab x enter escape".split_whitespace());
        for tab in
            [Tab::Chat, Tab::Agents, Tab::Threads, Tab::Usage, Tab::Search, Tab::Watches, Tab::Files, Tab::Settings]
        {
            win.update(|app, _, cx| {
                app.state.authenticated = true;
                app.state.tab = tab;
                cx.notify();
            });
            win.draw();
            type_keys(&mut win, "a tab down enter escape".split_whitespace());
        }
        win.update(|app, window, cx| {
            app.state.sheet = Some(ActiveSheet::ThemePicker);
            focus_input(&app.seed_input, window, cx);
            cx.notify();
        });
        win.draw();
        type_keys(&mut win, "# 1 2 3 4 5 6 enter escape".split_whitespace());
        win.update(|app, window, cx| {
            app.state.config_resp = Some(ConfigResponse {
                config: serde_json::json!({}),
                toml: "[server]\nport = 8417\n".into(),
                meta: serde_json::json!({}),
                ..Default::default()
            });
            app.state.config_mode_raw = true;
            app.state.sheet = Some(ActiveSheet::ServerConfig);
            focus_input(&app.config_toml_input, window, cx);
            cx.notify();
        });
        win.draw();
        type_keys(&mut win, "a shift-enter b backspace ctrl-z escape".split_whitespace());
        win.update(|app, _, cx| {
            app.state.sheet = None;
            app.state.confirm = Some(ConfirmDialog {
                headline: "Test?".into(),
                body: "Body".into(),
                confirm_label: "OK".into(),
                danger: false,
                action: ConfirmAction::Logout,
            });
            cx.notify();
        });
        win.draw();
        type_keys(&mut win, "a tab escape".split_whitespace());
    }

    #[test]
    fn live_motion_stop_turn_and_copy_paste_never_panic() {
        let _guard = WINDOW_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let _motion = crate::motion::TestReducedMotionGuard::new(false);
        let mut cx = TestApp::new();
        let tmp = TempDir::new("crashtest");
        let mut win = open_app(&mut cx, tmp.as_path(), false, |app, _, _| {
            assert!(app.client.is_none(), "offline test must not connect to a paired server");
            assert!(app.device_session.is_none(), "offline test must not load a real device pairing");
            ready_chat(app);
            app.state.session.busy = true;
            app.state.workers.push(running_worker("w1", "worker-a"));
            app.state.workers.push(running_worker("w2", "worker-b"));
            for i in 1..=30u64 {
                let kind = if i % 2 == 0 { "assistant" } else { "user" };
                app.state.events.push(msg(i, kind, format!("Prompt {i}: hello world with `code` and **bold** text.")));
            }
            app.state.events_rev = 1;
        });
        frames(&mut win, &mut cx, 5, 40);
        win.update(|app, _, cx| {
            app.state.stop_pending = true;
            cx.notify();
        });
        frames(&mut win, &mut cx, 5, 40);
        win.update(|app, _, cx| {
            app.state.session.busy = false;
            app.state.stop_pending = false;
            app.on_chat_state_updated(true, cx);
            cx.notify();
        });
        frames(&mut win, &mut cx, 5, 40);
        win.update(|app, window, cx| {
            app.state.session.busy = true;
            cx.write_to_clipboard(gpui::ClipboardItem::new_string(
                "pasted prompt caf\u{00E9} \u{2014} \u{1F680}\nsecond line\nthird line".into(),
            ));
            focus_input(&app.composer_input, window, cx);
            cx.notify();
        });
        win.draw();
        tick(&mut win, &mut cx, 40);
        type_keys(&mut win, "ctrl-v up down home end".split_whitespace());
        win.draw();
        tick(&mut win, &mut cx, 40);
        type_keys(&mut win, "ctrl-a ctrl-c ctrl-v".split_whitespace());
        win.draw();
        win.simulate_event(wheel(400.0, 300.0, 3.0));
        frames(&mut win, &mut cx, 10, 20);
        for kind in [DetailKind::Worker("w1".into()), DetailKind::Thread("t1".into()), DetailKind::Session(1234)] {
            win.update(|app, window, cx| {
                let mut d =
                    detail_page(kind, serde_json::json!({ "name": "agent", "state": "running", "status": "busy" }));
                d.events.push(event(1, 1700000001.0, "user", "do the thing caf\u{00E9} \u{2014} \u{1F680}"));
                d.events.push(tool_event(2, 1700000002.0, "Bash", "running tests"));
                d.stop_pending = true;
                app.state.detail = Some(d);
                focus_input(&app.detail_composer_input, window, cx);
                cx.notify();
            });
            frames(&mut win, &mut cx, 4, 40);
            type_keys(&mut win, "ctrl-v ctrl-a ctrl-c ctrl-v".split_whitespace());
            win.update(|app, _, cx| {
                if let Some(d) = &mut app.state.detail {
                    d.stop_pending = false;
                    d.meta["state"] = serde_json::json!("idle");
                }
                cx.notify();
            });
            frames(&mut win, &mut cx, 3, 40);
        }
        win.update(|app, window, cx| {
            app.state.detail = None;
            app.state.session.busy = true;
            app.composer_input.update(cx, |i, cx| i.clear(cx));
            app.state.chat_context_menu = Some(crate::state::MessageContextMenu {
                event_id: 1,
                text: "copied prompt".into(),
                x: 200.0,
                y: 200.0,
                can_reply: true,
                can_quote_side: false,
            });
            window.focus(&app.root_focus, cx);
            cx.notify();
        });
        win.draw();
        win.update(|app, _, cx| {
            cx.write_to_clipboard(gpui::ClipboardItem::new_string("copied prompt".into()));
            app.state.chat_context_menu = None;
            cx.notify();
        });
        win.draw();
        win.simulate_keystroke("ctrl-v");
        tick(&mut win, &mut cx, 40);
        win.update(|app, _, cx| {
            app.state.session.busy = true;
            app.state.stop_pending = true;
            app.composer_input.update(cx, |i, cx| i.clear(cx));
            app.state.events.push(
                EventRecord::from_value(serde_json::json!({
                    "id": 99,
                    "t": 1700000099.0,
                    "type": "tool",
                    "tool": "Bash",
                    "summary": "cargo test"
                }))
                .unwrap(),
            );
            app.state.events_rev += 1;
            cx.notify();
        });
        frames(&mut win, &mut cx, 6, 40);
        for step in 0..10 {
            let x = 100.0 + (step as f32) * 80.0;
            let y = 100.0 + (step as f32) * 50.0;
            drag(&mut win, &mut cx, x, y);
        }
    }

    #[test]
    fn smooth_scroll_does_not_double_step_or_rubber_band_in_virtualized_chat() {
        let _guard = WINDOW_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let _motion = crate::motion::TestReducedMotionGuard::new(false);
        crate::smooth_scroll::clear_caches();
        crate::views::chat::clear_caches();
        let clock = crate::smooth_scroll::TestClockGuard::new();
        let mut cx = TestApp::new();
        let tmp = TempDir::new("scroll-reg");
        let mut win = open_app(&mut cx, tmp.as_path(), false, |app, _, _| {
            ready_chat(app);
            for i in 1..=70u64 {
                let body = if i % 2 == 0 {
                    format!(
                        "## Section {i}\n\n{}\n\n```rust\n{}\n```",
                        "Detailed assistant output line. ".repeat(20),
                        "let x = 42;\n".repeat(10),
                    )
                } else {
                    format!("User message {i}")
                };
                let kind = if i % 2 == 0 { "assistant" } else { "user" };
                app.state.events.push(msg(i, kind, body));
            }
            app.state.events_rev = 1;
            app.chat_scroll.scroll_to_bottom();
        });
        win.draw();
        win.draw();
        let initial_off_y: f32 = win.update(|app, _, _| app.chat_scroll.offset().y.into());
        assert!(initial_off_y < -500.0, "expected chat to start scrolled to bottom, got {initial_off_y}");
        win.simulate_event(wheel(600.0, 400.0, 3.0));
        let off_after_ev1: f32 = win.update(|app, _, _| app.chat_scroll.offset().y.into());
        let step1 = off_after_ev1 - initial_off_y;
        assert!(step1 > 20.0 && step1 < 55.0, "first wheel step={step1}");
        win.simulate_event(wheel(600.0, 400.0, 3.0));
        let off_after_ev2: f32 = win.update(|app, _, _| app.chat_scroll.offset().y.into());
        let step2 = off_after_ev2 - off_after_ev1;
        assert!((0.0..120.0).contains(&step2), "rapid second wheel step={step2}");
        win.update(|app, _, _| {
            app.on_chat_delta_received(false);
            assert!(!app.state.chat_pinned, "streaming delta must not re-pin during upward scroll");
        });
        settle_scroll(&mut win, &mut cx, &clock, 40);
        assert!(!crate::smooth_scroll::has_active(), "expected upward glide to settle within 40 frames");
        let (max_after, off_after) =
            win.update(|app, _, _| (f32::from(app.chat_scroll.max_offset().y), f32::from(app.chat_scroll.offset().y)));
        assert!(max_after + off_after > 200.0, "upward glide max={max_after} off={off_after}");
        win.draw();
        win.update(|app, _, _| {
            crate::smooth_scroll::animate_to_bottom(crate::smooth_scroll::CHAT, &app.chat_scroll);
        });
        assert!(crate::smooth_scroll::has_active());
        settle_scroll(&mut win, &mut cx, &clock, 40);
        let (max_end, off_end) =
            win.update(|app, _, _| (f32::from(app.chat_scroll.max_offset().y), f32::from(app.chat_scroll.offset().y)));
        assert!((max_end + off_end).abs() <= 2.0, "settle max={max_end} off={off_end}");
    }

    #[test]
    fn drag_select_and_ctrl_c_copy_works_in_chat_and_detail_views() {
        let _guard = WINDOW_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let mut cx = TestApp::new();
        let tmp = TempDir::new("copytest");
        let mut win = open_app(&mut cx, tmp.as_path(), true, |app, _, _| {
            ready_chat(app);
            app.state.events.push(event(1, 1700000001.0, "user", "User selectable message alpha beta"));
            app.state.events.push(event(
                2,
                1700000002.0,
                "assistant",
                "Assistant paragraph hello world\n\n```rust\nlet answer = 42;\n```",
            ));
            app.state.events.push(event_extra(
                3,
                1700000003.0,
                "approval",
                serde_json::json!({
                    "aid": "a-copy-1", "action": "command", "title": "Run check", "detail": "cargo test --workspace"
                }),
            ));
            app.state.events_rev = 1;
        });
        let drag_and_copy = |win: &mut gpui::TestAppWindow<SeimeiApp>,
                             key: &str,
                             focus_composer: bool,
                             shortcut: &str|
         -> String {
            win.draw();
            let bounds = crate::components::markdown::test_text_bounds(key)
                .unwrap_or_else(|| panic!("expected selectable text bounds for key '{key}'"));
            assert!(bounds.size.width > px(10.0) && bounds.size.height > px(10.0));
            let start = point(bounds.origin.x + px(4.0), bounds.origin.y + px(8.0));
            let end = point(bounds.origin.x + bounds.size.width.min(px(160.0)), bounds.origin.y + px(8.0));
            win.update(|app, window, cx| {
                cx.write_to_clipboard(gpui::ClipboardItem::new_string(String::new()));
                let fh =
                    if focus_composer { app.composer_input.read(cx).focus_handle(cx) } else { app.root_focus.clone() };
                window.focus(&fh, cx);
            });
            win.draw();
            drag_between(win, start, end);
            win.draw();
            let (owner, selected) = crate::components::markdown::test_active_selection()
                .unwrap_or_else(|| panic!("expected non-empty selection for key '{key}'"));
            assert_eq!(owner, key);
            assert!(!selected.is_empty(), "selection text must be non-empty for '{key}'");
            let root_focused = win.update(|app, window, _| app.root_focus.is_focused(window));
            assert!(root_focused, "drag selection should focus root for '{key}'");
            if focus_composer {
                win.update(|app, window, cx| {
                    focus_input(&app.composer_input, window, cx);
                });
                win.draw();
            }
            win.simulate_keystroke(shortcut);
            let clip = win.read(|_, cx| cx.read_from_clipboard().and_then(|item| item.text())).unwrap_or_default();
            assert_eq!(
                clip, selected,
                "{shortcut} failed for key '{key}' (focus_composer={focus_composer}): selected={selected:?}, clip={clip:?}"
            );
            clip
        };
        let a_unfocused = drag_and_copy(&mut win, "ev-2-b0", false, "ctrl-c");
        assert!(a_unfocused.contains("Assistant"), "unexpected assistant slice: {a_unfocused:?}");
        assert!(!win.read(|app, _| app.is_timestamp_expanded(2)), "drag selection must not toggle message timestamp");
        let a_focused = drag_and_copy(&mut win, "ev-2-b0", true, "ctrl-c");
        assert_eq!(a_focused, a_unfocused);
        let a_shift = drag_and_copy(&mut win, "ev-2-b0", false, "ctrl-shift-c");
        assert_eq!(a_shift, a_unfocused);
        let c_unfocused = drag_and_copy(&mut win, "code-txt-ev-2-b1", false, "ctrl-c");
        assert!(c_unfocused.contains("answer") || c_unfocused.contains("let"), "bad code slice: {c_unfocused:?}");
        let c_focused = drag_and_copy(&mut win, "code-txt-ev-2-b1", true, "ctrl-c");
        assert_eq!(c_focused, c_unfocused);
        let u_unfocused = drag_and_copy(&mut win, "u-msg-txt-1", false, "ctrl-c");
        assert!(u_unfocused.contains("User"), "unexpected user slice: {u_unfocused:?}");
        assert!(!win.read(|app, _| app.is_timestamp_expanded(1)), "drag must not toggle user timestamp");
        let u_focused = drag_and_copy(&mut win, "u-msg-txt-1", true, "ctrl-c");
        assert_eq!(u_focused, u_unfocused);
        win.update(|app, _, _| app.chat_scroll.scroll_to_bottom());
        win.draw();
        let appr_copy = drag_and_copy(&mut win, "chat-appr-det-3", false, "ctrl-c");
        assert!(appr_copy.contains("cargo"), "unexpected approval slice: {appr_copy:?}");
        win.simulate_keystroke("escape");
        win.draw();
        assert!(crate::components::markdown::test_active_selection().is_none());
        win.update(|app, window, cx| {
            app.composer_input.update(cx, |inp, cx| {
                inp.set_value("composer text", cx);
                inp.select_all(cx);
            });
            focus_input(&app.composer_input, window, cx);
        });
        win.draw();
        win.simulate_keystroke("ctrl-c");
        let comp_clip = win.read(|_, cx| cx.read_from_clipboard().and_then(|item| item.text())).unwrap_or_default();
        assert_eq!(comp_clip, "composer text");
        win.update(|app, window, cx| {
            let mut d = detail_page(
                DetailKind::Worker("w-copy".into()),
                serde_json::json!({ "name": "CopyWorker", "state": "idle" }),
            );
            d.events.push(event(10, 1700000010.0, "user", "Detail user prompt text"));
            d.events.push(event(11, 1700000011.0, "assistant", "Detail assistant reply text"));
            app.state.detail = Some(d);
            window.focus(&app.root_focus, cx);
            cx.notify();
        });
        let du = drag_and_copy(&mut win, "det-ubub-txt-10", false, "ctrl-c");
        assert!(du.contains("Detail"), "unexpected detail user slice: {du:?}");
        let da = drag_and_copy(&mut win, "det-11-b0", false, "ctrl-c");
        assert!(da.contains("Detail"), "unexpected detail assistant slice: {da:?}");
    }

    #[test]
    fn table_and_chart_tool_buttons_use_m3e_connected_group_layout() {
        let _guard = WINDOW_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let mut cx = TestApp::new();
        let tmp = TempDir::new("toolsize");
        let mut win = open_app(&mut cx, tmp.as_path(), true, |app, _, _| {
            ready_chat(app);
            app.state.events.push(event(203, 1700000002.0, "assistant", "| Col | Val |\n|---|---|\n| a | 1 |"));
            app.state.events_rev = 9003;
        });
        win.draw();
        let check_group = |copy_id: &str, expand_id: &str| {
            let copy = crate::components::charts::test_tool_btn_bounds(copy_id)
                .unwrap_or_else(|| panic!("expected tool button bounds for '{copy_id}'"));
            let expand = crate::components::charts::test_tool_btn_bounds(expand_id)
                .unwrap_or_else(|| panic!("expected tool button bounds for '{expand_id}'"));
            assert_eq!(f32::from(copy.size.height), 34.0, "height for {copy_id}");
            assert_eq!(f32::from(expand.size.height), 34.0, "height for {expand_id}");
            assert!(f32::from(copy.size.width) >= 36.0, "min width for {copy_id}");
            assert!(f32::from(expand.size.width) >= 36.0, "min width for {expand_id}");
            assert_eq!(f32::from(copy.origin.y), f32::from(expand.origin.y));
            let gap = f32::from(expand.origin.x) - f32::from(copy.origin.x + copy.size.width);
            assert!((gap - 2.0).abs() < 0.01, "expected 2px connected gap, got {gap}");
        };
        check_group("tbl-cp-ev-203-b0", "tbl-exp-ev-203-b0");
    }

    #[test]
    fn expanding_thinking_while_working_scrolls_to_bottom_without_bouncing() {
        let _guard = WINDOW_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let _motion = crate::motion::TestReducedMotionGuard::new(false);
        crate::smooth_scroll::clear_caches();
        crate::views::chat::clear_caches();
        let clock = crate::smooth_scroll::TestClockGuard::new();
        let mut cx = TestApp::new();
        let tmp = TempDir::new("think-scroll");
        let mut win = open_app(&mut cx, tmp.as_path(), false, |app, _, _| {
            ready_chat(app);
            app.state.session.busy = true;
            for i in 1..=60u64 {
                let kind = if i % 2 == 0 { "assistant" } else { "user" };
                app.state.events.push(msg(i, kind, format!("History message {i}: {}", "filler text ".repeat(14))));
            }
            for idx in 0..20u64 {
                let id = 61 + idx;
                app.state.events.push(event_extra(
                    id,
                    1700000100.0 + id as f64,
                    "reasoning",
                    serde_json::json!({ "turn_id": 99, "text": format!("Investigating root cause step {idx} in scroll pipeline.") }),
                ));
            }
            app.state.events.push(event_extra(
                81,
                1700000181.0,
                "tool",
                serde_json::json!({ "turn_id": 99, "tool_id": "t1", "name": "Bash", "summary": "run tests", "cmd": "cargo test" }),
            ));
            app.state.last_id = 81;
            app.state.events_rev = 1;
            app.chat_scroll.scroll_to_bottom();
        });
        let chat_y = |win: &mut gpui::TestAppWindow<SeimeiApp>| -> (f32, f32) {
            win.update(|app, _, _| (f32::from(app.chat_scroll.max_offset().y), f32::from(app.chat_scroll.offset().y)))
        };
        win.draw();
        win.draw();
        let (max_before, off_before) = chat_y(&mut win);
        assert!((max_before + off_before).abs() <= 2.0, "expected chat at bottom before expand");
        win.update(|app, _, cx| {
            app.state.expanded_activities.insert(61);
            cx.notify();
        });
        win.draw();
        let max_after_expand: f32 = chat_y(&mut win).0;
        assert!(max_after_expand > max_before + 300.0, "thinking height before={max_before} after={max_after_expand}");
        let (mut prev_max_y, mut prev_off_y) = chat_y(&mut win);
        let mut next_ev_id = 82u64;
        for step in 0..24 {
            win.simulate_event(wheel(600.0, 400.0, -3.0));
            if step == 6 {
                let ev_id = next_ev_id;
                next_ev_id += 1;
                win.update(|app, _, cx| {
                    let ev = event_extra(
                        ev_id,
                        1700000250.0,
                        "tool_result",
                        serde_json::json!({ "turn_id": 99, "tool_id": "t1", "output": "ok" }),
                    );
                    push_live_event(app, ev, cx);
                });
            } else if step % 3 == 0 {
                let ev_id = next_ev_id;
                next_ev_id += 1;
                win.update(|app, _, cx| {
                    let ev = event_extra(
                        ev_id,
                        1700000200.0 + ev_id as f64,
                        "reasoning",
                        serde_json::json!({ "turn_id": 99, "text": format!("Additional live thought {ev_id}.\n").repeat(6) }),
                    );
                    push_live_event(app, ev, cx);
                });
            }
            if step % 2 == 1 {
                win.update(|app, _, cx| {
                    app.push_active_live_delta(
                        format!("Streaming chunk {step} with more detail.\n"),
                        None,
                        "main".into(),
                        None,
                    );
                    cx.notify();
                });
            }
            for _ in 0..3 {
                scroll_tick(&mut win, &mut cx, &clock);
                let (cur_max_y, cur_off_y) = chat_y(&mut win);
                let at_bottom = (cur_max_y + cur_off_y).abs() <= 2.0;
                let shrink = (prev_max_y - cur_max_y).max(0.0);
                assert!(cur_off_y <= prev_off_y + shrink + 2.0 || at_bottom, "bounce at step={step}");
                (prev_max_y, prev_off_y) = (cur_max_y, cur_off_y);
            }
        }
        for _ in 0..40 {
            scroll_tick(&mut win, &mut cx, &clock);
            let cur_off_y = chat_y(&mut win).1;
            assert!(cur_off_y <= prev_off_y + 2.0, "settle bounce at {cur_off_y}");
            prev_off_y = cur_off_y;
            if !crate::smooth_scroll::has_active() {
                break;
            }
        }
        let (max_end, off_end) = chat_y(&mut win);
        let pinned_end = win.read(|app, _| app.state.chat_pinned);
        assert!(
            (max_end + off_end).abs() <= 4.0 && pinned_end,
            "expected expanded thinking live-scroll to reach and stay at bottom: max={max_end}, off={off_end}, pinned={pinned_end}"
        );
        win.update(|app, _, cx| {
            let mut d = detail_page(
                DetailKind::Worker("w-think".into()),
                serde_json::json!({ "name": "worker-think", "state": "running" }),
            );
            d.loading = false;
            d.events.push(event(1, 1700000001.0, "task", "Investigate scroll bounce"));
            d.events.push(event(2, 1700000002.0, "reasoning", "Deep worker thinking line.\n".repeat(60)));
            app.state.detail = Some(d);
            app.detail_scroll.scroll_to_bottom();
            cx.notify();
        });
        win.draw();
        win.draw();
        win.update(|app, _, cx| {
            let mut h = DefaultHasher::new();
            "act-2".hash(&mut h);
            app.state.expanded_activities.insert(h.finish());
            cx.notify();
        });
        win.draw();
        let detail_y = |win: &mut gpui::TestAppWindow<SeimeiApp>| -> (f32, f32) {
            win.update(|app, _, _| {
                (f32::from(app.detail_scroll.max_offset().y), f32::from(app.detail_scroll.offset().y))
            })
        };
        let mut prev_det_y = detail_y(&mut win).1;
        for step in 0..20 {
            win.simulate_event(wheel(600.0, 400.0, -3.0));
            win.update(|app, _, cx| {
                app.on_worker_delta("w-think", &format!("Worker stream line {step}.\n"), cx);
                cx.notify();
            });
            for _ in 0..3 {
                scroll_tick(&mut win, &mut cx, &clock);
                let cur_y = detail_y(&mut win).1;
                assert!(cur_y <= prev_det_y + 2.0, "detail bounce at step={step}");
                prev_det_y = cur_y;
            }
        }
        settle_scroll(&mut win, &mut cx, &clock, 40);
        let (det_max, det_off) = detail_y(&mut win);
        assert!((det_max + det_off).abs() <= 4.0, "detail settle max={det_max} off={det_off}");
    }

    type RecordedRequest = (String, String, Option<String>);

    fn write_http(stream: &mut std::net::TcpStream, status: &str, content_type: &str, extra_headers: &str, body: &str) {
        use std::io::Write;
        let resp = format!(
            "HTTP/1.1 {status}\r\nContent-Type: {content_type}\r\n{extra_headers}Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        );
        let _ = stream.write_all(resp.as_bytes());
    }

    struct MockAuthServer {
        base: String,
        requests: Arc<std::sync::Mutex<Vec<RecordedRequest>>>,
        shutdown: Arc<std::sync::atomic::AtomicBool>,
        handle: Option<std::thread::JoinHandle<()>>,
    }

    impl MockAuthServer {
        fn start(expected_cookie: &'static str) -> Self {
            use std::io::{Read, Write};
            use std::net::TcpListener;
            use std::sync::atomic::AtomicBool;
            let listener = TcpListener::bind("127.0.0.1:0").expect("bind mock auth server");
            let addr = listener.local_addr().expect("mock server local addr");
            listener.set_nonblocking(true).expect("set nonblocking");
            let requests = Arc::new(std::sync::Mutex::new(Vec::new()));
            let reqs_bg = requests.clone();
            let shutdown = Arc::new(AtomicBool::new(false));
            let shutdown_bg = shutdown.clone();
            let logged_out = Arc::new(AtomicBool::new(false));
            let handle = std::thread::spawn(move || {
                let mut workers = Vec::new();
                while !shutdown_bg.load(Ordering::Relaxed) {
                    match listener.accept() {
                        Ok((mut stream, _)) => {
                            let reqs = reqs_bg.clone();
                            let sd = shutdown_bg.clone();
                            let lo = logged_out.clone();
                            workers.push(std::thread::spawn(move || {
                                let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
                                let mut buf = Vec::new();
                                let mut tmp = [0u8; 4096];
                                while let Ok(n) = stream.read(&mut tmp) {
                                    if n == 0 {
                                        break;
                                    }
                                    buf.extend_from_slice(&tmp[..n]);
                                    if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                                        let head = String::from_utf8_lossy(&buf[..pos]);
                                        let content_len = head
                                            .lines()
                                            .find_map(|l| {
                                                let (k, v) = l.split_once(':')?;
                                                k.eq_ignore_ascii_case("content-length")
                                                    .then(|| v.trim().parse::<usize>().ok())
                                                    .flatten()
                                            })
                                            .unwrap_or(0);
                                        if buf.len() >= pos + 4 + content_len {
                                            break;
                                        }
                                    }
                                }
                                let raw = String::from_utf8_lossy(&buf);
                                let mut lines = raw.lines();
                                let first = lines.next().unwrap_or("");
                                let mut parts = first.split_whitespace();
                                let method = parts.next().unwrap_or("").to_string();
                                let path = parts.next().unwrap_or("").to_string();
                                let cookie = raw.lines().find_map(|l| {
                                    let (k, v) = l.split_once(':')?;
                                    k.eq_ignore_ascii_case("cookie").then(|| v.trim().to_string())
                                });
                                reqs.lock().unwrap().push((method.clone(), path.clone(), cookie.clone()));
                                let is_authed =
                                    !lo.load(Ordering::Relaxed) && cookie.as_deref() == Some(expected_cookie);
                                if method == "POST" && path == "/api/auth/password" {
                                    lo.store(false, Ordering::Relaxed);
                                    let headers = format!("Set-Cookie: {expected_cookie}; HttpOnly; Path=/\r\n");
                                    write_http(&mut stream, "200 OK", "application/json", &headers, r#"{"ok":true}"#);
                                    return;
                                }
                                if !is_authed {
                                    write_http(
                                        &mut stream,
                                        "401 Unauthorized",
                                        "application/json",
                                        "",
                                        r#"{"error":"unauthorized"}"#,
                                    );
                                    return;
                                }
                                if method == "POST" && path == "/api/auth/logout" {
                                    lo.store(true, Ordering::Relaxed);
                                    write_http(&mut stream, "200 OK", "application/json", "", r#"{"ok":true}"#);
                                    return;
                                }
                                if path.starts_with("/api/stream") {
                                    let resp = "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n: ping\n\n";
                                    let _ = stream.write_all(resp.as_bytes());
                                    let _ = stream.flush();
                                    let deadline = std::time::Instant::now() + Duration::from_secs(5);
                                    while !sd.load(Ordering::Relaxed) && std::time::Instant::now() < deadline {
                                        std::thread::sleep(Duration::from_millis(10));
                                    }
                                    return;
                                }
                                let body = if path.starts_with("/api/history") {
                                    r#"{"events":[],"last":0,"name":"TestSeimei","state":{"connected":true,"busy":false}}"#
                                } else if path == "/api/auth/me" {
                                    r#"{"auth":true,"passkeys":0,"name":"TestSeimei"}"#
                                } else {
                                    r#"{}"#
                                };
                                write_http(&mut stream, "200 OK", "application/json", "", body);
                            }));
                        }
                        Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                            std::thread::sleep(Duration::from_millis(5));
                        }
                        Err(_) => break,
                    }
                }
                for w in workers {
                    let _ = w.join();
                }
            });
            MockAuthServer { base: format!("http://{addr}"), requests, shutdown, handle: Some(handle) }
        }
        fn requests(&self) -> Vec<(String, String, Option<String>)> {
            self.requests.lock().unwrap().clone()
        }
    }

    impl Drop for MockAuthServer {
        fn drop(&mut self) {
            self.shutdown.store(true, Ordering::Relaxed);
            if let Some(h) = self.handle.take() {
                let _ = h.join();
            }
        }
    }

    fn pump_until(cx: &mut TestApp, cond: impl Fn() -> bool) -> bool {
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        while std::time::Instant::now() < deadline {
            cx.run_until_parked();
            if cond() {
                return true;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        cx.run_until_parked();
        cond()
    }

    #[test]
    fn boot_auto_login_restores_saved_session_and_sends_cookie_header() {
        let _guard = WINDOW_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let server = MockAuthServer::start("seimei=persisted-tok");
        let tmp = TempDir::new("autologin");
        let saved = cache::SavedSession { server: server.base.clone(), cookie: Some("seimei=persisted-tok".into()) };
        cache::save_session(tmp.as_path(), &saved).unwrap();
        let mut cx = TestApp::new();
        let expected_base = server.base.clone();
        let win = open_app(&mut cx, tmp.as_path(), true, |app, _, cx| {
            assert_eq!(app.login_server_input.read(cx).value(), expected_base);
            assert!(app.state.authenticated);
            assert!(app.state.connecting);
            assert!(app.client.is_some());
        });
        let settled = pump_until(&mut cx, || {
            win.read(|app, _| app.state.online && !app.state.connecting && app.state.auth_enabled)
        });
        assert!(settled, "expected saved session auto-login to complete bootstrap");
        assert_eq!(win.read(|app, _| app.state.brand.clone()), "TestSeimei");
        assert!(win.read(|app, _| app.state.auth_error.is_none()));
        let reqs = server.requests();
        assert!(
            reqs.iter().any(|(m, p, c)| m == "GET"
                && p.starts_with("/api/history")
                && c.as_deref() == Some("seimei=persisted-tok")),
            "expected GET /api/history with saved Cookie header, got: {reqs:?}"
        );
        assert!(!reqs.iter().any(|(_, p, _)| p == "/api/auth/password"), "auto-login posted password: {reqs:?}");
        assert_eq!(cache::load_saved_session(tmp.as_path()), Some(saved));
    }

    #[test]
    fn boot_with_expired_saved_session_clears_file_and_returns_to_login() {
        let _guard = WINDOW_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let server = MockAuthServer::start("seimei=fresh-tok");
        let tmp = TempDir::new("expired");
        let stale = cache::SavedSession { server: server.base.clone(), cookie: Some("seimei=expired-tok".into()) };
        cache::save_session(tmp.as_path(), &stale).unwrap();
        let mut cx = TestApp::new();
        let mut win = open_app(&mut cx, tmp.as_path(), true, |_, _, _| {});
        let fell_back = pump_until(&mut cx, || win.read(|app, _| !app.state.authenticated));
        assert!(fell_back, "expected 401 on boot to reset back to login screen");
        win.draw();
        let (srv_val, pw_focused, has_client, connecting, has_err) = win.update(|app, window, cx| {
            (
                app.login_server_input.read(cx).value().to_string(),
                app.login_password_input.read(cx).focus_handle(cx).is_focused(window),
                app.client.is_some(),
                app.state.connecting,
                app.state.auth_error.is_some(),
            )
        });
        assert_eq!(srv_val, server.base);
        assert!(pw_focused, "expected login password input to be focused after 401");
        assert!(!has_client);
        assert!(!connecting);
        assert!(has_err);
        assert_eq!(cache::load_saved_session(tmp.as_path()), None, "expired session.json must be removed on 401");
        std::thread::sleep(Duration::from_millis(50));
        cx.run_until_parked();
        let history_hits = server.requests().iter().filter(|(_, p, _)| p.starts_with("/api/history")).count();
        assert_eq!(history_hits, 1, "expired session must not retry /api/history in a loop");
    }

    #[test]
    fn password_login_persists_session_and_logout_or_sse_401_clears_it() {
        let _guard = WINDOW_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let server = MockAuthServer::start("seimei=login-tok");
        let tmp = TempDir::new("logout");
        let mut cx = TestApp::new();
        let mut win = open_app(&mut cx, tmp.as_path(), true, |_, _, _| {});
        assert!(!win.read(|app, _| app.state.authenticated));
        assert!(win.read(|app, _| app.client.is_none()));
        let base = server.base.clone();
        win.update(|app, window, cx| {
            app.login_server_input.update(cx, |i, cx| i.set_value(base, cx));
            app.login_password_input.update(cx, |i, cx| i.set_value("super-secret-pw", cx));
            app.submit_password_login(window, cx);
        });
        let logged_in = pump_until(&mut cx, || win.read(|app, _| app.state.authenticated && app.state.online));
        assert!(logged_in, "expected password login to authenticate and finish bootstrap");
        let expected = cache::SavedSession { server: server.base.clone(), cookie: Some("seimei=login-tok".into()) };
        assert_eq!(cache::load_saved_session(tmp.as_path()), Some(expected.clone()));
        let raw_file = std::fs::read_to_string(cache::session_file_path(tmp.as_path())).unwrap();
        assert!(!raw_file.contains("super-secret-pw"), "plaintext password must never be written to session.json");
        assert!(win.read(|app, cx| app.login_password_input.read(cx).value().is_empty()));
        win.update(|app, _, cx| {
            app.handle_stream_event(StreamEvent::Status(StreamStatus::Unauthorized), cx);
        });
        assert!(!win.read(|app, _| app.state.authenticated));
        assert_eq!(cache::load_saved_session(tmp.as_path()), None);
        assert_eq!(win.read(|app, cx| app.login_server_input.read(cx).value().to_string()), server.base);
        win.update(|app, window, cx| {
            app.login_password_input.update(cx, |i, cx| i.set_value("super-secret-pw", cx));
            app.submit_password_login(window, cx);
        });
        let relogged = pump_until(&mut cx, || win.read(|app, _| app.state.authenticated && app.state.online));
        assert!(relogged);
        assert_eq!(cache::load_saved_session(tmp.as_path()), Some(expected));
        win.update(|app, _, cx| {
            app.run_confirm_action(ConfirmAction::Logout, cx);
        });
        assert_eq!(cache::load_saved_session(tmp.as_path()), None);
        let logged_out = pump_until(&mut cx, || win.read(|app, _| !app.state.authenticated));
        assert!(logged_out, "expected explicit logout to reset auth state");
        assert_eq!(cache::load_saved_session(tmp.as_path()), None);
        assert!(win.read(|app, _| app.client.is_none()));
        assert_eq!(win.read(|app, cx| app.login_server_input.read(cx).value().to_string()), server.base);
        assert!(
            server
                .requests()
                .iter()
                .any(|(m, p, c)| m == "POST" && p == "/api/auth/logout" && c.as_deref() == Some("seimei=login-tok")),
            "expected POST /api/auth/logout with session cookie"
        );
    }

    #[test]
    fn local_image_thumb_path_requests_w_thumb_and_projects_tab_title() {
        assert!(local_image_thumb_api_path("/tmp/a b.png").contains("raw=1&w=thumb&path="));
        assert!(local_image_thumb_api_path("/tmp/a b.png").contains("a+b.png"));
        assert_eq!(Tab::Threads.title("seimei"), "Projects");
        assert_eq!(ui_state_defaults_projects_title_check(), "Projects");
    }

    fn ui_state_defaults_projects_title_check() -> String {
        Tab::from_slug("threads").title("seimei")
    }

    #[test]
    fn sse_reset_replay_restores_has_more_from_earliest_replayed_id() {
        let _guard = WINDOW_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let mut cx = TestApp::new();
        let tmp = TempDir::new("reset-replay");
        let mut win = open_app(&mut cx, tmp.as_path(), true, |app, _, cx| {
            app.state.authenticated = true;
            app.state.online = true;
            app.handle_stream_event(StreamEvent::Reset, cx);
            assert!(!app.state.chat_has_more);
            for id in [100u64, 101u64, 102u64] {
                let ev = msg(id, "assistant", format!("replayed {id}"));
                app.handle_stream_event(StreamEvent::Stored(ev), cx);
            }
            assert_eq!(app.state.events.iter().filter(|e| e.id > 0).map(|e| e.id).min(), Some(100));
            assert!(app.state.chat_has_more, "first replayed id > 1 must keep Load earlier reachable");
        });
        win.draw();
    }

    #[test]
    fn picker_actions_update_surfaces_and_multi_select_state_persists_prefs() {
        let _guard = WINDOW_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let mut cx = TestApp::new();
        let tmp = TempDir::new("picker-actions");
        let mut win = open_app(&mut cx, tmp.as_path(), true, |app, _, cx| {
            ready_chat(app);
            let harnesses = serde_json::json!({
                "default": "alpha",
                "items": [
                    {"id": "alpha", "label": "Alpha", "models": ["m1", "m2"], "default_model": "m1",
                     "efforts": ["low", "high"], "default_effort": "low",
                     "capabilities": {"effort": true, "steer": true, "compact": true, "usage": true, "account": false, "resume": true}},
                    {"id": "acp:beta", "label": "acp:Beta", "models": ["b1"], "default_model": "b1",
                     "efforts": ["high"], "default_effort": "high",
                     "capabilities": {"effort": true, "steer": true, "compact": false, "usage": true, "account": true, "resume": true}}
                ]
            });
            app.state.harnesses = Some(harnesses);
            app.state.detail = Some(detail_page(DetailKind::Worker("w1".into()), serde_json::json!({})));
            app.reset_summon_picker(&serde_json::json!({}), cx);
            assert_eq!(app.state.detail.as_ref().unwrap().shikigami_harness, "alpha");
            assert_eq!(app.state.detail.as_ref().unwrap().shikigami_model, "m1");
            assert_eq!(app.state.detail.as_ref().unwrap().shikigami_effort, "low");
            app.apply_summon_picker(crate::components::harness_picker::PickerAction::Harness("acp:beta".into()), cx);
            let d = app.state.detail.as_ref().unwrap();
            assert_eq!(
                (d.shikigami_harness.as_str(), d.shikigami_model.as_str(), d.shikigami_effort.as_str()),
                ("beta", "b1", "high")
            );
            app.apply_summon_picker(crate::components::harness_picker::PickerAction::Model("b2".into()), cx);
            app.apply_summon_picker(crate::components::harness_picker::PickerAction::Effort("low".into()), cx);
            app.apply_summon_picker(crate::components::harness_picker::PickerAction::Account("work".into()), cx);
            let d = app.state.detail.as_ref().unwrap();
            assert_eq!(
                (d.shikigami_model.as_str(), d.shikigami_effort.as_str(), d.shikigami_account.as_str()),
                ("b2", "low", "work")
            );

            app.state.config_form_draft = serde_json::json!({
                "dispatcher": {"harness": "alpha", "model": "", "effort": ""},
                "workers": {"harness": ""}
            });
            app.apply_config_dispatcher_picker(
                crate::components::harness_picker::PickerAction::Harness("beta".into()),
                cx,
            );
            assert_eq!(app.state.config_form_draft["dispatcher"]["harness"], "beta");
            assert_eq!(app.state.config_form_draft["dispatcher"]["model"], "b1");
            assert_eq!(app.state.config_form_draft["dispatcher"]["effort"], "high");
            app.apply_config_dispatcher_picker(crate::components::harness_picker::PickerAction::Model("b9".into()), cx);
            app.apply_config_dispatcher_picker(
                crate::components::harness_picker::PickerAction::Effort("low".into()),
                cx,
            );
            assert_eq!(app.state.config_form_draft["dispatcher"]["model"], "b9");
            assert_eq!(app.state.config_form_draft["dispatcher"]["effort"], "low");
            app.apply_config_workers_picker(
                crate::components::harness_picker::PickerAction::Harness("acp:alpha".into()),
                cx,
            );
            assert_eq!(app.state.config_form_draft["workers"]["harness"], "alpha");
            assert!(app.state.config_dirty);

            app.apply_usage_picker(crate::components::harness_picker::PickerAction::Harness("beta".into()), cx);
            assert_eq!(app.state.usage_harness, "beta");
            assert_eq!(app.prefs.usage_harness.as_deref(), Some("beta"));
            app.select_palette_harness("acp:alpha".into(), cx);
            assert_eq!(app.prefs.summon_harness.as_deref(), Some("alpha"));

            app.set_agents_group_open("project:#alpha".into(), true, cx);
            app.set_agents_selecting(true, cx);
            app.toggle_agent_select("w-1".into(), cx);
            app.toggle_agent_select("s-2".into(), cx);
            assert_eq!(app.state.agents_selected.len(), 2);
            app.clear_agent_selection(cx);
            assert!(app.state.agents_selected.is_empty());
            assert!(!app.state.agents_selecting);
            app.select_agent_keys(vec!["w-1".into(), "w-2".into()], cx);
            assert_eq!(app.state.agents_selected.len(), 2);
            app.set_agents_view("status".into(), cx);
            assert_eq!(app.state.agents_view, "status");
            assert_eq!(app.prefs.agents_view, "status");
            assert_eq!(app.prefs.agents_collapsed.get("project:#alpha"), Some(&true));
        });
        win.draw();
        let deadline = std::time::Instant::now() + Duration::from_millis(500);
        let mut saved = cache::read_prefs(tmp.as_path());
        while saved.agents_view != "status" && std::time::Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(10));
            saved = cache::read_prefs(tmp.as_path());
        }
        assert_eq!(saved.agents_view, "status");
        assert_eq!(saved.agents_collapsed.get("project:#alpha"), Some(&true));
    }

    #[test]
    fn agents_keyboard_triage_moves_focus_and_toggles_peek() {
        let _guard = WINDOW_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let mut cx = TestApp::new();
        let tmp = TempDir::new("agents-keys");
        let mut win = open_app(&mut cx, tmp.as_path(), true, |app, _, cx| {
            ready_chat(app);
            app.state.tab = Tab::Agents;
            app.state.workers = vec![seimei_client::models::WorkerInfo {
                id: "w1".into(),
                name: "runner".into(),
                state: "asking".into(),
                question: Some("Proceed?".into()),
                updated: 20.0,
                ..Default::default()
            }];
            app.state.sessions = vec![seimei_client::models::UserSessionInfo {
                pid: 7,
                name: "idle".into(),
                state: "idle".into(),
                updated: 10.0,
                ..Default::default()
            }];
            assert!(app.dispatch_agents_triage_key("j", cx));
            assert_eq!(app.state.agents_focus_key.as_deref(), Some("w-w1"));
            assert!(app.dispatch_agents_triage_key("space", cx));
            assert!(app.state.agents_peek.contains("w-w1"));
            assert!(app.dispatch_agents_triage_key("j", cx));
            assert_eq!(app.state.agents_focus_key.as_deref(), Some("s-7"));
            assert!(app.dispatch_agents_triage_key("p", cx));
            assert_eq!(app.state.agents_peek.len(), 2);
            assert!(!app.dispatch_agents_triage_key("x", cx));
        });
        win.draw();
    }

    #[test]
    fn palette_modal_guard_covers_narrow_drawer_and_modals() {
        let _guard = WINDOW_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let mut cx = TestApp::new();
        let tmp = TempDir::new("palette-guard");
        let mut win = open_app(&mut cx, tmp.as_path(), true, |app, _, _| {
            assert!(!app.has_palette_modal(false));
            assert!(!app.has_palette_modal(true));
            app.state.drawer_open = true;
            assert!(app.has_palette_modal(false));
            assert!(!app.has_palette_modal(true));
            app.state.drawer_open = false;
            app.state.sheet = Some(ActiveSheet::ServerConfig);
            assert!(app.has_palette_modal(false));
            assert!(app.has_palette_modal(true));
            app.state.sheet = None;
            app.state.lightbox = Some(crate::state::LightboxState::new("a.png".into(), None, "a.png".into()));
            assert!(app.has_palette_modal(true));
            app.state.lightbox = None;
            app.state.confirm = Some(ConfirmDialog {
                headline: "h".into(),
                body: "b".into(),
                confirm_label: "ok".into(),
                danger: false,
                action: ConfirmAction::Logout,
            });
            assert!(app.has_palette_modal(true));
        });
        win.draw();
    }

    #[test]
    fn nav_chat_returns_to_chat_lane_from_tasks_and_other_tabs() {
        let _guard = WINDOW_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let mut cx = TestApp::new();
        let tmp = TempDir::new("nav-lane");
        let mut win = open_app(&mut cx, tmp.as_path(), true, |app, _, cx| {
            ready_chat(app);
            for lane in [ChatLane::Tasks, ChatLane::Trajectory] {
                app.navigate_chat_lane(lane, cx);
                assert_eq!((app.state.tab, app.state.lane), (Tab::Chat, lane));
                app.navigate_tab(Tab::Agents, cx);
                app.navigate_tab(Tab::Chat, cx);
                assert_eq!((app.state.tab, app.state.lane), (Tab::Chat, ChatLane::Chat));
            }
        });
        win.draw();
    }
}
