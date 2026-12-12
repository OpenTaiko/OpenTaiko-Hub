//! Web links opened in the browser.

use gpui_kit::{App, AsyncApp};
use hub_core::Error;
use tokio::task::JoinHandle;

use crate::{components::push_toast_later, errors::error_toast, runtime};

/// Opens an https address in the browser off the UI thread; failures toast.
pub fn open_url(url: impl Into<String>, cx: &mut App) {
    let url = url.into();
    let opening = start(url.clone());
    cx.spawn(async move |cx: &mut AsyncApp| {
        if let Err(error) = settle(&url, opening.await) {
            cx.update(|cx| push_toast_later(cx, error_toast("links.open_failed", &error)));
        }
    })
    .detach();
}

/// [`open_url`] for callers with no `App`; failures go to the log.
pub fn open_url_logged(url: impl Into<String>) {
    let url = url.into();
    let opening = start(url.clone());
    runtime::spawn_detached(async move {
        settle(&url, opening.await).ok();
    });
}

// the system opener waits for the launcher process
fn start(url: String) -> JoinHandle<Result<(), Error>> {
    runtime::runtime().spawn_blocking(move || hub_core::game::open_url(&url))
}

fn settle(url: &str, joined: Result<Result<(), Error>, tokio::task::JoinError>) -> Result<(), Error> {
    let opened = joined.unwrap_or_else(|error| Err(Error::from(error.to_string())));
    if let Err(error) = &opened {
        log::warn!("could not open {url}: {error}");
    }
    opened
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::wait_until;
    use gpui_kit as gpui;
    use gpui_kit::{AppContext as _, TestAppContext, test::TestWindowExt as _};

    #[test]
    fn refused_links_come_back_as_errors() {
        let joined = runtime::block_on(start("http://example.com".into()));
        assert!(settle("http://example.com", joined).is_err());
        let joined = runtime::block_on(start("file:///C:/Windows/notepad.exe".into()));
        assert!(settle("file:///C:/Windows/notepad.exe", joined).is_err());
    }

    #[gpui::test]
    fn a_refused_link_toasts(cx: &mut TestAppContext) {
        let handle = crate::test_support::open_blank(cx);
        cx.update(|cx| {
            crate::components::toast::set_main_window(handle.into(), cx);
            open_url("not a url", cx);
        });
        wait_until(cx, |cx| {
            cx.update_window(handle.into(), |_, window, cx| {
                window.render_frame(cx);
                window.try_find("notification").is_some()
            })
            .unwrap()
        });
    }
}
