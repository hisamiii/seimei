//! Shared M3E Harness Picker and inline Model / Effort / Account cascade.
//! Reads normalized `harnesses.items` entries and never shows `acp:` prefixes or transport names.

use gpui::prelude::*;
use gpui::{Context, Div, ElementId, FontWeight, SharedString, Stateful, div, px};
use seimei_client::format::capitalize_first;
use seimei_client::models::{canonical_harness_id, harness_capability, harness_entries, harness_monogram};
use serde_json::Value;

use crate::app::SeimeiApp;
use crate::assets::{Icon, icon};
use crate::components::widgets::{StyledExt, connected_segmented_button, focus_ring_style};
use crate::motion::{effects_fast, is_reduced_motion, spatial_fast};
use crate::state::UiState;
use crate::theme::{M3Shape, M3Type, SeimeiTheme, state_layer_hover, state_layer_press};

/// Selection emitted by the harness picker and its cascade.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PickerAction {
    Harness(String),
    Model(String),
    Effort(String),
    Account(String),
}

/// Current values for one picker instance.
#[derive(Clone, Debug, Default)]
pub struct PickerValues {
    pub harness: String,
    pub model: String,
    pub effort: String,
    pub account: String,
}

impl PickerValues {
    pub fn with_account(mut self) -> Self {
        if self.account.is_empty() {
            self.account = "auto".into();
        }
        self
    }
}

/// Default model and effort for a harness entry.
pub fn picker_defaults(entry: &Value) -> (String, String) {
    let models: Vec<String> = entry
        .get("models")
        .and_then(Value::as_array)
        .map(|a| a.iter().filter_map(Value::as_str).map(String::from).collect())
        .unwrap_or_default();
    let efforts: Vec<String> = entry
        .get("efforts")
        .and_then(Value::as_array)
        .map(|a| a.iter().filter_map(Value::as_str).map(String::from).collect())
        .unwrap_or_default();
    let default_model = entry.get("default_model").and_then(Value::as_str).unwrap_or("");
    let model = if !default_model.is_empty() && models.iter().any(|m| m == default_model) {
        default_model.to_string()
    } else {
        models.first().cloned().unwrap_or_default()
    };
    let default_effort = entry.get("default_effort").and_then(Value::as_str).unwrap_or("");
    let effort = if !default_effort.is_empty() && efforts.iter().any(|e| e == default_effort) {
        default_effort.to_string()
    } else {
        efforts.first().cloned().unwrap_or_default()
    };
    (model, effort)
}

/// Resolves the entry for a harness id, normalizing legacy `acp:` prefixes.
pub fn find_entry<'a>(entries: &'a [Value], id: &str) -> Option<&'a Value> {
    let clean = canonical_harness_id(id);
    if clean.is_empty() {
        return None;
    }
    entries.iter().find(|e| e.get("id").and_then(Value::as_str) == Some(clean.as_str()))
}

/// Returns the effective ordered picker entries, falling back to the active session harness when the registry is missing.
pub fn effective_entries(state: &UiState) -> Vec<Value> {
    let entries = state.harnesses.as_ref().map(harness_entries).unwrap_or_default();
    if !entries.is_empty() {
        return entries;
    }
    let id = state.session.harness.as_deref().map(canonical_harness_id).unwrap_or_default();
    if id.is_empty() {
        return Vec::new();
    }
    let models: Vec<String> = state.session.model.iter().filter(|m| !m.is_empty()).cloned().collect();
    vec![serde_json::json!({
        "id": id,
        "label": capitalize_first(&id),
        "models": models,
        "default_model": models.first().cloned().unwrap_or_default(),
        "efforts": [],
        "default_effort": "",
        "capabilities": {"effort": false, "steer": false, "compact": false, "usage": true, "account": false, "resume": false}
    })]
}

/// Merges usage-derived harness rows into the registry entries so older servers stay pickable.
pub fn entries_with_usage_fallback(state: &UiState, usage_rows: &[(String, String)]) -> Vec<Value> {
    let mut entries = effective_entries(state);
    for (id, label) in usage_rows {
        let clean = canonical_harness_id(id);
        if clean.is_empty() || find_entry(&entries, &clean).is_some() {
            continue;
        }
        let display = canonical_harness_id(label);
        entries.push(serde_json::json!({
            "id": clean,
            "label": if display.is_empty() { capitalize_first(&clean) } else { display },
            "models": [],
            "default_model": "",
            "efforts": [],
            "default_effort": "",
            "capabilities": {"effort": false, "steer": false, "compact": false, "usage": true, "account": false, "resume": false}
        }));
    }
    entries
}

/// Short effort chip label matching web/chat.js `effortLabel`.
pub fn effort_chip_label(v: &str) -> String {
    match v {
        "medium" => "Med".into(),
        "xhigh" => "XHigh".into(),
        other => capitalize_first(other),
    }
}

/// Case-insensitive subsequence match for the command palette harness filter.
pub fn fuzzy_match(query: &str, candidate: &str) -> bool {
    let q: Vec<char> = query.chars().flat_map(char::to_lowercase).filter(|c| !c.is_whitespace()).collect();
    if q.is_empty() {
        return true;
    }
    let mut qi = 0;
    for c in candidate.chars().flat_map(char::to_lowercase) {
        if c == q[qi] {
            qi += 1;
            if qi == q.len() {
                return true;
            }
        }
    }
    false
}

/// One row in the fuzzy command palette.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PaletteItem {
    pub label: String,
    pub sub: String,
    pub harness: Option<String>,
    pub tab: Option<crate::state::Tab>,
    pub lane: Option<crate::state::ChatLane>,
}

/// Builds the fuzzy-filtered command palette rows: harnesses first, then navigation destinations.
pub fn palette_items(state: &UiState, query: &str) -> Vec<PaletteItem> {
    let mut out = Vec::new();
    for entry in effective_entries(state) {
        let id = entry.get("id").and_then(Value::as_str).unwrap_or("").to_string();
        let label = seimei_client::models::harness_display_label(&entry);
        if !fuzzy_match(query, &label) && !fuzzy_match(query, &id) {
            continue;
        }
        let sub = entry
            .get("default_model")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .map(String::from)
            .or_else(|| {
                entry
                    .get("models")
                    .and_then(Value::as_array)
                    .and_then(|a| a.first())
                    .and_then(Value::as_str)
                    .map(String::from)
            })
            .map(|m| format!("Harness - {m}"))
            .unwrap_or_else(|| "Harness".into());
        out.push(PaletteItem { label, sub, harness: Some(id), tab: None, lane: None });
    }
    let destinations: [(&str, crate::state::Tab, Option<crate::state::ChatLane>); 10] = [
        ("Go to Chat", crate::state::Tab::Chat, Some(crate::state::ChatLane::Chat)),
        ("Go to Projects", crate::state::Tab::Threads, None),
        ("Go to Agents", crate::state::Tab::Agents, None),
        ("Go to Tasks", crate::state::Tab::Chat, Some(crate::state::ChatLane::Tasks)),
        ("Go to Trajectory", crate::state::Tab::Chat, Some(crate::state::ChatLane::Trajectory)),
        ("Go to Search", crate::state::Tab::Search, None),
        ("Go to Watches", crate::state::Tab::Watches, None),
        ("Go to Files", crate::state::Tab::Files, None),
        ("Go to Usage", crate::state::Tab::Usage, None),
        ("Go to Settings", crate::state::Tab::Settings, None),
    ];
    for (label, tab, lane) in destinations {
        if !fuzzy_match(query, label) {
            continue;
        }
        out.push(PaletteItem {
            label: label.to_string(),
            sub: if lane.is_some() || tab == crate::state::Tab::Chat {
                "Navigate".into()
            } else {
                "Destinations".into()
            },
            harness: None,
            tab: Some(tab),
            lane,
        });
    }
    out
}

fn chip_button(id: ElementId, label: String, on: bool, theme: &SeimeiTheme) -> Stateful<Div> {
    let bg = if on { theme.primary } else { theme.container };
    let fg = if on { theme.on_primary } else { theme.text_2 };
    let el = div()
        .id(id)
        .min_h(px(40.0))
        .px(px(14.0))
        .rounded(px(if on { 20.0 } else { 12.0 }))
        .bg(bg)
        .text_color(fg)
        .row(5.0)
        .cursor_pointer()
        .focus_visible(|s| focus_ring_style(s, theme))
        .child(M3Type::LABEL_MD.apply(div().font_weight(FontWeight::MEDIUM)).child(label));
    let el = if on { el.child(icon(Icon::Check, 14.0, fg)) } else { el };
    let hover = state_layer_hover(fg, bg);
    let press = state_layer_press(fg, bg);
    if is_reduced_motion() {
        el.hover(move |s| s.bg(hover)).active(move |s| s.bg(press))
    } else {
        el.hover(move |s| s.bg(hover))
            .active(move |s| s.bg(press))
            .transitions(|tr| tr.rounded(spatial_fast()).bg(effects_fast()))
    }
}

/// Shared Harness Picker: connected group for <=3 harnesses, scrollable cards for >=4, plus cascade.
#[allow(clippy::too_many_arguments)]
pub fn render_harness_picker<F>(
    app: &SeimeiApp,
    entries: &[Value],
    values: &PickerValues,
    show_cascade: bool,
    show_account: bool,
    id_prefix: &'static str,
    _aria_label: &'static str,
    cx: &mut Context<SeimeiApp>,
    on_action: F,
) -> Div
where
    F: Fn(&mut SeimeiApp, PickerAction, &mut Context<SeimeiApp>) + Clone + 'static,
{
    let t = &app.theme;
    if entries.is_empty() {
        return div();
    }
    let clean_value = canonical_harness_id(&values.harness);
    let mut current = find_entry(entries, &clean_value).cloned();
    if current.is_none() {
        current = app.state.harnesses.as_ref().and_then(|h| {
            seimei_client::models::harness_default_id(h).and_then(|id| find_entry(entries, &id).cloned())
        });
    }
    let current = current.unwrap_or_else(|| entries[0].clone());
    let selected_id = current.get("id").and_then(Value::as_str).unwrap_or("").to_string();

    let mut wrap = div().w_full().flex().flex_col().gap(px(10.0)).min_w_0();

    if entries.len() <= 3 {
        let mut group = div().w_full().flex().gap(px(2.0));
        for (idx, entry) in entries.iter().enumerate() {
            let eid = entry.get("id").and_then(Value::as_str).unwrap_or("").to_string();
            let label = seimei_client::models::harness_display_label(entry);
            let selected = eid == selected_id;
            let btn_id = format!("{id_prefix}-harness-{eid}");
            let cb = on_action.clone();
            let pick = eid.clone();
            group = group.child(
                connected_segmented_button(
                    ElementId::Name(SharedString::from(btn_id)),
                    label,
                    idx,
                    entries.len(),
                    selected,
                    true,
                    t.container,
                    t,
                )
                .on_click(cx.listener(move |app, _, _, cx| {
                    if !selected {
                        cb(app, PickerAction::Harness(pick.clone()), cx);
                    }
                })),
            );
        }
        wrap = wrap.child(group);
    } else {
        let mut cards = div()
            .id(ElementId::Name(SharedString::from(format!("{id_prefix}-harness-cards"))))
            .w_full()
            .flex()
            .gap(px(8.0))
            .overflow_x_scroll();
        for entry in entries {
            let eid = entry.get("id").and_then(Value::as_str).unwrap_or("").to_string();
            let label = seimei_client::models::harness_display_label(entry);
            let selected = eid == selected_id;
            let sub = entry
                .get("default_model")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .map(String::from)
                .or_else(|| {
                    entry
                        .get("models")
                        .and_then(Value::as_array)
                        .and_then(|a| a.first())
                        .and_then(Value::as_str)
                        .map(String::from)
                })
                .unwrap_or_else(|| "default".into());
            let bg = if selected { t.primary_container } else { t.container };
            let fg = if selected { t.on_primary_container } else { t.text };
            let badge_bg = if selected { t.primary } else { t.container_high };
            let badge_fg = if selected { t.on_primary } else { t.text_2 };
            let radius = if selected { 24.0 } else { 16.0 };
            let hover = state_layer_hover(fg, bg);
            let press = state_layer_press(fg, bg);
            let cb = on_action.clone();
            let pick = eid.clone();
            let card_id = format!("{id_prefix}-harness-card-{eid}");
            let mut card = div()
                .id(ElementId::Name(SharedString::from(card_id)))
                .flex_none()
                .min_w(px(108.0))
                .min_h(px(56.0))
                .px(px(12.0))
                .py(px(8.0))
                .rounded(px(radius))
                .bg(bg)
                .text_color(fg)
                .row(10.0)
                .cursor_pointer()
                .focus_visible(|s| focus_ring_style(s, t))
                .hover(move |s| s.bg(hover))
                .active(move |s| {
                    let s = s.bg(press);
                    if is_reduced_motion() { s } else { s.rounded(px(M3Shape::MD)) }
                })
                .on_click(cx.listener(move |app, _, _, cx| {
                    if !selected {
                        cb(app, PickerAction::Harness(pick.clone()), cx);
                    }
                }))
                .child(
                    div().size(px(28.0)).flex_none().rounded(px(M3Shape::SM)).bg(badge_bg).flex_center().child(
                        M3Type::LABEL_SM
                            .apply(div().text_color(badge_fg).font_weight(FontWeight::BOLD))
                            .child(harness_monogram(&label)),
                    ),
                )
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(1.0))
                        .min_w_0()
                        .child(
                            M3Type::LABEL_LG
                                .apply(div().text_color(fg).font_weight(FontWeight::SEMIBOLD).truncate())
                                .child(label),
                        )
                        .child(
                            M3Type::LABEL_SM
                                .apply(div().text_color(if selected { fg } else { t.text_3 }).truncate())
                                .child(sub),
                        ),
                );
            if !is_reduced_motion() {
                card = card.transitions(|tr| tr.rounded(spatial_fast()).bg(effects_fast()));
            }
            cards = cards.child(card);
        }
        wrap = wrap.child(cards);
    }

    if !show_cascade {
        return wrap;
    }

    let models: Vec<String> = current
        .get("models")
        .and_then(Value::as_array)
        .map(|a| a.iter().filter_map(Value::as_str).map(String::from).collect())
        .unwrap_or_default();
    let efforts: Vec<String> = current
        .get("efforts")
        .and_then(Value::as_array)
        .map(|a| a.iter().filter_map(Value::as_str).map(String::from).collect())
        .unwrap_or_default();
    let account_cap = harness_capability(&current, "account");
    let account_visible = account_cap && show_account;
    if models.is_empty() && efforts.is_empty() && !account_visible {
        return wrap;
    }

    let (default_model, default_effort) = picker_defaults(&current);
    let cur_model = if models.contains(&values.model) {
        values.model.clone()
    } else if default_model.is_empty() {
        String::new()
    } else {
        default_model
    };
    let cur_effort = if efforts.contains(&values.effort) {
        values.effort.clone()
    } else if default_effort.is_empty() {
        String::new()
    } else {
        default_effort
    };
    let cur_account = if values.account.trim().is_empty() { "auto".to_string() } else { values.account.clone() };

    let mut cascade = div()
        .w_full()
        .p(px(10.0))
        .rounded(px(M3Shape::LG))
        .bg(t.container_high)
        .flex()
        .flex_col()
        .gap(px(10.0))
        .min_w_0();

    if !models.is_empty() {
        let mut chips = div().w_full().flex().flex_wrap().gap(px(6.0));
        for m in &models {
            let on = *m == cur_model;
            let cb = on_action.clone();
            let pick = m.clone();
            let id = format!("{id_prefix}-model-{m}");
            chips = chips.child(chip_button(ElementId::Name(SharedString::from(id)), m.clone(), on, t).on_click(
                cx.listener(move |app, _, _, cx| {
                    cb(app, PickerAction::Model(pick.clone()), cx);
                }),
            ));
        }
        cascade = cascade.child(M3Type::LABEL_MD.apply(div().text_color(t.text_3)).child("Model")).child(chips);
    }

    if !efforts.is_empty() {
        let mut group = div().w_full().flex().gap(px(2.0));
        for (idx, e) in efforts.iter().enumerate() {
            let on = *e == cur_effort;
            let cb = on_action.clone();
            let pick = e.clone();
            let id = format!("{id_prefix}-effort-{e}");
            group = group.child(
                connected_segmented_button(
                    ElementId::Name(SharedString::from(id)),
                    effort_chip_label(e),
                    idx,
                    efforts.len(),
                    on,
                    true,
                    t.container,
                    t,
                )
                .on_click(cx.listener(move |app, _, _, cx| {
                    cb(app, PickerAction::Effort(pick.clone()), cx);
                })),
            );
        }
        cascade = cascade.child(M3Type::LABEL_MD.apply(div().text_color(t.text_3)).child("Effort")).child(group);
    }

    if account_visible {
        let accounts = app.state.harness_accounts.get(&selected_id).cloned().unwrap_or_default();
        let current_label = if cur_account == "auto" {
            "Auto (best quota)".to_string()
        } else {
            accounts
                .iter()
                .find(|a| a.id == cur_account)
                .map(|a| a.display_label().to_string())
                .unwrap_or_else(|| cur_account.clone())
        };
        let menu_open = app.state.account_menu.as_deref() == Some(id_prefix);
        let toggle_id = format!("{id_prefix}-account-toggle");
        let toggle = div()
            .id(ElementId::Name(SharedString::from(toggle_id)))
            .w_full()
            .min_h(px(48.0))
            .px(px(14.0))
            .rounded(px(M3Shape::MD))
            .bg(t.container)
            .row(8.0)
            .cursor_pointer()
            .focus_visible(|s| focus_ring_style(s, t))
            .on_click(cx.listener(move |app, _, _, cx| {
                app.state.account_menu = if app.state.account_menu.as_deref() == Some(id_prefix) {
                    None
                } else {
                    Some(id_prefix.to_string())
                };
                cx.notify();
            }))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .child(M3Type::BODY_MD.apply(div().text_color(t.text).truncate()).child(current_label))
                    .child(M3Type::LABEL_SM.apply(div().text_color(t.text_3).truncate()).child(
                        if accounts.is_empty() {
                            "account_command".to_string()
                        } else {
                            format!(
                                "{} {} from account_command",
                                accounts.len(),
                                if accounts.len() == 1 { "account" } else { "accounts" }
                            )
                        },
                    )),
            )
            .child(icon(Icon::ChevronDown, 18.0, t.text_3));
        let mut account_col = div()
            .w_full()
            .flex()
            .flex_col()
            .gap(px(4.0))
            .child(M3Type::LABEL_MD.apply(div().text_color(t.text_3)).child("Account"))
            .child(toggle);
        if menu_open {
            let mut menu =
                div().w_full().flex().flex_col().gap(px(2.0)).p(px(4.0)).rounded(px(M3Shape::MD)).bg(t.container);
            let auto_cb = on_action.clone();
            menu = menu.child(
                chip_button(
                    ElementId::Name(SharedString::from(format!("{id_prefix}-account-auto"))),
                    "Auto (best quota)".into(),
                    cur_account == "auto",
                    t,
                )
                .w_full()
                .on_click(cx.listener(move |app, _, _, cx| {
                    app.state.account_menu = None;
                    auto_cb(app, PickerAction::Account("auto".into()), cx);
                })),
            );
            for a in &accounts {
                let id_str = a.id.clone();
                let cb = on_action.clone();
                let on = cur_account == a.id;
                menu = menu.child(
                    chip_button(
                        ElementId::Name(SharedString::from(format!("{id_prefix}-account-{}", a.id))),
                        a.display_label().to_string(),
                        on,
                        t,
                    )
                    .w_full()
                    .on_click(cx.listener(move |app, _, _, cx| {
                        app.state.account_menu = None;
                        cb(app, PickerAction::Account(id_str.clone()), cx);
                    })),
                );
            }
            account_col = account_col.child(menu);
        }
        cascade = cascade.child(account_col);
    }

    wrap.child(cascade)
}

/// Applies a picker selection to a `PickerValues`, resetting model/effort/account when the harness changes.
pub fn apply_picker_action(state: &UiState, values: &mut PickerValues, action: PickerAction) -> Option<String> {
    match action {
        PickerAction::Harness(id) => {
            let clean = canonical_harness_id(&id);
            values.harness = clean.clone();
            let entries = effective_entries(state);
            if let Some(entry) = find_entry(&entries, &clean) {
                let (model, effort) = picker_defaults(entry);
                values.model = model;
                values.effort = effort;
            } else {
                values.model.clear();
                values.effort.clear();
            }
            values.account = "auto".into();
            Some(clean)
        }
        PickerAction::Model(m) => {
            values.model = m;
            None
        }
        PickerAction::Effort(e) => {
            values.effort = e;
            None
        }
        PickerAction::Account(a) => {
            values.account = a;
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn fuzzy_filter_matches_labels_and_ids_in_order() {
        assert!(fuzzy_match("", "Alpha"));
        assert!(fuzzy_match("alp", "Alpha"));
        assert!(fuzzy_match("aMa", "Gamma"));
        assert!(!fuzzy_match("zzz", "Gamma"));
    }

    #[test]
    fn cascade_actions_reset_and_track_model_effort_account() {
        let state = UiState {
            harnesses: Some(json!({
                "default": "alpha",
                "items": [
                    {"id": "alpha", "label": "Alpha", "models": ["m1", "m2"], "default_model": "m1",
                     "efforts": ["low", "high"], "default_effort": "low",
                     "capabilities": {"effort": true, "account": false}},
                    {"id": "acp:beta", "label": "acp:Beta", "models": ["b1"], "default_model": "b1",
                     "efforts": ["high"], "default_effort": "high",
                     "capabilities": {"effort": true, "account": true}}
                ]
            })),
            ..Default::default()
        };
        let mut values =
            PickerValues { harness: "alpha".into(), model: "m2".into(), effort: "high".into(), account: "work".into() }
                .with_account();
        assert_eq!(
            apply_picker_action(&state, &mut values, PickerAction::Harness("acp:beta".into())),
            Some("beta".into())
        );
        assert_eq!(
            (values.harness.as_str(), values.model.as_str(), values.effort.as_str(), values.account.as_str()),
            ("beta", "b1", "high", "auto")
        );
        assert_eq!(apply_picker_action(&state, &mut values, PickerAction::Model("b2".into())), None);
        apply_picker_action(&state, &mut values, PickerAction::Effort("low".into()));
        apply_picker_action(&state, &mut values, PickerAction::Account("work".into()));
        assert_eq!((values.model.as_str(), values.effort.as_str(), values.account.as_str()), ("b2", "low", "work"));
        let entries = effective_entries(&state);
        let beta = find_entry(&entries, "beta").unwrap();
        assert!(harness_capability(beta, "account"));
        assert_eq!(seimei_client::models::harness_display_label(beta), "Beta");
    }

    #[test]
    fn picker_defaults_resolve_models_and_efforts() {
        let entry = json!({"models": ["opus", "sonnet"], "default_model": "sonnet", "efforts": ["low", "high"], "default_effort": "high"});
        assert_eq!(picker_defaults(&entry), ("sonnet".into(), "high".into()));
        let fallback = json!({"models": ["m1"], "default_model": "missing", "efforts": ["e1"], "default_effort": ""});
        assert_eq!(picker_defaults(&fallback), ("m1".into(), "e1".into()));
    }

    #[test]
    fn palette_items_filter_harnesses_fuzzily_then_destinations() {
        let state = UiState {
            harnesses: Some(json!({"default": "alpha", "items": [
                {"id": "alpha", "label": "Alpha", "models": ["m1"], "efforts": [], "capabilities": {"account": false}},
                {"id": "beta", "label": "Beta", "models": ["m2"], "efforts": [], "capabilities": {"account": true}}
            ]})),
            ..Default::default()
        };
        let items = palette_items(&state, "al");
        assert!(items.iter().any(|i| i.harness.as_deref() == Some("alpha")));
        assert!(
            items.iter().all(|i| fuzzy_match("al", &i.label) || fuzzy_match("al", i.harness.as_deref().unwrap_or("")))
        );
        let narrow = palette_items(&state, "bet");
        assert_eq!(narrow[0].harness.as_deref(), Some("beta"));
        let nav = palette_items(&state, "agents");
        assert!(nav.iter().any(|i| i.tab == Some(crate::state::Tab::Agents)));
        let all = palette_items(&state, "");
        assert!(all.first().and_then(|i| i.harness.as_deref()).is_some());
        assert!(all.iter().any(|i| i.label == "Go to Settings"));
    }
}
