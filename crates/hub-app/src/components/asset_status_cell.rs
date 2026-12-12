//! Status cell of an asset row.

use gpui_kit::{
    AnyElement, App, ClickEvent, ElementId, InteractiveElement as _, IntoElement as _, ParentElement as _,
    SharedString, Styled as _, TestSupportExt as _, Window, assets::IconName, component::v_flex, div,
};
use hub_core::services::assets::{AssetState, RowButton, RowStatus};

use crate::{
    components::{ButtonKind, hub_button, progress_bar},
    i18n::t,
};

/// Element id `asset-{part}-{key}`.
fn part_id(part: &str, key: &str) -> ElementId {
    SharedString::from(format!("asset-{part}-{key}")).into()
}

/// Label, colour and icon of a row button.
fn button_look(button: RowButton) -> (&'static str, ButtonKind, IconName) {
    match button {
        RowButton::Download => ("asset_cell.button.download", ButtonKind::Green, IconName::Download),
        RowButton::Update => ("asset_cell.button.update", ButtonKind::Green, IconName::RefreshCw),
        RowButton::Redownload => ("asset_cell.button.redownload", ButtonKind::Gray, IconName::Download),
    }
}

/// Id part of a row button: `download`, `update` or `redownload`.
pub fn button_part(button: RowButton) -> &'static str {
    match button {
        RowButton::Download => "download",
        RowButton::Update => "update",
        RowButton::Redownload => "redownload",
    }
}

/// Installed version (or scanning / not downloaded), then the button or the install's
/// progress (percent). `key` makes the element ids unique per row.
pub fn asset_status_cell(
    key: &str,
    status: &RowStatus,
    progress: Option<f64>,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    cx: &App,
) -> AnyElement {
    let text = match (&status.state, &status.local_version) {
        (AssetState::Scanning, _) => t("asset_cell.scanning"),
        (_, Some(version)) => SharedString::from(version.clone()),
        (_, None) => t("asset_cell.not_downloaded"),
    };
    let cell = v_flex()
        .gap_2()
        .items_start()
        .child(div().id(part_id("state", key)).child(text).test_support());
    if status.state == AssetState::Scanning {
        return cell.into_any_element();
    }
    match (progress, status.button) {
        (Some(percent), _) => cell
            .child(progress_bar(part_id("progress", key), Some(percent as f32), 100., cx))
            .into_any_element(),
        (None, Some(button)) => {
            let (label, kind, icon) = button_look(button);
            cell.child(
                hub_button(part_id(button_part(button), key), kind, cx)
                    .icon(icon)
                    .label(t(label))
                    .on_click(on_click),
            )
            .into_any_element()
        }
        (None, None) => cell.into_any_element(),
    }
}
