//! Version chip of an asset.

use gpui_kit::{
    App, ElementId, FontWeight, InteractiveElement as _, IntoElement, ParentElement as _, SharedString,
    StatefulInteractiveElement as _, Styled as _, component::tooltip::Tooltip, div, px,
};

use crate::{
    i18n::t,
    theme::{HubThemeExt as _, rgb},
};

/// How a version fits the instance (`skinFit` in hub-model).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChipFit {
    /// Compatible.
    Fits,
    /// Fits once the game is updated too.
    UpdateGame,
    /// Neither.
    Mismatch,
}

/// How a mismatch is marked.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Strictness {
    /// Red.
    #[default]
    Error,
    /// Yellow.
    Warning,
    /// Not marked.
    None,
}

/// What the chip shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChipState {
    Fits,
    UpdateGame,
    Incompatible,
    Outdated,
    Neutral,
}

/// The chip for a fit and strictness, as the old component chose it.
pub fn chip_state(fit: ChipFit, strictness: Strictness) -> ChipState {
    match (fit, strictness) {
        (ChipFit::Fits, _) => ChipState::Fits,
        (ChipFit::UpdateGame, Strictness::Error | Strictness::Warning) => ChipState::UpdateGame,
        (_, Strictness::Error) => ChipState::Incompatible,
        (_, Strictness::None) => ChipState::Neutral,
        (_, Strictness::Warning) => ChipState::Outdated,
    }
}

/// A small badge with the version, coloured and explained by its state.
pub fn version_chip(
    id: impl Into<ElementId>,
    version: impl Into<SharedString>,
    state: ChipState,
    cx: &App,
) -> impl IntoElement {
    // tailwind green/yellow/red 100 and 800
    let (bg, fg, tip) = match state {
        ChipState::Fits => (rgb(0xDCFCE7), rgb(0x016630), None),
        ChipState::UpdateGame => (rgb(0xFEF9C2), rgb(0x894B00), Some("version_chip.update_game")),
        ChipState::Incompatible => (rgb(0xFFE2E2), rgb(0x9F0712), Some("version_chip.incompatible")),
        ChipState::Outdated => (rgb(0xFEF9C2), rgb(0x894B00), Some("version_chip.outdated")),
        ChipState::Neutral => {
            let (bg, fg) = cx.hub_theme().tonal();
            (bg, fg, None)
        }
    };
    let chip = div()
        .id(id)
        .flex_none()
        .px_2()
        .py_1()
        .text_xs()
        .line_height(px(16.))
        .font_weight(FontWeight::SEMIBOLD)
        .rounded(cx.hub_theme().radius_base())
        .bg(bg)
        .text_color(fg)
        .child(version.into());
    match tip {
        Some(key) => chip.tooltip(move |window, cx| Tooltip::new(t(key)).build(window, cx)),
        None => chip,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn states_match_the_old_chip() {
        assert_eq!(chip_state(ChipFit::Fits, Strictness::None), ChipState::Fits);
        assert_eq!(
            chip_state(ChipFit::UpdateGame, Strictness::Error),
            ChipState::UpdateGame
        );
        assert_eq!(chip_state(ChipFit::UpdateGame, Strictness::None), ChipState::Neutral);
        assert_eq!(
            chip_state(ChipFit::Mismatch, Strictness::Error),
            ChipState::Incompatible
        );
        assert_eq!(chip_state(ChipFit::Mismatch, Strictness::Warning), ChipState::Outdated);
        assert_eq!(chip_state(ChipFit::Mismatch, Strictness::None), ChipState::Neutral);
    }
}
