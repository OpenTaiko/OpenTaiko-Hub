//! Shared building blocks of the pages.

use std::rc::Rc;

use gpui_kit::{App, Window};

pub mod asset_status_cell;
pub mod badge;
pub mod build_picker;
pub mod button;
pub mod card;
pub mod choice;
pub mod dialog;
pub mod fetch_error;
pub mod hub_version;
pub mod instance_bar;
pub mod instance_manager;
pub mod link;
pub mod press;
pub mod progress;
pub mod spinner;
pub mod tab_bar;
pub mod table;
pub mod tip;
pub mod title_bar;
pub mod toast;
pub mod version_chip;

pub use badge::{BadgeTone, badge, badge_in};
pub use build_picker::open_build_picker;
pub use button::{ButtonKind, cancel_button, hub_button, icon_button};
pub use card::{card, divider, h1, h2, h3};
pub use choice::Choice;
pub use dialog::{Confirm, confirm, confirm_then, hub_dialog};
pub use fetch_error::fetch_error;
pub use link::external_link;
pub use press::pressable;
pub use progress::progress_bar;
pub use spinner::spinner;
pub use tab_bar::{TabItem, tab_bar};
pub use table::{table_card, table_header, table_row};
pub use tip::tip;
pub(crate) use toast::push_toast;
pub use toast::{Toast, ToastAction, show_toast};
pub use version_chip::version_chip;

pub type WindowCallback = Rc<dyn Fn(&mut Window, &mut App)>;
