// data folder of development builds: <repo>/dev-hub (git-ignored), or OTK_HUB_ROOT

use std::path::{Path, PathBuf};

pub fn dev_root() -> PathBuf {
    if let Some(dir) = std::env::var_os("OTK_HUB_ROOT").filter(|d| !d.is_empty()) {
        return PathBuf::from(dir);
    }
    // crates/hub-core
    let manifest = Path::new(env!("CARGO_MANIFEST_DIR"));
    manifest.ancestors().nth(2).unwrap_or(manifest).join("dev-hub")
}
