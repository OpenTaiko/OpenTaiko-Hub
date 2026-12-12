//! Instance manager dialog.

use std::{cell::Cell, rc::Rc};

use gpui_kit::{
    AnyElement, App, AppContext as _, AsyncWindowContext, Context, Entity, InteractiveElement as _, IntoElement,
    ParentElement as _, Render, SharedString, StatefulInteractiveElement as _, Styled as _, Subscription, Task,
    TestSupportExt as _, WeakEntity, Window,
    assets::IconName,
    component::{
        Disableable as _, Sizable as _, WindowExt as _, h_flex,
        input::{Input, InputEvent, InputState},
        tooltip::Tooltip,
        v_flex,
    },
    div,
    prelude::*,
    px,
};
use hub_core::{BuildChannel, BuildOption, Instance};

use crate::{
    activity::ActivityState,
    components::{
        badge::{BadgeTone, badge},
        build_picker::open_build_picker,
        button::{ButtonKind, hub_button},
        card::divider,
        instance_bar::{channel_badge, open_instance_folder},
        toast::{push_toast, toast_success},
    },
    errors::error_toast,
    i18n::{LocaleFonts as _, t, t_args},
    instances::InstanceStore,
    runtime,
    theme::HubThemeExt as _,
};

/// Opens the instance manager over the window.
pub fn open_instance_manager(window: &mut Window, cx: &mut App) -> Entity<InstanceManager> {
    let manager = cx.new(|cx| InstanceManager::new(window, cx));
    let view = manager.clone();
    window.open_dialog(cx, move |dialog, _, _| {
        dialog
            .locale_fonts()
            .title(t("instances.title"))
            .w(px(1000.))
            .child(view.clone())
    });
    manager
}

/// The channel an instance gets for a picked build.
pub fn channel_of(build: &BuildOption) -> BuildChannel {
    match build {
        BuildOption::Stable => BuildChannel::Stable,
        _ => BuildChannel::Experimental,
    }
}

/// List of instances with their actions, attach and create.
pub struct InstanceManager {
    name_input: Entity<InputState>,
    /// instance being renamed, with its field
    renaming: Option<(String, Entity<InputState>, Subscription)>,
    picking_folder: Option<Task<()>>,
    _subscriptions: Vec<Subscription>,
}

impl InstanceManager {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let name_input = cx.new(|cx| InputState::new(window, cx).placeholder(t("instances.create_name_placeholder")));
        let mut subscriptions = Vec::new();
        if let Some(store) = InstanceStore::try_global(cx) {
            subscriptions.push(cx.observe(&store, |_, _, cx| cx.notify()));
        }
        Self {
            name_input,
            renaming: None,
            picking_folder: None,
            _subscriptions: subscriptions,
        }
    }

    /// Picks a folder and adds it as an instance (`DoAttach`).
    pub fn attach(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.picking_folder.is_some() {
            return;
        }
        // created here: the dialog needs the window's handle
        let pick = rfd::AsyncFileDialog::new()
            .set_title(t("instances.attach").to_string())
            .set_parent(window)
            .pick_folder();
        self.picking_folder = Some(runtime::spawn_on_window(window, cx, pick, |this, out, window, cx| {
            this.picking_folder = None;
            if let Some(folder) = out.ok().flatten() {
                this.attach_folder(folder.path().to_path_buf(), window, cx);
            }
        }));
    }

    /// Adds `dir` as an instance.
    pub fn attach_folder(&mut self, dir: std::path::PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        let Some(store) = InstanceStore::try_global(cx) else {
            return;
        };
        let attach = store.update(cx, |store, cx| store.attach(dir, None, cx));
        cx.spawn_in(
            window,
            async move |_: WeakEntity<Self>, cx: &mut AsyncWindowContext| match attach.await {
                Ok(instance) => {
                    let read = store.update(cx, |store, cx| store.refresh_version(&instance.id, cx));
                    read.await;
                    let link = store.update(cx, |store, cx| store.link_global_songs(&instance.id, cx));
                    link.await;
                    let message = t_args("instances.success.attached", &[("name", instance.name.into())]);
                    cx.update(|window, cx| toast_success(window, cx, message)).ok();
                }
                Err(error) => {
                    cx.update(|window, cx| {
                        push_toast(window, cx, error_toast("instances.error.attach_failed", &error))
                    })
                    .ok();
                }
            },
        )
        .detach();
    }

    /// Asks which build to install, then creates the instance (`DoCreate`).
    pub fn create(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let this = cx.entity().downgrade();
        // the manager closes after the picker once an instance was created
        let created = Rc::new(Cell::new(false));
        let close_after = created.clone();
        let on_pick = move |build: BuildOption, window: &mut Window, cx: &mut App| {
            let this = this.clone();
            let created = created.clone();
            let Some(store) = InstanceStore::try_global(cx) else {
                return Task::ready(());
            };
            let name = this
                .upgrade()
                .map(|this| this.read(cx).name_input.read(cx).value().to_string());
            let create = store.update(cx, |store, cx| store.create(name, cx));
            window.spawn(cx, async move |cx: &mut AsyncWindowContext| {
                let made = match create.await {
                    Ok(instance) => {
                        this.update_in(cx, |this, window, cx| {
                            this.name_input.update(cx, |input, cx| input.set_value("", window, cx));
                        })
                        .ok();
                        let channel = channel_of(&build);
                        let update = store.update(cx, |store, cx| {
                            store.update(
                                &instance.id,
                                move |inst| {
                                    inst.channel = Some(channel);
                                    inst.pending_install = Some(build);
                                },
                                cx,
                            )
                        });
                        update.await.map(|_| instance)
                    }
                    Err(error) => Err(error),
                };
                match made {
                    Ok(instance) => {
                        let message = t_args("instances.success.created", &[("name", instance.name.into())]);
                        cx.update(|window, cx| toast_success(window, cx, message)).ok();
                        created.set(true);
                    }
                    Err(error) => {
                        cx.update(|window, cx| {
                            push_toast(window, cx, error_toast("instances.error.create_failed", &error))
                        })
                        .ok();
                    }
                }
            })
        };
        open_build_picker(window, cx, on_pick, move |window, cx| {
            if close_after.get() {
                window.close_dialog(cx);
            }
        });
    }

    /// Removes an instance from the list (`DoDetach`); not while something writes into it.
    pub fn detach(&mut self, instance: &Instance, window: &mut Window, cx: &mut Context<Self>) {
        if ActivityState::global(cx)
            .busy_instance_ids()
            .contains(instance.id.as_str())
        {
            return;
        }
        let Some(store) = InstanceStore::try_global(cx) else {
            return;
        };
        let name = instance.name.clone();
        let detach = store.update(cx, |store, cx| store.detach(&instance.id, cx));
        cx.spawn_in(
            window,
            async move |_: WeakEntity<Self>, cx: &mut AsyncWindowContext| match detach.await {
                Ok(()) => {
                    let message = t_args("instances.success.detached", &[("name", name.into())]);
                    cx.update(|window, cx| toast_success(window, cx, message)).ok();
                }
                Err(error) => log::error!("Could not save the instance list: {error}"),
            },
        )
        .detach();
    }

    fn select(&mut self, id: &str, cx: &mut Context<Self>) {
        let Some(store) = InstanceStore::try_global(cx) else {
            return;
        };
        let saved = store.update(cx, |store, cx| store.set_active(id, cx));
        cx.spawn(async move |_, _| {
            if let Err(error) = saved.await {
                log::error!("Could not save the instance list: {error}");
            }
        })
        .detach();
    }

    /// Shows a name field in place of the instance's name.
    pub fn start_rename(&mut self, instance: &Instance, window: &mut Window, cx: &mut Context<Self>) {
        let input = cx.new(|cx| InputState::new(window, cx).default_value(instance.name.clone()));
        input.update(cx, |input, cx| input.focus(window, cx));
        let id = instance.id.clone();
        let sub = cx.subscribe_in(&input, window, move |this, _, event: &InputEvent, _, cx| {
            if matches!(event, InputEvent::PressEnter { .. } | InputEvent::Blur) {
                this.finish_rename(&id, cx);
            }
        });
        self.renaming = Some((instance.id.clone(), input, sub));
        cx.notify();
    }

    /// Saves the typed name; a blank one gives the default name.
    fn finish_rename(&mut self, id: &str, cx: &mut Context<Self>) {
        let Some((renaming, input, _)) = self.renaming.take_if(|(r, _, _)| r == id) else {
            return;
        };
        let name = input.read(cx).value().to_string();
        cx.notify();
        let Some(store) = InstanceStore::try_global(cx) else {
            return;
        };
        if store.read(cx).get(&renaming).is_some_and(|inst| inst.name == name) {
            return;
        }
        let saved = store.update(cx, |store, cx| store.rename(&renaming, name, cx));
        cx.spawn(async move |_, _| {
            if let Err(error) = saved.await {
                log::error!("Could not save the instance list: {error}");
            }
        })
        .detach();
    }

    fn header(&self, cx: &Context<Self>) -> AnyElement {
        let hub = cx.hub_theme();
        h_flex()
            .w_full()
            .px_2()
            .py_2()
            .gap_2()
            .bg(hub.input_bg())
            .font_weight(gpui_kit::FontWeight::BOLD)
            .text_sm()
            .child(div().w(px(100.)))
            .child(div().flex_1().min_w_0().child(t("instances.col.name")))
            .child(div().w(px(130.)).child(t("instances.col.channel")))
            .child(div().w(px(110.)).child(t("instances.col.version")))
            .child(div().flex_1().min_w_0().child(t("instances.col.path")))
            .child(div().w(px(130.)).child(t("instances.col.actions")))
            .into_any_element()
    }

    fn row(
        &self,
        index: usize,
        instance: &Instance,
        active: bool,
        version: Option<String>,
        busy: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let hub = cx.hub_theme();
        let id = instance.id.clone();
        let select_cell: AnyElement = if active {
            badge(t("instances.active"), BadgeTone::Success, cx).into_any_element()
        } else {
            let id = id.clone();
            hub_button(("instance-select", index), ButtonKind::Blue, cx)
                .label(t("instances.set_active"))
                .on_click(cx.listener(move |this, _, _, cx| this.select(&id, cx)))
                .into_any_element()
        };
        let renaming = self
            .renaming
            .as_ref()
            .filter(|(r, _, _)| *r == instance.id)
            .map(|(_, input, _)| input.clone());
        let name_cell: AnyElement = match renaming {
            Some(input) => Input::new(&input).small().into_any_element(),
            None => {
                let target = instance.clone();
                h_flex()
                    .gap_1()
                    .items_center()
                    .child(div().min_w_0().truncate().child(instance.name.clone()))
                    .child(
                        hub_button(("instance-rename", index), ButtonKind::Gray, cx)
                            .icon(IconName::Pencil)
                            .tooltip(t("instances.rename"))
                            .on_click(cx.listener(move |this, _, window, cx| this.start_rename(&target, window, cx))),
                    )
                    .into_any_element()
            }
        };
        let (_, channel) = channel_badge(instance);
        let path: SharedString = instance.path.clone().into();
        let tip = path.clone();
        let folder = instance.clone();
        let target = instance.clone();
        h_flex()
            .id(("instance-row", index))
            .w_full()
            .px_2()
            .py_1()
            .gap_2()
            .items_center()
            .border_b_1()
            .border_color(hub.row_line())
            .when(index % 2 == 1, |row| row.bg(hub.row_stripe()))
            .child(div().w(px(100.)).child(select_cell))
            .child(div().flex_1().min_w_0().child(name_cell))
            .child(div().w(px(130.)).child(channel))
            .child(div().w(px(110.)).child(version.unwrap_or_else(|| "—".to_string())))
            .child(
                div()
                    .id(("instance-path", index))
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .child(path)
                    .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx)),
            )
            .child(
                h_flex()
                    .w(px(130.))
                    .gap_1()
                    .child(
                        hub_button(("instance-folder", index), ButtonKind::Blue, cx)
                            .icon(IconName::FolderOpen)
                            .tooltip(t("instances.open_folder"))
                            .on_click(move |_, _, cx| open_instance_folder(&folder, cx)),
                    )
                    .child(
                        hub_button(("instance-detach", index), ButtonKind::Gray, cx)
                            .icon(IconName::Unlink)
                            .tooltip(if busy {
                                t("jobs.instance_busy")
                            } else {
                                t("instances.detach")
                            })
                            .disabled(busy)
                            .on_click(cx.listener(move |this, _, window, cx| this.detach(&target, window, cx))),
                    ),
            )
            .test_support()
            .into_any_element()
    }
}

impl Render for InstanceManager {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let muted = cx.hub_theme().text_muted();
        let (list, active_id, versions) = match InstanceStore::try_global(cx) {
            Some(store) => {
                let store = store.read(cx);
                let versions: Vec<Option<String>> = store
                    .list()
                    .iter()
                    .map(|inst| store.version(&inst.id).map(String::from))
                    .collect();
                (store.list().to_vec(), store.active_id().map(String::from), versions)
            }
            None => (Vec::new(), None, Vec::new()),
        };
        let busy: Vec<bool> = {
            let ids = ActivityState::global(cx).busy_instance_ids();
            list.iter().map(|inst| ids.contains(inst.id.as_str())).collect()
        };

        let table: AnyElement = if list.is_empty() {
            div().text_color(muted).child(t("instances.none")).into_any_element()
        } else {
            let mut rows = vec![self.header(cx)];
            for (index, instance) in list.iter().enumerate() {
                let active = active_id.as_deref() == Some(instance.id.as_str());
                rows.push(self.row(index, instance, active, versions[index].clone(), busy[index], cx));
            }
            v_flex().w_full().children(rows).into_any_element()
        };

        v_flex()
            .id("instance-manager")
            .w_full()
            .gap_4()
            .child(table)
            .child(div().text_sm().text_color(muted).child(t("instances.detach_note")))
            .child(divider(cx))
            .child(
                h_flex()
                    .w_full()
                    .flex_wrap()
                    .items_center()
                    .gap_3()
                    .child(
                        hub_button("instance-attach", ButtonKind::Blue, cx)
                            .icon(IconName::FolderPlus)
                            .label(t("instances.attach"))
                            .on_click(cx.listener(|this, _, window, cx| this.attach(window, cx))),
                    )
                    .child(div().opacity(0.5).child("|"))
                    .child(div().w(px(260.)).child(Input::new(&self.name_input).small()))
                    .child(
                        hub_button("instance-create", ButtonKind::Green, cx)
                            .icon(IconName::Plus)
                            .label(t("instances.create"))
                            .on_click(cx.listener(|this, _, window, cx| this.create(window, cx))),
                    ),
            )
            .test_support()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::wait_until;
    use gpui_kit as gpui;
    use gpui_kit::{TestAppContext, test::TestWindowExt as _};

    #[gpui::test]
    fn attach_rename_select_and_detach(cx: &mut TestAppContext) {
        let handle = crate::test_support::open_blank(cx);
        let base = cx.update(|cx| {
            crate::state::backend(cx)
                .paths
                .hub_root
                .clone()
                .unwrap()
                .parent()
                .unwrap()
                .to_path_buf()
        });
        let store = cx.update(|cx| InstanceStore::global(cx));
        let manager = cx
            .update_window(handle.into(), |_, window, cx| open_instance_manager(window, cx))
            .unwrap();

        let first = base.join("Game A");
        let second = base.join("Game B");
        for dir in [&first, &second] {
            std::fs::create_dir_all(dir).unwrap();
        }
        for dir in [first.clone(), second.clone()] {
            let name = dir.file_name().unwrap().to_string_lossy().into_owned();
            cx.update_window(handle.into(), |_, window, cx| {
                manager.update(cx, |m, cx| m.attach_folder(dir, window, cx))
            })
            .unwrap();
            wait_until(cx, |cx| {
                store.read_with(cx, |s, _| s.list().iter().any(|i| i.name == name))
            });
        }
        let (a, b) = store.read_with(cx, |s, _| (s.list()[0].clone(), s.list()[1].clone()));
        store.read_with(cx, |s, _| assert_eq!(s.active_id(), Some(b.id.as_str())));

        cx.update_window(handle.into(), |_, window, cx| {
            window.render_frame(cx);
            assert!(window.find("instance-manager").visible());
            window.click(("instance-select", 0usize), cx);
        })
        .unwrap();
        wait_until(cx, |cx| {
            store.read_with(cx, |s, _| s.active_id() == Some(a.id.as_str()))
        });

        cx.update_window(handle.into(), |_, window, cx| {
            manager.update(cx, |m, cx| {
                // a second start replaces the first field
                let subscriptions = m._subscriptions.len();
                m.start_rename(&a, window, cx);
                m.start_rename(&a, window, cx);
                assert_eq!(m._subscriptions.len(), subscriptions);
                m.renaming
                    .as_ref()
                    .unwrap()
                    .1
                    .update(cx, |input, cx| input.set_value("Main", window, cx));
                m.finish_rename(&a.id, cx);
            });
        })
        .unwrap();
        wait_until(cx, |cx| {
            store.read_with(cx, |s, _| s.get(&a.id).is_some_and(|i| i.name == "Main"))
        });

        // not while an install writes into it
        let job =
            cx.update(|cx| crate::activity::start_job(crate::activity::ActivityArea::Home, Some(&b.id), true, cx));
        cx.update_window(handle.into(), |_, window, cx| {
            manager.update(cx, |m, cx| m.detach(&b, window, cx))
        })
        .unwrap();
        cx.run_until_parked();
        store.read_with(cx, |s, _| assert_eq!(s.list().len(), 2));
        cx.update(|cx| job.end(cx));

        cx.update_window(handle.into(), |_, window, cx| {
            window.render_frame(cx);
            window.click(("instance-detach", 1usize), cx);
        })
        .unwrap();
        wait_until(cx, |cx| store.read_with(cx, |s, _| s.list().len() == 1));
        assert!(second.exists());
    }
}
