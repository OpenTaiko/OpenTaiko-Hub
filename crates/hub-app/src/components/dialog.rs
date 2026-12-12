//! Confirmation dialog on the component dialog layer.

use std::{cell::RefCell, rc::Rc};

use gpui_kit::{
    App, ParentElement as _, SharedString, Styled as _, Window,
    component::{WindowExt as _, h_flex},
    div,
};

use crate::{
    components::{
        WindowCallback,
        button::{ButtonKind, hub_button},
    },
    i18n::LocaleFonts as _,
};

/// Texts of a confirmation dialog; `danger` paints the confirm button red.
#[derive(Clone, Debug)]
pub struct Confirm {
    pub title: SharedString,
    pub message: SharedString,
    pub confirm_label: SharedString,
    pub cancel_label: SharedString,
    pub danger: bool,
}

/// Opens a confirmation dialog; `on_confirm` runs after it closes on confirm.
pub fn confirm(
    window: &mut Window,
    cx: &mut App,
    texts: Confirm,
    on_confirm: impl Fn(&mut Window, &mut App) + 'static,
) {
    confirm_then(window, cx, texts, on_confirm, || {});
}

/// Runs its callback once: on the first [`Once::fire`] or when dropped.
struct Once(RefCell<Option<Box<dyn FnOnce()>>>);

impl Once {
    fn fire(&self) {
        if let Some(run) = self.0.borrow_mut().take() {
            run();
        }
    }
}

impl Drop for Once {
    fn drop(&mut self) {
        self.fire();
    }
}

/// [`confirm`], and `on_gone` once the dialog is answered or dismissed, either way.
pub fn confirm_then(
    window: &mut Window,
    cx: &mut App,
    texts: Confirm,
    on_confirm: impl Fn(&mut Window, &mut App) + 'static,
    on_gone: impl FnOnce() + 'static,
) {
    let on_confirm: WindowCallback = Rc::new(on_confirm);
    // also fired when the dialog is dropped (escape, backdrop)
    let gone = Rc::new(Once(RefCell::new(Some(Box::new(on_gone)))));
    window.open_dialog(cx, move |dialog, _, cx| {
        let (gone_close, gone_cancel, gone_ok, gone_key) = (gone.clone(), gone.clone(), gone.clone(), gone.clone());
        let confirm_kind = if texts.danger {
            ButtonKind::Red
        } else {
            ButtonKind::Blue
        };
        let ok = on_confirm.clone();
        let on_key_ok = on_confirm.clone();
        dialog
            .locale_fonts()
            .title(texts.title.clone())
            .w(gpui_kit::px(480.))
            .child(div().text_sm().child(texts.message.clone()))
            .on_ok(move |_, window, cx| {
                gone_key.fire();
                // after the dialog closes
                let run = on_key_ok.clone();
                window.defer(cx, move |window, cx| run(window, cx));
                true
            })
            .on_close(move |_, _, _| gone_close.fire())
            .footer(
                h_flex()
                    .w_full()
                    .justify_end()
                    .gap_2()
                    .child(
                        hub_button("dialog-cancel", ButtonKind::Gray, cx)
                            .label(texts.cancel_label.clone())
                            .on_click(move |_, window, cx| {
                                gone_cancel.fire();
                                window.close_dialog(cx);
                            }),
                    )
                    .child(
                        hub_button("dialog-confirm", confirm_kind, cx)
                            .label(texts.confirm_label.clone())
                            .on_click(move |_, window, cx| {
                                gone_ok.fire();
                                window.close_dialog(cx);
                                let run = ok.clone();
                                window.defer(cx, move |window, cx| run(window, cx));
                            }),
                    ),
            )
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui_kit as gpui;
    use gpui_kit::{AppContext as _, TestAppContext, test::TestWindowExt as _};
    use std::cell::Cell;

    fn texts() -> Confirm {
        Confirm {
            title: "t".into(),
            message: "m".into(),
            confirm_label: "yes".into(),
            cancel_label: "no".into(),
            danger: true,
        }
    }

    fn open_and_click(cx: &mut TestAppContext, button: &'static str) -> usize {
        let handle = crate::test_support::open_blank(cx);
        let hits = Rc::new(Cell::new(0));
        let counter = hits.clone();
        cx.update_window(handle.into(), |_, window, cx| {
            confirm(window, cx, texts(), move |_, _| counter.set(counter.get() + 1));
        })
        .unwrap();
        cx.update_window(handle.into(), |_, window, cx| {
            window.render_frame(cx);
            assert!(window.find("dialog").visible());
            window.click(button, cx);
        })
        .unwrap();
        cx.run_until_parked();
        hits.get()
    }

    #[gpui::test]
    fn cancel_runs_nothing(cx: &mut TestAppContext) {
        assert_eq!(open_and_click(cx, "dialog-cancel"), 0);
    }

    #[gpui::test]
    fn confirm_runs_once(cx: &mut TestAppContext) {
        assert_eq!(open_and_click(cx, "dialog-confirm"), 1);
    }

    #[gpui::test]
    fn gone_runs_once_however_the_dialog_closes(cx: &mut TestAppContext) {
        let handle = crate::test_support::open_blank(cx);
        for close in ["dialog-cancel", "dialog-confirm", ""] {
            let gone = Rc::new(Cell::new(0));
            let count = gone.clone();
            cx.update_window(handle.into(), |_, window, cx| {
                confirm_then(window, cx, texts(), |_, _| {}, move || count.set(count.get() + 1));
                window.render_frame(cx);
                if close.is_empty() {
                    window.close_dialog(cx);
                } else {
                    window.click(close, cx);
                }
            })
            .unwrap();
            cx.run_until_parked();
            cx.update_window(handle.into(), |_, window, cx| window.render_frame(cx))
                .unwrap();
            cx.run_until_parked();
            assert_eq!(gone.get(), 1, "{close}");
        }
    }
}
