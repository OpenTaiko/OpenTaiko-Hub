//! Version chip of an asset.

use gpui_kit::{
    App, ElementId, InteractiveElement as _, IntoElement, ParentElement as _, SharedString,
    StatefulInteractiveElement as _, component::h_flex, prelude::FluentBuilder as _,
};
use hub_core::services::assets::VersionChip;

use crate::{
    components::{badge::badge_in, tip},
    i18n::t,
    theme::{HubThemeExt as _, rgb},
};

/// A small badge with the version, coloured and explained by how it fits the game.
pub fn version_chip(
    id: impl Into<ElementId>,
    version: impl Into<SharedString>,
    chip: VersionChip,
    cx: &App,
) -> impl IntoElement {
    // tailwind green/yellow/red 100 and 800
    let colors = match chip {
        VersionChip::Fits => (rgb(0xDCFCE7), rgb(0x016630)),
        VersionChip::UpdateGame => (rgb(0xFEF9C2), rgb(0x894B00)),
        VersionChip::Incompatible => (rgb(0xFFE2E2), rgb(0x9F0712)),
        VersionChip::Plain => cx.hub_theme().tonal(),
    };
    let badge = badge_in(version, colors)
        .id(id)
        .when_some(chip.tooltip_key(), |this, key| this.tooltip(tip(t(key))));
    // a flex row: a block would stretch the badge
    h_flex().child(badge)
}
