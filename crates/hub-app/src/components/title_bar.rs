//! Title bar for windows the platform leaves undecorated.

use gpui_kit::{
    AnyElement, App, Decorations, IntoElement as _, ParentElement as _, Styled as _, Window, component::TitleBar, div,
};

use crate::app::{WINDOW_TITLE, close_requested};

/// True when the app draws the window frame (GNOME on Wayland).
pub fn client_decorated(window: &Window) -> bool {
    matches!(window.window_decorations(), Decorations::Client { .. })
}

/// Title, drag area and window buttons; nothing under a native frame.
pub fn title_bar(window: &Window) -> Option<AnyElement> {
    if !client_decorated(window) {
        return None;
    }
    let bar = TitleBar::new()
        .child(div().text_sm().child(WINDOW_TITLE))
        .on_close_window(|_, window, cx| close_clicked(window, cx));
    Some(bar.into_any_element())
}

/// Close button; same guard as the frame's close.
fn close_clicked(window: &mut Window, cx: &mut App) {
    if close_requested(window, cx) {
        window.remove_window();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        activity::{ActivityArea, start_job},
        test_support::open_blank,
    };
    use gpui_kit as gpui;
    use gpui_kit::{AppContext as _, TestAppContext, Tiling, test::TestWindowExt as _};

    #[gpui::test]
    fn drawn_only_for_client_decorations(cx: &mut TestAppContext) {
        let handle = open_blank(cx);
        let decorated = |cx: &mut TestAppContext| {
            cx.update_window(handle.into(), |_, window, _| {
                (client_decorated(window), title_bar(window).is_some())
            })
            .unwrap()
        };
        assert_eq!(decorated(cx), (false, false));
        cx.simulate_window_decorations_change(
            handle.into(),
            Decorations::Client {
                tiling: Tiling::default(),
            },
        );
        cx.run_until_parked();
        assert_eq!(decorated(cx), (true, true));
    }

    #[gpui::test]
    fn close_button_keeps_the_jobs_guard(cx: &mut TestAppContext) {
        let handle = open_blank(cx);
        let job = cx.update(|cx| start_job(ActivityArea::Home, None, true, cx));
        cx.update_window(handle.into(), |_, window, cx| close_clicked(window, cx))
            .unwrap();
        cx.run_until_parked();
        // asked first, window kept
        cx.update_window(handle.into(), |_, window, cx| {
            window.render_frame(cx);
            assert!(window.find("dialog").visible());
            window.click("dialog-cancel", cx);
        })
        .unwrap();
        cx.run_until_parked();
        assert_eq!(cx.update(|cx| cx.windows().len()), 1);
        cx.update(|cx| {
            let jobs = crate::activity::jobs(cx);
            jobs.close_answered();
            job.end(cx);
        });

        // nothing runs: closes at once
        cx.update_window(handle.into(), |_, window, cx| close_clicked(window, cx))
            .unwrap();
        cx.run_until_parked();
        assert!(cx.update(|cx| cx.windows().is_empty()));
    }
}
