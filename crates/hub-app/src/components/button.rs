//! Coloured action buttons.

use gpui_kit::{
    App, ElementId, FontWeight, Styled as _,
    assets::IconName,
    component::{
        Disableable as _, Sizable as _,
        button::{Button, ButtonRounded, ButtonVariants as _},
    },
    px,
};

pub use crate::theme::ButtonKind;
use crate::{i18n::t, theme::HubThemeExt as _};

/// A button in the theme's colours for `kind`; add `.label`, `.icon`, `.on_click`.
// colours: the info, success, secondary and danger tokens set by the theme
pub fn hub_button(id: impl Into<ElementId>, kind: ButtonKind, cx: &App) -> Button {
    let bold = cx.hub_theme().button_bold();
    let button = Button::new(id);
    let button = match kind {
        ButtonKind::Blue => button.info(),
        ButtonKind::Green => button.success(),
        ButtonKind::Gray => button.secondary(),
        ButtonKind::Red => button.danger(),
    };
    button
        .small()
        .h(px(28.))
        // icon-only buttons too
        .min_w(px(40.))
        .rounded(ButtonRounded::Size(px(8.)))
        .text_sm()
        .px_3()
        .font_weight(if bold { FontWeight::BOLD } else { FontWeight::MEDIUM })
}

/// [`hub_button`] with an icon and a translated label.
pub fn icon_button(id: impl Into<ElementId>, kind: ButtonKind, icon: IconName, label_key: &str, cx: &App) -> Button {
    hub_button(id, kind, cx).icon(icon).label(t(label_key))
}

/// Cancel button that says so until the work stops.
pub fn cancel_button(id: impl Into<ElementId>, cancelling: bool, cx: &App) -> Button {
    let label = if cancelling { "jobs.cancelling" } else { "common.cancel" };
    icon_button(id, ButtonKind::Gray, IconName::Close, label, cx)
        .loading(cancelling)
        .disabled(cancelling)
}
