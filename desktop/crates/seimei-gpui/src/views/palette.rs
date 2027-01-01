//! Global command palette overlay with fuzzy harness filter and destination shortcuts.

use gpui::prelude::*;
use gpui::{Context, Div, ElementId, SharedString, div, px};

use crate::app::SeimeiApp;
use crate::components::harness_picker::palette_items;
use crate::components::widgets::StyledExt;
use crate::theme::{AlphaExt, M3Shape, M3Type, state_layer_hover};

pub fn render_command_palette(app: &SeimeiApp, is_rail: bool, cx: &mut Context<SeimeiApp>) -> Div {
    let t = &app.theme;
    let query = app.palette_input.read(cx).value().to_string();
    let items = palette_items(&app.state, &query);
    let active = if items.is_empty() { 0 } else { app.state.palette_active.min(items.len() - 1) };

    let mut card = div()
        .relative()
        .w_full()
        .max_w(px(520.0))
        .p(px(12.0))
        .rounded(px(M3Shape::XL))
        .bg(t.container)
        .shadow_lg()
        .flex()
        .flex_col()
        .gap(px(10.0))
        .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .child(
            div()
                .w_full()
                .min_h(px(48.0))
                .px(px(14.0))
                .rounded(px(M3Shape::LG))
                .bg(t.container_high)
                .row(8.0)
                .child(crate::assets::icon(crate::assets::Icon::Search, 18.0, t.text_3))
                .child(div().flex_1().min_w_0().child(app.palette_input.clone())),
        );

    let mut list =
        div().id("palette-list").w_full().max_h(px(360.0)).overflow_y_scroll().flex().flex_col().gap(px(2.0));
    if items.is_empty() {
        list = list.child(
            div()
                .w_full()
                .py(px(24.0))
                .flex_center()
                .text_size(px(14.0))
                .text_color(t.text_3)
                .child("No matching commands"),
        );
    } else {
        for (idx, item) in items.iter().enumerate() {
            let selected = idx == active;
            let bg = if selected { t.primary_container } else { t.container };
            let fg = if selected { t.on_primary_container } else { t.text };
            let sub_fg = if selected { t.on_primary_container } else { t.text_3 };
            let hover = state_layer_hover(fg, bg);
            let item_c = item.clone();
            list = list.child(
                div()
                    .id(ElementId::Name(SharedString::from(format!("palette-row-{idx}"))))
                    .w_full()
                    .min_h(px(48.0))
                    .px(px(12.0))
                    .py(px(6.0))
                    .rounded(px(M3Shape::MD))
                    .bg(bg)
                    .flex()
                    .flex_col()
                    .justify_center()
                    .cursor_pointer()
                    .hover(move |s| s.bg(hover))
                    .on_click(cx.listener(move |app, _, _, cx| {
                        app.activate_palette_item(item_c.clone(), cx);
                    }))
                    .child(
                        M3Type::LABEL_LG
                            .apply(div().text_color(fg).font_weight(gpui::FontWeight::MEDIUM))
                            .child(item.label.clone()),
                    )
                    .child(M3Type::LABEL_SM.apply(div().text_color(sub_fg)).child(item.sub.clone())),
            );
        }
    }
    card = card.child(list);

    let left = if is_rail { 280.0 } else { 0.0 };
    div()
        .absolute()
        .inset_0()
        .occlude()
        .child(
            div()
                .id("palette-scrim")
                .absolute()
                .inset_0()
                .bg(gpui::black().with_alpha(0.35))
                .on_click(cx.listener(|app, _, _, cx| app.close_command_palette(cx))),
        )
        .child(
            div()
                .absolute()
                .top_0()
                .bottom_0()
                .right_0()
                .left(px(left))
                .pt(px(88.0))
                .px(px(16.0))
                .flex()
                .justify_center()
                .items_start()
                .child(card),
        )
}
