//! Instance bar above Home.

use std::path::PathBuf;

use gpui_kit::{
    App, AppContext as _, AsyncApp, Context, Entity, FontWeight, InteractiveElement as _, IntoElement,
    ParentElement as _, Render, SharedString, Styled as _, Subscription, TestSupportExt as _, Window,
    assets::IconName,
    component::{
        Icon, IndexPath, Sizable as _, h_flex,
        select::{Select, SelectEvent, SelectItem, SelectState},
    },
    div,
    prelude::*,
    px,
};
use hub_core::{BuildChannel, Error, ExperimentalBuild, Instance};

use crate::{
    components::{
        badge::{BadgeTone, badge},
        button::{ButtonKind, hub_button},
        card::card,
        instance_manager::open_instance_manager,
        toast::push_toast_later,
    },
    errors::error_toast,
    i18n::t,
    instances::InstanceStore,
    runtime,
    state::Backend,
    theme::HubThemeExt as _,
};

/// One entry of the instance select.
#[derive(Clone, Debug, PartialEq)]
pub struct InstanceChoice {
    id: SharedString,
    name: SharedString,
}

impl SelectItem for InstanceChoice {
    type Value = SharedString;

    fn title(&self) -> SharedString {
        self.name.clone()
    }

    fn value(&self) -> &SharedString {
        &self.id
    }
}

/// The channel badge of an instance: tone and text.
pub fn channel_badge(instance: &Instance) -> (BadgeTone, SharedString) {
    match instance.channel {
        Some(BuildChannel::Stable) => (BadgeTone::Primary, t("instances.channel.stable")),
        Some(BuildChannel::Experimental) => {
            let label = match &instance.experimental {
                Some(ExperimentalBuild::Indev { label, .. }) | Some(ExperimentalBuild::Prerelease { label, .. })
                    if !label.is_empty() =>
                {
                    Some(SharedString::from(label.clone()))
                }
                _ => None,
            };
            (
                BadgeTone::Warning,
                label.unwrap_or_else(|| t("instances.channel.experimental")),
            )
        }
        None => (BadgeTone::Tonal, t("instances.channel.empty")),
    }
}

/// Opens an instance folder in the file manager.
pub fn open_instance_folder(instance: &Instance, cx: &mut App) {
    open_folder(instance.dir(), cx);
}

/// Opens a folder in the file manager off the UI thread; failures toast (`OpenFolder`).
pub fn open_folder(path: PathBuf, cx: &mut App) {
    let Some(backend) = cx.try_global::<Backend>() else {
        return;
    };
    let opening = runtime::spawn_detached(hub_core::game::open_folder_async(
        backend.guard.clone(),
        backend.log_dir.clone(),
        path.clone(),
    ));
    cx.spawn(async move |cx: &mut AsyncApp| {
        let opened = opening
            .await
            .unwrap_or_else(|error| Err(Error::from(error.to_string())));
        if let Err(error) = opened {
            log::error!("Could not open {}: {error}", path.display());
            let toast = error_toast("songs.error.open_folder", &error).details(format!("{}: {error}", path.display()));
            cx.update(|cx| push_toast_later(cx, toast));
        }
    })
    .detach();
}

/// Instance selector and its actions.
pub struct InstanceBar {
    select: Entity<SelectState<Vec<InstanceChoice>>>,
    choices: Vec<InstanceChoice>,
    _subscriptions: Vec<Subscription>,
}

impl InstanceBar {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let select = cx.new(|cx| SelectState::new(Vec::new(), None, window, cx));
        let mut subscriptions = vec![cx.subscribe_in(
            &select,
            window,
            |_, _, event: &SelectEvent<Vec<InstanceChoice>>, _, cx| {
                let SelectEvent::Confirm(Some(id)) = event else {
                    return;
                };
                let Some(store) = InstanceStore::try_global(cx) else {
                    return;
                };
                if store.read(cx).active_id() == Some(id.as_ref()) {
                    return;
                }
                let id = id.to_string();
                let saved = store.update(cx, |store, cx| store.set_active(&id, cx));
                cx.spawn(async move |_, _| {
                    if let Err(error) = saved.await {
                        log::error!("Could not save the instance list: {error}");
                    }
                })
                .detach();
            },
        )];
        if let Some(store) = InstanceStore::try_global(cx) {
            subscriptions.push(cx.observe_in(&store, window, |this, _, window, cx| this.sync(window, cx)));
        }
        let mut bar = Self {
            select,
            choices: Vec::new(),
            _subscriptions: subscriptions,
        };
        bar.sync(window, cx);
        bar
    }

    /// Mirrors the list and the selection into the select.
    fn sync(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(store) = InstanceStore::try_global(cx) else {
            return;
        };
        let (choices, active) = {
            let store = store.read(cx);
            let choices: Vec<InstanceChoice> = store
                .list()
                .iter()
                .map(|inst| InstanceChoice {
                    id: inst.id.clone().into(),
                    name: inst.name.clone().into(),
                })
                .collect();
            (choices, store.active_id().map(SharedString::from))
        };
        if choices != self.choices {
            self.choices = choices.clone();
            self.select
                .update(cx, |select, cx| select.set_items(choices.clone(), window, cx));
        }
        let index = active
            .as_ref()
            .and_then(|id| choices.iter().position(|c| &c.id == id))
            .map(IndexPath::new);
        self.select.update(cx, |select, cx| {
            if select.selected_index(cx) != index {
                select.set_selected_index(index, window, cx);
            }
        });
        cx.notify();
    }
}

impl Render for InstanceBar {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let hub = cx.hub_theme();
        let store = InstanceStore::try_global(cx);
        let (empty, active, version) = match &store {
            Some(store) => {
                let store = store.read(cx);
                let active = store.active().cloned();
                let version = active
                    .as_ref()
                    .and_then(|inst| store.version(&inst.id))
                    .map(String::from);
                (store.list().is_empty(), active, version)
            }
            None => (true, None, None),
        };

        let mut row = h_flex().w_full().flex_wrap().items_center().gap_3().child(
            h_flex()
                .flex_none()
                .items_center()
                .gap_1()
                .child(Icon::new(IconName::HardDrive))
                .child(
                    div()
                        .font_weight(FontWeight::BOLD)
                        .whitespace_nowrap()
                        .child(t("instances.label")),
                ),
        );
        if empty {
            row = row.child(div().flex_1().text_color(hub.text_muted()).child(t("instances.none")));
        } else {
            row = row.child(
                div().flex_1().max_w(px(448.)).child(
                    Select::new(&self.select)
                        .id("instance-select")
                        .accessibility_label(t("instances.label"))
                        .small(),
                ),
            );
            if let Some(active) = active {
                let (tone, text) = channel_badge(&active);
                row = row
                    .child(badge(text, tone, cx).id("instance-channel"))
                    .when_some(version, |row, version| {
                        row.child(
                            div()
                                .text_sm()
                                .whitespace_nowrap()
                                .text_color(hub.text_muted())
                                .child(version),
                        )
                    })
                    .child(
                        hub_button("instance-open-folder", ButtonKind::Blue, cx)
                            .icon(IconName::FolderOpen)
                            .tooltip(t("instances.open_folder"))
                            .on_click(move |_, _, cx| open_instance_folder(&active, cx)),
                    );
            }
        }
        row = row.child(
            hub_button("instance-manage", ButtonKind::Blue, cx)
                .icon(IconName::Settings)
                .label(t("instances.manage"))
                .on_click(|_, window, cx| {
                    open_instance_manager(window, cx);
                }),
        );

        card(cx).id("instance-bar").w_full().p_3().child(row).test_support()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{components::toast::set_main_window, test_support::wait_until};
    use gpui_kit as gpui;
    use gpui_kit::{TestAppContext, test::TestWindowExt as _};

    #[gpui::test]
    fn a_missing_folder_toasts(cx: &mut TestAppContext) {
        let handle = crate::test_support::open_blank(cx);
        cx.update(|cx| set_main_window(handle.into(), cx));
        let gone = cx.update(|cx| crate::state::backend(cx).paths.config_dir.join("gone"));
        cx.update(|cx| open_folder(gone, cx));
        wait_until(cx, |cx| {
            cx.update_window(handle.into(), |_, window, cx| {
                window.render_frame(cx);
                window.try_find("notification").is_some()
            })
            .unwrap()
        });
    }
}
