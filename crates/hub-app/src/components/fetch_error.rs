//! Failed download of a list or text.

use gpui_kit::{
    App, ClickEvent, Div, ElementId, FontWeight, ParentElement as _, Styled as _, Window,
    assets::IconName,
    component::{Icon, h_flex},
    div,
};

use crate::{
    components::{ButtonKind, icon_button},
    i18n::t,
    theme::RED_500,
};

/// Says that a fetch failed, with a retry button.
pub fn fetch_error(
    retry_id: impl Into<ElementId>,
    on_retry: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    cx: &App,
) -> Div {
    h_flex()
        .w_full()
        .flex_wrap()
        .items_center()
        .gap_3()
        .child(Icon::new(IconName::TriangleAlert).text_color(crate::theme::rgb(RED_500)))
        .child(
            div()
                .flex_1()
                .font_weight(FontWeight::BOLD)
                .child(t("common.fetch_error")),
        )
        .child(icon_button(retry_id, ButtonKind::Blue, IconName::RotateCw, "common.retry", cx).on_click(on_retry))
}
