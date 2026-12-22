//! Status cell of an asset row.

use gpui_kit::{
    AnyElement, App, ClickEvent, ElementId, InteractiveElement as _, IntoElement as _, ParentElement as _,
    SharedString, Styled as _, TestSupportExt as _, Window, assets::IconName, component::v_flex, div,
};
use hub_core::services::assets::{AssetState, RowButton, RowStatus};

use crate::{
    components::{ButtonKind, icon_button, progress_bar},
    i18n::t,
};

/// Element id `asset-{part}-{key}`.
pub fn part_id(part: &str, key: &str) -> ElementId {
    SharedString::from(format!("asset-{part}-{key}")).into()
}

/// Installed version, then the row's button or its install percent; `key` is unique per row.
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
            .child(progress_bar(part_id("progress", key), Some(percent as f32), cx))
            .into_any_element(),
        (None, Some(button)) => {
            let (part, kind, icon, label) = match button {
                RowButton::Download => (
                    "download",
                    ButtonKind::Green,
                    IconName::Download,
                    "asset_cell.button.download",
                ),
                RowButton::Update => (
                    "update",
                    ButtonKind::Green,
                    IconName::RefreshCw,
                    "asset_cell.button.update",
                ),
                RowButton::Redownload => (
                    "redownload",
                    ButtonKind::Gray,
                    IconName::Download,
                    "asset_cell.button.redownload",
                ),
            };
            cell.child(icon_button(part_id(part, key), kind, icon, label, cx).on_click(on_click))
                .into_any_element()
        }
        (None, None) => cell.into_any_element(),
    }
}
