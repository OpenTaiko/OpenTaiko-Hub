//! Progress bar.

use gpui_kit::{
    AnyElement, App, ElementId, InteractiveElement as _, IntoElement as _, ParentElement as _, Styled as _,
    component::progress::Progress, div, px, relative,
};

use crate::theme::HubThemeExt as _;

/// A full-width 8px bar; `None` percent slides back and forth.
pub fn progress_bar(id: impl Into<ElementId>, percent: Option<f32>, cx: &App) -> AnyElement {
    let (track, meter) = cx.hub_theme().progress_colors();
    let Some(percent) = percent else {
        return Progress::new(id).color(meter).loading(true).into_any_element();
    };
    div()
        .id(id)
        .w_full()
        .h(px(8.))
        .rounded(px(4.))
        .bg(track)
        .child(
            div()
                .h_full()
                .w(relative(percent.clamp(0., 100.) / 100.))
                .rounded(px(4.))
                .bg(meter),
        )
        .into_any_element()
}
