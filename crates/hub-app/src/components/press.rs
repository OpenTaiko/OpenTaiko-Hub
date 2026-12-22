//! Clickable elements that are not buttons.

use gpui_kit::{
    App, BoxShadow, ClickEvent, Div, Role, Stateful, StatefulInteractiveElement as _, Window, point, prelude::*, px,
};

use crate::theme::HubThemeExt as _;

/// Click, Enter and Space; in the Tab order, outlined while focused by keyboard.
pub fn pressable(
    element: Stateful<Div>,
    on_press: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    cx: &App,
) -> Stateful<Div> {
    // a shadow takes no room
    let ring = BoxShadow {
        // the text colour also shows on primary fills
        color: cx.hub_theme().text(),
        offset: point(px(0.), px(0.)),
        blur_radius: px(0.),
        spread_radius: px(2.),
        inset: true,
    };
    element
        .role(Role::Button)
        .cursor_pointer()
        .tab_index(0)
        .focus_visible(move |style| style.shadow(vec![ring]))
        .on_click(on_press)
}
