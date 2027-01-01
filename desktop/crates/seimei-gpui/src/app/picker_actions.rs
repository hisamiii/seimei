//! Harness picker state transitions, account fetching, and shared cascade helpers.

use gpui::{Context, Focusable, Window};
use seimei_client::models::{canonical_harness_id, harness_capability};
use serde_json::json;

use crate::app::SeimeiApp;
use crate::components::harness_picker::{
    PickerAction, PickerValues, apply_picker_action, effective_entries, find_entry, picker_defaults,
};

impl SeimeiApp {
    /// Fetches `GET /api/harnesses/{id}/accounts` once per harness and caches the rows in state.
    pub fn ensure_harness_accounts(&mut self, id: &str, cx: &mut Context<Self>) {
        let clean = canonical_harness_id(id);
        if clean.is_empty()
            || self.state.harness_accounts.contains_key(&clean)
            || self.state.harness_accounts_loading.contains(&clean)
        {
            return;
        }
        let Some(c) = self.client.clone() else { return };
        self.state.harness_accounts_loading.insert(clean.clone());
        let key = clean.clone();
        let req_key = clean.clone();
        self.spawn_call(
            cx,
            async move { c.harness_accounts(&req_key).await.map_err(|e| e.to_string()) },
            move |app, res, cx| {
                app.state.harness_accounts_loading.remove(&clean);
                match res {
                    Ok(rows) => {
                        app.state.harness_accounts.insert(key.clone(), rows);
                        cx.notify();
                    }
                    Err(_) => {
                        app.state.harness_accounts.entry(key.clone()).or_default();
                    }
                }
            },
        );
    }

    /// Eagerly loads account lists for every harness that advertises an account helper.
    pub fn preload_harness_accounts(&mut self, cx: &mut Context<Self>) {
        let entries = effective_entries(&self.state);
        for entry in entries {
            if !harness_capability(&entry, "account") {
                continue;
            }
            let Some(id) = entry.get("id").and_then(|v| v.as_str()) else { continue };
            self.ensure_harness_accounts(id, cx);
        }
    }

    /// Returns the currently selected summon harness, falling back to the registry default or session harness.
    pub fn default_summon_harness(&self) -> String {
        if let Some(id) = self.prefs.summon_harness.as_deref().map(canonical_harness_id).filter(|s| !s.is_empty()) {
            return id;
        }
        self.state
            .harnesses
            .as_ref()
            .and_then(seimei_client::models::harness_thread_id)
            .or_else(|| self.state.session.harness.clone())
            .map(|h| canonical_harness_id(&h))
            .unwrap_or_default()
    }

    /// Applies a picker action to the MakeShikigami / Summon sheet.
    pub fn apply_summon_picker(&mut self, action: PickerAction, cx: &mut Context<Self>) {
        let Some(d) = &self.state.detail else { return };
        let mut values = PickerValues {
            harness: d.shikigami_harness.clone(),
            model: d.shikigami_model.clone(),
            effort: d.shikigami_effort.clone(),
            account: d.shikigami_account.clone(),
        }
        .with_account();
        let changed = apply_picker_action(&self.state, &mut values, action);
        if let Some(d) = &mut self.state.detail {
            d.shikigami_harness = values.harness;
            d.shikigami_model = values.model;
            d.shikigami_effort = values.effort;
            d.shikigami_account = values.account;
        }
        if let Some(id) = changed {
            self.ensure_harness_accounts(&id, cx);
        }
        cx.notify();
    }

    /// Applies a picker action to the Usage harness selector.
    pub fn apply_usage_picker(&mut self, action: PickerAction, cx: &mut Context<Self>) {
        let mut values = PickerValues {
            harness: self.state.usage_harness.clone(),
            model: self.state.usage_picker_model.clone(),
            effort: self.state.usage_picker_effort.clone(),
            account: self.state.usage_picker_account.clone(),
        }
        .with_account();
        let previous = canonical_harness_id(&values.harness);
        let changed = apply_picker_action(&self.state, &mut values, action);
        self.state.usage_picker_model = values.model;
        self.state.usage_picker_effort = values.effort;
        self.state.usage_picker_account = values.account;
        if let Some(id) = changed {
            self.ensure_harness_accounts(&id, cx);
            if id != previous {
                self.set_usage_harness(id.to_string(), cx);
            }
        }
        cx.notify();
    }

    /// Applies a picker action to the dispatcher harness cascade in server config.
    pub fn apply_config_dispatcher_picker(&mut self, action: PickerAction, cx: &mut Context<Self>) {
        let mut values = PickerValues {
            harness: self.state.config_form_draft["dispatcher"]["harness"].as_str().unwrap_or("").to_string(),
            model: self.state.config_form_draft["dispatcher"]["model"].as_str().unwrap_or("").to_string(),
            effort: self.state.config_form_draft["dispatcher"]["effort"].as_str().unwrap_or("").to_string(),
            account: self.state.config_form_draft["dispatcher"]["account"].as_str().unwrap_or("auto").to_string(),
        }
        .with_account();
        let changed = apply_picker_action(&self.state, &mut values, action);
        if let Some(d) = self.state.config_form_draft.as_object_mut() {
            let dispatcher = d.entry("dispatcher".to_string()).or_insert_with(|| json!({}));
            if let Some(obj) = dispatcher.as_object_mut() {
                obj.insert("harness".into(), json!(values.harness));
                obj.insert("model".into(), json!(values.model));
                obj.insert("effort".into(), json!(values.effort));
            }
        }
        if let Some(id) = changed {
            self.ensure_harness_accounts(&id, cx);
        }
        self.state.config_dirty = true;
        self.state.config_status_msg = None;
        cx.notify();
    }

    /// Applies a picker action to the worker default harness field in server config.
    pub fn apply_config_workers_picker(&mut self, action: PickerAction, cx: &mut Context<Self>) {
        if let PickerAction::Harness(id) = action {
            let clean = canonical_harness_id(&id);
            if let Some(d) = self.state.config_form_draft.as_object_mut() {
                let workers = d.entry("workers".to_string()).or_insert_with(|| json!({}));
                if let Some(obj) = workers.as_object_mut() {
                    obj.insert("harness".into(), json!(clean));
                }
            }
            self.state.config_dirty = true;
            self.state.config_status_msg = None;
            cx.notify();
        }
    }

    /// Initializes the summon picker state from the open detail metadata and harness defaults.
    pub fn reset_summon_picker(&mut self, meta: &serde_json::Value, cx: &mut Context<Self>) {
        let entries = effective_entries(&self.state);
        let meta_harness =
            meta.get("harness").and_then(|v| v.as_str()).map(canonical_harness_id).filter(|s| !s.is_empty());
        let mut id = meta_harness
            .or_else(|| self.prefs.summon_harness.clone().map(|s| canonical_harness_id(&s)))
            .unwrap_or_else(|| self.default_summon_harness());
        if find_entry(&entries, &id).is_none() {
            id = entries
                .first()
                .and_then(|e| e.get("id").and_then(|v| v.as_str()).map(String::from))
                .unwrap_or_default();
        }
        let (model, effort) = find_entry(&entries, &id).map(picker_defaults).unwrap_or_default();
        let meta_model = meta.get("model").and_then(|v| v.as_str()).unwrap_or("");
        let model = if !meta_model.is_empty()
            && find_entry(&entries, &id).is_some_and(|e| {
                e.get("models")
                    .and_then(|v| v.as_array())
                    .is_some_and(|a| a.iter().any(|m| m.as_str() == Some(meta_model)))
            }) {
            meta_model.to_string()
        } else {
            model
        };
        if let Some(d) = &mut self.state.detail {
            d.shikigami_harness = id.clone();
            d.shikigami_model = model;
            d.shikigami_effort = effort;
            d.shikigami_account = "auto".into();
            d.shikigami_submitting = false;
        }
        if !id.is_empty() {
            self.ensure_harness_accounts(&id, cx);
        }
    }

    /// Sets the preferred summon harness from the command palette and persists the preference.
    pub fn select_palette_harness(&mut self, id: String, cx: &mut Context<Self>) {
        let clean = canonical_harness_id(&id);
        if clean.is_empty() {
            return;
        }
        self.prefs.summon_harness = Some(clean.clone());
        self.runtime.write_prefs(self.data_dir.clone(), self.prefs.clone());
        self.ensure_harness_accounts(&clean, cx);
        let entries = effective_entries(&self.state);
        let label = find_entry(&entries, &clean).map(seimei_client::models::harness_display_label).unwrap_or(clean);
        self.state.palette_open = false;
        self.state.palette_active = 0;
        self.show_snack(format!("Harness set to {label}"), None, cx);
        cx.notify();
    }

    /// Opens the command palette and focuses its fuzzy filter input.
    pub fn open_command_palette(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.state.palette_open = true;
        self.state.palette_active = 0;
        self.state.account_menu = None;
        self.state.agents_stop_menu_open = false;
        self.palette_input.update(cx, |i, cx| i.clear(cx));
        self.preload_harness_accounts(cx);
        let fh = self.palette_input.read(cx).focus_handle(cx);
        window.focus(&fh, cx);
        cx.notify();
    }

    pub fn close_command_palette(&mut self, cx: &mut Context<Self>) {
        self.state.palette_open = false;
        self.state.palette_active = 0;
        cx.notify();
    }

    pub fn move_palette_active(&mut self, delta: isize, cx: &mut Context<Self>) {
        let query = self.palette_input.read(cx).value().to_string();
        let n = crate::components::harness_picker::palette_items(&self.state, &query).len();
        if n == 0 {
            self.state.palette_active = 0;
        } else {
            let cur = self.state.palette_active.min(n - 1) as isize;
            self.state.palette_active = (cur + delta).rem_euclid(n as isize) as usize;
        }
        cx.notify();
    }

    pub fn activate_palette_item(
        &mut self,
        item: crate::components::harness_picker::PaletteItem,
        cx: &mut Context<Self>,
    ) {
        if let Some(id) = item.harness {
            self.select_palette_harness(id, cx);
            return;
        }
        self.state.palette_open = false;
        self.state.palette_active = 0;
        if let Some(lane) = item.lane {
            self.navigate_chat_lane(lane, cx);
        } else if let Some(tab) = item.tab {
            self.navigate_tab(tab, cx);
        }
        cx.notify();
    }

    pub fn activate_palette_active(&mut self, cx: &mut Context<Self>) {
        let query = self.palette_input.read(cx).value().to_string();
        let items = crate::components::harness_picker::palette_items(&self.state, &query);
        if items.is_empty() {
            return;
        }
        let idx = self.state.palette_active.min(items.len() - 1);
        self.activate_palette_item(items[idx].clone(), cx);
    }
}
