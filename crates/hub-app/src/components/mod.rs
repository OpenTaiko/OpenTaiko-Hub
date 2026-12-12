//! Shared building blocks of the pages.

use std::rc::Rc;

use gpui_kit::{App, Window};

pub mod asset_status_cell;
pub mod badge;
pub mod build_picker;
pub mod button;
pub mod card;
pub mod dialog;
pub mod hub_version;
pub mod instance_bar;
pub mod instance_manager;
pub mod progress;
pub mod tab_bar;
pub mod title_bar;
pub mod toast;
pub mod version_chip;

pub use badge::{BadgeTone, badge};
pub use build_picker::open_build_picker;
pub use button::{ButtonKind, hub_button};
pub use card::{card, divider, h1, h2, h3};
pub use dialog::{Confirm, confirm, confirm_then};
pub use progress::progress_bar;
pub use tab_bar::{TabItem, tab_bar};
pub use toast::{
    Toast, ToastAction, ToastKind, push_toast, push_toast_later, toast_error, toast_info, toast_success, toast_warning,
};
pub use version_chip::{ChipFit, ChipState, Strictness, chip_state, version_chip};

/// A shared callback run with the window.
pub type WindowCallback = Rc<dyn Fn(&mut Window, &mut App)>;
