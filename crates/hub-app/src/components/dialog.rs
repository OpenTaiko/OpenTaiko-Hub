//! Look of the dialogs, and the confirmation dialog.

use std::{cell::RefCell, rc::Rc};

use gpui_kit::{
    App, ParentElement as _, SharedString, Styled as _, Window,
    component::{WindowExt as _, dialog::Dialog, h_flex},
    div, px, relative,
};

use crate::{
    components::{
        WindowCallback,
        button::{ButtonKind, hub_button},
        card::h2,
    },
    i18n::LocaleFonts as _,
};

/// Look shared by every dialog; call it in the `open_dialog` builder.
pub fn hub_dialog(dialog: Dialog, title: impl Into<SharedString>, width: f32, cx: &App) -> Dialog {
    dialog
        .centered()
        .w(px(width))
        .locale_fonts()
        .line_height(relative(1.5))
        .title(h2(title, cx).mb_0())
        // enter goes to the focused control and closes nothing by itself
        .on_ok(|_, _, cx| {
            cx.propagate();
            false
        })
}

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
    // also fired when the dialog is dropped (another dialog's close may take this one)
    let gone = Rc::new(Once(RefCell::new(Some(Box::new(on_gone)))));
    window.open_dialog(cx, move |dialog, _, cx| {
        let (gone, cancelled, confirmed) = (gone.clone(), gone.clone(), gone.clone());
        let on_confirm = on_confirm.clone();
        let kind = if texts.danger {
            ButtonKind::Red
        } else {
            ButtonKind::Blue
        };
        hub_dialog(dialog, texts.title.clone(), 480., cx)
            .child(div().text_sm().child(texts.message.clone()))
            .on_close(move |_, _, _| gone.fire())
            .footer(
                h_flex()
                    .w_full()
                    .justify_end()
                    .gap_2()
                    .child(
                        hub_button("dialog-cancel", ButtonKind::Gray, cx)
                            .label(texts.cancel_label.clone())
                            .on_click(move |_, window, cx| {
                                cancelled.fire();
                                window.close_dialog(cx);
                            }),
                    )
                    .child(
                        hub_button("dialog-confirm", kind, cx)
                            .label(texts.confirm_label.clone())
                            .on_click(move |_, window, cx| {
                                confirmed.fire();
                                window.close_dialog(cx);
                                // runs after the dialog closes
                                let run = on_confirm.clone();
                                window.defer(cx, move |window, cx| run(window, cx));
                            }),
                    ),
            )
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::{frame, open_blank};
    use gpui_kit as gpui;
    use gpui_kit::{TestAppContext, test::TestWindowExt as _};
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
        let handle = open_blank(cx);
        let hits = Rc::new(Cell::new(0));
        let counter = hits.clone();
        frame(cx, handle, |window, cx| {
            confirm(window, cx, texts(), move |_, _| counter.set(counter.get() + 1));
        });
        frame(cx, handle, |window, cx| {
            assert!(window.find("dialog").visible());
            window.click(button, cx);
        });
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
        let handle = open_blank(cx);
        for close in ["dialog-cancel", "dialog-confirm", ""] {
            let gone = Rc::new(Cell::new(0));
            let count = gone.clone();
            frame(cx, handle, |window, cx| {
                confirm_then(window, cx, texts(), |_, _| {}, move || count.set(count.get() + 1));
            });
            frame(cx, handle, |window, cx| match close {
                "" => window.close_dialog(cx),
                button => window.click(button, cx),
            });
            frame(cx, handle, |_, _| {});
            assert_eq!(gone.get(), 1, "{close}");
        }
    }

    #[gpui::test]
    fn enter_presses_the_focused_button(cx: &mut TestAppContext) {
        let handle = open_blank(cx);
        for (button, confirmed) in [("dialog-cancel", 0), ("dialog-confirm", 1)] {
            let hits = Rc::new(Cell::new(0));
            let counter = hits.clone();
            frame(cx, handle, |window, cx| {
                confirm(window, cx, texts(), move |_, _| counter.set(counter.get() + 1));
            });
            // the first button takes the focus
            frame(cx, handle, |_, _| {});
            cx.run_until_parked();
            if button == "dialog-confirm" {
                frame(cx, handle, |window, cx| window.press("tab", cx));
            }
            frame(cx, handle, |window, cx| window.press("enter", cx));
            cx.run_until_parked();
            assert_eq!(hits.get(), confirmed, "{button}");
            frame(cx, handle, |window, _| {
                assert!(window.try_find("dialog").is_none(), "{button}")
            });
        }
    }
}
