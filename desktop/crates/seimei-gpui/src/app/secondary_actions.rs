//! Auth, search, watches, gallery, lightbox, sheets, settings, and file/artifact actions on SeimeiApp.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui::{Context, Focusable, Window, point, px};
use seimei_client::api::{ApiError, SeimeiClient, encode_path_segment};
use seimei_client::auth::AuthMode;
use seimei_client::device::{self, Pairing, Session};
use seimei_client::format::now_secs;
use seimei_client::models::{ConfigResponse, SearchHit};
use serde_json::{Value, json};

use crate::state::{ActiveSheet, AuthScreenMode, ChatLane, DetailKind, LightboxState, Tab};
use crate::views::{config_editor, login, secondary};

use super::SeimeiApp;

const PAIR_403_DEVICE_MSG: &str =
    "Sign in again to continue (pairing new devices requires a password or browser login).";
const PAIR_403_FRESH_MSG: &str = "Sign in again to continue";

/// Maps a 403 pairing/revoke response into a clear user-facing error message.
pub(crate) fn pair_403_message(is_device_auth: bool, server_msg: &str) -> String {
    if is_device_auth {
        PAIR_403_DEVICE_MSG.into()
    } else if server_msg.trim().is_empty() {
        PAIR_403_FRESH_MSG.into()
    } else {
        format!("{PAIR_403_FRESH_MSG} ({})", server_msg.trim())
    }
}

/// Formats a safe single path component without traversal characters and with an optional extension.
pub(crate) fn sanitize_filename(raw: &str, fallback: &str, forced_ext: Option<&str>) -> String {
    let base = raw.rsplit(['/', '\\']).next().unwrap_or("").trim();
    let mut clean: String =
        base.chars().map(|c| if c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_') { c } else { '-' }).collect();
    while clean.contains("..") {
        clean = clean.replace("..", ".");
    }
    let clean = clean.trim_matches(['.', '-', '_']);
    let mut name = if clean.is_empty() { fallback.to_string() } else { clean.chars().take(80).collect() };
    if let Some(ext) = forced_ext {
        let dot_ext = format!(".{}", ext.trim_start_matches('.'));
        if !name.to_ascii_lowercase().ends_with(&dot_ext.to_ascii_lowercase()) {
            name.push_str(&dot_ext);
        }
    }
    name
}

/// Builds a safe local temp filename for an HTML or SVG artifact.
pub(crate) fn sanitized_artifact_filename(id: &str, title: &str, kind: &str) -> String {
    let ext = if kind.eq_ignore_ascii_case("svg") { "svg" } else { "html" };
    let stem = if title.trim().is_empty() { id } else { title };
    let safe_id = sanitize_filename(id, "art", None);
    let safe_title = sanitize_filename(stem, "artifact", Some(ext));
    format!("{safe_id}-{safe_title}")
}

/// Extracts a safe local filename from a relative API download path such as `api/files/pic.png` or `api/local?raw=1&path=...`.
pub(crate) fn filename_from_api_path(api_path: &str, fallback: &str) -> String {
    if let Some((_, query)) = api_path.split_once('?') {
        for (k, v) in url::form_urlencoded::parse(query.as_bytes()) {
            if k == "path" || k == "name" {
                let candidate = v.rsplit(['/', '\\']).next().unwrap_or("");
                if !candidate.trim().is_empty() {
                    return sanitize_filename(candidate, fallback, None);
                }
            }
        }
    }
    let path_only = api_path.split('?').next().unwrap_or(api_path);
    let seg = path_only.rsplit('/').next().unwrap_or("");
    let decoded = url::form_urlencoded::parse(format!("k={seg}").as_bytes())
        .next()
        .map(|(_, v)| v.into_owned())
        .unwrap_or_else(|| seg.to_string());
    sanitize_filename(&decoded, fallback, None)
}

/// Normalizes a pairing computer name with `device::host_name()` fallback and 60-character cap.
pub(crate) fn normalize_computer_name(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() { device::host_name() } else { trimmed.chars().take(60).collect() }
}

fn downloads_dir(data_dir: &std::path::Path) -> PathBuf {
    data_dir.join("downloads")
}

fn artifacts_dir(data_dir: &std::path::Path) -> PathBuf {
    data_dir.join("artifacts")
}

impl SeimeiApp {
    /// Routes 401/Unpaired errors through central auth loss and returns any remaining message to display.
    pub(crate) fn handle_api_error(&mut self, err: ApiError, cx: &mut Context<Self>) -> Option<String> {
        match err {
            ApiError::Unpaired => {
                self.handle_auth_loss(Some(ApiError::Unpaired.to_string()), true, cx);
                None
            }
            ApiError::Unauthorized => {
                self.handle_auth_loss(Some("Session expired. Sign in again.".into()), false, cx);
                None
            }
            other => Some(other.to_string()),
        }
    }

    // ---------- auth actions ----------

    /// Cycles keyboard focus across visible login/pairing fields on Tab / Shift+Tab.
    pub fn focus_next_login_field(&mut self, reverse: bool, window: &mut Window, cx: &mut Context<Self>) {
        let handles = match self.state.auth_mode {
            AuthScreenMode::Password => {
                vec![
                    self.login_server_input.read(cx).focus_handle(cx),
                    self.login_password_input.read(cx).focus_handle(cx),
                ]
            }
            AuthScreenMode::Pair => vec![
                self.login_server_input.read(cx).focus_handle(cx),
                self.login_code_input.read(cx).focus_handle(cx),
                self.login_name_input.read(cx).focus_handle(cx),
            ],
        };
        if handles.is_empty() {
            return;
        }
        let cur = handles.iter().position(|h| h.is_focused(window));
        let next = match cur {
            Some(i) if reverse => (i + handles.len() - 1) % handles.len(),
            Some(i) => (i + 1) % handles.len(),
            None if reverse => handles.len() - 1,
            None => 0,
        };
        window.focus(&handles[next], cx);
        cx.notify();
    }

    pub fn submit_password_login(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        if self.state.auth_busy {
            return;
        }
        let server_raw = self.login_server_input.read(cx).value().trim().to_string();
        let password = self.login_password_input.read(cx).value().to_string();
        let server = match device::normalize(&server_raw) {
            Ok(s) => s,
            Err(e) => {
                self.state.auth_error = Some(e);
                self.state.connecting = false;
                cx.notify();
                return;
            }
        };
        self.remember_last_server(&server);
        self.state.auth_busy = true;
        self.state.auth_error = None;
        cx.notify();

        let rx = self.runtime.dispatch(async move {
            // Probe /api/auth/me first so unauthenticated (--dev/local) servers attach cleanly without a password.
            let probe = SeimeiClient::new(server.clone(), AuthMode::none());
            if let Ok(me) = probe.me().await
                && !me.auth
            {
                return Ok(Ok(probe));
            }
            match SeimeiClient::login_password(&server, &password).await {
                Ok(client) => Ok(Ok(client)),
                Err(err) => Ok(Err(err)),
            }
        });
        self.spawn_bg(rx, cx, |app, res, cx| match res {
            Ok(Ok(client)) => {
                app.login_password_input.update(cx, |i, cx| i.set_value(String::new(), cx));
                app.state.authenticated = true;
                app.state.auth_busy = false;
                app.client = Some(client.clone());
                app.load_initial_after_auth(client, cx);
            }
            Ok(Err(err)) => {
                let is_401 = matches!(err, ApiError::Unauthorized | ApiError::Status(401, _));
                app.state.auth_busy = false;
                app.state.connecting = false;
                app.state.auth_error = Some(err.to_string());
                if is_401 {
                    login::request_password_refocus();
                }
                cx.notify();
            }
            Err(e) => {
                app.state.auth_busy = false;
                app.state.connecting = false;
                app.state.auth_error = Some(e);
                cx.notify();
            }
        });
    }

    pub fn submit_device_pair(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        if self.state.auth_busy {
            return;
        }
        if self.device_session.is_some() {
            self.state.auth_error = Some("This computer is already paired. Unpair it in Settings first.".into());
            cx.notify();
            return;
        }
        let server_raw = self.login_server_input.read(cx).value().trim().to_string();
        let code = self.login_code_input.read(cx).value().trim().to_string();
        let name_raw = self.login_name_input.read(cx).value().trim().to_string();
        let base = match device::normalize(&server_raw) {
            Ok(s) => s,
            Err(e) => {
                self.state.auth_error = Some(e);
                self.state.connecting = false;
                cx.notify();
                return;
            }
        };
        if code.is_empty() {
            self.state.auth_error = Some("Enter the 8-character pairing code.".into());
            cx.notify();
            return;
        }
        let name = normalize_computer_name(&name_raw);
        let dir = self.data_dir.clone();
        self.remember_last_server(&base);
        self.state.auth_busy = true;
        self.state.auth_error = None;
        cx.notify();

        let rx = self.runtime.dispatch(async move {
            let srv = device::Server::new(&base);
            let brand = srv.hello().await.map_err(|e| e.to_string())?;
            let key = device::new_key();
            let device_id = srv.claim(&code, &name, &key).await.map_err(|e| e.to_string())?;
            let pairing = Pairing { server: base.clone(), device: device_id, name, brand: Some(brand) };
            device::save(&dir, &pairing, &key)?;
            let session = Arc::new(Session::new(pairing, key, Box::new(|_, _| {})));
            Ok((base, session))
        });

        self.spawn_bg(rx, cx, |app, res, cx| match res {
            Ok((base, session)) => {
                app.login_code_input.update(cx, |i, cx| i.set_value(String::new(), cx));
                app.host.start(&app.runtime, session.clone());
                app.device_session = Some(session.clone());
                let client = SeimeiClient::new(base, AuthMode::device(session));
                app.state.authenticated = true;
                app.state.auth_busy = false;
                app.client = Some(client.clone());
                app.load_initial_after_auth(client, cx);
            }
            Err(e) => {
                app.state.auth_busy = false;
                app.state.connecting = false;
                app.state.auth_error = Some(e);
                cx.notify();
            }
        });
    }

    pub fn load_initial_after_auth(&mut self, client: SeimeiClient, cx: &mut Context<Self>) {
        self.bootstrap_session(client, cx);
    }

    // ---------- watches, gallery, lightbox, downloads ----------

    pub fn refresh_watches(&mut self, cx: &mut Context<Self>) {
        let Some(c) = self.client.clone() else { return };
        if self.state.watches.is_empty() {
            self.state.watches_loading = true;
            cx.notify();
        }
        let rx = self.runtime.dispatch(async move {
            match c.watches().await {
                Ok(v) => Ok(Ok(v)),
                Err(e) => Ok(Err(e)),
            }
        });
        self.spawn_bg(rx, cx, move |app, res, cx| {
            app.state.watches_loading = false;
            match res {
                Ok(Ok(v)) => {
                    app.state.watches = v;
                }
                Ok(Err(err)) => {
                    let _ = app.handle_api_error(err, cx);
                }
                Err(_) => {}
            }
            cx.notify();
        });
    }

    /// Removes a watch rule with `"Removed"` / error snackbar feedback (matching web/pages.js).
    pub fn remove_watch_now(&mut self, id: String, cx: &mut Context<Self>) {
        let Some(c) = self.client.clone() else { return };
        let wid = id.clone();
        self.state.sheet = None;
        cx.notify();
        let rx = self.runtime.dispatch(async move {
            match c.watch_remove(&wid).await {
                Ok(_) => Ok(Ok(())),
                Err(e) => Ok(Err(e)),
            }
        });
        self.spawn_bg(rx, cx, move |app, res, cx| match res {
            Ok(Ok(())) => {
                app.state.watches.retain(|w| w.id != id);
                app.show_snack("Removed".into(), None, cx);
                app.refresh_watches(cx);
            }
            Ok(Err(err)) => {
                if let Some(msg) = app.handle_api_error(err, cx) {
                    app.show_snack(msg, None, cx);
                }
            }
            Err(e) => app.show_snack(e, None, cx),
        });
    }

    pub fn refresh_gallery(&mut self, cx: &mut Context<Self>) {
        let Some(c) = self.client.clone() else { return };
        let rx = self.runtime.dispatch(async move {
            match c.gallery().await {
                Ok(v) => Ok(Ok(v)),
                Err(e) => Ok(Err(e)),
            }
        });
        self.spawn_bg(rx, cx, move |app, res, cx| match res {
            Ok(Ok(mut v)) => {
                if let Value::Array(items) = v["items"].take() {
                    let imgs: Vec<String> = items
                        .iter()
                        .filter(|it| it["type"].as_str() == Some("image"))
                        .filter_map(|it| it["file"].as_str().map(|f| format!("api/files/{f}?w=thumb")))
                        .collect();
                    app.state.gallery = items;
                    app.prefetch_media(imgs, cx);
                    cx.notify();
                }
            }
            Ok(Err(err)) => {
                let _ = app.handle_api_error(err, cx);
            }
            Err(_) => {}
        });
    }

    pub fn open_lightbox(&mut self, full_path: String, thumb_path: Option<String>, cx: &mut Context<Self>) {
        let download_path = if full_path.contains('?') {
            if full_path.contains("download=1") { full_path.clone() } else { format!("{full_path}&download=1") }
        } else {
            format!("{full_path}?download=1")
        };
        let mut lb = LightboxState::new(full_path.clone(), thumb_path, download_path);
        lb.full_url = Some(full_path.clone());
        self.state.lightbox = Some(lb);
        self.prefetch_media(vec![full_path], cx);
        cx.notify();
    }

    /// Downloads an uploaded file from the Files gallery through the authenticated client and opens it locally.
    pub fn download_gallery_upload(&mut self, file_id: String, name: String, cx: &mut Context<Self>) {
        let Some(c) = self.client.clone() else { return };
        let safe = sanitize_filename(&name, &sanitize_filename(&file_id, "file", None), None);
        let dest = downloads_dir(&self.data_dir).join(&safe);
        let dest_c = dest.clone();
        let rx = self.runtime.dispatch(async move {
            match c.upload_download(&file_id, &dest_c).await {
                Ok(_) => Ok(Ok(dest_c)),
                Err(e) => Ok(Err(e)),
            }
        });
        self.spawn_bg(rx, cx, move |app, res, cx| match res {
            Ok(Ok(path)) => match seimei_client::run::open(&path.to_string_lossy()) {
                Ok(()) => app.show_snack(format!("Opened {safe}"), None, cx),
                Err(e) => app.show_snack(format!("Saved {safe}, couldn't open: {e}"), None, cx),
            },
            Ok(Err(err)) => {
                if let Some(msg) = app.handle_api_error(err, cx) {
                    app.show_snack(format!("Download failed: {msg}"), None, cx);
                }
            }
            Err(e) => app.show_snack(format!("Download failed: {e}"), None, cx),
        });
    }

    /// Downloads the active lightbox image through the authenticated client and opens the saved local file.
    pub fn download_lightbox_image(&mut self, download_path: String, cx: &mut Context<Self>) {
        let Some(c) = self.client.clone() else { return };
        let safe = filename_from_api_path(&download_path, "image.png");
        let dest = downloads_dir(&self.data_dir).join(&safe);
        let dest_c = dest.clone();
        let rx = self.runtime.dispatch(async move {
            match c.download_to_file(&download_path, &dest_c).await {
                Ok(_) => Ok(Ok(dest_c)),
                Err(e) => Ok(Err(e)),
            }
        });
        self.spawn_bg(rx, cx, move |app, res, cx| match res {
            Ok(Ok(path)) => match seimei_client::run::open(&path.to_string_lossy()) {
                Ok(()) => app.show_snack(format!("Saved and opened {safe}"), None, cx),
                Err(e) => app.show_snack(format!("Saved to {}, couldn't open: {e}", path.display()), None, cx),
            },
            Ok(Err(err)) => {
                if let Some(msg) = app.handle_api_error(err, cx) {
                    app.show_snack(format!("Download failed: {msg}"), None, cx);
                }
            }
            Err(e) => app.show_snack(format!("Download failed: {e}"), None, cx),
        });
    }

    /// Downloads `api/export` through the authenticated client into local downloads and opens the folder.
    pub fn download_export(&mut self, cx: &mut Context<Self>) {
        let Some(c) = self.client.clone() else { return };
        let stamp = now_secs() as u64;
        let filename = format!("seimei-export-{stamp}.jsonl.gz");
        let dir = downloads_dir(&self.data_dir);
        let dest = dir.join(&filename);
        let dest_c = dest.clone();
        self.show_snack("Downloading data export...".into(), None, cx);
        let rx = self.runtime.dispatch(async move {
            match c.download_export(&dest_c).await {
                Ok(_) => Ok(Ok(dest_c)),
                Err(e) => Ok(Err(e)),
            }
        });
        self.spawn_bg(rx, cx, move |app, res, cx| match res {
            Ok(Ok(path)) => {
                let target = path.parent().unwrap_or(&path);
                let _ = seimei_client::run::open(&target.to_string_lossy());
                app.show_snack(format!("Saved {}", path.display()), None, cx);
            }
            Ok(Err(err)) => {
                if let Some(msg) = app.handle_api_error(err, cx) {
                    app.show_snack(format!("Export failed: {msg}"), None, cx);
                }
            }
            Err(e) => app.show_snack(format!("Export failed: {e}"), None, cx),
        });
    }

    /// Downloads the Android APK from `api/app/seimei.apk` through the authenticated client.
    pub fn download_android_apk(&mut self, cx: &mut Context<Self>) {
        let Some(c) = self.client.clone() else { return };
        let dest = downloads_dir(&self.data_dir).join("seimei.apk");
        let dest_c = dest.clone();
        self.show_snack("Downloading Android APK...".into(), None, cx);
        let rx = self.runtime.dispatch(async move {
            match c.download_to_file("api/app/seimei.apk", &dest_c).await {
                Ok(_) => Ok(Ok(dest_c)),
                Err(e) => Ok(Err(e)),
            }
        });
        self.spawn_bg(rx, cx, move |app, res, cx| match res {
            Ok(Ok(path)) => {
                let target = path.parent().unwrap_or(&path);
                let _ = seimei_client::run::open(&target.to_string_lossy());
                app.show_snack(format!("Saved {}", path.display()), None, cx);
            }
            Ok(Err(err)) => {
                if let Some(msg) = app.handle_api_error(err, cx) {
                    app.show_snack(format!("Download failed: {msg}"), None, cx);
                }
            }
            Err(e) => app.show_snack(format!("Download failed: {e}"), None, cx),
        });
    }

    /// Downloads a local server file through `api/local?download=1` and opens it locally.
    pub fn download_local_file(&mut self, path: String, name: String, cx: &mut Context<Self>) {
        let Some(c) = self.client.clone() else { return };
        let fallback = path.rsplit(['/', '\\']).next().unwrap_or("file");
        let safe = sanitize_filename(if name.trim().is_empty() { fallback } else { &name }, "file", None);
        let dest = downloads_dir(&self.data_dir).join(&safe);
        let dest_c = dest.clone();
        let rx = self.runtime.dispatch(async move {
            match c.local_download(&path, &dest_c).await {
                Ok(_) => Ok(Ok(dest_c)),
                Err(e) => Ok(Err(e)),
            }
        });
        self.spawn_bg(rx, cx, move |app, res, cx| match res {
            Ok(Ok(local_path)) => match seimei_client::run::open(&local_path.to_string_lossy()) {
                Ok(()) => app.show_snack(format!("Downloaded and opened {safe}"), None, cx),
                Err(e) => app.show_snack(format!("Saved {}, couldn't open: {e}", local_path.display()), None, cx),
            },
            Ok(Err(err)) => {
                if let Some(msg) = app.handle_api_error(err, cx) {
                    app.show_snack(format!("Download failed: {msg}"), None, cx);
                }
            }
            Err(e) => app.show_snack(format!("Download failed: {e}"), None, cx),
        });
    }

    // ---------- pairing & devices ----------

    pub fn generate_pair_code(&mut self, cx: &mut Context<Self>) {
        let Some(c) = self.client.clone() else { return };
        let is_device_auth = matches!(c.auth(), AuthMode::Device(_));
        self.state.pair_error = None;
        cx.notify();

        let rx = self.runtime.dispatch(async move {
            match c.device_pair().await {
                Ok(v) => Ok(Ok(v)),
                Err(e) => Ok(Err(e)),
            }
        });
        self.spawn_bg(rx, cx, move |app, res, cx| match res {
            Ok(Ok(v)) => {
                let code = v["code"].as_str().unwrap_or("").to_string();
                let exp_ts = v["expires"].as_f64().or_else(|| v["expires"].as_i64().map(|i| i as f64));
                if !code.is_empty() {
                    app.state.pair_expires_at = exp_ts;
                    app.state.pair_code = Some((code, String::new()));
                    app.state.pair_error = None;
                    if let Some(target_exp) = exp_ts
                        && !app.freeze_motion
                    {
                        app.start_pair_countdown(target_exp, cx);
                    }
                    cx.notify();
                } else {
                    let msg = "Server returned an empty pairing code.".to_string();
                    app.state.pair_error = Some(msg.clone());
                    app.show_snack(msg, None, cx);
                }
            }
            Ok(Err(ApiError::Status(403, server_msg))) => {
                let msg = pair_403_message(is_device_auth, &server_msg);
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

    fn start_pair_countdown(&self, expected_exp: f64, cx: &mut Context<Self>) {
        cx.spawn(async move |weak, cx| {
            loop {
                cx.background_executor().timer(Duration::from_secs(1)).await;
                let keep_going = weak.update(cx, |app, cx| {
                    if app.state.sheet != Some(ActiveSheet::Devices) {
                        app.state.pair_code = None;
                        app.state.pair_expires_at = None;
                        return false;
                    }
                    if app.state.pair_expires_at != Some(expected_exp) {
                        return false;
                    }
                    if expected_exp - now_secs() <= 0.0 {
                        app.state.pair_code = None;
                        app.state.pair_expires_at = None;
                        cx.notify();
                        return false;
                    }
                    cx.notify();
                    true
                });
                if !matches!(keep_going, Ok(true)) {
                    break;
                }
            }
        })
        .detach();
    }

    /// Closes the active secondary sheet and resets ephemeral pairing code / config editor state.
    pub fn close_secondary_sheet(&mut self, cx: &mut Context<Self>) {
        if matches!(self.state.sheet, Some(ActiveSheet::Devices)) {
            self.state.pair_code = None;
            self.state.pair_expires_at = None;
            self.state.pair_error = None;
        } else if matches!(self.state.sheet, Some(ActiveSheet::ServerConfig)) {
            config_editor::clear_form_input_cache();
            self.state.config_form_draft = Value::Null;
        }
        self.state.sheet_req_gen = self.state.sheet_req_gen.wrapping_add(1);
        self.state.sheet = None;
        crate::smooth_scroll::cancel(crate::smooth_scroll::MODAL);
        crate::smooth_scroll::cancel(crate::smooth_scroll::AUDIT);
        crate::smooth_scroll::cancel(crate::smooth_scroll::LOCAL_FILE);
        crate::smooth_scroll::cancel(crate::smooth_scroll::ARTIFACT);
        cx.notify();
    }

    // ---------- server config ----------

    pub fn load_server_config(&mut self, cx: &mut Context<Self>) {
        let Some(c) = self.client.clone() else { return };
        self.state.sheet_req_gen = self.state.sheet_req_gen.wrapping_add(1);
        let req_gen = self.state.sheet_req_gen;

        self.state.config_saving = false;
        self.state.config_error = None;
        self.state.config_status_msg = None;
        self.state.config_dirty = false;
        self.state.server_config = None;
        self.state.config_resp = None;
        config_editor::clear_form_input_cache();
        cx.notify();

        let rx = self.runtime.dispatch(async move {
            match c.config_get_typed().await {
                Ok(resp) => Ok(Ok(resp)),
                Err(e) => Ok(Err(e)),
            }
        });
        self.spawn_bg(rx, cx, move |app, res, cx| {
            if app.state.sheet_req_gen != req_gen || !matches!(app.state.sheet, Some(ActiveSheet::ServerConfig)) {
                return;
            }
            match res {
                Ok(Ok(resp)) => {
                    app.state.config_form_draft = config_editor::make_form_draft(&resp.config);
                    if app.state.config_open_sections.is_empty() {
                        app.state.config_open_sections.insert("server".into());
                    }
                    app.config_toml_input.update(cx, |i, cx| i.set_value(resp.toml.clone(), cx));
                    app.state.config_resp = Some(resp);
                    app.state.config_dirty = false;
                    app.state.config_error = None;
                    config_editor::clear_form_input_cache();
                    cx.notify();
                }
                Ok(Err(err)) => {
                    if let Some(msg) = app.handle_api_error(err, cx) {
                        app.state.config_error = Some(msg);
                        cx.notify();
                    }
                }
                Err(e) => {
                    app.state.config_error = Some(e);
                    cx.notify();
                }
            }
        });
    }

    /// Switches ServerConfig between Form mode and Raw TOML mode with two-way draft sync.
    pub fn switch_config_mode(&mut self, to_raw: bool, cx: &mut Context<Self>) {
        if self.state.config_mode_raw == to_raw {
            return;
        }
        self.state.config_error = None;
        if to_raw {
            if self.state.config_dirty {
                match config_editor::draft_to_toml(&self.state.config_form_draft) {
                    Ok(toml_text) => {
                        self.config_toml_input.update(cx, |i, cx| i.set_value(toml_text, cx));
                    }
                    Err(err) => {
                        self.state.config_error = Some(err);
                        cx.notify();
                        return;
                    }
                }
            }
        } else {
            let current_toml = self.config_toml_input.read(cx).value().to_string();
            let saved_toml = self.state.config_resp.as_ref().map(|r| r.toml.as_str()).unwrap_or("");
            if current_toml != saved_toml || self.state.config_dirty {
                let fallback = self.state.config_resp.as_ref().map(|r| &r.config).unwrap_or(&Value::Null);
                self.state.config_form_draft = config_editor::toml_to_draft(&current_toml, fallback);
                self.state.config_dirty = true;
                config_editor::clear_form_input_cache();
            }
        }
        self.state.config_mode_raw = to_raw;
        cx.notify();
    }

    pub fn save_server_config(&mut self, cx: &mut Context<Self>) {
        if self.state.config_saving {
            return;
        }
        let Some(c) = self.client.clone() else { return };
        let payload = if self.state.config_mode_raw {
            let toml_text = self.config_toml_input.read(cx).value().to_string();
            if toml_text.trim().is_empty() {
                self.state.config_error = Some("Config TOML cannot be empty.".into());
                cx.notify();
                return;
            }
            json!({ "toml": toml_text })
        } else {
            match config_editor::draft_to_payload(&self.state.config_form_draft) {
                Ok(body) => body,
                Err(err) => {
                    self.state.config_error = Some(err);
                    cx.notify();
                    return;
                }
            }
        };

        self.state.config_saving = true;
        self.state.config_error = None;
        self.state.config_status_msg = None;
        self.state.server_config = None;
        cx.notify();

        let req_gen = self.state.sheet_req_gen;
        let c_theme = c.clone();
        let rx = self.runtime.dispatch(async move {
            match c.put_config(payload).await {
                Ok(resp) => {
                    let theme_changed = resp["changed"].as_array().is_some_and(|arr| {
                        arr.iter().filter_map(Value::as_str).any(|k| k == "theme" || k.starts_with("theme."))
                    });
                    let fresh_theme = if theme_changed { c_theme.me().await.ok().and_then(|m| m.theme) } else { None };
                    Ok(Ok((resp, fresh_theme)))
                }
                Err(e) => Ok(Err(e)),
            }
        });
        self.spawn_bg(rx, cx, move |app, res, cx| {
            app.state.config_saving = false;
            if app.state.sheet_req_gen != req_gen {
                return;
            }
            match res {
                Ok(Ok((resp, fresh_theme))) => {
                    let restart_required = resp["restart_required"].as_bool().unwrap_or(false);
                    let changed: Vec<String> = resp["changed"]
                        .as_array()
                        .map(|arr| arr.iter().filter_map(Value::as_str).map(String::from).collect())
                        .unwrap_or_default();
                    if let Ok(parsed) = serde_json::from_value::<ConfigResponse>(resp.clone()) {
                        if !parsed.toml.is_empty() {
                            app.config_toml_input.update(cx, |i, cx| i.set_value(parsed.toml.clone(), cx));
                        }
                        app.state.config_form_draft = config_editor::make_form_draft(&parsed.config);
                        app.state.config_resp = Some(parsed);
                        config_editor::clear_form_input_cache();
                    }
                    app.state.config_dirty = false;
                    let banner = if restart_required {
                        if changed.is_empty() {
                            "Saved. Restart the server for changes to take effect.".to_string()
                        } else {
                            format!("Saved ({}). Restart the server to apply changes.", changed.join(", "))
                        }
                    } else if changed.is_empty() {
                        "No changes to save.".to_string()
                    } else {
                        format!("Saved and applied live ({}).", changed.join(", "))
                    };
                    app.state.config_status_msg = Some((banner, restart_required));
                    app.state.server_config = Some(json!({
                        "restart_required": restart_required,
                        "saved_live": !restart_required,
                        "changed": changed,
                    }));
                    app.state.config_error = None;
                    if let Some(st) = fresh_theme {
                        app.state.server_theme = Some(st);
                        app.theme_dirty = true;
                    }
                    let snack_text = if restart_required { "Saved (restart required)" } else { "Config saved" };
                    app.show_snack(snack_text.into(), None, cx);
                    cx.notify();
                }
                Ok(Err(err)) => {
                    if let Some(msg) = app.handle_api_error(err, cx) {
                        app.state.config_error = Some(msg);
                        cx.notify();
                    }
                }
                Err(e) => {
                    app.state.config_error = Some(e);
                    cx.notify();
                }
            }
        });
    }

    // ---------- search & sheets ----------

    pub fn clear_search(&mut self, cx: &mut Context<Self>) {
        self.search_debounce_task = None;
        self.state.search_gen = self.state.search_gen.wrapping_add(1);
        self.search_input.update(cx, |i, cx| i.set_value(String::new(), cx));
        self.state.search_hits.clear();
        self.state.search_more = false;
        self.state.search_loading = false;
        self.state.search_error = None;
        cx.notify();
    }

    pub fn schedule_search(&mut self, q: String, cx: &mut Context<Self>) {
        self.state.search_error = None;
        if q.trim().is_empty() {
            self.search_debounce_task = None;
            self.state.search_gen = self.state.search_gen.wrapping_add(1);
            self.state.search_hits.clear();
            self.state.search_more = false;
            self.state.search_loading = false;
            cx.notify();
            return;
        }
        self.search_debounce_task = Some(cx.spawn(async move |weak, cx| {
            cx.background_executor().timer(Duration::from_millis(250)).await;
            let _ = weak.update(cx, |app, cx| app.run_search(q, None, cx));
        }));
    }

    pub fn run_search(&mut self, q: String, before: Option<f64>, cx: &mut Context<Self>) {
        self.search_debounce_task = None;
        let Some(c) = self.client.clone() else { return };
        let q = q.trim().to_string();
        if q.is_empty() {
            return;
        }
        if before.is_some() && self.state.search_loading {
            return;
        }
        self.state.search_gen = self.state.search_gen.wrapping_add(1);
        let req_gen = self.state.search_gen;
        self.state.search_loading = true;
        self.state.search_error = None;
        cx.notify();
        let append = before.is_some();
        let rx = self.runtime.dispatch(async move {
            match c.search(&q, before).await {
                Ok(r) => Ok(Ok(r)),
                Err(e) => Ok(Err(e)),
            }
        });
        self.spawn_bg(rx, cx, move |app, res, cx| {
            if app.state.search_gen != req_gen {
                return;
            }
            app.state.search_loading = false;
            match res {
                Ok(Ok(r)) => {
                    if append {
                        app.state.search_hits.extend(r.hits);
                    } else {
                        app.state.search_hits = r.hits;
                    }
                    app.state.search_more = r.more;
                    app.state.search_error = None;
                }
                Ok(Err(err)) => {
                    if let Some(msg) = app.handle_api_error(err, cx) {
                        app.state.search_error = Some(msg.clone());
                        app.show_snack(format!("Search failed: {msg}"), None, cx);
                    }
                }
                Err(e) => {
                    app.state.search_error = Some(e.clone());
                    app.show_snack(format!("Search failed: {e}"), None, cx);
                }
            }
            cx.notify();
        });
    }

    /// Jumps from a search hit into the matching Chat, Trajectory, Thread, or Worker timeline and flashes the message.
    pub fn jump_to_search_hit(&mut self, hit: SearchHit, cx: &mut Context<Self>) {
        match hit.where_in.as_str() {
            "thread" => {
                if hit.id > 0 {
                    self.open_detail_at_event(DetailKind::Thread(hit.log), hit.id.to_string(), cx);
                } else {
                    self.open_thread_detail(hit.log, cx);
                }
            }
            "worker" => {
                if hit.id > 0 {
                    self.open_detail_at_event(DetailKind::Worker(hit.log), hit.id.to_string(), cx);
                } else {
                    self.open_worker_detail(hit.log, cx);
                }
            }
            _ => {
                let is_traj = hit.lane.as_deref() == Some("t");
                self.state.lane = if is_traj { ChatLane::Trajectory } else { ChatLane::Chat };
                self.navigate_tab(Tab::Chat, cx);
                if hit.id > 0 {
                    self.jump_to_search_chat_event(hit.id, is_traj, cx);
                }
            }
        }
    }

    fn jump_to_search_chat_event(&mut self, target_id: u64, is_traj: bool, cx: &mut Context<Self>) {
        self.state.flash_event_id = Some(target_id);
        self.state.flash_until = Some(Instant::now() + Duration::from_millis(1400));
        self.state.chat_pinned = false;

        let already_loaded = self.state.events.iter().any(|e| e.id == target_id);
        if already_loaded {
            self.expand_trace_and_scroll_to_chat_event(target_id, is_traj);
            self.schedule_chat_flash_clear(target_id, cx);
            cx.notify();
            return;
        }

        let Some(c) = self.client.clone() else {
            self.schedule_chat_flash_clear(target_id, cx);
            cx.notify();
            return;
        };
        let mut cursor = self.state.events.first().map(|e| e.id).unwrap_or(0);
        if cursor == 0 || cursor <= target_id {
            self.schedule_chat_flash_clear(target_id, cx);
            cx.notify();
            return;
        }
        let rx = self.runtime.dispatch(async move {
            let mut pages = Vec::new();
            for _ in 0..6 {
                let hist = match c.history(Some(cursor), 200).await {
                    Ok(h) => h,
                    Err(e) => return Ok(Err(e)),
                };
                if hist.events.is_empty() {
                    break;
                }
                let oldest = hist.events.first().map(|e| e.id).unwrap_or(0);
                let found = hist.events.iter().any(|e| e.id == target_id);
                pages.push(hist.events);
                if found || oldest == 0 || oldest >= cursor {
                    break;
                }
                cursor = oldest;
            }
            let total: usize = pages.iter().map(Vec::len).sum();
            let mut collected = Vec::with_capacity(total);
            for mut page in pages.into_iter().rev() {
                collected.append(&mut page);
            }
            Ok(Ok(collected))
        });
        self.spawn_bg(rx, cx, move |app, res, cx| {
            if let Ok(Ok(older)) = res
                && !older.is_empty()
            {
                app.record_approval_outcomes(&older);
                let imgs = super::collect_event_images(&older);
                let existing_first = app.state.events.first().map(|e| e.id).unwrap_or(u64::MAX);
                let mut prepend: Vec<_> = older.into_iter().filter(|e| e.id < existing_first).collect();
                prepend.append(&mut app.state.events);
                app.state.events = prepend;
                app.state.events_rev = app.state.events_rev.wrapping_add(1);
                if !imgs.is_empty() {
                    app.prefetch_media(imgs, cx);
                }
            }
            app.state.flash_event_id = Some(target_id);
            app.state.flash_until = Some(Instant::now() + Duration::from_millis(1400));
            app.expand_trace_and_scroll_to_chat_event(target_id, is_traj);
            app.schedule_chat_flash_clear(target_id, cx);
            cx.notify();
        });
    }

    fn expand_trace_and_scroll_to_chat_event(&mut self, target_id: u64, is_traj: bool) {
        if let Some(ev) = self.state.events.iter().find(|e| e.id == target_id)
            && let Some(tid) = ev.turn_id
        {
            self.state.expanded_traces.insert(tid);
            if let Some(final_id) = self
                .state
                .events
                .iter()
                .find(|e| e.kind == "turn_done" && (e.turn_id == Some(tid) || e.merged_turn_ids.contains(&tid)))
                .and_then(|e| e.u64_field("final_id"))
            {
                self.state.expanded_traces.insert(final_id);
            }
        }
        let lane_events: Vec<u64> = self
            .state
            .events
            .iter()
            .filter(|e| if is_traj { e.is_trajectory() } else { !e.is_trajectory() })
            .map(|e| e.id)
            .collect();
        if let Some(pos) = lane_events.iter().position(|&id| id == target_id) {
            let frac = pos as f32 / lane_events.len().max(1) as f32;
            let (key, handle) = if is_traj {
                (crate::smooth_scroll::TRAJ, &self.traj_scroll)
            } else {
                (crate::smooth_scroll::CHAT, &self.chat_scroll)
            };
            let max_y: f32 = handle.max_offset().y.into();
            if max_y > 0.0 {
                crate::smooth_scroll::animate_to(key, handle, -(max_y * frac));
            }
        }
    }

    fn schedule_chat_flash_clear(&self, target_id: u64, cx: &mut Context<Self>) {
        cx.spawn(async move |weak, cx| {
            cx.background_executor().timer(Duration::from_millis(1400)).await;
            let _ = weak.update(cx, |app, cx| {
                if app.state.flash_event_id == Some(target_id) {
                    app.state.flash_event_id = None;
                    app.state.flash_until = None;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    pub fn open_sheet(&mut self, sheet: ActiveSheet, cx: &mut Context<Self>) {
        self.state.sheet_req_gen = self.state.sheet_req_gen.wrapping_add(1);
        let req_gen = self.state.sheet_req_gen;
        self.state.sheet = Some(sheet.clone());
        match sheet {
            ActiveSheet::ThemePicker => {
                let seed = crate::theme::effective_seed(
                    self.state.phone_seed.as_ref(),
                    self.prefs.seed.as_deref(),
                    self.state.server_theme.as_ref(),
                );
                self.seed_input.update(cx, |i, cx| i.set_value(seed, cx));
                if crate::theme::should_fetch_phone_seed(&self.prefs.theme, self.state.phone_seed.as_ref()) {
                    self.fetch_phone_seed(cx);
                }
            }
            ActiveSheet::ServerConfig => {
                self.load_server_config(cx);
            }
            ActiveSheet::AuditLog => {
                self.state.audit_expanded.clear();
                if let Some(c) = self.client.clone() {
                    let rx = self.runtime.dispatch(async move {
                        match c.audit_typed(300).await {
                            Ok(resp) => Ok(Ok(resp.calls)),
                            Err(e) => Ok(Err(e)),
                        }
                    });
                    self.spawn_bg(rx, cx, move |app, res, cx| {
                        if app.state.sheet_req_gen != req_gen || !matches!(app.state.sheet, Some(ActiveSheet::AuditLog))
                        {
                            return;
                        }
                        match res {
                            Ok(Ok(calls)) => {
                                app.state.audit_calls = calls;
                                cx.notify();
                            }
                            Ok(Err(err)) => {
                                if let Some(msg) = app.handle_api_error(err, cx) {
                                    app.show_snack(format!("Couldn't load activity log: {msg}"), None, cx);
                                }
                            }
                            Err(e) => app.show_snack(format!("Couldn't load activity log: {e}"), None, cx),
                        }
                    });
                }
            }
            ActiveSheet::Devices => {
                self.state.pair_code = None;
                self.state.pair_expires_at = None;
                self.state.pair_error = None;
                self.state.app_info = None;
                if let Some(c) = self.client.clone() {
                    let rx = self.runtime.dispatch(async move {
                        let (app_res, devs_res) = tokio::join!(c.app_info(), c.devices());
                        Ok((app_res.ok(), devs_res))
                    });
                    self.spawn_bg(rx, cx, move |app, res, cx| {
                        if app.state.sheet_req_gen != req_gen || !matches!(app.state.sheet, Some(ActiveSheet::Devices))
                        {
                            return;
                        }
                        match res {
                            Ok((app_info, Ok(list))) => {
                                app.state.app_info = app_info;
                                app.state.devices = list;
                                cx.notify();
                            }
                            Ok((app_info, Err(err))) => {
                                app.state.app_info = app_info;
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
                        }
                    });
                }
            }
            ActiveSheet::Secrets => {
                if let Some(c) = self.client.clone() {
                    let rx = self.runtime.dispatch(async move {
                        match c.secrets().await {
                            Ok(list) => Ok(Ok(list)),
                            Err(e) => Ok(Err(e)),
                        }
                    });
                    self.spawn_bg(rx, cx, move |app, res, cx| {
                        if app.state.sheet_req_gen != req_gen || !matches!(app.state.sheet, Some(ActiveSheet::Secrets))
                        {
                            return;
                        }
                        match res {
                            Ok(Ok(list)) => {
                                app.state.secrets = list;
                                cx.notify();
                            }
                            Ok(Err(err)) => {
                                if let Some(msg) = app.handle_api_error(err, cx) {
                                    app.show_snack(format!("Couldn't load secrets: {msg}"), None, cx);
                                }
                            }
                            Err(e) => app.show_snack(format!("Couldn't load secrets: {e}"), None, cx),
                        }
                    });
                }
            }
            ActiveSheet::DetailInfo => {
                if let (Some(c), Some(detail)) = (self.client.clone(), self.state.detail.as_ref()) {
                    match &detail.kind {
                        DetailKind::Thread(id) => {
                            let tid = id.clone();
                            let rx = self
                                .runtime
                                .dispatch(async move { c.thread_metrics(&tid).await.map_err(|e| e.to_string()) });
                            self.spawn_bg(rx, cx, move |app, res, cx| {
                                if app.state.sheet_req_gen != req_gen {
                                    return;
                                }
                                if let (Ok(v), Some(d)) = (res, &mut app.state.detail)
                                    && !v["metrics"].is_null()
                                {
                                    d.metrics = Some(v["metrics"].clone());
                                    cx.notify();
                                }
                            });
                        }
                        DetailKind::Worker(id) => {
                            let wid = id.clone();
                            let rx = self
                                .runtime
                                .dispatch(async move { c.worker_metrics(&wid).await.map_err(|e| e.to_string()) });
                            self.spawn_bg(rx, cx, move |app, res, cx| {
                                if app.state.sheet_req_gen != req_gen {
                                    return;
                                }
                                if let (Ok(v), Some(d)) = (res, &mut app.state.detail)
                                    && !v["metrics"].is_null()
                                {
                                    d.metrics = Some(v["metrics"].clone());
                                    cx.notify();
                                }
                            });
                        }
                        _ => {}
                    }
                }
            }
            ActiveSheet::RenameThread { .. } => {
                let cur = self.state.detail.as_ref().and_then(|d| d.meta["name"].as_str()).unwrap_or("").to_string();
                self.thread_rename_input.update(cx, |i, cx| i.set_value(cur, cx));
            }
            _ => {}
        }
        cx.notify();
    }

    pub fn open_local_file(&mut self, path: String, start: usize, end: usize, cx: &mut Context<Self>) {
        self.state.sheet_req_gen = self.state.sheet_req_gen.wrapping_add(1);
        let req_gen = self.state.sheet_req_gen;
        self.state.local_file_resp = None;
        self.state.local_file_data = None;
        self.state.sheet = Some(ActiveSheet::LocalFile { path: path.clone(), start, end });
        if let Some(c) = self.client.clone() {
            let rx = self.runtime.dispatch(async move {
                match c.local_file_preview_typed(&path).await {
                    Ok(resp) => Ok(Ok(resp)),
                    Err(e) => Ok(Err(e)),
                }
            });
            self.spawn_bg(rx, cx, move |app, res, cx| {
                if app.state.sheet_req_gen != req_gen {
                    return;
                }
                match res {
                    Ok(Ok(resp)) => {
                        if resp.kind == "image" {
                            let raw = super::local_image_api_path(&resp.path);
                            let enc: String = url::form_urlencoded::byte_serialize(resp.path.as_bytes()).collect();
                            let dl = format!("api/local?raw=1&download=1&path={enc}");
                            app.state.sheet = None;
                            let mut lb = LightboxState::new(raw.clone(), Some(raw.clone()), dl);
                            lb.full_url = Some(raw.clone());
                            app.state.lightbox = Some(lb);
                            app.prefetch_media(vec![raw], cx);
                            cx.notify();
                            return;
                        }
                        app.state.local_file_resp = Some(resp);
                        if start > 0 {
                            secondary::scroll_local_file_to_line(start);
                        } else {
                            // Reset the shared scroll handle when opening a file from the top,
                            // otherwise the previous file's scroll position leaks through.
                            crate::smooth_scroll::cancel(crate::smooth_scroll::LOCAL_FILE);
                            let handle = crate::smooth_scroll::handle_for(crate::smooth_scroll::LOCAL_FILE);
                            handle.set_offset(point(px(0.0), px(0.0)));
                        }
                        cx.notify();
                    }
                    Ok(Err(err)) => {
                        if let Some(msg) = app.handle_api_error(err, cx) {
                            app.state.local_file_data = Some(json!({ "error": msg }));
                            cx.notify();
                        }
                    }
                    Err(e) => {
                        app.state.local_file_data = Some(json!({ "error": e }));
                        cx.notify();
                    }
                }
            });
        }
        cx.notify();
    }

    pub fn open_artifact_modal(&mut self, id: String, title: String, kind: String, size: u64, cx: &mut Context<Self>) {
        self.state.sheet_req_gen = self.state.sheet_req_gen.wrapping_add(1);
        let req_gen = self.state.sheet_req_gen;
        self.state.artifact_source = None;
        self.state.artifact_temp_path = None;
        self.state.sheet =
            Some(ActiveSheet::ArtifactModal { id: id.clone(), title: title.clone(), kind: kind.clone(), size });
        if let Some(c) = self.client.clone() {
            let temp_path = artifacts_dir(&self.data_dir).join(sanitized_artifact_filename(&id, &title, &kind));
            let enc = encode_path_segment(&id);
            let rx = self.runtime.dispatch(async move {
                match c.download_to_file(&format!("api/artifacts/{enc}"), &temp_path).await {
                    Ok(_) => {
                        let bytes = tokio::fs::read(&temp_path).await.map_err(|e| e.to_string())?;
                        let src = String::from_utf8_lossy(&bytes).into_owned();
                        Ok(Ok((src, temp_path)))
                    }
                    Err(e) => Ok(Err(e)),
                }
            });
            self.spawn_bg(rx, cx, move |app, res, cx| {
                if app.state.sheet_req_gen != req_gen {
                    return;
                }
                match res {
                    Ok(Ok((src, path))) => {
                        app.state.artifact_source = Some(src);
                        app.state.artifact_temp_path = Some(path);
                        cx.notify();
                    }
                    Ok(Err(err)) => {
                        if let Some(msg) = app.handle_api_error(err, cx) {
                            app.show_snack(format!("Couldn't load artifact: {msg}"), None, cx);
                        }
                    }
                    Err(e) => app.show_snack(format!("Couldn't load artifact: {e}"), None, cx),
                }
            });
        }
        cx.notify();
    }

    /// Downloads an artifact through the authenticated client into local downloads.
    pub fn download_artifact_to_exports(&mut self, id: String, title: String, kind: String, cx: &mut Context<Self>) {
        let Some(c) = self.client.clone() else { return };
        let ext = if kind.eq_ignore_ascii_case("svg") { "svg" } else { "html" };
        let safe = sanitize_filename(&title, "artifact", Some(ext));
        let dest = downloads_dir(&self.data_dir).join(&safe);
        let dest_c = dest.clone();
        let rx = self.runtime.dispatch(async move {
            match c.artifact_download(&id, Some(&title), &dest_c).await {
                Ok(_) => Ok(Ok(dest_c)),
                Err(e) => Ok(Err(e)),
            }
        });
        self.spawn_bg(rx, cx, move |app, res, cx| match res {
            Ok(Ok(path)) => app.show_snack(format!("Saved {}", path.display()), None, cx),
            Ok(Err(err)) => {
                if let Some(msg) = app.handle_api_error(err, cx) {
                    app.show_snack(format!("Save failed: {msg}"), None, cx);
                }
            }
            Err(e) => app.show_snack(format!("Save failed: {e}"), None, cx),
        });
    }

    /// Opens the authenticated local temp copy of an HTML/SVG artifact in the system browser.
    pub fn open_artifact_in_browser(&mut self, id: String, title: String, kind: String, cx: &mut Context<Self>) {
        if let Some(path) = self.state.artifact_temp_path.clone()
            && path.exists()
        {
            match seimei_client::run::open(&path.to_string_lossy()) {
                Ok(()) => self.show_snack("Opened artifact in browser".into(), None, cx),
                Err(e) => self.show_snack(format!("Couldn't open browser: {e}"), None, cx),
            }
            return;
        }
        let Some(c) = self.client.clone() else { return };
        let temp_path = artifacts_dir(&self.data_dir).join(sanitized_artifact_filename(&id, &title, &kind));
        let enc = encode_path_segment(&id);
        let rx = self.runtime.dispatch(async move {
            match c.download_to_file(&format!("api/artifacts/{enc}"), &temp_path).await {
                Ok(_) => Ok(Ok(temp_path)),
                Err(e) => Ok(Err(e)),
            }
        });
        self.spawn_bg(rx, cx, move |app, res, cx| match res {
            Ok(Ok(path)) => {
                app.state.artifact_temp_path = Some(path.clone());
                match seimei_client::run::open(&path.to_string_lossy()) {
                    Ok(()) => app.show_snack("Opened artifact in browser".into(), None, cx),
                    Err(e) => app.show_snack(format!("Couldn't open browser: {e}"), None, cx),
                }
            }
            Ok(Err(err)) => {
                if let Some(msg) = app.handle_api_error(err, cx) {
                    app.show_snack(format!("Couldn't open artifact: {msg}"), None, cx);
                }
            }
            Err(e) => app.show_snack(format!("Couldn't open artifact: {e}"), None, cx),
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sanitize_filename_strips_traversal_and_enforces_extension() {
        assert_eq!(sanitize_filename("../../etc/passwd", "file", None), "passwd");
        assert_eq!(sanitize_filename("..hidden..name", "file", Some("html")), "hidden.name.html");
        assert_eq!(sanitize_filename("diagram.SVG", "artifact", Some("svg")), "diagram.SVG");
        assert_eq!(sanitize_filename("///", "fallback", Some("html")), "fallback.html");
    }

    #[test]
    fn sanitized_artifact_filename_uses_id_and_kind_ext() {
        assert_eq!(sanitized_artifact_filename("art_1", "My Chart!", "svg"), "art_1-My-Chart.svg");
        assert_eq!(sanitized_artifact_filename("a/b", "", "html"), "b-b.html");
    }

    #[test]
    fn filename_from_api_path_handles_files_and_local_queries() {
        assert_eq!(filename_from_api_path("api/files/shot-1.png?download=1", "image.png"), "shot-1.png");
        assert_eq!(
            filename_from_api_path("api/local?raw=1&download=1&path=%2Fhome%2Fuser%2Fplot.png", "image.png"),
            "plot.png"
        );
    }

    #[test]
    fn pair_403_message_explains_sign_in_again() {
        assert!(pair_403_message(true, "pair from the web page").contains("Sign in again to continue"));
        assert_eq!(pair_403_message(false, ""), "Sign in again to continue");
        assert!(pair_403_message(false, "stale login").contains("Sign in again to continue"));
    }

    #[test]
    fn normalize_computer_name_caps_length_and_falls_back() {
        assert!(!normalize_computer_name("   ").is_empty());
        let long = "a".repeat(80);
        assert_eq!(normalize_computer_name(&long).chars().count(), 60);
    }
}
