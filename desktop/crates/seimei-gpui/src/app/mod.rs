//! Root GPUI application entity, Tokio task dispatch, SSE stream pump, and global keybindings.

mod board_usage_actions;
pub(crate) mod chat_actions;
mod detail_actions;
pub mod drawer;
pub mod header;
mod secondary_actions;

use std::collections::{HashMap, HashSet};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use gpui::prelude::*;
use gpui::{
    Context, Entity, FocusHandle, Focusable, KeyDownEvent, Render, ScrollHandle, Subscription, Task, WeakEntity,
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

/// Starts device login, `/api/history`, and secondary metadata on a background thread before GPUI init.
/// Avoids blocking the main thread on Tokio pool creation or TLS cert loading before first paint.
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
        let client_meta = client.clone();
        let rx = runtime.dispatch(async move {
            let map_err = |e: ApiError| match e {
                ApiError::Unpaired => "UNPAIRED".to_string(),
                ApiError::Unauthorized => "UNAUTHORIZED".to_string(),
                other => other.to_string(),
            };
            let (hist, replace_events) = if cached_last > 0 {
                let (probe, needs_reload) = client_req.history_drift_check(cached_last).await.map_err(map_err)?;
                if needs_reload {
                    (client_req.history(None, 200).await.map_err(map_err)?, true)
                } else {
                    (probe, false)
                }
            } else {
                (client_req.history(None, 200).await.map_err(map_err)?, true)
            };
            Ok((hist, replace_events))
        });
        // Session::token() serializes the single login handshake, then all secondary calls fly concurrently.
        let meta_rx = runtime.dispatch(async move {
            let (me, tasks, watches, usage, asr, voice) = tokio::join!(
                client_meta.me(),
                client_meta.tasks(),
                client_meta.watches_or_panels(),
                client_meta.usage(),
                client_meta.asr_status(),
                client_meta.voice_status(),
            );
            Ok((me.ok(), tasks.ok(), watches.ok(), usage.ok(), asr.ok(), voice.ok()))
        });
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
    pub tasks_archive_input: Entity<TextInput>,
    pub approval_notes: HashMap<String, Entity<TextInput>>,
    pub secret_inputs: HashMap<String, Entity<TextInput>>,

    pub session_poll_task: Option<Task<()>>,
    pub thread_seen_task: Option<Task<()>>,
    pub search_debounce_task: Option<Task<()>>,
    last_id_atomic: Arc<AtomicU64>,
    /// Monotonically increasing generation counter incremented on every
    /// login/logout/auth-loss. Async completions tag themselves with the
    /// generation they started in; stale completions are discarded.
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
            usage_harness: prefs.usage_harness.clone().unwrap_or_default(),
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

    fn all_text_inputs(&self) -> [&Entity<TextInput>; 18] {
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
        self.all_text_inputs()
            .into_iter()
            .chain(self.approval_notes.values())
            .chain(self.secret_inputs.values())
            .any(|inp| inp.read(cx).focus_handle(cx) == focused)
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

    pub fn apply_brand(&mut self, name: &str, window: &mut Window, cx: &mut Context<Self>) {
        let clean = device::normalize_brand(Some(name));
        self.state.brand = clean.clone();
        self.window_title_dirty = false;
        window.set_window_title(&clean);
        self.host.set_brand(&clean);
        self.composer_input.update(cx, |i, cx| i.set_placeholder(format!("Message {clean}"), cx));
    }

    pub(crate) fn apply_brand_state(&mut self, name: &str, cx: &mut Context<Self>) {
        let clean = device::normalize_brand(Some(name));
        self.state.brand = clean.clone();
        self.window_title_dirty = true;
        self.host.set_brand(&clean);
        self.composer_input.update(cx, |i, cx| i.set_placeholder(format!("Message {clean}"), cx));
        cx.notify();
    }

    /// Central auth-loss reset invoked on 401/Unpaired, SSE Unauthorized, host unpair, or logout.
    pub(crate) fn handle_auth_loss(&mut self, reason: Option<String>, unpair: bool, cx: &mut Context<Self>) {
        // bump auth generation so any in-flight async completions from
        // the previous session/server are discarded when they resolve.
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
        self.state.away_since_ms = None;
        self.state.stream_error = None;
        self.state.unread = 0;

        self.state.events.clear();
        self.state.events_rev = self.state.events_rev.wrapping_add(1);
        self.state.last_id = 0;
        self.state.live_main.clear();
        self.state.live_streams.clear();
        self.state.pending_messages.clear();
        self.state.approval_outcomes.clear();
        self.state.approval_inflight.clear();
        self.state.approval_errors.clear();
        self.state.secret_revealed.clear();
        self.approval_notes.clear();
        self.secret_inputs.clear();
        self.state.expanded_cards.clear();
        self.state.expanded_traces.clear();
        self.state.expanded_activities.clear();
        self.state.expanded_timestamps.clear();
        self.state.timestamp_visible.clear();
        views::config_editor::clear_form_input_cache();
        self.state.config_form_draft = Value::Null;
        self.state.quote = None;
        self.state.attachments.clear();
        self.state.audio_playing = None;
        self.state.voice_call = None;
        self.state.asr_recording = None;

        self.state.workers.clear();
        self.state.workers_all.clear();
        self.state.sessions.clear();
        self.state.threads.clear();
        self.state.threads_all.clear();
        self.state.threads_archived_count = 0;
        self.state.tasks = None;
        self.state.watches.clear();
        self.state.gallery.clear();
        self.state.search_hits.clear();
        self.state.search_more = false;
        self.state.search_loading = false;

        self.state.usage = None;
        self.state.usage_today = None;
        self.state.cost = None;
        self.state.server_config = None;
        self.state.config_resp = None;
        self.state.audit_entries.clear();
        self.state.audit_calls.clear();
        self.state.devices.clear();
        self.state.pair_code = None;
        self.state.secrets.clear();
        self.state.local_file_data = None;
        self.state.local_file_resp = None;
        self.state.artifact_source = None;

        self.state.detail = None;
        self.state.sheet = None;
        self.state.lightbox = None;
        self.state.confirm = None;
        cx.notify();
    }

    pub fn attach_client(
        &mut self,
        client: SeimeiClient,
        device_session: Option<Arc<Session>>,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(h) = self.stream_abort.take() {
            h.abort();
        }
        self._bootstrap_retry_task = None;
        // bump auth generation on login so completions from any prior
        // session are discarded.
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

        let mut has_cache = false;
        if let Some(cached) = cache::read_cached_chat(&self.data_dir)
            && !cached.is_empty()
        {
            self.record_approval_outcomes(&cached);
            let cached_imgs = collect_event_images(&cached);
            self.state.last_id = cached.last().map(|e| e.id).unwrap_or(0);
            self.last_id_atomic.store(self.state.last_id, Ordering::SeqCst);
            self.state.events = cached;
            self.state.events_rev = self.state.events_rev.wrapping_add(1);
            self.prefetch_media(cached_imgs, cx);
            self.scroll_chat_to_bottom_soon(cx);
            has_cache = self.state.last_id > 0;
        }

        if has_cache {
            // Start SSE immediately so deltas replay while the lightweight drift check runs.
            self.start_sse_pump(cx);
        }
        self.bootstrap_session_attempt(client, 0, cx);
        cx.notify();
    }

    fn attach_prefetched_client(&mut self, mut pre: StartupPrefetch, cx: &mut Context<Self>) {
        if let Some(h) = self.stream_abort.take() {
            h.abort();
        }
        self._bootstrap_retry_task = None;
        let client = pre.client;
        self.client = Some(client.clone());
        self.host.start(&self.runtime, pre.session.clone());
        self.device_session = Some(pre.session);
        self.state.authenticated = true;
        self.state.auth_busy = false;
        self.state.auth_error = None;
        self.state.connecting = true;

        let mut has_cache = false;
        if let Some(cached) = pre.cached_events
            && !cached.is_empty()
        {
            self.record_approval_outcomes(&cached);
            let cached_imgs = collect_event_images(&cached);
            self.state.last_id = cached.last().map(|e| e.id).unwrap_or(0);
            self.last_id_atomic.store(self.state.last_id, Ordering::SeqCst);
            self.state.events = cached;
            self.state.events_rev = self.state.events_rev.wrapping_add(1);
            self.prefetch_media(cached_imgs, cx);
            self.scroll_chat_to_bottom_soon(cx);
            has_cache = self.state.last_id > 0;
        }
        if has_cache {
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
        let rx = self.runtime.dispatch(async move {
            let map_err = |e: ApiError| match e {
                ApiError::Unpaired => "UNPAIRED".to_string(),
                ApiError::Unauthorized => "UNAUTHORIZED".to_string(),
                other => other.to_string(),
            };
            let (hist, replace_events) = if cached_last > 0 {
                let (probe, needs_reload) = client.history_drift_check(cached_last).await.map_err(map_err)?;
                if needs_reload { (client.history(None, 200).await.map_err(map_err)?, true) } else { (probe, false) }
            } else {
                (client.history(None, 200).await.map_err(map_err)?, true)
            };
            Ok((hist, replace_events))
        });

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
                        _ => {}
                    }
                } else {
                    let meta_rx = self.runtime.dispatch(async move {
                        let (me, tasks, watches, usage, asr, voice) = tokio::join!(
                            client_meta.me(),
                            client_meta.tasks(),
                            client_meta.watches_or_panels(),
                            client_meta.usage(),
                            client_meta.asr_status(),
                            client_meta.voice_status(),
                        );
                        Ok((me.ok(), tasks.ok(), watches.ok(), usage.ok(), asr.ok(), voice.ok()))
                    });
                    self.spawn_bg(meta_rx, cx, move |app, res, cx| {
                        if app.auth_gen != auth_gen_at_start {
                            return;
                        }
                        if let Ok(meta) = res {
                            app.apply_bootstrap_metadata(meta, cx);
                            cx.notify();
                        }
                    });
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

    fn handle_stream_event(&mut self, ev: StreamEvent, cx: &mut Context<Self>) {
        match ev {
            StreamEvent::Stored(rec) => {
                if rec.id <= self.state.last_id {
                    return;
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
                let mut replaced_in_place = false;
                if let Some(rep) = rec.replaces {
                    if let Some(slot) = self.state.events.iter_mut().find(|e| e.id == rep) {
                        *slot = rec.clone();
                        replaced_in_place = true;
                    } else {
                        self.state.events.push(rec.clone());
                    }
                } else {
                    self.state.events.push(rec.clone());
                }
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
                if let Some(detail) = &mut self.state.detail
                    && let DetailKind::Worker(id) = &detail.kind
                    && let Some(w) = list.iter().find(|w| &w.id == id)
                {
                    if let Ok(patch) = serde_json::to_value(w) {
                        merge_json_object(&mut detail.meta, patch);
                    }
                    if !matches!(w.state.as_str(), "starting" | "running" | "asking") {
                        detail.live.clear();
                    }
                }
                self.state.workers = list;
            }
            StreamEvent::Sessions(list) => {
                if self.prefs.seed_sessions_seen(&list) {
                    self.runtime.write_prefs(self.data_dir.clone(), self.prefs.clone());
                }
                if let Some(detail) = &mut self.state.detail
                    && let DetailKind::Session(pid) = &detail.kind
                    && let Some(s) = list.iter().find(|s| s.pid == *pid)
                    && let Ok(patch) = serde_json::to_value(s)
                {
                    merge_json_object(&mut detail.meta, patch);
                }
                self.state.sessions = list;
            }
            StreamEvent::Threads(v) => {
                self.apply_threads_value(&v);
                self.on_threads_sse_updated(cx);
                if let Some(detail) = &mut self.state.detail
                    && let DetailKind::Thread(id) = &detail.kind
                    && let Some(th) = self.state.threads.iter().find(|t| &t.id == id)
                {
                    if let Ok(patch) = serde_json::to_value(th) {
                        merge_json_object(&mut detail.meta, patch);
                    }
                    if !matches!(th.state.as_str(), "starting" | "running" | "asking") {
                        detail.live.clear();
                    }
                }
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
                self.state.live_main.clear();
                self.state.live_streams.clear();
                self.state.unread = 0;
                self.state.chat_has_more = true;
                self.state.chat_missed = 0;
                self.state.approval_outcomes.clear();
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
                                // remove failed prefetch from LOCAL_IMG_PREFETCHED
                                // so the image can be retried on next render.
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
            ConfirmAction::DeleteThread(id) => {
                let tid = id.clone();
                let rx = self.runtime.dispatch(async move { c.thread_delete(&tid).await.map_err(|e| e.to_string()) });
                self.spawn_bg(rx, cx, move |app, res, cx| match res {
                    Ok(_) => {
                        app.state.threads.retain(|t| t.id != id);
                        app.state.threads_all.retain(|t| t.id != id);
                        app.state.sheet = None;
                        if matches!(app.state.detail.as_ref().map(|d| &d.kind), Some(DetailKind::Thread(d)) if d == &id)
                        {
                            app.close_detail(cx);
                        }
                        app.show_snack("Deleted thread".into(), None, cx);
                        cx.notify();
                    }
                    Err(e) => app.show_snack(e, None, cx),
                });
            }
        }
        cx.notify();
    }

    fn handle_root_capture_key_down(&mut self, ev: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        // Copy non-input selections even inside overlays that stop key propagation in bubble phase.
        if crate::components::markdown::is_copy_shortcut(ev)
            && !self.is_editable_focused(window, cx)
            && crate::components::markdown::copy_active_selection(cx)
        {
            cx.stop_propagation();
        }
    }

    fn handle_root_key_down(&mut self, ev: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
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
                        window.defer(cx, move |window, cx| {
                            target.update(cx, |i, cx| i.insert_text(&ch, window, cx));
                        });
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
                                        target.update(cx, |i, cx| i.insert_text(&text, window, cx));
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
                el.child(header::render_header_responsive(self, viewport, cx)).child(self.screen_view.clone()).when(
                    voice_call_active && !chat_shows_callbar,
                    |el| {
                        el.child(
                            div()
                                .flex_none()
                                .mx(px(if wide_margins { 24.0 } else { 0.0 }))
                                .child(views::chat::render_voice_callbar(self, cx)),
                        )
                    },
                )
            })
            .when(self.state.detail.is_some(), |el| el.child(self.detail_overlay_view.clone()))
            .when(voice_call_active && self.state.detail.is_some(), |el| {
                el.child(
                    div()
                        .absolute()
                        .left_0()
                        .right_0()
                        .bottom_0()
                        .mx(px(if wide_margins { 24.0 } else { 0.0 }))
                        .pt(px(28.0))
                        .child(views::chat::render_voice_callbar(self, cx)),
                )
            });

        let shell = div()
            .size_full()
            .flex()
            .flex_row()
            .when(is_rail, |el| el.child(self.rail_view.clone()))
            .child(content_pane);

        // Mount scroll pump before the shell so smooth-scroll offsets advance before ActiveScreenView lays out.
        root = root.child(self.scroll_pump_view.clone()).child(shell);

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
                    imgs.push(local_image_api_path(p));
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

    #[test]
    fn random_keyboard_inputs_and_scrolling_across_screens_never_panic() {
        let mut cx = TestApp::new();
        let tmp = std::env::temp_dir().join(format!("seimei-gpui-keytest-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&tmp);

        let mut win = cx.open_window(|window, cx| {
            let mut app = SeimeiApp::new(
                LaunchConfig { data_dir: Some(tmp.clone()), freeze_motion: true, ..Default::default() },
                window,
                cx,
            );
            assert!(app.client.is_none(), "offline test must not connect to a paired server");
            assert!(app.device_session.is_none(), "offline test must not load a real device pairing");
            app.state.authenticated = true;
            app.state.online = true;
            app.state.connecting = false;
            app.state.tab = Tab::Chat;
            app.state.lane = ChatLane::Chat;
            app.state.commands = vec![
                SlashCommand { name: "help".into(), summary: "Show help".into(), args: String::new() },
                SlashCommand { name: "clear".into(), summary: "Clear".into(), args: String::new() },
            ];
            for i in 1..=25u64 {
                if let Some(ev) = EventRecord::from_value(serde_json::json!({
                    "id": i,
                    "t": 1700000000.0 + i as f64,
                    "type": if i % 2 == 0 { "assistant" } else { "user" },
                    "text": format!("Message {i} with enough content to fill the viewport nicely.")
                })) {
                    app.state.events.push(ev);
                }
            }
            app.state.events_rev = 1;
            app
        });

        let keys = [
            "a",
            "b",
            "shift-z",
            "1",
            "space",
            "/",
            "h",
            "e",
            "l",
            "p",
            "down",
            "up",
            "tab",
            "escape",
            "backspace",
            "delete",
            "left",
            "right",
            "home",
            "end",
            "shift-enter",
            "enter",
            "ctrl-a",
            "ctrl-c",
            "ctrl-x",
            "ctrl-v",
            "ctrl-z",
            "ctrl-y",
            "ctrl-shift-z",
            "alt-x",
            "f1",
            "f12",
            "ctrl-alt-shift-escape",
        ];

        // 1. Chat: unfocused type-to-focus + focused typing + Unicode + slash commands + Enter.
        win.draw();
        for k in keys {
            win.simulate_keystroke(k);
        }
        win.simulate_input("こんにちは 🚀");
        win.simulate_keystroke("backspace");
        win.simulate_keystroke("enter");

        // 2. Smooth scroll wheel events at bottom and top (lines + pixels).
        win.update(|app, _, _| app.chat_scroll.scroll_to_bottom());
        win.draw();
        for delta in [
            ScrollDelta::Lines(point(0.0, -3.0)),
            ScrollDelta::Lines(point(0.0, -3.0)),
            ScrollDelta::Lines(point(0.0, 3.0)),
            ScrollDelta::Pixels(point(px(0.0), px(-20.0))),
        ] {
            win.simulate_event(ScrollWheelEvent {
                position: point(px(300.0), px(300.0)),
                delta,
                modifiers: Default::default(),
                touch_phase: TouchPhase::Moved,
            });
            win.draw();
        }

        // 3. Detail view (#spage): unfocused + focused composer + slash + Enter.
        win.update(|app, window, cx| {
            app.state.detail =
                Some(DetailPageState::new(DetailKind::Thread("t1".into()), false, serde_json::json!({ "name": "T" })));
            let fh = app.detail_composer_input.read(cx).focus_handle(cx);
            window.focus(&fh, cx);
            cx.notify();
        });
        win.draw();
        for k in keys {
            win.simulate_keystroke(k);
        }

        // 4. Login screen (Password & Pair modes): focus each field, type, Tab, Enter.
        win.update(|app, window, cx| {
            app.state.detail = None;
            app.state.authenticated = false;
            app.state.auth_mode = AuthScreenMode::Password;
            let fh = app.login_password_input.read(cx).focus_handle(cx);
            window.focus(&fh, cx);
            cx.notify();
        });
        win.draw();
        for k in ["p", "w", "tab", "a", "enter", "escape", "backspace"] {
            win.simulate_keystroke(k);
        }
        win.update(|app, window, cx| {
            app.state.auth_mode = AuthScreenMode::Pair;
            let fh = app.login_code_input.read(cx).focus_handle(cx);
            window.focus(&fh, cx);
            cx.notify();
        });
        win.draw();
        for k in ["1", "2", "tab", "x", "enter", "escape"] {
            win.simulate_keystroke(k);
        }

        // 5. All tabs + archive inputs + overlays (Search, Agents, Threads, Tasks, Usage, Watches, Files, Settings).
        for tab in
            [Tab::Chat, Tab::Agents, Tab::Threads, Tab::Usage, Tab::Search, Tab::Watches, Tab::Files, Tab::Settings]
        {
            win.update(|app, _, cx| {
                app.state.authenticated = true;
                app.state.tab = tab;
                cx.notify();
            });
            win.draw();
            for k in ["a", "tab", "down", "enter", "escape"] {
                win.simulate_keystroke(k);
            }
        }

        // 6. Modal sheets & dialogs (ThemePicker, ServerConfig, AuditLog, ConfirmDialog).
        win.update(|app, window, cx| {
            app.state.sheet = Some(ActiveSheet::ThemePicker);
            let fh = app.seed_input.read(cx).focus_handle(cx);
            window.focus(&fh, cx);
            cx.notify();
        });
        win.draw();
        for k in ["#", "1", "2", "3", "4", "5", "6", "enter", "escape"] {
            win.simulate_keystroke(k);
        }

        win.update(|app, window, cx| {
            app.state.config_resp = Some(ConfigResponse {
                config: serde_json::json!({}),
                toml: "[server]\nport = 8417\n".into(),
                meta: serde_json::json!({}),
                ..Default::default()
            });
            app.state.config_mode_raw = true;
            app.state.sheet = Some(ActiveSheet::ServerConfig);
            let fh = app.config_toml_input.read(cx).focus_handle(cx);
            window.focus(&fh, cx);
            cx.notify();
        });
        win.draw();
        for k in ["a", "shift-enter", "b", "backspace", "ctrl-z", "escape"] {
            win.simulate_keystroke(k);
        }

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
        for k in ["a", "tab", "escape"] {
            win.simulate_keystroke(k);
        }

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn live_motion_stop_turn_and_copy_paste_never_panic() {
        let _guard = WINDOW_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let _motion = crate::motion::TestReducedMotionGuard::new(false);
        let mut cx = TestApp::new();
        let tmp = std::env::temp_dir().join(format!("seimei-gpui-crashtest-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&tmp);

        let mut win = cx.open_window(|window, cx| {
            let mut app = SeimeiApp::new(
                LaunchConfig { data_dir: Some(tmp.clone()), freeze_motion: false, ..Default::default() },
                window,
                cx,
            );
            assert!(app.client.is_none(), "offline test must not connect to a paired server");
            assert!(app.device_session.is_none(), "offline test must not load a real device pairing");
            app.state.authenticated = true;
            app.state.online = true;
            app.state.connecting = false;
            app.state.tab = Tab::Chat;
            app.state.lane = ChatLane::Chat;
            app.state.session.busy = true;
            app.state.workers.push(seimei_client::models::WorkerInfo {
                id: "w1".into(),
                name: "worker-a".into(),
                state: "running".into(),
                ..Default::default()
            });
            app.state.workers.push(seimei_client::models::WorkerInfo {
                id: "w2".into(),
                name: "worker-b".into(),
                state: "running".into(),
                ..Default::default()
            });
            for i in 1..=30u64 {
                if let Some(ev) = EventRecord::from_value(serde_json::json!({
                    "id": i,
                    "t": 1700000000.0 + i as f64,
                    "type": if i % 2 == 0 { "assistant" } else { "user" },
                    "text": format!("Prompt {i}: hello world with `code` and **bold** text.")
                })) {
                    app.state.events.push(ev);
                }
            }
            app.state.events_rev = 1;
            app
        });

        // Draw several frames while busy (morph_loader + chat-stop-in + spinning drawer badges).
        for _ in 0..5 {
            cx.background_executor().advance_clock(Duration::from_millis(40));
            cx.run_until_parked();
            win.draw();
        }

        // Simulate clicking Stop (stop_pending = true -> morph_loader(22.0) inside chat-stop).
        win.update(|app, _, cx| {
            app.state.stop_pending = true;
            cx.notify();
        });
        for _ in 0..5 {
            cx.background_executor().advance_clock(Duration::from_millis(40));
            cx.run_until_parked();
            win.draw();
        }

        // Simulate turn stopping (busy = false, stop_pending = false -> loaders unmount).
        win.update(|app, _, cx| {
            app.state.session.busy = false;
            app.state.stop_pending = false;
            app.on_chat_state_updated(true, cx);
            cx.notify();
        });
        for _ in 0..5 {
            cx.background_executor().advance_clock(Duration::from_millis(40));
            cx.run_until_parked();
            win.draw();
        }

        // Simulate busy again + pasting a prompt while busy (switches chat-stop to chat-send).
        win.update(|app, window, cx| {
            app.state.session.busy = true;
            cx.write_to_clipboard(gpui::ClipboardItem::new_string(
                "pasted prompt caf\u{00E9} \u{2014} \u{1F680}\nsecond line\nthird line".into(),
            ));
            let fh = app.composer_input.read(cx).focus_handle(cx);
            window.focus(&fh, cx);
            cx.notify();
        });
        win.draw();
        cx.background_executor().advance_clock(Duration::from_millis(40));
        cx.run_until_parked();
        win.simulate_keystroke("ctrl-v");
        win.simulate_keystroke("up");
        win.simulate_keystroke("down");
        win.simulate_keystroke("home");
        win.simulate_keystroke("end");
        win.draw();
        cx.background_executor().advance_clock(Duration::from_millis(40));
        cx.run_until_parked();
        win.simulate_keystroke("ctrl-a");
        win.simulate_keystroke("ctrl-c");
        win.simulate_keystroke("ctrl-v");
        win.draw();

        // Simulate scrolling with smooth_scroll active.
        win.simulate_event(ScrollWheelEvent {
            position: point(px(400.0), px(300.0)),
            delta: ScrollDelta::Lines(point(0.0, 3.0)),
            modifiers: Default::default(),
            touch_phase: TouchPhase::Moved,
        });
        for _ in 0..10 {
            cx.background_executor().advance_clock(Duration::from_millis(20));
            cx.run_until_parked();
            win.draw();
        }

        // Simulate Detail view (Worker + Thread + Session) with busy + stop_pending + copy/paste.
        for kind in [DetailKind::Worker("w1".into()), DetailKind::Thread("t1".into()), DetailKind::Session(1234)] {
            win.update(|app, window, cx| {
                let mut d = DetailPageState::new(
                    kind,
                    false,
                    serde_json::json!({ "name": "agent", "state": "running", "status": "busy" }),
                );
                d.events.push(
                    EventRecord::from_value(serde_json::json!({
                        "id": 1,
                        "t": 1700000001.0,
                        "type": "user",
                        "text": "do the thing caf\u{00E9} \u{2014} \u{1F680}"
                    }))
                    .unwrap(),
                );
                d.events.push(
                    EventRecord::from_value(serde_json::json!({
                        "id": 2,
                        "t": 1700000002.0,
                        "type": "tool",
                        "tool": "Bash",
                        "summary": "running tests"
                    }))
                    .unwrap(),
                );
                d.stop_pending = true;
                app.state.detail = Some(d);
                let fh = app.detail_composer_input.read(cx).focus_handle(cx);
                window.focus(&fh, cx);
                cx.notify();
            });
            for _ in 0..4 {
                cx.background_executor().advance_clock(Duration::from_millis(40));
                cx.run_until_parked();
                win.draw();
            }
            win.simulate_keystroke("ctrl-v");
            win.simulate_keystroke("ctrl-a");
            win.simulate_keystroke("ctrl-c");
            win.simulate_keystroke("ctrl-v");
            win.update(|app, _, cx| {
                if let Some(d) = &mut app.state.detail {
                    d.stop_pending = false;
                    d.meta["state"] = serde_json::json!("idle");
                }
                cx.notify();
            });
            for _ in 0..3 {
                cx.background_executor().advance_clock(Duration::from_millis(40));
                cx.run_until_parked();
                win.draw();
            }
        }

        // Simulate unfocused Ctrl+V (type-to-focus paste) + right-click context menu.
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
        cx.background_executor().advance_clock(Duration::from_millis(40));
        cx.run_until_parked();
        win.draw();

        // Simulate running activity group + morph_loader(18) + morph_loader(40) + morph_loader(22) simultaneously.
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
        for _ in 0..6 {
            cx.background_executor().advance_clock(Duration::from_millis(40));
            cx.run_until_parked();
            win.draw();
        }

        // Simulate real mouse move / click / drag / right-click across retained RailView + ActiveScreenView + PacedAnimView.
        for step in 0..10 {
            let x = 100.0 + (step as f32) * 80.0;
            let y = 100.0 + (step as f32) * 50.0;
            win.simulate_event(gpui::MouseMoveEvent {
                position: point(px(x), px(y)),
                pressed_button: None,
                modifiers: Default::default(),
            });
            cx.background_executor().advance_clock(Duration::from_millis(35));
            cx.run_until_parked();
            win.draw();
            win.simulate_event(gpui::MouseDownEvent {
                button: gpui::MouseButton::Left,
                position: point(px(x), px(y)),
                modifiers: Default::default(),
                click_count: 1,
                first_mouse: false,
            });
            win.simulate_event(gpui::MouseMoveEvent {
                position: point(px(x + 40.0), px(y + 10.0)),
                pressed_button: Some(gpui::MouseButton::Left),
                modifiers: Default::default(),
            });
            win.simulate_event(gpui::MouseUpEvent {
                button: gpui::MouseButton::Left,
                position: point(px(x + 40.0), px(y + 10.0)),
                modifiers: Default::default(),
                click_count: 1,
            });
            cx.background_executor().advance_clock(Duration::from_millis(35));
            cx.run_until_parked();
            win.draw();
        }

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn smooth_scroll_does_not_double_step_or_rubber_band_in_virtualized_chat() {
        let _guard = WINDOW_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let _motion = crate::motion::TestReducedMotionGuard::new(false);
        crate::smooth_scroll::clear_caches();
        crate::views::chat::clear_caches();
        let clock = crate::smooth_scroll::TestClockGuard::new();
        let mut cx = TestApp::new();
        let tmp = std::env::temp_dir().join(format!("seimei-gpui-scroll-reg-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        let _ = std::fs::create_dir_all(&tmp);
        let data_dir = tmp.clone();

        let mut win = cx.open_window(move |window, cx| {
            let mut app = SeimeiApp::new(
                LaunchConfig { data_dir: Some(data_dir), freeze_motion: false, ..Default::default() },
                window,
                cx,
            );
            app.state.authenticated = true;
            app.state.online = true;
            app.state.connecting = false;
            app.state.tab = Tab::Chat;
            app.state.lane = ChatLane::Chat;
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
                if let Some(ev) = EventRecord::from_value(serde_json::json!({
                    "id": i,
                    "t": 1700000000.0 + i as f64,
                    "type": if i % 2 == 0 { "assistant" } else { "user" },
                    "text": body
                })) {
                    app.state.events.push(ev);
                }
            }
            app.state.events_rev = 1;
            app.chat_scroll.scroll_to_bottom();
            app
        });

        win.draw();
        win.draw();
        let initial_off_y: f32 = win.update(|app, _, _| app.chat_scroll.offset().y.into());
        assert!(initial_off_y < -500.0, "expected chat to start scrolled to bottom, got {initial_off_y}");

        // First wheel notch advances one smooth ~1/60s step on the wheel frame without double-stepping.
        win.simulate_event(ScrollWheelEvent {
            position: point(px(600.0), px(400.0)),
            delta: ScrollDelta::Lines(point(0.0, 3.0)),
            modifiers: Default::default(),
            touch_phase: TouchPhase::Moved,
        });
        let off_after_ev1: f32 = win.update(|app, _, _| app.chat_scroll.offset().y.into());
        let step1 = off_after_ev1 - initial_off_y;
        assert!(
            step1 > 20.0 && step1 < 55.0,
            "first wheel frame should advance one smooth step without double-stepping: step1={step1}"
        );
        // Immediate second wheel notch must not take an extra 1/60s jump before real frame time elapses.
        win.simulate_event(ScrollWheelEvent {
            position: point(px(600.0), px(400.0)),
            delta: ScrollDelta::Lines(point(0.0, 3.0)),
            modifiers: Default::default(),
            touch_phase: TouchPhase::Moved,
        });
        let off_after_ev2: f32 = win.update(|app, _, _| app.chat_scroll.offset().y.into());
        let step2 = off_after_ev2 - off_after_ev1;
        assert!(
            (0.0..120.0).contains(&step2),
            "rapid second wheel event should advance one smooth step without teleporting: step2={step2}"
        );

        // Incoming streaming delta during an upward glide must unpin instead of yanking back to bottom.
        win.update(|app, _, _| {
            app.on_chat_delta_received(false);
            assert!(!app.state.chat_pinned, "streaming delta must not re-pin during upward scroll");
        });

        // Draw frames until the upward glide settles and verify distance from bottom increased cleanly.
        for _ in 0..40 {
            clock.advance(Duration::from_millis(16));
            cx.run_until_parked();
            win.draw();
            if !crate::smooth_scroll::has_active() {
                break;
            }
        }
        assert!(!crate::smooth_scroll::has_active(), "expected upward glide to settle within 40 frames");
        let (max_after, off_after) =
            win.update(|app, _, _| (f32::from(app.chat_scroll.max_offset().y), f32::from(app.chat_scroll.offset().y)));
        assert!(
            max_after + off_after > 200.0,
            "expected chat to remain scrolled well above bottom after upward glide, max={max_after} off={off_after}"
        );

        // Programmatic animate_to_bottom must wake the pump and reach the bottom from idle.
        win.draw();
        win.update(|app, _, _| {
            crate::smooth_scroll::animate_to_bottom(crate::smooth_scroll::CHAT, &app.chat_scroll);
        });
        assert!(crate::smooth_scroll::has_active());
        for _ in 0..40 {
            clock.advance(Duration::from_millis(16));
            cx.run_until_parked();
            win.draw();
            if !crate::smooth_scroll::has_active() {
                break;
            }
        }
        let (max_end, off_end) =
            win.update(|app, _, _| (f32::from(app.chat_scroll.max_offset().y), f32::from(app.chat_scroll.offset().y)));
        assert!(
            (max_end + off_end).abs() <= 2.0,
            "expected animate_to_bottom to settle at bottom, max={max_end} off={off_end}"
        );

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn drag_select_and_ctrl_c_copy_works_in_chat_and_detail_views() {
        let _guard = WINDOW_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let mut cx = TestApp::new();
        let tmp = std::env::temp_dir().join(format!("seimei-gpui-copytest-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        let _ = std::fs::create_dir_all(&tmp);
        let data_dir = tmp.clone();

        let mut win = cx.open_window(move |window, cx| {
            let mut app = SeimeiApp::new(
                LaunchConfig { data_dir: Some(data_dir), freeze_motion: true, ..Default::default() },
                window,
                cx,
            );
            app.state.authenticated = true;
            app.state.online = true;
            app.state.connecting = false;
            app.state.tab = Tab::Chat;
            app.state.lane = ChatLane::Chat;
            app.state.events.push(
                EventRecord::from_value(serde_json::json!({
                    "id": 1,
                    "t": 1700000001.0,
                    "type": "user",
                    "text": "User selectable message alpha beta"
                }))
                .unwrap(),
            );
            app.state.events.push(
                EventRecord::from_value(serde_json::json!({
                    "id": 2,
                    "t": 1700000002.0,
                    "type": "assistant",
                    "text": "Assistant paragraph hello world\n\n```rust\nlet answer = 42;\n```"
                }))
                .unwrap(),
            );
            app.state.events.push(
                EventRecord::from_value(serde_json::json!({
                    "id": 3,
                    "t": 1700000003.0,
                    "type": "approval",
                    "aid": "a-copy-1",
                    "action": "command",
                    "title": "Run check",
                    "detail": "cargo test --workspace"
                }))
                .unwrap(),
            );
            app.state.events_rev = 1;
            app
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
                if focus_composer {
                    let fh = app.composer_input.read(cx).focus_handle(cx);
                    window.focus(&fh, cx);
                } else {
                    window.focus(&app.root_focus, cx);
                }
            });
            win.draw();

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
            win.draw();

            let (owner, selected) = crate::components::markdown::test_active_selection()
                .unwrap_or_else(|| panic!("expected non-empty selection for key '{key}'"));
            assert_eq!(owner, key);
            assert!(!selected.is_empty(), "selection text must be non-empty for '{key}'");

            // Mouse-down in selectable text must move focus out of the composer to root_focus.
            let root_focused = win.update(|app, window, _| app.root_focus.is_focused(window));
            assert!(root_focused, "drag selection should blur composer to root_focus for '{key}'");

            if focus_composer {
                win.update(|app, window, cx| {
                    let fh = app.composer_input.read(cx).focus_handle(cx);
                    window.focus(&fh, cx);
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

        // Assistant paragraph (unfocused + focused composer + ctrl-shift-c).
        let a_unfocused = drag_and_copy(&mut win, "ev-2-b0", false, "ctrl-c");
        assert!(a_unfocused.contains("Assistant"), "unexpected assistant slice: {a_unfocused:?}");
        assert!(!win.read(|app, _| app.is_timestamp_expanded(2)), "drag selection must not toggle message timestamp");
        let a_focused = drag_and_copy(&mut win, "ev-2-b0", true, "ctrl-c");
        assert_eq!(a_focused, a_unfocused);
        let a_shift = drag_and_copy(&mut win, "ev-2-b0", false, "ctrl-shift-c");
        assert_eq!(a_shift, a_unfocused);

        // Code block (unfocused + focused composer).
        let c_unfocused = drag_and_copy(&mut win, "code-txt-ev-2-b1", false, "ctrl-c");
        assert!(
            c_unfocused.contains("answer") || c_unfocused.contains("let"),
            "unexpected code slice: {c_unfocused:?}"
        );
        let c_focused = drag_and_copy(&mut win, "code-txt-ev-2-b1", true, "ctrl-c");
        assert_eq!(c_focused, c_unfocused);

        // User bubble text (unfocused + focused composer).
        let u_unfocused = drag_and_copy(&mut win, "u-msg-txt-1", false, "ctrl-c");
        assert!(u_unfocused.contains("User"), "unexpected user slice: {u_unfocused:?}");
        assert!(
            !win.read(|app, _| app.is_timestamp_expanded(1)),
            "drag selection must not toggle user bubble timestamp"
        );
        let u_focused = drag_and_copy(&mut win, "u-msg-txt-1", true, "ctrl-c");
        assert_eq!(u_focused, u_unfocused);

        // Approval card detail body (scroll to bottom first so it clears the composer dock).
        win.update(|app, _, _| app.chat_scroll.scroll_to_bottom());
        win.draw();
        let appr_copy = drag_and_copy(&mut win, "chat-appr-det-3", false, "ctrl-c");
        assert!(appr_copy.contains("cargo"), "unexpected approval slice: {appr_copy:?}");

        // Escape clears the active selection.
        win.simulate_keystroke("escape");
        win.draw();
        assert!(crate::components::markdown::test_active_selection().is_none());

        // Composer with its own selection still copies its own selection on Ctrl+C.
        win.update(|app, window, cx| {
            app.composer_input.update(cx, |inp, cx| {
                inp.set_value("composer text", cx);
                inp.select_all(cx);
            });
            let fh = app.composer_input.read(cx).focus_handle(cx);
            window.focus(&fh, cx);
        });
        win.draw();
        win.simulate_keystroke("ctrl-c");
        let comp_clip = win.read(|_, cx| cx.read_from_clipboard().and_then(|item| item.text())).unwrap_or_default();
        assert_eq!(comp_clip, "composer text");

        // Detail view user bubble + assistant message.
        win.update(|app, window, cx| {
            let mut d = DetailPageState::new(
                DetailKind::Worker("w-copy".into()),
                false,
                serde_json::json!({ "name": "CopyWorker", "state": "idle" }),
            );
            d.events.push(
                EventRecord::from_value(serde_json::json!({
                    "id": 10,
                    "t": 1700000010.0,
                    "type": "user",
                    "text": "Detail user prompt text"
                }))
                .unwrap(),
            );
            d.events.push(
                EventRecord::from_value(serde_json::json!({
                    "id": 11,
                    "t": 1700000011.0,
                    "type": "assistant",
                    "text": "Detail assistant reply text"
                }))
                .unwrap(),
            );
            app.state.detail = Some(d);
            window.focus(&app.root_focus, cx);
            cx.notify();
        });
        let du = drag_and_copy(&mut win, "det-ubub-txt-10", false, "ctrl-c");
        assert!(du.contains("Detail"), "unexpected detail user slice: {du:?}");
        let da = drag_and_copy(&mut win, "det-11-b0", false, "ctrl-c");
        assert!(da.contains("Detail"), "unexpected detail assistant slice: {da:?}");

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn table_and_chart_tool_buttons_use_m3e_connected_group_layout() {
        let _guard = WINDOW_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let mut cx = TestApp::new();
        let tmp = std::env::temp_dir().join(format!("seimei-gpui-toolsize-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        let _ = std::fs::create_dir_all(&tmp);
        let data_dir = tmp.clone();

        let mut win = cx.open_window(move |window, cx| {
            let mut app = SeimeiApp::new(
                LaunchConfig { data_dir: Some(data_dir), freeze_motion: true, ..Default::default() },
                window,
                cx,
            );
            app.state.authenticated = true;
            app.state.online = true;
            app.state.connecting = false;
            app.state.tab = Tab::Chat;
            app.state.lane = ChatLane::Chat;
            app.state.events.push(
                EventRecord::from_value(serde_json::json!({
                    "id": 203,
                    "t": 1700000002.0,
                    "type": "assistant",
                    "text": "| Col | Val |\n|---|---|\n| a | 1 |"
                }))
                .unwrap(),
            );
            app.state.events_rev = 9003;
            app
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

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn expanding_thinking_while_working_scrolls_to_bottom_without_bouncing() {
        let _guard = WINDOW_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let _motion = crate::motion::TestReducedMotionGuard::new(false);
        crate::smooth_scroll::clear_caches();
        crate::views::chat::clear_caches();
        let clock = crate::smooth_scroll::TestClockGuard::new();
        let mut cx = TestApp::new();
        let tmp = std::env::temp_dir().join(format!("seimei-gpui-think-scroll-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        let _ = std::fs::create_dir_all(&tmp);
        let data_dir = tmp.clone();

        let mut win = cx.open_window(move |window, cx| {
            let mut app = SeimeiApp::new(
                LaunchConfig { data_dir: Some(data_dir), freeze_motion: false, ..Default::default() },
                window,
                cx,
            );
            app.state.authenticated = true;
            app.state.online = true;
            app.state.connecting = false;
            app.state.tab = Tab::Chat;
            app.state.lane = ChatLane::Chat;
            app.state.session.busy = true;
            for i in 1..=60u64 {
                if let Some(ev) = EventRecord::from_value(serde_json::json!({
                    "id": i,
                    "t": 1700000000.0 + i as f64,
                    "type": if i % 2 == 0 { "assistant" } else { "user" },
                    "text": format!("History message {i}: {}", "filler text ".repeat(14)),
                })) {
                    app.state.events.push(ev);
                }
            }
            // Live working activity group with many reasoning thoughts + running tool call.
            for idx in 0..20u64 {
                let id = 61 + idx;
                if let Some(ev) = EventRecord::from_value(serde_json::json!({
                    "id": id,
                    "t": 1700000100.0 + id as f64,
                    "type": "reasoning",
                    "turn_id": 99,
                    "text": format!("Investigating root cause step {idx} in scroll pipeline."),
                })) {
                    app.state.events.push(ev);
                }
            }
            if let Some(ev) = EventRecord::from_value(serde_json::json!({
                "id": 81u64,
                "t": 1700000181.0,
                "type": "tool",
                "turn_id": 99,
                "tool_id": "t1",
                "name": "Bash",
                "summary": "run tests",
                "cmd": "cargo test",
            })) {
                app.state.events.push(ev);
            }
            app.state.last_id = 81;
            app.state.events_rev = 1;
            app.chat_scroll.scroll_to_bottom();
            app
        });

        win.draw();
        win.draw();
        let (max_before, off_before) =
            win.update(|app, _, _| (f32::from(app.chat_scroll.max_offset().y), f32::from(app.chat_scroll.offset().y)));
        assert!((max_before + off_before).abs() <= 2.0, "expected chat at bottom before expand");

        // Expand the live thinking/activity block (id = 61).
        win.update(|app, _, cx| {
            app.state.expanded_activities.insert(61);
            cx.notify();
        });
        win.draw();
        let max_after_expand: f32 = win.update(|app, _, _| app.chat_scroll.max_offset().y.into());
        assert!(
            max_after_expand > max_before + 300.0,
            "expanding thinking should grow scroll height: before={max_before}, after={max_after_expand}"
        );

        // Scroll all the way down via mouse wheel while streaming deltas and new thoughts arrive.
        let mut prev_off_y: f32 = win.update(|app, _, _| app.chat_scroll.offset().y.into());
        let mut prev_max_y: f32 = win.update(|app, _, _| app.chat_scroll.max_offset().y.into());
        let mut next_ev_id = 82u64;
        for step in 0..24 {
            win.simulate_event(ScrollWheelEvent {
                position: point(px(600.0), px(400.0)),
                delta: ScrollDelta::Lines(point(0.0, -3.0)),
                modifiers: Default::default(),
                touch_phase: TouchPhase::Moved,
            });
            if step == 6 {
                // Completing the running tool removes its live tail box while the expanded group straddles the viewport.
                let ev_id = next_ev_id;
                next_ev_id += 1;
                win.update(|app, _, cx| {
                    if let Some(ev) = EventRecord::from_value(serde_json::json!({
                        "id": ev_id,
                        "t": 1700000250.0,
                        "type": "tool_result",
                        "turn_id": 99,
                        "tool_id": "t1",
                        "output": "ok",
                    })) {
                        app.state.events.push(ev.clone());
                        app.state.last_id = ev_id;
                        app.state.events_rev = app.state.events_rev.wrapping_add(1);
                        app.on_chat_event_added(&ev, false, cx);
                        cx.notify();
                    }
                });
            } else if step % 3 == 0 {
                let ev_id = next_ev_id;
                next_ev_id += 1;
                win.update(|app, _, cx| {
                    if let Some(ev) = EventRecord::from_value(serde_json::json!({
                        "id": ev_id,
                        "t": 1700000200.0 + ev_id as f64,
                        "type": "reasoning",
                        "turn_id": 99,
                        "text": format!("Additional live thought {ev_id}.\n").repeat(6),
                    })) {
                        app.state.events.push(ev.clone());
                        app.state.last_id = ev_id;
                        app.state.events_rev = app.state.events_rev.wrapping_add(1);
                        app.on_chat_event_added(&ev, false, cx);
                        cx.notify();
                    }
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
                clock.advance(Duration::from_millis(16));
                cx.run_until_parked();
                win.draw();
                let (cur_max_y, cur_off_y) = win.update(|app, _, _| {
                    (f32::from(app.chat_scroll.max_offset().y), f32::from(app.chat_scroll.offset().y))
                });
                // Offset may move up only when content above shrank and clamped the viewport, never into a bounce.
                let at_bottom = (cur_max_y + cur_off_y).abs() <= 2.0;
                let shrink = (prev_max_y - cur_max_y).max(0.0);
                assert!(
                    cur_off_y <= prev_off_y + shrink + 2.0 || at_bottom,
                    "downward scroll bounced back up away from bottom at step={step}: prev={prev_off_y}, cur={cur_off_y}, prev_max={prev_max_y}, max={cur_max_y}"
                );
                prev_off_y = cur_off_y;
                prev_max_y = cur_max_y;
            }
        }

        // Let the final downward glide settle and confirm we stay pinned at the very bottom.
        for _ in 0..40 {
            clock.advance(Duration::from_millis(16));
            cx.run_until_parked();
            win.draw();
            let cur_off_y: f32 = win.update(|app, _, _| app.chat_scroll.offset().y.into());
            assert!(
                cur_off_y <= prev_off_y + 2.0,
                "settling downward scroll bounced back up: prev={prev_off_y}, cur={cur_off_y}"
            );
            prev_off_y = cur_off_y;
            if !crate::smooth_scroll::has_active() {
                break;
            }
        }
        let (max_end, off_end, pinned_end) = win.update(|app, _, _| {
            (f32::from(app.chat_scroll.max_offset().y), f32::from(app.chat_scroll.offset().y), app.state.chat_pinned)
        });
        assert!(
            (max_end + off_end).abs() <= 4.0 && pinned_end,
            "expected expanded thinking live-scroll to reach and stay at bottom: max={max_end}, off={off_end}, pinned={pinned_end}"
        );

        // Also verify Worker Detail (#spage) expanded thinking + live delta scroll-to-bottom without bouncing.
        win.update(|app, _, cx| {
            let mut d = DetailPageState::new(
                DetailKind::Worker("w-think".into()),
                false,
                serde_json::json!({ "name": "worker-think", "state": "running" }),
            );
            d.loading = false;
            d.events.push(
                EventRecord::from_value(serde_json::json!({
                    "id": 1,
                    "t": 1700000001.0,
                    "type": "task",
                    "text": "Investigate scroll bounce"
                }))
                .unwrap(),
            );
            d.events.push(
                EventRecord::from_value(serde_json::json!({
                    "id": 2,
                    "t": 1700000002.0,
                    "type": "reasoning",
                    "text": "Deep worker thinking line.\n".repeat(60)
                }))
                .unwrap(),
            );
            app.state.detail = Some(d);
            app.detail_scroll.scroll_to_bottom();
            cx.notify();
        });
        win.draw();
        win.draw();
        // Expand the worker detail activity group ("act-2").
        win.update(|app, _, cx| {
            let mut h = DefaultHasher::new();
            "act-2".hash(&mut h);
            app.state.expanded_activities.insert(h.finish());
            cx.notify();
        });
        win.draw();
        let mut prev_det_y: f32 = win.update(|app, _, _| app.detail_scroll.offset().y.into());
        for step in 0..20 {
            win.simulate_event(ScrollWheelEvent {
                position: point(px(600.0), px(400.0)),
                delta: ScrollDelta::Lines(point(0.0, -3.0)),
                modifiers: Default::default(),
                touch_phase: TouchPhase::Moved,
            });
            win.update(|app, _, cx| {
                app.on_worker_delta("w-think", &format!("Worker stream line {step}.\n"), cx);
                cx.notify();
            });
            for _ in 0..3 {
                clock.advance(Duration::from_millis(16));
                cx.run_until_parked();
                win.draw();
                let cur_y: f32 = win.update(|app, _, _| app.detail_scroll.offset().y.into());
                assert!(
                    cur_y <= prev_det_y + 2.0,
                    "detail downward scroll bounced up at step={step}: prev={prev_det_y}, cur={cur_y}"
                );
                prev_det_y = cur_y;
            }
        }
        for _ in 0..40 {
            clock.advance(Duration::from_millis(16));
            cx.run_until_parked();
            win.draw();
            if !crate::smooth_scroll::has_active() {
                break;
            }
        }
        let (det_max, det_off) = win
            .update(|app, _, _| (f32::from(app.detail_scroll.max_offset().y), f32::from(app.detail_scroll.offset().y)));
        assert!(
            (det_max + det_off).abs() <= 4.0,
            "expected detail view to settle at bottom: max={det_max}, off={det_off}"
        );

        let _ = std::fs::remove_dir_all(&tmp);
    }

    type RecordedRequest = (String, String, Option<String>);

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
                                    let body = r#"{"ok":true}"#;
                                    let resp = format!(
                                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nSet-Cookie: {expected_cookie}; HttpOnly; Path=/\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                                        body.len()
                                    );
                                    let _ = stream.write_all(resp.as_bytes());
                                    return;
                                }

                                if !is_authed {
                                    let body = r#"{"error":"unauthorized"}"#;
                                    let resp = format!(
                                        "HTTP/1.1 401 Unauthorized\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                                        body.len()
                                    );
                                    let _ = stream.write_all(resp.as_bytes());
                                    return;
                                }

                                if method == "POST" && path == "/api/auth/logout" {
                                    lo.store(true, Ordering::Relaxed);
                                    let body = r#"{"ok":true}"#;
                                    let resp = format!(
                                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                                        body.len()
                                    );
                                    let _ = stream.write_all(resp.as_bytes());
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
                                let resp = format!(
                                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                                    body.len()
                                );
                                let _ = stream.write_all(resp.as_bytes());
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
        let tmp = std::env::temp_dir().join(format!("seimei-gpui-autologin-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(&tmp).unwrap();
        let saved = cache::SavedSession { server: server.base.clone(), cookie: Some("seimei=persisted-tok".into()) };
        cache::save_session(&tmp, &saved).unwrap();

        let mut cx = TestApp::new();
        let data_dir = tmp.clone();
        let expected_base = server.base.clone();
        let win = cx.open_window(move |window, cx| {
            let app = SeimeiApp::new(
                LaunchConfig { data_dir: Some(data_dir), freeze_motion: true, ..Default::default() },
                window,
                cx,
            );
            assert_eq!(app.login_server_input.read(cx).value(), expected_base);
            assert!(app.state.authenticated);
            assert!(app.state.connecting);
            assert!(app.client.is_some());
            app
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
        assert!(
            !reqs.iter().any(|(_, p, _)| p == "/api/auth/password"),
            "auto-login must not prompt or post password, got: {reqs:?}"
        );
        assert_eq!(cache::load_saved_session(&tmp), Some(saved));

        drop(win);
        drop(server);
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn boot_with_expired_saved_session_clears_file_and_returns_to_login() {
        let _guard = WINDOW_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let server = MockAuthServer::start("seimei=fresh-tok");
        let tmp = std::env::temp_dir().join(format!("seimei-gpui-expired-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(&tmp).unwrap();
        let stale = cache::SavedSession { server: server.base.clone(), cookie: Some("seimei=expired-tok".into()) };
        cache::save_session(&tmp, &stale).unwrap();

        let mut cx = TestApp::new();
        let data_dir = tmp.clone();
        let mut win = cx.open_window(move |window, cx| {
            SeimeiApp::new(
                LaunchConfig { data_dir: Some(data_dir), freeze_motion: true, ..Default::default() },
                window,
                cx,
            )
        });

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
        assert_eq!(cache::load_saved_session(&tmp), None, "expired session.json must be removed on 401");

        // Verify no retry loop runs after falling back to login.
        std::thread::sleep(Duration::from_millis(50));
        cx.run_until_parked();
        let history_hits = server.requests().iter().filter(|(_, p, _)| p.starts_with("/api/history")).count();
        assert_eq!(history_hits, 1, "expired session must not retry /api/history in a loop");

        drop(win);
        drop(server);
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn password_login_persists_session_and_logout_or_sse_401_clears_it() {
        let _guard = WINDOW_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let server = MockAuthServer::start("seimei=login-tok");
        let tmp = std::env::temp_dir().join(format!("seimei-gpui-logout-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(&tmp).unwrap();

        let mut cx = TestApp::new();
        let data_dir = tmp.clone();
        let mut win = cx.open_window(move |window, cx| {
            SeimeiApp::new(
                LaunchConfig { data_dir: Some(data_dir), freeze_motion: true, ..Default::default() },
                window,
                cx,
            )
        });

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
        assert_eq!(cache::load_saved_session(&tmp), Some(expected.clone()));
        let raw_file = std::fs::read_to_string(cache::session_file_path(&tmp)).unwrap();
        assert!(!raw_file.contains("super-secret-pw"), "plaintext password must never be written to session.json");
        assert!(win.read(|app, cx| app.login_password_input.read(cx).value().is_empty()));

        // SSE StreamStatus::Unauthorized clears the saved session and returns to login.
        win.update(|app, _, cx| {
            app.handle_stream_event(StreamEvent::Status(StreamStatus::Unauthorized), cx);
        });
        assert!(!win.read(|app, _| app.state.authenticated));
        assert_eq!(cache::load_saved_session(&tmp), None);
        assert_eq!(win.read(|app, cx| app.login_server_input.read(cx).value().to_string()), server.base);

        // Log back in and verify explicit logout calls /api/auth/logout and clears session.json.
        win.update(|app, window, cx| {
            app.login_password_input.update(cx, |i, cx| i.set_value("super-secret-pw", cx));
            app.submit_password_login(window, cx);
        });
        let relogged = pump_until(&mut cx, || win.read(|app, _| app.state.authenticated && app.state.online));
        assert!(relogged);
        assert_eq!(cache::load_saved_session(&tmp), Some(expected));

        win.update(|app, _, cx| {
            app.run_confirm_action(ConfirmAction::Logout, cx);
        });
        // Saved session is cleared immediately even before the logout HTTP round-trip completes.
        assert_eq!(cache::load_saved_session(&tmp), None);

        let logged_out = pump_until(&mut cx, || win.read(|app, _| !app.state.authenticated));
        assert!(logged_out, "expected explicit logout to reset auth state");
        assert_eq!(cache::load_saved_session(&tmp), None);
        assert!(win.read(|app, _| app.client.is_none()));
        assert_eq!(win.read(|app, cx| app.login_server_input.read(cx).value().to_string()), server.base);
        assert!(
            server
                .requests()
                .iter()
                .any(|(m, p, c)| m == "POST" && p == "/api/auth/logout" && c.as_deref() == Some("seimei=login-tok")),
            "expected POST /api/auth/logout with session cookie"
        );

        drop(win);
        drop(server);
        let _ = std::fs::remove_dir_all(&tmp);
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
}
