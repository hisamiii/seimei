//! Material 3 Expressive reusable widgets matching web/style.css tokens, radii, state layers, and keyboard focus.

use std::cell::Cell;
use std::collections::HashMap;
use std::rc::Rc;

use gpui::{
    AnimationExt, AnyElement, AnyView, App, ClickEvent, Context, Div, ElementId, FocusHandle, FontWeight, Hsla,
    InteractiveElement, IntoElement, KeyDownEvent, MouseButton, MouseDownEvent, MouseUpEvent, ParentElement, Pixels,
    Render, ScrollHandle, SharedString, Size, Stateful, StatefulInteractiveElement, StyleRefinement, Styled, Window,
    div, prelude::*, px,
};
use seimei_client::models::EventRecord;
use serde_json::Value;

use crate::assets::{Icon, icon};
use crate::motion::{
    effects_fast, is_reduced_motion, rise_enter_animation, scrim_fade_animation, sheet_enter_animation, spatial_fast,
    stop_in_animation,
};
use crate::theme::{AlphaExt, M3Shape, M3Type, SeimeiTheme, state_layer_hover, state_layer_press, tabular_font};

/// Desktop max-height cap for modal sheets matching `max-height: min(86dvh, 780px)` in web/style.css.
pub const SHEET_MAX_HEIGHT_PX: f32 = 780.0;

/// Breakpoint below which sheets dock to the bottom edge (matching `@media (min-width: 720px)`).
pub const SHEET_BOTTOM_BREAKPOINT_PX: f32 = 720.0;

/// Downward pointer drag threshold in logical pixels to dismiss a bottom-docked sheet (web/sheet.js:113).
pub const SHEET_SWIPE_DISMISS_PX: f32 = 72.0;

/// Default auto-dismiss duration for plain snackbars (web/util.js).
pub const SNACK_TIMEOUT_MS: u64 = 4000;

/// Extended auto-dismiss duration for snackbars with an action button (web/util.js).
pub const SNACK_ACTION_TIMEOUT_MS: u64 = 6000;

/// Returns the snackbar timeout in milliseconds (`6000ms` with an action button, `4000ms` otherwise).
pub fn snack_timeout_ms(has_action: bool) -> u64 {
    if has_action { SNACK_ACTION_TIMEOUT_MS } else { SNACK_TIMEOUT_MS }
}

/// Computes the dynamic snackbar bottom offset in pixels (matching web/util.js:338-395).
/// Uses `16px` on pages without a bottom composer or callbar, or clears the active composer/callbar cleanly.
pub fn snackbar_bottom_offset(has_composer: bool, composer_height_px: Option<f32>, has_callbar: bool) -> f32 {
    if has_callbar {
        return 88.0;
    }
    if has_composer {
        let base = composer_height_px.unwrap_or(52.0).max(52.0);
        return (base + 44.0).min(240.0);
    }
    16.0
}

/// Returns true for keyboard button activation (`Enter` or `Space` with no modifiers).
pub fn is_activate_key(ev: &KeyDownEvent) -> bool {
    let m = ev.keystroke.modifiers;
    !m.control && !m.alt && !m.platform && matches!(ev.keystroke.key.as_str(), "enter" | "space")
}

/// Applies the M3E `:focus-visible` 2px `theme.primary` ring style matching `web/style.css:56-57`.
pub fn focus_ring_style(s: StyleRefinement, theme: &SeimeiTheme) -> StyleRefinement {
    s.border_2().border_color(theme.primary)
}

/// Context passed into `should_autofocus_key` matching `web/autofocus.js` and `web/app.js:199-211`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct AutofocusContext {
    pub has_overlay: bool,
    pub editable_focused: bool,
    pub on_tasks: bool,
    pub voice_call_active: bool,
    pub offline: bool,
    pub has_open_secret_card: bool,
}

/// Action returned by `should_autofocus_key` for `@splitter` to route into the active composer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AutofocusAction {
    InsertText(String),
    Paste,
}

/// Returns true when any unsettled secret approval card is currently open in `events`.
pub fn has_open_secret_card(events: &[EventRecord], outcomes: &HashMap<String, Value>) -> bool {
    events.iter().any(|ev| {
        if ev.kind != "approval" {
            return false;
        }
        let is_secret = ev.extra.get("secret").is_some_and(|v| !v.is_null() && v != &Value::Bool(false));
        if !is_secret {
            return false;
        }
        let aid = ev.str_field("aid").unwrap_or("");
        aid.is_empty() || !outcomes.contains_key(aid)
    })
}

/// Returns the printable string if `ev` is a single printable keystroke (excluding Space), matching `web/autofocus.js`.
pub fn is_printable_autofocus_key(ev: &KeyDownEvent) -> Option<String> {
    let m = ev.keystroke.modifiers;
    if m.control || m.alt || m.platform {
        return None;
    }
    let candidate = ev.keystroke.key_char.as_deref().unwrap_or(ev.keystroke.key.as_str());
    let mut chars = candidate.chars();
    let ch = chars.next()?;
    if chars.next().is_some() {
        return None;
    }
    let cp = ch as u32;
    if cp > 0x20 && cp != 0x7f { Some(ch.to_string()) } else { None }
}

/// Returns true for `Ctrl+V` or `Cmd+V` (XOR ctrl/platform, no alt), matching `web/autofocus.js:27-32`.
pub fn is_paste_autofocus_key(ev: &KeyDownEvent) -> bool {
    let m = ev.keystroke.modifiers;
    if m.alt || (m.control == m.platform) {
        return false;
    }
    ev.keystroke.key.eq_ignore_ascii_case("v")
}

/// Decides whether an unfocused root keydown should autofocus the active composer and insert text or paste.
pub fn should_autofocus_key(ev: &KeyDownEvent, ctx: &AutofocusContext) -> Option<AutofocusAction> {
    if ctx.has_overlay
        || ctx.editable_focused
        || ctx.on_tasks
        || ctx.voice_call_active
        || ctx.offline
        || ctx.has_open_secret_card
    {
        return None;
    }
    if is_paste_autofocus_key(ev) {
        return Some(AutofocusAction::Paste);
    }
    is_printable_autofocus_key(ev).map(AutofocusAction::InsertText)
}

/// Active modal overlay layer ordered from lowest to highest z-index (`web/app.js:186-195`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OverlayLayer {
    None,
    Drawer,
    Sheet,
    Artifact,
    Lightbox,
    TableOrChart,
    Confirm,
}

/// Manages overlay FocusHandles and saves/restores background focus as modal layers open and close.
pub struct OverlayFocus {
    pub confirm: FocusHandle,
    pub table_or_chart: FocusHandle,
    pub lightbox: FocusHandle,
    pub artifact: FocusHandle,
    pub sheet: FocusHandle,
    pub drawer: FocusHandle,
    saved: Option<FocusHandle>,
    active: OverlayLayer,
}

impl OverlayFocus {
    pub fn new(cx: &mut App) -> Self {
        Self {
            confirm: cx.focus_handle(),
            table_or_chart: cx.focus_handle(),
            lightbox: cx.focus_handle(),
            artifact: cx.focus_handle(),
            sheet: cx.focus_handle(),
            drawer: cx.focus_handle(),
            saved: None,
            active: OverlayLayer::None,
        }
    }

    /// Computes the topmost active overlay layer across the full stackable z-order:
    /// `Confirm > TableOrChart > Lightbox > Artifact > Sheet > Drawer`.
    pub fn layer_for_stack(
        confirm: bool,
        table_or_chart: bool,
        lightbox: bool,
        artifact: bool,
        sheet: bool,
        drawer: bool,
    ) -> OverlayLayer {
        if confirm {
            OverlayLayer::Confirm
        } else if table_or_chart {
            OverlayLayer::TableOrChart
        } else if lightbox {
            OverlayLayer::Lightbox
        } else if artifact {
            OverlayLayer::Artifact
        } else if sheet {
            OverlayLayer::Sheet
        } else if drawer {
            OverlayLayer::Drawer
        } else {
            OverlayLayer::None
        }
    }

    pub fn is_overlay_handle(&self, handle: &FocusHandle) -> bool {
        handle == &self.confirm
            || handle == &self.table_or_chart
            || handle == &self.lightbox
            || handle == &self.artifact
            || handle == &self.sheet
            || handle == &self.drawer
    }

    fn handle_for(&self, layer: OverlayLayer) -> Option<&FocusHandle> {
        match layer {
            OverlayLayer::Confirm => Some(&self.confirm),
            OverlayLayer::TableOrChart => Some(&self.table_or_chart),
            OverlayLayer::Lightbox => Some(&self.lightbox),
            OverlayLayer::Artifact => Some(&self.artifact),
            OverlayLayer::Sheet => Some(&self.sheet),
            OverlayLayer::Drawer => Some(&self.drawer),
            OverlayLayer::None => None,
        }
    }

    /// Transitions focus onto the topmost open overlay and restores prior focus once all overlays close.
    pub fn sync(&mut self, desired: OverlayLayer, root_focus: &FocusHandle, window: &mut Window, cx: &mut App) {
        if desired == self.active {
            return;
        }
        if self.active == OverlayLayer::None
            && desired != OverlayLayer::None
            && let Some(prev) = window.focused(cx)
            && !self.is_overlay_handle(&prev)
        {
            self.saved = Some(prev);
        }
        if let Some(target) = self.handle_for(desired) {
            window.focus(target, cx);
        } else if let Some(prev) = self.saved.take() {
            window.focus(&prev, cx);
        } else {
            window.focus(root_focus, cx);
        }
        self.active = desired;
    }
}

/// Compact M3 hover tooltip view rendered by `icon_btn_titled` and `tooltip_view`.
pub struct TooltipPill {
    text: SharedString,
    bg: Hsla,
    fg: Hsla,
    border: Hsla,
}

impl Render for TooltipPill {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        M3Type::LABEL_MD.apply(
            div()
                .pad_xy(10.0, 5.0)
                .surface(M3Shape::SM, self.bg)
                .border_1()
                .border_color(self.border)
                .text_color(self.fg)
                .shadow_sm()
                .child(self.text.clone()),
        )
    }
}

/// Builds a GPUI tooltip closure styled with inverse M3 surface colors.
pub fn tooltip_view(
    text: impl Into<SharedString>,
    theme: &SeimeiTheme,
) -> impl Fn(&mut Window, &mut App) -> AnyView + 'static {
    let text = text.into();
    let bg = theme.text;
    let fg = theme.surface;
    let border = theme.outline.with_alpha(0.25);
    move |_window, cx| cx.new(|_| TooltipPill { text: text.clone(), bg, fg, border }).into()
}

/// Helper returning exact outer/inner corner radii for a connected segmented group (`.tgrp`, `.agroup`, `.flist`, `.alist`).
/// Returns `(top_outer, bottom_outer)` radii for an M3E segmented list row: 16px outer, 4px inner corners.
pub fn m3e_list_edge_radii(index: usize, count: usize) -> (f32, f32) {
    (if index == 0 { M3Shape::LG } else { M3Shape::XS }, if index + 1 >= count { M3Shape::LG } else { M3Shape::XS })
}

pub fn apply_group_radii<E: Styled>(el: E, index: usize, count: usize, _outer: f32, _inner: f32) -> E {
    // M3E segmented lists: 16px outer corners, 4px inner corners, 2px gaps between rows.
    let (top, bottom) = m3e_list_edge_radii(index, count);
    el.rounded_tl(px(top)).rounded_tr(px(top)).rounded_bl(px(bottom)).rounded_br(px(bottom))
}

/// Concise builder chains for common layout, surface, text, and spacing combinations.
pub trait StyledExt: Sized {
    fn row(self, gap: f32) -> Self;
    fn col(self, gap: f32) -> Self;
    fn flex_center(self) -> Self;
    fn surface(self, radius: f32, bg: Hsla) -> Self;
    fn text_tone(self, size: f32, color: Hsla) -> Self;
    fn pad_xy(self, x: f32, y: f32) -> Self;
}

impl<E: Styled + Sized> StyledExt for E {
    fn row(self, gap: f32) -> Self {
        self.flex().items_center().gap(px(gap))
    }
    fn col(self, gap: f32) -> Self {
        self.flex().flex_col().gap(px(gap))
    }
    fn flex_center(self) -> Self {
        self.flex().items_center().justify_center()
    }
    fn surface(self, radius: f32, bg: Hsla) -> Self {
        self.rounded(px(radius)).bg(bg)
    }
    fn text_tone(self, size: f32, color: Hsla) -> Self {
        self.text_size(px(size)).text_color(color)
    }
    fn pad_xy(self, x: f32, y: f32) -> Self {
        self.px(px(x)).py(px(y))
    }
}

pub fn apply_stateful_group_radii(
    el: Stateful<Div>,
    index: usize,
    count: usize,
    outer: f32,
    inner: f32,
) -> Stateful<Div> {
    let _ = (outer, inner);
    apply_group_radii(el, index, count, outer, inner)
}

fn apply_interactive_state(
    el: Stateful<Div>,
    fg: Hsla,
    bg: Hsla,
    morph_radius: bool,
    focus_theme: Option<&SeimeiTheme>,
) -> Stateful<Div> {
    let reduced = is_reduced_motion();
    let (hover, press) = (state_layer_hover(fg, bg), state_layer_press(fg, bg));
    let mut el = el.cursor_pointer().hover(move |s| s.bg(hover)).active(move |s| {
        let s = s.bg(press);
        if morph_radius && !reduced { s.rounded(px(M3Shape::MD)) } else { s }
    });
    if let Some(t) = focus_theme {
        el = el.focus_visible(|s| focus_ring_style(s, t));
    }
    if !reduced {
        el = if morph_radius {
            el.transitions(|t| t.rounded(spatial_fast()).bg(effects_fast()))
        } else {
            el.transitions(|t| t.bg(effects_fast()))
        };
    }
    el
}

fn pill_btn(
    id: impl Into<ElementId>,
    label: impl Into<String>,
    bg: Hsla,
    fg: Hsla,
    semibold: bool,
    theme: &SeimeiTheme,
) -> Stateful<Div> {
    let mut el = M3Type::LABEL_LG
        .apply(div().id(id).h(px(48.0)).px(px(24.0)).rounded(px(24.0)).bg(bg).text_color(fg).flex_center().gap(px(8.0)))
        .child(label.into());
    if semibold {
        el = el.font_weight(FontWeight::SEMIBOLD);
    }
    apply_interactive_state(el, fg, bg, true, Some(theme))
}

/// M3E filled primary pill button (`.btn.filled`, 48px height, morphs corner radius on active).
pub fn filled_pill(id: impl Into<ElementId>, label: impl Into<String>, theme: &SeimeiTheme) -> Stateful<Div> {
    pill_btn(id, label, theme.primary, theme.on_primary, true, theme)
}

/// M3E tonal pill button (`.btn.tonal`).
pub fn tonal_pill(id: impl Into<ElementId>, label: impl Into<String>, theme: &SeimeiTheme) -> Stateful<Div> {
    pill_btn(id, label, theme.tonal, theme.on_tonal, false, theme)
}

/// M3E text button (`.btn.text`).
pub fn text_btn(
    id: impl Into<ElementId>,
    label: impl Into<String>,
    danger: bool,
    theme: &SeimeiTheme,
) -> Stateful<Div> {
    let fg = if danger { theme.error } else { theme.primary };
    let el = M3Type::LABEL_LG
        .apply(
            div()
                .id(id)
                .h(px(48.0))
                .px(px(16.0))
                .surface(24.0, fg.with_alpha(0.0))
                .text_color(fg)
                .row(0.0)
                .justify_center(),
        )
        .child(label.into());
    apply_interactive_state(el, fg, gpui::transparent_black(), false, Some(theme))
}

/// Circular 48x48 header / toolbar icon button (`.icon-btn`) with M3E hover/press state layers.
pub fn icon_btn(id: impl Into<ElementId>, kind: Icon, icon_size: f32, color: Hsla) -> Stateful<Div> {
    let el = div()
        .id(id)
        .size(px(48.0))
        .flex_none()
        .rounded_full()
        .bg(color.with_alpha(0.0))
        .flex_center()
        .child(icon(kind, icon_size, color));
    apply_interactive_state(el, color, gpui::transparent_black(), false, None)
}

/// Circular 48x48 header / toolbar icon button with `:focus-visible` ring and M3 hover tooltip
pub fn icon_btn_titled(
    id: impl Into<ElementId>,
    kind: Icon,
    icon_size: f32,
    color: Hsla,
    title: impl Into<SharedString>,
    theme: &SeimeiTheme,
) -> Stateful<Div> {
    icon_btn(id, kind, icon_size, color)
        .focus_visible(|s| focus_ring_style(s, theme))
        .tooltip(tooltip_view(title, theme))
}

/// Compact 40px tonal action pill used by detail header actions.
pub fn tonal_action_btn(id: &'static str, label: impl Into<String>, theme: &SeimeiTheme) -> Stateful<Div> {
    let el = M3Type::LABEL_LG
        .apply(
            div()
                .id(id)
                .h(px(40.0))
                .px(px(16.0))
                .surface(20.0, theme.tonal)
                .text_color(theme.on_tonal)
                .flex()
                .items_center(),
        )
        .child(label.into());
    apply_interactive_state(el, theme.on_tonal, theme.tonal, true, None)
}

/// Shared composer dock shell (`mt(-28)`, top-rounded container surface, 8px stack gap).
pub fn composer_dock_shell(theme: &SeimeiTheme) -> Div {
    div()
        .occlude()
        .flex_none()
        .mt(px(-28.0))
        .px(px(12.0))
        .pt(px(10.0))
        .pb(px(12.0))
        .rounded_t(px(M3Shape::XL))
        .bg(theme.container)
        .col(8.0)
}

/// Shared 52px-high composer text field shell.
pub fn composer_field_shell(theme: &SeimeiTheme) -> Div {
    div()
        .flex_1()
        .min_w_0()
        .min_h(px(52.0))
        .surface(28.0, theme.container_high)
        .flex()
        .items_end()
        .pl(px(4.0))
        .pr(px(8.0))
}

/// Shared composer send button; `styled` keeps the hover/active treatment for the main chat composer.
pub fn composer_send_button(
    id: &'static str,
    enabled: bool,
    styled: bool,
    theme: &SeimeiTheme,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> AnyElement {
    let bg = if enabled { theme.primary } else { theme.text.with_alpha(0.12) };
    let hover = state_layer_hover(theme.on_primary, bg);
    let reduced = is_reduced_motion();
    let mut el = div()
        .id(id)
        .size(px(52.0))
        .flex_none()
        .rounded_full()
        .bg(bg)
        .flex_center()
        .when(enabled, |el| {
            let el = el.cursor_pointer();
            if styled {
                el.hover(move |s| s.bg(hover)).active(|s| s.rounded(px(M3Shape::MD))).on_click(on_click)
            } else {
                el.on_click(on_click)
            }
        })
        .child(icon(Icon::Send, 20.0, if enabled { theme.on_primary } else { theme.text.with_alpha(0.38) }));
    if styled && !reduced {
        el = el.transitions(|tr| tr.rounded(spatial_fast()).bg(effects_fast()));
    }
    el.into_any_element()
}

/// Shared composer stop button with pending dimming and pill-to-LG enter animation.
pub fn composer_stop_button(
    id: &'static str,
    anim_id: &'static str,
    pending: bool,
    morph_active: bool,
    child: AnyElement,
    theme: &SeimeiTheme,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> AnyElement {
    let reduced = is_reduced_motion();
    let hover = state_layer_hover(theme.on_primary_container, theme.primary_container);
    let mut btn = div()
        .id(id)
        .size(px(52.0))
        .flex_none()
        .surface(M3Shape::LG, theme.primary_container)
        .flex_center()
        .when(pending, |el| el.opacity(0.55))
        .child(child);
    if !pending {
        btn = btn
            .cursor_pointer()
            .hover(move |s| s.bg(hover))
            .active(move |s| if morph_active { s.rounded(px(M3Shape::MD)) } else { s })
            .on_click(on_click);
    }
    if !reduced {
        btn = btn.transitions(|tr| tr.rounded(spatial_fast()).bg(effects_fast()));
    }
    btn.with_animation(anim_id, stop_in_animation(reduced), move |el, delta| {
        if reduced {
            el
        } else {
            let r = 26.0 + (M3Shape::LG - 26.0) * delta.clamp(0.0, 1.0);
            el.rounded(px(r))
        }
    })
    .into_any_element()
}

/// Numeric unread/attention pill badge (`.nbadge`) with OpenType tabular numerals.
pub fn count_badge(n: u32, attention: bool, theme: &SeimeiTheme) -> Div {
    let (bg, fg) = if attention { (theme.warn, theme.on_warn) } else { (theme.primary, theme.on_primary) };
    let text = if n > 99 { "99+".to_string() } else { n.to_string() };
    M3Type::LABEL_SM
        .apply(
            div()
                .min_w(px(18.0))
                .h(px(18.0))
                .px(px(5.0))
                .surface(9.0, bg)
                .font(tabular_font())
                .text_color(fg)
                .row(0.0)
                .justify_center(),
        )
        .font_weight(FontWeight::SEMIBOLD)
        .child(text)
}

/// Connected M3E segmented button (`.tview` / `.tseg` / `.seg` at 48px, or compact `.uscope` at 36px).
#[allow(clippy::too_many_arguments)]
pub fn connected_segmented_button(
    id: impl Into<ElementId>,
    label: impl Into<String>,
    index: usize,
    total: usize,
    selected: bool,
    compact: bool,
    surface_bg: Hsla,
    theme: &SeimeiTheme,
) -> Stateful<Div> {
    let (bg, fg, weight) = if selected {
        (theme.primary, theme.on_primary, FontWeight::SEMIBOLD)
    } else {
        (surface_bg, theme.text_2, FontWeight::MEDIUM)
    };
    let height = if compact { 40.0 } else { 48.0 };
    let outer = if compact { M3Shape::LG } else { height * 0.5 };
    let inner = M3Shape::XS;
    let (tl, tr, bl, br) = if selected || total <= 1 {
        (outer, outer, outer, outer)
    } else if index == 0 {
        (outer, inner, outer, inner)
    } else if index + 1 == total {
        (inner, outer, inner, outer)
    } else {
        (inner, inner, inner, inner)
    };
    let el = M3Type::LABEL_LG
        .apply(
            div()
                .id(id)
                .flex_1()
                .min_w_0()
                .h(px(height))
                .px(px(if compact { 12.0 } else { 14.0 }))
                .bg(bg)
                .text_color(fg)
                .rounded_tl(px(tl))
                .rounded_tr(px(tr))
                .rounded_bl(px(bl))
                .rounded_br(px(br))
                .row(0.0)
                .justify_center(),
        )
        .font_weight(weight)
        .child(label.into());
    apply_interactive_state(el, fg, bg, true, Some(theme))
}

/// Connected M3E segmented button row (`.tview` / `.tseg` / `.seg`, 48px height).
pub fn segmented_button(
    id: impl Into<ElementId>,
    label: impl Into<String>,
    index: usize,
    total: usize,
    selected: bool,
    surface_bg: Hsla,
    theme: &SeimeiTheme,
) -> Stateful<Div> {
    connected_segmented_button(id, label, index, total, selected, false, surface_bg, theme)
}

/// Reusable Material 3 toggle switch (`48x28` pill track, `16px -> 20px` thumb) matching `web/style.css:930-939`.
pub fn m3_switch(id: impl Into<ElementId>, checked: bool, theme: &SeimeiTheme) -> Stateful<Div> {
    let id = id.into();
    let thumb_id = ElementId::Name(SharedString::from(format!("{id:?}-thumb")));
    let track_bg = if checked { theme.primary } else { theme.surface };
    let border_col = if checked { theme.primary } else { theme.outline };
    let thumb_bg = if checked { theme.on_primary } else { theme.outline };
    let thumb_size = if checked { 20.0 } else { 16.0 };
    // Inside 48x28 track with 2px border (44px inner width): 4px left unchecked, 22px left checked (2px right inset).
    let thumb_ml = if checked { 22.0 } else { 4.0 };
    let hover = state_layer_hover(if checked { theme.on_primary } else { theme.text }, track_bg);
    let press = state_layer_press(if checked { theme.on_primary } else { theme.text }, track_bg);
    let reduced = is_reduced_motion();

    let mut thumb = div().id(thumb_id).ml(px(thumb_ml)).size(px(thumb_size)).rounded_full().bg(thumb_bg);
    if !reduced {
        thumb = thumb.transitions(|t| t.ml(spatial_fast()).size(spatial_fast()).bg(effects_fast()));
    }
    let track = div()
        .id(id)
        .flex_none()
        .w(px(48.0))
        .h(px(28.0))
        .rounded_full()
        .bg(track_bg)
        .border_2()
        .border_color(border_col)
        .row(0.0)
        .cursor_pointer()
        .focus_visible(|s| focus_ring_style(s, theme))
        .hover(move |s| s.bg(hover))
        .active(move |s| s.bg(press))
        .child(thumb);
    if reduced { track } else { track.transitions(|t| t.bg(effects_fast()).border_color(effects_fast())) }
}

/// Options for rendering a focus-trapped, scrollable M3E modal sheet (centered >=720px, bottom-docked <720px).
pub struct ModalSheetOptions<'a> {
    pub scrim_id: ElementId,
    pub body_scroll_id: ElementId,
    pub max_width: f32,
    pub viewport: Option<Size<Pixels>>,
    pub focus_handle: Option<&'a FocusHandle>,
    pub scroll_handle: Option<&'a ScrollHandle>,
}

/// Centered or bottom-docked M3E modal sheet with scrollable body, desktop height cap, swipe-down dismiss, and focus trap.
pub fn modal_sheet_with_options(
    opts: ModalSheetOptions<'_>,
    theme: &SeimeiTheme,
    on_close: impl Fn(&mut Window, &mut App) + 'static,
    body: AnyElement,
) -> Div {
    let on_close = Rc::new(on_close);
    let on_close_scrim = on_close.clone();
    let reduced = is_reduced_motion();

    let (is_bottom, explicit_max_h) = match opts.viewport {
        Some(vp) => {
            let vw: f32 = vp.width.into();
            let vh: f32 = vp.height.into();
            let bottom = vw < SHEET_BOTTOM_BREAKPOINT_PX;
            let cap = if bottom { (vh * 0.90).max(200.0) } else { (vh * 0.86).clamp(200.0, SHEET_MAX_HEIGHT_PX) };
            (bottom, Some(cap))
        }
        None => (false, None),
    };

    let modal_handle =
        opts.scroll_handle.cloned().unwrap_or_else(|| crate::smooth_scroll::handle_for(crate::smooth_scroll::MODAL));
    let scroll_body = crate::smooth_scroll::bind(
        div().id(opts.body_scroll_id).w_full().flex_auto().min_h_0().overflow_y_scroll().child(body),
        crate::smooth_scroll::MODAL,
        &modal_handle,
    );

    // Track downward pointer drag on the bottom sheet handle to dismiss past 72px (web/sheet.js:90-115).
    let drag_start_y: Rc<Cell<Option<f32>>> = Rc::new(Cell::new(None));
    let drag_start_up_root = drag_start_y.clone();
    let on_close_swipe_root = on_close.clone();

    let rail_inset = if is_bottom { 0.0 } else { ACTIVE_SHEET_RAIL_INSET.with(Cell::get) };
    let card_inner = if is_bottom {
        let drag_start_down = drag_start_y.clone();
        let drag_start_up = drag_start_y.clone();
        let scroll_for_drag = Some(modal_handle.clone());
        let on_close_swipe = on_close.clone();

        let handle_bar = div()
            .id("sheet-drag-handle")
            .w_full()
            .py(px(6.0))
            .flex()
            .justify_center()
            .cursor_grab()
            .on_mouse_down(MouseButton::Left, move |ev: &MouseDownEvent, _, cx| {
                cx.stop_propagation();
                let at_top = scroll_for_drag.as_ref().map(|h| f32::from(h.offset().y) >= -1.0).unwrap_or(true);
                if at_top {
                    drag_start_down.set(Some(ev.position.y.into()));
                }
            })
            .child(div().w(px(32.0)).h(px(4.0)).rounded_full().bg(theme.outline.with_alpha(0.45)));

        div()
            .relative()
            .w_full()
            .max_h(px(explicit_max_h.unwrap_or(SHEET_MAX_HEIGHT_PX)))
            .rounded_t(px(M3Shape::XL))
            .bg(theme.container)
            .pt(px(2.0))
            .px(px(20.0))
            .pb(px(16.0))
            .col(6.0)
            .overflow_hidden()
            .shadow_lg()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_mouse_up(MouseButton::Left, move |ev: &MouseUpEvent, window, cx| {
                if let Some(y0) = drag_start_up.take() {
                    let y1: f32 = ev.position.y.into();
                    if y1 - y0 > SHEET_SWIPE_DISMISS_PX {
                        on_close_swipe(window, cx);
                    }
                }
            })
            .child(handle_bar)
            .child(scroll_body)
            .with_animation("sheet-bottom-enter", sheet_enter_animation(reduced), move |el, delta| {
                if reduced { el } else { el.mt(px((1.0 - delta) * 48.0)).opacity(delta.clamp(0.0, 1.0)) }
            })
            .into_any_element()
    } else if let Some(cap) = explicit_max_h {
        div()
            .relative()
            .w_full()
            .max_w(px(opts.max_width))
            .ml(px(rail_inset))
            .max_h(px(cap))
            .surface(M3Shape::XL, theme.container)
            .pt(px(22.0))
            .px(px(24.0))
            .pb(px(24.0))
            .col(0.0)
            .overflow_hidden()
            .shadow_lg()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(scroll_body)
            .with_animation("sheet-card-enter", sheet_enter_animation(reduced), move |el, delta| {
                if reduced { el } else { el.mt(px((1.0 - delta) * 20.0)).opacity(delta.clamp(0.0, 1.0)) }
            })
            .into_any_element()
    } else {
        // Without explicit viewport height, nest 86% relative cap with the 780px desktop ceiling.
        div()
            .relative()
            .w_full()
            .max_w(px(opts.max_width))
            .ml(px(rail_inset))
            .max_h(gpui::relative(0.86))
            .col(0.0)
            .child(
                div()
                    .w_full()
                    .flex_initial()
                    .min_h_0()
                    .max_h(px(SHEET_MAX_HEIGHT_PX))
                    .surface(M3Shape::XL, theme.container)
                    .pt(px(22.0))
                    .px(px(24.0))
                    .pb(px(24.0))
                    .col(0.0)
                    .overflow_hidden()
                    .shadow_lg()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(scroll_body),
            )
            .with_animation("sheet-card-enter-fallback", sheet_enter_animation(reduced), move |el, delta| {
                if reduced { el } else { el.opacity(delta.clamp(0.0, 1.0)) }
            })
            .into_any_element()
    };

    let mut root = div().absolute().inset_0().occlude().flex().justify_center();
    if is_bottom {
        root = root.items_end().on_mouse_up(MouseButton::Left, move |ev: &MouseUpEvent, window, cx| {
            if let Some(y0) = drag_start_up_root.take() {
                let y1: f32 = ev.position.y.into();
                if y1 - y0 > SHEET_SWIPE_DISMISS_PX {
                    on_close_swipe_root(window, cx);
                }
            }
        });
    } else {
        root = root.items_center().p(px(24.0));
    }

    if let Some(fh) = opts.focus_handle {
        let on_close_key = on_close;
        root = root.track_focus(fh).on_key_down(move |ev: &KeyDownEvent, window, cx| {
            if ev.keystroke.key.as_str() == "escape" {
                cx.stop_propagation();
                on_close_key(window, cx);
                return;
            }
            cx.stop_propagation();
        });
    }

    let scrim = div()
        .id(opts.scrim_id)
        .absolute()
        .inset_0()
        .bg(gpui::black().with_alpha(0.5))
        .on_click(move |_, window, cx| {
            on_close_scrim(window, cx);
        })
        .with_animation("sheet-scrim-fade", scrim_fade_animation(reduced), move |el, delta| {
            if reduced { el } else { el.opacity(delta.clamp(0.0, 1.0)) }
        });

    root.child(scrim).child(card_inner)
}

thread_local! {
    static ACTIVE_SHEET_VIEWPORT: Cell<Option<Size<Pixels>>> = const { Cell::new(None) };
    static ACTIVE_SHEET_RAIL_INSET: Cell<f32> = const { Cell::new(0.0) };
}

/// Scopes the active viewport size while rendering a sheet so `modal_sheet` docks to the bottom below `720px`.
pub fn with_sheet_viewport<R>(viewport: Option<Size<Pixels>>, f: impl FnOnce() -> R) -> R {
    ACTIVE_SHEET_VIEWPORT.with(|cell| {
        let prev = cell.replace(viewport);
        let out = f();
        cell.set(prev);
        out
    })
}

/// Scopes the expanded rail width while rendering a desktop sheet so it centers in the content pane.
pub fn with_sheet_rail_inset<R>(inset: f32, f: impl FnOnce() -> R) -> R {
    ACTIVE_SHEET_RAIL_INSET.with(|cell| {
        let prev = cell.replace(inset);
        let out = f();
        cell.set(prev);
        out
    })
}

/// Centered or bottom-docked M3E modal / sheet card over a dimmed occluding scrim with scrollable body and 780px desktop cap.
pub fn modal_sheet(
    scrim_id: impl Into<ElementId>,
    max_width: f32,
    theme: &SeimeiTheme,
    on_close: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    body: AnyElement,
) -> Div {
    let viewport = ACTIVE_SHEET_VIEWPORT.with(Cell::get);
    modal_sheet_with_options(
        ModalSheetOptions {
            scrim_id: scrim_id.into(),
            body_scroll_id: "modal-sheet-body-scroll".into(),
            max_width,
            viewport,
            focus_handle: None,
            scroll_handle: None,
        },
        theme,
        move |window, cx| {
            on_close(&ClickEvent::Keyboard(gpui::KeyboardClickEvent::default()), window, cx);
        },
        body,
    )
}

/// Empty state block (`.empty`).
pub fn empty_state(title: impl Into<String>, subtitle: impl Into<String>, theme: &SeimeiTheme) -> Div {
    div()
        .w_full()
        .py(px(64.0))
        .px(px(24.0))
        .col(0.0)
        .items_center()
        .gap(px(6.0))
        .child(M3Type::TITLE_MD.apply(div().text_color(theme.text)).child(title.into()))
        .child(M3Type::BODY_MD.apply(div().text_color(theme.text_3)).child(subtitle.into()))
}

/// Computes the confirm dialog width matching `width: min(312px, calc(100vw - 48px))`
pub fn confirm_dialog_width(viewport_width: f32) -> f32 {
    312.0_f32.min((viewport_width - 48.0).max(240.0))
}

/// Focus-trapped M3 confirmation dialog (`.dlg`) with responsive narrow width (`min(312, vw - 48)`).
pub fn confirm_dialog_view_responsive(
    dialog: crate::state::ConfirmDialog,
    viewport_width: Option<f32>,
    theme: &SeimeiTheme,
    focus_handle: &FocusHandle,
    on_cancel: impl Fn(&mut Window, &mut App) + 'static,
    on_confirm: impl Fn(&mut Window, &mut App) + 'static,
) -> Div {
    let on_cancel = Rc::new(on_cancel);
    let on_confirm = Rc::new(on_confirm);
    let cancel_scrim = on_cancel.clone();
    let cancel_btn = on_cancel.clone();
    let confirm_btn = on_confirm.clone();
    let reduced = is_reduced_motion();

    let mut card = div()
        .relative()
        .p(px(24.0))
        .surface(M3Shape::XL, theme.container_high)
        .shadow_lg()
        .col(0.0)
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation());

    card = match viewport_width {
        Some(vw) => card.w(px(confirm_dialog_width(vw))),
        None => card.w(px(312.0)).max_w(gpui::relative(0.9)),
    };

    card = card
        .child(
            div()
                .mb(px(16.0))
                .text_size(px(24.0))
                .line_height(px(32.0))
                .font_weight(FontWeight::NORMAL)
                .text_color(theme.text)
                .child(dialog.headline),
        )
        .child(M3Type::BODY_MD.apply(div().mb(px(24.0)).text_color(theme.text_2)).child(dialog.body))
        .child(
            div()
                .flex()
                .justify_end()
                .gap(px(8.0))
                .child(
                    text_btn("confirm-cancel", "Cancel", false, theme)
                        .px(px(12.0))
                        .on_click(move |_, window, cx| cancel_btn(window, cx)),
                )
                .child(
                    text_btn("confirm-ok", dialog.confirm_label, dialog.danger, theme)
                        .px(px(12.0))
                        .on_click(move |_, window, cx| confirm_btn(window, cx)),
                ),
        );

    div()
        .absolute()
        .inset_0()
        .occlude()
        .flex_center()
        .p(px(24.0))
        .track_focus(focus_handle)
        .on_key_down(move |ev: &KeyDownEvent, window, cx| {
            let m = ev.keystroke.modifiers;
            match ev.keystroke.key.as_str() {
                "escape" => {
                    cx.stop_propagation();
                    on_cancel(window, cx);
                }
                "enter" if !m.control && !m.alt && !m.platform => {
                    cx.stop_propagation();
                    on_confirm(window, cx);
                }
                _ => {
                    cx.stop_propagation();
                }
            }
        })
        .child(
            div()
                .id("confirm-scrim")
                .absolute()
                .inset_0()
                .bg(gpui::black().with_alpha(0.5))
                .on_click(move |_, window, cx| cancel_scrim(window, cx))
                .with_animation("confirm-scrim-fade", scrim_fade_animation(reduced), move |el, delta| {
                    if reduced { el } else { el.opacity(delta.clamp(0.0, 1.0)) }
                }),
        )
        .child(card.with_animation("confirm-card-enter", sheet_enter_animation(reduced), move |el, delta| {
            if reduced { el } else { el.opacity(delta.clamp(0.0, 1.0)) }
        }))
}

/// Bottom floating snackbar (`.snack`) with configurable bottom offset, viewport width, and rail centering.
#[allow(clippy::too_many_arguments)]
pub fn snackbar_view_positioned(
    snack: crate::state::SnackMessage,
    bottom_px: f32,
    viewport_width: Option<f32>,
    is_rail: bool,
    center_on_viewport: bool,
    theme: &SeimeiTheme,
    on_action: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    on_dismiss: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Div {
    let has_action = snack.action_label.is_some();
    let max_w = viewport_width.map(|vw| 560.0_f32.min((vw - 32.0).max(240.0))).unwrap_or(560.0);
    let action_min_w = viewport_width.map(|vw| 344.0_f32.min((vw - 32.0).max(240.0))).unwrap_or(344.0);

    let mut bar = M3Type::BODY_MD.apply(
        div()
            .max_w(px(max_w))
            .min_h(px(48.0))
            .surface(M3Shape::SM, theme.text)
            .text_color(theme.surface)
            .shadow_md()
            .flex()
            .items_center(),
    );

    if has_action {
        bar = bar.min_w(px(action_min_w)).pl(px(16.0)).pr(px(4.0)).py(px(4.0)).gap(px(4.0));
    } else {
        bar = bar.px(px(16.0)).py(px(14.0));
    }

    let reduced = is_reduced_motion();
    bar = bar.child(div().flex_1().min_w_0().child(snack.text));

    if let Some(lbl) = snack.action_label {
        let action_hover = state_layer_hover(theme.inverse_primary, theme.text);
        let action_press = state_layer_press(theme.inverse_primary, theme.text);
        let close_hover = state_layer_hover(theme.surface, theme.text);
        let close_press = state_layer_press(theme.surface, theme.text);
        let mut act = M3Type::LABEL_LG
            .apply(
                div()
                    .id("snack-action")
                    .flex_none()
                    .min_h(px(48.0))
                    .px(px(16.0))
                    .surface(24.0, theme.text)
                    .text_color(theme.inverse_primary)
                    .flex_center()
                    .cursor_pointer()
                    .focus_visible(|s| focus_ring_style(s, theme))
                    .hover(move |s| s.bg(action_hover))
                    .active(move |s| s.bg(action_press))
                    .on_click(on_action),
            )
            .font_weight(FontWeight::SEMIBOLD)
            .child(lbl);
        let mut cls = div()
            .id("snack-close")
            .flex_none()
            .size(px(40.0))
            .rounded_full()
            .bg(theme.text)
            .flex_center()
            .cursor_pointer()
            .focus_visible(|s| focus_ring_style(s, theme))
            .hover(move |s| s.bg(close_hover))
            .active(move |s| s.bg(close_press))
            .on_click(on_dismiss)
            .child(icon(Icon::Close, 18.0, theme.surface.with_alpha(0.8)));
        if !reduced {
            act = act.transitions(|tr| tr.bg(effects_fast()));
            cls = cls.transitions(|tr| tr.bg(effects_fast()));
        }
        bar = bar.child(act).child(cls);
    }

    let animated_bar = bar.with_animation("snack-enter", rise_enter_animation(reduced), move |el, delta| {
        if reduced {
            el
        } else {
            let t = delta.clamp(0.0, 1.0);
            el.opacity(t).mb(px((1.0 - t) * -10.0))
        }
    });

    let left_offset = if is_rail && !center_on_viewport { 280.0 } else { 0.0 };
    div()
        .absolute()
        .left(px(left_offset))
        .right_0()
        .bottom(px(bottom_px))
        .flex()
        .justify_center()
        .px(px(16.0))
        .child(animated_bar)
}

/// Positions a floating context menu at window cursor `(x, y)`, flipping left or up when it would overflow the viewport.
pub(crate) fn clamp_context_menu_pos(
    x: f32,
    y: f32,
    menu_w: f32,
    menu_h: f32,
    viewport_w: f32,
    viewport_h: f32,
) -> (f32, f32) {
    const MARGIN: f32 = 8.0;
    let max_x = (viewport_w - menu_w - MARGIN).max(MARGIN);
    let max_y = (viewport_h - menu_h - MARGIN).max(MARGIN);
    let left =
        if x + menu_w + MARGIN > viewport_w && x - menu_w >= MARGIN { x - menu_w } else { x.clamp(MARGIN, max_x) };
    let top =
        if y + menu_h + MARGIN > viewport_h && y - menu_h >= MARGIN { y - menu_h } else { y.clamp(MARGIN, max_y) };
    (left, top)
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{Keystroke, Modifiers};

    fn key_event(key: &str, key_char: Option<&str>, modifiers: Modifiers) -> KeyDownEvent {
        KeyDownEvent {
            keystroke: Keystroke { modifiers, key: key.to_string(), key_char: key_char.map(String::from) },
            is_held: false,
            prefer_character_input: false,
        }
    }

    #[test]
    fn overlay_layer_priority_matches_reference_z_order() {
        let layer = |c, l, s, d| OverlayFocus::layer_for_stack(c, false, l, false, s, d);
        assert_eq!(layer(false, false, false, false), OverlayLayer::None);
        assert_eq!(layer(false, false, false, true), OverlayLayer::Drawer);
        assert_eq!(layer(false, false, true, true), OverlayLayer::Sheet);
        assert_eq!(layer(false, true, true, true), OverlayLayer::Lightbox);
        assert_eq!(layer(true, true, true, true), OverlayLayer::Confirm);

        assert_eq!(OverlayFocus::layer_for_stack(false, true, true, true, true, true), OverlayLayer::TableOrChart);
        assert_eq!(OverlayFocus::layer_for_stack(false, false, false, true, true, true), OverlayLayer::Artifact);
    }

    #[test]
    fn autofocus_routes_printable_and_paste_and_yields_on_guards() {
        let ok_ctx = AutofocusContext::default();
        assert_eq!(
            should_autofocus_key(&key_event("a", Some("a"), Modifiers::none()), &ok_ctx),
            Some(AutofocusAction::InsertText("a".into()))
        );
        // Space never triggers autofocus (scrolls / activates buttons).
        assert_eq!(should_autofocus_key(&key_event("space", Some(" "), Modifiers::none()), &ok_ctx), None);
        // Non-printable named keys never trigger autofocus.
        assert_eq!(should_autofocus_key(&key_event("enter", None, Modifiers::none()), &ok_ctx), None);
        assert_eq!(should_autofocus_key(&key_event("escape", None, Modifiers::none()), &ok_ctx), None);
        // Ctrl+V and Cmd+V trigger paste; Ctrl+C and Alt+V do not.
        assert_eq!(
            should_autofocus_key(&key_event("v", None, Modifiers::control()), &ok_ctx),
            Some(AutofocusAction::Paste)
        );
        assert_eq!(
            should_autofocus_key(&key_event("v", None, Modifiers::command()), &ok_ctx),
            Some(AutofocusAction::Paste)
        );
        assert_eq!(should_autofocus_key(&key_event("c", None, Modifiers::control()), &ok_ctx), None);
        assert_eq!(should_autofocus_key(&key_event("v", None, Modifiers::alt()), &ok_ctx), None);

        // Guards yield autofocus.
        for blocked in [
            AutofocusContext { has_overlay: true, ..Default::default() },
            AutofocusContext { editable_focused: true, ..Default::default() },
            AutofocusContext { on_tasks: true, ..Default::default() },
            AutofocusContext { voice_call_active: true, ..Default::default() },
            AutofocusContext { offline: true, ..Default::default() },
            AutofocusContext { has_open_secret_card: true, ..Default::default() },
        ] {
            assert_eq!(should_autofocus_key(&key_event("x", Some("x"), Modifiers::none()), &blocked), None);
        }
    }

    #[test]
    fn snackbar_timeout_and_positioning_match_web() {
        assert_eq!(snack_timeout_ms(false), 4000);
        assert_eq!(snack_timeout_ms(true), 6000);
        assert_eq!(snackbar_bottom_offset(false, None, false), 16.0);
        assert_eq!(snackbar_bottom_offset(true, Some(52.0), false), 96.0);
        assert_eq!(snackbar_bottom_offset(true, Some(120.0), false), 164.0);
        assert_eq!(snackbar_bottom_offset(false, None, true), 88.0);
    }

    #[test]
    fn confirm_dialog_width_clamps_on_narrow_viewports() {
        assert_eq!(confirm_dialog_width(1100.0), 312.0);
        assert_eq!(confirm_dialog_width(360.0), 312.0);
        assert_eq!(confirm_dialog_width(320.0), 272.0);
    }

    #[test]
    fn clamp_context_menu_pos_tracks_cursor_and_flips_near_edges() {
        // Middle of a wide window: stays right at the cursor.
        assert_eq!(clamp_context_menu_pos(900.0, 600.0, 196.0, 130.0, 1600.0, 1000.0), (900.0, 600.0));
        // Near right and bottom edges: flips left and up from cursor.
        assert_eq!(clamp_context_menu_pos(1550.0, 960.0, 196.0, 130.0, 1600.0, 1000.0), (1354.0, 830.0));
        // Near top-left corner: clamps to 8px margin.
        assert_eq!(clamp_context_menu_pos(2.0, 3.0, 196.0, 130.0, 1600.0, 1000.0), (8.0, 8.0));
    }

    #[test]
    fn m3e_segmented_list_corners_use_16_outer_and_4_inner() {
        assert_eq!(m3e_list_edge_radii(0, 3), (M3Shape::LG, M3Shape::XS));
        assert_eq!(m3e_list_edge_radii(1, 3), (M3Shape::XS, M3Shape::XS));
        assert_eq!(m3e_list_edge_radii(2, 3), (M3Shape::XS, M3Shape::LG));
        assert_eq!(m3e_list_edge_radii(0, 1), (M3Shape::LG, M3Shape::LG));
    }
}
