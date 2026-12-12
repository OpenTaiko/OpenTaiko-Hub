//! Toasts on the component notification layer, bottom centre.

use std::{
    cell::{Cell, RefCell},
    collections::HashMap,
    path::PathBuf,
    rc::Rc,
    time::Duration,
};

use gpui_kit::{
    AnyElement, AnyWindowHandle, App, AsyncApp, ClipboardItem, Global, IntoElement as _, ParentElement as _,
    SharedString, Styled as _, Window,
    component::{
        IconName, WindowExt as _, h_flex,
        notification::{Notification, NotificationType},
    },
    prelude::FluentBuilder as _,
};

use crate::{
    components::{
        WindowCallback,
        button::{ButtonKind, hub_button},
    },
    i18n::{LocaleFonts as _, plain_text, t},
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
    pub label: SharedString,
    pub run: WindowCallback,
}

impl ToastAction {
    pub fn new(label: impl Into<SharedString>, run: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        Self {
            label: label.into(),
            run: Rc::new(run),
        }
    }

    /// Opens the log folder set with [`set_log_folder`].
    pub fn open_log_folder() -> Self {
        Self::new(t("toast.open_logs"), |_, cx| {
            if let Some(folder) = cx.try_global::<LogFolder>().and_then(|f| f.0.clone()) {
                crate::components::instance_bar::open_folder(folder, cx);
            }
        })
    }
}

/// A toast to show; build with [`Toast::info`] ... and the setters.
#[derive(Clone)]
pub struct Toast {
    kind: ToastKind,
    message: SharedString,
    duration: Option<Duration>,
    details: Option<String>,
    action: Option<ToastAction>,
    key: Option<SharedString>,
}

impl Toast {
    fn new(kind: ToastKind, message: impl Into<SharedString>) -> Self {
        Self {
            kind,
            message: message.into(),
            duration: Some(Duration::from_secs(5)),
            details: None,
            action: None,
            key: None,
        }
    }

    /// Shown 5 s unless changed.
    pub fn info(message: impl Into<SharedString>) -> Self {
        Self::new(ToastKind::Info, message)
    }

    /// Shown 4 s.
    pub fn success(message: impl Into<SharedString>) -> Self {
        Self::new(ToastKind::Success, message).duration(Duration::from_secs(4))
    }

    /// Shown 6 s.
    pub fn warning(message: impl Into<SharedString>) -> Self {
        Self::new(ToastKind::Warning, message).duration(Duration::from_secs(6))
    }

    /// Stays until dismissed, with a copy button for its details.
    pub fn error(message: impl Into<SharedString>) -> Self {
        Self::new(ToastKind::Error, message).sticky()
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

    /// An extra button (errors).
    pub fn action(mut self, action: ToastAction) -> Self {
        self.action = Some(action);
        self
    }

    /// A toast pushed again with the same key replaces the one shown.
    pub fn key(mut self, key: impl Into<SharedString>) -> Self {
        self.key = Some(key.into());
        self
    }
}

/// Folder the "open log folder" action opens; set by startup.
#[derive(Default)]
pub struct LogFolder(pub Option<PathBuf>);

impl Global for LogFolder {}

/// Sets the folder [`ToastAction::open_log_folder`] opens.
pub fn set_log_folder(folder: PathBuf, cx: &mut App) {
    cx.set_global(LogFolder(Some(folder)));
}

/// The window toasts go to when no window is at hand.
struct MainWindow(AnyWindowHandle);

impl Global for MainWindow {}

/// Sets the window [`push_toast_later`] uses; done when the window opens.
pub fn set_main_window(handle: AnyWindowHandle, cx: &mut App) {
    cx.set_global(MainWindow(handle));
}

/// The main window, once it opened.
pub fn main_window(cx: &App) -> Option<AnyWindowHandle> {
    cx.try_global::<MainWindow>().map(|w| w.0)
}

/// Toasts on screen per message, so a repeat replaces instead of stacking.
#[derive(Default)]
struct Shown {
    errors: HashMap<String, SharedString>,
    warnings: HashMap<String, SharedString>,
    count: u64,
}

thread_local! {
    static SHOWN: RefCell<Shown> = RefCell::new(Shown::default());
}

/// Notification id type of Hub toasts.
struct HubToast;

/// Short stable key of a message (FNV-1a, base 36).
fn message_key(message: &str) -> String {
    let mut hash: u32 = 0x811c9dc5;
    for unit in message.encode_utf16() {
        hash = (hash ^ unit as u32).wrapping_mul(0x01000193);
    }
    let mut n = hash;
    let mut digits = Vec::new();
    loop {
        digits.push(std::char::from_digit(n % 36, 36).unwrap_or('0'));
        n /= 36;
        if n == 0 {
            break;
        }
    }
    digits.iter().rev().collect()
}

/// The notification key for a toast, and the key it replaces.
fn assign_key(toast: &Toast) -> (SharedString, Option<SharedString>) {
    if let Some(key) = &toast.key {
        return (key.clone(), None);
    }
    let message = toast.message.to_string();
    SHOWN.with_borrow_mut(|shown| {
        shown.count += 1;
        let fresh: SharedString = format!("{}-{}", message_key(&message), shown.count).into();
        match toast.kind {
            // same error again: update the toast shown
            ToastKind::Error => {
                let key = shown.errors.entry(message).or_insert(fresh).clone();
                (key, None)
            }
            // same warning again: a new toast with its full time
            ToastKind::Warning => {
                let old = shown.warnings.insert(message, fresh.clone());
                (fresh, old)
            }
            _ => (fresh, None),
        }
    })
}

fn forget(kind: ToastKind, message: &str, key: &SharedString) {
    SHOWN.with_borrow_mut(|shown| {
        let map = match kind {
            ToastKind::Error => &mut shown.errors,
            ToastKind::Warning => &mut shown.warnings,
            _ => return,
        };
        if map.get(message) == Some(key) {
            map.remove(message);
        }
    });
}

/// Shows a toast in `window` and logs errors and warnings.
pub fn push_toast(window: &mut Window, cx: &mut App, toast: Toast) {
    let plain = plain_text(&toast.message);
    match toast.kind {
        ToastKind::Error => match &toast.details {
            Some(details) => log::error!("{plain} ({details})"),
            None => log::error!("{plain}"),
        },
        ToastKind::Warning => log::warn!("{plain}"),
        _ => log::info!("{plain}"),
    }

    let (key, replaced) = assign_key(&toast);
    if let Some(old) = replaced {
        window.remove_notification1::<HubToast>(old, cx);
    }

    let kind = toast.kind;
    let message = toast.message.to_string();
    let forget_key = key.clone();
    let mut note = Notification::new()
        .id1::<HubToast>(key.clone())
        .with_type(match kind {
            ToastKind::Info => NotificationType::Info,
            ToastKind::Success => NotificationType::Success,
            ToastKind::Warning => NotificationType::Warning,
            ToastKind::Error => NotificationType::Error,
        })
        .message(plain.clone())
        .locale_fonts()
        .autohide(false)
        .on_close(move |_, _| forget(kind, &message, &forget_key));

    if kind == ToastKind::Error {
        let details = toast.details.clone().unwrap_or(plain);
        let action = toast.action.clone();
        let copied = Rc::new(Cell::new(false));
        note = note.content(move |_, _, cx| error_actions(&details, action.as_ref(), &copied, cx));
    }
    window.push_notification(note, cx);

    if let Some(duration) = toast.duration {
        window
            .spawn(cx, async move |cx| {
                cx.background_executor().timer(duration).await;
                cx.update(|window, cx| window.remove_notification1::<HubToast>(key, cx))
                    .ok();
            })
            .detach();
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

/// Shows a toast in the main window after the current update; no window needed.
pub fn push_toast_later(cx: &mut App, toast: Toast) {
    cx.defer(move |cx| {
        let Some(handle) = main_window(cx) else {
            log::warn!("toast before the window opened: {}", toast.message);
            return;
        };
        handle.update(cx, |_, window, cx| push_toast(window, cx, toast)).ok();
    });
}

/// Error toast (`TriggerError`): stays, logs, copy button for `details`.
pub fn toast_error(window: &mut Window, cx: &mut App, message: impl Into<SharedString>) {
    push_toast(window, cx, Toast::error(message));
}

/// Warning toast (`TriggerWarning`): 6 s, a repeat restarts it.
pub fn toast_warning(window: &mut Window, cx: &mut App, message: impl Into<SharedString>) {
    push_toast(window, cx, Toast::warning(message));
}

/// Success toast (`TriggerSuccess`): 4 s.
pub fn toast_success(window: &mut Window, cx: &mut App, message: impl Into<SharedString>) {
    push_toast(window, cx, Toast::success(message));
}

/// Info toast: 5 s.
pub fn toast_info(window: &mut Window, cx: &mut App, message: impl Into<SharedString>) {
    push_toast(window, cx, Toast::info(message));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn message_keys_are_stable_and_short() {
        assert_eq!(message_key("abc"), message_key("abc"));
        assert_ne!(message_key("abc"), message_key("abd"));
        assert!(
            message_key("a long message with spaces")
                .chars()
                .all(|c| c.is_ascii_alphanumeric())
        );
    }

    #[test]
    fn repeats_replace_or_restart() {
        let first = assign_key(&Toast::error("same"));
        let second = assign_key(&Toast::error("same"));
        assert_eq!(first.0, second.0);

        let w1 = assign_key(&Toast::warning("w"));
        let w2 = assign_key(&Toast::warning("w"));
        assert_ne!(w1.0, w2.0);
        assert_eq!(w2.1, Some(w1.0));

        forget(ToastKind::Error, "same", &first.0);
        let third = assign_key(&Toast::error("same"));
        assert_ne!(third.0, first.0);

        let keyed = assign_key(&Toast::info("x").key("hub-closing"));
        assert_eq!(keyed.0, "hub-closing");
    }
}

#[cfg(test)]
mod window_tests {
    use super::*;
    use gpui_kit as gpui;
    use gpui_kit::{AppContext as _, TestAppContext, test::TestWindowExt as _};

    #[gpui::test]
    fn error_toasts_copy_their_details(cx: &mut TestAppContext) {
        let handle = crate::test_support::open_blank(cx);
        cx.update_window(handle.into(), |_, window, cx| {
            push_toast(window, cx, Toast::error("Failed<br>badly").details("raw details"));
        })
        .unwrap();
        cx.update_window(handle.into(), |_, window, cx| {
            window.render_frame(cx);
            assert!(window.find("notification").visible());
            window.click("toast-copy", cx);
            let copied = cx.read_from_clipboard().and_then(|item| item.text());
            assert_eq!(copied.as_deref(), Some("raw details"));
        })
        .unwrap();
    }

    #[gpui::test]
    fn timed_toasts_go_away(cx: &mut TestAppContext) {
        let handle = crate::test_support::open_blank(cx);
        cx.update_window(handle.into(), |_, window, cx| {
            push_toast(window, cx, Toast::success("done"));
        })
        .unwrap();
        cx.update_window(handle.into(), |_, window, cx| {
            window.render_frame(cx);
            assert!(window.find("notification").visible());
        })
        .unwrap();
        cx.executor().advance_clock(Duration::from_secs(5));
        cx.run_until_parked();
        cx.update_window(handle.into(), |_, window, cx| {
            window.render_frame(cx);
            assert!(window.try_find("notification").is_none());
        })
        .unwrap();
    }
}
