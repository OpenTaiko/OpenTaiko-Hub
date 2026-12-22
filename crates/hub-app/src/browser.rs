//! Web links and folders, opened by the system.

use std::path::PathBuf;

use gpui_kit::{App, AsyncApp};

use crate::{components::show_toast, errors::error_toast, runtime, state::backend};

/// Opens an https address in the browser off the UI thread; failures toast.
pub fn open_url(url: impl Into<String>, cx: &mut App) {
    let url = url.into();
    let address = url.clone();
    // the system opener waits for the launcher process
    let opening = runtime::run_blocking(move || hub_core::game::open_url(&address));
    cx.spawn(async move |cx: &mut AsyncApp| {
        if let Err(error) = opening.await {
            log::warn!("could not open {url}: {error}");
            cx.update(|cx| show_toast(cx, error_toast("links.open_failed", &error)));
        }
    })
    .detach();
}

/// [`open_url`] for callers with no `App`; failures go to the log.
pub fn open_url_logged(url: &str) {
    let url = url.to_string();
    drop(runtime::run_blocking(move || {
        hub_core::game::open_url(&url).inspect_err(|error| log::warn!("could not open {url}: {error}"))
    }));
}

/// Opens a folder in the file manager off the UI thread; failures toast.
pub fn open_folder(path: PathBuf, cx: &mut App) {
    let (guard, log_dir) = (backend(cx).guard.clone(), backend(cx).log_dir.clone());
    let opening = runtime::run(hub_core::game::open_folder(guard, log_dir, path.clone()));
    cx.spawn(async move |cx: &mut AsyncApp| {
        if let Err(error) = opening.await {
            let details = format!("{}: {error}", path.display());
            log::error!("Could not open {details}");
            let toast = error_toast("songs.error.open_folder", &error).details(details);
            cx.update(|cx| show_toast(cx, toast));
        }
    })
    .detach();
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::{open_blank, wait_for_toast};
    use gpui_kit as gpui;
    use gpui_kit::TestAppContext;

    #[gpui::test]
    fn refused_links_come_back_as_errors(cx: &mut TestAppContext) {
        for url in ["http://example.com", "file:///C:/Windows/notepad.exe"] {
            let opening = runtime::run_blocking(move || hub_core::game::open_url(url));
            assert!(crate::test_support::await_in(cx, opening).is_err(), "{url}");
        }
    }

    #[gpui::test]
    fn a_refused_link_toasts(cx: &mut TestAppContext) {
        let handle = open_blank(cx);
        cx.update(|cx| open_url("not a url", cx));
        wait_for_toast(cx, handle);
    }

    #[gpui::test]
    fn a_missing_folder_toasts(cx: &mut TestAppContext) {
        let handle = open_blank(cx);
        cx.update(|cx| {
            let gone = backend(cx).paths.config_dir.join("gone");
            open_folder(gone, cx);
        });
        wait_for_toast(cx, handle);
    }
}
