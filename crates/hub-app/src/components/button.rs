//! Coloured action buttons (`button-main` with `button-blue` ...).

use gpui_kit::{
    App, ElementId, FontWeight, Styled as _,
    component::{
        Sizable as _,
        button::{Button, ButtonRounded, ButtonVariants as _},
    },
    px,
};

pub use crate::theme::ButtonKind;
use crate::theme::HubThemeExt as _;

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
    let button = button.small().rounded(ButtonRounded::Size(px(8.))).text_sm().px_3();
    button.font_weight(if bold { FontWeight::BOLD } else { FontWeight::MEDIUM })
}
