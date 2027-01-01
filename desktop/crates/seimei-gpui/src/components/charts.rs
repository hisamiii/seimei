//! Native renderer for GFM Markdown tables, SVG artifact preview, 2x PNG clipboard copy, and fullscreen zoom.
//! Geometry, interaction, and visual tokens mirror web/table-ui.js and web/style.css.

use std::borrow::Cow;
use std::collections::HashMap;
use std::fmt::Write as _;
use std::hash::{Hash, Hasher};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use gpui::prelude::*;
use gpui::{
    Context, Div, ElementId, FontWeight, Hsla, IntoElement, RenderImage, SharedString, Stateful, Styled, div,
    hsla_to_rgba, px, swap_rgba_pa_to_bgra,
};
use image::{Frame, RgbaImage};
use seimei_client::markdown::Inline;
use seimei_client::tex::{esc_xml, format_latex};

use crate::app::SeimeiApp;
use crate::assets::{Icon, icon};
use crate::components::markdown::render_styled_segment;
use crate::components::widgets::modal_sheet;
use crate::state::ActiveSheet;
use crate::theme::{M3Shape, SeimeiTheme};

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

    fn insert(&mut self, key: u64, val: CachedImage, cap: usize) {
        self.clock = self.clock.wrapping_add(1);
        if !self.entries.contains_key(&key)
            && self.entries.len() >= cap.max(1)
            && let Some(oldest_key) = self.entries.iter().min_by_key(|(_, (stamp, _))| *stamp).map(|(k, _)| *k)
        {
            self.entries.remove(&oldest_key);
        }
        self.entries.insert(key, (self.clock, val));
    }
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

/// Renders a 28px rounded-8px `container_high` toolbar pill button matching `.card-tool-btn` in web/style.css.
pub fn card_tool_btn(
    id: impl Into<ElementId>,
    icon_kind: Icon,
    flash_key: Option<&str>,
    t: &SeimeiTheme,
) -> Stateful<Div> {
    let flash = flash_key.and_then(active_flash);
    let hover_bg = t.container_highest;
    let hover_fg = t.text;
    let mut btn = div()
        .id(id)
        .min_w(px(28.0))
        .h(px(28.0))
        .px(px(6.0))
        .rounded(px(M3Shape::SM))
        .bg(t.container_high)
        .text_color(t.text_2)
        .text_size(px(12.0))
        .font_weight(FontWeight::MEDIUM)
        .flex()
        .items_center()
        .justify_center()
        .gap(px(4.0))
        .cursor_pointer()
        .hover(move |s| s.bg(hover_bg).text_color(hover_fg));

    if let Some((label, ok)) = flash {
        let fg = if ok { t.ok } else { t.error };
        let ic = if ok { Icon::Check } else { Icon::Close };
        btn = btn.text_color(fg).child(icon(ic, 14.0, fg)).child(div().whitespace_nowrap().text_color(fg).child(label));
    } else {
        btn = btn.child(icon(icon_kind, 15.0, t.text_2));
    }
    btn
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

    if let Ok(mut guard) = cache.lock() {
        guard.insert(
            key,
            CachedImage { image: image.clone(), width: size.width(), height: size.height() },
            SVG_CACHE_CAP,
        );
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

fn zoom_pill(id: &'static str, label: impl Into<SharedString>, filled: bool, t: &SeimeiTheme) -> Stateful<Div> {
    let mut el = div()
        .id(id)
        .min_w(px(if filled { 28.0 } else { 44.0 }))
        .h(px(28.0))
        .px(px(6.0))
        .rounded(px(M3Shape::SM))
        .text_color(t.text_2)
        .text_size(px(if filled { 14.0 } else { 12.0 }))
        .font_weight(FontWeight::MEDIUM)
        .flex()
        .items_center()
        .justify_center()
        .cursor_pointer();
    el = if filled {
        el.bg(t.container_high).hover(|s| s.bg(t.container_highest).text_color(t.text))
    } else {
        el.hover(|s| s.bg(t.container_high).text_color(t.text))
    };
    el.child(label.into())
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

    let zoom_out = zoom_pill("tbl-zm-out", "-", true, t).on_click(cx.listener(move |app, _, _, cx| {
        app.state.sheet = Some(ActiveSheet::TableOverlay {
            headers: h_m.clone(),
            rows: r_m.clone(),
            zoom_pct: pct.saturating_sub(25).max(50),
        });
        cx.notify();
    }));
    let zoom_lbl = zoom_pill("tbl-zm-rst", format!("{pct}%"), false, t).on_click(cx.listener(move |app, _, _, cx| {
        app.state.sheet = Some(ActiveSheet::TableOverlay { headers: h_r.clone(), rows: r_r.clone(), zoom_pct: 100 });
        cx.notify();
    }));
    let zoom_in = zoom_pill("tbl-zm-in", "+", true, t).on_click(cx.listener(move |app, _, _, cx| {
        app.state.sheet =
            Some(ActiveSheet::TableOverlay { headers: h_p.clone(), rows: r_p.clone(), zoom_pct: (pct + 25).min(300) });
        cx.notify();
    }));

    let copy_btn =
        card_tool_btn("tbl-cp-png", Icon::Copy, Some(&flash_key), t).on_click(cx.listener(move |_app, _, _, cx| {
            let svg = match &rich_cp {
                Some(r) => build_rich_table_svg(&r.headers, &r.rows, &theme_cp),
                None => build_plain_table_svg(&h_cp, &r_cp, &theme_cp),
            };
            let (label, ok) = copy_svg_as_png_2x_outcome(&svg, Some("table"));
            trigger_tool_flash(flash_key_click.clone(), label, ok, cx);
        }));

    let close_btn = card_tool_btn("tbl-zm-close", Icon::Close, None, t).on_click(cx.listener(|app, _, _, cx| {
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
                .gap(px(4.0))
                .child(zoom_out)
                .child(zoom_lbl)
                .child(zoom_in)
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

fn plain_cell_inlines(inlines: &[Inline]) -> String {
    let mut out = String::new();
    for item in inlines {
        match item {
            Inline::Text(s) | Inline::Code(s) => out.push_str(s),
            Inline::Strong(v) | Inline::Em(v) | Inline::Strike(v) => out.push_str(&plain_cell_inlines(v)),
            Inline::Link { label, .. } => out.push_str(&plain_cell_inlines(label)),
            Inline::FileLink { label, .. } => out.push_str(label),
            Inline::LocalImage { alt, .. } => out.push_str(alt),
            Inline::Math(tex) => out.push_str(&format_latex(tex)),
        }
    }
    out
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
    let hdr_cells: Vec<(String, bool)> =
        headers.iter().map(|h| (plain_cell_inlines(h), inlines_contain_code(h))).collect();
    let row_cells: Vec<Vec<(String, bool)>> = rows
        .iter()
        .map(|r| {
            (0..cols)
                .map(|ci| {
                    r.get(ci)
                        .map(|c| (plain_cell_inlines(c), inlines_contain_code(c)))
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
}
