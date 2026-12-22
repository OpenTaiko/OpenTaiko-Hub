//! Documentation of the selected instance: opened in the browser.

use std::path::PathBuf;

use gpui_kit::{
    AnyElement, Context, FontWeight, InteractiveElement as _, IntoElement, ParentElement as _, Render, Styled as _,
    Subscription, Task, TestSupportExt as _, Window,
    assets::IconName,
    component::{skeleton::Skeleton, v_flex},
    div,
};
use hub_core::game::{docs_index, open_docs};

use crate::{
    components::{ButtonKind, card, icon_button, show_toast},
    errors::error_toast,
    i18n::t,
    instances::InstanceStore,
    runtime,
    state::backend,
    theme::HubThemeExt as _,
};

/// What the selected instance ships.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DocsState {
    /// no instance selected
    Empty,
    Loading,
    Missing,
    /// the instance folder with docs
    Found(PathBuf),
}

pub struct DocsPage {
    state: DocsState,
    instance_id: Option<String>,
    task: Option<Task<()>>,
    opening: Option<Task<()>>,
    _subscription: Subscription,
}

impl DocsPage {
    pub fn new(_window: &mut Window, cx: &mut Context<Self>) -> Self {
        let subscription = cx.observe(&InstanceStore::global(cx), |this, _, cx| this.instance_changed(cx));
        let mut page = Self {
            state: DocsState::Empty,
            instance_id: None,
            task: None,
            opening: None,
            _subscription: subscription,
        };
        page.instance_changed(cx);
        page
    }

    /// Checks again only when another instance is selected.
    fn instance_changed(&mut self, cx: &mut Context<Self>) {
        let id = InstanceStore::global(cx).read(cx).active_id().map(String::from);
        if id.is_none() || id == self.instance_id {
            return;
        }
        self.instance_id = id;
        self.refresh(cx);
    }

    /// Looks for the selected instance's docs.
    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        let Some(instance) = InstanceStore::active_instance(cx) else {
            return;
        };
        self.state = DocsState::Loading;
        cx.notify();
        let guard = backend(cx).guard.clone();
        let dir = instance.dir();
        let id = instance.id.clone();
        self.task = Some(runtime::spawn_on(
            cx,
            runtime::run_blocking(move || Ok(docs_index(&guard, &dir)?.map(|_| dir))),
            move |this, out, cx| {
                // an answer for an instance no longer selected
                if this.instance_id.as_deref() != Some(id.as_str()) {
                    return;
                }
                let found = runtime::settled(out).unwrap_or_else(|error| {
                    log::error!("Failed to find the docs: {error}");
                    None
                });
                this.state = found.map_or(DocsState::Missing, DocsState::Found);
                cx.notify();
            },
        ));
    }

    fn open(&mut self, cx: &mut Context<Self>) {
        let DocsState::Found(dir) = &self.state else {
            return;
        };
        let guard = backend(cx).guard.clone();
        self.opening = Some(runtime::spawn_on(cx, open_docs(guard, dir.clone()), |this, out, cx| {
            if let Err(error) = runtime::settled(out) {
                log::error!("Failed to open the docs: {error}");
                show_toast(cx, error_toast("docs.open_failed", &error));
                // gone since the check
                this.refresh(cx);
            }
        }));
    }

    fn body(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let hub = cx.hub_theme();
        match &self.state {
            DocsState::Empty => None,
            DocsState::Loading => Some(Skeleton::new().w_full().h_24().into_any_element()),
            DocsState::Missing => Some(
                card(cx)
                    .id("docs-missing")
                    .w_full()
                    .p_4()
                    .flex()
                    .flex_col()
                    .gap_4()
                    .child(div().font_weight(FontWeight::BOLD).child(t("docs.not_found")))
                    .child(div().text_color(hub.text_muted()).child(t("docs.not_found_hint")))
                    .test_support()
                    .into_any_element(),
            ),
            DocsState::Found(_) => Some(
                card(cx)
                    .w_full()
                    .p_4()
                    .flex()
                    .flex_col()
                    .items_start()
                    .gap_4()
                    .child(div().child(t("docs.open_hint")))
                    .child(
                        icon_button("docs-open", ButtonKind::Blue, IconName::BookOpen, "docs.open", cx)
                            .on_click(cx.listener(|this, _, _, cx| this.open(cx))),
                    )
                    .into_any_element(),
            ),
        }
    }
}

impl Render for DocsPage {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        v_flex()
            .id("page-docs")
            .w_full()
            .gap_4()
            .children(self.body(cx))
            .test_support()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::{attach_game, base_dir, frame, wait_until};
    use gpui_kit as gpui;
    use gpui_kit::{AppContext as _, Entity, TestAppContext, test::TestWindowExt as _};

    fn state(cx: &mut TestAppContext, page: &Entity<DocsPage>) -> DocsState {
        page.read_with(cx, |p, _| p.state.clone())
    }

    #[gpui::test]
    fn missing_then_found_docs(cx: &mut TestAppContext) {
        let (handle, page) = crate::test_support::open_window(cx, |window, cx| cx.new(|cx| DocsPage::new(window, cx)));
        assert_eq!(state(cx, &page), DocsState::Empty);

        let root = base_dir(cx);
        let plain = root.join("games").join("Plain");
        attach_game(cx, &plain, None);
        wait_until(cx, |cx| state(cx, &page) == DocsState::Missing);
        frame(cx, handle, |window, _| {
            assert!(window.find("docs-missing").visible());
        });

        let documented = root.join("games").join("Documented");
        std::fs::create_dir_all(documented.join("docs")).unwrap();
        std::fs::write(documented.join("docs").join("index.html"), "<html></html>").unwrap();
        attach_game(cx, &documented, None);
        wait_until(cx, |cx| matches!(state(cx, &page), DocsState::Found(_)));
        frame(cx, handle, |window, _| {
            assert!(window.find("docs-open").visible());
        });

        // gone since the check: toast, then missing
        std::fs::remove_file(documented.join("docs").join("index.html")).unwrap();
        page.update(cx, |p, cx| p.open(cx));
        wait_until(cx, |cx| state(cx, &page) == DocsState::Missing);
        frame(cx, handle, |window, _| {
            assert!(window.find("notification").visible());
        });
    }
}
