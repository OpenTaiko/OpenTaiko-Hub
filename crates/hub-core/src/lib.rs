//! Hub operations with file, network and process access. No UI.

pub mod assetscan;
pub mod binver;
pub mod configini;
#[cfg(debug_assertions)]
pub mod devdata;
pub mod download;
pub mod error;
pub mod fsops;
pub mod game;
pub mod guard;
pub mod http;
pub mod instances;
pub mod jobs;
pub mod library;
pub mod logging;
pub mod migrate;
pub mod paths;
pub mod procs;
// called by Linux and macOS release builds only
#[cfg_attr(any(debug_assertions, target_os = "windows"), allow(dead_code))]
pub mod relocate;
pub mod scan;
pub mod services;
pub mod settings;
pub mod single_instance;
pub mod startup;
pub mod writes;

pub use error::{Error, Result};
pub use game::{GameExit, RunningGames};
pub use guard::{Guard, PickKind};
pub use instances::{BuildChannel, BuildOption, ExperimentalBuild, Instance, Instances};
pub use jobs::{CancelToken, CloseRequest, Jobs};
pub use paths::HubPaths;
pub use relocate::Report as RelocationReport;
pub use settings::{HubSettings, Settings};
pub use single_instance::InstanceGuard;
