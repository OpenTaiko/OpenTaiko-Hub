//! Instance bar above Home.

use gpui_kit::{
    AppContext as _, Context, Entity, FontWeight, InteractiveElement as _, IntoElement, ParentElement as _, Render,
    SharedString, Styled as _, Subscription, TestSupportExt as _, Window,
    assets::IconName,
    component::{
        Icon, IndexPath, h_flex,
        select::{Select, SelectEvent, SelectState},
    },
    div,
    prelude::*,
    px,
};
use hub_core::{BuildChannel, ExperimentalBuild, Instance};

use crate::{
    browser::open_folder,
    components::{
        badge::{BadgeTone, badge},
        button::{ButtonKind, hub_button, icon_button},
        card::card,
        choice::Choice,
        instance_manager::open_instance_manager,
    },
    i18n::t,
    instances::{InstanceStore, log_unsaved},
    theme::HubThemeExt as _,
};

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

/// Instance selector and its actions.
pub struct InstanceBar {
    select: Entity<SelectState<Vec<Choice<SharedString>>>>,
    choices: Vec<Choice<SharedString>>,
    _subscriptions: [Subscription; 2],
}

impl InstanceBar {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let select = cx.new(|cx| SelectState::new(Vec::new(), None, window, cx));
        let selected = cx.subscribe_in(
            &select,
            window,
            |_, _, event: &SelectEvent<Vec<Choice<SharedString>>>, _, cx| {
                let SelectEvent::Confirm(Some(id)) = event else {
                    return;
                };
                let store = InstanceStore::global(cx);
                if store.read(cx).active_id() == Some(id.as_ref()) {
                    return;
                }
                let saved = store.update(cx, |store, cx| store.set_active(id, cx));
                log_unsaved(saved, cx);
            },
        );
        let store = InstanceStore::global(cx);
        let changed = cx.observe_in(&store, window, |this, _, window, cx| this.sync(window, cx));
        let mut bar = Self {
            select,
            choices: Vec::new(),
            _subscriptions: [selected, changed],
        };
        bar.sync(window, cx);
        bar
    }

    /// Mirrors the list and the selection into the select.
    fn sync(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let store = InstanceStore::global(cx);
        let store = store.read(cx);
        let choices: Vec<_> = store
            .list()
            .iter()
            .map(|inst| Choice {
                value: SharedString::from(inst.id.clone()),
                title: inst.name.clone().into(),
            })
            .collect();
        let active = store.active_id();
        let index = choices
            .iter()
            .position(|c| Some(c.value.as_ref()) == active)
            .map(IndexPath::new);
        if choices != self.choices {
            self.choices = choices.clone();
            self.select
                .update(cx, |select, cx| select.set_items(choices, window, cx));
        }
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
        let store = InstanceStore::global(cx);
        let store = store.read(cx);
        let empty = store.list().is_empty();
        let active = store.active().cloned();
        let version = active
            .as_ref()
            .and_then(|inst| store.version(&inst.id))
            .map(String::from);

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
                        .h(px(41.))
                        .text_size(px(16.)),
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
                            .on_click(move |_, _, cx| open_folder(active.dir(), cx)),
                    );
            }
        }
        row = row.child(
            icon_button(
                "instance-manage",
                ButtonKind::Blue,
                IconName::Settings,
                "instances.manage",
                cx,
            )
            .on_click(|_, window, cx| {
                open_instance_manager(window, cx);
            }),
        );

        card(cx).id("instance-bar").w_full().p_3().child(row).test_support()
    }
}
