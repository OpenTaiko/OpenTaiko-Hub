//! App start and the main window.

use std::{
    sync::atomic::{AtomicBool, Ordering},
    time::Duration,
};

use gpui_kit::{
    App, AppContext as _, AsyncApp, Bounds, TitlebarOptions, Window, WindowBounds, WindowDecorations, WindowOptions,
    px, size,
};
use hub_core::{CloseRequest, HubPaths, InstanceGuard, RelocationNotice, logging, paths, single_instance, startup};
use hub_model::themes::DEFAULT_THEME;
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};

use crate::{
    activity, appearance,
    assets::AppAssets,
    components::{
        Confirm, Toast, confirm_then, push_toast_later,
        toast::{main_window, set_log_folder, set_main_window},
    },
    fonts,
    i18n::{t, t_args},
    instances::{self, InstanceStore},
    shell::Shell,
    state::{Backend, backend},
    theme,
};

/// Window title; a proper name.
pub const WINDOW_TITLE: &str = "OpenTaiko Hub";

/// Wayland app id and X11 class; the Linux desktop file is named after it.
pub const WINDOW_APP_ID: &str = "OpenTaiko-Hub";

/// What startup prepared before the platform starts.
struct Startup {
    backend: Backend,
    /// asks from later starts to show the window
    show: UnboundedReceiver<()>,
    /// held while the Hub runs
    _single: InstanceGuard,
}

/// Starts the app and blocks until it quits; a second start hands off and returns.
pub fn run() {
    let Some(Startup {
        backend: start,
        show,
        _single,
    }) = before_app()
    else {
        return;
    };
    let (guard, jobs) = (start.guard.clone(), start.jobs.clone());
    gpui_kit::application().with_assets(AppAssets).run(move |cx: &mut App| {
        // Windows AppUserModelID, as on the installer's shortcuts
        cx.set_app_identity(paths::APP_IDENTIFIER, WINDOW_TITLE);
        start.install(cx);
        init(cx);
        appearance::apply_saved(&backend(cx).settings.get(), cx);
        if let Some(dir) = backend(cx).log_dir.clone() {
            set_log_folder(dir, cx);
        }
        // a normal exit unless work was cut off
        cx.on_app_quit(move |_| {
            guard.end_session(&jobs);
            async {}
        })
        .detach();
        open_main_window(cx);
        listen_for_show(show, cx);
    });
    if START_FAILED.load(Ordering::Relaxed) {
        drop(_single);
        std::process::exit(1);
    }
}

/// Set when the main window could not open.
static START_FAILED: AtomicBool = AtomicBool::new(false);

/// Single-instance check and logging, before the platform starts.
fn before_app() -> Option<Startup> {
    startup::install_panic_hook();
    let paths = HubPaths::resolve();
    let (show_tx, show_rx) = unbounded_channel();
    let mut single = match single_instance::acquire(&paths, move || {
        show_tx.send(()).ok();
    }) {
        Ok(single) => single,
        Err(running) => {
            eprintln!("{running}");
            return None;
        }
    };
    let report = startup::relocate(&paths);
    let log_dir = paths::usable_log_dir(paths.hub_root.as_deref());
    logging::init(log_dir.as_deref());
    for warning in single.take_warnings() {
        log::warn!("{warning}");
    }
    startup::log_startup(log_dir.as_deref(), &report);
    let relocation = RelocationNotice::new(&report);
    // reads the instance folders, sweeps leftovers
    let guard = startup::begin(paths);
    Some(Startup {
        backend: Backend::with_guard(guard, log_dir, relocation),
        show: show_rx,
        _single: single,
    })
}

/// Globals and the default theme; before any window.
// the backend, when there is one, is installed before
pub fn init(cx: &mut App) {
    gpui_kit::init(cx);
    fonts::register(cx);
    activity::init(cx);
    instances::init(cx);
    // light until the saved preferences apply
    theme::apply(theme::theme_def(DEFAULT_THEME), false, cx);
}

/// Brings the main window forward for each later start (`on_show` runs on another thread).
fn listen_for_show(mut show: UnboundedReceiver<()>, cx: &mut App) {
    cx.spawn(async move |cx: &mut AsyncApp| {
        while show.recv().await.is_some() {
            cx.update(|cx| {
                if let Some(handle) = main_window(cx) {
                    handle.update(cx, |_, window, _| window.activate_window()).ok();
                }
            });
        }
    })
    .detach();
}

/// Size, minimum size and title of the main window.
pub fn window_options(cx: &App) -> WindowOptions {
    WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(Bounds::centered(
            None,
            size(px(1200.), px(700.)),
            cx,
        ))),
        titlebar: Some(TitlebarOptions {
            title: Some(WINDOW_TITLE.into()),
            ..Default::default()
        }),
        window_min_size: Some(size(px(1130.), px(648.))),
        is_resizable: true,
        // gnome wayland answers with client decorations: see components/title_bar.rs
        window_decorations: Some(WindowDecorations::Server),
        app_id: Some(WINDOW_APP_ID.into()),
        ..Default::default()
    }
}

fn open_main_window(cx: &mut App) {
    listen_for_close(cx);
    let opened = gpui_kit::open_window(window_options(cx), cx, |window, cx| {
        set_main_window(window.window_handle(), cx);
        window.on_window_should_close(cx, close_requested);
        #[cfg(target_os = "windows")]
        dark_title_bar(window);
        cx.new(|cx| Shell::new(window, cx))
    });
    // no window: nothing would ever quit
    cx.spawn(async move |cx: &mut AsyncApp| {
        if let Err(error) = opened.await {
            log::error!("The Hub could not start: {error:#}");
            eprintln!("The Hub could not start: {error:#}");
            START_FAILED.store(true, Ordering::Relaxed);
            cx.update(|cx| cx.quit());
        }
    })
    .detach();
    cx.on_window_closed(|cx, _| {
        if cx.windows().is_empty() {
            cx.quit();
        }
    })
    .detach();
    after_window(cx);
}

/// Loads the instances, then reports a relocation.
fn after_window(cx: &mut App) {
    let Some(store) = InstanceStore::try_global(cx) else {
        return;
    };
    let started = store.update(cx, |store, cx| store.start(cx));
    cx.spawn(async move |cx: &mut AsyncApp| {
        started.await;
        cx.update(report_relocation);
    })
    .detach();
}

/// Dark title bar, also after system theme changes.
#[cfg(target_os = "windows")]
fn dark_title_bar(window: &Window) {
    set_dark_title_bar(window);
    // gpui resets it to the system theme after its observers run
    window
        .observe_window_appearance(|window, cx| {
            window
                .spawn(cx, async |cx| {
                    cx.update(|window, _| set_dark_title_bar(window)).ok();
                })
                .detach();
        })
        .detach();
}

#[cfg(target_os = "windows")]
fn set_dark_title_bar(window: &Window) {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    use windows::{
        Win32::{
            Foundation::HWND,
            Graphics::Dwm::{DWMWA_USE_IMMERSIVE_DARK_MODE, DwmSetWindowAttribute},
        },
        core::BOOL,
    };
    let Ok(handle) = HasWindowHandle::window_handle(window) else {
        return;
    };
    let RawWindowHandle::Win32(handle) = handle.as_raw() else {
        return;
    };
    let dark = BOOL::from(true);
    // SAFETY: a live window handle and a BOOL of the given size
    let result = unsafe {
        DwmSetWindowAttribute(
            HWND(handle.hwnd.get() as *mut _),
            DWMWA_USE_IMMERSIVE_DARK_MODE,
            &dark as *const BOOL as *const _,
            std::mem::size_of::<BOOL>() as u32,
        )
    };
    if let Err(error) = result {
        log::warn!("Could not darken the title bar: {error}");
    }
}

/// Tells once where the Hub moved its data, and every start what failed to move.
pub fn report_relocation(cx: &mut App) {
    let Some(report) = backend(cx).relocation.take() else {
        return;
    };
    let folder = report.new_root.clone();
    if !report.moved.is_empty() {
        let message = t_args(
            "relocate.moved",
            &[("count", report.moved.len().into()), ("folder", folder.clone().into())],
        );
        push_toast_later(cx, Toast::info(message).duration(Duration::from_secs(20)));
    }
    if !report.problems.is_empty() {
        let message = t_args("relocate.failed", &[("folder", folder.into())]);
        push_toast_later(cx, Toast::error(message).details(report.problems.join("\n")));
    }
}

/// From the close wait (another thread) to the UI thread.
enum CloseEvent {
    /// files are still being moved
    Waiting,
    Close,
}

struct CloseEvents(UnboundedSender<CloseEvent>);

impl gpui_kit::Global for CloseEvents {}

/// Toast key of the "closing once settled" notice.
pub const CLOSING_TOAST: &str = "hub-closing";

fn listen_for_close(cx: &mut App) {
    let (tx, mut rx) = unbounded_channel();
    cx.set_global(CloseEvents(tx));
    cx.spawn(async move |cx: &mut AsyncApp| {
        while let Some(event) = rx.recv().await {
            cx.update(|cx| match event {
                CloseEvent::Waiting => push_toast_later(cx, Toast::info(t("jobs.closing")).key(CLOSING_TOAST).sticky()),
                CloseEvent::Close => close_main_window(cx),
            });
        }
    })
    .detach();
}

/// Answers a click on the window's close button; false keeps the window.
pub fn close_requested(window: &mut Window, cx: &mut App) -> bool {
    let jobs = activity::jobs(cx);
    match jobs.close_request() {
        CloseRequest::Close => true,
        CloseRequest::Hold => false,
        CloseRequest::CloseWhenSettled => {
            close_when_settled(cx);
            false
        }
        CloseRequest::Ask(prompt) => {
            let texts = Confirm {
                title: prompt.title.into(),
                message: prompt.message.into(),
                confirm_label: prompt.close.into(),
                cancel_label: prompt.keep.into(),
                danger: true,
            };
            confirm_then(
                window,
                cx,
                texts,
                |_, cx| close_when_settled(cx),
                move || jobs.close_answered(),
            );
            false
        }
    }
}

/// Cancels everything, then closes once no files are being moved.
fn close_when_settled(cx: &mut App) {
    let jobs = activity::jobs(cx);
    let Some(tx) = cx.try_global::<CloseEvents>().map(|events| events.0.clone()) else {
        jobs.reset();
        cx.quit();
        return;
    };
    let waiting = tx.clone();
    jobs.close_when_settled(
        move || {
            waiting.send(CloseEvent::Waiting).ok();
        },
        move || {
            tx.send(CloseEvent::Close).ok();
        },
    );
}

/// Removes the main window, which quits the app.
fn close_main_window(cx: &mut App) {
    let Some(handle) = main_window(cx) else {
        cx.quit();
        return;
    };
    if let Err(error) = handle.update(cx, |_, window, _| window.remove_window()) {
        log::error!("Could not close the window: {error}");
        // still open: later closes must not be held
        activity::jobs(cx).close_failed();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        activity::{ActivityArea, start_job},
        test_support::{open_blank, wait_until},
    };
    use gpui_kit as gpui;
    use gpui_kit::{TestAppContext, test::TestWindowExt as _};

    #[gpui::test]
    fn closing_asks_while_a_job_runs_then_waits_and_closes(cx: &mut TestAppContext) {
        let handle = open_blank(cx);
        cx.update(|cx| {
            set_main_window(handle.into(), cx);
            listen_for_close(cx);
        });
        let close = |cx: &mut TestAppContext| {
            cx.update_window(handle.into(), |_, window, cx| close_requested(window, cx))
                .unwrap()
        };
        // nothing runs
        assert!(close(cx));

        let job = cx.update(|cx| start_job(ActivityArea::Home, None, true, cx));
        assert!(!close(cx));
        // a second click while asked changes nothing
        assert!(!close(cx));
        cx.update_window(handle.into(), |_, window, cx| {
            window.render_frame(cx);
            assert!(window.find("dialog").visible());
            window.click("dialog-cancel", cx);
        })
        .unwrap();
        cx.run_until_parked();
        let jobs = cx.update(|cx| activity::jobs(cx));
        assert!(matches!(jobs.close_request(), CloseRequest::Ask(_)));
        jobs.close_answered();

        // close anyway: the job is cancelled and the window goes
        assert!(!close(cx));
        cx.update_window(handle.into(), |_, window, cx| {
            window.render_frame(cx);
            window.click("dialog-confirm", cx);
        })
        .unwrap();
        wait_until(cx, |cx| cx.update(|cx| cx.windows().is_empty()));
        assert!(job.token().is_cancelled());
        assert_eq!(jobs.close_request(), CloseRequest::Hold);
    }

    #[gpui::test]
    fn relocation_report_is_told_once(cx: &mut TestAppContext) {
        let handle = open_blank(cx);
        cx.update(|cx| set_main_window(handle.into(), cx));
        // nothing moved: nothing to tell
        cx.update(report_relocation);
        cx.run_until_parked();
        cx.update_window(handle.into(), |_, window, cx| {
            window.render_frame(cx);
            assert!(window.try_find("notification").is_none());
        })
        .unwrap();

        let report = hub_core::RelocationReport {
            new_root: "/hub".into(),
            moved: vec![("/old/Songs".into(), "/hub/Songs".into())],
            problems: vec!["Could not move x".into()],
            ..Default::default()
        };
        cx.update(|cx| {
            cx.global_mut::<Backend>().relocation = std::sync::Arc::new(RelocationNotice::new(&report));
            report_relocation(cx);
        });
        cx.run_until_parked();
        cx.update_window(handle.into(), |_, window, cx| {
            window.render_frame(cx);
            assert!(window.find("toast-copy").visible());
        })
        .unwrap();
        assert!(cx.update(|cx| backend(cx).relocation.take()).is_none());
    }
}
