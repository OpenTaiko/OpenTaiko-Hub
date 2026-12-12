// Where the Hub keeps its data. Same folders as the Tauri Hub, so installs carry over.

use std::path::{Path, PathBuf};

/// Bundle identifier of the Tauri Hub; names the per-user folders.
pub const APP_IDENTIFIER: &str = "com.opentaiko.hub";

/// The Hub's version, as downloads announce it.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

/// Name of the log file in the log folder.
pub const LOG_FILE: &str = "OpenTaiko-Hub.log";

/// The Hub's folders, resolved once at startup.
#[derive(Clone, Debug)]
pub struct HubPaths {
    /// `settings.json` and `instances.json`.
    pub config_dir: PathBuf,
    /// Beside the private folder (instance roots, session state).
    pub local_data_dir: PathBuf,
    /// Cached HTTP answers (`http/`) and library scans (`scan/`).
    pub cache_dir: PathBuf,
    /// Working data: `tmp/`, the shared `Songs/`, new instances, logs. `None` when it
    /// cannot be resolved.
    pub hub_root: Option<PathBuf>,
}

impl HubPaths {
    /// The folders Tauri resolved for this identifier.
    pub fn resolve() -> Self {
        Self {
            config_dir: dirs::config_dir().unwrap_or_default().join(APP_IDENTIFIER),
            local_data_dir: dirs::data_local_dir().unwrap_or_default().join(APP_IDENTIFIER),
            cache_dir: dirs::cache_dir().unwrap_or_default().join(APP_IDENTIFIER),
            hub_root: hub_root_dir(),
        }
    }

    /// Every folder under `base`, for tests.
    pub fn under(base: &Path) -> Self {
        Self {
            config_dir: base.join("config").join(APP_IDENTIFIER),
            local_data_dir: base.join("data").join(APP_IDENTIFIER),
            cache_dir: base.join("cache").join(APP_IDENTIFIER),
            hub_root: Some(base.join("hub")),
        }
    }

    /// The instance list.
    pub fn instances_file(&self) -> PathBuf {
        self.config_dir.join(crate::writes::INSTANCE_LIST)
    }

    /// The Hub's own list of instance folders.
    pub fn roots_file(&self) -> Option<PathBuf> {
        crate::guard::roots_file_for(&self.local_data_dir)
    }

    /// The shared song library, `<hub root>/Songs`.
    pub fn global_songs(&self) -> Option<PathBuf> {
        self.hub_root.as_ref().map(|root| root.join("Songs"))
    }

    /// Hub 0.1's game folder, `<hub root>/OpenTaiko`.
    pub fn legacy_instance(&self) -> Option<PathBuf> {
        self.hub_root.as_ref().map(|root| root.join("OpenTaiko"))
    }

    /// The Hub's temporary folder, `<hub root>/tmp`.
    pub fn tmp_dir(&self) -> Option<PathBuf> {
        self.hub_root.as_ref().map(|root| root.join("tmp"))
    }

    /// The Hub root, or an error for the user.
    pub fn require_root(&self) -> crate::Result<&Path> {
        self.hub_root
            .as_deref()
            .ok_or_else(|| "The Hub folder could not be resolved".into())
    }
}

/// The folder the Hub keeps its working data in: the executable's own folder on Windows,
/// an "OpenTaiko Hub" folder in Documents elsewhere. Dev builds use their own folder
/// (devdata.rs).
pub fn hub_root_dir() -> Option<PathBuf> {
    #[cfg(debug_assertions)]
    {
        Some(crate::devdata::dev_root())
    }
    #[cfg(all(not(debug_assertions), target_os = "windows"))]
    {
        // what Tauri's resourceDir() resolved to on Windows
        std::env::current_exe()
            .ok()
            .and_then(|exe| exe.parent().map(Path::to_path_buf))
    }
    #[cfg(all(not(debug_assertions), not(target_os = "windows")))]
    {
        // a folder of its own: generic names such as Songs or tmp in Documents itself are
        // often the user's own (relocate.rs)
        old_shared_root().map(|dir| dir.join("OpenTaiko Hub"))
    }
}

/// Where Linux and macOS kept the Hub's data before it had a folder of its own.
#[cfg(all(not(debug_assertions), not(target_os = "windows")))]
pub(crate) fn old_shared_root() -> Option<PathBuf> {
    dirs::document_dir().or_else(dirs::home_dir)
}

/// True when the log file can be written here. Creating the folder is not proof: a
/// folder inside a read-only install directory creates fine and then swallows every line.
/// The real log file is probed, so no stray file is left behind.
pub(crate) fn log_file_is_writable(dir: &Path) -> bool {
    std::fs::OpenOptions::new()
        .append(true)
        .create(true)
        .open(dir.join(LOG_FILE))
        .is_ok()
}

/// Resolves and creates the log folder: beside the Hub's other working data, where
/// someone looks for it, else the per-user data folder. `None` when neither can be
/// written; logging then goes to stderr only.
pub fn usable_log_dir(hub_root: Option<&Path>) -> Option<PathBuf> {
    let mut candidates: Vec<PathBuf> = Vec::new();
    if let Some(root) = hub_root {
        candidates.push(root.join("logs"));
    }
    #[cfg(target_os = "macos")]
    if let Some(home) = dirs::home_dir() {
        candidates.push(home.join("Library/Logs").join(APP_IDENTIFIER));
    }
    #[cfg(not(target_os = "macos"))]
    if let Some(data) = dirs::data_local_dir() {
        candidates.push(data.join(APP_IDENTIFIER).join("logs"));
    }
    candidates
        .into_iter()
        .find(|dir| std::fs::create_dir_all(dir).is_ok() && log_file_is_writable(dir))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_writability_probe_leaves_only_the_log_file() {
        let tmp = tempfile::tempdir().unwrap();
        assert!(log_file_is_writable(tmp.path()));
        let entries: Vec<_> = std::fs::read_dir(tmp.path())
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert_eq!(entries, vec![std::ffi::OsString::from(LOG_FILE)]);
    }

    #[test]
    fn a_folder_that_does_not_exist_is_not_writable() {
        let tmp = tempfile::tempdir().unwrap();
        assert!(!log_file_is_writable(&tmp.path().join("absent")));
    }

    // beside tmp/ and Songs/, where a user looks for it
    #[test]
    fn the_log_folder_sits_with_the_hubs_other_data() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("hub");
        let dir = usable_log_dir(Some(&root)).expect("a writable log folder must be found");
        assert_eq!(dir, root.join("logs"));
        assert!(log_file_is_writable(&dir));
    }

    #[test]
    fn the_folders_are_the_ones_tauri_resolved() {
        let paths = HubPaths::resolve();
        assert_eq!(paths.config_dir, dirs::config_dir().unwrap().join("com.opentaiko.hub"));
        assert_eq!(
            paths.local_data_dir,
            dirs::data_local_dir().unwrap().join("com.opentaiko.hub")
        );
        assert_eq!(paths.cache_dir, dirs::cache_dir().unwrap().join("com.opentaiko.hub"));
        assert_eq!(paths.hub_root, hub_root_dir());
    }
}
