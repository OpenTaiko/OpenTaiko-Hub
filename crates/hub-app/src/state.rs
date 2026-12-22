//! Backend handles shared by every view.

use std::{path::PathBuf, sync::Arc};

use gpui_kit::{App, Global};
use hub_core::{Guard, HubPaths, Jobs, RunningGames, Settings};

/// One per app, set once at startup.
pub struct Backend {
    pub paths: HubPaths,
    pub guard: Guard,
    pub jobs: Jobs,
    pub games: RunningGames,
    pub settings: Arc<Settings>,
    /// None when no log folder could be created.
    pub log_dir: Option<PathBuf>,
}

impl Global for Backend {}

impl Backend {
    /// Reads settings (blocking, small file).
    pub fn with_guard(guard: Guard, log_dir: Option<PathBuf>) -> Self {
        let paths = guard.paths().clone();
        let settings = Arc::new(Settings::load(&paths.config_dir));
        Self {
            guard,
            jobs: Jobs::default(),
            games: RunningGames::default(),
            settings,
            log_dir,
            paths,
        }
    }

    #[cfg(test)]
    pub fn new(paths: HubPaths, log_dir: Option<PathBuf>) -> Self {
        Self::with_guard(Guard::init(paths), log_dir)
    }

    pub fn install(self, cx: &mut App) {
        cx.set_global(self);
    }
}

/// Set before the first window opens.
pub fn backend(cx: &App) -> &Backend {
    cx.global::<Backend>()
}
