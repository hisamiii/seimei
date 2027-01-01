//! Top-level views router connecting all screens, detail overlay, stackable overlay helpers, and deep links.

pub mod agents;
pub mod chat;
pub mod config_editor;
pub mod detail_info;
pub mod login;
pub mod palette;
pub mod secondary;
pub mod tasks;
pub mod theme_picker;
pub mod threads;
pub mod usage;

use gpui::{
    AnimationExt, AnyElement, App, Context, Div, ElementId, FocusHandle, FontWeight, Hsla, InteractiveElement,
    IntoElement, KeyDownEvent, ParentElement, SharedString, StatefulInteractiveElement, Styled, Window, div, px,
};
use seimei_client::markdown::percent_decode;

use crate::app::SeimeiApp;
use crate::app::header::has_wide_margins;
use crate::assets::{Icon, icon};
use crate::components::widgets::with_sheet_viewport;
use crate::motion::{effects_standard, is_reduced_motion, page_enter_animation};
use crate::shapes::morph_loader;
use crate::state::{ActiveSheet, ChatLane, Tab, UiState};
use crate::theme::{AlphaExt, M3Shape, M3Type, SeimeiTheme, mono_font, tabular_font};

// ---------------------------------------------------------------------------
// Shared view builder functions (extracted from usage/secondary/tasks/detail_info)
// ---------------------------------------------------------------------------

/// Standard section header label: `px(16) + text_size(14) + SEMIBOLD + text_2`.
/// Matches the repeated group-header pattern across Search, Watches, Files, Settings, Tasks.
pub fn section_header(label: impl Into<String>, t: &SeimeiTheme) -> Div {
    div().px(px(16.0)).text_size(px(14.0)).font_weight(FontWeight::SEMIBOLD).text_color(t.text_2).child(label.into())
}

/// Section header with explicit top/bottom margins (for day-group labels, etc.).
pub fn section_header_spaced(label: impl Into<String>, mt: f32, mb: f32, t: &SeimeiTheme) -> Div {
    section_header(label, t).mt(px(mt)).mb(px(mb))
}

/// Centered loading spinner with a message label (`py(64) + morph_loader + caption`).
pub fn loading_block(msg: impl Into<String>, t: &SeimeiTheme, freeze_motion: bool) -> Div {
    div()
        .w_full()
        .py(px(64.0))
        .col_center_gap(12.0)
        .child(morph_loader(36.0, t.container_high, t.primary, freeze_motion))
        .child(div().text_size(px(14.0)).text_color(t.text_3).child(msg.into()))
}

/// Rounded-square icon tile (e.g. 40x40 `M3Shape::MD` container with a centered icon).
fn icon_tile_base(ic: Icon, icon_size: f32, tile_size: f32, bg: Hsla, fg: Hsla) -> Div {
    div().size(px(tile_size)).flex_none().bg(bg).flex().items_center().justify_center().child(icon(ic, icon_size, fg))
}

pub fn icon_tile(ic: Icon, icon_size: f32, tile_size: f32, bg: Hsla, fg: Hsla, corner_radius: f32) -> Div {
    icon_tile_base(ic, icon_size, tile_size, bg, fg).rounded(px(corner_radius))
}

/// Circular icon tile variant (`rounded_full`).
pub fn icon_tile_round(ic: Icon, icon_size: f32, tile_size: f32, bg: Hsla, fg: Hsla) -> Div {
    icon_tile_base(ic, icon_size, tile_size, bg, fg).rounded_full()
}

/// Key-value fact row: fixed-width label column + flexible value (mono or tabular).
/// Matches `dl.kv` rows in detail_info and the facts list in usage session detail.
pub fn kv_row(label: &'static str, value: String, is_mono: bool, t: &SeimeiTheme) -> Div {
    let val_el = M3Type::BODY_MD.apply(div().fill().text_color(t.text)).child(value);
    let val_el = if is_mono { val_el.font(mono_font()).text_size(px(12.5)) } else { val_el.font(tabular_font()) };
    div()
        .w_full()
        .flex()
        .items_start()
        .gap(px(12.0))
        .py(px(3.0))
        .child(M3Type::BODY_MD.apply(div().w(px(108.0)).flex_none().text_color(t.text_3)).child(label))
        .child(val_el)
}

/// Standard page scroll container wrapping content in the shared smooth-scroll page handle.
pub fn page_scroll(id: &'static str, content: Div, pt: f32, pb: f32, app: &SeimeiApp) -> gpui::Stateful<Div> {
    crate::smooth_scroll::bind(
        div().id(id).flex_1().min_h_0().overflow_y_scroll().px(px(16.0)).pt(px(pt)).pb(px(pb)).child(content),
        crate::smooth_scroll::PAGE,
        &app.page_scroll,
    )
}

/// M3E 16/4 group corner radii for stateful list rows.
pub fn group_radii(el: gpui::Stateful<Div>, index: usize, count: usize) -> gpui::Stateful<Div> {
    crate::components::widgets::apply_stateful_group_radii(el, index, count, M3Shape::LG, M3Shape::XS)
}

/// Disabled pill-shaped submit button (40px height, rounded_full, dimmed colors).
/// Matches the disabled-state buttons in detail_info sheets (Save/Send/Summon/Apply).
pub fn disabled_pill(id: &'static str, label: impl Into<String>, t: &SeimeiTheme) -> gpui::Stateful<Div> {
    div()
        .id(id)
        .size_h_px(40.0, 24.0)
        .rounded(px(20.0))
        .bg(t.text.with_alpha(0.12))
        .type_style(14.0, FontWeight::SEMIBOLD, t.text.with_alpha(0.38))
        .center_row()
        .child(label.into())
}

/// Form text-input wrapper: rounded MD box with surface_lowest bg, outline border, centered content.
fn form_field_shell(min_h: f32, t: &SeimeiTheme) -> Div {
    div().w_full().min_h(px(min_h)).rounded_bg(M3Shape::MD, t.surface_lowest).border_1().border_color(t.outline_variant)
}

pub fn form_field(content: impl IntoElement, min_h: f32, t: &SeimeiTheme) -> Div {
    form_field_shell(min_h, t).px(px(14.0)).flex().items_center().child(content)
}

/// Form text-input wrapper without flex centering (for multi-line textarea inputs).
pub fn form_field_block(content: impl IntoElement, min_h: f32, t: &SeimeiTheme) -> Div {
    form_field_shell(min_h, t).p(px(12.0)).child(content)
}

/// Sheet footer row: right-aligned Cancel tonal pill + primary action button.
pub fn sheet_footer(
    cancel_id: &'static str,
    on_cancel: impl Fn(&mut SeimeiApp, &gpui::ClickEvent, &mut gpui::Window, &mut Context<SeimeiApp>) + 'static,
    action: impl IntoElement,
    t: &SeimeiTheme,
    cx: &mut Context<SeimeiApp>,
) -> Div {
    div()
        .flex()
        .justify_end()
        .gap(px(2.0))
        .pt(px(4.0))
        .child(
            crate::components::widgets::tonal_pill(cancel_id, "Cancel", t)
                .h(px(40.0))
                .rounded_tl(px(M3Shape::LG))
                .rounded_tr(px(M3Shape::XS))
                .rounded_bl(px(M3Shape::LG))
                .rounded_br(px(M3Shape::XS))
                .on_click(cx.listener(on_cancel)),
        )
        .child(action)
}

/// Field label above a form input (`LABEL_MD` + text_3).
pub fn field_label(label: &'static str, t: &SeimeiTheme) -> Div {
    M3Type::LABEL_MD.apply(div().text_color(t.text_3)).child(label)
}

/// Section heading with a trailing count badge (TITLE_SM + tabular count).
/// Matches the `section_heading` helper in tasks.rs ("Needs you 3", "Running 2", ...).
pub fn section_heading_with_count(title: &'static str, count: usize, color: Hsla) -> Div {
    div()
        .mt(px(20.0))
        .mb(px(8.0))
        .px(px(16.0))
        .baseline_gap(8.0)
        .child(M3Type::TITLE_SM.apply(div().font_weight(FontWeight::SEMIBOLD).text_color(color)).child(title))
        .child(
            M3Type::TITLE_SM
                .apply(div().font(tabular_font()).text_color(color.with_alpha(0.75)))
                .child(count.to_string()),
        )
}

/// Standard panel heading (`TITLE_SM`, semibold, `text_2`).
pub fn section_title(label: impl Into<String>, t: &SeimeiTheme) -> Div {
    M3Type::TITLE_SM.apply(div().font_weight(FontWeight::SEMIBOLD).text_color(t.text_2)).child(label.into())
}

/// Full-width vertical stack with a fixed gap.
pub fn v_stack(gap: f32) -> Div {
    div().w_full().flex().flex_col().gap(px(gap))
}

macro_rules! layout_methods {
    ($($name:ident($($arg:ident: $ty:ty),*) => [$($m:ident($($a:expr),*)),*];)+) => {
        $(fn $name(self $(, $arg: $ty)*) -> Self { self$(.$m($($a),*))* })+
    };
}

/// Common flex layout combinations shared by view rows and stacks.
pub trait LayoutExt: Styled + Sized {
    layout_methods! {
        col() => [flex(), flex_col()];
        col_gap(gap: f32) => [col(), gap(px(gap))];
        col_items_end() => [col(), items_end()];
        col_center_gap(gap: f32) => [col(), items_center(), gap(px(gap))];
        row() => [flex(), items_center()];
        row_gap(gap: f32) => [row(), gap(px(gap))];
        center_row() => [row(), justify_center()];
        between() => [row(), justify_between()];
        between_gap(gap: f32) => [between(), gap(px(gap))];
        baseline_gap(gap: f32) => [flex(), items_baseline(), gap(px(gap))];
        baseline_between(gap: f32) => [flex(), items_baseline(), justify_between(), gap(px(gap))];
        end_between_gap(gap: f32) => [flex(), items_end(), justify_between(), gap(px(gap))];
        fill() => [flex_1(), min_w_0()];
        pad_xy(x: f32, y: f32) => [px(px(x)), py(px(y))];
        row_box(min_h: f32, x: f32, y: f32) => [min_h(px(min_h)), pad_xy(x, y)];
        card_box(x: f32, y: f32, radius: f32, bg: Hsla) => [pad_xy(x, y), rounded(px(radius)), bg(bg)];
        rounded_bg(radius: f32, bg: Hsla) => [rounded(px(radius)), bg(bg)];
        caption(color: Hsla) => [text_size(px(12.0)), line_height(px(16.0)), text_color(color)];
        type_style(size: f32, weight: FontWeight, color: Hsla) => [text_size(px(size)), font_weight(weight), text_color(color)];
        full_py(y: f32) => [w_full(), py(px(y))];
        full_mt(mt: f32) => [w_full(), mt(px(mt))];
        full_px(x: f32) => [w_full(), px(px(x))];
        full_min_h(h: f32) => [w_full(), min_h(px(h))];
        full_bg(bg: Hsla) => [rounded_full(), bg(bg)];
        fill_gap(gap: f32) => [fill(), col_gap(gap)];
        fill_col_stack() => [fill(), col()];
        min_h_pl_pr(h: f32, pl: f32, pr: f32) => [min_h(px(h)), pl(px(pl)), pr(px(pr))];
        border_top(color: Hsla) => [border_t_1(), border_color(color)];
        full_end_between(gap: f32) => [w_full(), end_between_gap(gap)];
        full_row_box(min_h: f32, x: f32, y: f32) => [w_full(), row_box(min_h, x, y)];
        row_pointer(gap: f32) => [row_gap(gap), cursor_pointer()];
        size_h_px(h: f32, x: f32) => [h(px(h)), px(px(x))];
    }
    fn hover_press(self, hover: Hsla, press: Hsla) -> Self
    where
        Self: InteractiveElement + StatefulInteractiveElement,
    {
        self.hover(move |s| s.bg(hover)).active(move |s| s.bg(press))
    }
    fn pointer_hover_press(self, hover: Hsla, press: Hsla) -> Self
    where
        Self: InteractiveElement + StatefulInteractiveElement,
    {
        self.cursor_pointer().hover(move |s| s.bg(hover)).active(move |s| s.bg(press))
    }
}
impl<T: Styled + Sized> LayoutExt for T {}

/// Tabular numeric label with optional explicit line height.
pub fn tabular_text(
    text: impl Into<String>,
    size: f32,
    line_height: Option<f32>,
    color: Hsla,
    weight: FontWeight,
) -> Div {
    let mut el =
        div().font(tabular_font()).text_size(px(size)).font_weight(weight).text_color(color).child(text.into());
    if let Some(lh) = line_height {
        el = el.line_height(px(lh));
    }
    el
}

/// Applies the shared 12/16 tabular font style to a container.
pub fn tabular_small<E: Styled>(el: E) -> E {
    el.font(tabular_font()).text_size(px(12.0)).line_height(px(16.0))
}

/// Error/warning status card: rounded container with padded message text.
/// Matches `section_status_card` in usage.rs and inline error banners in secondary.rs/tasks.rs.
pub fn status_card(message: impl Into<String>, is_error: bool, error_fg: Hsla, t: &SeimeiTheme) -> Div {
    div()
        .w_full()
        .card_box(20.0, 18.0, M3Shape::LG_INC, t.container)
        .text_size(px(14.0))
        .line_height(px(20.0))
        .text_color(if is_error { error_fg } else { t.text_3 })
        .child(message.into())
}

/// Compact error banner: rounded MD error_container with padded message.
/// Matches the inline error bars in search, tasks, devices, and local-file views.
pub fn error_banner_shell(t: &SeimeiTheme) -> Div {
    div()
        .w_full()
        .card_box(14.0, 10.0, M3Shape::MD, t.error_container)
        .text_size(px(13.0))
        .text_color(t.on_error_container)
}

pub fn error_banner(message: impl Into<String>, t: &SeimeiTheme) -> Div {
    error_banner_shell(t).child(message.into())
}

/// Settings list row: icon + label + optional chevron, with grouped radii and hover/press states.
/// Matches the `setting_row` closure in secondary.rs `render_settings`.
#[allow(clippy::too_many_arguments)]
pub fn settings_row(
    id: &'static str,
    ic: Icon,
    label: &'static str,
    has_chevron: bool,
    danger: bool,
    idx: usize,
    total: usize,
    t: &SeimeiTheme,
) -> gpui::Stateful<Div> {
    let fg = if danger { t.error } else { t.text };
    let ic_col = if danger { t.error } else { t.text_2 };
    let hover = crate::theme::state_layer_hover(fg, t.container);
    let reduced = crate::motion::is_reduced_motion();
    let mut row =
        group_radii(div().id(id).w_full().min_h(px(56.0)).px(px(16.0)).py(px(12.0)).bg(t.container), idx, total)
            .row_pointer(14.0)
            .hover(move |s| s.bg(hover))
            .child(icon(ic, 22.0, ic_col))
            .child(div().flex_1().text_size(px(16.0)).text_color(fg).child(label));
    if has_chevron {
        row = row.child(icon(Icon::ChevronRight, 20.0, t.text_3));
    }
    if !reduced {
        row = row.transitions(|tr| tr.bg(crate::motion::effects_fast()).rounded(crate::motion::spatial_fast()));
    }
    row
}

/// Tone variants for stacked action buttons (detail sheets).
#[derive(Clone, Copy)]
pub enum ActionBtnTone {
    Tonal,
    Neutral,
    Danger,
}

/// Full-width 48px stacked icon action button with tonal/neutral/danger variants.
/// Matches `action_stack_btn` in detail_info.rs.
pub fn action_stack_btn(
    id: impl Into<gpui::ElementId>,
    ic: Icon,
    label: String,
    tone: ActionBtnTone,
    disabled: bool,
    t: &SeimeiTheme,
) -> gpui::Stateful<Div> {
    let (bg, fg) = if disabled {
        (t.text.with_alpha(0.08), t.text.with_alpha(0.38))
    } else {
        match tone {
            ActionBtnTone::Tonal => (t.tonal, t.on_tonal),
            ActionBtnTone::Neutral => (t.container_high, t.text),
            ActionBtnTone::Danger => (crate::theme::mix_hsla(t.error, t.container_high, 0.16), t.error),
        }
    };
    let hover = crate::theme::state_layer_hover(fg, bg);
    let press = crate::theme::state_layer_press(fg, bg);
    let mut el = M3Type::LABEL_LG
        .apply(
            div()
                .id(id)
                .w_full()
                .size_h_px(48.0, 18.0)
                .rounded(px(24.0))
                .bg(bg)
                .text_color(fg)
                .center_row()
                .gap(px(10.0)),
        )
        .child(icon(ic, 18.0, fg))
        .child(label);
    if !disabled {
        el = el.cursor_pointer().hover(move |s| s.bg(hover)).active(move |s| s.bg(press));
    }
    el
}

/// Today/Week segmented scope toggle for usage sections.
/// Matches `scope_toggle` in usage.rs.
pub fn scope_toggle(
    id_prefix: &'static str,
    week: bool,
    week_label: String,
    t: &SeimeiTheme,
    on_today: impl Fn(&mut SeimeiApp, &gpui::ClickEvent, &mut gpui::Window, &mut Context<SeimeiApp>) + 'static,
    on_week: impl Fn(&mut SeimeiApp, &gpui::ClickEvent, &mut gpui::Window, &mut Context<SeimeiApp>) + 'static,
    cx: &mut Context<SeimeiApp>,
) -> Div {
    let seg = |id: String, label: String, idx: usize, selected: bool| {
        crate::components::widgets::connected_segmented_button(
            ElementId::Name(SharedString::from(id)),
            label,
            idx,
            2,
            selected,
            true,
            t.container,
            t,
        )
        .flex_none()
        .text_size(px(12.0))
        .line_height(px(16.0))
    };
    div()
        .flex_none()
        .flex()
        .gap(px(2.0))
        .child(seg(format!("{id_prefix}-today"), "Today".into(), 0, !week).on_click(cx.listener(on_today)))
        .child(seg(format!("{id_prefix}-week"), week_label, 1, week).on_click(cx.listener(on_week)))
}

/// Warn-tone text color: mix of warn and on_warn_container.
pub fn warn_text(t: &SeimeiTheme) -> Hsla {
    crate::theme::mix_hsla(t.warn, t.on_warn_container, 0.40)
}

/// Error-tone text color: mix of error and on_error_container.
pub fn error_text(t: &SeimeiTheme) -> Hsla {
    crate::theme::mix_hsla(t.error, t.on_error_container, 0.55)
}

/// Resolves a tone string ("bad"/"warn"/other) to a text color.
pub fn tone_text(tone: &str, default: Hsla, t: &SeimeiTheme) -> Hsla {
    match tone {
        "bad" => error_text(t),
        "warn" => warn_text(t),
        _ => default,
    }
}

/// Returns `(top, bottom)` corner radii for a `.ugrp > .useg` segment.
pub fn ugrp_seg_radii(idx: usize, open_flags: &[bool]) -> (f32, f32) {
    let total = open_flags.len();
    let is_open = open_flags.get(idx).copied().unwrap_or(false);
    let prev_open = idx > 0 && open_flags.get(idx - 1).copied().unwrap_or(false);
    let next_open = idx + 1 < total && open_flags.get(idx + 1).copied().unwrap_or(false);
    let top = if idx == 0 || is_open || prev_open { M3Shape::LG_INC } else { M3Shape::XS };
    let bot = if idx + 1 >= total || is_open || next_open { M3Shape::LG_INC } else { M3Shape::XS };
    (top, bot)
}

/// Shared `.ugrp > .useg` corner radii and 6px open-segment separation.
pub fn apply_ugrp_seg_radii<E: Styled>(el: E, idx: usize, open_flags: &[bool]) -> E {
    let total = open_flags.len();
    let is_open = open_flags.get(idx).copied().unwrap_or(false);
    let (top, bot) = ugrp_seg_radii(idx, open_flags);
    el.rounded_tl(px(top))
        .rounded_tr(px(top))
        .rounded_bl(px(bot))
        .rounded_br(px(bot))
        .mt(px(if is_open && idx > 0 { 6.0 } else { 0.0 }))
        .mb(px(if is_open && idx + 1 < total { 6.0 } else { 0.0 }))
        .overflow_hidden()
}

/// Matches an inner `.useg` button's corner radii to its parent segment.
pub fn apply_ugrp_btn_radii<E: Styled>(el: E, idx: usize, open_flags: &[bool], is_open: bool) -> E {
    let (top, bot) = ugrp_seg_radii(idx, open_flags);
    let el = el.rounded_tl(px(top)).rounded_tr(px(top));
    if is_open { el } else { el.rounded_bl(px(bot)).rounded_br(px(bot)) }
}

/// Stateful `.ugrp > .useg` wrapper with spring corner-radius and margin transitions.
pub fn apply_ugrp_seg_stateful(
    el: gpui::Stateful<Div>,
    idx: usize,
    open_flags: &[bool],
    reduced: bool,
) -> gpui::Stateful<Div> {
    let out = apply_ugrp_seg_radii(el, idx, open_flags);
    if reduced {
        out
    } else {
        out.transitions(|tr| {
            tr.rounded(crate::motion::spatial_fast())
                .mt(crate::motion::spatial_fast())
                .mb(crate::motion::spatial_fast())
                .bg(crate::motion::effects_standard())
        })
    }
}

/// Groups items by local calendar day, preserving order. Returns `(day_label, [(idx, item)])` pairs.
pub fn group_by_day<'a, T>(items: &'a [T], ts_of: impl Fn(&T) -> f64, now: f64) -> Vec<(String, Vec<(usize, &'a T)>)> {
    let mut groups: Vec<(String, Vec<(usize, &'a T)>)> = Vec::new();
    let mut prev_day: Option<(i32, i32)> = None;
    for (idx, item) in items.iter().enumerate() {
        let ts = ts_of(item);
        let dk = seimei_client::format::day_key(ts);
        if prev_day != Some(dk) {
            prev_day = Some(dk);
            groups.push((seimei_client::format::day_label(ts, now), vec![(idx, item)]));
        } else if let Some(last) = groups.last_mut() {
            last.1.push((idx, item));
        }
    }
    groups
}

/// Human-readable label for a permission mode string.
pub fn mode_label(mode: &str) -> &str {
    match mode {
        "plan" => "Plan first",
        "default" | "" => "Ask first",
        "acceptEdits" => "Allow edits",
        "auto" => "Auto",
        "dontAsk" => "Allowed only",
        "bypassPermissions" => "Bypass",
        other => other,
    }
}

/// Explanatory note for a permission mode string.
pub fn mode_note(mode: &str) -> &str {
    match mode {
        "plan" => "Propose a plan first",
        "default" | "" => "Ask before edits and commands",
        "acceptEdits" => "Commands still ask",
        "auto" => "Agent decides",
        "dontAsk" => "Never asks",
        "bypassPermissions" => "Deny rules still apply",
        _ => "",
    }
}

/// Strips "wants to " prefix and truncates at first ':' for card labels.
pub fn clean_card_label(card: &str) -> String {
    let trimmed = card.strip_prefix("wants to ").unwrap_or(card);
    trimmed.split(':').next().unwrap_or(trimmed).trim().to_string()
}

/// Parsed in-app deep link matching `web/app.js:140-163` (`#thread=<id>`, `#worker/<id>`, `#session/<pid>`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DeepLink {
    Thread(String),
    Worker(String),
    Session(u64),
}

/// Parses `#thread=<id>`, `#worker/<id>`, or `#session/<pid>` (with optional URL prefix and percent-encoding).
pub fn parse_seimei_deep_link(href: &str) -> Option<DeepLink> {
    let trimmed = href.trim();
    let hash = if let Some((_, frag)) = trimmed.split_once('#') { frag } else { return None };
    if let Some(raw) = hash.strip_prefix("thread=") {
        let decoded = percent_decode(raw);
        if !decoded.is_empty() {
            return Some(DeepLink::Thread(decoded));
        }
    } else if let Some(raw) = hash.strip_prefix("worker/") {
        let decoded = percent_decode(raw);
        if !decoded.is_empty() {
            return Some(DeepLink::Worker(decoded));
        }
    } else if let Some(raw) = hash.strip_prefix("session/") {
        let decoded = percent_decode(raw);
        if let Ok(pid) = decoded.parse::<u64>() {
            return Some(DeepLink::Session(pid));
        }
    }
    None
}

/// Stackable overlay layers ordered from highest to lowest z-index / Escape peeling (`web/app.js:186-195`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TopOverlay {
    Confirm,
    TableOrChart,
    Lightbox,
    Artifact,
    Sheet,
    Drawer,
    Detail,
    None,
}

/// Classifies an `ActiveSheet` into its reference z-order layer
pub fn overlay_z_order_for_sheet(sheet: &ActiveSheet) -> TopOverlay {
    match sheet {
        ActiveSheet::TableOverlay { .. } => TopOverlay::TableOrChart,
        ActiveSheet::ArtifactModal { .. } => TopOverlay::Artifact,
        _ => TopOverlay::Sheet,
    }
}

/// Computes the topmost dismissible overlay across confirm, table/chart, lightbox, artifact, sheet, drawer, and detail.
pub fn topmost_overlay(state: &UiState, is_rail: bool) -> TopOverlay {
    if state.confirm.is_some() {
        return TopOverlay::Confirm;
    }
    if let Some(sheet) = &state.sheet
        && overlay_z_order_for_sheet(sheet) == TopOverlay::TableOrChart
    {
        return TopOverlay::TableOrChart;
    }
    if state.lightbox.is_some() {
        return TopOverlay::Lightbox;
    }
    if let Some(sheet) = &state.sheet
        && overlay_z_order_for_sheet(sheet) == TopOverlay::Artifact
    {
        return TopOverlay::Artifact;
    }
    if state.sheet.is_some() {
        return TopOverlay::Sheet;
    }
    if !is_rail && state.drawer_open {
        return TopOverlay::Drawer;
    }
    if state.detail.is_some() {
        return TopOverlay::Detail;
    }
    TopOverlay::None
}

/// Returns true when the currently open sheet has unsaved edits (`sheet.beforeClose` guard,).
pub fn sheet_has_unsaved_changes(app: &SeimeiApp, cx: &App) -> bool {
    if !matches!(app.state.sheet, Some(ActiveSheet::ServerConfig)) {
        return false;
    }
    if app.state.config_dirty {
        return true;
    }
    let Some(saved) = app.state.config_resp.as_ref().map(|r| r.toml.as_str()) else {
        return false;
    };
    let current = app.config_toml_input.read(cx).value();
    current != saved
}

/// Requests closing the active modal sheet, honoring `beforeClose` unsaved-changes guard
/// Returns `true` if closed immediately, `false` if blocked awaiting confirmation.
pub fn request_close_sheet(app: &mut SeimeiApp, cx: &mut Context<SeimeiApp>) -> bool {
    if sheet_has_unsaved_changes(app, cx) {
        app.show_snack("Unsaved config changes. Save or reload before closing.".into(), None, cx);
        return false;
    }
    if matches!(app.state.sheet, Some(ActiveSheet::ServerConfig)) {
        config_editor::clear_form_input_cache();
        app.state.config_form_draft = serde_json::Value::Null;
        app.state.config_folds.clear();
    }
    app.state.sheet = None;
    cx.notify();
    true
}

/// Peels one overlay layer on Escape in exact reference z-order (`confirm -> table/chart -> lightbox -> artifact -> sheet -> drawer -> detail`).
pub fn dismiss_top_overlay(app: &mut SeimeiApp, is_rail: bool, cx: &mut Context<SeimeiApp>) -> bool {
    match topmost_overlay(&app.state, is_rail) {
        TopOverlay::Confirm => {
            app.state.confirm = None;
            cx.notify();
            true
        }
        TopOverlay::TableOrChart | TopOverlay::Artifact => {
            app.state.sheet = None;
            cx.notify();
            true
        }
        TopOverlay::Lightbox => {
            app.state.lightbox = None;
            cx.notify();
            true
        }
        TopOverlay::Sheet => {
            request_close_sheet(app, cx);
            true
        }
        TopOverlay::Drawer => {
            app.state.drawer_open = false;
            cx.notify();
            true
        }
        TopOverlay::Detail => {
            app.close_detail(cx);
            true
        }
        TopOverlay::None => false,
    }
}

/// Renders the active top-level screen inside the rounded `--surface-low` scroll well.
pub fn render_active_screen(app: &SeimeiApp, window: &Window, cx: &mut Context<SeimeiApp>) -> Div {
    let t = &app.theme;
    let width: f32 = window.viewport_size().width.into();
    let wide_margins = has_wide_margins(width);
    let top_radius = if app.state.scrolled { 0.0 } else { M3Shape::XL };
    let reduced = is_reduced_motion();

    let inner: AnyElement = match app.state.tab {
        Tab::Chat => match app.state.lane {
            ChatLane::Chat => {
                chat::render_chat_or_trajectory_with_window(app, false, Some(window), cx).into_any_element()
            }
            ChatLane::Trajectory => {
                chat::render_chat_or_trajectory_with_window(app, true, Some(window), cx).into_any_element()
            }
            ChatLane::Tasks => tasks::render_tasks(app, cx).into_any_element(),
        },
        Tab::Agents => agents::render_agents_list(app, cx).into_any_element(),
        Tab::Threads => threads::render_threads(app, cx).into_any_element(),
        Tab::Search => secondary::render_search_with_window(app, window, cx).into_any_element(),
        Tab::Watches => secondary::render_watches(app, cx).into_any_element(),
        Tab::Files => secondary::render_files(app, cx).into_any_element(),
        Tab::Usage => usage::render_usage_responsive(app, width, cx).into_any_element(),
        Tab::Settings => secondary::render_settings(app, cx).into_any_element(),
    };

    let tab_anim_id: &'static str = match app.state.tab {
        Tab::Chat => "tab-enter-chat",
        Tab::Search => "tab-enter-search",
        Tab::Threads => "tab-enter-threads",
        Tab::Agents => "tab-enter-agents",
        Tab::Watches => "tab-enter-watches",
        Tab::Files => "tab-enter-files",
        Tab::Usage => "tab-enter-usage",
        Tab::Settings => "tab-enter-settings",
    };
    let animated_inner = div().flex_1().min_h_0().flex().flex_col().child(inner).with_animation(
        tab_anim_id,
        page_enter_animation(),
        move |el, delta| {
            if reduced { el } else { el.opacity(delta.clamp(0.0, 1.0)) }
        },
    );

    let well = div()
        .flex_1()
        .min_h_0()
        .mx(px(if wide_margins { 24.0 } else { 0.0 }))
        .rounded_t(px(top_radius))
        .bg(t.surface_low)
        .overflow_hidden()
        .flex()
        .flex_col()
        .child(animated_inner);

    if reduced { well } else { well.transitions(|tr| tr.rounded(effects_standard())) }
}

pub fn render_detail_overlay(app: &SeimeiApp, window: &Window, cx: &mut Context<SeimeiApp>) -> Div {
    let wide_margins = has_wide_margins(window.viewport_size().width.into());
    match &app.state.detail {
        Some(detail) => agents::render_detail_page_responsive(app, detail, wide_margins, cx),
        None => div(),
    }
}

/// Renders the active modal sheet with optional FocusHandle keyboard trapping and `beforeClose` guard.
pub fn render_sheet_focused(
    app: &SeimeiApp,
    sheet: &ActiveSheet,
    focus_handle: Option<&FocusHandle>,
    window: &Window,
    cx: &mut Context<SeimeiApp>,
) -> Div {
    let vw: f32 = window.viewport_size().width.into();
    let rail_inset = if vw >= crate::app::header::RAIL_BREAKPOINT_PX { 280.0 } else { 0.0 };
    crate::components::widgets::with_sheet_rail_inset(rail_inset, || {
        render_sheet_focused_inner(app, sheet, focus_handle, window, cx)
    })
}

fn render_sheet_focused_inner(
    app: &SeimeiApp,
    sheet: &ActiveSheet,
    focus_handle: Option<&FocusHandle>,
    window: &Window,
    cx: &mut Context<SeimeiApp>,
) -> Div {
    if matches!(sheet, ActiveSheet::ThemePicker) {
        return theme_picker::render_theme_picker_focused(app, focus_handle, window, cx);
    }

    let sheet_vp = if matches!(sheet, ActiveSheet::TableOverlay { .. }) { None } else { Some(window.viewport_size()) };
    let inner = with_sheet_viewport(sheet_vp, || match sheet {
        ActiveSheet::ThemePicker => unreachable!(),
        ActiveSheet::ServerConfig => config_editor::render_server_config_sheet(app, cx),
        ActiveSheet::DetailInfo => detail_info::render_detail_info_sheet(app, cx),
        ActiveSheet::RenameThread { thread_id } => detail_info::render_rename_thread_sheet(app, thread_id, cx),
        ActiveSheet::SendThreadSummary { thread_id, summary } => {
            detail_info::render_send_thread_summary_sheet(app, thread_id, summary, cx)
        }
        ActiveSheet::MakeShikigami { thread_id } => detail_info::render_make_shikigami_sheet(app, thread_id, cx),
        ActiveSheet::ThreadTune { kind } => detail_info::render_tune_sheet(app, kind, cx),
        ActiveSheet::TableOverlay { headers, rows, zoom_pct } => {
            crate::components::charts::render_table_overlay(headers, rows, *zoom_pct, &app.theme, cx)
        }
        other => secondary::render_secondary_sheet(app, other, cx),
    });

    if let Some(fh) = focus_handle {
        div()
            .absolute()
            .inset_0()
            .track_focus(fh)
            .on_key_down(cx.listener(|app, ev: &KeyDownEvent, _, cx| {
                if ev.keystroke.key.as_str() == "escape" {
                    cx.stop_propagation();
                    request_close_sheet(app, cx);
                    return;
                }
                cx.stop_propagation();
            }))
            .child(inner)
    } else {
        inner
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::{ConfirmAction, ConfirmDialog, LightboxState};

    #[test]
    fn parses_seimei_deep_links() {
        assert_eq!(parse_seimei_deep_link("#thread=abc-123"), Some(DeepLink::Thread("abc-123".into())));
        assert_eq!(parse_seimei_deep_link("https://host/#thread=my%20id"), Some(DeepLink::Thread("my id".into())));
        assert_eq!(parse_seimei_deep_link("#worker/w_42"), Some(DeepLink::Worker("w_42".into())));
        assert_eq!(parse_seimei_deep_link("#session/9876"), Some(DeepLink::Session(9876)));
        assert_eq!(parse_seimei_deep_link("#session/not-a-pid"), None);
        assert_eq!(parse_seimei_deep_link("#settings"), None);
        assert_eq!(parse_seimei_deep_link("https://example.com"), None);
    }

    #[test]
    fn topmost_overlay_respects_reference_z_order() {
        let mut s = UiState::default();
        assert_eq!(topmost_overlay(&s, false), TopOverlay::None);

        s.drawer_open = true;
        assert_eq!(topmost_overlay(&s, false), TopOverlay::Drawer);
        assert_eq!(topmost_overlay(&s, true), TopOverlay::None);

        s.sheet = Some(ActiveSheet::ThemePicker);
        assert_eq!(topmost_overlay(&s, false), TopOverlay::Sheet);

        s.sheet = Some(ActiveSheet::ArtifactModal { id: "a".into(), title: "D".into(), kind: "h".into(), size: 0 });
        assert_eq!(topmost_overlay(&s, false), TopOverlay::Artifact);

        s.lightbox = Some(LightboxState::new("a.png".into(), None, "a.png".into()));
        assert_eq!(topmost_overlay(&s, false), TopOverlay::Lightbox);

        s.sheet =
            Some(ActiveSheet::TableOverlay { headers: Default::default(), rows: Default::default(), zoom_pct: 100 });
        assert_eq!(topmost_overlay(&s, false), TopOverlay::TableOrChart);

        let dialog = ConfirmDialog {
            headline: "h".into(),
            body: "b".into(),
            confirm_label: "ok".into(),
            danger: false,
            action: ConfirmAction::Logout,
        };
        s.confirm = Some(dialog);
        assert_eq!(topmost_overlay(&s, false), TopOverlay::Confirm);
    }
}
