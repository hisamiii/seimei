//! Tasks board, archive, tick/undo, and usage/cost refresh actions on SeimeiApp.

use std::collections::HashSet;
use std::time::{Duration, Instant};

use gpui::Context;
use seimei_client::cache;
use seimei_client::format::now_secs;
use serde_json::Value;

use super::SeimeiApp;
use crate::state::{ChatLane, Tab};

const USAGE_CACHE_TTL: Duration = Duration::from_secs(15);
const TASKS_CACHE_KEY: &str = "tasks";

/// Optimistically updates a task's `state` and `done_at` inside a tasks board or archive snapshot.
pub(crate) fn apply_optimistic_task_tick(board: &mut Value, tid: &str, done: bool, now: f64) -> bool {
    let mut updated = false;
    let update_list = |arr: &mut Vec<Value>| -> bool {
        let mut hit = false;
        for item in arr.iter_mut() {
            if item["id"].as_str() == Some(tid)
                && let Some(obj) = item.as_object_mut()
            {
                obj.insert("state".into(), Value::String(if done { "done" } else { "open" }.into()));
                obj.insert("done_at".into(), if done { serde_json::json!(now) } else { Value::Null });
                hit = true;
            }
        }
        hit
    };
    if let Some(arr) = board.get_mut("tasks").and_then(Value::as_array_mut) {
        updated |= update_list(arr);
    }
    if let Some(arr) = board.get_mut("items").and_then(Value::as_array_mut) {
        updated |= update_list(arr);
    }
    if let Some(projects) = board.get_mut("projects").and_then(Value::as_array_mut) {
        for p in projects.iter_mut() {
            if let Some(arr) = p.get_mut("tasks").and_then(Value::as_array_mut) {
                updated |= update_list(arr);
            }
        }
    }
    updated
}

/// Computes the latched `All clear` timestamp matching `web/tasks.js` (`clearSince`).
/// Clears to `None` when any active task needs the user; otherwise latches the latest `done_at` or `now`.
pub(crate) fn sync_tasks_clear_since(board: &Value, prev: Option<f64>, now: f64) -> Option<f64> {
    let paused_projects: HashSet<&str> = board["projects"]
        .as_array()
        .map(|ps| {
            ps.iter().filter(|p| p["paused"].as_bool().unwrap_or(false)).filter_map(|p| p["name"].as_str()).collect()
        })
        .unwrap_or_default();

    let tasks = board["tasks"].as_array().or_else(|| board["items"].as_array());
    let mut has_needs = false;
    let mut max_done = 0.0_f64;

    if let Some(arr) = tasks {
        for item in arr {
            let state = item["state"].as_str().unwrap_or("open");
            let owner = item["owner"].as_str().unwrap_or("");
            let proj = item["project"].as_str().unwrap_or("");
            if let Some(d) = item["done_at"].as_f64()
                && d > max_done
            {
                max_done = d;
            }
            if state == "done" || state == "paused" || paused_projects.contains(proj) {
                continue;
            }
            if state == "asks" || state == "review" || (owner == "you" && state == "open") {
                has_needs = true;
            }
        }
    }

    if has_needs {
        None
    } else if prev.is_some() {
        prev
    } else if max_done > 0.0 {
        Some(max_done)
    } else {
        Some(now)
    }
}

/// Returns true when a usage fetch should be skipped due to an in-flight request or the 15s cache window.
pub(crate) fn should_skip_usage_fetch(
    force: bool,
    refreshing: bool,
    last_fetched: Option<Instant>,
    now: Instant,
) -> bool {
    if refreshing {
        return true;
    }
    if !force
        && let Some(last) = last_fetched
        && now.saturating_duration_since(last) < USAGE_CACHE_TTL
    {
        return true;
    }
    false
}

fn is_valid_usage_payload(v: &Value) -> bool {
    v["type"].as_str() == Some("usage") || v.get("by_harness").is_some() || v.get("windows").is_some()
}

fn is_valid_usage_today_payload(v: &Value) -> bool {
    v["type"].as_str() == Some("usage_today") || v.get("by_harness").is_some() || v.get("sessions").is_some()
}

fn is_valid_cost_payload(v: &Value) -> bool {
    v.get("all").is_some() || v.get("by_harness").is_some()
}

fn apply_usage_slot(
    res: Result<Value, String>,
    valid: fn(&Value) -> bool,
    invalid_msg: &'static str,
    target: &mut Option<Value>,
    err_slot: &mut Option<String>,
) -> bool {
    match res {
        Ok(v) if valid(&v) => {
            if target.as_ref() != Some(&v) {
                *target = Some(v);
            }
            *err_slot = None;
            true
        }
        Ok(_) => {
            *err_slot = Some(invalid_msg.into());
            false
        }
        Err(e) => {
            *err_slot = Some(e);
            false
        }
    }
}

impl SeimeiApp {
    /// Seeds `state.tasks` from the local disk cache when empty so the board appears immediately on startup.
    pub(crate) fn load_cached_tasks_if_empty(&mut self) {
        if self.state.tasks.is_some() {
            return;
        }
        if let Some(page) = cache::read_cached_page(&self.data_dir, TASKS_CACHE_KEY)
            && page.meta.is_object()
        {
            self.state.tasks_clear_since = sync_tasks_clear_since(&page.meta, self.state.tasks_clear_since, now_secs());
            self.state.tasks = Some(page.meta);
        }
    }

    /// Applies an incoming tasks snapshot (SSE or HTTP), deduplicating identical boards, updating `clear_since`,
    /// persisting the cache asynchronously, and reloading the archive when its count changes.
    pub(crate) fn apply_tasks_snapshot(&mut self, v: Value, cx: &mut Context<Self>) {
        if self.state.tasks.as_ref() == Some(&v) {
            return;
        }
        let prev_archived = self.state.tasks.as_ref().and_then(|t| t["archived"].as_u64()).unwrap_or(0);
        let next_archived = v["archived"].as_u64().unwrap_or(0);
        self.state.tasks_clear_since = sync_tasks_clear_since(&v, self.state.tasks_clear_since, now_secs());
        self.state.tasks = Some(v.clone());
        self.state.tasks_error = None;

        let dir = self.data_dir.clone();
        self.runtime.spawn(async move {
            cache::write_cached_page_async(dir, TASKS_CACHE_KEY.into(), v, Vec::new()).await;
        });

        if self.state.tasks_show_archived && next_archived != prev_archived {
            self.refresh_tasks_archive(cx);
        }
        cx.notify();
    }

    pub fn refresh_tasks(&mut self, cx: &mut Context<Self>) {
        self.load_cached_tasks_if_empty();
        if self.state.tasks_refreshing {
            return;
        }
        let Some(c) = self.client.clone() else { return };
        self.state.tasks_refreshing = true;
        self.state.tasks_loading = self.state.tasks.is_none();
        self.state.tasks_error = None;
        cx.notify();
        let rx = self.runtime.dispatch(async move { c.tasks().await.map_err(|e| e.to_string()) });
        self.spawn_bg(rx, cx, move |app, res, cx| {
            app.state.tasks_refreshing = false;
            app.state.tasks_loading = false;
            match res {
                Ok(v) => app.apply_tasks_snapshot(v, cx),
                Err(e) => {
                    app.state.tasks_error = Some(e);
                    cx.notify();
                }
            }
        });
    }

    fn clear_tasks_archive_filter(&mut self, cx: &mut Context<Self>) {
        self.state.tasks_archive_query.clear();
        self.tasks_archive_input.update(cx, |i, cx| i.set_value(String::new(), cx));
    }

    /// Opens the Archived Tasks sub-view and loads `/api/tasks/archive`.
    pub fn open_tasks_archive(&mut self, cx: &mut Context<Self>) {
        self.state.tasks_show_archived = true;
        self.clear_tasks_archive_filter(cx);
        self.refresh_tasks_archive(cx);
    }

    /// Closes the Archived Tasks sub-view and clears the archive filter.
    pub fn close_tasks_archive(&mut self, cx: &mut Context<Self>) {
        self.state.tasks_show_archived = false;
        self.clear_tasks_archive_filter(cx);
        cx.notify();
    }

    /// Exits the Tasks archive sub-view on Escape when active; returns true if handled.
    pub(crate) fn handle_tasks_escape(&mut self, cx: &mut Context<Self>) -> bool {
        if self.state.tab == Tab::Chat && self.state.lane == ChatLane::Tasks && self.state.tasks_show_archived {
            self.close_tasks_archive(cx);
            return true;
        }
        false
    }

    /// Fetches done tasks older than 24h from `/api/tasks/archive`.
    pub fn refresh_tasks_archive(&mut self, cx: &mut Context<Self>) {
        if self.state.tasks_archive_refreshing {
            return;
        }
        let Some(c) = self.client.clone() else { return };
        self.state.tasks_archive_refreshing = true;
        self.state.tasks_archive_loading = self.state.tasks_archive.is_none();
        cx.notify();
        let rx = self.runtime.dispatch(async move { c.tasks_archive("", 500).await.map_err(|e| e.to_string()) });
        self.spawn_bg(rx, cx, move |app, res, cx| {
            app.state.tasks_archive_refreshing = false;
            app.state.tasks_archive_loading = false;
            if let Ok(v) = res
                && app.state.tasks_archive.as_ref() != Some(&v)
            {
                app.state.tasks_archive = Some(v);
            }
            cx.notify();
        });
    }

    /// Toggles an expanded project in `All tasks` and persists `open_projects` to `UiPrefs`.
    pub fn toggle_task_project_open(&mut self, name: String, cx: &mut Context<Self>) {
        if !self.state.open_projects.remove(&name) {
            self.state.open_projects.insert(name);
        }
        let mut sorted: Vec<String> = self.state.open_projects.iter().cloned().collect();
        sorted.sort();
        self.prefs.open_projects = sorted;
        self.runtime.write_prefs(self.data_dir.clone(), self.prefs.clone());
        cx.notify();
    }

    /// Ticks or reopens a user-owned task, updating the local board optimistically and rolling back on error.
    pub fn tick_task_with_undo(&mut self, tid: String, done: bool, allow_undo: bool, cx: &mut Context<Self>) {
        let Some(c) = self.client.clone() else { return };
        let tid_undo = tid.clone();
        let now = now_secs();
        let mut changed = false;
        if let Some(board) = self.state.tasks.as_mut()
            && apply_optimistic_task_tick(board, &tid, done, now)
        {
            self.state.tasks_clear_since = sync_tasks_clear_since(board, self.state.tasks_clear_since, now);
            changed = true;
        }
        if let Some(arch) = self.state.tasks_archive.as_mut()
            && apply_optimistic_task_tick(arch, &tid, done, now)
        {
            changed = true;
        }
        if changed {
            cx.notify();
        }
        let rx = self.runtime.dispatch(async move { c.tick_task(&tid, done).await.map_err(|e| e.to_string()) });
        self.spawn_bg(rx, cx, move |app, res, cx| match res {
            Ok(_) => {
                if allow_undo {
                    let msg = if done { "Task done" } else { "Task reopened" };
                    app.show_snack_undo(msg.into(), tid_undo, !done, cx);
                }
            }
            Err(_) => {
                app.refresh_tasks(cx);
                if app.state.tasks_show_archived {
                    app.refresh_tasks_archive(cx);
                }
                app.show_snack("Couldn't reach the server".into(), None, cx);
            }
        });
    }

    /// Switches the active Usage harness, resets per-harness UI state, and persists `UiPrefs.usage_harness`.
    pub fn set_usage_harness(&mut self, harness: String, cx: &mut Context<Self>) {
        if self.state.usage_harness == harness {
            return;
        }
        self.state.usage_harness = harness.clone();
        self.state.usage_open_sections.clear();
        self.state.usage_open_session = None;
        self.state.usage_show_all_sessions = false;
        self.state.usage_open_today_models = false;
        self.state.usage_open_week_models = false;
        self.state.usage_open_all_models = false;
        self.state.usage_open_invalidations = false;
        self.state.usage_open_flagged = false;
        self.state.usage_open_extra_pools = false;
        self.prefs.usage_harness = Some(harness);
        self.runtime.write_prefs(self.data_dir.clone(), self.prefs.clone());
        cx.notify();
    }

    /// Tab-entry usage refresh obeying the 15-second cache throttle and avoiding redundant boot double-fetch.
    pub fn refresh_usage(&mut self, cx: &mut Context<Self>) {
        if self.state.usage_last_fetched.is_none()
            && self.state.usage.is_some()
            && self.state.usage_today.is_some()
            && self.state.cost.is_some()
        {
            self.state.usage_last_fetched = Some(Instant::now());
            return;
        }
        self.load_usage(false, cx);
    }

    /// Fetches `/api/usage`, `/api/usage/today`, and `/api/cost` in parallel with in-flight guard and 15s cache.
    pub fn load_usage(&mut self, force: bool, cx: &mut Context<Self>) {
        let Some(c) = self.client.clone() else { return };
        if should_skip_usage_fetch(force, self.state.usage_refreshing, self.state.usage_last_fetched, Instant::now()) {
            return;
        }
        self.state.usage_refreshing = true;
        cx.notify();

        let rx = self.runtime.dispatch(async move {
            let (u_res, today_res, cost_res) = tokio::join!(c.usage(), c.usage_today(), c.cost());
            Ok((
                u_res.map_err(|e| e.to_string()),
                today_res.map_err(|e| e.to_string()),
                cost_res.map_err(|e| e.to_string()),
            ))
        });

        self.spawn_bg(rx, cx, move |app, res, cx| {
            app.state.usage_refreshing = false;
            match res {
                Ok((u_res, today_res, cost_res)) => {
                    let mut any_ok = false;
                    any_ok |= apply_usage_slot(
                        u_res,
                        is_valid_usage_payload,
                        "Unexpected usage response",
                        &mut app.state.usage,
                        &mut app.state.usage_error,
                    );
                    any_ok |= apply_usage_slot(
                        today_res,
                        is_valid_usage_today_payload,
                        "Unexpected sessions response",
                        &mut app.state.usage_today,
                        &mut app.state.usage_today_error,
                    );
                    any_ok |= apply_usage_slot(
                        cost_res,
                        is_valid_cost_payload,
                        "Unexpected cost response",
                        &mut app.state.cost,
                        &mut app.state.cost_error,
                    );
                    if any_ok {
                        app.state.usage_last_fetched = Some(Instant::now());
                    }
                }
                Err(e) => {
                    app.state.usage_error = Some(e.clone());
                    app.state.usage_today_error = Some(e.clone());
                    app.state.cost_error = Some(e);
                }
            }
            cx.notify();
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn optimistic_tick_updates_state_and_done_at_and_reopens() {
        let mut board = json!({
            "tasks": [
                { "id": "#55", "title": "Ship fix", "owner": "you", "state": "open", "done_at": null },
                { "id": "#56", "title": "Other", "owner": "you", "state": "open", "done_at": null }
            ],
            "projects": [
                {
                    "name": "seimei",
                    "tasks": [
                        { "id": "#55", "title": "Ship fix", "owner": "you", "state": "open", "done_at": null }
                    ]
                }
            ]
        });

        assert!(apply_optimistic_task_tick(&mut board, "#55", true, 1700000123.5));
        assert_eq!(board["tasks"][0]["state"], "done");
        assert_eq!(board["tasks"][0]["done_at"], 1700000123.5);
        assert_eq!(board["tasks"][1]["state"], "open");
        assert_eq!(board["projects"][0]["tasks"][0]["state"], "done");

        assert!(apply_optimistic_task_tick(&mut board, "#55", false, 1700000200.0));
        assert_eq!(board["tasks"][0]["state"], "open");
        assert!(board["tasks"][0]["done_at"].is_null());
        assert_eq!(board["projects"][0]["tasks"][0]["state"], "open");
        assert!(board["projects"][0]["tasks"][0]["done_at"].is_null());

        assert!(!apply_optimistic_task_tick(&mut board, "#999", true, 1700000300.0));
    }

    #[test]
    fn clear_since_latches_once_and_resets_when_needs_reappear() {
        let empty_needs = json!({
            "projects": [{ "name": "p1", "paused": false }],
            "tasks": [
                { "id": "#1", "project": "p1", "owner": "you", "state": "done", "done_at": 1700000100.0 },
                { "id": "#2", "project": "p1", "owner": "w1", "state": "running" }
            ]
        });
        // First clear latches max(done_at).
        let latched = sync_tasks_clear_since(&empty_needs, None, 1700000900.0);
        assert_eq!(latched, Some(1700000100.0));
        // Subsequent ticks keep the latched timestamp rather than advancing to `now`.
        assert_eq!(sync_tasks_clear_since(&empty_needs, latched, 1700009999.0), Some(1700000100.0));

        // When a needs item arrives, clear_since resets to None.
        let with_need = json!({
            "projects": [{ "name": "p1", "paused": false }],
            "tasks": [
                { "id": "#3", "project": "p1", "owner": "w1", "state": "asks" }
            ]
        });
        assert_eq!(sync_tasks_clear_since(&with_need, latched, 1700010000.0), None);
    }

    #[test]
    fn usage_fetch_guard_throttles_and_respects_force_and_inflight() {
        let base = Instant::now();
        // In-flight always skips, even on manual force refresh.
        assert!(should_skip_usage_fetch(false, true, None, base));
        assert!(should_skip_usage_fetch(true, true, None, base));

        // Never fetched yet proceeds.
        assert!(!should_skip_usage_fetch(false, false, None, base));

        // Within 15s window skips automatic refresh, but manual force bypasses throttle.
        let within = base + Duration::from_secs(14);
        assert!(should_skip_usage_fetch(false, false, Some(base), within));
        assert!(!should_skip_usage_fetch(true, false, Some(base), within));

        // At or past 15s window allows automatic refresh again.
        let expired = base + Duration::from_secs(15);
        assert!(!should_skip_usage_fetch(false, false, Some(base), expired));
    }
}
