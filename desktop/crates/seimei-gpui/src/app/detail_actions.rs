//! Workers, user sessions, side threads, and `#spage` detail page actions on SeimeiApp.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::ops::ControlFlow;
use std::path::PathBuf;
use std::time::Duration;

use gpui::{Context, KeyDownEvent, Window};
use seimei_client::api::ApiError;
use seimei_client::cache;
use seimei_client::format::{home_path, now_ms, now_secs};
use seimei_client::models::{EventRecord, ThreadInfo, UserSessionInfo};
use serde_json::{Value, json};

use crate::app::chat_actions::media_prep::{MAX_FILE_BYTES, MAX_FILES, MAX_IMAGES, is_image_ext, prepare_image_bytes};
use crate::runtime::await_task;
use crate::state::{ActiveSheet, ChatLane, DetailKind, DetailPageState, PendingAttachment, QuoteReply, Tab};

use super::{SeimeiApp, collect_event_images, merge_json_object};

const SESSION_POLL_BUSY_MS: u64 = 2_500;
const SESSION_POLL_IDLE_MS: u64 = 15_000;
const SESSION_POLL_BACKOFF_MIN_MS: u64 = 4_000;
const SESSION_POLL_BACKOFF_MAX_MS: u64 = 30_000;
const SESSION_POLL_SOON_MS: u64 = 600;
const THREAD_SEEN_DEBOUNCE_MS: u64 = 800;
const STOP_RETRY_MS: u64 = 3_000;
const FLASH_CLEAR_MS: u64 = 1_400;

#[derive(Clone, Debug)]
enum DetailSnackAction {
    UndoArchive { kind: DetailKind, title: String, restore_archived: bool },
    OpenWorker(String),
    ShowChat,
}

thread_local! {
    static PENDING_SNACK_ACTION: RefCell<Option<DetailSnackAction>> = const { RefCell::new(None) };
    static CID_SEQ: RefCell<u64> = const { RefCell::new(1) };
}

fn next_cid() -> String {
    let n = CID_SEQ.with(|c| {
        let mut v = c.borrow_mut();
        let cur = *v;
        *v = cur.wrapping_add(1);
        cur
    });
    format!("gpui-{}-{n}", now_ms())
}

fn set_pending_snack_action(act: Option<DetailSnackAction>) {
    PENDING_SNACK_ACTION.with(|slot| *slot.borrow_mut() = act);
}

fn take_pending_snack_action() -> Option<DetailSnackAction> {
    PENDING_SNACK_ACTION.with(|slot| slot.borrow_mut().take())
}

enum SessionPollOutcome {
    Data(Value, bool),
    NotFound,
    Error(String),
}

fn json_cursor_to_string(v: &Value) -> Option<String> {
    match v {
        Value::Number(n) => Some(n.to_string()),
        Value::String(s) if !s.is_empty() => Some(s.clone()),
        _ => None,
    }
}

fn is_cursor_shrunk(prev: Option<&str>, next: Option<&str>) -> bool {
    match (prev.and_then(|s| s.parse::<u64>().ok()), next.and_then(|s| s.parse::<u64>().ok())) {
        (Some(p), Some(n)) => n < p,
        _ => false,
    }
}

fn session_poll_interval_ms(resp: &Value) -> u64 {
    let status = resp["session"]["status"].as_str().or_else(|| resp["session"]["state"].as_str()).unwrap_or("");
    let is_busy = matches!(status, "busy" | "running") || !resp["doing"].is_null();
    if is_busy { SESSION_POLL_BUSY_MS } else { SESSION_POLL_IDLE_MS }
}

/// Stable storage key for per-page drafts (`detail_drafts`) and bounded page cache (`keep`).
pub(crate) fn detail_storage_key(kind: &DetailKind) -> String {
    match kind {
        DetailKind::Worker(id) => format!("worker:{id}"),
        DetailKind::Session(pid) => format!("session:{pid}"),
        DetailKind::Thread(id) => format!("thread:{id}"),
        DetailKind::DraftThread { .. } => "thread:new".into(),
    }
}

/// Computes the dynamic composer placeholder matching `web/agents.js` (22-char name cap).
pub(crate) fn detail_composer_placeholder(detail: &DetailPageState, name: &str) -> String {
    match &detail.kind {
        DetailKind::DraftThread { .. } => "Ask on the side".into(),
        DetailKind::Worker(_) => {
            if detail.meta["state"].as_str() == Some("asking") {
                "Your answer".into()
            } else {
                format!("Message {}", truncate_chars(name, 22))
            }
        }
        DetailKind::Session(_) => {
            if detail.ask.as_ref().is_some_and(|a| a["answerable"].as_bool().unwrap_or(false)) {
                "Your answer".into()
            } else {
                format!("Message {}", truncate_chars(name, 22))
            }
        }
        DetailKind::Thread(_) => {
            let shiki = detail.meta["shikigami"].as_str().or_else(|| detail.meta["worker_id"].as_str()).unwrap_or("");
            if !shiki.is_empty() { "Now a shikigami".into() } else { format!("Message {}", truncate_chars(name, 22)) }
        }
    }
}

fn truncate_chars(s: &str, max: usize) -> String {
    let trimmed = s.trim();
    if trimmed.is_empty() {
        return "agent".into();
    }
    let count = trimmed.chars().count();
    if count <= max {
        trimmed.to_string()
    } else {
        let mut out: String = trimmed.chars().take(max.saturating_sub(1)).collect();
        out.push('\u{2026}');
        out
    }
}

/// Computes whether a session composer is blocked (unreachable, non-answerable question, or non-question waiting).
pub(crate) fn detail_blocked(detail: &DetailPageState, sess: Option<&UserSessionInfo>) -> Option<String> {
    if !matches!(detail.kind, DetailKind::Session(_)) {
        return None;
    }
    let reach = detail.meta["reach"]
        .as_str()
        .filter(|s| !s.is_empty())
        .or_else(|| sess.and_then(|s| s.reach.as_deref()).filter(|s| !s.is_empty()));
    let via = detail.meta["via"].as_str().or_else(|| sess.and_then(|s| s.via.as_deref()));
    let has_ask = detail.ask.is_some();
    let ask_answerable = detail.ask.as_ref().is_some_and(|a| a["answerable"].as_bool().unwrap_or(false));

    if let Some(r) = reach
        && (!matches!(via, Some("seimei" | "job")) || has_ask)
    {
        return Some(r.to_string());
    }
    if has_ask && !ask_answerable {
        return Some("Answer this question on the server.".into());
    }
    let status = detail.meta["status"]
        .as_str()
        .or_else(|| detail.meta["state"].as_str())
        .or_else(|| sess.map(|s| s.state.as_str()))
        .unwrap_or("");
    let is_question =
        detail.meta["question"].as_bool().unwrap_or(false) || sess.is_some_and(|s| s.question || s.ask.is_some());
    if status.starts_with("waiting") && !is_question && !has_ask {
        let wt = detail.meta["waiting_text"]
            .as_str()
            .or_else(|| sess.and_then(|s| s.waiting_text.as_deref()))
            .filter(|s| !s.is_empty())
            .unwrap_or("Waiting on the server.");
        return Some(wt.to_string());
    }
    None
}

fn make_pending_user_event(
    cid: &str,
    text: &str,
    attachments: &[PendingAttachment],
    quote: Option<&QuoteReply>,
) -> EventRecord {
    let files: Vec<Value> =
        attachments.iter().filter_map(|a| a.upload_id.as_ref().map(|id| json!({ "id": id, "name": a.name }))).collect();
    let img_names: Vec<String> = attachments.iter().filter(|a| a.image_b64.is_some()).map(|a| a.name.clone()).collect();
    let raw_atts: Vec<Value> = attachments
        .iter()
        .map(|a| json!({ "name": a.name, "upload_id": a.upload_id, "image_b64": a.image_b64 }))
        .collect();
    let mut obj = json!({
        "id": format!("pending:{cid}"),
        "type": "user",
        "t": now_secs(),
        "text": text,
        "cid": cid,
        "__pending": true,
        "__attachments": raw_atts,
    });
    if !files.is_empty() {
        obj["files"] = Value::Array(files);
    }
    if !img_names.is_empty() {
        obj["__pending_images"] = json!(img_names);
    }
    if let Some(q) = quote {
        obj["quote"] = json!(q.preview);
        obj["__reply_id"] = json!(q.event_id);
        obj["__reply_lane"] = json!(q.lane);
    }
    EventRecord::from_value(obj).expect("pending event builds")
}

/// Returns true when an event in `DetailPageState.events` is a local optimistic pending bubble.
pub(crate) fn is_pending_detail_event(ev: &EventRecord) -> bool {
    ev.extra.get("__pending").and_then(Value::as_bool).unwrap_or(false)
}

fn merge_session_events(existing: &mut Vec<EventRecord>, incoming: Vec<EventRecord>, reset: bool) -> bool {
    if reset {
        *existing = incoming;
        return true;
    }
    if incoming.is_empty() {
        return false;
    }
    let mut index: HashMap<String, usize> = HashMap::with_capacity(existing.len());
    for (i, e) in existing.iter().enumerate() {
        let k = e.id_key();
        if !k.is_empty() {
            index.insert(k, i);
        }
    }
    for ev in incoming {
        let key = ev.id_key();
        if !key.is_empty()
            && let Some(&idx) = index.get(&key)
        {
            existing[idx] = ev;
            continue;
        }
        let idx = existing.len();
        if !key.is_empty() {
            index.insert(key, idx);
        }
        existing.push(ev);
    }
    true
}

/// Merges one or more worker/thread events into `existing`, keeping numeric IDs sorted,
/// updating in-place on matching ID or `replaces`, and dropping resolved pending bubbles.
fn merge_worker_thread_events(existing: &mut Vec<EventRecord>, incoming: Vec<EventRecord>) -> bool {
    if incoming.is_empty() {
        return false;
    }
    let mut by_id: HashMap<u64, usize> = HashMap::with_capacity(existing.len());
    let mut max_id = 0u64;
    let mut has_pending = false;
    for (i, e) in existing.iter().enumerate() {
        if is_pending_detail_event(e) {
            has_pending = true;
        } else if e.id > 0 {
            by_id.insert(e.id, i);
            if e.id > max_id {
                max_id = e.id;
            }
        }
    }
    let mut changed = false;
    let mut needs_sort = has_pending;
    for ev in incoming {
        // Remove matching optimistic pending bubble when server echoes user event.
        // Skip worker-originated user events: they echo a worker's message, not the user's pending bubble.
        let from_worker = ev.extra.get("from_worker").and_then(|v| v.as_str()).is_some();
        if ev.kind == "user" && !from_worker && has_pending {
            let cid = ev.cid.as_deref();
            let txt = ev.text.as_deref().unwrap_or("").trim();
            if let Some(pos) = existing.iter().position(|e| {
                if !is_pending_detail_event(e) {
                    return false;
                }
                if cid.is_some() && e.cid.as_deref() == cid {
                    return true;
                }
                !txt.is_empty() && e.text.as_deref().unwrap_or("").trim() == txt
            }) {
                existing.remove(pos);
                by_id.clear();
                for (i, e) in existing.iter().enumerate() {
                    if !is_pending_detail_event(e) && e.id > 0 {
                        by_id.insert(e.id, i);
                    }
                }
                has_pending = existing.iter().any(is_pending_detail_event);
            }
        }
        if let Some(rep) = ev.replaces
            && let Some(&idx) = by_id.get(&rep)
        {
            let new_id = ev.id;
            existing[idx] = ev;
            if new_id > 0 && new_id != rep {
                by_id.remove(&rep);
                by_id.insert(new_id, idx);
                needs_sort = true;
            }
            changed = true;
            continue;
        }
        if ev.id > 0
            && let Some(&idx) = by_id.get(&ev.id)
        {
            existing[idx] = ev;
            changed = true;
            continue;
        }
        if ev.id > 0 {
            if ev.id < max_id {
                needs_sort = true;
            } else {
                max_id = ev.id;
            }
            by_id.insert(ev.id, existing.len());
        } else {
            needs_sort = true;
        }
        existing.push(ev);
        changed = true;
    }
    if needs_sort {
        // Keep server-assigned numeric IDs ordered while keeping local pending bubbles at the end.
        existing.sort_by_key(|e| {
            if is_pending_detail_event(e) {
                (1u8, u64::MAX)
            } else if e.id > 0 {
                (0u8, e.id)
            } else {
                (0u8, u64::MAX - 1)
            }
        });
    }
    changed
}

/// Merges one worker/thread history page. On `reset` the cursor was stale and the server
/// returned only the tail page: the buffered copy is too old to extend, so drop it, keep
/// local pending bubbles, and merge the page so echoes still clear them.
fn merge_worker_thread_page(existing: &mut Vec<EventRecord>, incoming: Vec<EventRecord>, reset: bool) -> bool {
    if !reset {
        return merge_worker_thread_events(existing, incoming);
    }
    existing.retain(is_pending_detail_event);
    merge_worker_thread_events(existing, incoming);
    true
}

fn prepend_earlier_events(existing: &mut Vec<EventRecord>, older: Vec<EventRecord>) -> usize {
    if older.is_empty() {
        return 0;
    }
    let have: HashSet<u64> = existing.iter().filter(|e| e.id > 0).map(|e| e.id).collect();
    let mut added: Vec<EventRecord> = older.into_iter().filter(|e| e.id == 0 || !have.contains(&e.id)).collect();
    let count = added.len();
    if count == 0 {
        return 0;
    }
    added.append(existing);
    *existing = added;
    existing.sort_by_key(|e| if is_pending_detail_event(e) { (1u8, u64::MAX) } else { (0u8, e.id) });
    count
}

fn draft_thread_payload(text: &str, files: &[String], images: &[Value], quote: Option<&QuoteReply>) -> Value {
    let mut body = json!({ "text": text });
    if !files.is_empty() {
        body["files"] = json!(files);
    }
    if !images.is_empty() {
        body["images"] = json!(images);
    }
    if let Some(q) = quote
        && q.event_id > 0
    {
        body["quote"] = json!(q.event_id);
    }
    body
}

fn first_numeric_event_id(events: &[EventRecord]) -> u64 {
    events.iter().filter(|e| !is_pending_detail_event(e) && e.id > 0).map(|e| e.id).min().unwrap_or(0)
}

fn last_numeric_event_id(events: &[EventRecord]) -> u64 {
    events.iter().filter(|e| !is_pending_detail_event(e) && e.id > 0).map(|e| e.id).max().unwrap_or(0)
}

impl SeimeiApp {
    /// Splits SSE/history live open threads (`list`) from `/api/threads` full history (`threads`) without clobbering either.
    pub fn apply_threads_value(&mut self, v: &Value) {
        if let Some(items) = v.get("list").and_then(Value::as_array) {
            self.state.threads =
                items.iter().filter_map(|x| serde_json::from_value::<ThreadInfo>(x.clone()).ok()).collect();
            if let Some(n) = v.get("archived").and_then(Value::as_u64) {
                self.state.threads_archived_count = n as usize;
            }
        }
        if let Some(items) = v.get("threads").and_then(Value::as_array) {
            self.state.threads_all =
                items.iter().filter_map(|x| serde_json::from_value::<ThreadInfo>(x.clone()).ok()).collect();
            if let Some(cwd) = v.get("cwd").and_then(Value::as_str).filter(|s| !s.is_empty()) {
                self.state.threads_last_cwd = Some(cwd.to_string());
            }
            if let Some(n) = v.get("archived").and_then(Value::as_u64) {
                self.state.threads_archived_count = n as usize;
            } else {
                self.state.threads_archived_count = self.state.threads_all.iter().filter(|t| t.archived).count();
            }
        }
    }

    fn save_current_detail_draft(&mut self, cx: &Context<Self>) {
        let Some(kind) = self.state.detail.as_ref().map(|d| &d.kind) else { return };
        let key = detail_storage_key(kind);
        let text = self.detail_composer_input.read(cx).value().to_string();
        if text.trim().is_empty() {
            self.state.detail_drafts.remove(&key);
        } else {
            self.state.detail_drafts.insert(key, text);
        }
    }

    fn restore_detail_draft(&mut self, kind: &DetailKind, cx: &mut Context<Self>) {
        let key = detail_storage_key(kind);
        let saved = self.state.detail_drafts.get(&key).cloned().unwrap_or_default();
        self.detail_composer_input.update(cx, |i, cx| i.set_value(saved, cx));
    }

    fn sync_open_detail_placeholder(&mut self, cx: &mut Context<Self>) {
        let Some(detail) = &self.state.detail else { return };
        let name = detail.meta["name"].as_str().unwrap_or("");
        let ph = detail_composer_placeholder(detail, name);
        self.detail_composer_input.update(cx, |i, cx| i.set_placeholder(ph, cx));
    }

    fn write_open_detail_cache(&self) {
        let Some(detail) = &self.state.detail else { return };
        if matches!(detail.kind, DetailKind::DraftThread { .. }) {
            return;
        }
        let key = detail_storage_key(&detail.kind);
        let events: Vec<EventRecord> = detail.events.iter().filter(|e| !is_pending_detail_event(e)).cloned().collect();
        let meta = detail.meta.clone();
        let dir = self.data_dir.clone();
        self.runtime.spawn(async move {
            cache::write_cached_page_async(dir, key, meta, events).await;
        });
    }

    /// Evaluates whether `#spage` scroll handle is near the bottom and updates `detail.pinned`.
    pub(crate) fn is_detail_near_bottom(&self) -> bool {
        if crate::smooth_scroll::is_animating_to_bottom(crate::smooth_scroll::DETAIL) {
            return true;
        }
        let max_h: f32 = self.detail_scroll.max_offset().y.into();
        let off_y: f32 = self.detail_scroll.offset().y.into();
        let dist = (max_h + off_y).max(0.0);
        dist <= 120.0
    }

    /// Computes whether a session composer is blocked
    pub(crate) fn detail_blocked(detail: &DetailPageState, sess: Option<&UserSessionInfo>) -> Option<String> {
        detail_blocked(detail, sess)
    }

    /// Returns true when an event in `DetailPageState.events` is a local optimistic pending bubble.
    pub(crate) fn is_pending_detail_event(ev: &EventRecord) -> bool {
        is_pending_detail_event(ev)
    }

    pub fn jump_detail_to_latest(&mut self, cx: &mut Context<Self>) {
        if let Some(d) = &mut self.state.detail {
            d.pinned = true;
            d.missed = 0;
        }
        crate::smooth_scroll::animate_to_bottom(crate::smooth_scroll::DETAIL, &self.detail_scroll);
        cx.notify();
    }

    /// Closes `#spage`, persists its draft, cancels session polling, and invalidates in-flight loads.
    pub(crate) fn close_detail(&mut self, cx: &mut Context<Self>) {
        crate::smooth_scroll::cancel(crate::smooth_scroll::DETAIL);
        crate::smooth_scroll::cancel(crate::smooth_scroll::DIFF);
        self.save_current_detail_draft(cx);
        self.session_poll_task = None;
        self.thread_seen_task = None;
        self.state.detail_open_gen = self.state.detail_open_gen.wrapping_add(1);
        self.state.detail = None;
        self.update_presence(None);
        cx.notify();
    }

    /// Wakes the managed session poll loop when an SSE `SessionEvent` matches the open session.
    pub(crate) fn on_session_event(&mut self, v: &Value, cx: &mut Context<Self>) {
        let Some(DetailPageState { kind: DetailKind::Session(pid), .. }) = &self.state.detail else {
            return;
        };
        let pid = *pid;
        let event_pid = v["pid"].as_u64().or_else(|| v["pid"].as_str().and_then(|s| s.parse::<u64>().ok()));
        if event_pid.is_none_or(|p| p == pid) {
            self.start_session_poll_loop(pid, false, cx);
        }
    }

    /// Handles live SSE `WorkerEvent` for open worker/thread detail with ID-gap backfill, sort, and scroll pinning.
    pub(crate) fn on_worker_event(&mut self, v: &Value, cx: &mut Context<Self>) {
        let target = v["worker"].as_str().or_else(|| v["id"].as_str()).unwrap_or("");
        let raw_ev = v.get("ev").or_else(|| v.get("event"));
        let Some(ev_rec) = raw_ev.and_then(|e| EventRecord::from_value(e.clone())) else {
            return;
        };
        self.record_approval_outcomes(std::slice::from_ref(&ev_rec));

        let pinned_now = self.is_detail_near_bottom();
        let mut prefetch = Vec::new();
        let mut seen_thread: Option<(String, u64)> = None;
        let mut backfill: Option<(DetailKind, u64)> = None;
        let mut should_scroll = false;

        if let Some(detail) = &mut self.state.detail {
            let matches = match &detail.kind {
                DetailKind::Worker(id) | DetailKind::Thread(id) => id == target,
                _ => false,
            };
            if matches {
                detail.pinned = pinned_now;
                let prev_last = last_numeric_event_id(&detail.events);
                let has_gap = ev_rec.id > 0 && prev_last > 0 && ev_rec.id > prev_last + 1;
                if matches!(ev_rec.kind.as_str(), "assistant" | "tool" | "update" | "system" | "approval") {
                    detail.live.clear();
                }
                prefetch.extend(collect_event_images(std::slice::from_ref(&ev_rec)));
                if let DetailKind::Thread(tid) = &detail.kind
                    && ev_rec.id > 0
                {
                    seen_thread = Some((tid.clone(), ev_rec.id));
                }
                let kind_clone = detail.kind.clone();
                if merge_worker_thread_events(&mut detail.events, vec![ev_rec]) {
                    if detail.pinned {
                        detail.missed = 0;
                        should_scroll = true;
                    } else {
                        detail.missed = detail.missed.saturating_add(1);
                    }
                    if has_gap {
                        backfill = Some((kind_clone, prev_last));
                    }
                }
            }
        }
        if should_scroll {
            self.detail_scroll.scroll_to_bottom();
        }
        if !prefetch.is_empty() {
            self.prefetch_media(prefetch, cx);
        }
        if let Some((tid, last)) = seen_thread {
            self.schedule_thread_seen(tid, last, cx);
        }
        if let Some((kind, after)) = backfill {
            self.fetch_detail_after(kind, after, cx);
        }
        self.write_open_detail_cache();
    }

    /// Handles live SSE `WorkerDelta` for open worker/thread detail respecting scroll-pin state.
    pub(crate) fn on_worker_delta(&mut self, worker: &str, text: &str, _cx: &mut Context<Self>) {
        if text.is_empty() {
            return;
        }
        let pinned_now = self.is_detail_near_bottom();
        let mut should_scroll = false;
        if let Some(detail) = &mut self.state.detail
            && matches!(&detail.kind, DetailKind::Worker(id) | DetailKind::Thread(id) if id == worker)
        {
            detail.pinned = pinned_now;
            detail.live.push_str(text);
            should_scroll = detail.pinned;
        }
        if should_scroll {
            self.detail_scroll.scroll_to_bottom();
        }
    }

    /// Handles remote archive or deletion when an open thread disappears from the SSE live `threads` list.
    pub(crate) fn on_threads_sse_updated(&mut self, cx: &mut Context<Self>) {
        if self.state.tab == Tab::Threads {
            self.refresh_threads(cx);
        }
        let open_tid = match self.state.detail.as_ref().map(|d| &d.kind) {
            Some(DetailKind::Thread(id)) => id.clone(),
            _ => return,
        };
        if self.state.threads.iter().any(|t| t.id == open_tid) {
            return;
        }
        // Thread disappeared from open SSE list: check server to distinguish remote archive vs delete.
        let Some(c) = self.client.clone() else { return };
        let open_gen = self.state.detail_open_gen;
        let tid = open_tid.clone();
        let rx = self.runtime.dispatch(async move {
            match c.thread_history(&tid, None, None).await {
                Ok(v) => Ok(Some(v)),
                Err(ApiError::NotFound) => Ok(None),
                Err(e) => Err(e.to_string()),
            }
        });
        self.spawn_bg(rx, cx, move |app, res, cx| {
            if app.state.detail_open_gen != open_gen {
                return;
            }
            match res {
                Ok(Some(v)) => {
                    if let Some(detail) = &mut app.state.detail
                        && matches!(&detail.kind, DetailKind::Thread(id) if id == &open_tid)
                    {
                        merge_json_object(&mut detail.meta, v["thread"].clone());
                        cx.notify();
                    }
                }
                Ok(None) => {
                    app.close_detail(cx);
                    app.show_snack("Thread was deleted.".into(), None, cx);
                }
                Err(_) => {}
            }
        });
    }

    /// Incrementally refreshes the open detail page on SSE reconnect (`?after=` for worker/thread, poll for session).
    pub(crate) fn refresh_open_detail_incremental(&mut self, cx: &mut Context<Self>) {
        let Some((kind, last_id)) =
            self.state.detail.as_ref().map(|d| (d.kind.clone(), last_numeric_event_id(&d.events)))
        else {
            return;
        };
        match kind {
            DetailKind::Worker(_) | DetailKind::Thread(_) => {
                if last_id > 0 {
                    self.fetch_detail_after(kind, last_id, cx);
                } else {
                    self.retry_detail_load(cx);
                }
            }
            DetailKind::Session(pid) => self.start_session_poll_loop(pid, false, cx),
            DetailKind::DraftThread { .. } => {}
        }
    }

    fn fetch_detail_after(&mut self, kind: DetailKind, after: u64, cx: &mut Context<Self>) {
        let Some(c) = self.client.clone() else { return };
        let open_gen = self.state.detail_open_gen;
        let kind_req = kind.clone();
        let rx = self.runtime.dispatch(async move {
            match kind_req {
                DetailKind::Worker(id) => c.worker_history(&id, None, Some(after)).await.map_err(|e| e.to_string()),
                DetailKind::Thread(id) => c.thread_history(&id, None, Some(after)).await.map_err(|e| e.to_string()),
                _ => Ok(Value::Null),
            }
        });
        self.spawn_bg(rx, cx, move |app, res, cx| {
            if app.state.detail_open_gen != open_gen {
                return;
            }
            let Ok(v) = res else { return };
            let events: Vec<EventRecord> = v["events"]
                .as_array()
                .map(|a| a.iter().filter_map(|x| EventRecord::from_value(x.clone())).collect())
                .unwrap_or_default();
            app.record_approval_outcomes(&events);
            let imgs = collect_event_images(&events);
            let pinned_now = app.is_detail_near_bottom();
            let mut should_scroll = false;
            if let Some(detail) = &mut app.state.detail
                && detail.kind == kind
            {
                let meta_key = if matches!(kind, DetailKind::Worker(_)) { "worker" } else { "thread" };
                if v[meta_key].is_object() {
                    merge_json_object(&mut detail.meta, v[meta_key].clone());
                }
                let added = events.len();
                let reset = v["reset"].as_bool().unwrap_or(false);
                if merge_worker_thread_page(&mut detail.events, events, reset) {
                    detail.pinned = reset || pinned_now;
                    if detail.pinned {
                        detail.missed = 0;
                        should_scroll = true;
                    } else {
                        detail.missed = detail.missed.saturating_add(added);
                    }
                    if reset {
                        detail.has_more = first_numeric_event_id(&detail.events) > 1;
                    }
                }
            }
            if should_scroll {
                app.detail_scroll.scroll_to_bottom();
            }
            if !imgs.is_empty() {
                app.prefetch_media(imgs, cx);
            }
            app.write_open_detail_cache();
            cx.notify();
        });
    }

    /// Loads older worker or thread history (`?before=first_id`) preserving scroll position.
    pub fn load_earlier_detail(&mut self, cx: &mut Context<Self>) {
        let Some((kind, first_id)) = self.state.detail.as_mut().and_then(|d| {
            if d.loading_earlier || !d.has_more {
                return None;
            }
            let fid = first_numeric_event_id(&d.events);
            if fid <= 1 {
                d.has_more = false;
                return None;
            }
            d.loading_earlier = true;
            Some((d.kind.clone(), fid))
        }) else {
            return;
        };
        let Some(c) = self.client.clone() else { return };
        let open_gen = self.state.detail_open_gen;
        let prev_max_h: f32 = self.detail_scroll.max_offset().y.into();
        let prev_off_y: f32 = self.detail_scroll.offset().y.into();
        let kind_req = kind.clone();
        cx.notify();

        let rx = self.runtime.dispatch(async move {
            match kind_req {
                DetailKind::Worker(id) => c.worker_history(&id, Some(first_id), None).await.map_err(|e| e.to_string()),
                DetailKind::Thread(id) => c.thread_history(&id, Some(first_id), None).await.map_err(|e| e.to_string()),
                _ => Ok(Value::Null),
            }
        });
        self.spawn_bg(rx, cx, move |app, res, cx| {
            if app.state.detail_open_gen != open_gen {
                return;
            }
            match res {
                Ok(v) => {
                    let older: Vec<EventRecord> = v["events"]
                        .as_array()
                        .map(|a| a.iter().filter_map(|x| EventRecord::from_value(x.clone())).collect())
                        .unwrap_or_default();
                    app.record_approval_outcomes(&older);
                    let imgs = collect_event_images(&older);
                    if let Some(detail) = &mut app.state.detail
                        && detail.kind == kind
                    {
                        detail.loading_earlier = false;
                        let added = prepend_earlier_events(&mut detail.events, older);
                        let new_first = first_numeric_event_id(&detail.events);
                        detail.has_more = added > 0 && new_first > 1;
                    }
                    if !imgs.is_empty() {
                        app.prefetch_media(imgs, cx);
                    }
                    // Restore relative scroll position after layout grows above the viewport.
                    let scroll = app.detail_scroll.clone();
                    cx.spawn(async move |weak, cx| {
                        cx.background_executor().timer(Duration::from_millis(16)).await;
                        let _ = weak.update(cx, |_, cx| {
                            let new_max_h: f32 = scroll.max_offset().y.into();
                            let delta = (new_max_h - prev_max_h).max(0.0);
                            if delta > 0.0 {
                                crate::smooth_scroll::cancel(crate::smooth_scroll::DETAIL);
                                scroll.set_offset(gpui::point(gpui::px(0.0), gpui::px(prev_off_y - delta)));
                            }
                            cx.notify();
                        });
                    })
                    .detach();
                    cx.notify();
                }
                Err(e) => {
                    if let Some(detail) = &mut app.state.detail
                        && detail.kind == kind
                    {
                        detail.loading_earlier = false;
                    }
                    app.show_snack(e, None, cx);
                }
            }
        });
    }

    /// Debounced 800ms `thread_seen` sync gated on window focus, with immediate optimistic unread clear.
    pub(crate) fn schedule_thread_seen(&mut self, tid: String, last_ev: u64, cx: &mut Context<Self>) {
        if last_ev == 0 {
            return;
        }
        for th in self.state.threads.iter_mut().chain(self.state.threads_all.iter_mut()) {
            if th.id == tid {
                th.unread = 0;
            }
        }
        let open_gen = self.state.detail_open_gen;
        self.thread_seen_task = Some(cx.spawn(async move |weak, cx| {
            cx.background_executor().timer(Duration::from_millis(THREAD_SEEN_DEBOUNCE_MS)).await;
            let _ = weak.update(cx, |app, _| {
                if app.state.detail_open_gen != open_gen || !app.host.current_presence().focused {
                    return;
                }
                let still_open =
                    app.state.detail.as_ref().is_some_and(|d| matches!(&d.kind, DetailKind::Thread(id) if id == &tid));
                if !still_open {
                    return;
                }
                if let Some(c) = app.client.clone() {
                    let tid_send = tid.clone();
                    drop(
                        app.runtime.dispatch(async move {
                            c.thread_seen(&tid_send, last_ev).await.map_err(|e| e.to_string())
                        }),
                    );
                }
            });
        }));
    }

    /// Handles snackbar action clicks registered by detail actions (Undo archive, Open summoned shikigami, Show chat).
    pub(crate) fn handle_detail_snack_action(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(action) = take_pending_snack_action() else {
            return false;
        };
        self.state.snack = None;
        match action {
            DetailSnackAction::UndoArchive { kind, title, restore_archived } => {
                self.archive_target(kind, title, restore_archived, false, cx);
            }
            DetailSnackAction::OpenWorker(id) => {
                self.open_worker_detail(id, cx);
            }
            DetailSnackAction::ShowChat => {
                self.show_home_chat(cx);
            }
        }
        true
    }

    /// Navigates back to main Chat (used by snackbar "Show" action after posting a thread summary).
    pub(crate) fn show_home_chat(&mut self, cx: &mut Context<Self>) {
        self.save_current_detail_draft(cx);
        self.session_poll_task = None;
        self.thread_seen_task = None;
        self.state.detail_open_gen = self.state.detail_open_gen.wrapping_add(1);
        self.state.detail = None;
        self.state.sheet = None;
        self.state.lane = ChatLane::Chat;
        self.navigate_tab(Tab::Chat, cx);
    }

    /// Handles `#spage` slash command keyboard navigation (`Up`/`Down`/`Tab`/`Enter`/`Escape`).
    pub(crate) fn handle_detail_slash_key(
        &mut self,
        ev: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let is_thread = matches!(self.state.detail.as_ref().map(|d| &d.kind), Some(DetailKind::Thread(_)));
        if !is_thread {
            return false;
        }
        if self.state.detail.as_ref().is_some_and(|d| d.detail_slash_dismissed) {
            return false;
        }
        let typed = self.detail_composer_input.read(cx).value().to_string();
        let Some(prefix) = typed.strip_prefix('/') else {
            return false;
        };
        if prefix.chars().any(char::is_whitespace) {
            return false;
        }
        let p = prefix.to_ascii_lowercase();
        let matches: Vec<_> =
            self.state.commands.iter().filter(|c| c.name.to_ascii_lowercase().starts_with(&p)).cloned().collect();
        if matches.is_empty() {
            return false;
        }
        let m = ev.keystroke.modifiers;
        if m.control || m.alt || m.platform {
            return false;
        }
        let len = matches.len();
        let cur = self.state.detail.as_ref().map(|d| d.detail_slash_active.min(len - 1)).unwrap_or(0);
        match ev.keystroke.key.as_str() {
            "down" => {
                if let Some(d) = &mut self.state.detail {
                    d.detail_slash_active = (cur + 1) % len;
                }
                cx.notify();
                true
            }
            "up" => {
                if let Some(d) = &mut self.state.detail {
                    d.detail_slash_active = if cur == 0 { len - 1 } else { cur - 1 };
                }
                cx.notify();
                true
            }
            "escape" => {
                if let Some(d) = &mut self.state.detail {
                    d.detail_slash_dismissed = true;
                }
                cx.notify();
                true
            }
            "tab" => {
                let cmd = &matches[cur];
                let fill = format!("/{} ", cmd.name);
                self.detail_composer_input.update(cx, |i, cx| i.set_value(fill, cx));
                cx.notify();
                true
            }
            "enter" if !m.shift => {
                let cmd = matches[cur].clone();
                let has_args = !cmd.args.is_empty();
                let fill = if has_args { format!("/{} ", cmd.name) } else { format!("/{}", cmd.name) };
                self.detail_composer_input.update(cx, |i, cx| i.set_value(fill, cx));
                if !has_args {
                    self.send_detail_message(window, cx);
                }
                cx.notify();
                true
            }
            _ => false,
        }
    }

    pub fn open_priority_first_agent(&mut self, cx: &mut Context<Self>) {
        let src = if !self.state.workers.is_empty() { &self.state.workers } else { &self.state.workers_all };
        let mut candidates: Vec<(u8, f64, String)> = src
            .iter()
            .filter(|w| !w.archived && w.state != "released")
            .map(|w| {
                let rank = match w.state.as_str() {
                    "asking" => 0,
                    "running" | "starting" => 1,
                    _ => 2,
                };
                let ts = if w.updated > 0.0 { w.updated } else { w.created };
                (rank, ts, w.id.clone())
            })
            .collect();
        candidates.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| b.1.total_cmp(&a.1)));
        if let Some((_, _, id)) = candidates.first() {
            self.open_worker_detail(id.clone(), cx);
        }
    }

    pub fn refresh_threads(&mut self, cx: &mut Context<Self>) {
        let Some(c) = self.client.clone() else { return };
        let rx = self.runtime.dispatch(async move { c.threads().await.map_err(|e| e.to_string()) });
        self.spawn_bg(rx, cx, move |app, res, cx| {
            if let Ok(v) = res {
                app.apply_threads_value(&v);
                cx.notify();
            }
        });
    }

    pub fn refresh_workers(&mut self, cx: &mut Context<Self>) {
        let Some(c) = self.client.clone() else { return };
        let rx = self.runtime.dispatch(async move { c.workers().await.map_err(|e| e.to_string()) });
        self.spawn_bg(rx, cx, move |app, res, cx| {
            if let Ok(w) = res {
                app.state.workers_all = w;
                cx.notify();
            }
        });
    }

    /// Opens a worker, thread, or session detail page and flashes a specific event key (e.g. from Search).
    pub fn open_detail_at_event(&mut self, kind: DetailKind, event_key: String, cx: &mut Context<Self>) {
        match kind {
            DetailKind::Worker(id) => self.open_worker_detail(id, cx),
            DetailKind::Session(pid) => self.open_session_detail(pid, cx),
            DetailKind::Thread(id) => self.open_thread_detail(id, cx),
            DetailKind::DraftThread { quote } => self.open_draft_thread(quote, cx),
        }
        if !event_key.is_empty()
            && let Some(d) = &mut self.state.detail
        {
            d.flash_key = Some(event_key.clone());
            let open_gen = self.state.detail_open_gen;
            cx.spawn(async move |weak, cx| {
                cx.background_executor().timer(Duration::from_millis(FLASH_CLEAR_MS)).await;
                let _ = weak.update(cx, |app, cx| {
                    if app.state.detail_open_gen == open_gen
                        && let Some(d) = &mut app.state.detail
                        && d.flash_key.as_deref() == Some(event_key.as_str())
                    {
                        d.flash_key = None;
                        cx.notify();
                    }
                });
            })
            .detach();
        }
    }

    pub fn open_worker_detail(&mut self, id: String, cx: &mut Context<Self>) {
        self.save_current_detail_draft(cx);
        self.session_poll_task = None;
        self.thread_seen_task = None;
        self.state.detail_open_gen = self.state.detail_open_gen.wrapping_add(1);
        let open_gen = self.state.detail_open_gen;
        self.state.drawer_open = false;
        self.state.agent_row_menu = None;

        let mut seed_meta = self
            .state
            .workers
            .iter()
            .chain(self.state.workers_all.iter())
            .find(|w| w.id == id)
            .and_then(|w| serde_json::to_value(w).ok())
            .unwrap_or(Value::Null);

        let kind = DetailKind::Worker(id.clone());
        let cache_key = detail_storage_key(&kind);
        let cached = cache::read_cached_page(&self.data_dir, &cache_key);
        let mut detail = DetailPageState::new(kind.clone(), cached.is_none(), seed_meta.clone());
        let mut after_cursor: Option<u64> = None;
        if let Some(cp) = cached {
            if cp.meta.is_object() {
                merge_json_object(&mut seed_meta, cp.meta);
                detail.meta = seed_meta;
            }
            let last_cached = last_numeric_event_id(&cp.events);
            if last_cached > 0 {
                after_cursor = Some(last_cached);
            }
            detail.has_more = first_numeric_event_id(&cp.events) > 1;
            detail.events = cp.events;
        }
        self.state.detail = Some(detail);
        self.restore_detail_draft(&kind, cx);
        self.sync_open_detail_placeholder(cx);
        self.update_presence(None);

        let Some(c) = self.client.clone() else {
            if let Some(detail) = &mut self.state.detail {
                detail.loading = false;
                detail.error = Some("Not connected to server.".into());
            }
            cx.notify();
            return;
        };
        let wid = id.clone();
        let rx = self
            .runtime
            .dispatch(async move { c.worker_history(&wid, None, after_cursor).await.map_err(|e| e.to_string()) });
        self.spawn_bg(rx, cx, move |app, res, cx| {
            if app.state.detail_open_gen != open_gen {
                return;
            }
            let matches_open = app
                .state
                .detail
                .as_ref()
                .is_some_and(|d| matches!(&d.kind, DetailKind::Worker(open_id) if open_id == &id));
            if !matches_open {
                return;
            }
            match res {
                Ok(v) => {
                    let events: Vec<EventRecord> = v["events"]
                        .as_array()
                        .map(|a| a.iter().filter_map(|x| EventRecord::from_value(x.clone())).collect())
                        .unwrap_or_default();
                    app.record_approval_outcomes(&events);
                    let imgs = collect_event_images(&events);
                    if let Some(detail) = &mut app.state.detail {
                        detail.loading = false;
                        detail.error = None;
                        merge_json_object(&mut detail.meta, v["worker"].clone());
                        if after_cursor.is_some() {
                            let reset = v["reset"].as_bool().unwrap_or(false);
                            merge_worker_thread_page(&mut detail.events, events, reset);
                        } else {
                            detail.events = events;
                        }
                        detail.has_more = first_numeric_event_id(&detail.events) > 1;
                    }
                    app.sync_open_detail_placeholder(cx);
                    app.write_open_detail_cache();
                    app.prefetch_media(imgs, cx);
                    app.detail_scroll.scroll_to_bottom();
                    cx.notify();
                }
                Err(e) => {
                    if let Some(detail) = &mut app.state.detail {
                        detail.loading = false;
                        if detail.events.is_empty() {
                            detail.error = Some(e);
                        }
                    }
                    cx.notify();
                }
            }
        });
        cx.notify();
    }

    pub fn open_session_detail(&mut self, pid: u64, cx: &mut Context<Self>) {
        self.save_current_detail_draft(cx);
        self.session_poll_task = None;
        self.thread_seen_task = None;
        self.state.detail_open_gen = self.state.detail_open_gen.wrapping_add(1);
        self.state.drawer_open = false;
        self.state.agent_row_menu = None;

        let live_sess = self.state.sessions.iter().find(|s| s.pid == pid);
        let seed_meta = live_sess.and_then(|s| serde_json::to_value(s).ok()).unwrap_or(Value::Null);
        let seed_diff = live_sess.and_then(|s| s.diff.clone()).filter(|d| d.is_object());
        let seed_sid = live_sess.and_then(|s| s.session_id.clone());
        let seed_active = live_sess.and_then(|s| s.active);

        if let (Some(sid), Some(act)) = (seed_sid.as_deref(), seed_active)
            && self.prefs.mark_session_seen(sid, act)
        {
            cache::write_prefs(&self.data_dir, &self.prefs);
        }

        let kind = DetailKind::Session(pid);
        let cache_key = detail_storage_key(&kind);
        let cached = cache::read_cached_page(&self.data_dir, &cache_key);
        let mut detail = DetailPageState::new(kind.clone(), cached.is_none(), seed_meta);
        detail.diff = seed_diff;
        detail.session_id = seed_sid;
        detail.has_more = false;
        if let Some(cp) = cached {
            detail.events = cp.events;
        }
        self.state.detail = Some(detail);
        self.restore_detail_draft(&kind, cx);
        self.sync_open_detail_placeholder(cx);
        self.update_presence(None);
        self.start_session_poll_loop(pid, false, cx);
        cx.notify();
    }

    /// Runs one single-flight polling loop for the open session `#spage`, replacing any prior poll task.
    fn start_session_poll_loop(&mut self, pid: u64, delay_soon: bool, cx: &mut Context<Self>) {
        self.session_poll_task = None;
        let open_gen = self.state.detail_open_gen;
        let Some(client) = self.client.clone() else {
            if let Some(detail) = &mut self.state.detail
                && detail.kind == DetailKind::Session(pid)
            {
                detail.loading = false;
                detail.error = Some("Not connected to server.".into());
            }
            cx.notify();
            return;
        };
        let runtime = self.runtime.clone();

        self.session_poll_task = Some(cx.spawn(async move |weak, cx| {
            let mut backoff_ms = SESSION_POLL_BACKOFF_MIN_MS;
            if delay_soon {
                cx.background_executor().timer(Duration::from_millis(SESSION_POLL_SOON_MS)).await;
            }
            loop {
                let cursor_info = weak.update(cx, |app, _| {
                    if app.state.detail_open_gen != open_gen {
                        return None;
                    }
                    let d = app.state.detail.as_ref()?;
                    if d.kind != DetailKind::Session(pid) {
                        return None;
                    }
                    Some((d.next_cursor.clone(), d.session_id.clone()))
                });
                let Ok(Some((from_cursor, prev_sid))) = cursor_info else {
                    break;
                };

                let c = client.clone();
                let from_arg = from_cursor.clone();
                let rx = runtime.dispatch(async move {
                    let first = c.session_detail(pid, from_arg.as_deref()).await;
                    let outcome = match first {
                        Err(ApiError::NotFound) => SessionPollOutcome::NotFound,
                        Err(e) => SessionPollOutcome::Error(e.to_string()),
                        Ok(v) => {
                            let new_sid = v["session"]["session_id"].as_str();
                            let new_next = json_cursor_to_string(&v["next"]);
                            let sid_changed = prev_sid
                                .as_deref()
                                .is_some_and(|p| !p.is_empty() && new_sid.is_some_and(|n| !n.is_empty() && n != p));
                            let shrunk = is_cursor_shrunk(from_arg.as_deref(), new_next.as_deref());
                            let already_reset = v["reset"].as_bool().unwrap_or(false);
                            if (sid_changed || shrunk) && !already_reset {
                                match c.session_detail(pid, None).await {
                                    Ok(fresh) => SessionPollOutcome::Data(fresh, true),
                                    Err(ApiError::NotFound) => SessionPollOutcome::NotFound,
                                    Err(e) => SessionPollOutcome::Error(e.to_string()),
                                }
                            } else {
                                SessionPollOutcome::Data(v, false)
                            }
                        }
                    };
                    Ok(outcome)
                });

                let fetched = match await_task(rx).await {
                    Ok(outcome) => outcome,
                    Err(e) => SessionPollOutcome::Error(e),
                };

                let next_step = weak.update(cx, |app, cx| -> ControlFlow<(), u64> {
                    if app.state.detail_open_gen != open_gen {
                        return ControlFlow::Break(());
                    }
                    let pinned_now = app.is_detail_near_bottom();
                    let Some(detail) = &mut app.state.detail else {
                        return ControlFlow::Break(());
                    };
                    if detail.kind != DetailKind::Session(pid) {
                        return ControlFlow::Break(());
                    }
                    match fetched {
                        SessionPollOutcome::NotFound => {
                            detail.loading = false;
                            detail.error = None;
                            detail.ask = None;
                            if !detail.meta.is_object() {
                                detail.meta = json!({});
                            }
                            if let Some(obj) = detail.meta.as_object_mut() {
                                obj.insert("reach".into(), json!("The session has ended"));
                                obj.insert("via".into(), Value::Null);
                                obj.insert("doing".into(), Value::Null);
                                obj.insert("live".into(), Value::Null);
                                obj.insert("status".into(), json!("ended"));
                                obj.insert("state".into(), json!("ended"));
                            }
                            cx.notify();
                            ControlFlow::Break(())
                        }
                        SessionPollOutcome::Error(e) => {
                            detail.loading = false;
                            if detail.events.is_empty() {
                                detail.error = Some(e);
                            }
                            cx.notify();
                            let wait = backoff_ms;
                            backoff_ms = (backoff_ms * 2).min(SESSION_POLL_BACKOFF_MAX_MS);
                            ControlFlow::Continue(wait)
                        }
                        SessionPollOutcome::Data(v, force_reset) => {
                            backoff_ms = SESSION_POLL_BACKOFF_MIN_MS;
                            detail.loading = false;
                            detail.error = None;
                            detail.stop_pending = false;

                            if let Some(next) = json_cursor_to_string(&v["next"]) {
                                detail.next_cursor = Some(next);
                            }
                            let sid_opt =
                                v["session"]["session_id"].as_str().filter(|s| !s.is_empty()).map(String::from);
                            let act_opt = v["session"]["active"].as_f64();
                            if let Some(sid) = &sid_opt {
                                detail.session_id = Some(sid.clone());
                            }
                            if v["session"].is_object() {
                                merge_json_object(&mut detail.meta, v["session"].clone());
                            }
                            if !detail.meta.is_object() {
                                detail.meta = json!({});
                            }
                            if let Some(obj) = detail.meta.as_object_mut() {
                                obj.insert("reach".into(), v["reach"].clone());
                                obj.insert("via".into(), v["via"].clone());
                                obj.insert("doing".into(), v["doing"].clone());
                                obj.insert("live".into(), v["live"].clone());
                            }
                            if v.get("diff").is_some_and(Value::is_object) {
                                detail.diff = Some(v["diff"].clone());
                            }
                            detail.ask = if v["ask"].is_null() { None } else { Some(v["ask"].clone()) };

                            let incoming: Vec<EventRecord> = v["events"]
                                .as_array()
                                .map(|a| a.iter().filter_map(|x| EventRecord::from_value(x.clone())).collect())
                                .unwrap_or_default();
                            let inc_count = incoming.len();
                            let imgs = collect_event_images(&incoming);
                            let is_reset =
                                force_reset || v["reset"].as_bool().unwrap_or(false) || from_cursor.is_none();
                            let updated = merge_session_events(&mut detail.events, incoming, is_reset);

                            detail.pinned = is_reset || pinned_now;
                            let should_scroll = if is_reset {
                                detail.missed = 0;
                                true
                            } else if updated {
                                if detail.pinned {
                                    detail.missed = 0;
                                    true
                                } else {
                                    detail.missed = detail.missed.saturating_add(inc_count);
                                    false
                                }
                            } else {
                                false
                            };

                            let wait = session_poll_interval_ms(&v);
                            if let (Some(sid), Some(act)) = (sid_opt.as_deref(), act_opt)
                                && app.prefs.mark_session_seen(sid, act)
                            {
                                app.runtime.write_prefs(app.data_dir.clone(), app.prefs.clone());
                            }
                            app.sync_open_detail_placeholder(cx);
                            if is_reset || updated {
                                app.write_open_detail_cache();
                            }
                            if !imgs.is_empty() {
                                app.prefetch_media(imgs, cx);
                            }
                            if should_scroll {
                                app.detail_scroll.scroll_to_bottom();
                            }
                            cx.notify();
                            ControlFlow::Continue(wait)
                        }
                    }
                });

                match next_step {
                    Ok(ControlFlow::Continue(wait_ms)) => {
                        cx.background_executor().timer(Duration::from_millis(wait_ms)).await;
                    }
                    _ => break,
                }
            }
        }));
    }

    pub fn open_thread_detail(&mut self, id: String, cx: &mut Context<Self>) {
        self.save_current_detail_draft(cx);
        self.session_poll_task = None;
        self.thread_seen_task = None;
        self.state.detail_open_gen = self.state.detail_open_gen.wrapping_add(1);
        let open_gen = self.state.detail_open_gen;
        self.state.drawer_open = false;
        self.state.agent_row_menu = None;

        // Optimistically clear unread count immediately on open.
        for th in self.state.threads.iter_mut().chain(self.state.threads_all.iter_mut()) {
            if th.id == id {
                th.unread = 0;
            }
        }

        let mut seed_meta = self
            .state
            .threads
            .iter()
            .chain(self.state.threads_all.iter())
            .find(|t| t.id == id)
            .and_then(|t| serde_json::to_value(t).ok())
            .unwrap_or(Value::Null);

        let kind = DetailKind::Thread(id.clone());
        let cache_key = detail_storage_key(&kind);
        let cached = cache::read_cached_page(&self.data_dir, &cache_key);
        let mut detail = DetailPageState::new(kind.clone(), cached.is_none(), seed_meta.clone());
        let mut after_cursor: Option<u64> = None;
        if let Some(cp) = cached {
            if cp.meta.is_object() {
                merge_json_object(&mut seed_meta, cp.meta);
                detail.meta = seed_meta;
            }
            let last_cached = last_numeric_event_id(&cp.events);
            if last_cached > 0 {
                after_cursor = Some(last_cached);
            }
            detail.has_more = first_numeric_event_id(&cp.events) > 1;
            detail.events = cp.events;
        }
        self.state.detail = Some(detail);
        self.restore_detail_draft(&kind, cx);
        self.sync_open_detail_placeholder(cx);
        self.update_presence(None);

        let Some(c) = self.client.clone() else {
            if let Some(detail) = &mut self.state.detail {
                detail.loading = false;
                detail.error = Some("Not connected to server.".into());
            }
            cx.notify();
            return;
        };
        let tid = id.clone();
        let rx = self
            .runtime
            .dispatch(async move { c.thread_history(&tid, None, after_cursor).await.map_err(|e| e.to_string()) });
        self.spawn_bg(rx, cx, move |app, res, cx| {
            if app.state.detail_open_gen != open_gen {
                return;
            }
            let matches_open = app
                .state
                .detail
                .as_ref()
                .is_some_and(|d| matches!(&d.kind, DetailKind::Thread(open_id) if open_id == &id));
            if !matches_open {
                return;
            }
            match res {
                Ok(v) => {
                    let events: Vec<EventRecord> = v["events"]
                        .as_array()
                        .map(|a| a.iter().filter_map(|x| EventRecord::from_value(x.clone())).collect())
                        .unwrap_or_default();
                    app.record_approval_outcomes(&events);
                    let imgs = collect_event_images(&events);
                    let mut last_ev = 0u64;
                    if let Some(detail) = &mut app.state.detail {
                        detail.loading = false;
                        detail.error = None;
                        merge_json_object(&mut detail.meta, v["thread"].clone());
                        if after_cursor.is_some() {
                            let reset = v["reset"].as_bool().unwrap_or(false);
                            merge_worker_thread_page(&mut detail.events, events, reset);
                        } else {
                            detail.events = events;
                        }
                        detail.has_more = first_numeric_event_id(&detail.events) > 1;
                        last_ev = last_numeric_event_id(&detail.events);
                    }
                    if last_ev > 0 {
                        app.schedule_thread_seen(id.clone(), last_ev, cx);
                    }
                    app.sync_open_detail_placeholder(cx);
                    app.write_open_detail_cache();
                    app.prefetch_media(imgs, cx);
                    app.detail_scroll.scroll_to_bottom();
                    cx.notify();
                }
                Err(e) => {
                    if let Some(detail) = &mut app.state.detail {
                        detail.loading = false;
                        if detail.events.is_empty() {
                            detail.error = Some(e);
                        }
                    }
                    cx.notify();
                }
            }
        });
        cx.notify();
    }

    pub fn open_draft_thread(&mut self, quote: Option<QuoteReply>, cx: &mut Context<Self>) {
        self.save_current_detail_draft(cx);
        self.session_poll_task = None;
        self.thread_seen_task = None;
        self.state.detail_open_gen = self.state.detail_open_gen.wrapping_add(1);
        self.state.drawer_open = false;
        self.state.agent_row_menu = None;
        let kind = DetailKind::DraftThread { quote };
        let mut detail = DetailPageState::new(kind.clone(), false, Value::Null);
        detail.has_more = false;
        self.state.detail = Some(detail);
        self.restore_detail_draft(&kind, cx);
        self.sync_open_detail_placeholder(cx);
        self.update_presence(None);
        cx.notify();
    }

    pub fn retry_detail_load(&mut self, cx: &mut Context<Self>) {
        let Some(kind) = self.state.detail.as_ref().map(|d| d.kind.clone()) else { return };
        match kind {
            DetailKind::Worker(id) => self.open_worker_detail(id, cx),
            DetailKind::Session(pid) => self.open_session_detail(pid, cx),
            DetailKind::Thread(id) => self.open_thread_detail(id, cx),
            DetailKind::DraftThread { .. } => {}
        }
    }

    pub fn send_detail_message(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        let text = self.detail_composer_input.read(cx).value().trim().to_string();
        let (kind, atts, quote_opt, ask_tool_id) = match &mut self.state.detail {
            Some(d) => {
                let ask_tool = d
                    .ask
                    .as_ref()
                    .filter(|a| a["answerable"].as_bool().unwrap_or(false))
                    .and_then(|a| a["tool_id"].as_str())
                    .filter(|s| !s.is_empty())
                    .map(String::from);
                let atts: Vec<_> = std::mem::take(&mut d.attachments);
                let q = d.quote.take();
                d.detail_slash_dismissed = false;
                d.detail_slash_active = 0;
                (d.kind.clone(), atts, q, ask_tool)
            }
            None => return,
        };
        if text.is_empty() && atts.is_empty() {
            return;
        }
        let Some(c) = self.client.clone() else { return };

        let mut files = Vec::new();
        let mut images = Vec::new();
        for a in &atts {
            if let Some(b64) = &a.image_b64 {
                images.push(json!({ "data": b64 }));
            } else if let Some(fid) = &a.upload_id {
                files.push(fid.clone());
            }
        }
        let reply_id = quote_opt.as_ref().map(|q| q.event_id);
        let open_gen = self.state.detail_open_gen;
        let draft_key = detail_storage_key(&kind);
        self.state.detail_drafts.remove(&draft_key);
        self.detail_composer_input.update(cx, |i, cx| i.clear(cx));

        match kind {
            DetailKind::Worker(id) => {
                let cid = next_cid();
                if let Some(d) = &mut self.state.detail {
                    d.events.push(make_pending_user_event(&cid, &text, &atts, quote_opt.as_ref()));
                    d.pinned = true;
                    d.missed = 0;
                }
                self.detail_scroll.scroll_to_bottom();
                let fopt = if files.is_empty() { None } else { Some(files) };
                let text_send = text.clone();
                let cid_cb = cid.clone();
                let cid_send = cid.clone();
                let rx = self.runtime.dispatch(async move {
                    c.worker_send(
                        &id,
                        (!text_send.is_empty()).then_some(text_send.as_str()),
                        fopt.as_deref(),
                        Some(&cid_send),
                    )
                    .await
                    .map_err(|e| e.to_string())
                });
                self.spawn_bg(rx, cx, move |app, res, cx| {
                    if let Err(e) = res {
                        app.mark_pending_detail_failed(&cid_cb, e, cx);
                    }
                });
            }
            DetailKind::Session(pid) => {
                let fopt = if files.is_empty() { None } else { Some(files) };
                let restore_text = text.clone();
                let restore_atts = atts;
                if let Some(tool_id) = ask_tool_id {
                    let rx = self.runtime.dispatch(async move {
                        c.answer_session_text(pid, &tool_id, &text, fopt.as_deref()).await.map_err(|e| e.to_string())
                    });
                    self.spawn_bg(rx, cx, move |app, res, cx| match res {
                        Ok(_) => {
                            if app.state.detail.as_ref().is_some_and(|d| d.kind == DetailKind::Session(pid)) {
                                app.start_session_poll_loop(pid, true, cx);
                            }
                        }
                        Err(e) => {
                            app.restore_failed_session_send(pid, restore_text, restore_atts, e, cx);
                        }
                    });
                } else {
                    let rx = self.runtime.dispatch(async move {
                        c.session_send(pid, (!text.is_empty()).then_some(text.as_str()), fopt.as_deref())
                            .await
                            .map_err(|e| e.to_string())
                    });
                    self.spawn_bg(rx, cx, move |app, res, cx| match res {
                        Ok(v) => {
                            if v["via"].as_str() == Some("seimei") {
                                let msg = if v["held"].as_bool().unwrap_or(false) {
                                    v["note"].as_str().unwrap_or("Waiting for confirmation in session.").to_string()
                                } else {
                                    "Queued in inbox".to_string()
                                };
                                app.show_snack(msg, None, cx);
                            }
                            if app.state.detail.as_ref().is_some_and(|d| d.kind == DetailKind::Session(pid)) {
                                app.start_session_poll_loop(pid, true, cx);
                            }
                        }
                        Err(e) => {
                            app.restore_failed_session_send(pid, restore_text, restore_atts, e, cx);
                        }
                    });
                }
            }
            DetailKind::Thread(id) => {
                let cid = next_cid();
                if let Some(d) = &mut self.state.detail {
                    d.events.push(make_pending_user_event(&cid, &text, &atts, quote_opt.as_ref()));
                    d.pinned = true;
                    d.missed = 0;
                }
                self.detail_scroll.scroll_to_bottom();
                let mut body = json!({ "text": text, "cid": cid });
                if !files.is_empty() {
                    body["files"] = json!(files);
                }
                if !images.is_empty() {
                    body["images"] = json!(images);
                }
                if let Some(r) = reply_id {
                    body["reply"] = json!(r);
                }
                let cid_cb = cid.clone();
                let rx =
                    self.runtime.dispatch(async move { c.thread_send(&id, body).await.map_err(|e| e.to_string()) });
                self.spawn_bg(rx, cx, move |app, res, cx| {
                    if let Err(e) = res {
                        app.mark_pending_detail_failed(&cid_cb, e, cx);
                    }
                });
            }
            DetailKind::DraftThread { quote } => {
                // Promote draft thread in place without flashing `loading: true`
                let cid = next_cid();
                if let Some(d) = &mut self.state.detail {
                    d.events.push(make_pending_user_event(&cid, &text, &atts, quote.as_ref()));
                    d.pinned = true;
                }
                let mut body = draft_thread_payload(&text, &files, &images, quote.as_ref());
                body["cid"] = json!(cid);
                let cid_cb = cid.clone();
                let rx = self.runtime.dispatch(async move { c.thread_start(body).await.map_err(|e| e.to_string()) });
                self.spawn_bg(rx, cx, move |app, res, cx| match res {
                    Ok(v) => {
                        if app.state.detail_open_gen != open_gen {
                            return;
                        }
                        if let Some(id) = v["thread"]["id"].as_str().map(String::from) {
                            app.state.detail_drafts.remove("thread:new");
                            if let Some(d) = &mut app.state.detail
                                && matches!(d.kind, DetailKind::DraftThread { .. })
                            {
                                d.kind = DetailKind::Thread(id.clone());
                                d.loading = false;
                                d.error = None;
                                merge_json_object(&mut d.meta, v["thread"].clone());
                            }
                            if let Ok(info) = serde_json::from_value::<ThreadInfo>(v["thread"].clone())
                                && !app.state.threads.iter().any(|t| t.id == info.id)
                            {
                                app.state.threads.insert(0, info);
                            }
                            app.sync_open_detail_placeholder(cx);
                            app.update_presence(None);
                            app.fetch_detail_after(DetailKind::Thread(id), 0, cx);
                            cx.notify();
                        }
                    }
                    Err(e) => {
                        app.mark_pending_detail_failed(&cid_cb, e, cx);
                    }
                });
            }
        }
        cx.notify();
    }

    fn restore_failed_session_send(
        &mut self,
        pid: u64,
        text: String,
        atts: Vec<PendingAttachment>,
        err: String,
        cx: &mut Context<Self>,
    ) {
        if let Some(d) = &mut self.state.detail
            && d.kind == DetailKind::Session(pid)
        {
            if self.detail_composer_input.read(cx).value().trim().is_empty() && !text.is_empty() {
                self.detail_composer_input.update(cx, |i, cx| i.set_value(text, cx));
            }
            if !atts.is_empty() {
                d.attachments.extend(atts);
            }
        }
        self.show_snack(err, None, cx);
    }

    fn mark_pending_detail_failed(&mut self, cid: &str, err: String, cx: &mut Context<Self>) {
        if let Some(d) = &mut self.state.detail
            && let Some(ev) = d.events.iter_mut().find(|e| is_pending_detail_event(e) && e.cid.as_deref() == Some(cid))
        {
            ev.extra.insert("__failed".into(), json!(err));
            cx.notify();
            return;
        }
        self.show_snack(err, None, cx);
    }

    /// Retries a failed optimistic pending user bubble in `#spage`.
    pub fn retry_pending_detail_send(&mut self, cid: String, window: &mut Window, cx: &mut Context<Self>) {
        if self.edit_pending_detail_send(cid, cx) {
            self.send_detail_message(window, cx);
        }
    }

    /// Restores a failed optimistic pending user bubble back into the `#spage` composer for editing.
    pub fn edit_pending_detail_send(&mut self, cid: String, cx: &mut Context<Self>) -> bool {
        let Some(d) = &mut self.state.detail else { return false };
        let Some(pos) = d.events.iter().position(|e| is_pending_detail_event(e) && e.cid.as_deref() == Some(&cid))
        else {
            return false;
        };
        let ev = d.events.remove(pos);
        let text = ev.text.unwrap_or_default();
        if let Some(arr) = ev.extra.get("__attachments").and_then(Value::as_array) {
            for a in arr {
                d.attachments.push(PendingAttachment {
                    name: a["name"].as_str().unwrap_or("file").to_string(),
                    upload_id: a["upload_id"].as_str().map(String::from),
                    image_b64: a["image_b64"].as_str().map(String::from),
                });
            }
        }
        if let Some(rid) = ev.extra.get("__reply_id").and_then(Value::as_u64)
            && rid > 0
            && !matches!(d.kind, DetailKind::DraftThread { .. })
        {
            d.quote = Some(QuoteReply {
                event_id: rid,
                preview: ev.quote.unwrap_or_default(),
                lane: ev.extra.get("__reply_lane").and_then(Value::as_str).unwrap_or("").to_string(),
            });
        }
        self.detail_composer_input.update(cx, |i, cx| i.set_value(text, cx));
        cx.notify();
        true
    }

    /// Deletes a failed optimistic pending user bubble from `#spage`.
    pub fn delete_pending_detail_send(&mut self, cid: String, cx: &mut Context<Self>) {
        if let Some(d) = &mut self.state.detail {
            d.events.retain(|e| !(is_pending_detail_event(e) && e.cid.as_deref() == Some(&cid)));
            cx.notify();
        }
    }

    pub fn stop_detail(&mut self, cx: &mut Context<Self>) {
        let Some(c) = self.client.clone() else { return };
        let Some((kind, already_stopping)) = self.state.detail.as_mut().map(|d| {
            let prev = d.stop_pending;
            if !prev {
                d.stop_pending = true;
            }
            (d.kind.clone(), prev)
        }) else {
            return;
        };
        if already_stopping {
            return;
        }
        let open_gen = self.state.detail_open_gen;
        cx.notify();

        // 3s fallback reset so the user can retry if a stop signal did not land.
        cx.spawn(async move |weak, cx| {
            cx.background_executor().timer(Duration::from_millis(STOP_RETRY_MS)).await;
            let _ = weak.update(cx, |app, cx| {
                if app.state.detail_open_gen == open_gen
                    && let Some(d) = &mut app.state.detail
                    && d.stop_pending
                {
                    d.stop_pending = false;
                    cx.notify();
                }
            });
        })
        .detach();

        let session_pid = match &kind {
            DetailKind::Session(pid) => Some(*pid),
            _ => None,
        };
        let rx = self.runtime.dispatch(async move {
            match kind {
                DetailKind::Thread(id) => c.thread_stop(&id).await.map_err(|e| e.to_string()),
                DetailKind::Worker(id) => c.worker_stop(&id).await.map_err(|e| e.to_string()),
                DetailKind::Session(pid) => c.session_stop(pid).await.map_err(|e| e.to_string()),
                DetailKind::DraftThread { .. } => Ok(Value::Null),
            }
        });
        self.spawn_bg(rx, cx, move |app, res, cx| match res {
            Ok(_) => {
                if let Some(pid) = session_pid
                    && app.state.detail.as_ref().is_some_and(|d| d.kind == DetailKind::Session(pid))
                {
                    app.start_session_poll_loop(pid, true, cx);
                }
            }
            Err(e) => {
                if let Some(d) = &mut app.state.detail {
                    d.stop_pending = false;
                }
                app.show_snack(format!("Stop failed: {e}"), None, cx);
            }
        });
    }

    pub fn stop_detail_session(&mut self, pid: u64, cx: &mut Context<Self>) {
        self.state.sheet = None;
        if self.state.detail.as_ref().is_some_and(|d| d.kind == DetailKind::Session(pid)) {
            self.stop_detail(cx);
        }
    }

    /// Opens the transactional `Change <name>` tune sheet for the open worker or side thread
    pub fn open_tune_sheet(&mut self, cx: &mut Context<Self>) {
        let Some(d) = &mut self.state.detail else { return };
        d.tune_model = d.meta["model"].as_str().unwrap_or("").to_string();
        d.tune_effort = d.meta["effort_next"]
            .as_str()
            .or_else(|| d.meta["effort"].as_str())
            .or_else(|| d.meta["effort_now"].as_str())
            .unwrap_or("high")
            .to_string();
        d.tune_mode = d.meta["mode"].as_str().unwrap_or("default").to_string();
        d.tune_saving = false;
        let kind = d.kind.clone();
        self.state.summary_error = None;
        self.state.sheet = Some(ActiveSheet::ThreadTune { kind });
        cx.notify();
    }

    /// Applies staged model, effort, and permissions changes transactionally from `ActiveSheet::ThreadTune`.
    pub fn apply_tune_sheet(&mut self, cx: &mut Context<Self>) {
        let Some(c) = self.client.clone() else { return };
        let Some((kind, cur_model, cur_effort, cur_mode, next_model, next_effort, next_mode)) =
            self.state.detail.as_mut().map(|d| {
                d.tune_saving = true;
                (
                    d.kind.clone(),
                    d.meta["model"].as_str().unwrap_or("").to_string(),
                    d.meta["effort_next"]
                        .as_str()
                        .or_else(|| d.meta["effort"].as_str())
                        .or_else(|| d.meta["effort_now"].as_str())
                        .unwrap_or("")
                        .to_string(),
                    d.meta["mode"].as_str().unwrap_or("default").to_string(),
                    d.tune_model.clone(),
                    d.tune_effort.clone(),
                    d.tune_mode.clone(),
                )
            })
        else {
            return;
        };
        self.state.summary_error = None;
        cx.notify();

        match kind {
            DetailKind::Worker(id) => {
                let mut body = serde_json::Map::new();
                if !next_model.is_empty() && next_model != cur_model {
                    body.insert("model".into(), json!(next_model));
                }
                if !next_effort.is_empty() && next_effort != cur_effort {
                    body.insert("effort".into(), json!(next_effort));
                }
                if !next_mode.is_empty() && next_mode != cur_mode {
                    body.insert("mode".into(), json!(next_mode));
                }
                if body.is_empty() {
                    if let Some(d) = &mut self.state.detail {
                        d.tune_saving = false;
                    }
                    self.state.sheet = Some(ActiveSheet::DetailInfo);
                    cx.notify();
                    return;
                }
                let wid = id.clone();
                let rx = self
                    .runtime
                    .dispatch(async move { c.worker_tune(&wid, Value::Object(body)).await.map_err(|e| e.to_string()) });
                self.spawn_bg(rx, cx, move |app, res, cx| {
                    if let Some(d) = &mut app.state.detail {
                        d.tune_saving = false;
                    }
                    match res {
                        Ok(row) => {
                            app.apply_updated_worker_row(&id, row, cx);
                            app.state.sheet = Some(ActiveSheet::DetailInfo);
                            cx.notify();
                        }
                        Err(e) => {
                            app.state.summary_error = Some(e);
                            cx.notify();
                        }
                    }
                });
            }
            DetailKind::Thread(id) => {
                let mut tune_body = serde_json::Map::new();
                if !next_model.is_empty() && next_model != cur_model {
                    tune_body.insert("model".into(), json!(next_model));
                }
                if !next_effort.is_empty() && next_effort != cur_effort {
                    tune_body.insert("effort".into(), json!(next_effort));
                }
                let mode_changed = !next_mode.is_empty() && next_mode != cur_mode;
                if tune_body.is_empty() && !mode_changed {
                    if let Some(d) = &mut self.state.detail {
                        d.tune_saving = false;
                    }
                    self.state.sheet = Some(ActiveSheet::DetailInfo);
                    cx.notify();
                    return;
                }
                let tid = id.clone();
                let rx = self.runtime.dispatch(async move {
                    let mut merged = json!({});
                    if !tune_body.is_empty() {
                        let r = c.thread_tune(&tid, Value::Object(tune_body)).await.map_err(|e| e.to_string())?;
                        merge_json_object(&mut merged, r);
                    }
                    if mode_changed {
                        let r = c.thread_mode(&tid, &next_mode).await.map_err(|e| e.to_string())?;
                        merge_json_object(&mut merged, r);
                    }
                    Ok(merged)
                });
                self.spawn_bg(rx, cx, move |app, res, cx| {
                    if let Some(d) = &mut app.state.detail {
                        d.tune_saving = false;
                    }
                    match res {
                        Ok(row) => {
                            app.apply_updated_thread_row(&id, row, cx);
                            app.state.sheet = Some(ActiveSheet::DetailInfo);
                            cx.notify();
                        }
                        Err(e) => {
                            app.state.summary_error = Some(e);
                            cx.notify();
                        }
                    }
                });
            }
            _ => {}
        }
    }

    pub fn toggle_worker_quiet(&mut self, id: String, quiet: bool, cx: &mut Context<Self>) {
        let Some(c) = self.client.clone() else { return };
        let wid = id.clone();
        let rx = self
            .runtime
            .dispatch(async move { c.worker_tune(&wid, json!({ "quiet": quiet })).await.map_err(|e| e.to_string()) });
        self.spawn_bg(rx, cx, move |app, res, cx| match res {
            Ok(row) => app.apply_updated_worker_row(&id, row, cx),
            Err(e) => app.show_snack(e, None, cx),
        });
    }

    fn apply_updated_worker_row(&mut self, id: &str, row: Value, cx: &mut Context<Self>) {
        let quiet = row["quiet"].as_bool();
        let model = row["model"].as_str().map(String::from);
        let effort = row["effort"].as_str().map(String::from);
        let mode = row["mode"].as_str().map(String::from);
        for w in self.state.workers.iter_mut().chain(self.state.workers_all.iter_mut()) {
            if w.id == id {
                if let Some(q) = quiet {
                    w.quiet = q;
                }
                if let Some(m) = &model {
                    w.model = Some(m.clone());
                }
                if let Some(e) = &effort {
                    w.effort = Some(e.clone());
                }
                if let Some(md) = &mode {
                    w.mode = Some(md.clone());
                }
            }
        }
        if let Some(detail) = &mut self.state.detail
            && matches!(&detail.kind, DetailKind::Worker(wid) if wid == id)
        {
            merge_json_object(&mut detail.meta, row);
        }
        cx.notify();
    }

    /// Opens the `"Make this a shikigami"` sheet pre-populated from the current thread
    pub fn open_make_shikigami_sheet(&mut self, thread_id: String, cx: &mut Context<Self>) {
        if self.state.threads_last_cwd.is_none() {
            self.refresh_threads(cx);
        }
        let (name, cwd, model) = match &self.state.detail {
            Some(d) => (
                d.meta["name"].as_str().unwrap_or("").to_string(),
                self.state
                    .threads_last_cwd
                    .as_deref()
                    .or_else(|| d.meta["cwd"].as_str())
                    .map(home_path)
                    .filter(|s| !s.is_empty())
                    .unwrap_or_else(|| "~".into()),
                d.meta["model"].as_str().unwrap_or("opus").to_string(),
            ),
            None => (String::new(), "~".into(), "opus".into()),
        };
        if let Some(d) = &mut self.state.detail {
            d.shikigami_model = model;
            d.shikigami_effort = "high".into();
            d.shikigami_submitting = false;
        }
        self.shikigami_name_input.update(cx, |i, cx| i.set_value(name, cx));
        self.shikigami_cwd_input.update(cx, |i, cx| i.set_value(cwd, cx));
        self.shikigami_task_input.update(cx, |i, cx| {
            i.clear(cx);
            i.set_placeholder("What it should do", cx);
        });
        self.state.summary_error = None;
        self.state.sheet = Some(ActiveSheet::MakeShikigami { thread_id });
        cx.notify();
    }

    pub fn submit_make_shikigami(&mut self, thread_id: String, cx: &mut Context<Self>) {
        let task = self.shikigami_task_input.read(cx).value().trim().to_string();
        if task.is_empty() {
            return;
        }
        let name = self.shikigami_name_input.read(cx).value().trim().to_string();
        let cwd = self.shikigami_cwd_input.read(cx).value().trim().to_string();
        let Some((model, effort)) = self.state.detail.as_mut().map(|d| {
            d.shikigami_submitting = true;
            (d.shikigami_model.clone(), d.shikigami_effort.clone())
        }) else {
            return;
        };
        let Some(c) = self.client.clone() else { return };
        self.state.summary_error = None;
        cx.notify();

        let mut body = json!({ "name": name, "cwd": cwd, "model": model, "task": task });
        if !effort.is_empty() {
            body["effort"] = json!(effort);
        }
        let tid = thread_id.clone();
        let rx = self.runtime.dispatch(async move { c.thread_shikigami(&tid, body).await.map_err(|e| e.to_string()) });
        self.spawn_bg(rx, cx, move |app, res, cx| {
            if let Some(d) = &mut app.state.detail {
                d.shikigami_submitting = false;
            }
            match res {
                Ok(v) => {
                    app.state.sheet = None;
                    if v["thread"].is_object() {
                        app.apply_updated_thread_row(&thread_id, v["thread"].clone(), cx);
                    }
                    let summoned_name = v["name"].as_str().unwrap_or("shikigami").to_string();
                    if let Some(wid) = v["worker"].as_str().map(String::from) {
                        set_pending_snack_action(Some(DetailSnackAction::OpenWorker(wid)));
                        app.show_snack(format!("Summoned {summoned_name}"), Some("Open".into()), cx);
                    } else {
                        app.show_snack(format!("Summoned {summoned_name}"), None, cx);
                    }
                    app.sync_open_detail_placeholder(cx);
                    cx.notify();
                }
                Err(e) => {
                    app.state.summary_error = Some(e);
                    cx.notify();
                }
            }
        });
    }

    pub fn compact_thread(&mut self, id: String, cx: &mut Context<Self>) {
        let Some(c) = self.client.clone() else { return };
        let rx = self.runtime.dispatch(async move { c.thread_compact(&id).await.map_err(|e| e.to_string()) });
        self.spawn_bg(rx, cx, move |app, res, cx| match res {
            Ok(v) => {
                app.state.sheet = None;
                let msg = v["text"].as_str().unwrap_or("Compacting context now.").to_string();
                app.show_snack(msg, None, cx);
            }
            Err(e) => app.show_snack(e, None, cx),
        });
    }

    pub fn rename_thread(&mut self, id: String, name: String, cx: &mut Context<Self>) {
        let trimmed = name.trim().to_string();
        if trimmed.is_empty() {
            return;
        }
        // No-op when unchanged: return directly to DetailInfo
        let current = self.state.detail.as_ref().and_then(|d| d.meta["name"].as_str()).unwrap_or("");
        if trimmed == current {
            self.state.summary_error = None;
            self.state.sheet = Some(ActiveSheet::DetailInfo);
            cx.notify();
            return;
        }
        let Some(c) = self.client.clone() else { return };
        self.state.summary_error = None;
        let tid = id.clone();
        let rx = self.runtime.dispatch(async move { c.thread_rename(&tid, &trimmed).await.map_err(|e| e.to_string()) });
        self.spawn_bg(rx, cx, move |app, res, cx| match res {
            Ok(row) => {
                app.apply_updated_thread_row(&id, row, cx);
                app.state.summary_error = None;
                app.state.sheet = Some(ActiveSheet::DetailInfo);
                cx.notify();
            }
            Err(e) => {
                app.state.summary_error = Some(e);
                cx.notify();
            }
        });
    }

    fn apply_updated_thread_row(&mut self, id: &str, row: Value, cx: &mut Context<Self>) {
        if let Ok(mut info) = serde_json::from_value::<ThreadInfo>(row.clone()) {
            if let Some(slot) = self.state.threads.iter_mut().find(|t| t.id == id) {
                if info.context_pct.is_none() {
                    info.context_pct = slot.context_pct;
                }
                *slot = info.clone();
            }
            if let Some(slot) = self.state.threads_all.iter_mut().find(|t| t.id == id) {
                if info.context_pct.is_none() {
                    info.context_pct = slot.context_pct;
                }
                *slot = info;
            }
        }
        if let Some(detail) = &mut self.state.detail
            && matches!(&detail.kind, DetailKind::Thread(tid) if tid == id)
        {
            merge_json_object(&mut detail.meta, row);
        }
        cx.notify();
    }

    /// Attaches dropped or picked local file paths to `#spage` enforcing 6-image / 10-file / 50MB caps and JPEG downscaling
    pub fn attach_detail_paths(&mut self, paths: Vec<PathBuf>, cx: &mut Context<Self>) {
        let Some(c) = self.client.clone() else { return };
        let Some((is_thread, mut img_count, mut file_count)) = self.state.detail.as_ref().map(|d| {
            let imgs = d.attachments.iter().filter(|a| a.image_b64.is_some()).count();
            let files = d.attachments.iter().filter(|a| a.image_b64.is_none()).count();
            (matches!(d.kind, DetailKind::Thread(_) | DetailKind::DraftThread { .. }), imgs, files)
        }) else {
            return;
        };
        let runtime = self.runtime.clone();
        for p in paths {
            let name = p.file_name().and_then(|n| n.to_str()).unwrap_or("file").to_string();
            let ext = p.extension().and_then(|e| e.to_str()).unwrap_or("");
            let treat_as_img = is_thread && is_image_ext(ext);
            if treat_as_img {
                if img_count >= MAX_IMAGES {
                    self.show_snack(format!("Up to {MAX_IMAGES} images per message."), None, cx);
                    continue;
                }
                img_count += 1;
            } else {
                if file_count >= MAX_FILES {
                    self.show_snack(format!("Up to {MAX_FILES} files per message."), None, cx);
                    continue;
                }
                file_count += 1;
            }
            let client = c.clone();
            let name_bg = name.clone();
            let rx = runtime.dispatch(async move {
                let bytes = tokio::fs::read(&p).await.map_err(|e| format!("Couldn't read {name_bg}: {e}"))?;
                if bytes.len() > MAX_FILE_BYTES {
                    return Err(format!("{name_bg} exceeds the 50 MB limit"));
                }
                if treat_as_img {
                    let b64 = tokio::task::spawn_blocking(move || prepare_image_bytes(&name_bg, &bytes))
                        .await
                        .map_err(|e| e.to_string())??;
                    Ok(PendingAttachment { name, upload_id: None, image_b64: Some(b64) })
                } else {
                    let up = client
                        .upload_file(&name_bg, bytes)
                        .await
                        .map_err(|e| format!("Upload {name_bg} failed: {e}"))?;
                    Ok(PendingAttachment { name: up.name, upload_id: Some(up.id), image_b64: None })
                }
            });
            self.spawn_bg(rx, cx, |app, res, cx| match res {
                Ok(att) => {
                    if let Some(detail) = &mut app.state.detail {
                        detail.attachments.push(att);
                        cx.notify();
                    }
                }
                Err(e) => app.show_snack(e, None, cx),
            });
        }
    }

    /// Pastes an image from the OS clipboard into `#spage` attachments
    /// Returns true when the paste was handled here (image attached); false when the
    /// focused input should insert the clipboard text itself.
    /// Uses the same snapshot + decision logic as the chat composer: arboard (with
    /// Wayland support) reads the `image/png` target directly, and
    /// [`clipboard_paste::decide_paste`] chooses between image and text when both
    /// targets are present.
    pub fn paste_detail_clipboard_image(&mut self, cx: &mut Context<Self>) -> bool {
        let snapshot = crate::app::chat_actions::read_clipboard_for_paste(cx);
        match crate::app::chat_actions::clipboard_paste::decide_paste(snapshot.has_image, snapshot.text.as_deref()) {
            crate::app::chat_actions::clipboard_paste::PasteDecision::PasteImage => {
                let Some(img) = snapshot.image else { return false };
                self.attach_detail_clipboard_image(img, cx);
                true
            }
            crate::app::chat_actions::clipboard_paste::PasteDecision::PasteText => false,
            crate::app::chat_actions::clipboard_paste::PasteDecision::Nothing => true,
        }
    }

    /// Attaches a pasted clipboard image to the detail page: threads get a resized
    /// JPEG base64 attachment; other detail targets get a PNG file upload.
    fn attach_detail_clipboard_image(
        &mut self,
        img: crate::app::chat_actions::ClipboardImageData,
        cx: &mut Context<Self>,
    ) {
        let is_thread = matches!(
            self.state.detail.as_ref().map(|d| &d.kind),
            Some(DetailKind::Thread(_) | DetailKind::DraftThread { .. })
        );
        let cur_imgs = self
            .state
            .detail
            .as_ref()
            .map(|d| d.attachments.iter().filter(|a| a.image_b64.is_some()).count())
            .unwrap_or(0);
        if is_thread && cur_imgs >= MAX_IMAGES {
            self.show_snack(format!("Up to {MAX_IMAGES} images per message."), None, cx);
            return;
        }
        let name = format!("clipboard-{}.png", now_ms());
        if is_thread {
            match img.prepare() {
                Ok(b64) => {
                    if let Some(d) = &mut self.state.detail {
                        d.attachments.push(PendingAttachment { name, upload_id: None, image_b64: Some(b64) });
                        cx.notify();
                    }
                }
                Err(e) => self.show_snack(e, None, cx),
            }
        } else if let Some(c) = self.client.clone() {
            let bytes = match img.to_png_bytes() {
                Ok(b) => b,
                Err(e) => {
                    self.show_snack(e, None, cx);
                    return;
                }
            };
            let rx = self.runtime.dispatch(async move { c.upload_file(&name, bytes).await.map_err(|e| e.to_string()) });
            self.spawn_bg(rx, cx, |app, res, cx| match res {
                Ok(up) => {
                    if let Some(d) = &mut app.state.detail {
                        d.attachments.push(PendingAttachment {
                            name: up.name,
                            upload_id: Some(up.id),
                            image_b64: None,
                        });
                        cx.notify();
                    }
                }
                Err(e) => app.show_snack(e, None, cx),
            });
        }
    }

    pub fn pick_detail_attachments(&mut self, cx: &mut Context<Self>) {
        let paths_rx = cx.prompt_for_paths(gpui::PathPromptOptions {
            files: true,
            directories: false,
            multiple: true,
            prompt: Some("Attach photos or files".into()),
        });
        cx.spawn(async move |weak, cx| {
            let Ok(Ok(Some(paths))) = paths_rx.await else { return };
            let _ = weak.update(cx, |app, cx| app.attach_detail_paths(paths, cx));
        })
        .detach();
    }

    pub fn open_worker_in_terminal(&mut self, id: String, cx: &mut Context<Self>) {
        let Some(c) = self.client.clone() else { return };
        if let Some(d) = &mut self.state.detail {
            d.laptop_confirm_pending = false;
        }
        let rx = self.runtime.dispatch(async move { c.worker_laptop(&id).await.map_err(|e| e.to_string()) });
        self.spawn_bg(rx, cx, |app, res, cx| match res {
            Ok(_) => {
                app.state.sheet = None;
                app.show_snack("Opened in terminal".into(), None, cx);
            }
            Err(e) => app.show_snack(e, None, cx),
        });
    }

    /// Archives or unarchives the currently open `#spage` target with optimistic state update and Undo snackbar.
    pub fn archive_detail_target(&mut self, archived: bool, cx: &mut Context<Self>) {
        let Some((kind, title)) = self.state.detail.as_ref().map(|d| {
            let name = d.meta["name"].as_str().unwrap_or("item").to_string();
            (d.kind.clone(), name)
        }) else {
            return;
        };
        self.archive_target(kind, title, archived, true, cx);
    }

    /// Archives or unarchives any worker, session, or side thread (from `DetailInfo` or right-click row menu).
    pub fn archive_target(
        &mut self,
        kind: DetailKind,
        title: String,
        archived: bool,
        allow_undo: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(c) = self.client.clone() else { return };
        self.state.sheet = None;
        self.state.agent_row_menu = None;

        // Optimistically update local collections and keep `#spage` open
        self.set_local_archived(&kind, archived);
        cx.notify();

        let kind_req = kind.clone();
        let kind_err = kind.clone();
        let rx = self.runtime.dispatch(async move {
            match kind_req {
                DetailKind::Worker(id) => c.worker_archive(&id, archived).await.map_err(|e| e.to_string()),
                DetailKind::Session(pid) => c.session_archive(pid, archived).await.map_err(|e| e.to_string()),
                DetailKind::Thread(id) => c.thread_archive(&id, archived).await.map_err(|e| e.to_string()),
                DetailKind::DraftThread { .. } => Ok(Value::Null),
            }
        });
        self.spawn_bg(rx, cx, move |app, res, cx| match res {
            Ok(_) => {
                let verb = if archived { "Archived" } else { "Unarchived" };
                let msg = if title.is_empty() { verb.to_string() } else { format!("{verb} {title}") };
                if allow_undo {
                    set_pending_snack_action(Some(DetailSnackAction::UndoArchive {
                        kind,
                        title,
                        restore_archived: !archived,
                    }));
                    app.show_snack(msg, Some("Undo".into()), cx);
                } else {
                    app.show_snack(msg, None, cx);
                }
                cx.notify();
            }
            Err(e) => {
                app.set_local_archived(&kind_err, !archived);
                app.show_snack(e, None, cx);
                cx.notify();
            }
        });
    }

    fn set_local_archived(&mut self, kind: &DetailKind, archived: bool) {
        match kind {
            DetailKind::Worker(id) => {
                for w in self.state.workers.iter_mut().chain(self.state.workers_all.iter_mut()) {
                    if &w.id == id {
                        w.archived = archived;
                    }
                }
            }
            DetailKind::Session(pid) => {
                for s in &mut self.state.sessions {
                    if s.pid == *pid {
                        s.archived = archived;
                    }
                }
            }
            DetailKind::Thread(id) => {
                let mut was_archived = None;
                for th in self.state.threads.iter_mut().chain(self.state.threads_all.iter_mut()) {
                    if &th.id == id {
                        if was_archived.is_none() {
                            was_archived = Some(th.archived);
                        }
                        th.archived = archived;
                    }
                }
                if was_archived != Some(archived) {
                    if archived {
                        self.state.threads_archived_count = self.state.threads_archived_count.saturating_add(1);
                    } else {
                        self.state.threads_archived_count = self.state.threads_archived_count.saturating_sub(1);
                    }
                }
            }
            DetailKind::DraftThread { .. } => {}
        }
        if let Some(detail) = &mut self.state.detail
            && &detail.kind == kind
        {
            if !detail.meta.is_object() {
                detail.meta = json!({});
            }
            if let Some(obj) = detail.meta.as_object_mut() {
                obj.insert("archived".into(), json!(archived));
            }
        }
    }

    pub fn request_thread_summary(&mut self, thread_id: String, cx: &mut Context<Self>) {
        let Some(c) = self.client.clone() else { return };
        self.state.summary_loading = true;
        self.state.summary_error = None;
        self.summary_input.update(cx, |i, cx| {
            i.clear(cx);
            i.set_placeholder("Writing a summary\u{2026}", cx);
        });
        self.state.sheet =
            Some(ActiveSheet::SendThreadSummary { thread_id: thread_id.clone(), summary: String::new() });
        cx.notify();

        let tid = thread_id.clone();
        let rx = self.runtime.dispatch(async move { c.thread_summary(&tid).await.map_err(|e| e.to_string()) });
        self.spawn_bg(rx, cx, move |app, res, cx| {
            let still_open = matches!(
                &app.state.sheet,
                Some(ActiveSheet::SendThreadSummary { thread_id: open_id, .. }) if open_id == &thread_id
            );
            if !still_open {
                return;
            }
            app.state.summary_loading = false;
            let brand = app.state.brand.clone();
            app.summary_input.update(cx, |i, cx| {
                i.set_placeholder(format!("What {brand} should know"), cx);
            });
            match res {
                Ok(v) => {
                    let summary = v["summary"].as_str().or_else(|| v["text"].as_str()).unwrap_or("").to_string();
                    app.state.summary_error = None;
                    app.summary_input.update(cx, |i, cx| i.set_value(summary.clone(), cx));
                    app.state.sheet = Some(ActiveSheet::SendThreadSummary { thread_id, summary });
                }
                Err(e) => {
                    app.state.summary_error = Some(format!("Couldn't generate summary ({e}). Enter one below."));
                }
            }
            cx.notify();
        });
    }

    pub fn post_thread_summary(&mut self, thread_id: String, text: String, cx: &mut Context<Self>) {
        let trimmed = text.trim().to_string();
        if trimmed.is_empty() {
            return;
        }
        let Some(c) = self.client.clone() else { return };
        let rx =
            self.runtime.dispatch(async move { c.thread_post(&thread_id, &trimmed).await.map_err(|e| e.to_string()) });
        self.spawn_bg(rx, cx, |app, res, cx| match res {
            Ok(_) => {
                app.state.sheet = None;
                app.state.summary_loading = false;
                app.state.summary_error = None;
                app.summary_input.update(cx, |i, cx| i.clear(cx));
                let brand = app.state.brand.clone();
                set_pending_snack_action(Some(DetailSnackAction::ShowChat));
                app.show_snack(format!("Sent to {brand}"), Some("Show".into()), cx);
            }
            Err(e) => {
                app.state.summary_error = Some(e);
                cx.notify();
            }
        });
    }

    pub fn answer_session_option(&mut self, pid: u64, tool_id: String, option_1based: i64, cx: &mut Context<Self>) {
        if tool_id.is_empty() || option_1based < 1 {
            return;
        }
        let Some(c) = self.client.clone() else { return };
        let rx = self.runtime.dispatch(async move {
            c.answer_session_option(pid, &tool_id, option_1based).await.map_err(|e| e.to_string())
        });
        self.spawn_bg(rx, cx, move |app, res, cx| match res {
            Ok(_) => {
                app.show_snack("Answer sent".into(), None, cx);
                if app.state.detail.as_ref().is_some_and(|d| d.kind == DetailKind::Session(pid)) {
                    app.start_session_poll_loop(pid, true, cx);
                }
            }
            Err(e) => app.show_snack(e, None, cx),
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn draft_thread_payload_sends_integer_event_id_quote() {
        let q = QuoteReply { event_id: 42, preview: "Hello world preview".into(), lane: "c".into() };
        let body = draft_thread_payload("Follow up", &[], &[], Some(&q));
        assert_eq!(body["text"], "Follow up");
        assert_eq!(body["quote"], json!(42));
        assert!(body.get("quote_id").is_none());
    }

    #[test]
    fn draft_thread_payload_omits_zero_event_id_quote() {
        let q = QuoteReply { event_id: 0, preview: "No id".into(), lane: String::new() };
        let body = draft_thread_payload("Hi", &[], &[], Some(&q));
        assert!(body.get("quote").is_none());
    }

    #[test]
    fn merge_session_events_deduplicates_string_ids_and_handles_reset() {
        let mut events = vec![
            EventRecord::from_value(json!({"id": "uuid-1", "type": "user", "text": "hello"})).unwrap(),
            EventRecord::from_value(json!({"id": "r:2", "type": "assistant", "text": "part 1"})).unwrap(),
        ];
        let inc = vec![
            EventRecord::from_value(json!({"id": "r:2", "type": "assistant", "text": "part 1 + 2"})).unwrap(),
            EventRecord::from_value(json!({"id": "t3:0", "type": "tool", "name": "Bash"})).unwrap(),
        ];
        assert!(merge_session_events(&mut events, inc, false));
        assert_eq!(events.len(), 3);
        assert_eq!(events[1].text.as_deref(), Some("part 1 + 2"));
        assert_eq!(events[2].id_key(), "t3:0");

        let fresh = vec![EventRecord::from_value(json!({"id": "uuid-9", "type": "user", "text": "new"})).unwrap()];
        assert!(merge_session_events(&mut events, fresh, true));
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].id_key(), "uuid-9");
    }

    #[test]
    fn merge_worker_thread_events_sorts_replaces_and_clears_pending() {
        let mut events = vec![
            EventRecord::from_value(json!({"id": 5, "type": "assistant", "text": "v1"})).unwrap(),
            make_pending_user_event("cid-1", "hello", &[], None),
        ];
        let inc = vec![
            EventRecord::from_value(json!({"id": 2, "type": "user", "text": "earlier"})).unwrap(),
            EventRecord::from_value(json!({"id": 6, "type": "user", "text": "hello", "cid": "cid-1"})).unwrap(),
            EventRecord::from_value(json!({"id": 7, "replaces": 5, "type": "assistant", "text": "v2"})).unwrap(),
        ];
        assert!(merge_worker_thread_events(&mut events, inc));
        assert_eq!(events.len(), 3);
        assert_eq!(events[0].id, 2);
        assert_eq!(events[1].id, 6);
        assert_eq!(events[2].id, 7);
        assert_eq!(events[2].text.as_deref(), Some("v2"));
    }

    #[test]
    fn merge_worker_thread_page_reset_drops_stale_copy_and_keeps_pending() {
        let mut events = vec![
            EventRecord::from_value(json!({"id": 1, "type": "user", "text": "old"})).unwrap(),
            EventRecord::from_value(json!({"id": 2, "type": "assistant", "text": "older"})).unwrap(),
            make_pending_user_event("cid-9", "draft", &[], None),
            make_pending_user_event("cid-7", "unsent", &[], None),
        ];
        // A stale cursor returns only the tail page with reset: the echo clears its pending
        // bubble, the unanswered one survives, and the stale copy is gone.
        let page = vec![
            EventRecord::from_value(json!({"id": 8, "type": "user", "text": "draft", "cid": "cid-9"})).unwrap(),
            EventRecord::from_value(json!({"id": 9, "type": "assistant", "text": "new"})).unwrap(),
        ];
        assert!(merge_worker_thread_page(&mut events, page, true));
        assert_eq!(events.len(), 3);
        assert_eq!(events[0].id, 8);
        assert_eq!(events[1].id, 9);
        assert!(is_pending_detail_event(&events[2]));
        assert_eq!(events[2].cid.as_deref(), Some("cid-7"));

        // Without reset the buffered copy still extends instead of being replaced.
        let mut events = vec![EventRecord::from_value(json!({"id": 1, "type": "user", "text": "old"})).unwrap()];
        let inc = vec![EventRecord::from_value(json!({"id": 2, "type": "assistant", "text": "next"})).unwrap()];
        assert!(merge_worker_thread_page(&mut events, inc, false));
        assert_eq!(events.iter().map(|e| e.id).collect::<Vec<_>>(), vec![1, 2]);
    }

    #[test]
    fn merge_worker_thread_events_ignores_from_worker_echoes_for_pending_clear() {
        let mut events = vec![make_pending_user_event("cid-1", "hello", &[], None)];
        // A worker-originated user event echoes a peer's message, not the local pending
        // bubble, so it must not clear it even when cid and text match.
        let inc = vec![
            EventRecord::from_value(json!({
                "id": 6, "type": "user", "text": "hello", "cid": "cid-1", "from_worker": "w1"
            }))
            .unwrap(),
        ];
        assert!(merge_worker_thread_events(&mut events, inc));
        assert_eq!(events.len(), 2);
        assert_eq!(events[0].id, 6);
        assert!(is_pending_detail_event(&events[1]));
        assert_eq!(events[1].cid.as_deref(), Some("cid-1"));
    }

    #[test]
    fn prepend_earlier_events_deduplicates_and_orders() {
        let mut events = vec![
            EventRecord::from_value(json!({"id": 10, "type": "user", "text": "a"})).unwrap(),
            EventRecord::from_value(json!({"id": 11, "type": "assistant", "text": "b"})).unwrap(),
        ];
        let older = vec![
            EventRecord::from_value(json!({"id": 8, "type": "user", "text": "x"})).unwrap(),
            EventRecord::from_value(json!({"id": 10, "type": "user", "text": "dup"})).unwrap(),
        ];
        assert_eq!(prepend_earlier_events(&mut events, older), 1);
        assert_eq!(events.iter().map(|e| e.id).collect::<Vec<_>>(), vec![8, 10, 11]);
    }

    #[test]
    fn detail_blocked_and_placeholder_match_web() {
        let mut d = DetailPageState::new(
            DetailKind::Session(123),
            false,
            json!({"name": "long-session-name-exceeding-22-chars", "reach": "No terminal", "via": null}),
        );
        assert_eq!(detail_blocked(&d, None).as_deref(), Some("No terminal"));

        d.meta["via"] = json!("seimei");
        assert_eq!(detail_blocked(&d, None), None);

        d.ask = Some(json!({"tool_id": "t1", "answerable": false}));
        assert!(detail_blocked(&d, None).is_some());

        let ph = detail_composer_placeholder(&d, "very-long-agent-name-over-twenty-two");
        assert!(ph.starts_with("Message "));
        assert!(ph.chars().count() <= "Message ".len() + 22);
    }

    #[test]
    fn session_poll_interval_tracks_busy_and_doing() {
        assert_eq!(session_poll_interval_ms(&json!({"session": {"status": "busy"}, "doing": null})), 2_500);
        assert_eq!(session_poll_interval_ms(&json!({"session": {"status": "idle"}, "doing": {"tool": "Bash"}})), 2_500);
        assert_eq!(session_poll_interval_ms(&json!({"session": {"status": "idle"}, "doing": null})), 15_000);
        assert!(is_cursor_shrunk(Some("1000"), Some("500")));
        assert!(!is_cursor_shrunk(Some("1000"), Some("1200")));
    }
}
