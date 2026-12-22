//! Toasts on the component notification layer.

use std::{
    cell::Cell,
    collections::HashMap,
    rc::Rc,
    sync::atomic::{AtomicU64, Ordering},
    time::Duration,
};

use gpui_kit::{
    AnyElement, AnyWindowHandle, App, AsyncApp, ClipboardItem, Global, IntoElement as _, ParentElement as _,
    SharedString, Styled as _, Task, Window,
    component::{
        Icon, IconName, WindowExt as _, h_flex,
        notification::{Notification, NotificationType},
    },
    prelude::FluentBuilder as _,
    relative,
};

use crate::{
    browser::open_folder,
    components::{
        WindowCallback,
        button::{ButtonKind, hub_button},
    },
    i18n::{LocaleFonts as _, plain_text, t},
    state::backend,
    theme::{HubThemeExt as _, Palette},
};

/// Kind of a toast, which sets its icon.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ToastKind {
    Info,
    Success,
    Warning,
    Error,
}

/// An extra button on an error toast.
#[derive(Clone)]
pub struct ToastAction {
    label: SharedString,
    run: WindowCallback,
}

impl ToastAction {
    pub fn new(label: impl Into<SharedString>, run: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        Self {
            label: label.into(),
            run: Rc::new(run),
        }
    }

    pub fn open_log_folder() -> Self {
        Self::new(t("toast.open_logs"), |_, cx| {
            if let Some(folder) = backend(cx).log_dir.clone() {
                open_folder(folder, cx);
            }
        })
    }
}

/// A toast for [`show_toast`].
#[derive(Clone)]
pub struct Toast {
    pub(crate) kind: ToastKind,
    pub(crate) message: SharedString,
    duration: Option<Duration>,
    details: Option<String>,
    action: Option<ToastAction>,
    key: Option<SharedString>,
}

impl Toast {
    fn new(kind: ToastKind, message: impl Into<SharedString>, secs: u64) -> Self {
        Self {
            kind,
            message: message.into(),
            duration: Some(Duration::from_secs(secs)),
            details: None,
            action: None,
            key: None,
        }
    }

    /// Shown 5 s unless changed.
    pub fn info(message: impl Into<SharedString>) -> Self {
        Self::new(ToastKind::Info, message, 5)
    }

    /// Shown 4 s.
    pub fn success(message: impl Into<SharedString>) -> Self {
        Self::new(ToastKind::Success, message, 4)
    }

    /// Shown 6 s; the same one again restarts it.
    pub fn warning(message: impl Into<SharedString>) -> Self {
        Self::new(ToastKind::Warning, message, 6)
    }

    /// Stays until dismissed, with a copy button for its details.
    pub fn error(message: impl Into<SharedString>) -> Self {
        Self::new(ToastKind::Error, message, 0).sticky()
    }

    pub fn duration(mut self, duration: Duration) -> Self {
        self.duration = Some(duration);
        self
    }

    /// Stays until dismissed.
    pub fn sticky(mut self) -> Self {
        self.duration = None;
        self
    }

    /// Text the copy button copies (errors); defaults to the message.
    pub fn details(mut self, details: impl Into<String>) -> Self {
        self.details = Some(details.into());
        self
    }

    pub fn action(mut self, action: ToastAction) -> Self {
        self.action = Some(action);
        self
    }

    /// A toast pushed again with the same key replaces the one shown.
    pub fn key(mut self, key: impl Into<SharedString>) -> Self {
        self.key = Some(key.into());
        self
    }

    /// The key when a repeat replaces this toast.
    fn repeat_key(&self) -> Option<SharedString> {
        self.key.clone().or_else(|| match self.kind {
            ToastKind::Error | ToastKind::Warning => Some(format!("{:?}: {}", self.kind, self.message).into()),
            ToastKind::Info | ToastKind::Success => None,
        })
    }
}

/// The window toasts go to.
struct MainWindow(AnyWindowHandle);

impl Global for MainWindow {}

/// Done when the window opens.
pub fn set_main_window(handle: AnyWindowHandle, cx: &mut App) {
    cx.set_global(MainWindow(handle));
}

pub fn main_window(cx: &App) -> Option<AnyWindowHandle> {
    cx.try_global::<MainWindow>().map(|w| w.0)
}

/// Timers of the toasts a repeat replaces; dropping one stops it.
#[derive(Default)]
struct HideTimers(HashMap<SharedString, Task<()>>);

impl Global for HideTimers {}

/// Notification id type of Hub toasts.
struct HubToast;

/// Shows a toast in the main window after the current update.
pub fn show_toast(cx: &mut App, toast: Toast) {
    cx.defer(move |cx| {
        let Some(handle) = main_window(cx) else {
            log::warn!("toast before the window opened: {}", toast.message);
            return;
        };
        handle.update(cx, |_, window, cx| push_toast(window, cx, toast)).ok();
    });
}

/// Shows a toast in `window` and logs it.
pub(crate) fn push_toast(window: &mut Window, cx: &mut App, toast: Toast) {
    let plain = plain_text(&toast.message);
    let kind = match toast.kind {
        ToastKind::Error => {
            match &toast.details {
                Some(details) => log::error!("{plain} ({details})"),
                None => log::error!("{plain}"),
            }
            NotificationType::Error
        }
        ToastKind::Warning => {
            log::warn!("{plain}");
            NotificationType::Warning
        }
        ToastKind::Success => {
            log::info!("{plain}");
            NotificationType::Success
        }
        ToastKind::Info => {
            log::info!("{plain}");
            NotificationType::Info
        }
    };

    let repeat_key = toast.repeat_key();
    let key = repeat_key.clone().unwrap_or_else(|| {
        static COUNT: AtomicU64 = AtomicU64::new(0);
        format!("toast-{}", COUNT.fetch_add(1, Ordering::Relaxed)).into()
    });
    let mut note = Notification::new()
        .id1::<HubToast>(key.clone())
        .message(plain.clone())
        .locale_fonts()
        .line_height(relative(1.5))
        .autohide(false);
    if toast.kind == ToastKind::Error {
        let hub = cx.hub_theme();
        let (fill, text) = (hub.shade(Palette::Error, 500), hub.contrast_on(Palette::Error, 500));
        note = note
            .bg(fill)
            .border_color(fill)
            .text_color(text)
            .icon(Icon::new(IconName::CircleX).text_color(text));
        let details = toast.details.unwrap_or(plain);
        let action = toast.action;
        let copied = Rc::new(Cell::new(false));
        note = note.content(move |_, _, cx| error_actions(&details, action.as_ref(), &copied, cx));
    } else {
        note = note.with_type(kind);
    }
    window.push_notification(note, cx);

    if let Some(duration) = toast.duration {
        let hide = window.spawn(cx, async move |cx| {
            cx.background_executor().timer(duration).await;
            cx.update(|window, cx| window.remove_notification1::<HubToast>(key, cx))
                .ok();
        });
        match repeat_key {
            Some(key) => drop(cx.default_global::<HideTimers>().0.insert(key, hide)),
            None => hide.detach(),
        }
    }
}

/// Copy button and the optional action under an error message.
fn error_actions(
    details: &str,
    action: Option<&ToastAction>,
    copied: &Rc<Cell<bool>>,
    cx: &mut gpui_kit::Context<Notification>,
) -> AnyElement {
    let note = cx.entity().downgrade();
    let done = copied.get();
    let flag = copied.clone();
    let text = details.to_string();
    h_flex()
        .flex_wrap()
        .gap_2()
        .mt_2()
        .when_some(action, |row, action| {
            let run = action.run.clone();
            row.child(
                hub_button("toast-action", ButtonKind::Blue, cx)
                    .label(action.label.clone())
                    .on_click(move |_, window, cx| run(window, cx)),
            )
        })
        .child(
            hub_button("toast-copy", ButtonKind::Gray, cx)
                .icon(if done { IconName::CircleCheck } else { IconName::Copy })
                .label(if done { t("toast.copied") } else { t("toast.copy") })
                .on_click(move |_, _, cx| {
                    cx.write_to_clipboard(ClipboardItem::new_string(text.clone()));
                    flag.set(true);
                    note.update(cx, |_, cx| cx.notify()).ok();
                    let flag = flag.clone();
                    let note = note.clone();
                    cx.spawn(async move |cx: &mut AsyncApp| {
                        cx.background_executor().timer(Duration::from_millis(1500)).await;
                        flag.set(false);
                        note.update(cx, |_, cx| cx.notify()).ok();
                    })
                    .detach();
                }),
        )
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::{frame, open_blank};
    use gpui_kit as gpui;
    use gpui_kit::{TestAppContext, WindowHandle, component::Root, test::TestWindowExt as _};

    fn shown(cx: &mut TestAppContext, handle: WindowHandle<Root>) -> usize {
        frame(cx, handle, |window, cx| window.notifications(cx).len())
    }

    #[gpui::test]
    fn error_toasts_copy_their_details(cx: &mut TestAppContext) {
        let handle = open_blank(cx);
        cx.update(|cx| show_toast(cx, Toast::error("Failed<br>badly").details("raw details")));
        frame(cx, handle, |window, cx| {
            assert!(window.find("notification").visible());
            window.click("toast-copy", cx);
            let copied = cx.read_from_clipboard().and_then(|item| item.text());
            assert_eq!(copied.as_deref(), Some("raw details"));
        });
    }

    #[gpui::test]
    fn timed_toasts_go_away(cx: &mut TestAppContext) {
        let handle = open_blank(cx);
        cx.update(|cx| show_toast(cx, Toast::success("done")));
        assert_eq!(shown(cx, handle), 1);
        cx.executor().advance_clock(Duration::from_secs(5));
        cx.run_until_parked();
        assert_eq!(shown(cx, handle), 0);
    }

    #[gpui::test]
    fn a_repeat_replaces_errors_and_restarts_warnings(cx: &mut TestAppContext) {
        let handle = open_blank(cx);
        for _ in 0..2 {
            cx.update(|cx| {
                show_toast(cx, Toast::error("same"));
                show_toast(cx, Toast::warning("same"));
                show_toast(cx, Toast::success("same"));
            });
            cx.executor().advance_clock(Duration::from_secs(3));
            cx.run_until_parked();
        }
        // the first success timed out
        assert_eq!(shown(cx, handle), 3);
        // past the first warning's time, not the second's
        cx.executor().advance_clock(Duration::from_secs(2));
        cx.run_until_parked();
        assert_eq!(shown(cx, handle), 2);
        cx.executor().advance_clock(Duration::from_secs(4));
        cx.run_until_parked();
        assert_eq!(shown(cx, handle), 1);
    }
}
