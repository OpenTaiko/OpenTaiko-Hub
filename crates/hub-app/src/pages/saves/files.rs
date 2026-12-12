//! Native file dialogs of the saves tab.

use std::{future::Future, path::PathBuf};

use gpui_kit::Window;
use hub_core::{PickKind, guard::EXPORT_SAVE_EXTENSION};
use rfd::AsyncFileDialog;

/// Open dialog for an exported save over `window`; None when closed.
// run on the tokio runtime (desktop portal on Linux)
pub fn pick_save(window: &Window, filter: &str) -> impl Future<Output = Option<PathBuf>> + Send + 'static + use<> {
    let dialog = AsyncFileDialog::new()
        .add_filter(filter, PickKind::Save.extensions())
        .set_parent(window);
    async move { dialog.pick_file().await.map(|file| file.path().to_path_buf()) }
}

/// Save dialog for an export offering `file_name`; None when closed.
pub fn export_path(
    window: &Window,
    filter: &str,
    file_name: &str,
) -> impl Future<Output = Option<PathBuf>> + Send + 'static + use<> {
    let dialog = AsyncFileDialog::new()
        .set_file_name(file_name)
        .add_filter(filter, &[EXPORT_SAVE_EXTENSION])
        .set_parent(window);
    async move { dialog.save_file().await.map(|file| file.path().to_path_buf()) }
}
