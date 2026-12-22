//! Native file dialogs.

use std::{future::Future, path::PathBuf};

use gpui_kit::Window;
use hub_core::PickKind;
use rfd::AsyncFileDialog;

/// Files of `kind` picked over `window`; none when closed.
// run on the tokio runtime (desktop portal on Linux)
pub fn pick(
    window: &Window,
    filter: &str,
    kind: PickKind,
    multiple: bool,
) -> impl Future<Output = Vec<PathBuf>> + Send + 'static + use<> {
    let dialog = AsyncFileDialog::new()
        .add_filter(filter, kind.extensions())
        .set_parent(window);
    async move {
        let files = if multiple {
            dialog.pick_files().await
        } else {
            dialog.pick_file().await.map(|file| vec![file])
        };
        let files = files.unwrap_or_default();
        files.iter().map(|file| file.path().to_path_buf()).collect()
    }
}

/// Where to save `file_name`, asked over `window`; None when closed.
pub fn save(
    window: &Window,
    filter: &str,
    extension: &str,
    file_name: &str,
) -> impl Future<Output = Option<PathBuf>> + Send + 'static + use<> {
    let dialog = AsyncFileDialog::new()
        .set_file_name(file_name)
        .add_filter(filter, &[extension])
        .set_parent(window);
    async move { dialog.save_file().await.map(|file| file.path().to_path_buf()) }
}
