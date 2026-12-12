//! Small labels (`.badge` with a Skeleton preset).

use gpui_kit::{App, Div, SharedString, Styled as _, div, prelude::*, px};

use crate::theme::{HubThemeExt as _, Palette};

/// Colour preset of a badge.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BadgeTone {
    /// `preset-filled-primary-500`
    Primary,
    /// `preset-filled-success-500`
    Success,
    /// `preset-filled-warning-500`
    Warning,
    /// `preset-tonal`
    Tonal,
}

/// A rounded label in the theme's colours.
pub fn badge(text: impl Into<SharedString>, tone: BadgeTone, cx: &App) -> Div {
    let hub = cx.hub_theme();
    let (bg, fg) = match tone {
        BadgeTone::Primary => (hub.shade(Palette::Primary, 500), hub.contrast_on(Palette::Primary, 500)),
        BadgeTone::Success => (hub.shade(Palette::Success, 500), hub.contrast_on(Palette::Success, 500)),
        BadgeTone::Warning => (hub.shade(Palette::Warning, 500), hub.contrast_on(Palette::Warning, 500)),
        BadgeTone::Tonal => hub.tonal(),
    };
    div()
        .flex_none()
        .px_2()
        .py(px(2.))
        .rounded(hub.radius_base())
        .bg(bg)
        .text_color(fg)
        .text_xs()
        .whitespace_nowrap()
        .child(text.into())
}
