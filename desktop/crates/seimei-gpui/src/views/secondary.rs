//! Secondary screens and sheets: Search, Watches, Files gallery, Lightbox, Settings, Audit, Devices, Secrets, Local File and Artifact modals.

use std::cell::RefCell;
use std::collections::HashSet;
use std::ops::Range;
use std::sync::{Mutex, OnceLock};

use gpui::prelude::*;
use gpui::{
    AnimationExt, Context, Div, ElementId, Focusable, FontWeight, HighlightStyle, MouseButton, MouseDownEvent,
    MouseMoveEvent, ScrollHandle, ScrollWheelEvent, SharedString, StyledText, Window, div, point, px,
};
use seimei_client::format::{
    ago, clock_local, day_key, day_label, format_bytes, now_secs, phase_ms, reset_clock_local, when_local,
};
use seimei_client::models::{SearchHit, WatchHook};
use serde_json::Value;

use super::{
    error_banner, group_by_day, icon_tile, loading_block, page_scroll, section_header, section_header_spaced,
    settings_row,
};
use crate::app::SeimeiApp;
use crate::assets::{Icon, icon};
use crate::components::widgets::{
    apply_group_radii, apply_stateful_group_radii, empty_state, filled_pill, icon_btn_titled, m3_switch, modal_sheet,
    text_btn, tonal_pill,
};
use crate::motion::{effects_fast, fade_in_fast_animation, is_reduced_motion, spatial_fast};
use crate::shapes::shaped_badge;
use crate::state::{ActiveSheet, ConfirmAction, ConfirmDialog};
use crate::theme::{AlphaExt, M3Shape, mono_font, state_layer_hover, tabular_font};

const UPLOAD_KEEP_SECS: f64 = 30.0 * 86_400.0;
const LOCAL_FILE_LINE_HEIGHT: f32 = 19.0;

static ARTIFACT_SOURCE_TOGGLED: OnceLock<Mutex<HashSet<String>>> = OnceLock::new();

thread_local! {
    static LOCAL_FILE_SCROLL: RefCell<ScrollHandle> = RefCell::new(ScrollHandle::new());
}

/// Scrolls the local file preview container to bring 1-based `start` line near the top/center.
pub(crate) fn scroll_local_file_to_line(start: usize) {
    if start == 0 {
        return;
    }
    let y = (start.saturating_sub(4) as f32) * LOCAL_FILE_LINE_HEIGHT;
    crate::smooth_scroll::cancel(crate::smooth_scroll::LOCAL_FILE);
    LOCAL_FILE_SCROLL.with(|h| {
        h.borrow().set_offset(point(px(0.0), px(-y)));
    });
}

fn artifact_source_visible(id: &str, is_svg: bool) -> bool {
    let toggled = ARTIFACT_SOURCE_TOGGLED
        .get_or_init(|| Mutex::new(HashSet::new()))
        .lock()
        .map(|s| s.contains(id))
        .unwrap_or(false);
    // SVG defaults to rasterized preview with optional source; HTML defaults to source visible with toggle.
    if is_svg { toggled } else { !toggled }
}

fn toggle_artifact_source(id: &str) {
    if let Ok(mut set) = ARTIFACT_SOURCE_TOGGLED.get_or_init(|| Mutex::new(HashSet::new())).lock()
        && !set.remove(id)
    {
        if set.len() >= 64 {
            set.clear();
        }
        set.insert(id.to_string());
    }
}

/// Resolves the display title for a search hit, falling back to `brand` for main-chat hits.
pub(crate) fn search_hit_title(hit: &SearchHit, brand: &str) -> String {
    if hit.where_in == "chat" || hit.name.trim().is_empty() { brand.to_string() } else { hit.name.clone() }
}

/// Builds inline `StyledText` text and byte-range highlight spans for a search snippet
pub(crate) fn build_search_snippet_highlights(
    parts: &[String],
    is_user_hit: bool,
    primary_bg: gpui::Hsla,
    strong_fg: gpui::Hsla,
) -> (String, Vec<(Range<usize>, HighlightStyle)>) {
    let mut text = String::new();
    let mut spans = Vec::new();
    if is_user_hit {
        let start = 0;
        text.push_str("You: ");
        spans.push((
            start..text.len(),
            HighlightStyle { color: Some(strong_fg), font_weight: Some(FontWeight::MEDIUM), ..Default::default() },
        ));
    }
    for (idx, part) in parts.iter().enumerate() {
        let start = text.len();
        text.push_str(part);
        let end = text.len();
        if idx % 2 == 1 && end > start {
            spans.push((start..end, HighlightStyle { background_color: Some(primary_bg), ..Default::default() }));
        }
    }
    (text, spans)
}

/// Formats relative lead time for an upcoming timer (`"due"`, `"in 28m"`, `"in 3h"`, `"in 2d"`).
pub(crate) fn ahead_text(at: f64, now: f64) -> String {
    let s = at - now;
    if s <= 0.0 {
        return "due".into();
    }
    if s < 3600.0 {
        format!("in {}m", ((s / 60.0).round() as u64).max(1))
    } else if s < 86_400.0 {
        format!("in {}h", (s / 3600.0).round() as u64)
    } else {
        format!("in {}d", (s / 86_400.0).round() as u64)
    }
}

/// Chooses the dedicated file-kind icon for Files gallery rows
pub(crate) fn gallery_file_icon(kind: &str, name: &str) -> Icon {
    let k = kind.to_ascii_lowercase();
    if k == "audio" {
        return Icon::FileAudio;
    }
    if k == "video" {
        return Icon::FileVideo;
    }
    if k == "archive" {
        return Icon::FileArchive;
    }
    if k == "image" {
        return Icon::FileImage;
    }
    let ext = name.rsplit('.').next().unwrap_or("").to_ascii_lowercase();
    match ext.as_str() {
        "mp3" | "wav" | "ogg" | "m4a" | "aac" | "flac" | "opus" => Icon::FileAudio,
        "mp4" | "mkv" | "mov" | "avi" | "webm" => Icon::FileVideo,
        "zip" | "tar" | "gz" | "tgz" | "bz2" | "xz" | "7z" | "rar" => Icon::FileArchive,
        "png" | "jpg" | "jpeg" | "gif" | "webp" | "svg" | "bmp" => Icon::FileImage,
        _ => Icon::FileDoc,
    }
}

/// Strips `mcp__<server>__` tool prefixes to match web/account.js activity log formatting.
pub(crate) fn strip_mcp_prefix(tool: &str) -> &str {
    if let Some(rest) = tool.strip_prefix("mcp__")
        && let Some((_, tail)) = rest.split_once("__")
    {
        return tail;
    }
    tool
}

/// Resolves the actor display name for an audit call (`"seimei"` or empty -> brand).
pub(crate) fn audit_actor_name<'a>(who: Option<&'a str>, brand: &'a str) -> &'a str {
    match who {
        Some(w) if !w.trim().is_empty() && w != "seimei" => w,
        _ => brand,
    }
}

/// Extracts the primary human-readable argument from an audit call's input JSON, matching `auditWhat` in web/account.js.
pub(crate) fn audit_what(input: &Value) -> String {
    const KEYS: [&str; 12] = [
        "command",
        "file_path",
        "path",
        "pattern",
        "url",
        "query",
        "description",
        "prompt",
        "to",
        "task",
        "worker",
        "session",
    ];
    let parsed_owned: Option<Value>;
    let obj = match input {
        Value::Object(m) => Some(m),
        Value::String(s) => {
            if s.trim() == "{}" || s.trim().is_empty() {
                return String::new();
            }
            parsed_owned = serde_json::from_str::<Value>(s).ok();
            match parsed_owned.as_ref() {
                Some(Value::Object(m)) => Some(m),
                _ => return s.clone(),
            }
        }
        Value::Null => return String::new(),
        other => return other.to_string(),
    };
    if let Some(map) = obj {
        for key in KEYS {
            if let Some(val) = map.get(key).and_then(Value::as_str) {
                let trimmed = val.trim();
                if !trimmed.is_empty() {
                    return trimmed.lines().next().unwrap_or("").to_string();
                }
            }
        }
        if map.is_empty() {
            return String::new();
        }
    }
    match input {
        Value::String(s) => s.clone(),
        other => other.to_string(),
    }
}

/// Formats full wrapped JSON for an expanded Activity Log row
fn format_audit_expanded(input: &Value) -> String {
    match input {
        Value::String(s) => match serde_json::from_str::<Value>(s) {
            Ok(parsed) => serde_json::to_string_pretty(&parsed).unwrap_or_else(|_| s.clone()),
            Err(_) => s.clone(),
        },
        Value::Null => String::new(),
        other => serde_json::to_string_pretty(other).unwrap_or_else(|_| other.to_string()),
    }
}

/// Formats the live `M:SS` pairing-code expiry countdown; returns `None` once expired.
pub(crate) fn format_pair_countdown(expires_at: f64, now: f64) -> Option<String> {
    let rem = (expires_at - now).round() as i64;
    if rem <= 0 {
        return None;
    }
    Some(format!("Single-use, expires in {}:{:02}", rem / 60, rem % 60))
}

/// Builds the full webhook URL from the server base URL and the hook's `path` (or watch ID fallback).
pub(crate) fn webhook_url(base: &str, hook_path: &str, watch_id: &str) -> String {
    let base = base.trim_end_matches('/');
    let rel = if hook_path.trim().is_empty() {
        format!("hooks/{watch_id}")
    } else {
        hook_path.trim_start_matches('/').to_string()
    };
    format!("{base}/{rel}")
}

/// Returns the `(label, hint, clipboard_text, snack_text)` rows for a webhook watch detail sheet.
pub(crate) fn webhook_copy_actions(
    base: &str,
    hook: &WatchHook,
    watch_id: &str,
) -> Vec<(&'static str, &'static str, String, &'static str)> {
    let url = webhook_url(base, &hook.path, watch_id);
    if hook.auth == "token" {
        let with_token = format!("{url}?token={}", hook.secret);
        vec![
            ("Copy URL", "Send the secret as Authorization: Bearer", url, "Copied webhook URL"),
            ("Copy secret", "The bearer token", hook.secret.clone(), "Copied webhook secret"),
            (
                "Copy URL with token",
                "For a sender that cannot set a header",
                with_token,
                "Copied webhook URL with token",
            ),
        ]
    } else {
        vec![
            ("Copy URL", "The payload URL, with content type JSON", url, "Copied webhook URL"),
            ("Copy secret", "The sender signs each delivery with it", hook.secret.clone(), "Copied webhook secret"),
        ]
    }
}

/// Extracts the display host (without `https://` scheme) for phone/computer pairing instructions.
fn display_server_host(base: &str) -> String {
    base.strip_prefix("https://").or_else(|| base.strip_prefix("http://")).unwrap_or(base).to_string()
}

/// Renders Search with window-aware 2px primary focus ring on the search pill
pub fn render_search_with_window(app: &SeimeiApp, window: &Window, cx: &mut Context<SeimeiApp>) -> impl IntoElement {
    let t = &app.theme;
    let now = now_secs();
    let query_val = app.search_input.read(cx).value().to_string();
    let has_query = !query_val.is_empty();
    let focused = app.search_input.read(cx).focus_handle(cx).is_focused(window);

    let bar_base = div()
        .w_full()
        .h(px(48.0))
        .px(px(16.0))
        .mb(px(12.0))
        .rounded_full()
        .bg(t.container_high)
        .flex()
        .items_center()
        .gap(px(10.0))
        .child(icon(Icon::Search, 20.0, t.text_3))
        .child(div().flex_1().min_w_0().child(app.search_input.clone()))
        .when(has_query, |el| {
            el.child(
                div()
                    .id("search-clear")
                    .size(px(32.0))
                    .rounded_full()
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .hover(|s| s.bg(state_layer_hover(t.text, t.container_high)))
                    .on_click(cx.listener(|app, _, _, cx| app.clear_search(cx)))
                    .child(icon(Icon::Close, 18.0, t.text_3)),
            )
        });
    let bar = if focused {
        bar_base.border_2().border_color(t.primary)
    } else {
        bar_base.border_2().border_color(gpui::transparent_black())
    };

    let mut content = div().w_full().max_w(px(720.0)).mx_auto().flex().flex_col().child(bar);

    if let Some(err) = &app.state.search_error {
        content = content.child(
            div()
                .w_full()
                .mb(px(12.0))
                .px(px(14.0))
                .py(px(10.0))
                .rounded(px(M3Shape::MD))
                .bg(t.error_container)
                .text_size(px(13.0))
                .text_color(t.on_error_container)
                .child(err.clone()),
        );
    }

    if app.state.search_hits.is_empty() {
        if app.state.search_loading {
            content = content.child(loading_block("Searching...", t, app.freeze_motion));
        } else if query_val.trim().is_empty() {
            content = content.child(empty_state("Search your history", "Search messages, side threads, and agents", t));
        } else {
            content = content.child(empty_state("No matches", "All search terms must appear in the same message.", t));
        }
    } else {
        // Group search hits by local calendar day (`day_key`) with segmented per-day groups.
        let day_groups = group_by_day(&app.state.search_hits, |h| h.t, now);

        for (day_lbl, hits) in day_groups {
            content = content.child(
                div()
                    .mt(px(12.0))
                    .mb(px(6.0))
                    .px(px(16.0))
                    .text_size(px(13.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(t.text_2)
                    .child(day_lbl),
            );
            let mut grp = div().flex().flex_col().gap(px(2.0));
            let n = hits.len();
            for (local_i, (global_i, hit)) in hits.into_iter().enumerate() {
                let hit_clone = hit.clone();
                let is_traj = hit.lane.as_deref() == Some("t");
                let hit_title = search_hit_title(hit, &app.state.brand);
                let source_icon = match hit.where_in.as_str() {
                    "thread" => Icon::Thread,
                    "worker" => Icon::Spark,
                    _ => Icon::Mark,
                };
                let source_tag: Option<&'static str> = match hit.where_in.as_str() {
                    "chat" if is_traj => Some("Trajectory"),
                    "thread" => Some("Side thread"),
                    "worker" => Some("Shikigami"),
                    _ => None,
                };
                let is_user_hit = hit.kind == "user" || (hit.kind == "voice" && hit.who.as_deref() == Some("user"));
                let (snippet_text, highlights) =
                    build_search_snippet_highlights(&hit.parts, is_user_hit, t.primary.with_alpha(0.30), t.text);
                let mut styled = StyledText::new(snippet_text);
                if !highlights.is_empty() {
                    styled = styled.with_highlights(highlights);
                }

                let title_row = div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(8.0))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.0))
                            .min_w_0()
                            .child(
                                div()
                                    .text_size(px(14.0))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(t.text)
                                    .truncate()
                                    .child(hit_title),
                            )
                            .when_some(source_tag, |el, tag| {
                                el.child(
                                    div()
                                        .px(px(6.0))
                                        .py(px(1.0))
                                        .rounded(px(6.0))
                                        .bg(t.container_high)
                                        .text_size(px(11.0))
                                        .text_color(t.text_3)
                                        .child(tag),
                                )
                            }),
                    )
                    .child(
                        div()
                            .flex_none()
                            .font(tabular_font())
                            .text_size(px(12.0))
                            .text_color(t.text_3)
                            .child(clock_local(hit.t)),
                    );

                let row_hover = state_layer_hover(t.text, t.container);
                let reduced = is_reduced_motion();
                let mut srow = apply_stateful_group_radii(
                    div()
                        .id(ElementId::Name(SharedString::from(format!("shit-{global_i}"))))
                        .w_full()
                        .px(px(16.0))
                        .py(px(12.0))
                        .bg(t.container),
                    local_i,
                    n,
                    M3Shape::LG_INC,
                    M3Shape::XS,
                )
                .flex()
                .items_start()
                .gap(px(12.0))
                .cursor_pointer()
                .hover(move |s| s.bg(row_hover))
                .on_click(cx.listener(move |app, _, _, cx| app.jump_to_search_hit(hit_clone.clone(), cx)))
                .child(icon_tile(source_icon, 20.0, 40.0, t.container_high, t.text_2, M3Shape::MD))
                .child(
                    div().flex_1().min_w_0().flex().flex_col().gap(px(4.0)).child(title_row).child(
                        div()
                            .w_full()
                            .max_h(px(60.0))
                            .overflow_hidden()
                            .text_size(px(14.0))
                            .line_height(px(20.0))
                            .text_color(t.text_2)
                            .child(styled),
                    ),
                );
                if !reduced {
                    srow = srow.transitions(|tr| tr.bg(effects_fast()).rounded(spatial_fast()));
                }
                grp = grp.child(srow);
            }
            content = content.child(grp);
        }

        if app.state.search_more
            && let Some(last_t) = app.state.search_hits.last().map(|h| h.t)
        {
            let q = query_val;
            let loading = app.state.search_loading;
            content = content.child(
                tonal_pill("search-more", if loading { "Loading..." } else { "Older matches" }, t)
                    .self_center()
                    .mt(px(14.0))
                    .when(loading, |el| el.opacity(0.5).cursor_default())
                    .when(!loading, |el| {
                        el.on_click(cx.listener(move |app, _, _, cx| app.run_search(q.clone(), Some(last_t), cx)))
                    }),
            );
        }
    }

    page_scroll("search-scroll", content, 12.0, 40.0, app)
}

pub fn render_watches(app: &SeimeiApp, cx: &mut Context<SeimeiApp>) -> impl IntoElement {
    let t = &app.theme;
    let now = now_secs();
    let mut content = div().w_full().max_w(px(720.0)).mx_auto().flex().flex_col();

    if app.state.watches.is_empty() && app.state.watches_loading {
        content = content.child(loading_block("Loading watches...", t, app.freeze_motion));
    } else if app.state.watches.is_empty() {
        content = content.child(empty_state("No watches", "Timers and active triggers appear here.", t));
    } else {
        for (grp_key, title, ic) in [
            ("time", "Timers", Icon::Timer),
            ("exits", "When it exits", Icon::Terminal),
            ("hook", "Webhooks", Icon::Webhook),
            ("reboot", "After reboot", Icon::Reboot),
            ("ping", "Pings", Icon::Bell),
        ] {
            let rows: Vec<_> = app
                .state
                .watches
                .iter()
                .filter(|w| {
                    let g = if w.group.is_empty() { "ping" } else { w.group.as_str() };
                    g == grp_key
                })
                .collect();
            if rows.is_empty() {
                continue;
            }
            content = content.child(section_header_spaced(title, 16.0, 8.0, t));
            let mut grp = div().flex().flex_col().gap(px(2.0));
            let n = rows.len();
            for (i, w) in rows.iter().enumerate() {
                let wid = w.id.clone();
                let sub_text =
                    w.sub.as_deref().or_else(|| w.extra.get("sub").and_then(Value::as_str)).unwrap_or("").to_string();
                let mut meta_bits = Vec::new();
                if grp_key == "time" {
                    if let Some(every) = w.every.as_deref().filter(|s| !s.is_empty()) {
                        meta_bits.push(format!("Every {every}"));
                    }
                    if let Some(timeout) = w.timeout
                        && (timeout - 30.0).abs() > f64::EPSILON
                    {
                        meta_bits.push(format!("Timeout {}s", timeout.round() as i64));
                    }
                    if let Some(checked) = w.last_checked {
                        meta_bits.push(format!("Checked {}", ago(checked, now)));
                    }
                }
                let meta_line = meta_bits.join(" - ");

                let tile = if w.running {
                    shaped_badge(
                        "cookie9",
                        40.0,
                        t.primary_container,
                        t.on_primary_container,
                        Some((ic, 20.0)),
                        true,
                        phase_ms(&w.id),
                        app.freeze_motion,
                    )
                    .into_any_element()
                } else {
                    icon_tile(ic, 20.0, 40.0, t.container_high, t.text_2, M3Shape::MD).into_any_element()
                };

                let time_col = match (grp_key, w.at) {
                    ("time", Some(at)) => Some(
                        div()
                            .flex_none()
                            .flex()
                            .flex_col()
                            .items_end()
                            .font(tabular_font())
                            .child(div().text_size(px(12.5)).text_color(t.text_2).child(reset_clock_local(at, now)))
                            .child(div().text_size(px(11.5)).text_color(t.text_3).child(ahead_text(at, now))),
                    ),
                    ("ping", _) => None,
                    (_, Some(at)) => Some(
                        div()
                            .flex_none()
                            .font(tabular_font())
                            .text_size(px(12.0))
                            .text_color(t.text_3)
                            .child(ago(at, now)),
                    ),
                    _ => None,
                };

                let row_hover = state_layer_hover(t.text, t.container);
                let reduced = is_reduced_motion();
                let mut wrow = apply_stateful_group_radii(
                    div()
                        .id(ElementId::Name(SharedString::from(format!("wrow-{}", w.id))))
                        .w_full()
                        .min_h(px(64.0))
                        .px(px(16.0))
                        .py(px(12.0))
                        .bg(t.container),
                    i,
                    n,
                    M3Shape::LG_INC,
                    M3Shape::XS,
                )
                .flex()
                .items_center()
                .gap(px(14.0))
                .cursor_pointer()
                .hover(move |s| s.bg(row_hover))
                .on_click(cx.listener(move |app, _, _, cx| app.open_sheet(ActiveSheet::WatchDetail(wid.clone()), cx)))
                .child(tile)
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .gap(px(2.0))
                        .child(
                            div()
                                .text_size(px(15.0))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(t.text)
                                .truncate()
                                .child(w.title.clone()),
                        )
                        .when(!sub_text.is_empty(), |el| {
                            el.child(div().text_size(px(13.0)).text_color(t.text_2).truncate().child(sub_text))
                        })
                        .when(!meta_line.is_empty(), |el| {
                            el.child(div().text_size(px(12.0)).text_color(t.text_3).truncate().child(meta_line))
                        }),
                )
                .when_some(time_col, |el, tc| el.child(tc));
                if !reduced {
                    wrow = wrow.transitions(|tr| tr.bg(effects_fast()).rounded(spatial_fast()));
                }
                grp = grp.child(wrow);
            }
            content = content.child(grp);
        }
    }

    page_scroll("watches-scroll", content, 8.0, 40.0, app)
}

pub fn render_files(app: &SeimeiApp, cx: &mut Context<SeimeiApp>) -> impl IntoElement {
    let t = &app.theme;
    let now = now_secs();
    let mut content = div().w_full().max_w(px(720.0)).mx_auto().flex().flex_col().gap(px(12.0));

    if app.state.gallery.is_empty() {
        content = content.child(empty_state("No files yet", "Images and files shared in chat appear here.", t));
    } else {
        // Group items by (year, yday) day_key so items from different years never merge
        struct GalleryDayGroup<'a> {
            key: (i32, i32),
            label: String,
            images: Vec<&'a Value>,
            files: Vec<&'a Value>,
        }
        let mut groups: Vec<GalleryDayGroup<'_>> = Vec::new();
        for item in &app.state.gallery {
            let ts = item["t"].as_f64().unwrap_or(0.0);
            let dk = if ts > 0.0 { day_key(ts) } else { (0, 0) };
            let is_img = item["type"].as_str() == Some("image");
            let existing = if groups.last().is_some_and(|g| g.key == dk) {
                groups.last_mut()
            } else {
                groups.iter_mut().find(|g| g.key == dk)
            };
            if let Some(g) = existing {
                if is_img {
                    g.images.push(item);
                } else {
                    g.files.push(item);
                }
            } else {
                let lbl = if ts > 0.0 { day_label(ts, now) } else { "Files".into() };
                if is_img {
                    groups.push(GalleryDayGroup { key: dk, label: lbl, images: vec![item], files: Vec::new() });
                } else {
                    groups.push(GalleryDayGroup { key: dk, label: lbl, images: Vec::new(), files: vec![item] });
                }
            }
        }

        for (gi, GalleryDayGroup { label: day_lbl, images, files, .. }) in groups.into_iter().enumerate() {
            content = content.child(section_header(day_lbl, t));
            if !images.is_empty() {
                let mut grid = div().w_full().grid().grid_cols(3).gap(px(4.0));
                for (ii, item) in images.iter().enumerate() {
                    let fname = item["file"].as_str().unwrap_or("");
                    let full_path = format!("api/files/{fname}");
                    let thumb_path = format!("api/files/{fname}?w=thumb");
                    let cached = app.media.get(&thumb_path).or_else(|| app.media.get(&full_path));
                    let mut tile = div()
                        .id(ElementId::Name(SharedString::from(format!("gal-img-{gi}-{ii}"))))
                        .w_full()
                        .h(px(210.0))
                        .rounded(px(M3Shape::MD))
                        .bg(t.container)
                        .overflow_hidden()
                        .cursor_pointer()
                        .on_click(cx.listener(move |app, _, _, cx| {
                            app.open_lightbox(full_path.clone(), Some(thumb_path.clone()), cx);
                        }));
                    if let Some(path) = cached {
                        tile = tile.child(
                            gpui::img(path).size_full().rounded(px(M3Shape::MD)).object_fit(gpui::ObjectFit::Cover),
                        );
                    } else {
                        tile = tile.flex().items_center().justify_center().child(icon(Icon::FileImage, 28.0, t.text_3));
                    }
                    grid = grid.child(tile);
                }
                content = content.child(grid);
            }
            if !files.is_empty() {
                let mut fgrp = div().w_full().flex().flex_col().gap(px(2.0));
                let n = files.len();
                for (fi, item) in files.iter().enumerate() {
                    let name = item["name"].as_str().or_else(|| item["file"].as_str()).unwrap_or("file").to_string();
                    let kind = item["kind"].as_str().unwrap_or("");
                    let ic = gallery_file_icon(kind, &name);
                    let from = item["from"].as_str().unwrap_or("");
                    let bytes = item["bytes"].as_u64().or_else(|| item["size"].as_u64()).unwrap_or(0);
                    let ts = item["t"].as_f64().unwrap_or(0.0);
                    let expired = ts > 0.0 && now - ts > UPLOAD_KEEP_SECS;
                    let base_sub =
                        if from.is_empty() { format_bytes(bytes) } else { format!("{from}, {}", format_bytes(bytes)) };
                    let sub = if expired { format!("{base_sub} (Expired)") } else { base_sub };
                    let file_id = item["file"].as_str().unwrap_or("").to_string();
                    let name_dl = name.clone();
                    let row_hover = state_layer_hover(t.text, t.container);
                    let reduced = is_reduced_motion();
                    let mut frow = apply_stateful_group_radii(
                        div()
                            .id(ElementId::Name(SharedString::from(format!("gal-file-{gi}-{fi}"))))
                            .w_full()
                            .min_h(px(60.0))
                            .px(px(16.0))
                            .py(px(10.0))
                            .bg(t.container),
                        fi,
                        n,
                        M3Shape::LG_INC,
                        M3Shape::XS,
                    )
                    .flex()
                    .items_center()
                    .gap(px(14.0))
                    .when(expired, |el| el.opacity(0.55))
                    .when(!expired, |el| {
                        el.cursor_pointer().hover(move |s| s.bg(row_hover)).on_click(cx.listener(
                            move |app, _, _, cx| {
                                app.download_gallery_upload(file_id.clone(), name_dl.clone(), cx);
                            },
                        ))
                    });
                    if !reduced && !expired {
                        frow = frow.transitions(|tr| tr.bg(effects_fast()).rounded(spatial_fast()));
                    }
                    fgrp = fgrp.child(
                        frow.child(
                            div()
                                .size(px(36.0))
                                .rounded(px(10.0))
                                .bg(t.container_high)
                                .flex()
                                .items_center()
                                .justify_center()
                                .child(icon(ic, 18.0, t.text_2)),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .flex_col()
                                .child(
                                    div()
                                        .text_size(px(14.0))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(t.text)
                                        .truncate()
                                        .child(name),
                                )
                                .child(div().text_size(px(12.0)).text_color(t.text_3).child(sub)),
                        )
                        .when(!expired, |el| el.child(icon(Icon::Download, 18.0, t.text_3))),
                    );
                }
                content = content.child(fgrp);
            }
        }
    }

    page_scroll("files-scroll", content, 12.0, 40.0, app)
}

/// Renders the image lightbox sized to `viewport - 24px`
pub fn render_lightbox_with_window(
    app: &SeimeiApp,
    lb: &crate::state::LightboxState,
    window: &Window,
    cx: &mut Context<SeimeiApp>,
) -> Div {
    let t = &app.theme;
    let full_key = lb.full_url.as_deref().unwrap_or(&lb.src_path);
    let cached = app
        .media
        .get(full_key)
        .or_else(|| app.media.get(&lb.src_path))
        .or_else(|| lb.thumb_path.as_deref().and_then(|p| app.media.get(p)));
    let dl = lb.download_path.clone();
    let z = lb.zoom.clamp(1.0, 8.0);
    let vp = window.viewport_size();
    let vw: f32 = vp.width.into();
    let vh: f32 = vp.height.into();
    let (base_w, base_h) = ((vw - 24.0).max(200.0), (vh - 24.0).max(200.0));
    let img_w = base_w * z;
    let img_h = base_h * z;
    let radius = if z <= 1.01 { M3Shape::SM } else { 0.0 };
    let ctrl_bg = t.surface.with_alpha(0.70);

    let img_box = div()
        .id("lb-stage")
        .relative()
        .flex()
        .items_center()
        .justify_center()
        .ml(px(lb.pan_x))
        .mt(px(lb.pan_y))
        .when(z > 1.01, |el| if lb.dragging { el.cursor_grabbing() } else { el.cursor_grab() })
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(|app, ev: &MouseDownEvent, _, cx| {
                cx.stop_propagation();
                if let Some(l) = &mut app.state.lightbox {
                    if ev.click_count >= 2 {
                        if l.zoom > 1.01 {
                            l.zoom = 1.0;
                            l.pan_x = 0.0;
                            l.pan_y = 0.0;
                        } else {
                            l.zoom = 2.5;
                        }
                        l.dragging = false;
                        cx.notify();
                        return;
                    }
                    if l.zoom > 1.01 {
                        l.dragging = true;
                        l.drag_start = (f32::from(ev.position.x), f32::from(ev.position.y));
                        cx.notify();
                    } else {
                        // Clicking an unzoomed image closes the lightbox (matching web/util.js:495).
                        app.state.lightbox = None;
                        cx.notify();
                    }
                }
            }),
        )
        .on_mouse_move(cx.listener(move |app, ev: &MouseMoveEvent, _, cx| {
            if let Some(l) = &mut app.state.lightbox
                && l.dragging
                && l.zoom > 1.01
            {
                let x = f32::from(ev.position.x);
                let y = f32::from(ev.position.y);
                let dx = x - l.drag_start.0;
                let dy = y - l.drag_start.1;
                if dx.abs() < 1.5 && dy.abs() < 1.5 {
                    return;
                }
                l.drag_start = (x, y);
                let max_x = base_w * (l.zoom - 1.0) * 0.55;
                let max_y = base_h * (l.zoom - 1.0) * 0.55;
                let next_x = (l.pan_x + dx).clamp(-max_x, max_x);
                let next_y = (l.pan_y + dy).clamp(-max_y, max_y);
                if (next_x - l.pan_x).abs() >= 0.5 || (next_y - l.pan_y).abs() >= 0.5 {
                    l.pan_x = next_x;
                    l.pan_y = next_y;
                    cx.notify();
                }
            }
        }))
        .on_mouse_up(
            MouseButton::Left,
            cx.listener(|app, _, _, cx| {
                if let Some(l) = &mut app.state.lightbox
                    && l.dragging
                {
                    l.dragging = false;
                    cx.notify();
                }
            }),
        )
        .on_mouse_up_out(
            MouseButton::Left,
            cx.listener(|app, _, _, cx| {
                if let Some(l) = &mut app.state.lightbox
                    && l.dragging
                {
                    l.dragging = false;
                    cx.notify();
                }
            }),
        )
        .child(if let Some(path) = cached {
            gpui::img(path)
                .w(px(img_w))
                .h(px(img_h))
                .rounded(px(radius))
                .object_fit(gpui::ObjectFit::Contain)
                .into_any_element()
        } else {
            div().text_color(t.text).child("Loading image...").into_any_element()
        });

    let reduced = is_reduced_motion();
    let scrim = div()
        .id("lb-scrim")
        .absolute()
        .inset_0()
        .occlude()
        .overflow_hidden()
        .bg(t.surface_lowest.with_alpha(0.94))
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .p(px(12.0))
        .on_scroll_wheel(cx.listener(|app, ev: &ScrollWheelEvent, _, cx| {
            cx.stop_propagation();
            let dy: f32 = ev.delta.pixel_delta(px(24.0)).y.into();
            if dy.abs() < 0.01 {
                return;
            }
            if let Some(l) = &mut app.state.lightbox {
                let factor = if dy > 0.0 { 1.18 } else { 1.0 / 1.18 };
                let next = (l.zoom * factor).clamp(1.0, 8.0);
                l.zoom = next;
                if next <= 1.01 {
                    l.zoom = 1.0;
                    l.pan_x = 0.0;
                    l.pan_y = 0.0;
                    l.dragging = false;
                }
                cx.notify();
            }
        }))
        .on_click(cx.listener(|app, _, _, cx| {
            app.state.lightbox = None;
            cx.notify();
        }))
        .child(img_box)
        .child(
            div()
                .absolute()
                .top(px(16.0))
                .right(px(16.0))
                .flex()
                .items_center()
                .gap(px(8.0))
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .when(z > 1.01, |el| {
                    el.child(
                        tonal_pill("lb-zoom-reset", format!("{}%", (z * 100.0).round() as u32), t)
                            .h(px(36.0))
                            .px(px(12.0))
                            .font(tabular_font())
                            .on_click(cx.listener(|app, _, _, cx| {
                                if let Some(l) = &mut app.state.lightbox {
                                    l.zoom = 1.0;
                                    l.pan_x = 0.0;
                                    l.pan_y = 0.0;
                                    l.dragging = false;
                                }
                                cx.notify();
                            })),
                    )
                })
                .child(icon_btn_titled("lb-open", Icon::Download, 22.0, t.text, "Download", t).bg(ctrl_bg).on_click(
                    cx.listener(move |app, _, _, cx| {
                        app.download_lightbox_image(dl.clone(), cx);
                    }),
                ))
                .child(icon_btn_titled("lb-close", Icon::Close, 22.0, t.text, "Close", t).bg(ctrl_bg).on_click(
                    cx.listener(|app, _, _, cx| {
                        app.state.lightbox = None;
                        cx.notify();
                    }),
                )),
        );
    div().absolute().inset_0().child(scrim.with_animation(
        "lightbox-fade-in",
        fade_in_fast_animation(reduced),
        move |el, delta| {
            if reduced { el } else { el.opacity(delta.clamp(0.0, 1.0)) }
        },
    ))
}

pub fn render_settings(app: &SeimeiApp, cx: &mut Context<SeimeiApp>) -> impl IntoElement {
    let t = &app.theme;
    let auth = app.state.auth_enabled;

    let group_header = |lbl: &'static str| section_header_spaced(lbl, 4.0, 6.0, t);

    let content = div()
        .w_full()
        .max_w(px(720.0))
        .mx_auto()
        .flex()
        .flex_col()
        .gap(px(16.0))
        // Appearance
        .child(
            div().flex().flex_col().gap(px(2.0)).child(group_header("Appearance")).child(
                settings_row("set-theme", Icon::Theme, "Theme", true, false, 0, 1, t)
                    .on_click(cx.listener(|app, _, _, cx| app.open_sheet(ActiveSheet::ThemePicker, cx))),
            ),
        )
        // Server
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(2.0))
                .child(group_header("Server"))
                .child(
                    settings_row("set-cfg", Icon::Server, "Server config", true, false, 0, 2, t)
                        .on_click(cx.listener(|app, _, _, cx| app.open_sheet(ActiveSheet::ServerConfig, cx))),
                )
                .child(
                    settings_row("set-audit", Icon::Audit, "Activity log", true, false, 1, 2, t)
                        .on_click(cx.listener(|app, _, _, cx| app.open_sheet(ActiveSheet::AuditLog, cx))),
                ),
        )
        // Device (only when server auth is enabled)
        .when(auth, |el| {
            el.child(
                div().flex().flex_col().gap(px(2.0)).child(group_header("Device")).child(
                    settings_row("set-devices", Icon::Phone, "Paired devices", true, false, 0, 1, t)
                        .on_click(cx.listener(|app, _, _, cx| app.open_sheet(ActiveSheet::Devices, cx))),
                ),
            )
        })
        // Security
        .child(
            div().flex().flex_col().gap(px(2.0)).child(group_header("Security")).child(
                settings_row("set-secrets", Icon::Key, "Secrets", true, false, 0, 1, t)
                    .on_click(cx.listener(|app, _, _, cx| app.open_sheet(ActiveSheet::Secrets, cx))),
            ),
        )
        // This computer
        .when(app.device_session.is_some(), |el| {
            let autostart = app.host.autostart();
            let total = 2;
            el.child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(2.0))
                    .child(group_header("This computer"))
                    .child(
                        apply_stateful_group_radii(
                            div()
                                .id("host-autostart")
                                .w_full()
                                .min_h(px(56.0))
                                .px(px(16.0))
                                .py(px(12.0))
                                .bg(t.container),
                            0,
                            total,
                            M3Shape::LG_INC,
                            M3Shape::XS,
                        )
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(12.0))
                        .cursor_pointer()
                        .on_click(cx.listener(|app, _, _, cx| {
                            let cur = app.host.autostart();
                            match app.host.set_autostart(!cur) {
                                Ok(()) => cx.notify(),
                                Err(e) => app.show_snack(format!("Autostart failed: {e}"), None, cx),
                            }
                        }))
                        .child(div().text_size(px(15.0)).text_color(t.text).child("Start at login"))
                        .child(m3_switch("sw-host-autostart", autostart, t)),
                    )
                    .child(
                        apply_stateful_group_radii(
                            div().id("host-unpair").w_full().min_h(px(56.0)).px(px(16.0)).py(px(12.0)).bg(t.container),
                            1,
                            total,
                            M3Shape::LG_INC,
                            M3Shape::XS,
                        )
                        .flex()
                        .items_center()
                        .justify_between()
                        .cursor_pointer()
                        .on_click(cx.listener(|app, _, _, cx| {
                            let action = match app.host.device_id() {
                                Some(did) => ConfirmAction::RevokeDevice(did),
                                None => ConfirmAction::Logout,
                            };
                            app.state.confirm = Some(ConfirmDialog {
                                headline: "Unpair this computer?".into(),
                                body: "Revokes this device key on the server and clears cached messages.".into(),
                                confirm_label: "Unpair".into(),
                                danger: true,
                                action,
                            });
                            cx.notify();
                        }))
                        .child(div().text_size(px(15.0)).text_color(t.error).child("Unpair this computer")),
                    ),
            )
        })
        // Data
        .child(div().flex().flex_col().gap(px(2.0)).child(group_header("Data")).child(
            settings_row("set-export", Icon::Download, "Export data", false, false, 0, 1, t).on_click(cx.listener(
                |app, _, _, cx| {
                    app.download_export(cx);
                },
            )),
        ))
        // Unheaded danger Log out row (only when auth is enabled)
        .when(auth, |el| {
            el.child(settings_row("set-logout", Icon::Logout, "Log out", false, true, 0, 1, t).on_click(cx.listener(
                |app, _, _, cx| {
                    app.state.confirm = Some(ConfirmDialog {
                        headline: "Log out?".into(),
                        body: "You will need your password or pairing to sign back in.".into(),
                        confirm_label: "Log out".into(),
                        danger: true,
                        action: ConfirmAction::Logout,
                    });
                    cx.notify();
                },
            )))
        });

    page_scroll("settings-scroll", content, 12.0, 48.0, app)
}

pub fn render_secondary_sheet(app: &SeimeiApp, sheet: &ActiveSheet, cx: &mut Context<SeimeiApp>) -> Div {
    let t = &app.theme;
    let now = now_secs();
    let body = match sheet {
        ActiveSheet::AuditLog => {
            let audit_handle = crate::smooth_scroll::handle_for(crate::smooth_scroll::AUDIT);
            let mut list = crate::smooth_scroll::bind(
                div().id("audit-scroll").max_h(px(520.0)).overflow_y_scroll().flex().flex_col().gap(px(2.0)),
                crate::smooth_scroll::AUDIT,
                &audit_handle,
            );
            if app.state.audit_calls.is_empty() {
                list = list.child(empty_state(
                    "Nothing yet",
                    "Tool calls from the dispatcher and shikigami appear here.",
                    t,
                ));
            } else {
                // Group calls by local calendar day to mirror web/account.js.
                let groups = group_by_day(&app.state.audit_calls, |c| c.t, now);
                for (day_lbl, calls) in groups {
                    list = list.child(
                        div()
                            .mt(px(8.0))
                            .mb(px(4.0))
                            .px(px(8.0))
                            .text_size(px(12.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(t.text_3)
                            .child(day_lbl),
                    );
                    let n = calls.len();
                    for (local_i, (global_i, c)) in calls.into_iter().enumerate() {
                        let actor = audit_actor_name(c.who.as_deref(), &app.state.brand).to_string();
                        let tool = strip_mcp_prefix(&c.tool).to_string();
                        let is_open = app.state.audit_expanded.contains(&global_i);
                        let what = if is_open { format_audit_expanded(&c.input) } else { audit_what(&c.input) };
                        let row_bg = if c.failed { t.error_container.with_alpha(0.35) } else { t.container_high };
                        let top = div()
                            .flex()
                            .items_center()
                            .gap(px(8.0))
                            .child(
                                div()
                                    .font(tabular_font())
                                    .text_size(px(11.5))
                                    .text_color(t.text_3)
                                    .child(clock_local(c.t)),
                            )
                            .child(
                                div()
                                    .text_size(px(13.0))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(t.text)
                                    .child(actor),
                            )
                            .child(
                                div()
                                    .text_size(px(13.0))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(t.primary)
                                    .child(tool),
                            )
                            .when(c.failed, |el| {
                                el.child(
                                    div()
                                        .px(px(6.0))
                                        .py(px(1.0))
                                        .rounded(px(6.0))
                                        .bg(t.error_container)
                                        .text_size(px(11.0))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(t.on_error_container)
                                        .child("Failed"),
                                )
                            });
                        list = list.child(
                            apply_stateful_group_radii(
                                div()
                                    .id(ElementId::Name(SharedString::from(format!("audit-row-{global_i}"))))
                                    .w_full()
                                    .px(px(14.0))
                                    .py(px(10.0))
                                    .bg(row_bg),
                                local_i,
                                n,
                                M3Shape::LG_INC,
                                M3Shape::XS,
                            )
                            .flex()
                            .flex_col()
                            .gap(px(4.0))
                            .cursor_pointer()
                            .on_click(cx.listener(move |app, _, _, cx| {
                                if !app.state.audit_expanded.remove(&global_i) {
                                    app.state.audit_expanded.insert(global_i);
                                }
                                cx.notify();
                            }))
                            .child(top)
                            .when(!what.is_empty(), |el| {
                                if is_open {
                                    el.child(
                                        div()
                                            .w_full()
                                            .p(px(8.0))
                                            .rounded(px(M3Shape::SM))
                                            .bg(t.surface_lowest)
                                            .font(mono_font())
                                            .text_size(px(11.5))
                                            .line_height(px(17.0))
                                            .text_color(t.text_2)
                                            .child(what),
                                    )
                                } else {
                                    el.child(
                                        div()
                                            .font(mono_font())
                                            .text_size(px(12.0))
                                            .text_color(t.text_2)
                                            .truncate()
                                            .child(what),
                                    )
                                }
                            }),
                        );
                    }
                }
            }
            div()
                .flex()
                .flex_col()
                .gap(px(12.0))
                .child(
                    div().text_size(px(22.0)).font_weight(FontWeight::MEDIUM).text_color(t.text).child("Activity log"),
                )
                .child(list)
        }
        ActiveSheet::Devices => {
            let is_device_auth = app.device_session.is_some();
            let mut list = div().flex().flex_col().gap(px(2.0));
            let n = app.state.devices.len();
            for (i, d) in app.state.devices.iter().enumerate() {
                let did = d.id.clone();
                let dname = d.name.clone();
                let is_this = d.this;
                let mut meta_parts = Vec::new();
                if d.created > 0.0 {
                    meta_parts.push(format!("Paired {}", when_local(d.created, now)));
                }
                if is_this {
                    meta_parts.push("This device".into());
                } else if d.used > 0.0 {
                    meta_parts.push(format!("Last seen {}", when_local(d.used, now)));
                }
                let meta_text = if meta_parts.is_empty() { "Paired".into() } else { meta_parts.join(" - ") };

                list = list.child(
                    apply_group_radii(
                        div().w_full().min_h(px(60.0)).px(px(16.0)).py(px(10.0)).bg(t.container_high),
                        i,
                        n,
                        M3Shape::LG_INC,
                        M3Shape::XS,
                    )
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(8.0))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .min_w_0()
                            .child(
                                div()
                                    .text_size(px(15.0))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(t.text)
                                    .truncate()
                                    .child(d.name.clone()),
                            )
                            .child(div().text_size(px(12.0)).text_color(t.text_3).child(meta_text)),
                    )
                    .child(
                        text_btn(ElementId::Name(SharedString::from(format!("rev-{}", d.id))), "Unpair", true, t)
                            .on_click(cx.listener(move |app, _, _, cx| {
                                if !is_this && is_device_auth {
                                    let msg = "Sign in again to continue (unpair other devices from a password or browser login).".to_string();
                                    app.state.pair_error = Some(msg.clone());
                                    app.show_snack(msg, None, cx);
                                    cx.notify();
                                    return;
                                }
                                app.state.confirm = Some(ConfirmDialog {
                                    headline: format!("Unpair {dname}?"),
                                    body: "This device will lose access immediately.".into(),
                                    confirm_label: "Unpair".into(),
                                    danger: true,
                                    action: ConfirmAction::RevokeDevice(did.clone()),
                                });
                                cx.notify();
                            })),
                    ),
                );
            }
            let hdr = div()
                .flex()
                .items_center()
                .justify_between()
                .child(
                    div()
                        .text_size(px(22.0))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(t.text)
                        .child("Paired devices"),
                )
                .child(
                    filled_pill("dev-gen-pair", "Pair device", t)
                        .h(px(38.0))
                        .on_click(cx.listener(|app, _, _, cx| app.generate_pair_code(cx))),
                );
            let mut box_el = div().flex().flex_col().gap(px(12.0)).child(hdr);

            // Android APK info block (`GET /api/app`,).
            if let Some(info) = &app.state.app_info {
                if info["available"].as_bool() == Some(true) {
                    let ver = info["version"].as_str().unwrap_or("");
                    let size = info["size"].as_u64().unwrap_or(0);
                    let mb = format!("{:.1} MB", size as f64 / 1_048_576.0);
                    box_el = box_el.child(
                        div()
                            .w_full()
                            .px(px(14.0))
                            .py(px(10.0))
                            .rounded(px(M3Shape::MD))
                            .bg(t.container_high)
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap(px(8.0))
                            .child(
                                div().text_size(px(13.0)).text_color(t.text_2).child(format!("Android {ver} ({mb})")),
                            )
                            .child(tonal_pill("dev-dl-apk", "Download the app", t).h(px(36.0)).on_click(cx.listener(
                                |app, _, _, cx| {
                                    app.download_android_apk(cx);
                                },
                            ))),
                    );
                } else {
                    box_el = box_el.child(
                        div()
                            .text_size(px(12.5))
                            .text_color(t.text_3)
                            .child("Android APK not available on this server."),
                    );
                }
            }

            if let Some(err) = &app.state.pair_error {
                box_el = box_el.child(error_banner(err.clone(), t));
            }

            if let Some((code, _)) = &app.state.pair_code {
                let countdown = app.state.pair_expires_at.and_then(|exp| format_pair_countdown(exp, now));
                if let Some(exp_text) = countdown {
                    let code_copy = code.clone();
                    let host = app.client.as_ref().map(|c| display_server_host(c.base())).unwrap_or_default();
                    let host_copy = host.clone();
                    box_el = box_el.child(
                        div()
                            .w_full()
                            .p(px(16.0))
                            .rounded(px(M3Shape::LG))
                            .bg(t.surface_lowest)
                            .border_1()
                            .border_color(t.outline_variant)
                            .flex()
                            .flex_col()
                            .gap(px(10.0))
                            .when(!host.is_empty(), |el| {
                                el.child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .justify_between()
                                        .gap(px(8.0))
                                        .child(
                                            div()
                                                .flex()
                                                .flex_col()
                                                .min_w_0()
                                                .child(
                                                    div()
                                                        .text_size(px(12.0))
                                                        .text_color(t.text_3)
                                                        .child("In the app, connect to"),
                                                )
                                                .child(
                                                    div()
                                                        .font(mono_font())
                                                        .text_size(px(13.0))
                                                        .text_color(t.text)
                                                        .truncate()
                                                        .child(host),
                                                ),
                                        )
                                        .child(tonal_pill("dev-copy-host", "Copy", t).h(px(32.0)).on_click(
                                            cx.listener(move |app, _, _, cx| {
                                                crate::app::chat_actions::write_clipboard_text(host_copy.clone(), cx);
                                                app.show_snack("Copied".into(), None, cx);
                                            }),
                                        )),
                                )
                            })
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .gap(px(8.0))
                                    .child(
                                        div()
                                            .flex()
                                            .flex_col()
                                            .gap(px(2.0))
                                            .child(
                                                div()
                                                    .text_size(px(12.0))
                                                    .text_color(t.text_3)
                                                    .child("then type this code:"),
                                            )
                                            .child(
                                                div()
                                                    .font(mono_font())
                                                    .text_size(px(34.0))
                                                    .line_height(px(40.0))
                                                    .font_weight(FontWeight::MEDIUM)
                                                    .text_color(t.primary)
                                                    .child(code.clone()),
                                            )
                                            .child(
                                                div()
                                                    .font(tabular_font())
                                                    .text_size(px(12.0))
                                                    .text_color(t.text_3)
                                                    .child(exp_text),
                                            ),
                                    )
                                    .child(tonal_pill("dev-copy-code", "Copy code", t).h(px(36.0)).on_click(
                                        cx.listener(move |app, _, _, cx| {
                                            crate::app::chat_actions::write_clipboard_text(code_copy.clone(), cx);
                                            app.show_snack("Copied pairing code".into(), None, cx);
                                        }),
                                    )),
                            ),
                    );
                }
            }
            box_el.child(if n == 0 {
                empty_state("None yet", "Paired phones and computers appear here.", t)
            } else {
                list
            })
        }
        ActiveSheet::Secrets => {
            let mut list = div().flex().flex_col().gap(px(2.0));
            let n = app.state.secrets.len();
            let brand = app.state.brand.clone();
            for (i, s) in app.state.secrets.iter().enumerate() {
                let sname = s.name.clone();
                let brand_c = brand.clone();
                let title = match s.label.as_deref().filter(|l| !l.is_empty()) {
                    Some(lbl) => format!("{lbl} ({})", s.name),
                    None => s.name.clone(),
                };
                let sub = if s.at > 0.0 {
                    let from =
                        s.device.as_deref().filter(|d| !d.is_empty()).map(|d| format!(" from {d}")).unwrap_or_default();
                    format!("Given {}{from}", when_local(s.at, now))
                } else {
                    String::new()
                };
                list = list.child(
                    apply_group_radii(
                        div().w_full().min_h(px(56.0)).px(px(16.0)).py(px(10.0)).bg(t.container_high),
                        i,
                        n,
                        M3Shape::LG_INC,
                        M3Shape::XS,
                    )
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(8.0))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .min_w_0()
                            .child(
                                div().font(mono_font()).text_size(px(14.0)).text_color(t.text).truncate().child(title),
                            )
                            .when(!sub.is_empty(), |el| {
                                el.child(div().text_size(px(12.0)).text_color(t.text_3).child(sub))
                            }),
                    )
                    .child(
                        text_btn(ElementId::Name(SharedString::from(format!("del-sec-{}", s.name))), "Delete", true, t)
                            .on_click(cx.listener(move |app, _, _, cx| {
                                app.state.confirm = Some(ConfirmDialog {
                                    headline: format!("Delete {sname}?"),
                                    body: format!(
                                        "Deletes the secret file. Running plugins keep cached values until {brand_c} restarts. Revoke it with the provider if compromised."
                                    ),
                                    confirm_label: "Delete".into(),
                                    danger: true,
                                    action: ConfirmAction::DeleteSecret(sname.clone()),
                                });
                                cx.notify();
                            })),
                    ),
                );
            }
            div()
                .flex()
                .flex_col()
                .gap(px(12.0))
                .child(div().text_size(px(22.0)).font_weight(FontWeight::MEDIUM).text_color(t.text).child("Secrets"))
                .child(div().text_size(px(13.0)).text_color(t.text_3).child(
                    "Secrets requested by agents are stored in private files on the server and never posted to chat.",
                ))
                .child(if n == 0 { empty_state("None yet", "Secrets entered on cards appear here.", t) } else { list })
        }
        ActiveSheet::WatchDetail(id) => {
            let w = app.state.watches.iter().find(|w| &w.id == id);
            let title = w.map(|w| w.title.clone()).unwrap_or_else(|| "Watch".into());
            let sub = w
                .and_then(|w| w.sub.as_deref().or_else(|| w.extra.get("sub").and_then(Value::as_str)))
                .unwrap_or("")
                .to_string();
            let hook = w.and_then(|w| w.hook.as_ref()).filter(|h| !h.secret.is_empty());
            let wid = id.clone();
            let brand = app.state.brand.clone();
            let mut box_el = div()
                .flex()
                .flex_col()
                .gap(px(12.0))
                .child(div().text_size(px(20.0)).font_weight(FontWeight::MEDIUM).text_color(t.text).child(title))
                .when(!sub.is_empty(), |el| el.child(div().text_size(px(14.0)).text_color(t.text_2).child(sub)));

            if let (Some(h), Some(c)) = (hook, app.client.as_ref()) {
                let actions = webhook_copy_actions(c.base(), h, id);
                let mut hook_grp = div().flex().flex_col().gap(px(2.0));
                let total = actions.len();
                for (ai, (label, hint, clip_text, snack_msg)) in actions.into_iter().enumerate() {
                    hook_grp = hook_grp.child(
                        apply_stateful_group_radii(
                            div()
                                .id(ElementId::Name(SharedString::from(format!("watch-hook-{ai}"))))
                                .w_full()
                                .min_h(px(56.0))
                                .px(px(14.0))
                                .py(px(10.0))
                                .bg(t.surface_lowest),
                            ai,
                            total,
                            M3Shape::LG_INC,
                            M3Shape::XS,
                        )
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(12.0))
                        .cursor_pointer()
                        .hover(|s| s.bg(t.container_high))
                        .on_click(cx.listener(move |app, _, _, cx| {
                            crate::app::chat_actions::write_clipboard_text(clip_text.clone(), cx);
                            app.show_snack(snack_msg.into(), None, cx);
                        }))
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .min_w_0()
                                .child(
                                    div()
                                        .text_size(px(14.0))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(t.text)
                                        .child(label),
                                )
                                .child(div().text_size(px(12.0)).text_color(t.text_3).child(hint)),
                        )
                        .child(icon(Icon::Copy, 18.0, t.primary)),
                    );
                }
                box_el = box_el.child(hook_grp);
            } else if let Some(w_item) = w.filter(|w| w.group == "hook")
                && let Some(c) = &app.client
            {
                let u = webhook_url(c.base(), w_item.hook.as_ref().map(|h| h.path.as_str()).unwrap_or(""), &w_item.id);
                let u_copy = u.clone();
                box_el = box_el.child(
                    div()
                        .w_full()
                        .p(px(12.0))
                        .rounded(px(M3Shape::MD))
                        .bg(t.surface_lowest)
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(8.0))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .font(mono_font())
                                .text_size(px(12.0))
                                .text_color(t.text_2)
                                .truncate()
                                .child(u),
                        )
                        .child(tonal_pill("watch-cp-url", "Copy URL", t).h(px(34.0)).on_click(cx.listener(
                            move |app, _, _, cx| {
                                crate::app::chat_actions::write_clipboard_text(u_copy.clone(), cx);
                                app.show_snack("Copied webhook URL".into(), None, cx);
                            },
                        ))),
                );
            }

            // Watch remove row includes "{brand} will be notified." subtitle
            let rm_hover = state_layer_hover(t.error, t.surface_lowest);
            let brand_notify = format!("{brand} will be notified.");
            let brand_notify_dlg = brand_notify.clone();
            box_el.child(
                div()
                    .id("watch-rm")
                    .w_full()
                    .min_h(px(56.0))
                    .px(px(14.0))
                    .py(px(10.0))
                    .rounded(px(M3Shape::LG))
                    .bg(t.surface_lowest)
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(12.0))
                    .cursor_pointer()
                    .hover(move |s| s.bg(rm_hover))
                    .on_click(cx.listener(move |app, _, _, cx| {
                        app.state.confirm = Some(ConfirmDialog {
                            headline: "Remove watch?".into(),
                            body: format!("Stops this watch rule on the server. {brand_notify_dlg}"),
                            confirm_label: "Remove".into(),
                            danger: true,
                            action: ConfirmAction::RemoveWatch(wid.clone()),
                        });
                        cx.notify();
                    }))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .child(
                                div()
                                    .text_size(px(14.5))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(t.error)
                                    .child("Remove"),
                            )
                            .child(div().text_size(px(12.0)).text_color(t.text_3).child(brand_notify)),
                    )
                    .child(icon(Icon::Close, 18.0, t.error)),
            )
        }
        ActiveSheet::LocalFile { path, start, end } => {
            let resp = app.state.local_file_resp.as_ref();
            let err_msg = app.state.local_file_data.as_ref().and_then(|v| v["error"].as_str());
            let display_path =
                resp.filter(|r| !r.path.is_empty()).map(|r| r.path.clone()).unwrap_or_else(|| path.clone());
            let display_name = resp
                .filter(|r| !r.name.is_empty())
                .map(|r| r.name.clone())
                .unwrap_or_else(|| display_path.rsplit(['/', '\\']).next().unwrap_or("File").to_string());
            let p_copy = display_path.clone();
            let p_dl = display_path.clone();
            let n_dl = display_name.clone();

            let header = div()
                .flex()
                .items_center()
                .justify_between()
                .gap(px(8.0))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .min_w_0()
                        .child(
                            div()
                                .text_size(px(17.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(t.text)
                                .truncate()
                                .child(display_name.clone()),
                        )
                        .child(
                            div()
                                .font(mono_font())
                                .text_size(px(12.0))
                                .text_color(t.text_3)
                                .truncate()
                                .child(display_path.clone()),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .flex_none()
                        .gap(px(8.0))
                        .child(tonal_pill("local-copy", "Copy path", t).h(px(36.0)).on_click(cx.listener(
                            move |app, _, _, cx| {
                                crate::app::chat_actions::write_clipboard_text(p_copy.clone(), cx);
                                app.show_snack("Copied path".into(), None, cx);
                            },
                        )))
                        .when(resp.is_some(), |el| {
                            el.child(tonal_pill("local-dl", "Download", t).h(px(36.0)).on_click(cx.listener(
                                move |app, _, _, cx| {
                                    app.download_local_file(p_dl.clone(), n_dl.clone(), cx);
                                },
                            )))
                        }),
                );

            let content_el = if let Some(info) = resp {
                if info.kind == "text" {
                    let scroll_handle = LOCAL_FILE_SCROLL.with(|h| h.borrow().clone());
                    let mut lines_box = crate::smooth_scroll::bind(
                        div()
                            .id("local-file-scroll")
                            .max_h(px(480.0))
                            .overflow_y_scroll()
                            .rounded(px(M3Shape::MD))
                            .bg(t.surface_lowest)
                            .py(px(8.0))
                            .flex()
                            .flex_col(),
                        crate::smooth_scroll::LOCAL_FILE,
                        &scroll_handle,
                    );
                    if info.lines.is_empty() {
                        lines_box = lines_box.child(
                            div()
                                .px(px(14.0))
                                .py(px(8.0))
                                .text_size(px(13.0))
                                .text_color(t.text_3)
                                .child("(Empty file)"),
                        );
                    } else {
                        for (idx, line) in info.lines.iter().enumerate() {
                            let ln = idx + 1;
                            let hl = *start > 0 && ln >= *start && ln <= (*end).max(*start);
                            lines_box = lines_box.child(
                                div()
                                    .px(px(12.0))
                                    .bg(if hl { t.primary.with_alpha(0.16) } else { gpui::transparent_black() })
                                    .font(mono_font())
                                    .text_size(px(12.0))
                                    .line_height(px(LOCAL_FILE_LINE_HEIGHT))
                                    .flex()
                                    .gap(px(12.0))
                                    .child(div().w(px(36.0)).flex_none().text_color(t.text_3).child(ln.to_string()))
                                    .child(
                                        div()
                                            .flex_1()
                                            .text_color(if hl { t.text } else { t.text_2 })
                                            .child(if line.is_empty() { " ".to_string() } else { line.clone() }),
                                    ),
                            );
                        }
                    }
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(8.0))
                        .child(lines_box)
                        .when(info.truncated, |el| {
                            el.child(
                                div()
                                    .text_size(px(12.0))
                                    .text_color(t.text_3)
                                    .child("Showing the first 512 KB. Use Download for the full file."),
                            )
                        })
                        .into_any_element()
                } else {
                    let dl_path = display_path.clone();
                    let dl_name = display_name.clone();
                    div()
                        .w_full()
                        .p(px(20.0))
                        .rounded(px(M3Shape::MD))
                        .bg(t.surface_lowest)
                        .flex()
                        .flex_col()
                        .items_center()
                        .gap(px(10.0))
                        .child(icon(Icon::FileDoc, 32.0, t.text_3))
                        .child(
                            div()
                                .text_size(px(14.0))
                                .text_color(t.text_2)
                                .child(format!("Binary file ({})", format_bytes(info.size))),
                        )
                        .child(filled_pill("local-bin-dl", "Download file", t).h(px(40.0)).on_click(cx.listener(
                            move |app, _, _, cx| {
                                app.download_local_file(dl_path.clone(), dl_name.clone(), cx);
                            },
                        )))
                        .into_any_element()
                }
            } else if let Some(err) = err_msg {
                div()
                    .w_full()
                    .p(px(14.0))
                    .rounded(px(M3Shape::MD))
                    .bg(t.error_container)
                    .text_size(px(13.0))
                    .text_color(t.on_error_container)
                    .child(err.to_string())
                    .into_any_element()
            } else {
                div()
                    .w_full()
                    .p(px(16.0))
                    .rounded(px(M3Shape::MD))
                    .bg(t.surface_lowest)
                    .font(mono_font())
                    .text_size(px(12.5))
                    .text_color(t.text_3)
                    .child("Loading file...")
                    .into_any_element()
            };

            div().flex().flex_col().gap(px(12.0)).child(header).child(content_el)
        }
        ActiveSheet::ArtifactModal { id, title, kind, size } => {
            let loaded = app.state.artifact_source.is_some();
            let src = app.state.artifact_source.clone().unwrap_or_else(|| "Loading artifact...".into());
            let src_copy = app.state.artifact_source.clone().unwrap_or_default();
            let art_id_dl = id.clone();
            let art_id_open = id.clone();
            let art_id_toggle = id.clone();
            let title_dl = title.clone();
            let title_open = title.clone();
            let kind_dl = kind.clone();
            let kind_open = kind.clone();
            let is_svg = kind.eq_ignore_ascii_case("svg");
            let show_source = artifact_source_visible(id, is_svg);
            let svg_preview = if is_svg && loaded { crate::components::charts::rasterize_svg(&src, 2.0) } else { None };

            let copy_btn = tonal_pill("art-copy", "Copy", t)
                .h(px(36.0))
                .when(!loaded, |el| el.opacity(0.45).cursor_default())
                .when(loaded, |el| {
                    el.on_click(cx.listener(move |app, _, _, cx| {
                        crate::app::chat_actions::write_clipboard_text(src_copy.clone(), cx);
                        app.show_snack("Copied source".into(), None, cx);
                    }))
                });

            let dl_btn = tonal_pill("art-dl", "Download", t)
                .h(px(36.0))
                .when(!loaded, |el| el.opacity(0.45).cursor_default())
                .when(loaded, |el| {
                    el.on_click(cx.listener(move |app, _, _, cx| {
                        app.download_artifact_to_exports(art_id_dl.clone(), title_dl.clone(), kind_dl.clone(), cx);
                    }))
                });

            let toggle_btn =
                text_btn("art-toggle-src", if show_source { "Hide source" } else { "Show source" }, false, t)
                    .h(px(36.0))
                    .when(!loaded, |el| el.opacity(0.45).cursor_default())
                    .when(loaded, |el| {
                        el.on_click(cx.listener(move |_, _, _, cx| {
                            toggle_artifact_source(&art_id_toggle);
                            cx.notify();
                        }))
                    });

            let browser_btn = filled_pill("art-browser", "Open in browser", t)
                .h(px(36.0))
                .when(!loaded, |el| el.opacity(0.45).cursor_default())
                .when(loaded, |el| {
                    el.on_click(cx.listener(move |app, _, _, cx| {
                        app.open_artifact_in_browser(art_id_open.clone(), title_open.clone(), kind_open.clone(), cx);
                    }))
                });

            let mut box_el = div().flex().flex_col().gap(px(12.0)).child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(8.0))
                    .child(
                        div()
                            .text_size(px(18.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(t.text)
                            .truncate()
                            .child(format!("{title} ({})", kind.to_uppercase())),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_none()
                            .gap(px(8.0))
                            .child(toggle_btn)
                            .child(copy_btn)
                            .child(dl_btn)
                            .child(browser_btn),
                    ),
            );

            if let Some((render_img, w, h)) = svg_preview {
                let scale = (660.0 / w.max(1.0)).min(360.0 / h.max(1.0)).min(1.0);
                box_el = box_el.child(
                    div()
                        .w_full()
                        .p(px(14.0))
                        .rounded(px(M3Shape::MD))
                        .bg(t.surface_lowest)
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(gpui::img(render_img).w(px(w * scale)).h(px(h * scale))),
                );
            } else if !is_svg && loaded {
                let size_lbl = if *size > 0 { format!(" ({})", format_bytes(*size)) } else { String::new() };
                box_el = box_el.child(
                    div()
                        .w_full()
                        .px(px(14.0))
                        .py(px(10.0))
                        .rounded(px(M3Shape::MD))
                        .bg(t.primary_container)
                        .text_size(px(13.0))
                        .text_color(t.on_primary_container)
                        .child(format!(
                            "Downloaded authenticated HTML artifact{size_lbl}. Click Open in browser to interact with it locally."
                        )),
                );
            }

            if !loaded || show_source {
                let art_handle = crate::smooth_scroll::handle_for(crate::smooth_scroll::ARTIFACT);
                box_el = box_el.child(crate::smooth_scroll::bind(
                    div()
                        .id("art-src-scroll")
                        .max_h(px(if is_svg { 220.0 } else { 420.0 }))
                        .overflow_y_scroll()
                        .p(px(14.0))
                        .rounded(px(M3Shape::MD))
                        .bg(t.surface_lowest)
                        .font(mono_font())
                        .text_size(px(12.0))
                        .line_height(px(18.0))
                        .text_color(t.text_2)
                        .child(src),
                    crate::smooth_scroll::ARTIFACT,
                    &art_handle,
                ));
            }

            box_el
        }
        _ => div().text_color(t.text).child("Details"),
    };

    modal_sheet(
        "sec-sheet-scrim",
        720.0,
        t,
        cx.listener(|app, _, _, cx| {
            app.close_secondary_sheet(cx);
        }),
        body.into_any_element(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn search_hit_title_falls_back_to_brand_for_chat_and_empty_names() {
        let chat_hit = SearchHit { where_in: "chat".into(), name: String::new(), ..Default::default() };
        assert_eq!(search_hit_title(&chat_hit, "seimei"), "seimei");

        let empty_hit = SearchHit { where_in: "worker".into(), name: "  ".into(), ..Default::default() };
        assert_eq!(search_hit_title(&empty_hit, "kuro"), "kuro");

        let worker_hit = SearchHit { where_in: "worker".into(), name: "shader-pass".into(), ..Default::default() };
        assert_eq!(search_hit_title(&worker_hit, "seimei"), "shader-pass");
    }

    #[test]
    fn search_snippet_highlights_preserve_user_prefix_and_match_ranges() {
        let parts = vec!["hello ".into(), "world".into(), " again".into()];
        let (txt, spans) = build_search_snippet_highlights(&parts, true, gpui::blue(), gpui::white());
        assert_eq!(txt, "You: hello world again");
        assert_eq!(spans.len(), 2);
        assert_eq!(&txt[spans[0].0.clone()], "You: ");
        assert_eq!(&txt[spans[1].0.clone()], "world");
    }

    #[test]
    fn ahead_text_and_gallery_icons_match_web() {
        assert_eq!(ahead_text(1000.0, 1000.0), "due");
        assert_eq!(ahead_text(1000.0 + 30.0, 1000.0), "in 1m");
        assert_eq!(ahead_text(1000.0 + 28.0 * 60.0, 1000.0), "in 28m");
        assert_eq!(ahead_text(1000.0 + 3.0 * 3600.0, 1000.0), "in 3h");
        assert_eq!(ahead_text(1000.0 + 2.0 * 86_400.0, 1000.0), "in 2d");

        assert_eq!(gallery_file_icon("audio", "a.bin"), Icon::FileAudio);
        assert_eq!(gallery_file_icon("", "clip.mp4"), Icon::FileVideo);
        assert_eq!(gallery_file_icon("", "backup.tar.gz"), Icon::FileArchive);
        assert_eq!(gallery_file_icon("", "notes.md"), Icon::FileDoc);
    }

    #[test]
    fn audit_helpers_extract_input_strip_mcp_and_map_actor() {
        assert_eq!(strip_mcp_prefix("mcp__seimei__summon"), "summon");
        assert_eq!(strip_mcp_prefix("Bash"), "Bash");
        assert_eq!(audit_actor_name(Some("seimei"), "kuro"), "kuro");
        assert_eq!(audit_actor_name(None, "kuro"), "kuro");
        assert_eq!(audit_actor_name(Some("worker-1"), "kuro"), "worker-1");

        assert_eq!(audit_what(&json!(r#"{"command":"ls -la\necho hi"}"#)), "ls -la");
        assert_eq!(audit_what(&json!({"file_path": "/tmp/a.rs"})), "/tmp/a.rs");
        assert_eq!(audit_what(&json!("{}")), "");
        assert_eq!(audit_what(&json!({})), "");
    }

    #[test]
    fn webhook_copy_actions_include_token_url_for_token_auth() {
        let token_hook = WatchHook { path: "/hooks/w1".into(), secret: "sec123".into(), auth: "token".into() };
        let rows = webhook_copy_actions("https://host.example/sub/", &token_hook, "w1");
        assert_eq!(rows.len(), 3);
        assert_eq!(rows[0].0, "Copy URL");
        assert_eq!(rows[0].2, "https://host.example/sub/hooks/w1");
        assert_eq!(rows[1].0, "Copy secret");
        assert_eq!(rows[1].2, "sec123");
        assert_eq!(rows[2].0, "Copy URL with token");
        assert_eq!(rows[2].2, "https://host.example/sub/hooks/w1?token=sec123");

        let hmac_hook = WatchHook { path: "/hooks/w2".into(), secret: "hmac99".into(), auth: "hmac".into() };
        let rows2 = webhook_copy_actions("https://host.example", &hmac_hook, "w2");
        assert_eq!(rows2.len(), 2);
        assert_eq!(rows2[0].2, "https://host.example/hooks/w2");
        assert_eq!(rows2[1].2, "hmac99");
    }

    #[test]
    fn pair_countdown_formats_mm_ss_and_expires() {
        assert_eq!(format_pair_countdown(1000.0 + 185.0, 1000.0).as_deref(), Some("Single-use, expires in 3:05"));
        assert_eq!(format_pair_countdown(1000.0 + 5.0, 1000.0).as_deref(), Some("Single-use, expires in 0:05"));
        assert_eq!(format_pair_countdown(1000.0, 1000.0), None);
        assert_eq!(format_pair_countdown(990.0, 1000.0), None);
    }
}
