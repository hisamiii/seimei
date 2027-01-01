//! Native renderer for GFM Markdown tables, SVG artifact preview, 2x PNG clipboard copy, and fullscreen zoom.
//! Geometry, interaction, and visual tokens mirror web/table-ui.js and web/style.css.

use std::borrow::Cow;
use std::collections::HashMap;
use std::fmt::Write as _;
use std::hash::{Hash, Hasher};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use gpui::prelude::*;
#[cfg(test)]
use gpui::{Bounds, Pixels};
use gpui::{
    Context, Div, ElementId, FontWeight, Hsla, IntoElement, RenderImage, SharedString, Stateful, Styled, Svg, div,
    hsla_to_rgba, px, swap_rgba_pa_to_bgra,
};
use image::{Frame, RgbaImage};
use seimei_client::markdown::Inline;
use seimei_client::tex::esc_xml;

use crate::app::SeimeiApp;
use crate::assets::{Icon, icon};
use crate::components::markdown::render_styled_segment;
use crate::components::plain_inlines;
use crate::components::widgets::{focus_ring_style, modal_sheet, tooltip_view};
use crate::motion::{effects_fast, is_reduced_motion, spatial_fast};
use crate::state::ActiveSheet;
use crate::theme::{M3Shape, M3Type, SeimeiTheme, state_layer_hover, state_layer_press, tabular_font};

const MAX_TABLE_COL_W: f64 = 340.0;
const SVG_CACHE_CAP: usize = 24;

static FONT_DB: OnceLock<Arc<usvg::fontdb::Database>> = OnceLock::new();
static SVG_CACHE: OnceLock<Mutex<SvgLruCache>> = OnceLock::new();
static FLASH_STATES: OnceLock<Mutex<HashMap<String, ToolFlash>>> = OnceLock::new();
static RICH_TABLE_OVERLAY: OnceLock<Mutex<Option<(u64, RichTableData)>>> = OnceLock::new();

#[derive(Clone)]
struct CachedImage {
    image: Arc<RenderImage>,
    width: f32,
    height: f32,
}

#[derive(Default)]
struct SvgLruCache {
    clock: u64,
    entries: HashMap<u64, (u64, CachedImage)>,
}

impl SvgLruCache {
    fn get(&mut self, key: u64) -> Option<CachedImage> {
        let entry = self.entries.get_mut(&key)?;
        self.clock = self.clock.wrapping_add(1);
        entry.0 = self.clock;
        Some(entry.1.clone())
    }

    fn insert(&mut self, key: u64, val: CachedImage, cap: usize) -> Option<Arc<RenderImage>> {
        self.clock = self.clock.wrapping_add(1);
        let mut evicted = None;
        if !self.entries.contains_key(&key)
            && self.entries.len() >= cap.max(1)
            && let Some(oldest_key) = self.entries.iter().min_by_key(|(_, (stamp, _))| *stamp).map(|(k, _)| *k)
            && let Some((_, old)) = self.entries.remove(&oldest_key)
        {
            evicted = Some(old.image);
        }
        if let Some((_, prev)) = self.entries.insert(key, (self.clock, val)) {
            evicted = Some(prev.image);
        }
        evicted
    }
}

/// Clears all chart and SVG caches and returns any retained `RenderImage`s so their GPU atlas tiles can be dropped.
pub(crate) fn clear_caches() -> Vec<Arc<RenderImage>> {
    let mut images = Vec::new();
    if let Some(cache) = SVG_CACHE.get()
        && let Ok(mut g) = cache.lock()
    {
        for (_, (_, cached)) in std::mem::take(&mut g.entries) {
            images.push(cached.image);
        }
    }
    if let Some(slot) = RICH_TABLE_OVERLAY.get()
        && let Ok(mut g) = slot.lock()
    {
        *g = None;
    }
    if let Some(slot) = FLASH_STATES.get()
        && let Ok(mut g) = slot.lock()
    {
        g.clear();
    }
    images
}

#[derive(Clone)]
struct ToolFlash {
    text: &'static str,
    ok: bool,
    expires_at: Instant,
}

#[derive(Clone)]
struct RichTableData {
    headers: Arc<[Vec<Inline>]>,
    rows: Arc<[Vec<Vec<Inline>>]>,
}

fn font_db() -> Arc<usvg::fontdb::Database> {
    FONT_DB
        .get_or_init(|| {
            let mut db = usvg::fontdb::Database::new();
            db.load_font_data(crate::assets::FONT_GOOGLE_SANS_LATIN.to_vec());
            db.load_font_data(crate::assets::FONT_ROBOTO_FLEX_CYR.to_vec());
            db.load_font_data(crate::assets::FONT_ROBOTO_MONO_LATIN.to_vec());
            db.load_font_data(crate::assets::FONT_ROBOTO_MONO_CYR.to_vec());
            db.set_sans_serif_family("Google Sans Flex");
            db.set_monospace_family("Roboto Mono");
            Arc::new(db)
        })
        .clone()
}

fn hash_key(svg: &str, scale: f32) -> u64 {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    svg.hash(&mut h);
    scale.to_bits().hash(&mut h);
    h.finish()
}

fn table_fingerprint(headers: &[String], rows: &[Vec<String>]) -> u64 {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    headers.hash(&mut h);
    rows.hash(&mut h);
    h.finish()
}

/// Registers structured Markdown table cells so `render_table_overlay` preserves inline formatting.
pub fn store_rich_table(
    plain_headers: &[String],
    plain_rows: &[Vec<String>],
    rich_headers: Arc<[Vec<Inline>]>,
    rich_rows: Arc<[Vec<Vec<Inline>>]>,
) {
    let fp = table_fingerprint(plain_headers, plain_rows);
    let slot = RICH_TABLE_OVERLAY.get_or_init(|| Mutex::new(None));
    if let Ok(mut g) = slot.lock() {
        *g = Some((fp, RichTableData { headers: rich_headers, rows: rich_rows }));
    }
}

fn lookup_rich_table(plain_headers: &[String], plain_rows: &[Vec<String>]) -> Option<RichTableData> {
    let fp = table_fingerprint(plain_headers, plain_rows);
    let slot = RICH_TABLE_OVERLAY.get_or_init(|| Mutex::new(None));
    let g = slot.lock().ok()?;
    g.as_ref().and_then(|(stored_fp, data)| (*stored_fp == fp).then(|| data.clone()))
}

fn active_flash(flash_key: &str) -> Option<(&'static str, bool)> {
    let map = FLASH_STATES.get_or_init(|| Mutex::new(HashMap::new()));
    let mut g = map.lock().ok()?;
    let now = Instant::now();
    if let Some(f) = g.get(flash_key) {
        if f.expires_at > now {
            return Some((f.text, f.ok));
        }
        g.remove(flash_key);
    }
    None
}

/// Returns true while a toolbar button is flashing its inline confirmation state.
pub fn is_tool_flashing(flash_key: &str) -> bool {
    active_flash(flash_key).is_some()
}

/// Flashes an inline checkmark/error confirmation on a card tool button for 1.6s (matching web/table-ui.js).
pub fn trigger_tool_flash(flash_key: String, text: &'static str, ok: bool, cx: &mut Context<SeimeiApp>) {
    let map = FLASH_STATES.get_or_init(|| Mutex::new(HashMap::new()));
    if let Ok(mut g) = map.lock() {
        g.insert(flash_key, ToolFlash { text, ok, expires_at: Instant::now() + Duration::from_millis(1600) });
    }
    cx.notify();
    cx.spawn(async move |weak, cx| {
        cx.background_executor().timer(Duration::from_millis(1600)).await;
        if let Ok(mut g) = FLASH_STATES.get_or_init(|| Mutex::new(HashMap::new())).lock() {
            let now = Instant::now();
            g.retain(|_, v| v.expires_at > now);
        }
        let _ = weak.update(cx, |_, cx| cx.notify());
    })
    .detach();
}

#[cfg(test)]
static TEST_TOOL_BTN_BOUNDS: OnceLock<Mutex<HashMap<String, Bounds<Pixels>>>> = OnceLock::new();

#[cfg(test)]
pub(crate) fn test_tool_btn_bounds(id: &str) -> Option<Bounds<Pixels>> {
    TEST_TOOL_BTN_BOUNDS.get()?.lock().ok()?.get(id).copied()
}

/// Position of a tool button within a connected 2px-gap group (`.card-tools` / `.tbl-zoom-grp`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ToolBtnSlot {
    Solo,
    First,
    Middle,
    Last,
}

impl ToolBtnSlot {
    /// Returns `(top-left, top-right, bottom-left, bottom-right)` corner radii.
    pub(crate) fn corners(self) -> (f32, f32, f32, f32) {
        match self {
            ToolBtnSlot::Solo => (M3Shape::FULL, M3Shape::FULL, M3Shape::FULL, M3Shape::FULL),
            ToolBtnSlot::First => (M3Shape::FULL, M3Shape::XS, M3Shape::FULL, M3Shape::XS),
            ToolBtnSlot::Middle => (M3Shape::XS, M3Shape::XS, M3Shape::XS, M3Shape::XS),
            ToolBtnSlot::Last => (M3Shape::XS, M3Shape::FULL, M3Shape::XS, M3Shape::FULL),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ToolBtnKind {
    Card,
    ModalCopy,
    ModalClose,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct ToolBtnLook {
    pub min_w: f32,
    pub height: f32,
    pub pad_x: f32,
    pub icon_size: f32,
    pub gap: f32,
    pub idle_bg: Hsla,
    pub idle_fg: Hsla,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct ToolBtnAppearance {
    pub bg: Hsla,
    pub fg: Hsla,
    pub hover_bg: Hsla,
    pub press_bg: Hsla,
    pub corners: (f32, f32, f32, f32),
    pub pad_x: f32,
    pub weight: FontWeight,
    pub icon: Icon,
    pub icon_size: f32,
    pub label: Option<&'static str>,
}

pub(crate) fn tool_btn_look(kind: ToolBtnKind, t: &SeimeiTheme) -> ToolBtnLook {
    match kind {
        ToolBtnKind::Card => ToolBtnLook {
            min_w: 36.0,
            height: 34.0,
            pad_x: 11.0,
            icon_size: 18.0,
            gap: 5.0,
            idle_bg: t.tonal,
            idle_fg: t.on_tonal,
        },
        ToolBtnKind::ModalCopy => ToolBtnLook {
            min_w: 40.0,
            height: 40.0,
            pad_x: 10.0,
            icon_size: 18.0,
            gap: 5.0,
            idle_bg: t.tonal,
            idle_fg: t.on_tonal,
        },
        ToolBtnKind::ModalClose => ToolBtnLook {
            min_w: 40.0,
            height: 40.0,
            pad_x: 0.0,
            icon_size: 18.0,
            gap: 5.0,
            idle_bg: t.container_high,
            idle_fg: t.text,
        },
    }
}

pub(crate) fn tool_btn_appearance(
    kind: ToolBtnKind,
    icon_kind: Icon,
    slot: ToolBtnSlot,
    flash: Option<(&'static str, bool)>,
    t: &SeimeiTheme,
) -> ToolBtnAppearance {
    let look = tool_btn_look(kind, t);
    let (bg, fg, corners, pad_x, weight, icon, icon_size, label) = match flash {
        Some((text, ok)) => {
            let (bg, fg, icon_kind) = if ok {
                (t.ok_container, t.on_ok_container, Icon::Check)
            } else {
                (t.error_container, t.on_error_container, Icon::Close)
            };
            (
                bg,
                fg,
                (M3Shape::FULL, M3Shape::FULL, M3Shape::FULL, M3Shape::FULL),
                12.0,
                FontWeight::SEMIBOLD,
                icon_kind,
                16.0,
                Some(text),
            )
        }
        None => (
            look.idle_bg,
            look.idle_fg,
            slot.corners(),
            look.pad_x,
            FontWeight::MEDIUM,
            icon_kind,
            look.icon_size,
            None,
        ),
    };
    ToolBtnAppearance {
        bg,
        fg,
        hover_bg: state_layer_hover(fg, bg),
        press_bg: state_layer_press(fg, bg),
        corners,
        pad_x,
        weight,
        icon,
        icon_size,
        label,
    }
}

pub(crate) fn tool_btn_icon(appearance: &ToolBtnAppearance) -> Svg {
    icon(appearance.icon, appearance.icon_size, appearance.fg)
}

fn build_tool_btn(
    id: impl Into<ElementId>,
    icon_kind: Icon,
    title: impl Into<SharedString>,
    flash_key: Option<&str>,
    kind: ToolBtnKind,
    slot: ToolBtnSlot,
    t: &SeimeiTheme,
) -> Stateful<Div> {
    let elem_id = id.into();
    #[cfg(test)]
    let test_key = match &elem_id {
        ElementId::Name(name) => name.to_string(),
        other => format!("{other:?}"),
    };
    let look = tool_btn_look(kind, t);
    let flash = flash_key.and_then(active_flash);
    let appearance = tool_btn_appearance(kind, icon_kind, slot, flash, t);
    let reduced = is_reduced_motion();
    let (tl, tr, bl, br) = appearance.corners;
    let mut btn = M3Type::LABEL_MD
        .apply(
            div()
                .id(elem_id)
                .min_w(px(look.min_w))
                .h(px(look.height))
                .px(px(appearance.pad_x))
                .rounded_tl(px(tl))
                .rounded_tr(px(tr))
                .rounded_bl(px(bl))
                .rounded_br(px(br))
                .bg(appearance.bg)
                .text_color(appearance.fg)
                .flex()
                .items_center()
                .justify_center()
                .gap(px(look.gap))
                .cursor_pointer()
                .tab_index(0)
                .focus_visible(|s| focus_ring_style(s, t))
                .hover(move |s| s.bg(appearance.hover_bg))
                .active(move |s| {
                    let s = s.bg(appearance.press_bg);
                    if reduced { s } else { s.rounded(px(M3Shape::SM)) }
                })
                .tooltip(tooltip_view(title, t)),
        )
        .font_weight(appearance.weight);
    if !reduced {
        btn = btn.transitions(|tr| tr.rounded(spatial_fast()).bg(effects_fast()).text_color(effects_fast()));
    }
    btn = btn.child(tool_btn_icon(&appearance));
    if let Some(label) = appearance.label {
        btn = btn.child(div().whitespace_nowrap().text_color(appearance.fg).child(label));
    }
    #[cfg(test)]
    {
        btn = btn.on_prepaint(move |prepaint, _, _| {
            if let Ok(mut map) = TEST_TOOL_BTN_BOUNDS.get_or_init(|| Mutex::new(HashMap::new())).lock() {
                map.insert(test_key.clone(), prepaint.bounds);
            }
        });
    }
    btn
}

/// Renders an M3E tonal card tool button. Connected groups pass `First`/`Last`/`Middle`; solo buttons pass `Solo`.
pub fn card_tool_btn(
    id: impl Into<ElementId>,
    icon_kind: Icon,
    title: impl Into<SharedString>,
    flash_key: Option<&str>,
    slot: ToolBtnSlot,
    t: &SeimeiTheme,
) -> Stateful<Div> {
    build_tool_btn(id, icon_kind, title, flash_key, ToolBtnKind::Card, slot, t)
}

/// Rasterizes an SVG string into a GPUI RenderImage at the given scale factor using a bounded LRU cache.
pub fn rasterize_svg(svg: &str, scale: f32) -> Option<(Arc<RenderImage>, f32, f32)> {
    let cache = SVG_CACHE.get_or_init(|| Mutex::new(SvgLruCache::default()));
    let key = hash_key(svg, scale);
    if let Ok(mut guard) = cache.lock()
        && let Some(hit) = guard.get(key)
    {
        return Some((hit.image, hit.width, hit.height));
    }

    let opts =
        usvg::Options { fontdb: font_db(), font_family: "Google Sans Flex".to_string(), ..usvg::Options::default() };
    let tree = usvg::Tree::from_str(svg, &opts).ok()?;
    let size = tree.size();
    let max_dim = size.width().max(size.height()).max(1.0);
    let eff_scale = scale.min(4096.0 / max_dim);
    let w_px = (size.width() * eff_scale).ceil().max(1.0) as u32;
    let h_px = (size.height() * eff_scale).ceil().max(1.0) as u32;

    let mut pixmap = tiny_skia::Pixmap::new(w_px, h_px)?;
    let tf = tiny_skia::Transform::from_scale(eff_scale, eff_scale);
    resvg::render(&tree, tf, &mut pixmap.as_mut());

    let mut bytes = pixmap.take();
    for px_bytes in bytes.as_chunks_mut::<4>().0 {
        swap_rgba_pa_to_bgra(px_bytes);
    }
    let buf = RgbaImage::from_raw(w_px, h_px, bytes)?;
    let image = Arc::new(RenderImage::new(vec![Frame::new(buf)]));

    if let Ok(mut guard) = cache.lock()
        && let Some(evicted) = guard.insert(
            key,
            CachedImage { image: image.clone(), width: size.width(), height: size.height() },
            SVG_CACHE_CAP,
        )
    {
        crate::memory::queue_drop_render_image(evicted);
    }
    Some((image, size.width(), size.height()))
}

/// Copies an SVG rendered at 2x PNG to clipboard (or saves PNG on fallback) and returns inline flash copy `(label, ok)`.
pub fn copy_svg_as_png_2x_outcome(svg: &str, title: Option<&str>) -> (&'static str, bool) {
    let opts =
        usvg::Options { fontdb: font_db(), font_family: "Google Sans Flex".to_string(), ..usvg::Options::default() };
    let Ok(tree) = usvg::Tree::from_str(svg, &opts) else {
        return ("Failed", false);
    };
    let size = tree.size();
    let max_dim = size.width().max(size.height()).max(1.0);
    let scale = 2.0_f32.min(4096.0 / max_dim);
    let w_px = (size.width() * scale).ceil().max(1.0) as u32;
    let h_px = (size.height() * scale).ceil().max(1.0) as u32;
    let Some(mut pixmap) = tiny_skia::Pixmap::new(w_px, h_px) else {
        return ("Failed", false);
    };
    resvg::render(&tree, tiny_skia::Transform::from_scale(scale, scale), &mut pixmap.as_mut());

    // Unpremultiply RGBA for arboard and PNG encoding.
    let mut rgba = pixmap.take();
    for p in rgba.as_chunks_mut::<4>().0 {
        let a = p[3];
        if a > 0 && a < 255 {
            let af = a as f32 / 255.0;
            p[0] = ((p[0] as f32 / af).min(255.0)) as u8;
            p[1] = ((p[1] as f32 / af).min(255.0)) as u8;
            p[2] = ((p[2] as f32 / af).min(255.0)) as u8;
        }
    }

    if let Ok(mut clip) = arboard::Clipboard::new() {
        let img_data = arboard::ImageData { width: w_px as usize, height: h_px as usize, bytes: Cow::Borrowed(&rgba) };
        if clip.set_image(img_data).is_ok() {
            return ("Copied", true);
        }
    }

    let slug = slug_name(title);
    let out_dir = seimei_client::cache::default_data_dir().join("exports");
    let _ = std::fs::create_dir_all(&out_dir);
    let out_path = out_dir.join(format!("{slug}.png"));
    let Some(img_buf) = RgbaImage::from_raw(w_px, h_px, rgba) else {
        return ("Failed", false);
    };
    if img_buf.save(&out_path).is_ok() { ("Saved", true) } else { ("Failed", false) }
}

fn slug_name(title: Option<&str>) -> String {
    let raw = title.unwrap_or("export").trim().to_lowercase();
    let mut out = String::new();
    let mut prev_dash = false;
    for ch in raw.chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch);
            prev_dash = false;
        } else if !prev_dash && !out.is_empty() {
            out.push('-');
            prev_dash = true;
        }
    }
    let clean = out.trim_matches('-');
    if clean.is_empty() { "export".to_string() } else { clean.to_string() }
}

pub fn hsla_hex(c: Hsla) -> String {
    let ra = hsla_to_rgba(c);
    let r = (ra.color.red.clamp(0.0, 1.0) * 255.0).round() as u8;
    let g = (ra.color.green.clamp(0.0, 1.0) * 255.0).round() as u8;
    let b = (ra.color.blue.clamp(0.0, 1.0) * 255.0).round() as u8;
    format!("#{r:02x}{g:02x}{b:02x}")
}

/// Wraps text into lines fitting `max_w` pixels (matching `wrapLines` in web/table-ui.js).
pub fn wrap_svg_lines(text: &str, max_w: f64, char_w: f64) -> Vec<String> {
    if text.is_empty() {
        return vec![String::new()];
    }
    let max_chars = ((max_w / char_w).floor() as usize).max(4);
    if text.chars().count() <= max_chars {
        return vec![text.to_string()];
    }
    let mut lines = Vec::new();
    let mut line = String::new();
    for word in text.split(' ') {
        let next_len =
            if line.is_empty() { word.chars().count() } else { line.chars().count() + 1 + word.chars().count() };
        if next_len <= max_chars {
            if !line.is_empty() {
                line.push(' ');
            }
            line.push_str(word);
        } else if line.is_empty() {
            let mut chunk = String::new();
            for ch in word.chars() {
                if !chunk.is_empty() && chunk.chars().count() >= max_chars {
                    lines.push(std::mem::take(&mut chunk));
                }
                chunk.push(ch);
            }
            line = chunk;
        } else {
            lines.push(std::mem::take(&mut line));
            if word.chars().count() <= max_chars {
                line.push_str(word);
            } else {
                let mut chunk = String::new();
                for ch in word.chars() {
                    if !chunk.is_empty() && chunk.chars().count() >= max_chars {
                        lines.push(std::mem::take(&mut chunk));
                    }
                    chunk.push(ch);
                }
                line = chunk;
            }
        }
    }
    if !line.is_empty() {
        lines.push(line);
    }
    if lines.is_empty() { vec![String::new()] } else { lines }
}

fn zoom_button(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    title: impl Into<SharedString>,
    slot: ToolBtnSlot,
    t: &SeimeiTheme,
) -> Stateful<Div> {
    let bg = t.container_high;
    let fg = t.text;
    let hover = state_layer_hover(fg, bg);
    let press = state_layer_press(fg, bg);
    let (tl, tr, bl, br) = slot.corners();
    let reduced = is_reduced_motion();
    let mut el = M3Type::LABEL_MD.apply(
        div()
            .id(id.into())
            .min_w(px(40.0))
            .h(px(40.0))
            .rounded_tl(px(tl))
            .rounded_tr(px(tr))
            .rounded_bl(px(bl))
            .rounded_br(px(br))
            .bg(bg)
            .text_color(fg)
            .flex()
            .items_center()
            .justify_center()
            .cursor_pointer()
            .tab_index(0)
            .focus_visible(|s| focus_ring_style(s, t))
            .hover(move |s| s.bg(hover))
            .active(move |s| {
                let s = s.bg(press);
                if reduced { s } else { s.rounded(px(M3Shape::MD)) }
            })
            .tooltip(tooltip_view(title, t)),
    );
    if !reduced {
        el = el.transitions(|tr| tr.rounded(spatial_fast()).bg(effects_fast()));
    }
    el.child(label.into())
}

fn zoom_label(id: impl Into<ElementId>, pct: u32, t: &SeimeiTheme) -> Stateful<Div> {
    let zoomed = pct != 100;
    let (bg, fg, weight) = if zoomed {
        (t.primary_container, t.on_primary_container, FontWeight::SEMIBOLD)
    } else {
        (t.container_high, t.text_2, FontWeight::MEDIUM)
    };
    let hover = state_layer_hover(fg, bg);
    let press = state_layer_press(fg, bg);
    let (tl, tr, bl, br) = ToolBtnSlot::Middle.corners();
    let reduced = is_reduced_motion();
    let mut el = M3Type::LABEL_MD
        .apply(
            div()
                .id(id.into())
                .min_w(px(52.0))
                .h(px(40.0))
                .px(px(10.0))
                .rounded_tl(px(tl))
                .rounded_tr(px(tr))
                .rounded_bl(px(bl))
                .rounded_br(px(br))
                .bg(bg)
                .text_color(fg)
                .font(tabular_font())
                .flex()
                .items_center()
                .justify_center()
                .cursor_pointer()
                .tab_index(0)
                .focus_visible(|s| focus_ring_style(s, t))
                .hover(move |s| s.bg(hover))
                .active(move |s| {
                    let s = s.bg(press);
                    if reduced { s } else { s.rounded(px(M3Shape::MD)) }
                })
                .tooltip(tooltip_view("Reset zoom", t)),
        )
        .font_weight(weight);
    if !reduced {
        el = el.transitions(|tr| tr.rounded(spatial_fast()).bg(effects_fast()).text_color(effects_fast()));
    }
    el.child(format!("{pct}%"))
}

/// Renders a fullscreen zoomable GFM Markdown table overlay (`50%..300%`) preserving structured Inline formatting.
pub fn render_table_overlay(
    headers: &Arc<[String]>,
    rows: &Arc<[Vec<String>]>,
    zoom_pct: u32,
    t: &SeimeiTheme,
    cx: &mut Context<SeimeiApp>,
) -> Div {
    let pct = zoom_pct.clamp(50, 300);
    let scale = pct as f32 / 100.0;
    let font_sz = 14.0 * scale;
    let line_h = 20.0 * scale;
    let pad_x = 12.0 * scale;
    let pad_y = 8.0 * scale;

    let rich = lookup_rich_table(headers, rows);
    let h_m = headers.clone();
    let r_m = rows.clone();
    let h_r = headers.clone();
    let r_r = rows.clone();
    let h_p = headers.clone();
    let r_p = rows.clone();
    let h_cp = headers.clone();
    let r_cp = rows.clone();
    let rich_cp = rich.clone();
    let theme_cp = t.clone();
    let flash_key = "modal-tbl-cp".to_string();
    let flash_key_click = flash_key.clone();

    let zoom_out = zoom_button("tbl-zm-out", "-", "Zoom out", ToolBtnSlot::First, t).on_click(cx.listener(
        move |app, _, _, cx| {
            app.state.sheet = Some(ActiveSheet::TableOverlay {
                headers: h_m.clone(),
                rows: r_m.clone(),
                zoom_pct: pct.saturating_sub(25).max(50),
            });
            cx.notify();
        },
    ));
    let zoom_lbl = zoom_label("tbl-zm-rst", pct, t).on_click(cx.listener(move |app, _, _, cx| {
        app.state.sheet = Some(ActiveSheet::TableOverlay { headers: h_r.clone(), rows: r_r.clone(), zoom_pct: 100 });
        cx.notify();
    }));
    let zoom_in =
        zoom_button("tbl-zm-in", "+", "Zoom in", ToolBtnSlot::Last, t).on_click(cx.listener(move |app, _, _, cx| {
            app.state.sheet = Some(ActiveSheet::TableOverlay {
                headers: h_p.clone(),
                rows: r_p.clone(),
                zoom_pct: (pct + 25).min(300),
            });
            cx.notify();
        }));

    let copy_btn = build_tool_btn(
        "tbl-cp-png",
        Icon::Copy,
        "Copy table",
        Some(&flash_key),
        ToolBtnKind::ModalCopy,
        ToolBtnSlot::Solo,
        t,
    )
    .on_click(cx.listener(move |_app, _, _, cx| {
        let svg = match &rich_cp {
            Some(r) => build_rich_table_svg(&r.headers, &r.rows, &theme_cp),
            None => build_plain_table_svg(&h_cp, &r_cp, &theme_cp),
        };
        let (label, ok) = copy_svg_as_png_2x_outcome(&svg, Some("table"));
        trigger_tool_flash(flash_key_click.clone(), label, ok, cx);
    }));

    let close_btn =
        build_tool_btn("tbl-zm-close", Icon::Close, "Close", None, ToolBtnKind::ModalClose, ToolBtnSlot::Solo, t)
            .on_click(cx.listener(|app, _, _, cx| {
                app.state.sheet = None;
                cx.notify();
            }));

    let header = div()
        .w_full()
        .pb(px(10.0))
        .border_b_1()
        .border_color(t.container_highest)
        .flex()
        .items_center()
        .justify_between()
        .gap(px(10.0))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .text_size(px(16.0))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(t.text)
                .child("Table"),
        )
        .child(
            div()
                .flex_none()
                .flex()
                .items_center()
                .gap(px(8.0))
                .child(div().flex().items_center().gap(px(2.0)).child(zoom_out).child(zoom_lbl).child(zoom_in))
                .child(copy_btn)
                .child(close_btn),
        );

    let cols = headers.len().max(1);
    let col_widths = natural_table_column_widths(headers, rows, scale);
    let total_table_w: f32 = col_widths.iter().sum();

    let mut tbl = div()
        .min_w_full()
        .w(px(total_table_w))
        .rounded(px(M3Shape::LG))
        .bg(t.container_high)
        .overflow_hidden()
        .flex()
        .flex_col();

    let mut hr = div().w_full().flex();
    for (ci, &cell_w) in col_widths.iter().enumerate().take(cols) {
        let cell_el = if let Some(ref rd) = rich
            && let Some(cell_inlines) = rd.headers.get(ci)
        {
            render_styled_segment(
                cell_inlines,
                &format!("tbl-mod-th{ci}"),
                font_sz,
                line_h,
                FontWeight::SEMIBOLD,
                t.text_2,
                t,
                cx,
            )
            .whitespace_nowrap()
        } else {
            div()
                .text_size(px(font_sz))
                .line_height(px(line_h))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(t.text_2)
                .whitespace_nowrap()
                .child(headers.get(ci).cloned().unwrap_or_default())
        };
        hr = hr.child(div().flex_1().min_w(px(cell_w)).px(px(pad_x)).py(px(pad_y)).child(cell_el));
    }
    tbl = tbl.child(hr);

    for (ri, row) in rows.iter().enumerate() {
        let mut r = div().w_full().border_t_1().border_color(t.container_highest).flex();
        for (ci, &cell_w) in col_widths.iter().enumerate().take(cols) {
            let cell_el = if let Some(ref rd) = rich
                && let Some(cell_inlines) = rd.rows.get(ri).and_then(|rr| rr.get(ci))
            {
                render_styled_segment(
                    cell_inlines,
                    &format!("tbl-mod-r{ri}c{ci}"),
                    font_sz,
                    line_h,
                    FontWeight::NORMAL,
                    t.text,
                    t,
                    cx,
                )
            } else {
                div()
                    .text_size(px(font_sz))
                    .line_height(px(line_h))
                    .text_color(t.text)
                    .child(row.get(ci).cloned().unwrap_or_default())
            };
            r = r.child(div().flex_1().min_w(px(cell_w)).px(px(pad_x)).py(px(pad_y)).child(cell_el));
        }
        tbl = tbl.child(r);
    }

    let body = div()
        .w_full()
        .flex()
        .flex_col()
        .gap(px(12.0))
        .child(header)
        .child(div().id("tbl-modal-scroll").w_full().max_h(px(620.0)).overflow_scroll().child(tbl));

    modal_sheet(
        "tbl-modal-scrim",
        1040.0,
        t,
        cx.listener(|app, _, _, cx| {
            app.state.sheet = None;
            cx.notify();
        }),
        body.into_any_element(),
    )
}

/// Computes natural minimum column widths for GFM Markdown tables (headers stay unwrapped; body wraps up to 340px).
pub fn natural_table_column_widths(headers: &[String], rows: &[Vec<String>], scale: f32) -> Vec<f32> {
    let cols = headers.len().max(1);
    let min_cell = 64.0 * scale;
    let max_cell = (MAX_TABLE_COL_W as f32) * scale;
    let pad = 24.0 * scale;
    let mut widths = vec![min_cell; cols];
    for (ci, h) in headers.iter().enumerate() {
        let hw = (h.chars().count() as f32 * 8.4 * scale + pad).clamp(min_cell, max_cell);
        widths[ci] = widths[ci].max(hw);
    }
    for row in rows {
        for (ci, cell) in row.iter().enumerate().take(cols) {
            let cw = (cell.chars().count() as f32 * 7.8 * scale + pad).clamp(min_cell, max_cell);
            widths[ci] = widths[ci].max(cw);
        }
    }
    widths
}

fn inlines_contain_code(inlines: &[Inline]) -> bool {
    inlines.iter().any(|item| match item {
        Inline::Code(_) | Inline::FileLink { .. } => true,
        Inline::Strong(v) | Inline::Em(v) | Inline::Strike(v) => inlines_contain_code(v),
        Inline::Link { label, .. } => inlines_contain_code(label),
        _ => false,
    })
}

/// Builds a wrapped 2x-PNG-ready SVG for a structured Markdown table, preserving monospace `<code>` cells up to 340px.
pub fn build_rich_table_svg(headers: &[Vec<Inline>], rows: &[Vec<Vec<Inline>>], t: &SeimeiTheme) -> String {
    let cols = headers.len().max(1);
    let hdr_cells: Vec<(String, bool)> = headers.iter().map(|h| (plain_inlines(h), inlines_contain_code(h))).collect();
    let row_cells: Vec<Vec<(String, bool)>> = rows
        .iter()
        .map(|r| {
            (0..cols)
                .map(|ci| {
                    r.get(ci)
                        .map(|c| (plain_inlines(c), inlines_contain_code(c)))
                        .unwrap_or_else(|| (String::new(), false))
                })
                .collect()
        })
        .collect();
    build_wrapped_table_svg(&hdr_cells, &row_cells, t)
}

/// Builds a wrapped 2x-PNG-ready SVG for a plain-text GFM table (up to 340px column width).
pub fn build_plain_table_svg(headers: &[String], rows: &[Vec<String>], t: &SeimeiTheme) -> String {
    let cols = headers.len().max(1);
    let hdr_cells: Vec<(String, bool)> = headers.iter().map(|h| (h.clone(), false)).collect();
    let row_cells: Vec<Vec<(String, bool)>> =
        rows.iter().map(|r| (0..cols).map(|ci| (r.get(ci).cloned().unwrap_or_default(), false)).collect()).collect();
    build_wrapped_table_svg(&hdr_cells, &row_cells, t)
}

fn build_wrapped_table_svg(headers: &[(String, bool)], rows: &[Vec<(String, bool)>], t: &SeimeiTheme) -> String {
    let cols = headers.len().max(1);
    let cell_pad_x = 12.0;
    let cell_pad_y = 8.0;
    let line_h = 20.0;

    let mut col_w = vec![52.0_f64; cols];
    for (ci, (txt, is_mono)) in headers.iter().enumerate() {
        let cw = if *is_mono { 8.4 } else { 8.0 };
        col_w[ci] = col_w[ci].max((txt.chars().count() as f64 * cw + cell_pad_x * 2.0).min(MAX_TABLE_COL_W));
    }
    for row in rows {
        for (ci, (txt, is_mono)) in row.iter().enumerate().take(cols) {
            let cw = if *is_mono { 8.2 } else { 7.6 };
            col_w[ci] = col_w[ci].max((txt.chars().count() as f64 * cw + cell_pad_x * 2.0).min(MAX_TABLE_COL_W));
        }
    }

    let laid_head: Vec<(Vec<String>, bool)> = headers
        .iter()
        .enumerate()
        .map(|(ci, (txt, is_mono))| {
            let cw = if *is_mono { 8.4 } else { 8.0 };
            let avail = (col_w[ci] - cell_pad_x * 2.0).max(24.0);
            (wrap_svg_lines(txt, avail, cw), *is_mono)
        })
        .collect();
    let head_lines = laid_head.iter().map(|(l, _)| l.len()).max().unwrap_or(1);
    let head_h = head_lines as f64 * line_h + cell_pad_y * 2.0;

    type WrappedCell = (Vec<String>, bool);
    let mut laid_rows: Vec<(f64, Vec<WrappedCell>)> = Vec::with_capacity(rows.len());
    for row in rows {
        let mut max_l = 1usize;
        let mut cells = Vec::with_capacity(cols);
        for (ci, cw_px) in col_w.iter().enumerate() {
            let (txt, is_mono) = row.get(ci).map(|(s, m)| (s.as_str(), *m)).unwrap_or(("", false));
            let cw = if is_mono { 8.2 } else { 7.6 };
            let avail = (*cw_px - cell_pad_x * 2.0).max(24.0);
            let lines = wrap_svg_lines(txt, avail, cw);
            max_l = max_l.max(lines.len());
            cells.push((lines, is_mono));
        }
        laid_rows.push((max_l as f64 * line_h + cell_pad_y * 2.0, cells));
    }

    let total_w: f64 = col_w.iter().sum();
    let total_h: f64 = head_h + laid_rows.iter().map(|(h, _)| *h).sum::<f64>();

    let bg = hsla_hex(t.container);
    let border = hsla_hex(t.container_highest);
    let text = hsla_hex(t.text);
    let text2 = hsla_hex(t.text_2);

    let mut s = format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="{total_w:.0}" height="{total_h:.0}" viewBox="0 0 {total_w:.0} {total_h:.0}">"#,
    );
    let _ = write!(s, r#"<rect x="0" y="0" width="{total_w:.1}" height="{total_h:.1}" rx="16" fill="{bg}"/>"#);

    let mut x = 0.0;
    for (ci, (lines, is_mono)) in laid_head.iter().enumerate() {
        let fam = if *is_mono { "Roboto Mono, monospace" } else { "Google Sans Flex, sans-serif" };
        for (li, ln) in lines.iter().enumerate() {
            let _ = write!(
                s,
                r#"<text x="{:.1}" y="{:.1}" fill="{text2}" font-family="{fam}" font-size="14" font-weight="600">{}</text>"#,
                x + cell_pad_x,
                cell_pad_y + 14.0 + li as f64 * line_h,
                esc_xml(ln)
            );
        }
        x += col_w[ci];
    }

    let mut y = head_h;
    for (row_h, cells) in &laid_rows {
        let _ =
            write!(s, r#"<line x1="0" x2="{total_w:.1}" y1="{y:.1}" y2="{y:.1}" stroke="{border}" stroke-width="1"/>"#);
        let mut rx = 0.0;
        for (ci, (lines, is_mono)) in cells.iter().enumerate() {
            let fam = if *is_mono { "Roboto Mono, monospace" } else { "Google Sans Flex, sans-serif" };
            for (li, ln) in lines.iter().enumerate() {
                let _ = write!(
                    s,
                    r#"<text x="{:.1}" y="{:.1}" fill="{text}" font-family="{fam}" font-size="14">{}</text>"#,
                    rx + cell_pad_x,
                    y + cell_pad_y + 14.0 + li as f64 * line_h,
                    esc_xml(ln)
                );
            }
            rx += col_w[ci];
        }
        y += row_h;
    }

    s.push_str("</svg>");
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn svg_lru_cache_evicts_least_recently_used_entry() {
        let dummy = || CachedImage {
            image: Arc::new(RenderImage::new(vec![Frame::new(RgbaImage::new(1, 1))])),
            width: 1.0,
            height: 1.0,
        };
        let mut cache = SvgLruCache::default();
        cache.insert(1, dummy(), 3);
        cache.insert(2, dummy(), 3);
        cache.insert(3, dummy(), 3);
        // Touch key 1 so key 2 becomes least recently used.
        assert!(cache.get(1).is_some());
        cache.insert(4, dummy(), 3);
        assert!(cache.get(1).is_some());
        assert!(cache.get(2).is_none());
        assert!(cache.get(3).is_some());
        assert!(cache.get(4).is_some());
    }

    #[test]
    fn rich_table_svg_wraps_long_cells_and_preserves_mono_code() {
        let t = SeimeiTheme::default();
        let headers = vec![vec![Inline::Text("Command".into())], vec![Inline::Text("Description".into())]];
        let rows = vec![vec![
            vec![Inline::Code("cargo test --workspace".into())],
            vec![Inline::Text(
                "Runs every offline test across the workspace without touching the user login or phone.".into(),
            )],
        ]];
        let svg = build_rich_table_svg(&headers, &rows, &t);
        assert!(svg.contains("Roboto Mono"));
        assert!(svg.matches("<text").count() > 4, "long description should wrap into multiple <text> lines");
    }
    #[test]
    fn tool_button_slots_define_connected_m3e_corners() {
        assert_eq!(ToolBtnSlot::Solo.corners(), (M3Shape::FULL, M3Shape::FULL, M3Shape::FULL, M3Shape::FULL));
        assert_eq!(ToolBtnSlot::First.corners(), (M3Shape::FULL, M3Shape::XS, M3Shape::FULL, M3Shape::XS));
        assert_eq!(ToolBtnSlot::Last.corners(), (M3Shape::XS, M3Shape::FULL, M3Shape::XS, M3Shape::FULL));
        assert_eq!(ToolBtnSlot::Middle.corners(), (M3Shape::XS, M3Shape::XS, M3Shape::XS, M3Shape::XS));
    }

    #[test]
    fn tool_button_icons_and_flash_states_use_explicit_m3e_colors() {
        let t = SeimeiTheme::default();
        let card = tool_btn_look(ToolBtnKind::Card, &t);
        assert_eq!((card.min_w, card.height, card.pad_x, card.icon_size, card.gap), (36.0, 34.0, 11.0, 18.0, 5.0));
        assert_eq!((card.idle_bg, card.idle_fg), (t.tonal, t.on_tonal));

        let idle = tool_btn_appearance(ToolBtnKind::Card, Icon::Copy, ToolBtnSlot::First, None, &t);
        assert_eq!(idle.bg, t.tonal);
        assert_eq!(idle.fg, t.on_tonal);
        assert_eq!(idle.hover_bg, state_layer_hover(t.on_tonal, t.tonal));
        assert_eq!(idle.press_bg, state_layer_press(t.on_tonal, t.tonal));
        assert_eq!(idle.icon, Icon::Copy);
        assert_eq!(idle.icon_size, 18.0);
        assert!(idle.label.is_none());
        let mut svg = tool_btn_icon(&idle);
        assert_eq!(svg.style().text.color, Some(t.on_tonal));

        for (text, ok, bg, fg, icon_kind) in [
            ("Copied", true, t.ok_container, t.on_ok_container, Icon::Check),
            ("Failed", false, t.error_container, t.on_error_container, Icon::Close),
        ] {
            let flash = tool_btn_appearance(ToolBtnKind::Card, Icon::Copy, ToolBtnSlot::First, Some((text, ok)), &t);
            assert_eq!(flash.bg, bg);
            assert_eq!(flash.fg, fg);
            assert_eq!(flash.corners, (M3Shape::FULL, M3Shape::FULL, M3Shape::FULL, M3Shape::FULL));
            assert_eq!(flash.pad_x, 12.0);
            assert_eq!(flash.weight, FontWeight::SEMIBOLD);
            assert_eq!((flash.icon, flash.icon_size), (icon_kind, 16.0));
            assert_eq!(flash.label, Some(text));
            let mut svg = tool_btn_icon(&flash);
            assert_eq!(svg.style().text.color, Some(fg));
        }

        let modal_copy = tool_btn_look(ToolBtnKind::ModalCopy, &t);
        assert_eq!((modal_copy.min_w, modal_copy.height, modal_copy.pad_x), (40.0, 40.0, 10.0));
        let modal_close = tool_btn_look(ToolBtnKind::ModalClose, &t);
        assert_eq!((modal_close.min_w, modal_close.height, modal_close.idle_bg), (40.0, 40.0, t.container_high));
    }
}
