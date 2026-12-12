//! Headless test windows.

use std::{
    cell::RefCell,
    path::PathBuf,
    sync::{RwLock, RwLockReadGuard, RwLockWriteGuard},
};

use gpui_kit::{
    App, AppContext as _, Entity, Global, Render, TestAppContext, Window, WindowHandle, component::Root, px, size,
};
use hub_core::{HubPaths, RelocationNotice};

use crate::{instances::InstanceStore, state::Backend};

/// Temporary folder of the test backend; removed with the app.
struct TestDir {
    _dir: tempfile::TempDir,
}

impl Global for TestDir {}

/// Shared by window tests, exclusive for a test that switches the process-wide locale.
static LOCALE: RwLock<()> = RwLock::new(());

/// The test thread's hold on [`LOCALE`]; dropped when the test thread ends.
enum LocaleHold {
    Shared { _guard: RwLockReadGuard<'static, ()> },
    Exclusive { _guard: RwLockWriteGuard<'static, ()> },
}

thread_local! {
    static HOLD: RefCell<Option<LocaleHold>> = const { RefCell::new(None) };
}

/// Keeps the locale fixed for this test; called by every window test setup.
fn hold_locale() {
    HOLD.with(|hold| {
        let mut hold = hold.borrow_mut();
        if hold.is_none() {
            let guard = LOCALE.read().unwrap_or_else(|poisoned| poisoned.into_inner());
            *hold = Some(LocaleHold::Shared { _guard: guard });
        }
    });
}

/// Lets this test switch the locale: waits for the other window tests to end.
// call first, before any window setup
pub fn switch_locale_alone() {
    HOLD.with(|hold| {
        let mut hold = hold.borrow_mut();
        assert!(hold.is_none(), "call before the window setup");
        let guard = LOCALE.write().unwrap_or_else(|poisoned| poisoned.into_inner());
        *hold = Some(LocaleHold::Exclusive { _guard: guard });
    });
}

/// Installs a backend whose folders are all under a new temporary folder.
pub fn install_test_backend(cx: &mut App) -> PathBuf {
    hold_locale();
    let dir = tempfile::tempdir().expect("temporary folder");
    let base = dir.path().to_path_buf();
    Backend::new(HubPaths::under(&base), None, RelocationNotice::default()).install(cx);
    cx.set_global(TestDir { _dir: dir });
    base
}

/// Test backend, `app::init` and a loaded (empty) instance list.
pub fn init_app(cx: &mut TestAppContext) {
    hold_locale();
    // pages wake the app from the runtime threads
    cx.executor().allow_parking();
    cx.update(|cx| {
        if !cx.has_global::<Backend>() {
            install_test_backend(cx);
        }
        crate::app::init(cx);
        cx.set_reduce_motion(true);
    });
    if let Some(store) = cx.update(|cx| InstanceStore::try_global(cx)) {
        store.update(cx, |store, cx| {
            if !store.ready() {
                store.load_blocking();
                cx.notify();
            }
        });
    }
}

/// Runs [`init_app`] and opens a 1200x700 window around the view `build` makes.
pub fn open_window<V: Render>(
    cx: &mut TestAppContext,
    build: impl FnOnce(&mut Window, &mut App) -> Entity<V>,
) -> (WindowHandle<Root>, Entity<V>) {
    init_app(cx);
    let mut content = None;
    let handle = cx.open_window(size(px(1200.), px(700.)), |window, cx| {
        let view = build(window, cx);
        content = Some(view.clone());
        Root::new(view, window, cx)
    });
    (handle, content.expect("the window ran its builder"))
}

/// Lets real time pass until `ready`, for work on other threads.
pub fn wait_until(cx: &mut TestAppContext, mut ready: impl FnMut(&mut TestAppContext) -> bool) {
    cx.executor().allow_parking();
    for _ in 0..1000 {
        cx.run_until_parked();
        if ready(cx) {
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    panic!("background work did not finish");
}

/// Runs `future` on the app and waits for its output.
pub fn await_in<T: 'static>(cx: &mut TestAppContext, future: impl std::future::Future<Output = T> + 'static) -> T {
    let slot = std::rc::Rc::new(std::cell::RefCell::new(None));
    let out = slot.clone();
    cx.update(|cx| {
        cx.spawn(async move |_| {
            *out.borrow_mut() = Some(future.await);
        })
        .detach()
    });
    wait_until(cx, |_| slot.borrow().is_some());
    slot.borrow_mut().take().expect("the future finished")
}

/// An empty view for component tests.
pub struct Blank;

impl Render for Blank {
    fn render(&mut self, _: &mut Window, _: &mut gpui_kit::Context<Self>) -> impl gpui_kit::IntoElement {
        gpui_kit::div()
    }
}

/// [`open_window`] with an empty view.
pub fn open_blank(cx: &mut TestAppContext) -> WindowHandle<Root> {
    open_window(cx, |_, cx| cx.new(|_| Blank)).0
}
