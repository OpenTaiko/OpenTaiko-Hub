//! Documentation of the selected instance: opened in the browser.

use std::path::PathBuf;

use gpui_kit::{
    AnyElement, Context, FontWeight, InteractiveElement as _, IntoElement, ParentElement as _, Render, Styled as _,
    Subscription, Task, TestSupportExt as _, Window,
    assets::IconName,
    component::{skeleton::Skeleton, v_flex},
    div,
};
use hub_core::{
    Error,
    game::{docs_index, open_docs_async},
};

use crate::{
    components::{
        button::{ButtonKind, hub_button},
        card::card,
        toast::push_toast,
    },
    errors,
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
    Found(PathBuf),
}

pub struct DocsPage {
    state: DocsState,
    instance_id: Option<String>,
    task: Option<Task<()>>,
    opening: Option<Task<()>>,
    _subscription: Option<Subscription>,
}

impl DocsPage {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let subscription = InstanceStore::try_global(cx)
            .map(|store| cx.observe_in(&store, window, |this, _, _, cx| this.instance_changed(cx)));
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

    pub fn state(&self) -> &DocsState {
        &self.state
    }

    /// Checks again only when another instance is selected.
    fn instance_changed(&mut self, cx: &mut Context<Self>) {
        let id = InstanceStore::try_global(cx).and_then(|store| store.read(cx).active_id().map(String::from));
        if id.is_none() || id == self.instance_id {
            return;
        }
        self.instance_id = id;
        self.refresh(cx);
    }

    /// Looks for the selected instance's docs (`Refresh`).
    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        let Some(instance) = InstanceStore::try_global(cx).and_then(|store| store.read(cx).active().cloned()) else {
            return;
        };
        self.state = DocsState::Loading;
        cx.notify();
        let guard = backend(cx).guard.clone();
        let dir = instance.dir();
        let id = instance.id.clone();
        self.task = Some(runtime::spawn_on(
            cx,
            async move {
                tokio::task::spawn_blocking(move || docs_index(&guard, &dir))
                    .await
                    .map_err(|e| Error::from(e.to_string()))
                    .and_then(|found| found)
            },
            move |this, out, cx| {
                // an answer for an instance no longer selected
                if this.instance_id.as_deref() != Some(id.as_str()) {
                    return;
                }
                this.state = match out {
                    Ok(Ok(Some(index))) => DocsState::Found(index),
                    Ok(Ok(None)) => DocsState::Missing,
                    Ok(Err(error)) => {
                        log::error!("Failed to find the docs: {error}");
                        DocsState::Missing
                    }
                    Err(_) => DocsState::Missing,
                };
                cx.notify();
            },
        ));
    }

    fn open(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let DocsState::Found(index) = &self.state else {
            return;
        };
        let guard = backend(cx).guard.clone();
        self.opening = Some(runtime::spawn_on_window(
            window,
            cx,
            open_docs_async(guard, index.clone()),
            |this, out, window, cx| {
                let opened = out.unwrap_or_else(|panic| Err(Error::from(panic.to_string())));
                if let Err(error) = opened {
                    log::error!("Failed to open the docs: {error}");
                    push_toast(window, cx, errors::error_toast("docs.open_failed", &error));
                    // gone since the check
                    this.refresh(cx);
                }
            },
        ));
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
                        hub_button("docs-open", ButtonKind::Blue, cx)
                            .icon(IconName::BookOpen)
                            .label(t("docs.open"))
                            .on_click(cx.listener(|this, _, window, cx| this.open(window, cx))),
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
    use crate::test_support::{await_in, wait_until};
    use gpui_kit as gpui;
    use gpui_kit::{AppContext as _, Entity, TestAppContext, test::TestWindowExt as _};

    fn attach(cx: &mut TestAppContext, game: PathBuf) {
        let store = cx.update(|cx| InstanceStore::global(cx));
        let attach = store.update(cx, |s, cx| s.attach(game, None, cx));
        await_in(cx, attach).expect("attached");
    }

    fn base(cx: &mut TestAppContext) -> PathBuf {
        let config = cx.update(|cx| backend(cx).paths.config_dir.clone());
        config.parent().and_then(|p| p.parent()).unwrap().to_path_buf()
    }

    fn state(cx: &mut TestAppContext, page: &Entity<DocsPage>) -> DocsState {
        page.read_with(cx, |p, _| p.state().clone())
    }

    #[gpui::test]
    fn missing_then_found_docs(cx: &mut TestAppContext) {
        let (handle, page) = crate::test_support::open_window(cx, |window, cx| cx.new(|cx| DocsPage::new(window, cx)));
        assert_eq!(state(cx, &page), DocsState::Empty);

        let root = base(cx);
        let plain = root.join("games").join("Plain");
        std::fs::create_dir_all(&plain).unwrap();
        attach(cx, plain);
        wait_until(cx, |cx| state(cx, &page) == DocsState::Missing);
        cx.update_window(handle.into(), |_, window, cx| {
            window.render_frame(cx);
            assert!(window.find("docs-missing").visible());
        })
        .unwrap();

        let documented = root.join("games").join("Documented");
        std::fs::create_dir_all(documented.join("docs")).unwrap();
        std::fs::write(documented.join("docs").join("index.html"), "<html></html>").unwrap();
        attach(cx, documented.clone());
        wait_until(cx, |cx| matches!(state(cx, &page), DocsState::Found(_)));
        cx.update_window(handle.into(), |_, window, cx| {
            window.render_frame(cx);
            assert!(window.find("docs-open").visible());
        })
        .unwrap();

        // gone since the check: toast, then missing
        std::fs::remove_file(documented.join("docs").join("index.html")).unwrap();
        cx.update_window(handle.into(), |_, window, cx| {
            page.update(cx, |p, cx| p.open(window, cx))
        })
        .unwrap();
        wait_until(cx, |cx| state(cx, &page) == DocsState::Missing);
        cx.update_window(handle.into(), |_, window, cx| {
            window.render_frame(cx);
            assert!(window.find("notification").visible());
        })
        .unwrap();
    }
}
