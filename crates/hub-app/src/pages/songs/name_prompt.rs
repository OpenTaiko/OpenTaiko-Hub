//! Name prompt dialog.

use std::{collections::HashSet, rc::Rc};

use gpui_kit::{
    App, AppContext as _, Context, Entity, InteractiveElement as _, IntoElement, ParentElement as _, Render,
    SharedString, Styled as _, Subscription, TestSupportExt as _, Window,
    component::{
        Disableable as _, WindowExt as _, h_flex,
        input::{Input, InputEvent, InputState},
        v_flex,
    },
    div, px,
};

use crate::{
    components::{ButtonKind, dialog::hub_dialog, hub_button},
    i18n::{t, t_args},
    theme::HubThemeExt as _,
};

/// The trimmed name when it can be used: not empty and not taken.
pub fn usable_name(value: &str, taken: &HashSet<String>) -> Option<String> {
    let trimmed = value.trim();
    (!trimmed.is_empty() && !taken.contains(&trimmed.to_lowercase())).then(|| trimmed.to_string())
}

type OnSubmit = Rc<dyn Fn(String, &mut Window, &mut App)>;

pub struct NamePromptView {
    /// lower-cased names already used at this level
    taken: HashSet<String>,
    input: Entity<InputState>,
    on_submit: OnSubmit,
    _subscription: Subscription,
}

/// Asks for the name of a new folder; `on_submit` gets the trimmed name after close.
pub fn open_name_prompt(
    window: &mut Window,
    cx: &mut App,
    taken: HashSet<String>,
    on_submit: impl Fn(String, &mut Window, &mut App) + 'static,
) -> Entity<NamePromptView> {
    let view = cx.new(|cx| NamePromptView::new(taken, Rc::new(on_submit), window, cx));
    let body = view.clone();
    window.open_dialog(cx, move |dialog, _, cx| {
        hub_dialog(dialog, t("songs.folder.new_folder"), 416., cx)
            .child(body.clone())
            .footer(footer(&body, cx))
    });
    let input = view.read(cx).input.clone();
    input.update(cx, |state, cx| state.focus(window, cx));
    view
}

fn footer(view: &Entity<NamePromptView>, cx: &App) -> impl IntoElement + use<> {
    let valid = view.read(cx).name(cx).is_some();
    let view = view.clone();
    h_flex()
        .w_full()
        .justify_end()
        .gap(px(6.))
        .child(
            hub_button("name-cancel", ButtonKind::Gray, cx)
                .label(t("common.cancel"))
                .on_click(|_, window, cx| window.close_dialog(cx)),
        )
        .child(
            hub_button("name-confirm", ButtonKind::Green, cx)
                .label(t("songs.folder.create"))
                .disabled(!valid)
                .on_click(move |_, window, cx| view.update(cx, |view, cx| view.submit(window, cx))),
        )
}

impl NamePromptView {
    fn new(taken: HashSet<String>, on_submit: OnSubmit, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let input = cx.new(|cx| InputState::new(window, cx).placeholder(t("songs.folder.new_placeholder")));
        let subscription =
            cx.subscribe_in(
                &input,
                window,
                |this: &mut Self, _, event: &InputEvent, window, cx| match event {
                    InputEvent::PressEnter { .. } => this.submit(window, cx),
                    InputEvent::Change => cx.notify(),
                    _ => {}
                },
            );
        Self {
            taken,
            input,
            on_submit,
            _subscription: subscription,
        }
    }

    pub fn name(&self, cx: &App) -> Option<String> {
        usable_name(&self.input.read(cx).value(), &self.taken)
    }

    /// Closes the dialog and hands over the name; nothing when it cannot be used.
    pub fn submit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(name) = self.name(cx) else {
            return;
        };
        window.close_dialog(cx);
        let on_submit = self.on_submit.clone();
        window.defer(cx, move |window, cx| on_submit(name, window, cx));
    }
}

impl Render for NamePromptView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let value = self.input.read(cx).value();
        let name = value.trim();
        let note = if name.is_empty() || self.name(cx).is_some() {
            SharedString::default()
        } else {
            t_args("songs.folder.name_taken", &[("name", name.into())])
        };
        v_flex()
            .id("name-prompt")
            .gap(px(8.))
            .child(
                v_flex()
                    .gap(px(4.))
                    .child(
                        div()
                            .text_size(px(12.5))
                            .opacity(0.75)
                            .child(t("songs.folder.new_prompt")),
                    )
                    .child(div().id("name-input").child(Input::new(&self.input)).test_support()),
            )
            .child(
                // reserved with or without a message: the buttons stay put
                div()
                    .id("name-note")
                    .min_h(px(18.))
                    .text_size(px(12.))
                    .text_color(cx.hub_theme().error_text())
                    .child(note)
                    .test_support(),
            )
            .test_support()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::frame;
    use gpui_kit as gpui;
    use gpui_kit::{TestAppContext, test::TestWindowExt as _};
    use std::cell::RefCell;

    fn taken() -> HashSet<String> {
        HashSet::from(["pop".to_string(), "my charts".to_string()])
    }

    #[test]
    fn names_are_trimmed_and_checked_case_blind() {
        assert_eq!(usable_name("  New  ", &taken()).as_deref(), Some("New"));
        assert_eq!(usable_name("   ", &taken()), None);
        assert_eq!(usable_name("POP", &taken()), None);
        assert_eq!(usable_name(" My Charts ", &taken()), None);
    }

    #[gpui::test]
    fn confirm_hands_over_a_free_name_only(cx: &mut TestAppContext) {
        let handle = crate::test_support::open_blank(cx);
        let names = Rc::new(RefCell::new(Vec::new()));
        let sink = names.clone();
        let view = cx
            .update_window(handle.into(), |_, window, cx| {
                open_name_prompt(window, cx, taken(), move |name, _, _| sink.borrow_mut().push(name))
            })
            .unwrap();
        let input = view.read_with(cx, |v, _| v.input.clone());
        cx.update_window(handle.into(), |_, window, cx| {
            input.update(cx, |s, cx| s.set_value("pop", window, cx));
            window.render_frame(cx);
            assert!(window.find("name-prompt").visible());
            view.update(cx, |v, cx| v.submit(window, cx));
        })
        .unwrap();
        cx.run_until_parked();
        assert!(names.borrow().is_empty());

        cx.update_window(handle.into(), |_, window, cx| {
            input.update(cx, |s, cx| s.set_value("  Rock ", window, cx));
            window.render_frame(cx);
            window.click("name-confirm", cx);
        })
        .unwrap();
        cx.run_until_parked();
        assert_eq!(names.borrow().as_slice(), ["Rock"]);
    }

    #[gpui::test]
    fn enter_uses_the_name_and_closes_only_this_dialog(cx: &mut TestAppContext) {
        let handle = crate::test_support::open_blank(cx);
        let names = Rc::new(RefCell::new(Vec::new()));
        let sink = names.clone();
        let view = frame(cx, handle, |window, cx| {
            window.open_dialog(cx, |dialog, _, _| {
                dialog.child(div().id("below").size_4().test_support())
            });
            open_name_prompt(window, cx, taken(), move |name, _, _| sink.borrow_mut().push(name))
        });
        let input = view.read_with(cx, |v, _| v.input.clone());
        let mut enter = |name: &str| {
            frame(cx, handle, |window, cx| {
                input.update(cx, |s, cx| {
                    s.set_value(name, window, cx);
                    s.focus(window, cx);
                })
            });
            frame(cx, handle, |window, cx| window.press("enter", cx));
            cx.run_until_parked();
            frame(cx, handle, |window, _| {
                (
                    window.try_find("name-prompt").is_some(),
                    window.try_find("below").is_some(),
                )
            })
        };
        // taken: stays open
        assert_eq!(enter("pop"), (true, true));
        assert_eq!(enter("Rock"), (false, true));
        assert_eq!(names.borrow().as_slice(), ["Rock"]);
    }
}
