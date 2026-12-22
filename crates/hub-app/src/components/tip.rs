//! Plain text tooltip.

use gpui_kit::{AnyView, App, SharedString, Window, component::tooltip::Tooltip};

/// Tooltip builder for `.tooltip(..)`.
pub fn tip(text: impl Into<SharedString>) -> impl Fn(&mut Window, &mut App) -> AnyView {
    let text = text.into();
    move |window, cx| Tooltip::new(text.clone()).build(window, cx)
}
