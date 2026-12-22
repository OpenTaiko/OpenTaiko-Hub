//! Table look: a card with a header strip and striped rows.

use gpui_kit::{App, Div, FontWeight, Styled as _, component::h_flex, prelude::*, px};

use super::card;
use crate::theme::HubThemeExt as _;

/// The card around a table; clips its rows to the round corners.
pub fn table_card(cx: &App) -> Div {
    card(cx).flex().flex_col().w_full().overflow_hidden()
}

/// Column titles; cells are its children.
pub fn table_header(cx: &App) -> Div {
    let hub = cx.hub_theme();
    h_flex()
        .w_full()
        .flex_none()
        .bg(hub.input_bg())
        .border_b_1()
        .border_color(hub.row_line())
        .text_size(px(16.))
        .font_weight(FontWeight::BOLD)
}

/// Row `ix`, striped and tinted under the pointer; cells are its children.
pub fn table_row(ix: usize, cx: &App) -> Div {
    let hub = cx.hub_theme();
    let hover = hub.row_line();
    h_flex()
        .w_full()
        .border_b_1()
        .border_color(hub.row_line())
        .text_sm()
        .when(ix % 2 == 1, |row| row.bg(hub.row_stripe()))
        .hover(move |row| row.bg(hover))
}
