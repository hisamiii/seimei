//! Grouped Agents state transitions, actions, and keyboard-first triage handlers.

use gpui::{Context, KeyDownEvent, Window};

use crate::app::SeimeiApp;
use crate::app::header::RAIL_BREAKPOINT_PX;
use crate::state::Tab;
use crate::views::agents::TriageRow;

impl SeimeiApp {
    fn persist_agent_prefs(&mut self) {
        self.prefs.agents_view = self.state.agents_view.clone();
        self.prefs.agents_collapsed = self.state.agents_collapsed.clone();
        self.runtime.write_prefs(self.data_dir.clone(), self.prefs.clone());
    }

    pub fn set_agents_view(&mut self, view: String, cx: &mut Context<Self>) {
        let normalized = match view.as_str() {
            "swarm" => "swarm",
            "status" => "status",
            _ => "project",
        }
        .to_string();
        if self.state.agents_view == normalized {
            return;
        }
        self.state.agents_view = normalized;
        self.state.agents_stop_menu_open = false;
        self.persist_agent_prefs();
        cx.notify();
    }

    pub fn set_agents_group_open(&mut self, key: String, open: bool, cx: &mut Context<Self>) {
        self.state.agents_collapsed.insert(key, open);
        self.persist_agent_prefs();
        cx.notify();
    }

    pub fn toggle_agent_select(&mut self, key: String, cx: &mut Context<Self>) {
        if self.state.agents_selected.contains(&key) {
            self.state.agents_selected.remove(&key);
            if self.state.agents_selected.is_empty() {
                self.state.agents_selecting = false;
            }
        } else {
            self.state.agents_selected.insert(key);
            self.state.agents_selecting = true;
        }
        self.state.agents_stop_menu_open = false;
        cx.notify();
    }

    pub fn set_agents_selecting(&mut self, on: bool, cx: &mut Context<Self>) {
        self.state.agents_selecting = on;
        if !on {
            self.state.agents_selected.clear();
        }
        self.state.agents_stop_menu_open = false;
        cx.notify();
    }

    pub fn select_agent_keys(&mut self, keys: Vec<String>, cx: &mut Context<Self>) {
        for key in keys {
            self.state.agents_selected.insert(key);
        }
        self.state.agents_selecting = true;
        cx.notify();
    }

    pub fn peek_agent_keys(&mut self, keys: Vec<String>, cx: &mut Context<Self>) {
        for key in keys {
            self.state.agents_peek.insert(key);
        }
        cx.notify();
    }

    pub fn toggle_agent_peek(&mut self, key: String, cx: &mut Context<Self>) {
        if !self.state.agents_peek.remove(&key) {
            self.state.agents_peek.insert(key);
        }
        cx.notify();
    }

    pub fn clear_agent_selection(&mut self, cx: &mut Context<Self>) {
        self.state.agents_selected.clear();
        self.state.agents_selecting = false;
        self.state.agents_stop_menu_open = false;
        cx.notify();
    }

    pub fn stop_worker_id(&mut self, id: String, cx: &mut Context<Self>) {
        let Some(c) = self.client.clone() else { return };
        self.spawn_call(
            cx,
            async move { c.worker_stop(&id).await.map_err(|e| e.to_string()) },
            |app, res, cx| match res {
                Ok(_) => {
                    app.refresh_workers(cx);
                    cx.notify();
                }
                Err(e) => app.show_snack(format!("Stop failed: {e}"), None, cx),
            },
        );
    }

    pub fn stop_session_pid(&mut self, pid: u64, cx: &mut Context<Self>) {
        let Some(c) = self.client.clone() else { return };
        self.spawn_call(cx, async move { c.session_stop(pid).await.map_err(|e| e.to_string()) }, |app, res, cx| {
            match res {
                Ok(_) => cx.notify(),
                Err(e) => app.show_snack(format!("Stop failed: {e}"), None, cx),
            }
        });
    }

    pub fn retry_worker_id(&mut self, id: String, cx: &mut Context<Self>) {
        let Some(c) = self.client.clone() else { return };
        self.spawn_call(cx, async move { c.worker_retry(&id).await.map_err(|e| e.to_string()) }, |app, res, cx| {
            match res {
                Ok(_) => {
                    app.show_snack("Retrying\u{2026}".into(), None, cx);
                    cx.notify();
                }
                Err(e) => app.show_snack(format!("Couldn't retry: {e}"), None, cx),
            }
        });
    }

    pub fn toggle_agent_quiet(&mut self, id: String, quiet: bool, cx: &mut Context<Self>) {
        self.toggle_worker_quiet(id, quiet, cx);
    }

    pub fn set_agent_rows_quiet(&mut self, rows: &[TriageRow], quiet: bool, cx: &mut Context<Self>) {
        let mut any = false;
        for row in rows {
            if let Some(id) = row.worker_id.clone() {
                any = true;
                self.toggle_agent_quiet(id, quiet, cx);
            }
        }
        if any {
            self.show_snack(if quiet { "Quiet on".into() } else { "Quiet off".into() }, None, cx);
        } else {
            self.show_snack("Select a worker to quiet".into(), None, cx);
        }
        cx.notify();
    }

    pub fn stop_triage_rows(&mut self, rows: &[TriageRow], label: &str, cx: &mut Context<Self>) {
        if rows.is_empty() {
            self.show_snack("Nothing to stop".into(), None, cx);
            return;
        }
        let count = rows.len();
        for row in rows {
            if row.is_worker {
                if let Some(id) = row.worker_id.clone() {
                    self.stop_worker_id(id, cx);
                }
            } else if let Some(pid) = row.session_pid {
                self.stop_session_pid(pid, cx);
            }
        }
        self.state.agents_stop_menu_open = false;
        self.show_snack(format!("{label} {count}"), None, cx);
        cx.notify();
    }

    /// Keyboard-first triage for the Agents view when no text input is focused.
    pub fn handle_agents_triage_key(&mut self, ev: &KeyDownEvent, window: &Window, cx: &mut Context<Self>) -> bool {
        if self.state.tab != Tab::Agents
            || self.state.detail.is_some()
            || self.state.agents_show_archived
            || self.state.sheet.is_some()
            || self.state.confirm.is_some()
            || self.state.lightbox.is_some()
            || self.state.palette_open
        {
            return false;
        }
        let width: f32 = window.viewport_size().width.into();
        if width < RAIL_BREAKPOINT_PX && self.state.drawer_open {
            return false;
        }
        let mods = ev.keystroke.modifiers;
        if mods.control || mods.alt || mods.platform || mods.shift {
            return false;
        }
        let key = ev.keystroke.key.clone();
        self.dispatch_agents_triage_key(&key, cx)
    }

    /// Applies one Agents triage key (`j`/`k`/`space`/`q`/`s`/`r`/`p`); returns true when handled.
    pub(crate) fn dispatch_agents_triage_key(&mut self, key: &str, cx: &mut Context<Self>) -> bool {
        if !matches!(key, "j" | "k" | "space" | "q" | "s" | "r" | "p") {
            return false;
        }
        let rows = crate::views::agents::triage_rows(self);
        if rows.is_empty() {
            return false;
        }
        let cur_idx = self.state.agents_focus_key.as_ref().and_then(|k| rows.iter().position(|r| &r.key == k));
        match key {
            "j" => {
                let next = match cur_idx {
                    Some(i) => (i + 1) % rows.len(),
                    None => 0,
                };
                self.state.agents_focus_key = Some(rows[next].key.clone());
                cx.notify();
                true
            }
            "k" => {
                let prev = match cur_idx {
                    Some(i) => {
                        if i == 0 {
                            rows.len() - 1
                        } else {
                            i - 1
                        }
                    }
                    None => rows.len() - 1,
                };
                self.state.agents_focus_key = Some(rows[prev].key.clone());
                cx.notify();
                true
            }
            "space" => {
                let Some(row) = cur_idx.and_then(|i| rows.get(i)).cloned() else { return false };
                self.toggle_agent_peek(row.key, cx);
                true
            }
            "q" => {
                let Some(row) = cur_idx.and_then(|i| rows.get(i)).cloned() else { return false };
                if !row.is_worker {
                    return false;
                }
                let Some(id) = row.worker_id else { return false };
                self.toggle_agent_quiet(id, !row.quiet, cx);
                true
            }
            "s" => {
                let Some(row) = cur_idx.and_then(|i| rows.get(i)).cloned() else { return false };
                if row.state == "done" && row.is_worker {
                    return false;
                }
                self.stop_triage_rows(std::slice::from_ref(&row), "Stopped", cx);
                true
            }
            "r" => {
                let Some(row) = cur_idx.and_then(|i| rows.get(i)).cloned() else { return false };
                if !(row.bad && row.is_worker) {
                    return false;
                }
                let Some(id) = row.worker_id else { return false };
                self.retry_worker_id(id, cx);
                true
            }
            "p" => {
                let keys: Vec<String> = if !self.state.agents_selected.is_empty() {
                    rows.iter().filter(|r| self.state.agents_selected.contains(&r.key)).map(|r| r.key.clone()).collect()
                } else {
                    rows.iter().map(|r| r.key.clone()).collect()
                };
                self.peek_agent_keys(keys, cx);
                true
            }
            _ => false,
        }
    }
}
