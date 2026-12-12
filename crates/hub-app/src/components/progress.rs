//! Progress bar.

use gpui_kit::{
    AnyElement, App, ElementId, InteractiveElement as _, IntoElement as _, ParentElement as _, Styled as _,
    component::progress::Progress, div, px, relative,
};

use crate::theme::HubThemeExt as _;

/// The bar's percentage (clamped), or `None` for an unknown amount or NaN.
pub fn progress_percent(value: Option<f32>, max: f32) -> Option<f32> {
    let value = value.filter(|v| !v.is_nan())?;
    if max <= 0. {
        return Some(0.);
    }
    Some(value.clamp(0., max) / max * 100.)
}

/// A full-width 8px bar; `value` of `max`, `None` sliding back and forth.
pub fn progress_bar(id: impl Into<ElementId>, value: Option<f32>, max: f32, cx: &App) -> AnyElement {
    let (track, meter) = cx.hub_theme().progress_colors();
    match progress_percent(value, max) {
        Some(percent) => div()
            .id(id)
            .w_full()
            .h(px(8.))
            .rounded(px(4.))
            .bg(track)
            .child(div().h_full().w(relative(percent / 100.)).rounded(px(4.)).bg(meter))
            .into_any_element(),
        None => Progress::new(id).color(meter).loading(true).into_any_element(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn values_clamp_and_unknown_stays_unknown() {
        assert_eq!(progress_percent(None, 100.), None);
        assert_eq!(progress_percent(Some(f32::NAN), 100.), None);
        assert_eq!(progress_percent(Some(150.), 100.), Some(100.));
        assert_eq!(progress_percent(Some(-3.), 100.), Some(0.));
        assert_eq!(progress_percent(Some(5.), 10.), Some(50.));
    }
}
