//! Backend handles shared by every view.

use std::path::PathBuf;
use std::sync::Arc;

use gpui_kit::{App, Global};
use hub_core::{Guard, HubPaths, Jobs, RelocationNotice, RunningGames, Settings};

/// One per app, set once at startup.
pub struct Backend {
    pub paths: HubPaths,
    pub guard: Guard,
    pub jobs: Jobs,
    pub games: RunningGames,
    pub settings: Arc<Settings>,
    pub relocation: Arc<RelocationNotice>,
    /// None when no log folder could be created.
    pub log_dir: Option<PathBuf>,
}

impl Global for Backend {}

impl Backend {
    /// Handles over `paths`; reads settings (blocking, small file).
    pub fn new(paths: HubPaths, log_dir: Option<PathBuf>, relocation: RelocationNotice) -> Self {
        Self::with_guard(Guard::init(paths), log_dir, relocation)
    }

    /// [`Backend::new`] around a guard made by `hub_core::startup::begin`.
    pub fn with_guard(guard: Guard, log_dir: Option<PathBuf>, relocation: RelocationNotice) -> Self {
        let paths = guard.paths().clone();
        let settings = Arc::new(Settings::load(&paths.config_dir));
        Self {
            guard,
            jobs: Jobs::default(),
            games: RunningGames::default(),
            settings,
            relocation: Arc::new(relocation),
            log_dir,
            paths,
        }
    }

    /// Makes `self` the app's backend.
    pub fn install(self, cx: &mut App) {
        cx.set_global(self);
    }
}

/// The app's backend; set before the first window opens.
pub fn backend(cx: &App) -> &Backend {
    cx.global::<Backend>()
}
