//! Card container (`.card`) and section headings (h1, h2, h3).

use gpui_kit::{App, BoxShadow, Div, FontWeight, SharedString, Styled as _, div, point, prelude::*, px};

use crate::theme::HubThemeExt as _;

/// A card: surface background, container radius and a faint inset ring.
pub fn card(cx: &App) -> Div {
    let hub = cx.hub_theme();
    div()
        .bg(hub.card_bg())
        .rounded(hub.radius_container())
        .shadow(vec![BoxShadow {
            color: hub.card_ring(),
            offset: point(px(0.), px(0.)),
            blur_radius: px(0.),
            spread_radius: px(1.),
            inset: true,
        }])
}

/// A horizontal rule (`hr`).
pub fn divider(cx: &App) -> Div {
    div().w_full().h(px(1.)).bg(cx.hub_theme().divider())
}

fn heading(text: SharedString, size: f32, line: f32, cx: &App) -> Div {
    let hub = cx.hub_theme();
    div()
        .text_size(px(size))
        .line_height(px(line))
        .mb_2()
        .font_family(hub.font_heading())
        .font_weight(if hub.heading_bold() {
            FontWeight::BOLD
        } else {
            FontWeight::NORMAL
        })
        .when(hub.heading_italic(), |this| this.italic())
        .child(text)
}

/// Page title: 24px.
pub fn h1(text: impl Into<SharedString>, cx: &App) -> Div {
    heading(text.into(), 24., 32., cx)
}

/// Section title: 20px.
pub fn h2(text: impl Into<SharedString>, cx: &App) -> Div {
    heading(text.into(), 20., 28., cx)
}

/// Sub-section title: 18px.
pub fn h3(text: impl Into<SharedString>, cx: &App) -> Div {
    heading(text.into(), 18., 28., cx)
}
