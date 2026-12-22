//! Small labels.

use gpui_kit::{App, Div, FontWeight, Hsla, SharedString, Styled as _, div, prelude::*, px};

use crate::theme::{HubThemeExt as _, Palette};

/// Colour preset of a badge.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BadgeTone {
    Primary,
    Success,
    Warning,
    Tonal,
}

pub fn badge(text: impl Into<SharedString>, tone: BadgeTone, cx: &App) -> Div {
    let hub = cx.hub_theme();
    let filled = |palette| (hub.shade(palette, 500), hub.contrast_on(palette, 500));
    badge_in(
        text,
        match tone {
            BadgeTone::Primary => filled(Palette::Primary),
            BadgeTone::Success => filled(Palette::Success),
            BadgeTone::Warning => filled(Palette::Warning),
            BadgeTone::Tonal => hub.tonal(),
        },
    )
}

/// A badge in these background and text colours.
pub fn badge_in(text: impl Into<SharedString>, (bg, fg): (Hsla, Hsla)) -> Div {
    div()
        .flex_none()
        .px_2()
        .py_1()
        .rounded_full()
        .bg(bg)
        .text_color(fg)
        .text_xs()
        .line_height(px(16.))
        .font_weight(FontWeight::SEMIBOLD)
        .whitespace_nowrap()
        .child(text.into())
}
