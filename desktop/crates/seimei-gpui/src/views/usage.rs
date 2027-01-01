//! Usage dashboard (Harness picker, Quota pools, Agents & sessions, API-equivalent, Cache)
//! matching web/usage.js and web/style.css.

use gpui::prelude::*;
use gpui::{Context, Div, ElementId, FontWeight, SharedString, Styled, div, px};
use seimei_client::format::{
    clock_local, fmt_pct, fmt_saved_usd, fmt_tokens, fmt_usd, home_path, human_model, now_secs, phase_ms,
    reset_clock_local, shape_of, since_date_local, since_day_local, usage_duration,
};
use serde_json::Value;

use super::{
    apply_ugrp_btn_radii, apply_ugrp_seg_radii, apply_ugrp_seg_stateful, error_text as u_error_text, icon_tile,
    icon_tile_round, page_scroll, scope_toggle, status_card, tone_text, ugrp_seg_radii, warn_text as u_warn_text,
};
use crate::app::SeimeiApp;
use crate::assets::{Icon, icon};
use crate::components::widgets::{focus_ring_style, segmented_button};
use crate::motion::{effects_fast, is_reduced_motion, spatial_fast};
use crate::shapes::{animated_chevron, shaped_badge, usage_quota_bar};
use crate::state::Tab;
use crate::theme::{
    AlphaExt, M3Shape, M3Type, SeimeiTheme, mono_font, state_layer_hover, state_layer_press, tabular_font,
};

const STALE_SEC: f64 = 15.0 * 60.0;
const SESSION_LIMIT: usize = 5;
const NARROW_GRID_BREAKPOINT_PX: f32 = 390.0;

fn harness_label(key: &str, entry: Option<&Value>) -> String {
    entry.and_then(|v| v["title"].as_str()).filter(|s| !s.is_empty()).map(String::from).unwrap_or_else(|| match key {
        "claude" => "Claude".into(),
        "agy" => "Antigravity".into(),
        "codex" => "Codex".into(),
        other => human_model(other),
    })
}

/// Collects harnesses in server key order across usage, usage_today, and cost payloads.
fn collect_harnesses(usage: Option<&Value>, today: Option<&Value>, cost: Option<&Value>) -> Vec<(String, String)> {
    let mut harnesses: Vec<(String, String)> = Vec::new();
    let mut push_map = |val: Option<&Value>| {
        if let Some(map) = val.and_then(Value::as_object) {
            for (k, v) in map {
                if !harnesses.iter().any(|(hk, _)| hk == k) {
                    harnesses.push((k.clone(), harness_label(k, Some(v))));
                }
            }
        }
    };
    if let Some(u) = usage {
        push_map(u.get("by_harness"));
    }
    if let Some(ut) = today {
        push_map(ut.get("by_harness"));
    }
    if let Some(c) = cost {
        push_map(c.get("by_harness"));
    }
    if let Some(ut) = today {
        push_map(ut.get("harnesses"));
    }
    if let Some(c) = cost
        && let Some(h) = c["harness"].as_str().filter(|s| !s.is_empty())
        && c["all"]["messages"].as_u64().unwrap_or(0) > 0
        && !harnesses.iter().any(|(hk, _)| hk == h)
    {
        harnesses.push((h.to_string(), harness_label(h, None)));
    }
    if harnesses.is_empty()
        && let Some(u) = usage
        && let Some(h) = u["primary"].as_str().or_else(|| u["harness"].as_str()).filter(|s| !s.is_empty())
    {
        harnesses.push((h.to_string(), harness_label(h, None)));
    }
    harnesses
}

/// Selects the active harness matching web/usage.js: user choice if valid, else server primary, else first ordered key.
fn select_active_harness(harnesses: &[(String, String)], user_choice: &str, usage: Option<&Value>) -> String {
    if !user_choice.is_empty() && harnesses.iter().any(|(k, _)| k == user_choice) {
        return user_choice.to_string();
    }
    if let Some(u) = usage
        && let Some(primary) = u["primary"].as_str().or_else(|| u["harness"].as_str())
        && harnesses.iter().any(|(k, _)| k == primary)
    {
        return primary.to_string();
    }
    harnesses.first().map(|(k, _)| k.clone()).unwrap_or_default()
}

/// Resolves per-harness week label (`"Quota week"` vs `"7 days"`) matching `weekLabelFor` in web/usage.js.
fn week_label_for(usage: Option<&Value>, today: Option<&Value>, cost: Option<&Value>, harness: &str) -> String {
    today
        .and_then(|v| v["by_harness"].get(harness))
        .and_then(|h| h["week_label"].as_str())
        .or_else(|| cost.and_then(|v| v["by_harness"].get(harness)).and_then(|h| h["week_label"].as_str()))
        .or_else(|| usage.and_then(|v| v["by_harness"].get(harness)).and_then(|h| h["week_label"].as_str()))
        .filter(|s| !s.is_empty())
        .unwrap_or("7 days")
        .to_string()
}

/// Looks up quota info strictly for `selected` without falling back to another harness's top-level windows.
fn quota_info_for<'a>(usage: &'a Value, selected: &str) -> Option<&'a Value> {
    if let Some(by) = usage["by_harness"].as_object()
        && !by.is_empty()
    {
        return by.get(selected);
    }
    if usage["windows"].as_object().is_some() {
        let key = usage["harness"].as_str().unwrap_or("");
        return (key == selected).then_some(usage);
    }
    None
}

/// Looks up cost/cache info strictly for `selected` without falling back to another harness's root cost payload.
fn cost_info_for<'a>(cost_root: &'a Value, selected: &str) -> Option<&'a Value> {
    if let Some(entry) = cost_root["by_harness"].get(selected) {
        return Some(entry);
    }
    (cost_root["harness"].as_str() == Some(selected)).then_some(cost_root)
}

fn sessions_for<'a>(today: &'a Value, harness: &str, week: bool) -> Vec<&'a Value> {
    if let Some(bh) = today["by_harness"].get(harness) {
        bh[if week { "week" } else { "day" }].as_array().map(|arr| arr.iter().collect()).unwrap_or_default()
    } else if !week {
        today["sessions"]
            .as_array()
            .map(|arr| arr.iter().filter(|r| harness.is_empty() || r["harness"].as_str() == Some(harness)).collect())
            .unwrap_or_default()
    } else {
        Vec::new()
    }
}

/// Renders the Usage view with responsive 2-column vs 4-column detail grids at `<= 390px`.
pub fn render_usage_responsive(app: &SeimeiApp, viewport_width: f32, cx: &mut Context<SeimeiApp>) -> impl IntoElement {
    let t = &app.theme;
    let narrow = viewport_width <= NARROW_GRID_BREAKPOINT_PX;
    let mut content = div().w_full().max_w(px(720.0)).mx_auto().flex().flex_col().gap(px(24.0));

    let harnesses =
        collect_harnesses(app.state.usage.as_ref(), app.state.usage_today.as_ref(), app.state.cost.as_ref());
    let selected = select_active_harness(&harnesses, &app.state.usage_harness, app.state.usage.as_ref());
    let week_label =
        week_label_for(app.state.usage.as_ref(), app.state.usage_today.as_ref(), app.state.cost.as_ref(), &selected);

    if harnesses.len() > 1 {
        let mut picker = div().w_full().flex().gap(px(2.0));
        for (i, (h, label)) in harnesses.iter().enumerate() {
            let h_click = h.clone();
            picker = picker.child(
                segmented_button(
                    ElementId::Name(SharedString::from(format!("uh-{h}"))),
                    label.clone(),
                    i,
                    harnesses.len(),
                    h == &selected,
                    t.container,
                    t,
                )
                .on_click(cx.listener(move |app, _, _, cx| {
                    app.set_usage_harness(h_click.clone(), cx);
                })),
            );
        }
        content = content.child(picker);
    }

    // 1. Quota pools (never blocks the rest of the page).
    let h_obj = app.state.usage.as_ref().and_then(|u| quota_info_for(u, &selected));
    content = content.child(render_quota_section(app, h_obj, &selected, cx));

    // 2. Agents & sessions section.
    content = content.child(render_agents_sessions_section(app, &selected, &week_label, narrow, cx));

    // 3. API-equivalent & 4. Cache sections (strictly per selected harness; hidden when absent).
    if let Some(cost_root) = &app.state.cost {
        if let Some(hc) = cost_info_for(cost_root, &selected) {
            if hc["all"]["messages"].as_u64().unwrap_or(0) > 0 {
                content = content.child(render_api_equivalent_section(app, cost_root, hc, cx));
            }
            if hc["cache"].is_object() {
                content = content.child(render_cache_section(app, hc, &selected, &week_label, narrow, cx));
            }
        }
    } else {
        let (msg, is_err) = match &app.state.cost_error {
            Some(err) => (format!("Couldn't load cost data: {err}"), true),
            None => ("Calculating usage\u{2026}".to_string(), false),
        };
        content = content.child(
            div()
                .w_full()
                .flex()
                .flex_col()
                .gap(px(8.0))
                .child(
                    div().px(px(16.0)).child(
                        M3Type::TITLE_SM
                            .apply(div().font_weight(FontWeight::SEMIBOLD).text_color(t.text_2))
                            .child("API-equivalent"),
                    ),
                )
                .child(status_card(msg, is_err, u_error_text(t), t)),
        );
    }

    page_scroll("usage-scroll", content, 16.0, 48.0, app).into_any_element()
}

fn quota_tone(win: &Value, util: f64) -> &'static str {
    match win["tone"].as_str() {
        Some("bad") => "bad",
        Some("warn") => "warn",
        Some("ok") => "ok",
        _ if util >= 0.90 => "bad",
        _ if util >= 0.80 => "warn",
        _ => "ok",
    }
}

fn render_quota_section(app: &SeimeiApp, h_obj: Option<&Value>, harness: &str, cx: &mut Context<SeimeiApp>) -> Div {
    let t = &app.theme;
    let now = now_secs();
    let reduced = is_reduced_motion();

    let mut primary_name: Option<String> = None;
    let mut primary_windows: Vec<Value> = Vec::new();
    let mut extra_pools: Vec<&Value> = Vec::new();

    if let Some(info) = h_obj {
        let pools = info["pools"].as_array();
        if let Some(pool_list) = pools
            && !pool_list.is_empty()
        {
            let primary_idx = pool_list.iter().position(|p| p["primary"].as_bool() == Some(true)).unwrap_or(0);
            let p = &pool_list[primary_idx];
            primary_name = p["name"].as_str().filter(|s| !s.is_empty()).map(String::from);
            if let Some(ws) = p["windows"].as_array() {
                primary_windows = ws.clone();
            }
            for (i, pool) in pool_list.iter().enumerate() {
                if i != primary_idx {
                    extra_pools.push(pool);
                }
            }
        } else if let Some(windows) = info["windows"].as_object() {
            let mut keys: Vec<&str> = Vec::new();
            for key in ["five_hour", "seven_day", "seven_day_opus", "seven_day_sonnet"] {
                if windows.contains_key(key) {
                    keys.push(key);
                }
            }
            for k in windows.keys() {
                if !keys.contains(&k.as_str()) {
                    keys.push(k.as_str());
                }
            }
            for k in keys {
                let mut w = windows[k].clone();
                if w["label"].as_str().is_none() {
                    let lbl = match k {
                        "five_hour" => "5-hour",
                        "seven_day" => "Weekly",
                        "seven_day_opus" => "Weekly (Opus)",
                        "seven_day_sonnet" => "Weekly (Sonnet)",
                        other => other,
                    };
                    w["label"] = Value::String(lbl.into());
                }
                primary_windows.push(w);
            }
        }
    }

    let mut sec = div().w_full().flex().flex_col().gap(px(8.0));
    if let Some(name) = primary_name {
        sec = sec.child(div().px(px(16.0)).child(M3Type::LABEL_MD.apply(div().text_color(t.text_3)).child(name)));
    }

    let mut grp = div().w_full().flex().flex_col().gap(px(2.0));
    if primary_windows.is_empty() {
        let (msg, is_err) = if app.state.usage.is_some() {
            ("No quota readings for this harness yet".to_string(), false)
        } else if let Some(err) = &app.state.usage_error {
            (format!("Couldn't load quota: {err}"), true)
        } else {
            ("Loading quota\u{2026}".to_string(), false)
        };
        grp = grp.child(status_card(msg, is_err, u_error_text(t), t));
    } else {
        let total = primary_windows.len() + extra_pools.len();
        let open_flags: Vec<bool> = (0..total)
            .map(|idx| {
                if idx < primary_windows.len() {
                    false
                } else {
                    let pool = extra_pools[idx - primary_windows.len()];
                    let pname = pool["name"].as_str().unwrap_or("");
                    app.state.usage_open_extra_pools
                        || app.state.usage_open_sections.contains(&format!("pool:{harness}:{pname}"))
                }
            })
            .collect();

        for (i, win) in primary_windows.iter().enumerate() {
            let bar_key = format!("uq-p-{i}");
            let row = render_quota_row(win, i > 0, now, bar_key, app.freeze_motion, t);
            grp = grp.child(apply_ugrp_seg_radii(row, i, &open_flags));
        }

        for (ei, pool) in extra_pools.iter().enumerate() {
            let idx = primary_windows.len() + ei;
            let pname = pool["name"].as_str().unwrap_or("Other").to_string();
            let toggle_key = format!("pool:{harness}:{pname}");
            let is_open = open_flags[idx];
            let p_windows = pool["windows"].as_array();

            let mut head_tx = div().flex_1().min_w_0().flex().flex_col().gap(px(2.0)).child(
                M3Type::TITLE_SM
                    .apply(div().font_weight(FontWeight::SEMIBOLD).text_color(t.text_2))
                    .child(pname.clone()),
            );

            if !is_open
                && let Some(ws) = p_windows
                && !ws.is_empty()
            {
                let mut sums = div()
                    .flex()
                    .flex_wrap()
                    .items_baseline()
                    .gap(px(14.0))
                    .font(tabular_font())
                    .text_size(px(12.0))
                    .line_height(px(16.0));
                for w in ws {
                    let u = w["utilization"].as_f64().unwrap_or(0.0).clamp(0.0, 1.0);
                    let lbl = w["label"].as_str().unwrap_or("").to_lowercase();
                    sums = sums.child(div().text_color(t.text_3).child(format!("{} {lbl}", fmt_pct(u))));
                }
                head_tx = head_tx.child(sums);
            }

            let hover = state_layer_hover(t.text, t.container);
            let press = state_layer_press(t.text, t.container);
            let mut btn = apply_ugrp_btn_radii(
                div()
                    .id(ElementId::Name(SharedString::from(format!("upool-{ei}-{pname}"))))
                    .w_full()
                    .min_h(px(56.0))
                    .py(px(12.0))
                    .pl(px(20.0))
                    .pr(px(16.0))
                    .bg(t.container),
                idx,
                &open_flags,
                is_open,
            )
            .flex()
            .items_center()
            .gap(px(12.0))
            .cursor_pointer()
            .focus_visible(|s| focus_ring_style(s, t))
            .hover(move |s| s.bg(hover))
            .active(move |s| s.bg(press))
            .on_click(cx.listener(move |app, _, _, cx| {
                app.state.usage_open_extra_pools = false;
                if !app.state.usage_open_sections.remove(&toggle_key) {
                    app.state.usage_open_sections.insert(toggle_key.clone());
                }
                cx.notify();
            }))
            .child(head_tx)
            .child(animated_chevron(
                format!("uch-pool-{harness}-{pname}"),
                is_open,
                20.0,
                t.text_3,
                app.freeze_motion,
            ));
            if !reduced {
                btn = btn.transitions(|tr| tr.rounded(spatial_fast()).bg(effects_fast()));
            }

            let mut seg = apply_ugrp_seg_stateful(
                div()
                    .id(ElementId::Name(SharedString::from(format!("upool-seg-{ei}-{pname}"))))
                    .w_full()
                    .bg(t.container)
                    .flex()
                    .flex_col(),
                idx,
                &open_flags,
                reduced,
            )
            .child(btn);
            if is_open && let Some(ws) = p_windows {
                let (_, bot) = ugrp_seg_radii(idx, &open_flags);
                let mut body = div().w_full().border_t_1().border_color(t.outline.with_alpha(0.22)).flex().flex_col();
                for (wi, w) in ws.iter().enumerate() {
                    let bar_key = format!("uq-e-{pname}-{wi}");
                    let mut row = render_quota_row(w, true, now, bar_key, app.freeze_motion, t);
                    if wi > 0 {
                        row = row.border_t_1().border_color(t.outline.with_alpha(0.18));
                    }
                    if wi + 1 == ws.len() {
                        row = row.rounded_bl(px(bot)).rounded_br(px(bot));
                    }
                    body = body.child(row);
                }
                seg = seg.child(body);
            }

            grp = grp.child(seg);
        }
    }
    sec = sec.child(grp);

    // Updated + optional source note + Refresh button (matching web/usage.js ufoot).
    let updated = h_obj.and_then(|info| info["updated"].as_f64()).unwrap_or(0.0);
    let has_stale_win = primary_windows.iter().any(|w| w["stale"].as_bool() == Some(true));
    let is_stale = updated > 0.0 && (now - updated > STALE_SEC || has_stale_win);
    let updated_txt = if updated > 0.0 {
        if is_stale {
            format!("Updated {} (stale)", clock_local(updated))
        } else {
            format!("Updated {}", clock_local(updated))
        }
    } else {
        String::new()
    };
    let show_session_turns = h_obj.is_some_and(|info| {
        updated > 0.0 && info["source"].as_str().map(|s| s.is_empty()).unwrap_or(info["source"].is_null())
    });

    let refreshing = app.state.usage_refreshing;
    let mut refresh_btn = div()
        .id("usage-refresh")
        .px(px(8.0))
        .py(px(4.0))
        .rounded_full()
        .bg(t.primary.with_alpha(0.0))
        .text_color(if refreshing { t.text_3 } else { t.primary })
        .font_weight(FontWeight::MEDIUM)
        .child(if refreshing { "Refreshing\u{2026}" } else { "Refresh" });
    if !refreshing {
        let hover_bg = t.primary.with_alpha(0.08);
        let press_bg = t.primary.with_alpha(0.14);
        refresh_btn = refresh_btn
            .cursor_pointer()
            .focus_visible(|s| focus_ring_style(s, t))
            .hover(move |s| s.bg(hover_bg))
            .active(move |s| s.bg(press_bg))
            .on_click(cx.listener(|app, _, _, cx| app.load_usage(true, cx)));
        if !reduced {
            refresh_btn = refresh_btn.transitions(|tr| tr.bg(effects_fast()));
        }
    }

    let mut foot = div()
        .w_full()
        .mt(px(2.0))
        .px(px(16.0))
        .flex()
        .items_center()
        .justify_between()
        .gap(px(12.0))
        .font(tabular_font())
        .text_size(px(12.0))
        .line_height(px(16.0))
        .text_color(t.text_3)
        .child(
            div().when(is_stale, |el| el.text_color(u_warn_text(t)).font_weight(FontWeight::MEDIUM)).child(updated_txt),
        );
    if show_session_turns {
        foot = foot.child("From session turns");
    }
    foot = foot.child(refresh_btn);
    sec = sec.child(foot);

    if app.state.usage.is_some()
        && let Some(err) = &app.state.usage_error
    {
        sec = sec.child(
            div()
                .px(px(16.0))
                .text_size(px(12.0))
                .line_height(px(16.0))
                .text_color(u_error_text(t))
                .child(format!("Couldn't refresh quota: {err}")),
        );
    }

    sec
}

fn render_quota_row(
    win: &Value,
    compact: bool,
    now: f64,
    bar_key: String,
    freeze_motion: bool,
    t: &SeimeiTheme,
) -> Div {
    let util = win["utilization"].as_f64().unwrap_or(0.0).clamp(0.0, 1.0);
    let label = win["label"].as_str().unwrap_or("");
    let resets_at = win["resets_at"].as_f64().unwrap_or(0.0);
    let rem = resets_at - now;
    let (reset_left, reset_right) = if resets_at > 0.0 && rem > 0.0 {
        (format!("Resets in {}", usage_duration(rem)), reset_clock_local(resets_at, now))
    } else if win["stale"].as_bool() == Some(true) {
        ("Window reset, awaiting update".into(), String::new())
    } else {
        ("No active window".into(), String::new())
    };

    let tone = quota_tone(win, util);
    let is_bad = tone == "bad";
    let is_warn = tone == "warn";
    let (bg, title_fg, pct_fg, sub_fg, bar_color, track_color) = if is_bad {
        (
            t.error_container,
            t.on_error_container,
            t.on_error_container,
            t.on_error_container.with_alpha(0.88),
            t.error,
            t.on_error_container.with_alpha(0.20),
        )
    } else if is_warn {
        (
            t.warn_container,
            t.on_warn_container,
            t.on_warn_container,
            t.on_warn_container.with_alpha(0.88),
            t.warn,
            t.on_warn_container.with_alpha(0.20),
        )
    } else {
        (t.container, t.text, t.text, t.text_3, t.primary, t.outline_variant)
    };

    let proj_text = win["projection"]["text"].as_str().unwrap_or("");
    let proj_tone = win["projection"]["tone"].as_str().unwrap_or("ok");
    let proj_emph = proj_tone == "warn" || proj_tone == "bad";
    let proj_color = if is_bad || is_warn { title_fg } else { tone_text(proj_tone, t.text_3, t) };

    let (pct_sz, pct_lh) = if compact { (28.0, 36.0) } else { (36.0, 44.0) };

    // M3 Expressive segmented bar with 410ms spring width animation (`#usage .ubar .ufill`).
    let bar = usage_quota_bar(bar_key, util as f32, bar_color, track_color, freeze_motion);

    div()
        .w_full()
        .pt(px(18.0))
        .pb(px(16.0))
        .px(px(20.0))
        .bg(bg)
        .flex()
        .flex_col()
        .gap(px(10.0))
        .child(
            div()
                .flex()
                .items_baseline()
                .justify_between()
                .gap(px(12.0))
                .child(
                    M3Type::TITLE_MD
                        .apply(div().font_weight(FontWeight::SEMIBOLD).text_color(title_fg))
                        .child(label.to_string()),
                )
                .when(!proj_text.is_empty(), |el| {
                    el.child(
                        div()
                            .font(tabular_font())
                            .text_size(px(12.0))
                            .line_height(px(16.0))
                            .font_weight(if proj_emph { FontWeight::SEMIBOLD } else { FontWeight::MEDIUM })
                            .text_color(proj_color)
                            .child(proj_text.to_string()),
                    )
                }),
        )
        .child(
            div()
                .flex()
                .items_baseline()
                .gap(px(6.0))
                .child(
                    div()
                        .font(tabular_font())
                        .text_size(px(pct_sz))
                        .line_height(px(pct_lh))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(pct_fg)
                        .child(fmt_pct(util)),
                )
                .child(div().text_size(px(14.0)).line_height(px(20.0)).text_color(sub_fg).child("used")),
        )
        .child(bar)
        .child(
            div()
                .flex()
                .items_baseline()
                .justify_between()
                .gap(px(12.0))
                .font(tabular_font())
                .text_size(px(12.0))
                .line_height(px(16.0))
                .text_color(sub_fg)
                .child(reset_left)
                .child(reset_right),
        )
}

fn render_session_tile(app: &SeimeiApp, s: &Value) -> gpui::AnyElement {
    let t = &app.theme;
    let who = s["who"].as_str().unwrap_or("shikigami");
    match who {
        "yours" => icon_tile(Icon::Terminal, 19.0, 40.0, t.tonal, t.on_tonal, M3Shape::MD).into_any_element(),
        "seimei" => icon_tile_round(Icon::Mark, 20.0, 40.0, t.container_highest, t.text).into_any_element(),
        "thread" => icon_tile_round(Icon::Thread, 19.0, 40.0, t.container_high, t.text_2).into_any_element(),
        _ => {
            let state = s["state"].as_str().unwrap_or("");
            let key = s["name"].as_str().filter(|x| !x.is_empty()).or_else(|| s["id"].as_str()).unwrap_or("agent");
            let (bg, fg) = match state {
                "working" => (t.primary_container, t.on_primary_container),
                "asking" => (t.warn, t.on_warn),
                _ => (t.container_high, t.text_2),
            };
            shaped_badge(
                shape_of(key),
                40.0,
                bg,
                fg,
                Some((Icon::Clock, 19.0)),
                state == "working",
                phase_ms(key),
                app.freeze_motion,
            )
            .into_any_element()
        }
    }
}

fn render_session_detail(app: &SeimeiApp, s: &Value, narrow: bool, cx: &mut Context<SeimeiApp>) -> Div {
    let t = &app.theme;
    let c_tone = s["cache_tone"].as_str().unwrap_or("ok");
    let cache_pct = s["cache_pct"].as_str().filter(|v| !v.is_empty()).unwrap_or("100%");
    let (cache_bg, cache_fg) = match c_tone {
        "bad" => (t.error_container, t.on_error_container),
        "warn" => (t.warn_container, t.on_warn_container),
        _ => (t.container_high, t.text),
    };

    let cache_row = div()
        .w_full()
        .px(px(14.0))
        .py(px(10.0))
        .rounded(px(M3Shape::MD))
        .bg(cache_bg)
        .text_color(cache_fg)
        .flex()
        .items_baseline()
        .justify_between()
        .gap(px(12.0))
        .child(div().text_size(px(12.0)).font_weight(FontWeight::MEDIUM).child("Cache hit"))
        .child(
            div()
                .flex()
                .items_baseline()
                .gap(px(8.0))
                .child(
                    div()
                        .font(tabular_font())
                        .text_size(px(14.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(cache_pct.to_string()),
                )
                .when(c_tone != "ok", |el| {
                    el.child(div().text_size(px(12.0)).text_color(cache_fg.with_alpha(0.85)).child("low caching"))
                }),
        );

    let cw = s["cache_write"].as_u64().unwrap_or(0);
    let cells = [
        ("Input", fmt_tokens(s["input"].as_u64().unwrap_or(0))),
        ("Cache read", fmt_tokens(s["cache_read"].as_u64().unwrap_or(0))),
        ("Cache write", if cw > 0 { fmt_tokens(cw) } else { "0".into() }),
        ("Output", fmt_tokens(s["output"].as_u64().unwrap_or(0))),
    ];
    let mut tok_grid = div().w_full().grid().gap(px(8.0));
    tok_grid = if narrow { tok_grid.grid_cols(2) } else { tok_grid.grid_cols(4) };
    for (lbl, val) in cells {
        tok_grid = tok_grid.child(
            div()
                .px(px(10.0))
                .py(px(8.0))
                .rounded(px(M3Shape::SM))
                .bg(t.container_high)
                .flex()
                .flex_col()
                .gap(px(2.0))
                .child(div().text_size(px(11.0)).line_height(px(14.0)).text_color(t.text_3).child(lbl))
                .child(
                    div()
                        .font(tabular_font())
                        .text_size(px(14.0))
                        .line_height(px(20.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(t.text)
                        .child(val),
                ),
        );
    }

    let effort = s["effort"].as_str().filter(|v| !v.is_empty() && *v != "default");
    let ctx = s["context"].as_str().filter(|v| !v.is_empty()).map(|c| format!("{c} ctx"));
    let cfg = [effort.map(String::from), ctx].into_iter().flatten().collect::<Vec<_>>().join(", ");
    let mut facts: Vec<(&'static str, String, bool)> = Vec::new();
    if !cfg.is_empty() {
        facts.push(("Config", cfg, false));
    }
    if let Some(v) = s["share_text"].as_str().filter(|x| !x.is_empty()) {
        facts.push(("Share", v.to_string(), false));
    }
    if let Some(v) = s["time_text"].as_str().filter(|x| !x.is_empty()) {
        facts.push(("Time", v.to_string(), false));
    }
    if let Some(v) = s["reopened_text"].as_str().filter(|x| !x.is_empty()) {
        facts.push(("Reopened", v.replace(" seimei", &format!(" {}", app.state.brand)), false));
    }
    if let Some(v) = s["source"].as_str().filter(|x| !x.is_empty()) {
        facts.push(("Source", v.to_string(), false));
    }
    if let Some(v) = s["cwd"].as_str().filter(|x| !x.is_empty()) {
        facts.push(("Folder", home_path(v), true));
    }

    let mut kv = div().w_full().flex().flex_col().gap(px(6.0));
    for (k, v, is_mono) in facts {
        let mut val_div = div().flex_1().min_w_0().text_color(t.text).truncate();
        val_div = if is_mono {
            val_div.font(mono_font()).text_size(px(12.0)).line_height(px(20.0))
        } else {
            val_div.font(tabular_font()).text_size(px(13.0)).line_height(px(18.0))
        };
        kv = kv.child(
            div()
                .w_full()
                .flex()
                .items_baseline()
                .gap(px(12.0))
                .child(div().w(px(76.0)).flex_none().text_size(px(12.0)).text_color(t.text_3).child(k))
                .child(val_div.child(v)),
        );
    }

    let who = s["who"].as_str().unwrap_or("");
    let worker_id = s["worker_id"].as_str().filter(|v| !v.is_empty()).map(String::from);
    let thread_id = s["thread_id"].as_str().filter(|v| !v.is_empty()).map(String::from);
    let sid = s["id"].as_str().unwrap_or("row").to_string();

    let action_btn = if who == "seimei" {
        Some(("Open chat", Some(Tab::Chat), None, None))
    } else if who == "thread" && thread_id.is_some() {
        Some(("Open thread", None, thread_id, None))
    } else if who == "shikigami" && worker_id.is_some() {
        Some(("Open agent", None, None, worker_id))
    } else {
        None
    };

    let mut body = div()
        .w_full()
        .border_t_1()
        .border_color(t.outline.with_alpha(0.18))
        .px(px(16.0))
        .py(px(14.0))
        .flex()
        .flex_col()
        .gap(px(12.0))
        .child(cache_row)
        .child(tok_grid)
        .child(kv);

    if let Some((label, nav_tab, nav_thread, nav_worker)) = action_btn {
        let hover = state_layer_hover(t.on_tonal, t.tonal);
        let press = state_layer_press(t.on_tonal, t.tonal);
        let reduced = is_reduced_motion();
        let mut open_btn = div()
            .id(ElementId::Name(SharedString::from(format!("us-open-{sid}"))))
            .h(px(36.0))
            .px(px(16.0))
            .rounded(px(18.0))
            .bg(t.tonal)
            .text_color(t.on_tonal)
            .text_size(px(13.0))
            .font_weight(FontWeight::MEDIUM)
            .flex()
            .items_center()
            .gap(px(6.0))
            .cursor_pointer()
            .hover(move |s| s.bg(hover))
            .active(move |s| {
                let s = s.bg(press);
                if reduced { s } else { s.rounded(px(M3Shape::MD)) }
            })
            .on_click(cx.listener(move |app, _, _, cx| {
                cx.stop_propagation();
                if let Some(tab) = nav_tab {
                    app.navigate_tab(tab, cx);
                } else if let Some(tid) = &nav_thread {
                    app.open_thread_detail(tid.clone(), cx);
                } else if let Some(wid) = &nav_worker {
                    app.open_worker_detail(wid.clone(), cx);
                }
            }))
            .child(label)
            .child(icon(Icon::ChevronRight, 16.0, t.on_tonal));
        if !reduced {
            open_btn = open_btn.transitions(|tr| tr.rounded(spatial_fast()).bg(effects_fast()));
        }
        body = body.child(div().w_full().flex().justify_end().child(open_btn));
    }

    body
}

fn render_agents_sessions_section(
    app: &SeimeiApp,
    harness: &str,
    week_label: &str,
    narrow: bool,
    cx: &mut Context<SeimeiApp>,
) -> Div {
    let t = &app.theme;
    let week = app.state.usage_sessions_week;
    let sessions = app.state.usage_today.as_ref().map(|today| sessions_for(today, harness, week)).unwrap_or_default();

    let bar = div()
        .w_full()
        .pl(px(16.0))
        .pr(px(4.0))
        .flex()
        .items_center()
        .justify_between()
        .gap(px(12.0))
        .child(
            div()
                .flex()
                .items_baseline()
                .gap(px(8.0))
                .child(
                    M3Type::TITLE_SM
                        .apply(div().font_weight(FontWeight::SEMIBOLD).text_color(t.text_2))
                        .child("Agents & sessions"),
                )
                .when(!sessions.is_empty(), |el| {
                    el.child(
                        M3Type::BODY_SM
                            .apply(div().font(tabular_font()).text_color(t.text_3))
                            .child(sessions.len().to_string()),
                    )
                }),
        )
        .child(scope_toggle(
            "us",
            week,
            week_label.to_string(),
            t,
            |app, _, _, cx| {
                if app.state.usage_sessions_week {
                    app.state.usage_sessions_week = false;
                    app.state.usage_open_session = None;
                    app.state.usage_show_all_sessions = false;
                    cx.notify();
                }
            },
            |app, _, _, cx| {
                if !app.state.usage_sessions_week {
                    app.state.usage_sessions_week = true;
                    app.state.usage_open_session = None;
                    app.state.usage_show_all_sessions = false;
                    cx.notify();
                }
            },
            cx,
        ));

    let mut sec = div().w_full().flex().flex_col().gap(px(8.0)).child(bar);

    let Some(today) = &app.state.usage_today else {
        let (msg, is_err) = match &app.state.usage_today_error {
            Some(err) => (format!("Couldn't load sessions: {err}"), true),
            None => ("Calculating usage\u{2026}".to_string(), false),
        };
        return sec.child(status_card(msg, is_err, u_error_text(t), t));
    };

    if sessions.is_empty() {
        let empty_msg = if week {
            format!("No sessions in {}", week_label.to_lowercase())
        } else {
            "No sessions today".to_string()
        };
        return sec.child(status_card(empty_msg, false, u_error_text(t), t));
    }

    // Prefer server-computed day_split / week_split over local summation.
    let split = today["by_harness"].get(harness).and_then(|bh| bh.get(if week { "week_split" } else { "day_split" }));
    let (yours_usd, agents_usd) = if let Some(sp) = split
        && let (Some(y), Some(a)) = (sp["yours_usd"].as_f64(), sp["agents_usd"].as_f64())
    {
        (y, a)
    } else {
        let mut y = 0.0_f64;
        let mut total_u = 0.0_f64;
        for s in &sessions {
            let u = s["usd"].as_f64().unwrap_or(0.0);
            total_u += u;
            if s["who"].as_str() == Some("yours") {
                y += u;
            }
        }
        (y, (total_u - y).max(0.0))
    };

    sec = sec.child(
        div()
            .w_full()
            .px(px(16.0))
            .flex()
            .items_center()
            .justify_between()
            .text_size(px(12.0))
            .line_height(px(16.0))
            .text_color(t.text_3)
            .child(
                div()
                    .flex()
                    .items_baseline()
                    .gap(px(4.0))
                    .child(
                        div()
                            .font(tabular_font())
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(t.text_2)
                            .child(fmt_usd(yours_usd)),
                    )
                    .child("yours"),
            )
            .child(
                div()
                    .flex()
                    .items_baseline()
                    .gap(px(4.0))
                    .child(
                        div()
                            .font(tabular_font())
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(t.text_2)
                            .child(fmt_usd(agents_usd)),
                    )
                    .child("agents"),
            ),
    );

    // Only collapse behind "Show all" when more than 1 row would be hidden (> 6 sessions).
    let should_collapse = !app.state.usage_show_all_sessions && sessions.len() > SESSION_LIMIT + 1;
    let shown = if should_collapse { SESSION_LIMIT } else { sessions.len() };
    let total_segs = shown + usize::from(should_collapse);
    let open_flags: Vec<bool> = (0..total_segs)
        .map(|i| {
            if i < shown {
                let sid = sessions[i]["id"].as_str().unwrap_or("");
                !sid.is_empty() && app.state.usage_open_session.as_deref() == Some(sid)
            } else {
                false
            }
        })
        .collect();

    let mut grp = div().w_full().flex().flex_col().gap(px(2.0));
    let reduced = is_reduced_motion();
    let hover = state_layer_hover(t.text, t.container);
    let press = state_layer_press(t.text, t.container);

    for (i, s) in sessions.iter().take(shown).enumerate() {
        let sid = s["id"].as_str().unwrap_or("").to_string();
        let sid_click = sid.clone();
        let is_open = open_flags[i];
        let who = s["who"].as_str().unwrap_or("");
        let raw_name = s["name"].as_str().unwrap_or("");
        let title = if who == "seimei" && (raw_name.is_empty() || raw_name == "seimei") {
            app.state.brand.clone()
        } else if !raw_name.is_empty() {
            raw_name.to_string()
        } else {
            sid.clone()
        };

        let state = s["state"].as_str().unwrap_or("");
        let tok = s["input"].as_u64().unwrap_or(0)
            + s["output"].as_u64().unwrap_or(0)
            + s["cache_read"].as_u64().unwrap_or(0)
            + s["cache_write"].as_u64().unwrap_or(0);
        let display_model = s["display_model"]
            .as_str()
            .filter(|m| !m.is_empty())
            .map(String::from)
            .or_else(|| s["model"].as_str().filter(|m| !m.is_empty()).map(human_model))
            .unwrap_or_default();
        let role = s["role_label"].as_str().unwrap_or("");
        let cache_tone = s["cache_tone"].as_str().unwrap_or("ok");
        let cache_pct = s["cache_pct"].as_str().unwrap_or("");
        let trail_amt =
            s["usd"].as_f64().map(fmt_usd).unwrap_or_else(|| format!("{} calls", s["calls"].as_u64().unwrap_or(0)));

        let role_color = match state {
            "working" => t.primary,
            "asking" => u_warn_text(t),
            _ => t.text_3,
        };
        let role_weight = if state == "working" || state == "asking" { FontWeight::MEDIUM } else { FontWeight::NORMAL };

        let mut sub_row =
            div().flex().flex_wrap().items_baseline().gap(px(8.0)).text_size(px(12.0)).line_height(px(16.0));
        if !display_model.is_empty() {
            sub_row = sub_row.child(div().text_color(t.text_2).child(display_model));
        }
        if !role.is_empty() {
            sub_row = sub_row.child(div().font_weight(role_weight).text_color(role_color).child(role.to_string()));
        }
        if cache_tone != "ok" && !is_open && !cache_pct.is_empty() {
            sub_row = sub_row.child(
                div()
                    .font(tabular_font())
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(tone_text(cache_tone, t.text_3, t))
                    .child(format!("{cache_pct} cache")),
            );
        }

        let mut btn = apply_ugrp_btn_radii(
            div()
                .id(ElementId::Name(SharedString::from(format!("us-row-{i}-{sid}"))))
                .w_full()
                .min_h(px(68.0))
                .px(px(14.0))
                .py(px(12.0))
                .bg(t.container),
            i,
            &open_flags,
            is_open,
        )
        .flex()
        .items_center()
        .gap(px(12.0))
        .cursor_pointer()
        .focus_visible(|s| focus_ring_style(s, t))
        .hover(move |s| s.bg(hover))
        .active(move |s| s.bg(press))
        .on_click(cx.listener(move |app, _, _, cx| {
            if !sid_click.is_empty() {
                if app.state.usage_open_session.as_deref() == Some(sid_click.as_str()) {
                    app.state.usage_open_session = None;
                } else {
                    app.state.usage_open_session = Some(sid_click.clone());
                }
                cx.notify();
            }
        }))
        .child(render_session_tile(app, s))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap(px(2.0))
                .child(M3Type::TITLE_MD.apply(div().text_color(t.text).truncate()).child(title))
                .child(sub_row),
        )
        .child(
            div()
                .flex_none()
                .flex()
                .flex_col()
                .items_end()
                .child(
                    M3Type::TITLE_MD
                        .apply(div().font(tabular_font()).font_weight(FontWeight::SEMIBOLD).text_color(t.text))
                        .child(trail_amt),
                )
                .child(
                    M3Type::BODY_SM
                        .apply(div().font(tabular_font()).text_color(t.text_3))
                        .child(format!("{} tok", fmt_tokens(tok))),
                ),
        )
        .child(animated_chevron(
            format!("uch-sess-{harness}-{sid}"),
            is_open,
            20.0,
            t.text_3,
            app.freeze_motion,
        ));
        if !reduced {
            btn = btn.transitions(|tr| tr.rounded(spatial_fast()).bg(effects_fast()));
        }

        let mut seg = apply_ugrp_seg_stateful(
            div()
                .id(ElementId::Name(SharedString::from(format!("us-seg-{i}-{sid}"))))
                .w_full()
                .bg(t.container)
                .flex()
                .flex_col(),
            i,
            &open_flags,
            reduced,
        )
        .child(btn);
        if is_open {
            seg = seg.child(render_session_detail(app, s, narrow, cx));
        }
        grp = grp.child(seg);
    }

    if should_collapse {
        let more_hover = state_layer_hover(t.primary, t.container);
        let more_press = state_layer_press(t.primary, t.container);
        let mut more_btn = apply_ugrp_btn_radii(
            div().id("us-show-all").w_full().h(px(48.0)).px(px(16.0)).bg(t.container),
            shown,
            &open_flags,
            false,
        )
        .flex()
        .items_center()
        .justify_center()
        .text_size(px(14.0))
        .font_weight(FontWeight::MEDIUM)
        .text_color(t.primary)
        .cursor_pointer()
        .hover(move |s| s.bg(more_hover))
        .active(move |s| s.bg(more_press))
        .on_click(cx.listener(|app, _, _, cx| {
            app.state.usage_show_all_sessions = true;
            cx.notify();
        }))
        .child(format!("Show all {} sessions", sessions.len()));
        if !reduced {
            more_btn = more_btn.transitions(|tr| tr.rounded(spatial_fast()).bg(effects_fast()));
        }
        let more =
            apply_ugrp_seg_stateful(div().id("us-seg-show-all").w_full().bg(t.container), shown, &open_flags, reduced)
                .child(more_btn);
        grp = grp.child(more);
    }

    sec.child(grp)
}

fn period_tokens(obj: &Value) -> u64 {
    if let Some(t) = obj["total_tokens"].as_u64().or_else(|| obj["tokens"].as_u64()) {
        return t;
    }
    let mut sum = 0u64;
    if let Some(map) = obj["models"].as_object() {
        for m in map.values() {
            sum += m["input"].as_u64().unwrap_or(0)
                + m["output"].as_u64().unwrap_or(0)
                + m["cache_read"].as_u64().unwrap_or(0)
                + m["cache_write"].as_u64().unwrap_or(0);
        }
    }
    sum
}

struct ModelRow {
    display_model: String,
    share_pct: u64,
    usd: f64,
    total_tokens: u64,
    output: u64,
    input: u64,
    cache_read: u64,
    cache_write: u64,
}

fn extract_model_list(p: &Value) -> Vec<ModelRow> {
    if let Some(arr) = p["model_list"].as_array() {
        return arr
            .iter()
            .map(|m| ModelRow {
                display_model: m["display_model"].as_str().unwrap_or("Model").to_string(),
                share_pct: m["share_pct"]
                    .as_u64()
                    .or_else(|| m["share_pct"].as_f64().map(|f| f.round() as u64))
                    .unwrap_or(0),
                usd: m["usd"].as_f64().unwrap_or(0.0),
                total_tokens: m["total_tokens"].as_u64().unwrap_or(0),
                output: m["output"].as_u64().unwrap_or(0),
                input: m["input"].as_u64().unwrap_or(0),
                cache_read: m["cache_read"].as_u64().unwrap_or(0),
                cache_write: m["cache_write"].as_u64().unwrap_or(0),
            })
            .collect();
    }
    let Some(map) = p["models"].as_object() else { return Vec::new() };
    let total_usd: f64 = map.values().map(|m| m["usd"].as_f64().unwrap_or(0.0)).sum();
    let mut rows: Vec<ModelRow> = map
        .iter()
        .map(|(k, m)| {
            let input = m["input"].as_u64().unwrap_or(0);
            let output = m["output"].as_u64().unwrap_or(0);
            let cache_read = m["cache_read"].as_u64().unwrap_or(0);
            let cache_write = m["cache_write"].as_u64().unwrap_or(0);
            let usd = m["usd"].as_f64().unwrap_or(0.0);
            let share_pct = if total_usd > 0.0 { ((usd / total_usd) * 100.0).round() as u64 } else { 0 };
            ModelRow {
                display_model: human_model(k),
                share_pct,
                usd,
                total_tokens: input + output + cache_read + cache_write,
                output,
                input,
                cache_read,
                cache_write,
            }
        })
        .collect();
    rows.sort_by(|a, b| b.usd.total_cmp(&a.usd).then_with(|| b.total_tokens.cmp(&a.total_tokens)));
    rows
}

fn render_model_breakdown(p: &Value, t: &SeimeiTheme) -> Div {
    let rows = extract_model_list(p);
    let mut mlist = div()
        .w_full()
        .px(px(20.0))
        .pb(px(14.0))
        .pt(px(10.0))
        .border_t_1()
        .border_color(t.outline.with_alpha(0.22))
        .flex()
        .flex_col();

    for (i, m) in rows.iter().enumerate() {
        let mut sub = div()
            .flex()
            .flex_wrap()
            .items_baseline()
            .gap(px(10.0))
            .font(tabular_font())
            .text_size(px(12.0))
            .line_height(px(16.0))
            .text_color(t.text_3)
            .child(format!("{} tok", fmt_tokens(m.total_tokens)))
            .child(format!("{} out", fmt_tokens(m.output)))
            .child(format!("{} in", fmt_tokens(m.input)));
        if m.cache_read > 0 {
            sub = sub.child(format!("{} read", fmt_tokens(m.cache_read)));
        }
        if m.cache_write > 0 {
            sub = sub.child(format!("{} write", fmt_tokens(m.cache_write)));
        }

        let row = div()
            .w_full()
            .py(px(8.0))
            .when(i > 0, |el| el.border_t_1().border_color(t.outline.with_alpha(0.14)))
            .flex()
            .flex_col()
            .gap(px(2.0))
            .child(
                div()
                    .w_full()
                    .flex()
                    .items_baseline()
                    .justify_between()
                    .gap(px(12.0))
                    .child(
                        div()
                            .flex()
                            .items_baseline()
                            .gap(px(6.0))
                            .child(
                                div()
                                    .text_size(px(14.0))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(t.text)
                                    .child(m.display_model.clone()),
                            )
                            .child(
                                div()
                                    .font(tabular_font())
                                    .text_size(px(12.0))
                                    .text_color(t.text_3)
                                    .child(format!("{}%", m.share_pct)),
                            ),
                    )
                    .child(
                        div()
                            .font(tabular_font())
                            .text_size(px(14.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(t.text)
                            .child(fmt_usd(m.usd)),
                    ),
            )
            .child(sub);

        mlist = mlist.child(row);
    }

    if let Some(unpriced) = p["unpriced"].as_array()
        && !unpriced.is_empty()
    {
        let names = unpriced.iter().filter_map(Value::as_str).collect::<Vec<_>>().join(", ");
        if !names.is_empty() {
            mlist = mlist.child(
                div()
                    .pt(px(8.0))
                    .text_size(px(12.0))
                    .line_height(px(16.0))
                    .text_color(t.text_3)
                    .child(format!("Unpriced models counted as $0: {names}")),
            );
        }
    }

    mlist
}

fn model_count(p: &Value) -> usize {
    if let Some(arr) = p["models_list"].as_array() {
        return arr.len();
    }
    p["models"].as_object().map(serde_json::Map::len).unwrap_or(0)
}

fn render_api_equivalent_section(app: &SeimeiApp, cost_root: &Value, hc: &Value, cx: &mut Context<SeimeiApp>) -> Div {
    let t = &app.theme;
    let now = now_secs();
    let week = hc.get("week").or_else(|| hc.get("quota_week")).unwrap_or(&Value::Null);
    let today = hc.get("day").or_else(|| hc.get("today")).unwrap_or(&Value::Null);
    let all = hc.get("all").or_else(|| hc.get("all_time")).unwrap_or(&Value::Null);

    let has_weekly_quota = hc["has_weekly_quota"].as_bool().unwrap_or(false);
    let week_label = hc["week_label"].as_str().filter(|s| !s.is_empty()).unwrap_or(if has_weekly_quota {
        "Quota week"
    } else {
        "7 days"
    });
    let week_start = hc["week_start"].as_f64().unwrap_or(0.0);
    let header_since = if has_weekly_quota { since_day_local(week_start, now) } else { since_date_local(week_start) };

    let week_expandable = model_count(week) > 1;
    let day_expandable = model_count(today) > 1;
    let all_expandable = model_count(all) > 1;

    let open_flags = [
        week_expandable && app.state.usage_open_week_models,
        day_expandable && app.state.usage_open_today_models,
        all_expandable && app.state.usage_open_all_models,
    ];

    // Yield projection KPI (matching weekHeroEl in web/usage.js).
    let y = &hc["yield"];
    let wk_util = y["weekly_utilization"].as_f64();
    let at_100 = y["at_100_pct"].as_f64();
    let per_pct = y["per_pct"].as_f64().unwrap_or(0.0);
    let (proj_lbl, proj_val, proj_primary, foot_left) = match wk_util {
        None => (
            "Volume",
            format!("{} tok", fmt_tokens(period_tokens(week))),
            false,
            format!(
                "{} out, {} in",
                fmt_tokens(week["output_tokens"].as_u64().unwrap_or(0)),
                fmt_tokens(week["input_tokens"].as_u64().unwrap_or(0))
            ),
        ),
        Some(u) if u >= 0.05 && at_100.is_some() => {
            ("At 100%", format!("~{}", fmt_usd(at_100.unwrap_or(0.0))), true, format!("~{} per 1%", fmt_usd(per_pct)))
        }
        Some(u) => ("Full-week estimate", "After 5% used".to_string(), false, format!("{} of weekly", fmt_pct(u))),
    };

    let model_split = week["model_split"].as_str().unwrap_or("");
    let hover = state_layer_hover(t.text, t.container);
    let press = state_layer_press(t.text, t.container);
    let reduced = is_reduced_motion();

    let mut hero_btn = apply_ugrp_btn_radii(
        div().id("api-week-toggle").w_full().px(px(20.0)).py(px(18.0)).bg(t.container),
        0,
        &open_flags,
        open_flags[0],
    )
    .flex()
    .flex_col()
    .gap(px(12.0))
    .child(
        div()
            .w_full()
            .flex()
            .items_end()
            .justify_between()
            .gap(px(12.0))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .text_size(px(12.0))
                            .line_height(px(16.0))
                            .text_color(t.text_3)
                            .child(week_label.to_string()),
                    )
                    .child(
                        div()
                            .font(tabular_font())
                            .text_size(px(36.0))
                            .line_height(px(44.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(t.text)
                            .child(fmt_usd(week["usd"].as_f64().unwrap_or(0.0))),
                    ),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(10.0))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .items_end()
                            .child(div().text_size(px(12.0)).line_height(px(16.0)).text_color(t.text_3).child(proj_lbl))
                            .child(if proj_primary {
                                div()
                                    .font(tabular_font())
                                    .text_size(px(22.0))
                                    .line_height(px(28.0))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(t.primary)
                                    .child(proj_val)
                            } else {
                                div()
                                    .font(tabular_font())
                                    .text_size(px(14.0))
                                    .line_height(px(20.0))
                                    .text_color(t.text_3)
                                    .child(proj_val)
                            }),
                    )
                    .when(week_expandable, |el| {
                        el.child(animated_chevron("uch-api-week", open_flags[0], 20.0, t.text_3, app.freeze_motion))
                    }),
            ),
    )
    .child(
        div()
            .w_full()
            .pt(px(10.0))
            .border_t_1()
            .border_color(t.outline.with_alpha(0.22))
            .flex()
            .items_baseline()
            .justify_between()
            .gap(px(12.0))
            .child(
                div()
                    .font(tabular_font())
                    .text_size(px(14.0))
                    .line_height(px(20.0))
                    .text_color(t.text_2)
                    .child(foot_left),
            )
            .when(!open_flags[0] && !model_split.is_empty(), |el| {
                el.child(
                    div()
                        .text_size(px(12.0))
                        .line_height(px(16.0))
                        .text_color(t.text_3)
                        .truncate()
                        .child(model_split.to_string()),
                )
            }),
    );

    if week_expandable {
        hero_btn = hero_btn
            .cursor_pointer()
            .focus_visible(|s| focus_ring_style(s, t))
            .hover(move |s| s.bg(hover))
            .active(move |s| s.bg(press))
            .on_click(cx.listener(|app, _, _, cx| {
                app.state.usage_open_week_models = !app.state.usage_open_week_models;
                cx.notify();
            }));
        if !reduced {
            hero_btn = hero_btn.transitions(|tr| tr.rounded(spatial_fast()).bg(effects_fast()));
        }
    }

    let mut hero_seg = apply_ugrp_seg_stateful(
        div().id("api-week-seg").w_full().bg(t.container).flex().flex_col(),
        0,
        &open_flags,
        reduced,
    )
    .child(hero_btn);
    if open_flags[0] {
        hero_seg = hero_seg.child(render_model_breakdown(week, t));
    }

    let day_since = since_day_local(hc["day_start"].as_f64().unwrap_or(0.0), now);
    let all_since = since_date_local(hc["first_ts"].as_f64().unwrap_or(0.0));

    let day_seg = render_period_seg(
        "api-day",
        "Today",
        day_since,
        today,
        1,
        day_expandable,
        &open_flags,
        app.freeze_motion,
        t,
        cx,
        |app| {
            app.state.usage_open_today_models = !app.state.usage_open_today_models;
        },
    );
    let all_seg = render_period_seg(
        "api-all",
        "All time",
        all_since,
        all,
        2,
        all_expandable,
        &open_flags,
        app.freeze_motion,
        t,
        cx,
        |app| {
            app.state.usage_open_all_models = !app.state.usage_open_all_models;
        },
    );

    let foot_provenance = if hc["estimated"].as_bool() == Some(true) {
        "Estimated at published API rates".to_string()
    } else {
        let checked = hc["prices_checked"].as_str().or_else(|| cost_root["prices_checked"].as_str()).unwrap_or("");
        if checked.is_empty() { "Estimated at published API rates".into() } else { format!("Prices as of {checked}") }
    };

    div()
        .w_full()
        .flex()
        .flex_col()
        .gap(px(8.0))
        .child(
            div()
                .w_full()
                .px(px(16.0))
                .flex()
                .items_baseline()
                .justify_between()
                .gap(px(12.0))
                .child(
                    M3Type::TITLE_SM
                        .apply(div().font_weight(FontWeight::SEMIBOLD).text_color(t.text_2))
                        .child("API-equivalent"),
                )
                .when(!header_since.is_empty(), |el| {
                    el.child(M3Type::BODY_SM.apply(div().font(tabular_font()).text_color(t.text_3)).child(header_since))
                }),
        )
        .child(div().w_full().flex().flex_col().gap(px(2.0)).child(hero_seg).child(day_seg).child(all_seg))
        .child(
            div()
                .w_full()
                .mt(px(2.0))
                .px(px(16.0))
                .flex()
                .items_center()
                .justify_between()
                .gap(px(12.0))
                .text_size(px(12.0))
                .line_height(px(16.0))
                .text_color(t.text_3)
                .child(foot_provenance)
                .child("This server only"),
        )
}

#[allow(clippy::too_many_arguments)]
fn render_period_seg(
    id: &'static str,
    title: &'static str,
    since: String,
    obj: &Value,
    idx: usize,
    expandable: bool,
    open_flags: &[bool],
    freeze_motion: bool,
    t: &SeimeiTheme,
    cx: &mut Context<SeimeiApp>,
    toggle: impl Fn(&mut SeimeiApp) + 'static,
) -> gpui::Stateful<Div> {
    let is_open = open_flags[idx];
    let hover = state_layer_hover(t.text, t.container);
    let press = state_layer_press(t.text, t.container);
    let reduced = is_reduced_motion();

    let mut btn = apply_ugrp_btn_radii(
        div().id(id).w_full().min_h(px(64.0)).px(px(20.0)).py(px(12.0)).bg(t.container),
        idx,
        open_flags,
        is_open,
    )
    .flex()
    .items_center()
    .justify_between()
    .gap(px(12.0))
    .child(
        div()
            .flex()
            .flex_col()
            .child(M3Type::TITLE_MD.apply(div().text_color(t.text)).child(title))
            .when(!since.is_empty(), |el| {
                el.child(M3Type::BODY_SM.apply(div().font(tabular_font()).text_color(t.text_3)).child(since))
            }),
    )
    .child(
        div()
            .flex()
            .items_center()
            .gap(px(10.0))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .items_end()
                    .child(
                        M3Type::TITLE_MD
                            .apply(div().font(tabular_font()).font_weight(FontWeight::SEMIBOLD).text_color(t.text))
                            .child(fmt_usd(obj["usd"].as_f64().unwrap_or(0.0))),
                    )
                    .child(
                        M3Type::BODY_SM
                            .apply(div().font(tabular_font()).text_color(t.text_3))
                            .child(format!("{} tok", fmt_tokens(period_tokens(obj)))),
                    ),
            )
            .when(expandable, |el| {
                el.child(animated_chevron(format!("uch-{id}"), is_open, 20.0, t.text_3, freeze_motion))
            }),
    );

    if expandable {
        btn = btn
            .cursor_pointer()
            .focus_visible(|s| focus_ring_style(s, t))
            .hover(move |s| s.bg(hover))
            .active(move |s| s.bg(press))
            .on_click(cx.listener(move |app, _, _, cx| {
                toggle(app);
                cx.notify();
            }));
        if !reduced {
            btn = btn.transitions(|tr| tr.rounded(spatial_fast()).bg(effects_fast()));
        }
    }

    let mut seg = apply_ugrp_seg_stateful(
        div().id(ElementId::Name(SharedString::from(format!("{id}-seg")))).w_full().bg(t.container).flex().flex_col(),
        idx,
        open_flags,
        reduced,
    )
    .child(btn);
    if is_open {
        seg = seg.child(render_model_breakdown(obj, t));
    }
    seg
}

fn render_cache_section(
    app: &SeimeiApp,
    hc: &Value,
    harness: &str,
    week_label: &str,
    narrow: bool,
    cx: &mut Context<SeimeiApp>,
) -> Div {
    let t = &app.theme;
    let week = app.state.usage_cache_week;
    let cache = if week {
        hc["cache"].get("week").or_else(|| hc["quota_week"].get("cache")).unwrap_or(&Value::Null)
    } else {
        hc["cache"].get("day").or_else(|| hc["today"].get("cache")).unwrap_or(&Value::Null)
    };
    let hit_txt = cache["hit_pct"]
        .as_str()
        .map(String::from)
        .unwrap_or_else(|| fmt_pct(cache["hit_rate"].as_f64().unwrap_or(0.0)));
    let cache_tone = cache["cache_tone"].as_str().unwrap_or("ok");
    let saved = cache["saved_usd"].as_f64().unwrap_or(0.0);

    let ttl_default_lbl = if hc["cache"]["ttl_kind"].as_str() == Some("explicit") { "TTL" } else { "TTL (LRU)" };
    let ttl_label = cache["ttl_display"]["label"].as_str().filter(|s| !s.is_empty()).unwrap_or(ttl_default_lbl);
    let ttl_val = cache["ttl_display"]["val"].as_str().filter(|s| !s.is_empty()).unwrap_or("Measuring");
    let ttl_note = cache["ttl_display"]["note"].as_str().unwrap_or("");

    let inv_pct = cache["invalidation_pct"].as_str().filter(|s| !s.is_empty()).unwrap_or("0%");
    let inv_tone = cache["invalidation_tone"].as_str().unwrap_or("ok");
    let inv_sum_text = cache["invalidation_summary"]["text"].as_str().filter(|s| !s.is_empty()).unwrap_or("0 rebuilds");
    let inv_sum_hot = cache["invalidation_summary"]["hot"].as_bool().unwrap_or(false);
    let cause_list = cache["cause_list"].as_array().map(Vec::as_slice).unwrap_or(&[]);
    let flagged = cache["flagged_sessions"].as_array().map(Vec::as_slice).unwrap_or(&[]);

    let has_flagged = !flagged.is_empty();
    let open_flags_buf = [false, app.state.usage_open_invalidations, app.state.usage_open_flagged];
    let open_flags: &[bool] = if has_flagged { &open_flags_buf } else { &open_flags_buf[..2] };

    let hero = apply_ugrp_seg_radii(
        div().w_full().px(px(20.0)).py(px(18.0)).bg(t.container).flex().flex_col().gap(px(12.0)),
        0,
        open_flags,
    )
    .child(
        div()
            .w_full()
            .flex()
            .items_end()
            .justify_between()
            .gap(px(12.0))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .child(div().text_size(px(12.0)).line_height(px(16.0)).text_color(t.text_3).child("Hit rate"))
                    .child(
                        div()
                            .font(tabular_font())
                            .text_size(px(36.0))
                            .line_height(px(44.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(tone_text(cache_tone, t.text, t))
                            .child(hit_txt),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .items_end()
                    .child(div().text_size(px(12.0)).line_height(px(16.0)).text_color(t.text_3).child("Saved"))
                    .child(
                        div()
                            .font(tabular_font())
                            .text_size(px(22.0))
                            .line_height(px(28.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(t.text)
                            .child(fmt_saved_usd(saved)),
                    ),
            ),
    )
    .child(
        div()
            .w_full()
            .pt(px(10.0))
            .border_t_1()
            .border_color(t.outline.with_alpha(0.22))
            .flex()
            .items_baseline()
            .justify_between()
            .gap(px(12.0))
            .child(
                div()
                    .flex()
                    .items_baseline()
                    .gap(px(6.0))
                    .child(div().text_size(px(13.0)).text_color(t.text_3).child(ttl_label.to_string()))
                    .child(
                        div()
                            .font(tabular_font())
                            .text_size(px(14.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(t.text)
                            .child(ttl_val.to_string()),
                    ),
            )
            .when(!ttl_note.is_empty(), |el| {
                el.child(div().text_size(px(12.0)).text_color(t.text_3).truncate().child(ttl_note.to_string()))
            }),
    );

    let hover = state_layer_hover(t.text, t.container);
    let press = state_layer_press(t.text, t.container);
    let reduced = is_reduced_motion();
    let inv_open = open_flags[1];
    let mut inv_btn = apply_ugrp_btn_radii(
        div().id("cache-inv-toggle").w_full().min_h(px(56.0)).pl(px(20.0)).pr(px(16.0)).py(px(12.0)).bg(t.container),
        1,
        open_flags,
        inv_open,
    )
    .flex()
    .items_center()
    .justify_between()
    .gap(px(12.0))
    .cursor_pointer()
    .focus_visible(|s| focus_ring_style(s, t))
    .hover(move |s| s.bg(hover))
    .active(move |s| s.bg(press))
    .on_click(cx.listener(|app, _, _, cx| {
        app.state.usage_open_invalidations = !app.state.usage_open_invalidations;
        cx.notify();
    }))
    .child(
        div()
            .flex()
            .flex_col()
            .gap(px(2.0))
            .child(
                div().text_size(px(14.0)).font_weight(FontWeight::SEMIBOLD).text_color(t.text).child("Invalidations"),
            )
            .child(
                div()
                    .font(tabular_font())
                    .text_size(px(12.0))
                    .text_color(tone_text(inv_tone, t.text_3, t))
                    .child(format!("{inv_pct} of turns")),
            ),
    )
    .child(
        div()
            .flex()
            .items_center()
            .gap(px(10.0))
            .when(!inv_open, |el| {
                el.child(
                    div()
                        .font(tabular_font())
                        .text_size(px(13.0))
                        .font_weight(if inv_sum_hot { FontWeight::SEMIBOLD } else { FontWeight::NORMAL })
                        .text_color(if inv_sum_hot { tone_text(inv_tone, t.text_2, t) } else { t.text_3 })
                        .child(inv_sum_text.to_string()),
                )
            })
            .child(animated_chevron("uch-cache-inv", inv_open, 20.0, t.text_3, app.freeze_motion)),
    );
    if !reduced {
        inv_btn = inv_btn.transitions(|tr| tr.rounded(spatial_fast()).bg(effects_fast()));
    }
    let mut inv_seg = apply_ugrp_seg_stateful(
        div().id("cache-inv-seg").w_full().bg(t.container).flex().flex_col(),
        1,
        open_flags,
        reduced,
    )
    .child(inv_btn);

    if inv_open {
        let mut grid = div()
            .w_full()
            .border_t_1()
            .border_color(t.outline.with_alpha(0.18))
            .px(px(20.0))
            .py(px(14.0))
            .grid()
            .gap(px(8.0));
        grid = if narrow { grid.grid_cols(2) } else { grid.grid_cols(4) };
        for item in cause_list {
            let count = item["count"].as_u64().unwrap_or(0);
            let lbl = item["label"].as_str().unwrap_or("");
            let ctone = item["tone"].as_str().unwrap_or("");
            grid = grid.child(
                div()
                    .px(px(10.0))
                    .py(px(8.0))
                    .rounded(px(M3Shape::SM))
                    .bg(t.container_high)
                    .flex()
                    .flex_col()
                    .gap(px(2.0))
                    .child(
                        div()
                            .font(tabular_font())
                            .text_size(px(16.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(if ctone.is_empty() { t.text } else { tone_text(ctone, t.text, t) })
                            .child(count.to_string()),
                    )
                    .child(div().text_size(px(12.0)).text_color(t.text_3).child(lbl.to_string())),
            );
        }
        inv_seg = inv_seg.child(grid);
    }

    let mut grp = div().w_full().flex().flex_col().gap(px(2.0)).child(hero).child(inv_seg);

    if has_flagged {
        let flag_open = open_flags[2];
        let first_tone = flagged[0]["cache_tone"].as_str().unwrap_or("warn");
        let first_name = flagged[0]["name"].as_str().unwrap_or("");
        let first_pct = flagged[0]["cache_pct"].as_str().unwrap_or("");
        let title = format!("{} low-cache {}", flagged.len(), if flagged.len() == 1 { "session" } else { "sessions" });

        let mut flag_btn = apply_ugrp_btn_radii(
            div()
                .id("cache-flag-toggle")
                .w_full()
                .min_h(px(56.0))
                .pl(px(20.0))
                .pr(px(16.0))
                .py(px(12.0))
                .bg(t.container),
            2,
            open_flags,
            flag_open,
        )
        .flex()
        .items_center()
        .justify_between()
        .gap(px(12.0))
        .cursor_pointer()
        .focus_visible(|s| focus_ring_style(s, t))
        .hover(move |s| s.bg(hover))
        .active(move |s| s.bg(press))
        .on_click(cx.listener(|app, _, _, cx| {
            app.state.usage_open_flagged = !app.state.usage_open_flagged;
            cx.notify();
        }))
        .child(
            div()
                .text_size(px(14.0))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(tone_text(first_tone, t.text, t))
                .child(title),
        )
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(10.0))
                .when(!flag_open, |el| {
                    el.child(
                        div()
                            .font(tabular_font())
                            .text_size(px(12.0))
                            .text_color(t.text_3)
                            .child(format!("{first_name} {first_pct}")),
                    )
                })
                .child(animated_chevron("uch-cache-flag", flag_open, 20.0, t.text_3, app.freeze_motion)),
        );
        if !reduced {
            flag_btn = flag_btn.transitions(|tr| tr.rounded(spatial_fast()).bg(effects_fast()));
        }
        let mut flag_seg = apply_ugrp_seg_stateful(
            div().id("cache-flag-seg").w_full().bg(t.container).flex().flex_col(),
            2,
            open_flags,
            reduced,
        )
        .child(flag_btn);

        if flag_open {
            let mut body = div()
                .w_full()
                .border_t_1()
                .border_color(t.outline.with_alpha(0.18))
                .px(px(16.0))
                .py(px(12.0))
                .flex()
                .flex_col()
                .gap(px(6.0));
            let fhover = state_layer_hover(t.text, t.container_high);
            let fpress = state_layer_press(t.text, t.container_high);
            for (fi, f) in flagged.iter().enumerate() {
                let fid = f["id"].as_str().unwrap_or("").to_string();
                let fname = f["name"].as_str().unwrap_or("session").to_string();
                let fmodel = f["display_model"].as_str().unwrap_or("").to_string();
                let fpct = f["cache_pct"].as_str().unwrap_or("").to_string();
                let ftone = f["cache_tone"].as_str().unwrap_or("warn");
                let h_owned = harness.to_string();

                let mut frow = div()
                    .id(ElementId::Name(SharedString::from(format!("ucflag-{fi}-{fid}"))))
                    .w_full()
                    .min_h(px(48.0))
                    .px(px(14.0))
                    .py(px(8.0))
                    .rounded(px(M3Shape::MD))
                    .bg(t.container_high)
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(12.0))
                    .cursor_pointer()
                    .hover(move |s| s.bg(fhover))
                    .active(move |s| s.bg(fpress))
                    .on_click(cx.listener(move |app, _, _, cx| {
                        if fid.is_empty() {
                            return;
                        }
                        let cache_week = app.state.usage_cache_week;
                        let in_same = app.state.usage_today.as_ref().is_some_and(|td| {
                            sessions_for(td, &h_owned, cache_week)
                                .iter()
                                .any(|s| s["id"].as_str() == Some(fid.as_str()))
                        });
                        app.state.usage_sessions_week = if in_same { cache_week } else { !cache_week };
                        app.state.usage_show_all_sessions = true;
                        app.state.usage_open_session = Some(fid.clone());
                        cx.notify();
                    }))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .child(
                                div()
                                    .text_size(px(14.0))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(t.text)
                                    .truncate()
                                    .child(fname),
                            )
                            .when(!fmodel.is_empty(), |el| {
                                el.child(div().text_size(px(12.0)).text_color(t.text_3).truncate().child(fmodel))
                            }),
                    )
                    .child(
                        div()
                            .flex_none()
                            .flex()
                            .items_center()
                            .gap(px(6.0))
                            .child(
                                div()
                                    .font(tabular_font())
                                    .text_size(px(13.0))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(tone_text(ftone, t.text, t))
                                    .child(fpct),
                            )
                            .child(icon(Icon::ChevronRight, 18.0, t.text_3)),
                    );
                if !reduced {
                    frow = frow.transitions(|tr| tr.bg(effects_fast()));
                }
                body = body.child(frow);
            }
            flag_seg = flag_seg.child(body);
        }

        grp = grp.child(flag_seg);
    }

    div()
        .w_full()
        .flex()
        .flex_col()
        .gap(px(8.0))
        .child(
            div()
                .w_full()
                .pl(px(16.0))
                .pr(px(4.0))
                .flex()
                .items_center()
                .justify_between()
                .gap(px(12.0))
                .child(
                    M3Type::TITLE_SM.apply(div().font_weight(FontWeight::SEMIBOLD).text_color(t.text_2)).child("Cache"),
                )
                .child(scope_toggle(
                    "uc",
                    week,
                    week_label.to_string(),
                    t,
                    |app, _, _, cx| {
                        if app.state.usage_cache_week {
                            app.state.usage_cache_week = false;
                            cx.notify();
                        }
                    },
                    |app, _, _, cx| {
                        if !app.state.usage_cache_week {
                            app.state.usage_cache_week = true;
                            cx.notify();
                        }
                    },
                    cx,
                )),
        )
        .child(grp)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn harness_order_preserves_server_order_and_selects_primary() {
        let usage: Value = serde_json::from_str(
            r#"{
                "type": "usage",
                "harness": "claude",
                "by_harness": {
                    "claude": { "title": "Claude", "windows": {} },
                    "agy": { "title": "Antigravity", "windows": {} }
                }
            }"#,
        )
        .unwrap();
        let cost: Value = serde_json::from_str(
            r#"{
                "harness": "claude",
                "by_harness": {
                    "codex": { "title": "Codex", "all": { "messages": 3 } }
                }
            }"#,
        )
        .unwrap();

        let harnesses = collect_harnesses(Some(&usage), None, Some(&cost));
        assert_eq!(
            harnesses,
            vec![
                ("claude".to_string(), "Claude".to_string()),
                ("agy".to_string(), "Antigravity".to_string()),
                ("codex".to_string(), "Codex".to_string()),
            ]
        );

        assert_eq!(select_active_harness(&harnesses, "", Some(&usage)), "claude");
        assert_eq!(select_active_harness(&harnesses, "agy", Some(&usage)), "agy");
        assert_eq!(select_active_harness(&harnesses, "missing", Some(&usage)), "claude");
        assert_eq!(select_active_harness(&harnesses, "", None), "claude");
    }

    #[test]
    fn quota_and_cost_info_never_leak_primary_harness_and_week_label_resolves() {
        let usage = json!({
            "type": "usage",
            "harness": "claude",
            "windows": { "five_hour": { "utilization": 0.42 } },
            "by_harness": {
                "claude": { "title": "Claude", "week_label": "Quota week", "windows": { "five_hour": { "utilization": 0.42 } } }
            }
        });
        let cost_root = json!({
            "harness": "claude",
            "all": { "messages": 10, "usd": 12.34 },
            "cache": { "day": { "hit_pct": "95%" } },
            "by_harness": {
                "claude": {
                    "week_label": "Quota week",
                    "all": { "messages": 10, "usd": 12.34 },
                    "cache": { "day": { "hit_pct": "95%" } }
                },
                "agy": {
                    "week_label": "7 days",
                    "all": { "messages": 2, "usd": 1.20 }
                }
            }
        });

        assert!(quota_info_for(&usage, "claude").is_some());
        assert!(quota_info_for(&usage, "codex").is_none());
        assert!(cost_info_for(&cost_root, "claude").is_some());
        assert!(cost_info_for(&cost_root, "codex").is_none());
        assert_eq!(week_label_for(Some(&usage), None, Some(&cost_root), "claude"), "Quota week");
        assert_eq!(week_label_for(Some(&usage), None, Some(&cost_root), "agy"), "7 days");
        assert_eq!(week_label_for(Some(&usage), None, Some(&cost_root), "unknown"), "7 days");
    }

    #[test]
    fn model_list_extraction_prefers_enriched_and_sorts_fallback() {
        let enriched = json!({
            "model_list": [
                { "display_model": "Opus 4.7", "share_pct": 72, "usd": 18.0, "total_tokens": 500000, "output": 10000, "input": 20000, "cache_read": 470000, "cache_write": 0 },
                { "display_model": "Sonnet", "share_pct": 28, "usd": 7.0, "total_tokens": 200000, "output": 5000, "input": 10000, "cache_read": 185000, "cache_write": 0 }
            ]
        });
        let rows = extract_model_list(&enriched);
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].display_model, "Opus 4.7");
        assert_eq!(rows[0].share_pct, 72);

        let fallback = json!({
            "models": {
                "sonnet": { "usd": 3.0, "input": 100, "output": 50, "cache_read": 0, "cache_write": 0 },
                "opus": { "usd": 9.0, "input": 200, "output": 100, "cache_read": 0, "cache_write": 0 }
            }
        });
        let frows = extract_model_list(&fallback);
        assert_eq!(frows.len(), 2);
        assert_eq!(frows[0].display_model, "Opus");
        assert_eq!(frows[0].share_pct, 75);
    }
}
