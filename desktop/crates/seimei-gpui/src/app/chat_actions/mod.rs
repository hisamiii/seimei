//! Chat, trajectory, approval, attachment, inline audio, dictation, voice call, scroll-pin,
//! offscreen ping, draft persistence, and worker-settle actions on SeimeiApp.

pub mod audio;
pub mod clipboard_paste;
pub mod dsp;
pub mod media_prep;

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use gpui::{AppContext, Context, Entity, Focusable, KeyDownEvent, Window, point, px};
use seimei_client::format::now_ms;
use seimei_client::models::{EventRecord, SendImage, SendRequest, SlashCommand};

use crate::components::input::TextInput;
use crate::state::{
    AsrRecordingState, AudioPlaybackState, ChatLane, OffscreenPing, PendingAttachment, PendingMessage, QuoteReply, Tab,
    VoiceCallState,
};

use super::{SeimeiApp, collect_event_images};

#[derive(Clone)]
struct PendingPayload {
    text: String,
    images: Vec<SendImage>,
    files: Vec<(String, String)>, // (name, upload_id)
    quote: Option<QuoteReply>,
    mode: Option<String>,
}

static PENDING_PAYLOADS: OnceLock<Mutex<HashMap<String, PendingPayload>>> = OnceLock::new();
static CID_COUNTER: AtomicU64 = AtomicU64::new(1);
static SLASH_DISMISSED_TEXT: OnceLock<Mutex<Option<String>>> = OnceLock::new();
static EXPANDED_CALL_ROWS: OnceLock<Mutex<HashSet<String>>> = OnceLock::new();
static ATT_PREVIEW_PATHS: OnceLock<Mutex<HashMap<String, PathBuf>>> = OnceLock::new();
static UPLOADING_FILES: OnceLock<Mutex<Vec<String>>> = OnceLock::new();
static DRAFT_SAVE_GEN: AtomicU64 = AtomicU64::new(0);
static SCROLL_PIN_GEN: AtomicU64 = AtomicU64::new(0);
static SCROLL_BOTTOM_GEN: AtomicU64 = AtomicU64::new(0);
static LAST_LANE_IDX: AtomicU64 = AtomicU64::new(0);
static LAST_LANE_DIR: AtomicU64 = AtomicU64::new(1); // 1 = forward, 0 = backward
static LAST_PLACEHOLDER_KEY: OnceLock<Mutex<String>> = OnceLock::new();
static EXPIRY_TICKER_RUNNING: AtomicBool = AtomicBool::new(false);
static LIVE_CLOCK_TICKER_RUNNING: AtomicBool = AtomicBool::new(false);
static AUDIO_POLL_RUNNING: AtomicBool = AtomicBool::new(false);
static VOICE_POLL_RUNNING: AtomicBool = AtomicBool::new(false);
static ASR_POLL_RUNNING: AtomicBool = AtomicBool::new(false);

pub(crate) fn is_call_row_expanded(key: &str) -> bool {
    EXPANDED_CALL_ROWS.get_or_init(Default::default).lock().map(|s| s.contains(key)).unwrap_or(false)
}

pub(crate) fn toggle_call_row_expanded(key: String) {
    if let Ok(mut s) = EXPANDED_CALL_ROWS.get_or_init(Default::default).lock()
        && !s.remove(&key)
    {
        s.insert(key);
    }
}

/// Decision for jumping to an event in a scrollable chat timeline.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum EventScrollTarget {
    Bottom,
    Offset(f32),
}

/// Computes whether jumping to `(item_top, item_bottom)` should pin to the very bottom or center the item.
pub(crate) fn resolve_event_scroll_target(item_bounds: (f32, f32), max_y: f32, viewport_h: f32) -> EventScrollTarget {
    if max_y <= 1.0 {
        return EventScrollTarget::Bottom;
    }
    let vp_h = if viewport_h > 0.0 { viewport_h } else { 600.0 };
    let (item_top, item_bottom) = item_bounds;
    let content_h = max_y + vp_h;
    // When the item sits at the tail of the chat, scroll all the way to the bottom so its controls stay reachable.
    if item_bottom >= content_h - 120.0 {
        return EventScrollTarget::Bottom;
    }
    let item_h = (item_bottom - item_top).max(0.0);
    let target_top = (item_top + item_h * 0.5 - vp_h * 0.5).clamp(0.0, max_y);
    if max_y - target_top <= 48.0 { EventScrollTarget::Bottom } else { EventScrollTarget::Offset(-target_top) }
}

/// Computes `(pinned, show_jump)` from a scroll handle's `(offset_y, max_offset_y, viewport_height)`.
/// In GPUI, `offset_y` is `0.0` at the top and `-max_offset_y` at the bottom.
pub(crate) fn compute_chat_pin_state(offset_y: f32, max_y: f32, viewport_h: f32) -> (bool, bool) {
    if max_y <= 4.0 {
        return (true, false);
    }
    let dist_from_bottom = (max_y + offset_y).max(0.0);
    let pinned = dist_from_bottom <= 48.0;
    let jump_threshold = (viewport_h * 0.5).max(180.0);
    let show_jump = dist_from_bottom > jump_threshold;
    (pinned, show_jump)
}

fn sanitize_filename(name: &str) -> String {
    let clean: String = name
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_' | ' ') { c } else { '_' })
        .collect();
    let trimmed = clean.trim().trim_matches('.');
    if trimmed.is_empty() { "download".into() } else { trimmed.to_string() }
}

fn lane_order(lane: ChatLane) -> u64 {
    match lane {
        ChatLane::Chat => 0,
        ChatLane::Trajectory => 1,
        ChatLane::Tasks => 2,
    }
}

/// An image read from the OS clipboard, normalized to raw RGBA pixels.
/// Encoded image bytes (from GPUI `ClipboardEntry::Image`) are decoded on read.
pub(crate) struct ClipboardImageData {
    width: u32,
    height: u32,
    rgba: Vec<u8>,
}

impl ClipboardImageData {
    fn from_rgba(width: u32, height: u32, rgba: Vec<u8>) -> Self {
        Self { width, height, rgba }
    }

    fn from_encoded(bytes: &[u8]) -> Option<Self> {
        let img = image::load_from_memory(bytes).ok()?;
        let rgba = img.to_rgba8();
        Some(Self { width: rgba.width(), height: rgba.height(), rgba: rgba.into_raw() })
    }

    /// Resize to <= 1568 px and encode as JPEG 0.85 base64, matching `media_prep` limits.
    pub(crate) fn prepare(self) -> Result<String, String> {
        media_prep::prepare_rgba_image(self.width, self.height, self.rgba)
    }

    /// Encode the RGBA pixels as PNG bytes (for file-upload attachment paths).
    pub(crate) fn to_png_bytes(&self) -> Result<Vec<u8>, String> {
        use image::ImageEncoder as _;
        let img = image::RgbaImage::from_raw(self.width, self.height, self.rgba.clone())
            .ok_or_else(|| "Invalid clipboard image buffer".to_string())?;
        let mut out = Vec::new();
        image::codecs::png::PngEncoder::new(&mut out)
            .write_image(img.as_raw(), self.width, self.height, image::ExtendedColorType::Rgba8)
            .map_err(|e| format!("PNG encode failed: {e}"))?;
        Ok(out)
    }
}

/// Snapshot of the OS clipboard for paste decisions: whether an image target is
/// present, the text target (if any), and the decoded image (if any).
pub(crate) struct ClipboardSnapshot {
    pub has_image: bool,
    pub text: Option<String>,
    pub image: Option<ClipboardImageData>,
}

/// Timeout for auxiliary `arboard` clipboard reads so a stuck clipboard owner never freezes the UI thread.
#[cfg(not(test))]
const ARBOARD_READ_TIMEOUT: std::time::Duration = std::time::Duration::from_millis(1500);

/// Writes plain text to the OS clipboard.
/// On Linux Wayland, uses `wl-clipboard-rs` data-control so paste requests are served on a background thread instead of GPUI's main event loop.
pub(crate) fn write_clipboard_text(text: String, cx: &gpui::App) {
    #[cfg(all(target_os = "linux", not(test)))]
    if std::env::var_os("WAYLAND_DISPLAY").is_some() && write_wayland_data_control_text(&text) {
        return;
    }
    cx.write_to_clipboard(gpui::ClipboardItem::new_string(text));
}

#[cfg(all(target_os = "linux", not(test)))]
fn write_wayland_data_control_text(text: &str) -> bool {
    use std::sync::atomic::{AtomicBool, Ordering};
    use wl_clipboard_rs::copy::{ClipboardType, Error as CopyError, MimeType, Options, Source};

    static DATA_CONTROL_UNSUPPORTED: AtomicBool = AtomicBool::new(false);
    if DATA_CONTROL_UNSUPPORTED.load(Ordering::Relaxed) {
        return false;
    }

    let mut opts = Options::new();
    opts.clipboard(ClipboardType::Regular);
    match opts.copy(Source::Bytes(text.as_bytes().into()), MimeType::Text) {
        Ok(()) => true,
        Err(CopyError::MissingProtocol { .. }) => {
            DATA_CONTROL_UNSUPPORTED.store(true, Ordering::Relaxed);
            false
        }
        Err(_) => false,
    }
}

/// Decides whether `arboard` needs to be probed for `(want_text, want_image)` after GPUI's clipboard read.
/// Skips `arboard` whenever GPUI already returned an image or real text content.
pub(crate) fn should_probe_arboard(gpui_has_image: bool, gpui_text: Option<&str>) -> (bool, bool) {
    let want_image = !gpui_has_image && gpui_text.is_none_or(clipboard_paste::is_image_metadata_text);
    let want_text = !gpui_has_image && gpui_text.is_none();
    (want_text, want_image)
}

#[cfg(not(test))]
fn read_arboard_with_timeout(want_text: bool, want_image: bool) -> (Option<String>, Option<ClipboardImageData>) {
    let (tx, rx) = std::sync::mpsc::channel();
    let _ = std::thread::Builder::new().name("seimei-clipboard-read".into()).spawn(move || {
        let res = if let Ok(mut cb) = arboard::Clipboard::new() {
            let text = if want_text { cb.get_text().ok().filter(|t| !t.trim().is_empty()) } else { None };
            let image = if want_image {
                cb.get_image().ok().and_then(|img| {
                    if img.width == 0 || img.height == 0 {
                        None
                    } else {
                        Some(ClipboardImageData::from_rgba(img.width as u32, img.height as u32, img.bytes.into_owned()))
                    }
                })
            } else {
                None
            };
            (text, image)
        } else {
            (None, None)
        };
        let _ = tx.send(res);
    });
    rx.recv_timeout(ARBOARD_READ_TIMEOUT).unwrap_or((None, None))
}

/// Reads the OS clipboard for a paste action without deadlocking GPUI's Wayland event loop.
/// Reads GPUI's clipboard first so self-owned clipboards resolve in memory, and only probes `arboard` on a helper thread with a bounded timeout when an image target could still win.
pub(crate) fn read_clipboard_for_paste(cx: &mut Context<SeimeiApp>) -> ClipboardSnapshot {
    let mut text = None;
    let mut image = None;
    if let Some(item) = cx.read_from_clipboard() {
        text = item.text().filter(|t| !t.trim().is_empty());
        for entry in item.entries() {
            if let gpui::ClipboardEntry::Image(img) = entry
                && image.is_none()
            {
                image = ClipboardImageData::from_encoded(img.bytes());
            }
        }
    }

    let (need_arboard_text, need_arboard_image) = should_probe_arboard(image.is_some(), text.as_deref());

    #[cfg(not(test))]
    if need_arboard_image || need_arboard_text {
        let (extra_text, extra_image) = read_arboard_with_timeout(need_arboard_text, need_arboard_image);
        if text.is_none() {
            text = extra_text;
        }
        if image.is_none() {
            image = extra_image;
        }
    }
    #[cfg(test)]
    let _ = (need_arboard_image, need_arboard_text);

    ClipboardSnapshot { has_image: image.is_some(), text, image }
}

impl SeimeiApp {
    // -----------------------------------------------------------------------
    // Scroll-pinning, offscreen ping, lane transition, and draft persistence
    // -----------------------------------------------------------------------

    /// Returns `(pinned, show_jump)` for the active Chat or Trajectory scroll handle.
    pub(crate) fn chat_scroll_metrics(&self, is_traj: bool) -> (bool, bool) {
        let key = if is_traj { crate::smooth_scroll::TRAJ } else { crate::smooth_scroll::CHAT };
        if crate::smooth_scroll::is_animating_to_bottom(key) {
            return (true, false);
        }
        let handle = if is_traj { &self.traj_scroll } else { &self.chat_scroll };
        let off_y: f32 = handle.offset().y.into();
        let max_y: f32 = handle.max_offset().y.into();
        let vp_h: f32 = handle.bounds().size.height.into();
        compute_chat_pin_state(off_y, max_y, if vp_h > 0.0 { vp_h } else { 600.0 })
    }

    /// Refreshes `state.chat_pinned` from the active scroll handle and clears missed/ping when back at bottom.
    pub(crate) fn sync_chat_scroll_pin(&mut self, is_traj: bool, cx: &mut Context<Self>) {
        self.apply_chat_scroll_pin(is_traj, cx);
        // Debounce post-prepaint pin check so rapid trackpad wheel events don't spawn a timer storm.
        let pin_gen = SCROLL_PIN_GEN.fetch_add(1, Ordering::Relaxed) + 1;
        cx.spawn(async move |weak, cx| {
            cx.background_executor().timer(Duration::from_millis(24)).await;
            if SCROLL_PIN_GEN.load(Ordering::Relaxed) != pin_gen {
                return;
            }
            let _ = weak.update(cx, |app, cx| {
                app.apply_chat_scroll_pin(is_traj, cx);
            });
        })
        .detach();
    }

    pub(crate) fn sync_chat_pin_no_notify(&mut self, is_traj: bool) -> bool {
        let (pinned, _) = self.chat_scroll_metrics(is_traj);
        let changed = self.state.chat_pinned != pinned || (pinned && self.state.chat_missed > 0);
        self.state.chat_pinned = pinned;
        if pinned {
            self.state.chat_missed = 0;
            if let Some(p) = &self.state.offscreen_ping
                && (p.target_lane == ChatLane::Trajectory) == is_traj
            {
                self.state.offscreen_ping = None;
            }
        }
        changed
    }

    fn apply_chat_scroll_pin(&mut self, is_traj: bool, cx: &mut Context<Self>) {
        if self.sync_chat_pin_no_notify(is_traj) {
            cx.notify();
        }
    }

    /// Hook for `app/mod.rs` (`StreamEvent::Stored`): auto-scrolls when pinned, counts missed items, or sets offscreen ping.
    pub(crate) fn on_chat_event_added(&mut self, rec: &EventRecord, replaced_in_place: bool, cx: &mut Context<Self>) {
        let ev_is_traj = rec.is_trajectory();
        let in_chat_tab = self.state.tab == crate::state::Tab::Chat && self.state.detail.is_none();
        let viewing_lane = in_chat_tab
            && ((self.state.lane == ChatLane::Trajectory && ev_is_traj)
                || (self.state.lane == ChatLane::Chat && !ev_is_traj));

        if viewing_lane {
            let (pinned, _) = self.chat_scroll_metrics(ev_is_traj);
            self.state.chat_pinned = pinned;
            if replaced_in_place && !pinned {
                let label = match &self.state.offscreen_ping {
                    Some(prev) if prev.label.contains("updated above") => {
                        let n =
                            prev.label.split_whitespace().next().and_then(|s| s.parse::<usize>().ok()).unwrap_or(1) + 1;
                        format!("{n} updated above")
                    }
                    _ => "updated above".into(),
                };
                self.state.offscreen_ping = Some(OffscreenPing {
                    label,
                    target_event_id: rec.replaces.unwrap_or(rec.id),
                    target_lane: if ev_is_traj { ChatLane::Trajectory } else { ChatLane::Chat },
                });
                return;
            }
            if rec.kind == "turn_done" && !pinned {
                let target_id = rec.u64_field("final_id").unwrap_or(rec.id);
                self.state.offscreen_ping = Some(OffscreenPing {
                    label: "task finished".into(),
                    target_event_id: target_id,
                    target_lane: if ev_is_traj { ChatLane::Trajectory } else { ChatLane::Chat },
                });
                return;
            }
            if pinned || rec.kind == "user" {
                self.state.chat_pinned = true;
                self.state.chat_missed = 0;
                if ev_is_traj {
                    self.traj_scroll.scroll_to_bottom();
                } else {
                    self.scroll_chat_to_bottom_soon(cx);
                }
            } else if matches!(
                rec.kind.as_str(),
                "assistant" | "user" | "approval" | "worker" | "image" | "file" | "artifact"
            ) {
                self.state.chat_missed += 1;
            }
        }
    }

    /// Hook for `app/mod.rs` (`StreamEvent::Delta`): keeps viewport pinned while streaming.
    pub(crate) fn on_chat_delta_received(&mut self, is_traj_delta: bool) {
        if self.state.tab != crate::state::Tab::Chat || self.state.detail.is_some() {
            return;
        }
        let matches_lane = (self.state.lane == ChatLane::Trajectory && is_traj_delta)
            || (self.state.lane == ChatLane::Chat && !is_traj_delta);
        if !matches_lane {
            return;
        }
        let (pinned, _) = self.chat_scroll_metrics(is_traj_delta);
        if pinned || self.state.chat_pinned {
            self.state.chat_pinned = true;
            if is_traj_delta {
                self.traj_scroll.scroll_to_bottom();
            } else {
                self.chat_scroll.scroll_to_bottom();
            }
        }
    }

    /// Hook for `app/mod.rs` (`StreamEvent::State`): clears `stop_pending`, keeps Working visible, and syncs placeholder.
    pub(crate) fn on_chat_state_updated(&mut self, was_busy: bool, cx: &mut Context<Self>) {
        let now_busy = self.state.session.busy || self.state.session.quick_busy > 0;
        if !self.state.session.busy {
            self.state.stop_pending = false;
            self.state.stop_retry_at = None;
        }
        if !was_busy
            && now_busy
            && self.state.tab == crate::state::Tab::Chat
            && self.state.lane != ChatLane::Tasks
            && self.state.chat_pinned
        {
            self.scroll_lane_to_bottom_soon(self.state.lane == ChatLane::Trajectory, cx);
        }
        self.sync_composer_placeholder(cx);
    }

    /// Hook for `app/mod.rs` (`set_lane`): records lane slide direction and bumps `lane_anim_gen`.
    pub(crate) fn on_chat_lane_changed(&mut self, next: ChatLane, cx: &mut Context<Self>) {
        let prev_idx = LAST_LANE_IDX.swap(lane_order(next), Ordering::Relaxed);
        let next_idx = lane_order(next);
        if prev_idx != next_idx {
            LAST_LANE_DIR.store(if next_idx > prev_idx { 1 } else { 0 }, Ordering::Relaxed);
            self.state.lane_anim_gen = self.state.lane_anim_gen.wrapping_add(1);
        }
        self.sync_composer_placeholder(cx);
    }

    pub(crate) fn lane_slide_direction(&self) -> f32 {
        let cur = lane_order(self.state.lane);
        let prev = LAST_LANE_IDX.load(Ordering::Relaxed);
        if cur != prev {
            LAST_LANE_IDX.store(cur, Ordering::Relaxed);
            LAST_LANE_DIR.store(if cur > prev { 1 } else { 0 }, Ordering::Relaxed);
        }
        if LAST_LANE_DIR.load(Ordering::Relaxed) == 1 { 1.0 } else { -1.0 }
    }

    pub(crate) fn desired_composer_placeholder(&self) -> String {
        let brand = &self.state.brand;
        if self.state.lane == ChatLane::Trajectory {
            format!("Message {brand} (switches to Chat)")
        } else if self.state.session.busy && self.open_approval_count() == 0 {
            "Send alongside or follow up\u{2026}".into()
        } else {
            format!("Message {brand}")
        }
    }

    pub(crate) fn sync_composer_placeholder(&self, cx: &mut Context<Self>) {
        let desired = self.desired_composer_placeholder();
        let changed = LAST_PLACEHOLDER_KEY
            .get_or_init(Default::default)
            .lock()
            .map(|mut g| {
                if *g == desired {
                    false
                } else {
                    *g = desired.clone();
                    true
                }
            })
            .unwrap_or(false);
        if changed {
            let inp = self.composer_input.clone();
            cx.spawn(async move |_, cx| {
                inp.update(cx, |i, cx| i.set_placeholder(desired, cx));
            })
            .detach();
        }
    }

    /// Click handler for the floating "Latest" / "Needs attention" jump button.
    /// Centers an unsettled card that sits above newer messages; scrolls to the very bottom when it sits at the tail.
    pub(crate) fn jump_to_latest_chat(&mut self, is_traj: bool, cx: &mut Context<Self>) {
        if !is_traj
            && let Some(priority_id) = self.newest_unsettled_attention_event_id()
            && self.state.flash_event_id != Some(priority_id)
        {
            let max_y: f32 = self.chat_scroll.max_offset().y.into();
            let vp_h: f32 = self.chat_scroll.bounds().size.height.into();
            let vp_h = if vp_h > 0.0 { vp_h } else { 600.0 };
            let cur_top: f32 = (-self.chat_scroll.offset().y).into();

            if let Some(bounds) = crate::views::chat::item_content_bounds(false, priority_id) {
                let already_visible = bounds.1 > cur_top + 24.0 && bounds.0 < cur_top + vp_h - 24.0;
                if !already_visible
                    && let EventScrollTarget::Offset(_) = resolve_event_scroll_target(bounds, max_y, vp_h)
                {
                    self.jump_to_chat_event_in_lane("c", priority_id, cx);
                    return;
                }
                // Card sits at the tail of chat (or is already in view): flash it and scroll all the way to the bottom.
                self.flash_chat_event(priority_id, cx);
            } else {
                let has_newer_visible = self
                    .state
                    .events
                    .iter()
                    .rev()
                    .take_while(|e| e.id != priority_id)
                    .any(|e| !e.is_trajectory() && !matches!(e.kind.as_str(), "turn_done" | "approval_done"));
                if has_newer_visible {
                    self.jump_to_chat_event_in_lane("c", priority_id, cx);
                    return;
                }
                self.flash_chat_event(priority_id, cx);
            }
        }
        self.state.chat_pinned = true;
        self.state.chat_missed = 0;
        self.state.offscreen_ping = None;
        if is_traj {
            crate::smooth_scroll::animate_to_bottom(crate::smooth_scroll::TRAJ, &self.traj_scroll);
        } else {
            crate::smooth_scroll::animate_to_bottom(crate::smooth_scroll::CHAT, &self.chat_scroll);
        }
        cx.notify();
    }

    fn flash_chat_event(&mut self, event_id: u64, cx: &mut Context<Self>) {
        self.state.flash_event_id = Some(event_id);
        let until = Instant::now() + Duration::from_millis(1200);
        self.state.flash_until = Some(until);
        cx.spawn(async move |weak, cx| {
            cx.background_executor().timer(Duration::from_millis(1250)).await;
            let _ = weak.update(cx, |app, cx| {
                if app.state.flash_until.is_some_and(|u| Instant::now() >= u) {
                    app.state.flash_event_id = None;
                    app.state.flash_until = None;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    pub(crate) fn newest_unsettled_attention_event_id(&self) -> Option<u64> {
        let mut settled_workers: HashSet<&str> = HashSet::new();
        for ev in self.state.events.iter().rev() {
            if ev.is_trajectory() {
                continue;
            }
            if ev.kind == "approval" {
                let aid = ev.str_field("aid").unwrap_or("");
                let settled = (!aid.is_empty() && self.state.approval_outcomes.contains_key(aid))
                    || ev.str_field("status").is_some()
                    || ev.str_field("decision").is_some();
                if !settled && ev.id > 0 {
                    return Some(ev.id);
                }
            } else if ev.kind == "worker" {
                let wid = ev.str_field("worker_id").or_else(|| ev.str_field("worker")).unwrap_or("");
                let st = ev.str_field("state").or_else(|| ev.str_field("event")).unwrap_or("");
                if st == "asking" && !wid.is_empty() && !settled_workers.contains(wid) && ev.id > 0 {
                    return Some(ev.id);
                }
                if !wid.is_empty() && st != "summoned" {
                    settled_workers.insert(wid);
                }
            }
        }
        None
    }

    pub(crate) fn dismiss_offscreen_ping(&mut self, cx: &mut Context<Self>) {
        self.state.offscreen_ping = None;
        cx.notify();
    }

    /// 300ms debounced persistence of the Chat composer draft into `data_dir/chat-draft.txt`
    pub(crate) fn schedule_save_chat_draft(&mut self, cx: &mut Context<Self>) {
        let save_gen = DRAFT_SAVE_GEN.fetch_add(1, Ordering::Relaxed) + 1;
        let data_dir = self.data_dir.clone();
        let text = self.composer_input.read(cx).value().to_string();
        cx.spawn(async move |weak, cx| {
            cx.background_executor().timer(Duration::from_millis(300)).await;
            if DRAFT_SAVE_GEN.load(Ordering::Relaxed) != save_gen {
                return;
            }
            let path = data_dir.join("chat-draft.txt");
            if text.is_empty() {
                let _ = std::fs::remove_file(&path);
            } else {
                let _ = std::fs::create_dir_all(&data_dir);
                let _ = std::fs::write(&path, text.as_bytes());
            }
            let _ = weak.update(cx, |app, _| {
                app.state.chat_draft_saved_at = Some(Instant::now());
            });
        })
        .detach();
    }

    fn clear_persisted_chat_draft(&mut self) {
        DRAFT_SAVE_GEN.fetch_add(1, Ordering::Relaxed);
        let path = self.data_dir.join("chat-draft.txt");
        let _ = std::fs::remove_file(&path);
        self.state.chat_draft_saved_at = Some(Instant::now());
    }

    /// Restores any previously persisted unsent Chat draft into `composer_input`
    pub(crate) fn restore_chat_draft(&mut self, cx: &mut Context<Self>) {
        if !self.composer_input.read(cx).value().is_empty() {
            return;
        }
        let path = self.data_dir.join("chat-draft.txt");
        if let Ok(saved) = std::fs::read_to_string(&path)
            && !saved.is_empty()
        {
            self.composer_input.update(cx, |i, cx| i.set_value(saved, cx));
            self.state.chat_draft_saved_at = Some(Instant::now());
        }
    }

    /// Opens a worker detail page and optionally focuses `#spage` `detail_composer_input`
    pub(crate) fn open_worker_and_focus(
        &mut self,
        wid: String,
        focus_composer: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_worker_detail(wid, cx);
        if focus_composer {
            let focus = self.detail_composer_input.read(cx).focus_handle(cx);
            window.focus(&focus, cx);
        }
    }

    /// Settles an open shikigami asking card via `POST /api/workers/<id>/settle`
    pub(crate) fn settle_worker_card(&mut self, wid: String, cx: &mut Context<Self>) {
        let Some(c) = self.client.clone() else { return };
        let rx = self.runtime.dispatch(async move { c.worker_settle(&wid).await.map_err(|e| e.to_string()) });
        self.spawn_bg(rx, cx, |app, res, cx| match res {
            Ok(_) => app.show_snack("Marked done".into(), None, cx),
            Err(e) => app.show_snack(format!("Couldn't mark done: {e}"), None, cx),
        });
    }

    // -----------------------------------------------------------------------
    // Slash commands
    // -----------------------------------------------------------------------

    /// Returns matching slash commands for the current composer text, honoring dismissal until text changes.
    pub(crate) fn chat_slash_matches(&self, typed: &str) -> Vec<SlashCommand> {
        if self.state.commands.is_empty() {
            return Vec::new();
        }
        if let Ok(dismissed) = SLASH_DISMISSED_TEXT.get_or_init(Default::default).lock()
            && dismissed.as_deref() == Some(typed)
            && self.state.slash_dismissed
        {
            return Vec::new();
        }
        let Some(prefix) = typed.strip_prefix('/') else {
            return Vec::new();
        };
        if prefix.chars().any(char::is_whitespace) {
            return Vec::new();
        }
        let p = prefix.to_ascii_lowercase();
        self.state.commands.iter().filter(|c| c.name.to_ascii_lowercase().starts_with(&p)).cloned().collect()
    }

    fn is_known_slash_command(&self, text: &str) -> bool {
        let trimmed = text.trim();
        let Some(rest) = trimmed.strip_prefix('/') else { return false };
        let name = rest.split_whitespace().next().unwrap_or("");
        !name.is_empty() && self.state.commands.iter().any(|c| c.name.eq_ignore_ascii_case(name))
    }

    /// Handles ArrowUp/ArrowDown/Tab/Enter/Escape for the floating Chat slash command menu.
    /// Returns true when the key event was consumed.
    pub(crate) fn handle_chat_slash_key(
        &mut self,
        ev: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.state.tab != crate::state::Tab::Chat || self.state.detail.is_some() {
            return false;
        }
        if self.state.chat_context_menu.is_some() && ev.keystroke.key.as_str() == "escape" {
            self.state.chat_context_menu = None;
            cx.stop_propagation();
            cx.notify();
            return true;
        }
        let typed = self.composer_input.read(cx).value().to_string();
        if let Ok(mut dismissed) = SLASH_DISMISSED_TEXT.get_or_init(Default::default).lock()
            && dismissed.as_deref() != Some(typed.as_str())
        {
            *dismissed = None;
            self.state.slash_dismissed = false;
        }
        let matches = self.chat_slash_matches(&typed);
        if matches.is_empty() {
            return false;
        }
        let mods = ev.keystroke.modifiers;
        match ev.keystroke.key.as_str() {
            "down" => {
                self.state.slash_active = (self.state.slash_active + 1) % matches.len();
                cx.stop_propagation();
                cx.notify();
                true
            }
            "up" => {
                self.state.slash_active = (self.state.slash_active + matches.len() - 1) % matches.len();
                cx.stop_propagation();
                cx.notify();
                true
            }
            "escape" => {
                self.state.slash_dismissed = true;
                if let Ok(mut d) = SLASH_DISMISSED_TEXT.get_or_init(Default::default).lock() {
                    *d = Some(typed);
                }
                cx.stop_propagation();
                cx.notify();
                true
            }
            "tab" => {
                let idx = self.state.slash_active.min(matches.len() - 1);
                let cmd = matches[idx].clone();
                self.pick_slash_command(cmd, false, window, cx);
                cx.stop_propagation();
                true
            }
            "enter" if !mods.shift && !mods.control && !mods.alt && !mods.platform => {
                let idx = self.state.slash_active.min(matches.len() - 1);
                let cmd = matches[idx].clone();
                self.pick_slash_command(cmd, true, window, cx);
                cx.stop_propagation();
                true
            }
            _ => false,
        }
    }

    pub(crate) fn pick_slash_command(
        &mut self,
        cmd: SlashCommand,
        run_if_no_args: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.state.slash_active = 0;
        self.state.slash_dismissed = false;
        if let Ok(mut d) = SLASH_DISMISSED_TEXT.get_or_init(Default::default).lock() {
            *d = None;
        }
        if cmd.args.is_empty() && run_if_no_args {
            self.composer_input.update(cx, |i, cx| i.set_value(format!("/{}", cmd.name), cx));
            self.send_chat_message(window, cx);
            return;
        }
        let fill = if cmd.args.is_empty() { format!("/{}", cmd.name) } else { format!("/{} ", cmd.name) };
        self.composer_input.update(cx, |i, cx| i.set_value(fill, cx));
        let focus = self.composer_input.read(cx).focus_handle(cx);
        window.focus(&focus, cx);
        cx.notify();
    }

    // -----------------------------------------------------------------------
    // Chat send, optimistic pending bubbles, attachments, paste/drop
    // -----------------------------------------------------------------------

    pub(crate) fn open_approval_count(&self) -> usize {
        crate::app::header::waiting_chat_approvals_count(&self.state) as usize
    }

    pub fn send_chat_message(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let typed = self.composer_input.read(cx).value().to_string();
        let slash_matches = self.chat_slash_matches(&typed);
        if !slash_matches.is_empty() && typed.trim() == typed {
            let idx = self.state.slash_active.min(slash_matches.len() - 1);
            let cmd = slash_matches[idx].clone();
            if cmd.args.is_empty() && typed.eq_ignore_ascii_case(&format!("/{}", cmd.name)) {
                // Exact no-arg command: fall through to send.
            } else {
                self.pick_slash_command(cmd, true, window, cx);
                return;
            }
        }

        let text = typed.trim().to_string();
        if text.is_empty() && self.state.attachments.is_empty() {
            return;
        }
        if !self.state.online {
            self.show_snack("You're offline. Draft saved.".into(), None, cx);
            return;
        }
        let Some(c) = self.client.clone() else { return };

        if let Some(dictated) = audio::take_dictated_text()
            && dictated.trim() != text
        {
            let c_asr = c.clone();
            let sent_copy = text.clone();
            drop(self.runtime.dispatch(async move {
                let _ = c_asr.asr_edit(&dictated, &sent_copy).await;
                Ok(())
            }));
        }

        let quote = self.state.quote.take();
        let mut files: Vec<(String, String)> = Vec::new();
        let mut images: Vec<SendImage> = Vec::new();
        for a in self.state.attachments.drain(..) {
            if let Some(b64) = a.image_b64 {
                images.push(SendImage { data: b64 });
            } else if let Some(fid) = a.upload_id {
                files.push((a.name, fid));
            }
        }
        if let Ok(mut previews) = ATT_PREVIEW_PATHS.get_or_init(Default::default).lock() {
            for (_, path) in previews.drain() {
                let _ = std::fs::remove_file(path);
            }
        }
        let is_cmd = images.is_empty() && files.is_empty() && self.is_known_slash_command(&text);
        let busy = self.state.session.busy;
        let mode = if busy && !is_cmd {
            if self.open_approval_count() == 0 { Some("parallel".to_string()) } else { Some("steer".to_string()) }
        } else {
            None
        };

        self.composer_input.update(cx, |i, cx| i.clear(cx));
        self.clear_persisted_chat_draft();
        self.state.slash_active = 0;
        self.state.slash_dismissed = false;
        if let Ok(mut d) = SLASH_DISMISSED_TEXT.get_or_init(Default::default).lock() {
            *d = None;
        }
        if self.state.lane != ChatLane::Chat {
            self.state.lane = ChatLane::Chat;
            self.on_chat_lane_changed(ChatLane::Chat, cx);
        }

        self.deliver_chat_payload(PendingPayload { text, images, files, quote, mode }, cx);
    }

    fn deliver_chat_payload(&mut self, payload: PendingPayload, cx: &mut Context<Self>) {
        self.deliver_chat_payload_with_cid(payload, None, cx);
    }

    fn deliver_chat_payload_with_cid(
        &mut self,
        payload: PendingPayload,
        reuse_cid: Option<String>,
        cx: &mut Context<Self>,
    ) {
        let Some(c) = self.client.clone() else { return };
        let cid = reuse_cid.unwrap_or_else(|| {
            let seq = CID_COUNTER.fetch_add(1, Ordering::Relaxed);
            format!("gpui-{}-{seq}", now_ms())
        });

        let file_names: Vec<String> = payload.files.iter().map(|(n, _)| n.clone()).collect();
        let file_ids: Vec<String> = payload.files.iter().map(|(_, id)| id.clone()).collect();

        if let Ok(mut map) = PENDING_PAYLOADS.get_or_init(Default::default).lock() {
            map.insert(cid.clone(), payload.clone());
        }
        self.state.pending_messages.push(PendingMessage {
            cid: cid.clone(),
            text: payload.text.clone(),
            files: file_names,
            mode: payload.mode.clone(),
            failed: None,
        });

        let req = SendRequest {
            text: (!payload.text.is_empty()).then_some(payload.text),
            images: (!payload.images.is_empty()).then_some(payload.images),
            files: (!file_ids.is_empty()).then_some(file_ids),
            cid: Some(cid.clone()),
            reply: payload.quote.as_ref().map(|q| q.event_id),
            mode: payload.mode,
        };

        self.state.chat_pinned = true;
        self.state.chat_missed = 0;
        self.scroll_chat_to_bottom_soon(cx);
        let cid_done = cid.clone();
        let rx = self.runtime.dispatch(async move { c.send(&req).await.map_err(|e| e.to_string()) });
        self.spawn_bg(rx, cx, move |app, res, cx| match res {
            Ok(val) => {
                app.state.pending_messages.retain(|p| p.cid != cid_done);
                if let Ok(mut map) = PENDING_PAYLOADS.get_or_init(Default::default).lock() {
                    map.remove(&cid_done);
                }
                for key in ["event", "reply"] {
                    if let Some(ev_val) = val.get(key)
                        && let Some(rec) = EventRecord::from_value(ev_val.clone())
                        && (rec.id == 0 || !app.state.events.iter().any(|e| e.id == rec.id))
                    {
                        if rec.id > app.state.last_id {
                            app.state.last_id = rec.id;
                        }
                        let imgs = collect_event_images(std::slice::from_ref(&rec));
                        app.state.events.push(rec);
                        app.state.events_rev = app.state.events_rev.wrapping_add(1);
                        if !imgs.is_empty() {
                            app.prefetch_media(imgs, cx);
                        }
                    }
                }
                cx.notify();
            }
            Err(e) => {
                if let Some(pm) = app.state.pending_messages.iter_mut().find(|p| p.cid == cid_done) {
                    pm.failed = Some(e);
                }
                cx.notify();
            }
        });
        cx.notify();
    }

    pub(crate) fn retry_pending_message(&mut self, cid: String, cx: &mut Context<Self>) {
        self.state.pending_messages.retain(|p| p.cid != cid);
        let payload = PENDING_PAYLOADS.get_or_init(Default::default).lock().ok().and_then(|mut m| m.remove(&cid));
        if let Some(p) = payload {
            self.deliver_chat_payload_with_cid(p, Some(cid), cx);
        } else {
            cx.notify();
        }
    }

    pub(crate) fn edit_pending_message(&mut self, cid: String, window: &mut Window, cx: &mut Context<Self>) {
        self.state.pending_messages.retain(|p| p.cid != cid);
        let payload = PENDING_PAYLOADS.get_or_init(Default::default).lock().ok().and_then(|mut m| m.remove(&cid));
        if let Some(p) = payload {
            if !p.text.is_empty() {
                let cur = self.composer_input.read(cx).value().to_string();
                let next = if cur.is_empty() { p.text } else { format!("{}\n{cur}", p.text) };
                self.composer_input.update(cx, |i, cx| i.set_value(next, cx));
                self.schedule_save_chat_draft(cx);
            }
            if p.quote.is_some() {
                self.state.quote = p.quote;
            }
            for (i, img) in p.images.into_iter().enumerate() {
                let name = format!("image-{}.jpg", i + 1);
                self.cache_attachment_preview(&name, &img.data, cx);
                self.state.attachments.push(PendingAttachment { name, upload_id: None, image_b64: Some(img.data) });
            }
            for (name, uid) in p.files {
                self.state.attachments.push(PendingAttachment { name, upload_id: Some(uid), image_b64: None });
            }
            let focus = self.composer_input.read(cx).focus_handle(cx);
            window.focus(&focus, cx);
        }
        cx.notify();
    }

    pub(crate) fn delete_pending_message(&mut self, cid: String, cx: &mut Context<Self>) {
        self.state.pending_messages.retain(|p| p.cid != cid);
        if let Ok(mut map) = PENDING_PAYLOADS.get_or_init(Default::default).lock() {
            map.remove(&cid);
        }
        cx.notify();
    }

    /// Sends `/api/interrupt` with `stop_pending` disabled/pulsing state and a 3s retry timer
    pub fn interrupt_chat(&mut self, cx: &mut Context<Self>) {
        if self.state.stop_pending {
            return;
        }
        let Some(c) = self.client.clone() else { return };
        self.state.stop_pending = true;
        let retry_at = Instant::now() + Duration::from_secs(3);
        self.state.stop_retry_at = Some(retry_at);
        cx.notify();

        // 3s retry fallback timer matching web/chat.js:3748.
        cx.spawn(async move |weak, cx| {
            cx.background_executor().timer(Duration::from_secs(3)).await;
            let _ = weak.update(cx, |app, cx| {
                if app.state.stop_pending && app.state.stop_retry_at.is_some_and(|t| Instant::now() >= t) {
                    app.state.stop_pending = false;
                    app.state.stop_retry_at = None;
                    cx.notify();
                }
            });
        })
        .detach();

        let rx = self.runtime.dispatch(async move { c.interrupt().await.map_err(|e| e.to_string()) });
        self.spawn_bg(rx, cx, move |app, res, cx| {
            if let Err(e) = res {
                app.state.stop_pending = false;
                app.state.stop_retry_at = None;
                app.show_snack(format!("Stop failed: {e}"), None, cx);
                cx.notify();
            }
        });
    }

    pub fn scroll_chat_to_bottom_soon(&mut self, cx: &mut Context<Self>) {
        self.scroll_lane_to_bottom_soon(false, cx);
    }

    pub fn scroll_traj_to_bottom_soon(&mut self, cx: &mut Context<Self>) {
        self.scroll_lane_to_bottom_soon(true, cx);
    }

    fn scroll_lane_to_bottom_soon(&mut self, is_traj: bool, cx: &mut Context<Self>) {
        self.state.chat_pinned = true;
        if is_traj {
            crate::smooth_scroll::cancel(crate::smooth_scroll::TRAJ);
            self.traj_scroll.scroll_to_bottom();
        } else {
            crate::smooth_scroll::cancel(crate::smooth_scroll::CHAT);
            self.chat_scroll.scroll_to_bottom();
        }
        let scroll_gen = SCROLL_BOTTOM_GEN.fetch_add(1, Ordering::Relaxed) + 1;
        cx.spawn(async move |weak, cx| {
            for delay_ms in [16_u64, 80, 160] {
                cx.background_executor().timer(Duration::from_millis(delay_ms)).await;
                if SCROLL_BOTTOM_GEN.load(Ordering::Relaxed) != scroll_gen {
                    break;
                }
                let ok = weak.update(cx, |app, cx| {
                    if app.state.chat_pinned {
                        if is_traj {
                            app.traj_scroll.scroll_to_bottom();
                        } else {
                            app.chat_scroll.scroll_to_bottom();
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

    pub fn pick_attachments(&mut self, cx: &mut Context<Self>) {
        let paths_rx = cx.prompt_for_paths(gpui::PathPromptOptions {
            files: true,
            directories: false,
            multiple: true,
            prompt: Some("Attach files".into()),
        });
        cx.spawn(async move |weak, cx| {
            let Ok(Ok(Some(paths))) = paths_rx.await else { return };
            let _ = weak.update(cx, |app, cx| app.attach_paths(paths, cx));
        })
        .detach();
    }

    pub(crate) fn attachment_preview_path(&self, name: &str) -> Option<PathBuf> {
        ATT_PREVIEW_PATHS.get_or_init(Default::default).lock().ok()?.get(name).cloned()
    }

    pub(crate) fn uploading_attachment_names(&self) -> Vec<String> {
        UPLOADING_FILES.get_or_init(Default::default).lock().map(|v| v.clone()).unwrap_or_default()
    }

    fn cache_attachment_preview(&self, key: &str, b64: &str, cx: &mut Context<Self>) {
        let dir = self.runtime.cache_dir().clone();
        let key_owned = key.to_string();
        let b64_owned = b64.to_string();
        let rx = self.runtime.dispatch(async move {
            use base64::Engine as _;
            let raw = base64::engine::general_purpose::STANDARD.decode(&b64_owned).map_err(|e| e.to_string())?;
            let _ = std::fs::create_dir_all(&dir);
            let seq = CID_COUNTER.fetch_add(1, Ordering::Relaxed);
            let path = dir.join(format!("att-preview-{seq}.img"));
            std::fs::write(&path, &raw).map_err(|e| e.to_string())?;
            Ok((key_owned, path))
        });
        self.spawn_bg(rx, cx, |_, res, cx| {
            if let Ok((k, path)) = res
                && let Ok(mut map) = ATT_PREVIEW_PATHS.get_or_init(Default::default).lock()
            {
                map.insert(k, path);
                cx.notify();
            }
        });
    }

    /// Attaches local file paths (from file picker or ExternalPaths drag-drop), enforcing limits and resizing images.
    pub(crate) fn attach_paths(&mut self, paths: Vec<PathBuf>, cx: &mut Context<Self>) {
        let Some(c) = self.client.clone() else { return };
        let mut cur_imgs = self.state.attachments.iter().filter(|a| a.image_b64.is_some()).count();
        let mut cur_files = self.state.attachments.iter().filter(|a| a.image_b64.is_none()).count();
        let runtime = self.runtime.clone();

        for p in paths {
            let name = p.file_name().and_then(|n| n.to_str()).unwrap_or("file").to_string();
            let ext = p.extension().and_then(|e| e.to_str()).unwrap_or("");
            let is_img = media_prep::is_image_ext(ext);

            if is_img {
                if cur_imgs >= media_prep::MAX_IMAGES {
                    self.show_snack(format!("At most {} images per message", media_prep::MAX_IMAGES), None, cx);
                    continue;
                }
                cur_imgs += 1;
            } else {
                if cur_files >= media_prep::MAX_FILES {
                    self.show_snack(format!("At most {} files per message", media_prep::MAX_FILES), None, cx);
                    continue;
                }
                cur_files += 1;
                if let Ok(mut up) = UPLOADING_FILES.get_or_init(Default::default).lock() {
                    up.push(name.clone());
                }
                cx.notify();
            }

            let client = c.clone();
            let name_bg = name.clone();
            let name_done = name.clone();
            let rx = runtime.dispatch(async move {
                let bytes = tokio::fs::read(&p).await.map_err(|e| format!("Couldn't read {name_bg}: {e}"))?;
                if bytes.len() > media_prep::MAX_FILE_BYTES {
                    return Err(format!("{name_bg} exceeds the 50 MB limit"));
                }
                if is_img {
                    let b64 = tokio::task::spawn_blocking(move || media_prep::prepare_image_bytes(&name_bg, &bytes))
                        .await
                        .map_err(|e| e.to_string())??;
                    Ok(PendingAttachment { name, upload_id: None, image_b64: Some(b64) })
                } else {
                    let up = client.upload_file(&name_bg, bytes).await.map_err(|e| e.to_string())?;
                    Ok(PendingAttachment { name: up.name, upload_id: Some(up.id), image_b64: None })
                }
            });
            self.spawn_bg(rx, cx, move |app, res, cx| {
                if !is_img
                    && let Ok(mut up) = UPLOADING_FILES.get_or_init(Default::default).lock()
                    && let Some(pos) = up.iter().position(|n| n == &name_done)
                {
                    up.remove(pos);
                }
                match res {
                    Ok(att) => {
                        if let Some(b64) = att.image_b64.as_deref() {
                            app.cache_attachment_preview(&att.name, b64, cx);
                        }
                        app.state.attachments.push(att);
                        cx.notify();
                    }
                    Err(e) => app.show_snack(e, None, cx),
                }
            });
        }
    }

    /// Reads the OS clipboard and decides whether to attach an image, defer to text
    /// insertion, or swallow the paste. Returns true when the paste was handled here
    /// (image attached or clipboard empty, so the caller should stop propagation);
    /// false when the focused input should insert the clipboard text itself.
    /// On Linux/Wayland a clipboard offer frequently carries both an image target and
    /// a text target (browser "copy image" includes the image URL as text/plain, file
    /// managers include file:// URIs). GPUI's Wayland clipboard reads text before image,
    /// so `cx.read_from_clipboard()` alone cannot see the image. We read via arboard
    /// (built with the `wayland-data-control` feature), which requests the `image/png`
    /// target directly, then apply [`clipboard_paste::decide_paste`] to choose between
    /// image and text. See the module docs for the precedence heuristic and its tradeoff.
    pub(crate) fn try_paste_clipboard_image(&mut self, cx: &mut Context<Self>) -> bool {
        let snapshot = read_clipboard_for_paste(cx);
        match clipboard_paste::decide_paste(snapshot.has_image, snapshot.text.as_deref()) {
            clipboard_paste::PasteDecision::PasteImage => {
                let Some(img) = snapshot.image else { return false };
                self.attach_pasted_clipboard_image(img, cx);
                true
            }
            clipboard_paste::PasteDecision::PasteText => false,
            clipboard_paste::PasteDecision::Nothing => true,
        }
    }

    /// Attaches a pasted clipboard image: enforces the max-images limit, resizes to
    /// <= 1568 px JPEG 0.85 off the main thread, caches a preview, and pushes the
    /// attachment onto the composer state.
    pub(crate) fn attach_pasted_clipboard_image(&mut self, img: ClipboardImageData, cx: &mut Context<Self>) {
        let cur_imgs = self.state.attachments.iter().filter(|a| a.image_b64.is_some()).count();
        if cur_imgs >= media_prep::MAX_IMAGES {
            self.show_snack(format!("At most {} images per message", media_prep::MAX_IMAGES), None, cx);
            return;
        }
        let rx = self.runtime.dispatch(async move {
            tokio::task::spawn_blocking(move || img.prepare()).await.map_err(|e| e.to_string())?
        });
        self.spawn_bg(rx, cx, |app, res, cx| match res {
            Ok(b64) => {
                let seq = CID_COUNTER.fetch_add(1, Ordering::Relaxed);
                let name = format!("pasted-{seq}.jpg");
                app.cache_attachment_preview(&name, &b64, cx);
                app.state.attachments.push(PendingAttachment { name, upload_id: None, image_b64: Some(b64) });
                cx.notify();
            }
            Err(e) => app.show_snack(e, None, cx),
        });
    }

    // -----------------------------------------------------------------------
    // History pagination ("Load earlier") & quote jump
    // -----------------------------------------------------------------------

    pub(crate) fn load_earlier_chat(&mut self, is_traj: bool, cx: &mut Context<Self>) {
        if self.state.chat_loading_earlier || !self.state.chat_has_more {
            return;
        }
        let first_id = self.state.events.iter().filter(|e| e.id > 0).map(|e| e.id).min();
        let Some(before) = first_id.filter(|&id| id > 1) else {
            self.state.chat_has_more = false;
            cx.notify();
            return;
        };
        let Some(c) = self.client.clone() else { return };
        let scroll = if is_traj { self.traj_scroll.clone() } else { self.chat_scroll.clone() };
        let old_max_h: f32 = scroll.max_offset().y.into();
        let old_off = scroll.offset();
        let old_y: f32 = old_off.y.into();

        self.state.chat_loading_earlier = true;
        cx.notify();

        let rx = self.runtime.dispatch(async move { c.history(Some(before), 200).await.map_err(|e| e.to_string()) });
        self.spawn_bg(rx, cx, move |app, res, cx| {
            app.state.chat_loading_earlier = false;
            match res {
                Ok(hist) => {
                    let fetched_len = hist.events.len();
                    app.record_approval_outcomes(&hist.events);
                    let imgs = collect_event_images(&hist.events);
                    let existing_ids: HashSet<u64> =
                        app.state.events.iter().filter(|e| e.id > 0).map(|e| e.id).collect();
                    let mut older: Vec<EventRecord> =
                        hist.events.into_iter().filter(|e| e.id == 0 || !existing_ids.contains(&e.id)).collect();
                    let new_first = older.iter().filter(|e| e.id > 0).map(|e| e.id).min().unwrap_or(1);
                    if older.is_empty() || fetched_len < 200 || new_first <= 1 {
                        app.state.chat_has_more = false;
                    }
                    if !older.is_empty() {
                        older.append(&mut app.state.events);
                        app.state.events = older;
                        app.state.events_rev = app.state.events_rev.wrapping_add(1);
                        app.runtime.schedule_chat_cache(app.data_dir.clone(), Arc::from(app.state.events.as_slice()));
                        if !imgs.is_empty() {
                            app.prefetch_media(imgs, cx);
                        }
                        cx.spawn(async move |weak, cx| {
                            cx.background_executor().timer(Duration::from_millis(45)).await;
                            let _ = weak.update(cx, |app, cx| {
                                let new_max_h: f32 = scroll.max_offset().y.into();
                                let delta = (new_max_h - old_max_h).max(0.0);
                                crate::smooth_scroll::cancel(if is_traj {
                                    crate::smooth_scroll::TRAJ
                                } else {
                                    crate::smooth_scroll::CHAT
                                });
                                scroll.set_offset(point(old_off.x, px(old_y - delta)));
                                let _ = app;
                                cx.notify();
                            });
                        })
                        .detach();
                    }
                }
                Err(e) => app.show_snack(format!("Couldn't load earlier messages: {e}"), None, cx),
            }
            cx.notify();
        });
    }

    /// Jumps to a Chat or Trajectory event, auto-expanding owning turn traces, paginating if missing, and flashing 1.2s
    pub(crate) fn jump_to_chat_event_in_lane(&mut self, lane: &str, event_id: u64, cx: &mut Context<Self>) {
        let is_traj = lane == "t";
        let target_lane = if is_traj { ChatLane::Trajectory } else { ChatLane::Chat };
        let switched_lane = self.state.lane != target_lane;
        if switched_lane {
            self.state.lane = target_lane;
            self.on_chat_lane_changed(target_lane, cx);
        }
        self.state.offscreen_ping = None;

        // If the target event belongs to a compacted turn, expand that turn's final message trace.
        let mut resolved_id = event_id;
        if let Some(ev) = self.state.events.iter().find(|e| e.id == event_id)
            && let Some(tid) = ev.turn_id
            && let Some(final_id) = self
                .state
                .events
                .iter()
                .find(|e| e.kind == "turn_done" && (e.turn_id == Some(tid) || e.merged_turn_ids.contains(&tid)))
                .and_then(|e| e.u64_field("final_id"))
        {
            self.state.expanded_traces.insert(final_id);
            resolved_id = final_id;
        }
        self.flash_chat_event(resolved_id, cx);

        let (key, scroll) = if is_traj {
            (crate::smooth_scroll::TRAJ, &self.traj_scroll)
        } else {
            (crate::smooth_scroll::CHAT, &self.chat_scroll)
        };
        let max_y: f32 = scroll.max_offset().y.into();
        let vp_h: f32 = scroll.bounds().size.height.into();

        if !switched_lane
            && let Some(bounds) = crate::views::chat::item_content_bounds(is_traj, resolved_id)
                .or_else(|| crate::views::chat::item_content_bounds(is_traj, event_id))
        {
            match resolve_event_scroll_target(bounds, max_y, vp_h) {
                EventScrollTarget::Bottom => {
                    self.state.chat_pinned = true;
                    self.state.chat_missed = 0;
                    crate::smooth_scroll::animate_to_bottom(key, scroll);
                }
                EventScrollTarget::Offset(target_y) => {
                    self.state.chat_pinned = false;
                    crate::smooth_scroll::animate_to(key, scroll, target_y);
                }
            }
        } else {
            let lane_events: Vec<u64> = self
                .state
                .events
                .iter()
                .filter(|e| e.is_trajectory() == is_traj && !matches!(e.kind.as_str(), "turn_done" | "approval_done"))
                .map(|e| e.id)
                .collect();
            if let Some(pos) = lane_events.iter().position(|&id| id == resolved_id || id == event_id) {
                let denom = lane_events.len().saturating_sub(1);
                let frac = if denom == 0 { 1.0 } else { pos as f32 / denom as f32 };
                if frac >= 0.98 || max_y <= 1.0 {
                    self.state.chat_pinned = true;
                    self.state.chat_missed = 0;
                    crate::smooth_scroll::animate_to_bottom(key, scroll);
                } else {
                    let target_y = -(max_y * frac).clamp(0.0, max_y);
                    self.state.chat_pinned = false;
                    crate::smooth_scroll::animate_to(key, scroll, target_y);
                }
            } else if event_id > 0 && self.state.chat_has_more {
                self.load_earlier_chat(is_traj, cx);
            }
        }
        cx.notify();
    }

    pub(crate) fn active_flash_event_id(&self) -> Option<u64> {
        let id = self.state.flash_event_id?;
        if self.state.flash_until.is_some_and(|u| Instant::now() > u) { None } else { Some(id) }
    }

    pub(crate) fn is_timestamp_expanded(&self, event_id: u64) -> bool {
        self.state.expanded_timestamps.contains(&event_id) || self.state.timestamp_visible.contains(&event_id)
    }

    pub(crate) fn toggle_timestamp_expanded(&mut self, event_id: u64, cx: &mut Context<Self>) {
        let was = self.is_timestamp_expanded(event_id);
        if was {
            self.state.expanded_timestamps.remove(&event_id);
            self.state.timestamp_visible.remove(&event_id);
        } else {
            self.state.expanded_timestamps.insert(event_id);
            self.state.timestamp_visible.insert(event_id);
        }
        cx.notify();
    }

    // -----------------------------------------------------------------------
    // Approval & Secret cards
    // -----------------------------------------------------------------------

    pub(crate) fn ensure_secret_input(
        &mut self,
        aid: &str,
        multiline: bool,
        cx: &mut Context<Self>,
    ) -> Entity<TextInput> {
        if let Some(existing) = self.secret_inputs.get(aid) {
            return existing.clone();
        }
        let aid_owned = aid.to_string();
        let aid_chg = aid.to_string();
        let revealed = self.state.secret_revealed.contains(aid);
        let weak_submit = cx.entity().downgrade();
        let weak_chg = cx.entity().downgrade();
        let (tc, pc, pr) = (self.theme.text, self.theme.text_3, self.theme.primary);
        let placeholder = if multiline { "Paste secret" } else { "Enter or paste secret" };
        let input = cx.new(|cx| {
            let mut ti = TextInput::new(placeholder, cx)
                .multiline(multiline)
                .masked(!revealed)
                .monospace(true)
                .font_size(14.0, 20.0)
                .on_change(move |_, _, cx| {
                    let aid_c = aid_chg.clone();
                    let _ = weak_chg.update(cx, |app, cx| {
                        app.state.approval_errors.remove(&aid_c);
                        cx.notify();
                    });
                });
            if !multiline {
                let aid_s = aid_owned.clone();
                ti = ti.on_submit(move |_, _, cx| {
                    let aid_sub = aid_s.clone();
                    let _ = weak_submit.update(cx, |app, cx| app.submit_secret(aid_sub, cx));
                });
            }
            ti.set_colors(tc, pc, pr);
            ti
        });
        self.secret_inputs.insert(aid.to_string(), input.clone());
        input
    }

    pub(crate) fn ensure_approval_note_input(
        &mut self,
        aid: &str,
        is_question: bool,
        actor: &str,
        cx: &mut Context<Self>,
    ) -> Entity<TextInput> {
        if let Some(existing) = self.approval_notes.get(aid) {
            return existing.clone();
        }
        let (tc, pc, pr) = (self.theme.text, self.theme.text_3, self.theme.primary);
        let placeholder = if is_question { format!("Answer {actor}") } else { format!("Note for {actor}") };
        let weak_chg = cx.entity().downgrade();
        let input = cx.new(|cx| {
            let mut ti =
                TextInput::new(placeholder, cx).multiline(true).font_size(14.0, 20.0).on_change(move |_, _, cx| {
                    let _ = weak_chg.update(cx, |_, cx| cx.notify());
                });
            ti.set_colors(tc, pc, pr);
            ti
        });
        self.approval_notes.insert(aid.to_string(), input.clone());
        input
    }

    pub(crate) fn ensure_expiry_ticker(&self, cx: &mut Context<Self>) {
        if self.freeze_motion || EXPIRY_TICKER_RUNNING.swap(true, Ordering::SeqCst) {
            return;
        }
        cx.spawn(async move |weak, cx| {
            loop {
                cx.background_executor().timer(Duration::from_secs(1)).await;
                let keep_going = weak
                    .update(cx, |app, cx| {
                        let any_expiring = app.state.events.iter().any(|ev| {
                            if ev.kind != "approval" {
                                return false;
                            }
                            let aid = ev.str_field("aid").unwrap_or("");
                            let settled = (!aid.is_empty() && app.state.approval_outcomes.contains_key(aid))
                                || ev.str_field("status").is_some()
                                || ev.str_field("decision").is_some();
                            !settled && ev.f64_field("expires").is_some_and(|e| e > 0.0)
                        });
                        if any_expiring {
                            cx.notify();
                        }
                        any_expiring
                    })
                    .unwrap_or(false);
                if !keep_going {
                    EXPIRY_TICKER_RUNNING.store(false, Ordering::SeqCst);
                    break;
                }
            }
        })
        .detach();
    }

    /// 1s elapsed-clock ticker for running Activity blocks
    pub(crate) fn ensure_live_clock_ticker(&self, cx: &mut Context<Self>) {
        if self.freeze_motion || LIVE_CLOCK_TICKER_RUNNING.swap(true, Ordering::SeqCst) {
            return;
        }
        cx.spawn(async move |weak, cx| {
            loop {
                cx.background_executor().timer(Duration::from_secs(1)).await;
                let keep = weak
                    .update(cx, |app, cx| {
                        let active = app.state.session.busy || app.state.session.quick_busy > 0;
                        if active && app.state.tab == Tab::Chat && app.state.detail.is_none() {
                            cx.notify();
                        }
                        active
                    })
                    .unwrap_or(false);
                if !keep {
                    LIVE_CLOCK_TICKER_RUNNING.store(false, Ordering::SeqCst);
                    break;
                }
            }
        })
        .detach();
    }

    pub fn decide_approval(
        &mut self,
        aid: String,
        decision: &'static str,
        option: Option<String>,
        note: Option<String>,
        cx: &mut Context<Self>,
    ) {
        if !self.state.approval_inflight.insert(aid.clone()) {
            return;
        }
        let Some(c) = self.client.clone() else {
            self.state.approval_inflight.remove(&aid);
            return;
        };
        self.state.deny_note_card = None;
        if let Some(inp) = self.approval_notes.get(&aid) {
            inp.update(cx, |i, cx| i.clear(cx));
        }
        self.deny_note_input.update(cx, |i, cx| i.clear(cx));
        cx.notify();

        let aid_req = aid.clone();
        let rx = self.runtime.dispatch(async move {
            c.decide_approval(&aid_req, decision, option.as_deref(), note.as_deref()).await.map_err(|e| match e {
                seimei_client::api::ApiError::Status(409, _) => "409".to_string(),
                other => other.to_string(),
            })
        });
        self.spawn_bg(rx, cx, move |app, res, cx| {
            match res {
                Ok(_) => {
                    app.state.approval_inflight.remove(&aid);
                }
                Err(e) if e == "409" || app.state.approval_outcomes.contains_key(&aid) => {
                    app.state.approval_inflight.remove(&aid);
                }
                Err(e) => {
                    app.state.approval_inflight.remove(&aid);
                    app.show_snack(format!("Couldn't send your answer: {e}"), None, cx);
                }
            }
            cx.notify();
        });
    }

    pub fn submit_secret(&mut self, aid: String, cx: &mut Context<Self>) {
        // never fall back to the shared `self.secret_input` - that could
        // submit a secret typed for a different approval card (cross-card confusion).
        // If the per-aid input doesn't exist yet, refuse (no-op).
        let Some(input_entity) = self.secret_inputs.get(&aid).cloned() else {
            return;
        };
        let val = input_entity.read(cx).value().to_string();
        if val.trim().is_empty() || !self.state.approval_inflight.insert(aid.clone()) {
            return;
        }
        let Some(c) = self.client.clone() else {
            self.state.approval_inflight.remove(&aid);
            return;
        };
        self.state.approval_errors.remove(&aid);
        cx.notify();

        let aid_req = aid.clone();
        let rx = self.runtime.dispatch(async move {
            c.submit_secret(&aid_req, &val).await.map_err(|e| match e {
                seimei_client::api::ApiError::Status(409, _) => "409".to_string(),
                other => other.to_string(),
            })
        });
        self.spawn_bg(rx, cx, move |app, res, cx| {
            app.state.approval_inflight.remove(&aid);
            match res {
                Ok(_) => {
                    if let Some(inp) = app.secret_inputs.get(&aid) {
                        inp.update(cx, |i, cx| {
                            i.clear(cx);
                            i.set_masked(true, cx);
                        });
                    }
                    app.state.secret_revealed.remove(&aid);
                    app.state.approval_errors.remove(&aid);
                }
                Err(e) if e == "409" || app.state.approval_outcomes.contains_key(&aid) => {
                    if let Some(inp) = app.secret_inputs.get(&aid) {
                        inp.update(cx, |i, cx| i.clear(cx));
                    }
                    app.state.approval_errors.remove(&aid);
                }
                Err(e) => {
                    app.state.approval_errors.insert(aid, e);
                }
            }
            cx.notify();
        });
    }

    // -----------------------------------------------------------------------
    // Authenticated file downloads & inline audio player
    // -----------------------------------------------------------------------

    /// Downloads a Chat file/upload using authenticated SeimeiClient::download_to_file, never raw run::open(&url).
    pub(crate) fn download_chat_file(&mut self, api_path: String, filename: String, cx: &mut Context<Self>) {
        let Some(c) = self.client.clone() else { return };
        let clean_name = sanitize_filename(&filename);
        let dest = self.data_dir.join("downloads").join(&clean_name);
        let dest_open = dest.clone();
        let rx = self.runtime.dispatch(async move {
            c.download_to_file(&api_path, &dest).await.map_err(|e| e.to_string())?;
            Ok(dest_open)
        });
        self.spawn_bg(rx, cx, move |app, res, cx| match res {
            Ok(saved) => {
                app.show_snack(format!("Saved {clean_name}"), None, cx);
                let _ = seimei_client::run::open(&saved.to_string_lossy());
            }
            Err(e) => app.show_snack(format!("Download failed: {e}"), None, cx),
        });
    }

    pub(crate) fn toggle_audio_play(
        &mut self,
        event_id: u64,
        upload_id: String,
        _name: String,
        ext: String,
        cx: &mut Context<Self>,
    ) {
        if let Some((playing, elapsed, duration)) = audio::toggle_existing_inline_audio(event_id) {
            self.state.audio_playing =
                Some(AudioPlaybackState { event_id, playing, elapsed_secs: elapsed, duration_secs: duration });
            if playing {
                self.ensure_audio_poll(cx);
            }
            cx.notify();
            return;
        }
        let Some(c) = self.client.clone() else { return };
        audio::set_audio_error(event_id, None);
        self.state.audio_playing =
            Some(AudioPlaybackState { event_id, playing: false, elapsed_secs: 0.0, duration_secs: 0.0 });
        cx.notify();

        let rx = self.runtime.dispatch(async move {
            let bytes = c.upload_bytes(&upload_id, None).await.map_err(|e| e.to_string())?;
            tokio::task::spawn_blocking(move || audio::start_inline_audio(event_id, bytes, Some(&ext)))
                .await
                .map_err(|e| e.to_string())?
        });
        self.spawn_bg(rx, cx, move |app, res, cx| match res {
            Ok(duration) => {
                app.state.audio_playing =
                    Some(AudioPlaybackState { event_id, playing: true, elapsed_secs: 0.0, duration_secs: duration });
                app.ensure_audio_poll(cx);
                cx.notify();
            }
            Err(e) => {
                app.state.audio_playing = None;
                audio::set_audio_error(event_id, Some(e));
                cx.notify();
            }
        });
    }

    pub(crate) fn seek_audio(&mut self, event_id: u64, ratio: f32, cx: &mut Context<Self>) {
        if let Some((playing, elapsed, duration)) = audio::seek_inline_audio(event_id, ratio) {
            if let Some(st) = &mut self.state.audio_playing
                && st.event_id == event_id
            {
                st.playing = playing;
                st.elapsed_secs = elapsed;
                st.duration_secs = duration;
            }
            cx.notify();
        }
    }

    fn ensure_audio_poll(&self, cx: &mut Context<Self>) {
        if AUDIO_POLL_RUNNING.swap(true, Ordering::SeqCst) {
            return;
        }
        cx.spawn(async move |weak, cx| {
            loop {
                cx.background_executor().timer(Duration::from_millis(200)).await;
                let keep = weak
                    .update(cx, |app, cx| {
                        if let Some((event_id, playing, elapsed_secs, duration_secs)) = audio::poll_inline_audio() {
                            app.state.audio_playing =
                                Some(AudioPlaybackState { event_id, playing, elapsed_secs, duration_secs });
                            cx.notify();
                            playing
                        } else {
                            false
                        }
                    })
                    .unwrap_or(false);
                if !keep {
                    AUDIO_POLL_RUNNING.store(false, Ordering::SeqCst);
                    break;
                }
            }
        })
        .detach();
    }

    // -----------------------------------------------------------------------
    // Native Dictation / ASR & Full-Duplex Voice Calls
    // -----------------------------------------------------------------------

    pub fn toggle_dictation(&mut self, cx: &mut Context<Self>) {
        if self.state.dictating || self.state.asr_recording.is_some() {
            audio::stop_asr_session(true);
            if let Some(rec) = &mut self.state.asr_recording {
                rec.transcribing = true;
            }
            cx.notify();
            return;
        }
        let Some(c) = self.client.clone() else { return };
        let target_detail = self.state.detail.is_some();
        let target_inp = if target_detail { self.detail_composer_input.clone() } else { self.composer_input.clone() };
        let draft = target_inp.read(cx).value().to_string();
        let (chat_id, screen) = if let Some(d) = &self.state.detail {
            match &d.kind {
                crate::state::DetailKind::Thread(id) => (format!("thread:{id}"), "thread".to_string()),
                crate::state::DetailKind::Worker(id) => (format!("worker:{id}"), "worker".to_string()),
                crate::state::DetailKind::Session(pid) => (format!("session:{pid}"), "session".to_string()),
                crate::state::DetailKind::DraftThread { .. } => ("seimei".to_string(), "thread".to_string()),
            }
        } else {
            ("seimei".to_string(), "chat".to_string())
        };

        match audio::start_asr_session(&self.runtime, c, chat_id, screen, draft) {
            Ok(()) => {
                self.state.dictating = true;
                self.state.asr_recording = Some(AsrRecordingState { target_detail, transcribing: false });
                self.ensure_asr_poll(cx);
                cx.notify();
            }
            Err(e) => {
                self.state.dictating = false;
                self.state.asr_recording = None;
                self.show_snack(e, None, cx);
            }
        }
    }

    pub(crate) fn discard_dictation(&mut self, cx: &mut Context<Self>) {
        audio::stop_asr_session(false);
        self.state.dictating = false;
        self.state.asr_recording = None;
        cx.notify();
    }

    fn ensure_asr_poll(&self, cx: &mut Context<Self>) {
        if ASR_POLL_RUNNING.swap(true, Ordering::SeqCst) {
            return;
        }
        cx.spawn(async move |weak, cx| {
            loop {
                cx.background_executor().timer(Duration::from_millis(80)).await;
                let keep = weak
                    .update(cx, |app, cx| {
                        let (chunks, voice_wav, err, done) = audio::drain_asr_finalized();
                        let target_detail = app.state.asr_recording.as_ref().map(|r| r.target_detail).unwrap_or(false);
                        if !chunks.is_empty() {
                            let target = if target_detail {
                                app.detail_composer_input.clone()
                            } else {
                                app.composer_input.clone()
                            };
                            for chunk in chunks {
                                audio::record_dictated_text(&chunk);
                                let cur = target.read(cx).value().to_string();
                                let next = if cur.is_empty() {
                                    chunk
                                } else if cur.ends_with(char::is_whitespace) {
                                    format!("{cur}{chunk}")
                                } else {
                                    format!("{cur} {chunk}")
                                };
                                target.update(cx, |i, cx| i.set_value(next, cx));
                            }
                            if !target_detail {
                                app.schedule_save_chat_draft(cx);
                            }
                        }
                        if let Some(wav) = voice_wav
                            && let Some(c) = app.client.clone()
                        {
                            let rt = app.runtime.clone();
                            let rx = rt.dispatch(async move {
                                c.upload_file("voice-note.wav", wav).await.map_err(|e| e.to_string())
                            });
                            app.spawn_bg(rx, cx, |app, res, cx| match res {
                                Ok(up) => {
                                    app.state.attachments.push(PendingAttachment {
                                        name: up.name,
                                        upload_id: Some(up.id),
                                        image_b64: None,
                                    });
                                    cx.notify();
                                }
                                Err(e) => app.show_snack(format!("Voice note upload failed: {e}"), None, cx),
                            });
                        }
                        if let Some(e) = err {
                            app.show_snack(e, None, cx);
                        }
                        if done {
                            app.state.dictating = false;
                            app.state.asr_recording = None;
                            cx.notify();
                            return false;
                        }
                        if let Some(snap) = audio::asr_ui_snapshot()
                            && let Some(rec) = &mut app.state.asr_recording
                        {
                            let changed = rec.transcribing != snap.transcribing || !snap.transcribing;
                            rec.transcribing = snap.transcribing;
                            if changed {
                                cx.notify();
                            }
                        } else {
                            cx.notify();
                        }
                        app.state.asr_recording.is_some()
                    })
                    .unwrap_or(false);
                if !keep {
                    ASR_POLL_RUNNING.store(false, Ordering::SeqCst);
                    break;
                }
            }
        })
        .detach();
    }

    pub(crate) fn is_call_row_expanded(&self, key: &str) -> bool {
        is_call_row_expanded(key)
    }

    pub(crate) fn toggle_call_row_expanded(&self, key: String) {
        toggle_call_row_expanded(key);
    }

    pub(crate) fn audio_error_for(&self, event_id: u64) -> Option<String> {
        audio::audio_error_for(event_id)
    }

    pub(crate) fn is_voice_confirm_open(&self) -> bool {
        audio::is_voice_confirm_open()
    }

    pub(crate) fn voice_speed_pref(&self) -> f32 {
        audio::voice_speed_pref()
    }

    /// Snapshot of active voice call UI state: `(status, muted, talking, playing, elapsed_secs, levels)`.
    pub(crate) fn voice_ui_snapshot(&self) -> (String, bool, bool, bool, u64, [f32; 26]) {
        let snap = audio::voice_snapshot().unwrap_or_default();
        (snap.status, snap.muted, snap.talking, snap.playing, snap.elapsed_secs, snap.levels)
    }

    /// Snapshot of active dictation UI state: `(partial, transcribing, elapsed_secs, levels)`.
    pub(crate) fn asr_ui_snapshot(&self) -> Option<(String, bool, u64, [f32; 24])> {
        let snap = audio::asr_ui_snapshot()?;
        Some((snap.partial, snap.transcribing, snap.elapsed_secs, snap.levels))
    }

    pub(crate) fn open_voice_call_confirm(&mut self, cx: &mut Context<Self>) {
        if self.state.voice_call.is_some() {
            return;
        }
        audio::set_voice_confirm_open(true);
        cx.notify();
    }

    pub(crate) fn close_voice_call_confirm(&mut self, cx: &mut Context<Self>) {
        audio::set_voice_confirm_open(false);
        cx.notify();
    }

    pub(crate) fn start_voice_call(&mut self, cx: &mut Context<Self>) {
        audio::set_voice_confirm_open(false);
        let Some(c) = self.client.clone() else { return };
        match audio::start_voice_session(&self.runtime, c) {
            Ok(()) => {
                self.state.voice_call =
                    Some(VoiceCallState { active: true, muted: false, status: "connecting".into() });
                self.ensure_voice_poll(cx);
                cx.notify();
            }
            Err(e) => {
                self.state.voice_call = None;
                self.show_snack(e, None, cx);
            }
        }
    }

    pub(crate) fn toggle_voice_mute(&mut self, cx: &mut Context<Self>) {
        if let Some(muted) = audio::toggle_voice_mute()
            && let Some(vc) = &mut self.state.voice_call
        {
            vc.muted = muted;
            cx.notify();
        }
    }

    pub(crate) fn cycle_voice_speed(&mut self, cx: &mut Context<Self>) {
        audio::cycle_voice_speed_pref();
        cx.notify();
    }

    pub(crate) fn hang_up_voice_call(&mut self, cx: &mut Context<Self>) {
        audio::hang_up_voice();
        self.state.voice_call = None;
        self.show_snack("Call ended".into(), None, cx);
    }

    fn ensure_voice_poll(&self, cx: &mut Context<Self>) {
        if VOICE_POLL_RUNNING.swap(true, Ordering::SeqCst) {
            return;
        }
        cx.spawn(async move |weak, cx| {
            loop {
                cx.background_executor().timer(Duration::from_millis(80)).await;
                let keep = weak
                    .update(cx, |app, cx| {
                        let Some(snap) = audio::voice_snapshot() else {
                            app.state.voice_call = None;
                            cx.notify();
                            return false;
                        };
                        if let Some(err) = snap.error {
                            app.show_snack(err, None, cx);
                        }
                        if !snap.active {
                            audio::hang_up_voice();
                            app.state.voice_call = None;
                            cx.notify();
                            return false;
                        }
                        app.state.voice_call =
                            Some(VoiceCallState { active: true, muted: snap.muted, status: snap.status });
                        cx.notify();
                        true
                    })
                    .unwrap_or(false);
                if !keep {
                    VOICE_POLL_RUNNING.store(false, Ordering::SeqCst);
                    break;
                }
            }
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use base64::Engine as _;
    use image::GenericImageView;

    #[test]
    fn chat_pin_state_tracks_bottom_and_jump_threshold() {
        assert_eq!(compute_chat_pin_state(0.0, 0.0, 600.0), (true, false));
        assert_eq!(compute_chat_pin_state(-500.0, 500.0, 600.0), (true, false));
        assert_eq!(compute_chat_pin_state(-470.0, 500.0, 600.0), (true, false));
        assert_eq!(compute_chat_pin_state(-400.0, 500.0, 600.0), (false, false));
        assert_eq!(compute_chat_pin_state(-100.0, 500.0, 600.0), (false, true));
    }

    #[test]
    fn resolve_event_scroll_target_pins_tail_items_to_bottom_and_centers_earlier_items() {
        // Content height = max_y (2000) + viewport (600) = 2600.
        // Tail approval card (even a tall one reaching bottom): always pins to the very bottom.
        assert_eq!(resolve_event_scroll_target((1900.0, 2560.0), 2000.0, 600.0), EventScrollTarget::Bottom);
        assert_eq!(resolve_event_scroll_target((2350.0, 2550.0), 2000.0, 600.0), EventScrollTarget::Bottom);
        // Card well above newer messages: centers in the viewport.
        assert_eq!(resolve_event_scroll_target((800.0, 1000.0), 2000.0, 600.0), EventScrollTarget::Offset(-600.0));
        // Card near the top clamps to 0.
        assert_eq!(resolve_event_scroll_target((40.0, 120.0), 2000.0, 600.0), EventScrollTarget::Offset(-0.0));
    }

    #[test]
    fn sanitize_filename_cleans_unsafe_chars() {
        assert_eq!(sanitize_filename("../foo/bar:baz.txt"), "_foo_bar_baz.txt");
        assert_eq!(sanitize_filename("..."), "download");
    }

    #[test]
    fn clipboard_image_data_from_encoded_decodes_png_to_rgba() {
        // Build a 2x2 red PNG in memory, then decode it via from_encoded.
        let rgba = image::RgbaImage::from_pixel(2, 2, image::Rgba([255, 0, 0, 255]));
        let mut png_bytes = Vec::new();
        {
            use image::ImageEncoder as _;
            image::codecs::png::PngEncoder::new(&mut png_bytes)
                .write_image(rgba.as_raw(), 2, 2, image::ExtendedColorType::Rgba8)
                .expect("png encode");
        }
        let data = ClipboardImageData::from_encoded(&png_bytes).expect("decodes png");
        assert_eq!(data.width, 2);
        assert_eq!(data.height, 2);
        assert_eq!(data.rgba.len(), 2 * 2 * 4);
        // First pixel is red.
        assert_eq!(&data.rgba[0..4], &[255, 0, 0, 255]);
    }

    #[test]
    fn clipboard_image_data_from_encoded_rejects_invalid_bytes() {
        assert!(ClipboardImageData::from_encoded(b"not an image").is_none());
        assert!(ClipboardImageData::from_encoded(&[]).is_none());
    }

    #[test]
    fn clipboard_image_data_prepare_produces_valid_jpeg_base64() {
        let rgba = image::RgbaImage::from_pixel(4, 4, image::Rgba([0, 128, 255, 255]));
        let data = ClipboardImageData::from_rgba(4, 4, rgba.into_raw());
        let b64 = data.prepare().expect("prepares jpeg");
        let raw = base64::engine::general_purpose::STANDARD.decode(&b64).expect("valid b64");
        let decoded = image::load_from_memory(&raw).expect("valid jpeg");
        assert_eq!(decoded.dimensions(), (4, 4));
    }

    #[test]
    fn clipboard_image_data_prepare_resizes_oversized_to_1568() {
        let rgba = image::RgbaImage::from_pixel(3000, 1500, image::Rgba([10, 20, 30, 255]));
        let data = ClipboardImageData::from_rgba(3000, 1500, rgba.into_raw());
        let b64 = data.prepare().expect("prepares jpeg");
        let raw = base64::engine::general_purpose::STANDARD.decode(&b64).expect("valid b64");
        let decoded = image::load_from_memory(&raw).expect("valid jpeg");
        assert_eq!(decoded.dimensions(), (1568, 784));
    }

    #[test]
    fn clipboard_image_data_to_png_bytes_roundtrips() {
        let rgba = image::RgbaImage::from_pixel(3, 3, image::Rgba([1, 2, 3, 255]));
        let data = ClipboardImageData::from_rgba(3, 3, rgba.into_raw());
        let png = data.to_png_bytes().expect("encodes png");
        let decoded = image::load_from_memory(&png).expect("valid png");
        assert_eq!(decoded.dimensions(), (3, 3));
        let out_rgba = decoded.to_rgba8();
        assert_eq!(&out_rgba.as_raw()[0..4], &[1, 2, 3, 255]);
    }

    #[test]
    fn should_probe_arboard_skips_real_text_and_existing_images() {
        // Real text content wins over any accompanying image, so arboard must not be probed.
        assert_eq!(should_probe_arboard(false, Some("hello world")), (false, false));
        assert_eq!(should_probe_arboard(false, Some("line 1\nline 2")), (false, false));
        // An image already decoded from GPUI needs no arboard probe.
        assert_eq!(should_probe_arboard(true, None), (false, false));
        assert_eq!(should_probe_arboard(true, Some("https://example.com/a.png")), (false, false));
        // Image metadata text (URL, file URI, image filename) probes image only, never text.
        assert_eq!(should_probe_arboard(false, Some("https://example.com/a.png")), (false, true));
        assert_eq!(should_probe_arboard(false, Some("file:///tmp/pic.png")), (false, true));
        assert_eq!(should_probe_arboard(false, Some("screenshot.png")), (false, true));
        // Empty GPUI read probes both text and image.
        assert_eq!(should_probe_arboard(false, None), (true, true));
    }
}
