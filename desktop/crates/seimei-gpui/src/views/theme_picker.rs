//! Theme picker modal sheet matching web/themepick.js and theme-picker-desktop-dark.png.

use gpui::{
    Context, Div, ElementId, FocusHandle, FontWeight, InteractiveElement, IntoElement, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, Window, div, px,
};

use crate::app::SeimeiApp;
use crate::assets::{Icon, icon};
use crate::components::widgets::{
    ModalSheetOptions, focus_ring_style, modal_sheet_with_options, segmented_button, tooltip_view,
};
use crate::motion::{effects_fast, is_reduced_motion, spatial_fast};
use crate::theme::{
    AlphaExt, CATPPUCCIN_ACCENTS, CURATED_MATERIAL_SEEDS, M3Shape, M3Type, SeimeiTheme, ThemeConfig, available_presets,
    catppuccin_accent_swatch, has_active_phone_seed, hsla_from_rgb, mono_font, normalize_hex_seed, parse_hex,
    preset_title_and_subtitle, state_layer_hover, state_layer_press,
};

/// Renders the theme picker sheet with optional FocusHandle keyboard trapping and responsive grid layout.
pub fn render_theme_picker_focused(
    app: &SeimeiApp,
    focus_handle: Option<&FocusHandle>,
    window: &Window,
    cx: &mut Context<SeimeiApp>,
) -> Div {
    let t = &app.theme;
    let is_dark = t.is_dark;
    let server_theme = app.state.server_theme.as_ref();
    let phone_seed = app.state.phone_seed.as_ref();
    let custom_json = server_theme.and_then(|s| s.custom.as_ref());
    let resolved = ThemeConfig::from_app(&app.prefs, server_theme, phone_seed, window.appearance());
    let mode = resolved.mode.as_str();
    let active_preset = resolved.preset.as_str();
    let active_accent = resolved.accent.as_deref();
    let active_seed = resolved.seed.clone();
    let viewport = window.viewport_size();
    let vw: f32 = viewport.width.into();

    let mode_seg = div()
        .w_full()
        .flex()
        .gap(px(2.0))
        .child(
            segmented_button("tm-sys", "System", 0, 3, mode == "system", t.surface_low, t)
                .on_click(cx.listener(|app, _, window, cx| app.set_theme_mode("system".into(), window, cx))),
        )
        .child(
            segmented_button("tm-light", "Light", 1, 3, mode == "light", t.surface_low, t)
                .on_click(cx.listener(|app, _, window, cx| app.set_theme_mode("light".into(), window, cx))),
        )
        .child(
            segmented_button("tm-dark", "Dark", 2, 3, mode == "dark", t.surface_low, t)
                .on_click(cx.listener(|app, _, window, cx| app.set_theme_mode("dark".into(), window, cx))),
        );

    let presets = available_presets(server_theme);
    let grid_cols = if vw >= 720.0 { 3 } else { 2 };
    let mut tiles = div().w_full().grid().grid_cols(grid_cols).gap(px(12.0));
    let tile_hover = state_layer_hover(t.text, t.container_high);
    let tile_press = state_layer_press(t.text, t.container_high);

    let reduced = is_reduced_motion();
    for preset in presets {
        let selected = active_preset == preset;
        let preview = SeimeiTheme::resolve(preset, is_dark, active_accent, Some(&active_seed), custom_json);
        let (title, subtitle) = preset_title_and_subtitle(preset, is_dark, server_theme, phone_seed);
        let p_id = preset.to_string();
        let mut tile = div()
            .id(ElementId::Name(SharedString::from(format!("tp-tile-{preset}"))))
            .relative()
            .min_w(px(144.0))
            .p(px(6.0))
            .rounded(px(M3Shape::XL))
            .bg(t.container_high)
            .border_2()
            .border_color(if selected { t.primary } else { t.primary.with_alpha(0.0) })
            .flex()
            .flex_col()
            .gap(px(8.0))
            .cursor_pointer()
            .focus_visible(|s| focus_ring_style(s, t))
            .hover(move |s| s.bg(tile_hover))
            .active(move |s| {
                let s = s.bg(tile_press);
                if reduced { s } else { s.rounded(px(M3Shape::LG)) }
            })
            .on_click(cx.listener(move |app, _, window, cx| app.set_theme_preset(p_id.clone(), window, cx)))
            .child(mini_chat_preview(&preview))
            .child(
                div()
                    .px(px(6.0))
                    .pb(px(4.0))
                    .flex()
                    .flex_col()
                    .child(M3Type::LABEL_LG.apply(div().text_color(t.text)).font_weight(FontWeight::BOLD).child(title))
                    .child(M3Type::BODY_SM.apply(div().text_color(t.text_3)).child(subtitle)),
            );
        if selected {
            tile = tile.child(
                div()
                    .absolute()
                    .top(px(12.0))
                    .left(px(12.0))
                    .size(px(22.0))
                    .rounded_full()
                    .bg(t.primary)
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(icon(Icon::Check, 13.0, t.on_primary)),
            );
        }
        if !reduced {
            tile = tile.transitions(|tr| tr.bg(effects_fast()).border_color(effects_fast()).rounded(spatial_fast()));
        }
        tiles = tiles.child(tile);
    }

    let mut content = div()
        .w_full()
        .flex()
        .flex_col()
        .gap(px(16.0))
        .child(M3Type::TITLE_LG.apply(div().text_color(t.text)).child("Theme"))
        .child(mode_seg)
        .child(tiles);

    // Catppuccin 14-accent swatch row (48x48, gap 0 matching web/style.css:1600-1601).
    if active_preset == "catppuccin" {
        let cur_accent = active_accent.unwrap_or("mauve");
        let hover = state_layer_hover(t.text, gpui::transparent_black());
        let press = state_layer_press(t.text, gpui::transparent_black());
        let mut dots = div().flex().flex_wrap().gap(px(0.0));
        for accent in CATPPUCCIN_ACCENTS {
            let swatch = catppuccin_accent_swatch(accent, is_dark);
            let on = cur_accent == accent;
            let acc_str = accent.to_string();
            let mut dot = div()
                .id(ElementId::Name(SharedString::from(format!("acc-{accent}"))))
                .size(px(48.0))
                .p(px(5.0))
                .rounded_full()
                .bg(t.text.with_alpha(0.0))
                .border_2()
                .border_color(if on { t.text } else { t.text.with_alpha(0.0) })
                .cursor_pointer()
                .focus_visible(|s| focus_ring_style(s, t))
                .hover(move |s| s.bg(hover))
                .active(move |s| s.bg(press))
                .tooltip(tooltip_view(accent, t))
                .on_click(cx.listener(move |app, _, window, cx| {
                    app.set_catppuccin_accent(acc_str.clone(), window, cx);
                }))
                .child(div().size_full().rounded_full().bg(swatch));
            if !reduced {
                dot = dot.transitions(|tr| tr.bg(effects_fast()).border_color(effects_fast()));
            }
            dots = dots.child(dot);
        }
        content = content.child(
            div()
                .flex()
                .flex_col()
                .gap(px(8.0))
                .child(M3Type::LABEL_LG.apply(div().text_color(t.text_2)).child("Accent"))
                .child(dots),
        );
    } else if active_preset == "material-you" && !has_active_phone_seed(phone_seed) {
        let typed = app.seed_input.read(cx).value().trim().to_string();
        let preview_hex = normalize_hex_seed(&typed).unwrap_or_else(|| active_seed.clone());
        let invalid = !typed.is_empty() && normalize_hex_seed(&typed).is_none();
        let preview_color = hsla_from_rgb(parse_hex(&preview_hex));

        let mut presets_row = div().flex().flex_wrap().items_center().gap(px(4.0));
        for hex in CURATED_MATERIAL_SEEDS {
            let swatch = hsla_from_rgb(parse_hex(hex));
            let on = active_seed.eq_ignore_ascii_case(hex);
            let hex_s = hex.to_string();
            presets_row = presets_row.child(
                div()
                    .id(ElementId::Name(SharedString::from(format!("seed-preset-{hex}"))))
                    .size(px(36.0))
                    .p(px(4.0))
                    .rounded_full()
                    .border_2()
                    .border_color(if on { t.text } else { gpui::transparent_black() })
                    .cursor_pointer()
                    .focus_visible(|s| focus_ring_style(s, t))
                    .tooltip(tooltip_view(hex, t))
                    .on_click(cx.listener(move |app, _, window, cx| {
                        let s = hex_s.clone();
                        app.seed_input.update(cx, |i, cx| i.set_value(s.clone(), cx));
                        app.set_material_seed(s, window, cx);
                    }))
                    .child(div().size_full().rounded_full().bg(swatch)),
            );
        }

        let mut seed_controls = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(12.0))
            .child(M3Type::LABEL_LG.apply(div().text_color(t.text_2)).child("Seed color"))
            .child(
                // 48x48 circular color preview swatch matching `.tdot.tseed-dot.on`.
                div()
                    .size(px(48.0))
                    .p(px(5.0))
                    .rounded_full()
                    .border_2()
                    .border_color(t.text)
                    .child(div().size_full().rounded_full().bg(preview_color)),
            )
            .child(
                div()
                    .w(px(136.0))
                    .px(px(12.0))
                    .py(px(8.0))
                    .rounded(px(M3Shape::MD))
                    .bg(t.surface_low)
                    .border_1()
                    .border_color(if invalid { t.error } else { t.outline_variant })
                    .child(app.seed_input.clone()),
            )
            .child(presets_row);

        if invalid {
            seed_controls =
                seed_controls.child(M3Type::BODY_SM.apply(div().text_color(t.error)).child("Enter #rrggbb hex"));
        }
        content = content.child(seed_controls);
    }

    let weak = cx.entity().downgrade();
    modal_sheet_with_options(
        ModalSheetOptions {
            scrim_id: "theme-sheet-scrim".into(),
            body_scroll_id: "theme-sheet-body-scroll".into(),
            max_width: 860.0,
            viewport: Some(viewport),
            focus_handle,
            scroll_handle: None,
        },
        t,
        move |_, cx| {
            let _ = weak.update(cx, |app, cx| {
                app.state.sheet = None;
                cx.notify();
            });
        },
        content.into_any_element(),
    )
}

fn mini_chat_preview(p: &SeimeiTheme) -> Div {
    div()
        .w_full()
        .min_h(px(150.0))
        .pt(px(12.0))
        .px(px(10.0))
        .pb(px(10.0))
        .rounded(px(22.0))
        .bg(p.surface)
        .flex()
        .flex_col()
        .gap(px(7.0))
        .child(
            div()
                .self_end()
                .px(px(10.0))
                .py(px(5.0))
                .rounded_tl(px(12.0))
                .rounded_tr(px(12.0))
                .rounded_bl(px(12.0))
                .rounded_br(px(3.0))
                .bg(p.primary_container)
                .text_color(p.on_primary_container)
                .text_size(px(11.0))
                .child("ship it"),
        )
        .child(
            div()
                .flex()
                .flex_col()
                .text_size(px(11.0))
                .line_height(px(15.0))
                .text_color(p.text)
                .child(
                    div()
                        .flex()
                        .child("Deployed ")
                        .child(div().font(mono_font()).text_color(p.primary).child("0ea1eca"))
                        .child("."),
                )
                .child("Tests pass."),
        )
        .child(
            div()
                .mt_auto()
                .p(px(8.0))
                .rounded(px(11.0))
                .bg(p.container_high)
                .flex()
                .flex_col()
                .gap(px(7.0))
                .child(
                    div()
                        .flex()
                        .text_size(px(11.0))
                        .text_color(p.text)
                        .child("Run ")
                        .child(div().font(mono_font()).text_size(px(10.5)).text_color(p.text_2).child("deploy.sh"))
                        .child("?"),
                )
                .child(
                    div()
                        .flex()
                        .gap(px(6.0))
                        .child(
                            div()
                                .px(px(10.0))
                                .py(px(3.0))
                                .rounded_full()
                                .bg(p.tonal)
                                .text_color(p.on_tonal)
                                .text_size(px(11.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .child("Deny"),
                        )
                        .child(
                            div()
                                .px(px(10.0))
                                .py(px(3.0))
                                .rounded_full()
                                .bg(p.primary)
                                .text_color(p.on_primary)
                                .text_size(px(11.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .child("Allow"),
                        ),
                ),
        )
}
