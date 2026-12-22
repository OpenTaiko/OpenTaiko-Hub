//! OpenTaiko Hub desktop app.

// gpui macro output names `gpui::`
extern crate gpui_kit as gpui;

pub mod activity;
pub mod app;
pub mod appearance;
pub mod assets;
pub mod audio;
pub mod background;
pub mod browser;
pub mod components;
pub mod errors;
pub mod files;
pub mod fonts;
pub mod i18n;
pub mod instances;
pub mod pages;
pub mod runtime;
pub mod shell;
pub mod state;
pub mod theme;

// real text engine: windows only
#[cfg(all(test, target_os = "windows"))]
mod layout_tests;
#[cfg(test)]
pub(crate) mod test_support;

pub use app::run;
