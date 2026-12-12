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
    components::{ButtonKind, hub_button},
    i18n::{LocaleFonts as _, t, t_args},
    theme::HubThemeExt as _,
};

/// Texts and taken names of a prompt.
#[derive(Clone, Debug, Default)]
pub struct NamePrompt {
    pub title: SharedString,
    pub label: SharedString,
    pub placeholder: SharedString,
    /// label of the confirm button
    pub confirm: SharedString,
    /// lower-cased names that already exist at this level
    pub taken: HashSet<String>,
}

/// The trimmed name when it can be used: not empty and not taken.
pub fn usable_name(value: &str, taken: &HashSet<String>) -> Option<String> {
    let trimmed = value.trim();
    (!trimmed.is_empty() && !taken.contains(&trimmed.to_lowercase())).then(|| trimmed.to_string())
}

/// The name clashes with one in `taken`.
fn clashes(value: &str, taken: &HashSet<String>) -> bool {
    let trimmed = value.trim();
    !trimmed.is_empty() && taken.contains(&trimmed.to_lowercase())
}

type OnSubmit = Rc<dyn Fn(String, &mut Window, &mut App)>;

/// The prompt's body inside the dialog.
pub struct NamePromptView {
    prompt: NamePrompt,
    input: Entity<InputState>,
    on_submit: OnSubmit,
    _subscription: Subscription,
}

/// Opens the prompt; `on_submit` gets the trimmed name after close.
pub fn open_name_prompt(
    window: &mut Window,
    cx: &mut App,
    prompt: NamePrompt,
    on_submit: impl Fn(String, &mut Window, &mut App) + 'static,
) -> Entity<NamePromptView> {
    let on_submit: OnSubmit = Rc::new(on_submit);
    let view = cx.new(|cx| NamePromptView::new(prompt, on_submit, window, cx));
    let body = view.clone();
    let title = view.read(cx).prompt.title.clone();
    window.open_dialog(cx, move |dialog, _, cx| {
        let footer = body.read(cx).footer(cx);
        dialog
            .locale_fonts()
            .title(title.clone())
            .w(px(416.))
            .child(body.clone())
            .footer(footer)
    });
    let input = view.read(cx).input.clone();
    input.update(cx, |state, cx| state.focus(window, cx));
    view
}

impl NamePromptView {
    fn new(prompt: NamePrompt, on_submit: OnSubmit, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let placeholder = prompt.placeholder.clone();
        let input = cx.new(|cx| InputState::new(window, cx).placeholder(placeholder));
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
            prompt,
            input,
            on_submit,
            _subscription: subscription,
        }
    }

    /// The typed name when it can be used.
    pub fn name(&self, cx: &App) -> Option<String> {
        usable_name(&self.input.read(cx).value(), &self.prompt.taken)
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

    fn footer(&self, cx: &App) -> impl IntoElement + use<> {
        let valid = self.name(cx).is_some();
        let confirm = self.prompt.confirm.clone();
        let input = self.input.clone();
        let taken = self.prompt.taken.clone();
        let on_submit = self.on_submit.clone();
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
                    .label(confirm)
                    .disabled(!valid)
                    .on_click(move |_, window, cx| {
                        let Some(name) = usable_name(&input.read(cx).value(), &taken) else {
                            return;
                        };
                        window.close_dialog(cx);
                        let on_submit = on_submit.clone();
                        window.defer(cx, move |window, cx| on_submit(name, window, cx));
                    }),
            )
    }
}

impl Render for NamePromptView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let value = self.input.read(cx).value();
        let clash = clashes(&value, &self.prompt.taken);
        let note = if clash {
            t_args("songs.folder.name_taken", &[("name", value.trim().into())])
        } else {
            SharedString::default()
        };
        v_flex()
            .id("name-prompt")
            .gap(px(8.))
            .child(
                v_flex()
                    .gap(px(4.))
                    .child(div().text_size(px(12.5)).opacity(0.75).child(self.prompt.label.clone()))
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
        assert!(clashes(" My Charts ", &taken()));
        assert!(!clashes("", &taken()));
    }

    #[gpui::test]
    fn confirm_hands_over_a_free_name_only(cx: &mut TestAppContext) {
        let handle = crate::test_support::open_blank(cx);
        let names = Rc::new(RefCell::new(Vec::new()));
        let sink = names.clone();
        let view = cx
            .update_window(handle.into(), |_, window, cx| {
                open_name_prompt(
                    window,
                    cx,
                    NamePrompt {
                        title: "New folder".into(),
                        label: "Name".into(),
                        placeholder: "".into(),
                        confirm: "Create".into(),
                        taken: taken(),
                    },
                    move |name, _, _| sink.borrow_mut().push(name),
                )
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
}
