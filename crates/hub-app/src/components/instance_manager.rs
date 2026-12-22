//! Instance manager dialog.

use std::{cell::Cell, rc::Rc};

use gpui_kit::{
    AnyElement, App, AppContext as _, AsyncWindowContext, Context, Div, Entity, InteractiveElement as _, IntoElement,
    ParentElement as _, Render, SharedString, StatefulInteractiveElement as _, Styled as _, Subscription, Task,
    TestSupportExt as _, Window,
    assets::IconName,
    component::{
        Disableable as _, WindowExt as _,
        dialog::DialogId,
        h_flex,
        input::{Input, InputEvent, InputState},
        v_flex,
    },
    div, px,
};
use hub_core::{BuildOption, Instance};

use crate::{
    activity::ActivityState,
    browser::open_folder,
    components::{
        badge::{BadgeTone, badge},
        build_picker::open_build_picker,
        button::{ButtonKind, hub_button, icon_button},
        card::divider,
        hub_dialog,
        instance_bar::channel_badge,
        table_card, table_header, table_row, tip,
        toast::{Toast, show_toast},
    },
    errors::error_toast,
    i18n::{t, t_args},
    instances::{InstanceStore, log_unsaved},
    runtime,
    theme::HubThemeExt as _,
};

/// Columns: title key and width; None shares the room left.
const COLUMNS: [(Option<&str>, Option<f32>); 6] = [
    (None, Some(136.)),
    (Some("instances.col.name"), None),
    (Some("instances.col.channel"), Some(120.)),
    (Some("instances.col.version"), Some(96.)),
    (Some("instances.col.path"), None),
    (Some("instances.col.actions"), Some(112.)),
];

/// Box of a header or row cell.
fn cell(column: usize) -> Div {
    let cell = h_flex().px_3();
    match COLUMNS[column].1 {
        Some(width) => cell.flex_none().w(px(width)),
        None => cell.flex_1().min_w_0(),
    }
}

pub fn open_instance_manager(window: &mut Window, cx: &mut App) -> Entity<InstanceManager> {
    let manager = cx.new(|cx| InstanceManager::new(window, cx));
    let view = manager.clone();
    let id = window.open_dialog(cx, move |dialog, _, cx| {
        hub_dialog(dialog, t("instances.title"), 1000., cx).child(view.clone())
    });
    manager.update(cx, |manager, _| manager.dialog_id = Some(id));
    manager
}

/// List of instances with their actions, attach and create.
pub struct InstanceManager {
    name_input: Entity<InputState>,
    /// instance being renamed, with its field
    renaming: Option<(String, Entity<InputState>, Subscription)>,
    picking_folder: Option<Task<()>>,
    dialog_id: Option<DialogId>,
    _changed: Subscription,
}

impl InstanceManager {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let name_input = cx.new(|cx| InputState::new(window, cx).placeholder(t("instances.create_name_placeholder")));
        let changed = cx.observe(&InstanceStore::global(cx), |_, _, cx| cx.notify());
        Self {
            name_input,
            renaming: None,
            picking_folder: None,
            dialog_id: None,
            _changed: changed,
        }
    }

    /// Picks a folder and adds it as an instance.
    fn attach(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.picking_folder.is_some() {
            return;
        }
        // created here: the dialog needs the window's handle
        let pick = rfd::AsyncFileDialog::new()
            .set_title(t("instances.attach").to_string())
            .set_parent(window)
            .pick_folder();
        self.picking_folder = Some(runtime::spawn_on(cx, pick, |this, out, cx| {
            this.picking_folder = None;
            if let Some(folder) = out.ok().flatten() {
                this.attach_folder(folder.path().to_path_buf(), cx);
            }
        }));
    }

    fn attach_folder(&mut self, dir: std::path::PathBuf, cx: &mut Context<Self>) {
        let store = InstanceStore::global(cx);
        let attach = store.update(cx, |store, cx| store.attach(dir, None, cx));
        cx.spawn(async move |_, cx| {
            let toast = match attach.await {
                Ok(instance) => {
                    store
                        .update(cx, |store, cx| store.refresh_version(&instance.id, cx))
                        .await;
                    store
                        .update(cx, |store, cx| store.link_global_songs(&instance.id, cx))
                        .await;
                    Toast::success(t_args("instances.success.attached", &[("name", instance.name.into())]))
                }
                Err(error) => error_toast("instances.error.attach_failed", &error),
            };
            cx.update(|cx| show_toast(cx, toast));
        })
        .detach();
    }

    /// Asks which build to install, then creates the instance.
    fn create(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let name_input = self.name_input.clone();
        // the manager closes after the picker once an instance was created
        let created = Rc::new(Cell::new(false));
        let close_after = created.clone();
        let dialog_id = self.dialog_id;
        let on_pick = move |build: BuildOption, window: &mut Window, cx: &mut App| {
            let created = created.clone();
            let name_input = name_input.clone();
            let name = name_input.read(cx).value().to_string();
            let create = InstanceStore::global(cx).update(cx, |store, cx| store.create(Some(name), build, cx));
            window.spawn(cx, async move |cx: &mut AsyncWindowContext| {
                let made = create.await;
                cx.update(|window, cx| match made {
                    Ok(instance) => {
                        name_input.update(cx, |input, cx| input.set_value("", window, cx));
                        let message = t_args("instances.success.created", &[("name", instance.name.into())]);
                        show_toast(cx, Toast::success(message));
                        created.set(true);
                    }
                    Err(error) => show_toast(cx, error_toast("instances.error.create_failed", &error)),
                })
                .ok();
            })
        };
        open_build_picker(window, cx, on_pick, move |window, cx| {
            if let Some(id) = dialog_id.filter(|_| close_after.get()) {
                window.close_dialog_by_id(id, cx);
            }
        });
    }

    /// Removes an instance from the list; not while something writes into it.
    fn detach(&mut self, instance: &Instance, cx: &mut Context<Self>) {
        if ActivityState::global(cx).instance_in_use(&instance.id, true) {
            return;
        }
        let name = instance.name.clone();
        let detach = InstanceStore::global(cx).update(cx, |store, cx| store.detach(&instance.id, cx));
        cx.spawn(async move |_, cx| match detach.await {
            Ok(()) => {
                let message = t_args("instances.success.detached", &[("name", name.into())]);
                cx.update(|cx| show_toast(cx, Toast::success(message)));
            }
            Err(error) => log::error!("Could not save the instance list: {error}"),
        })
        .detach();
    }

    fn select(&mut self, id: &str, cx: &mut Context<Self>) {
        let saved = InstanceStore::global(cx).update(cx, |store, cx| store.set_active(id, cx));
        log_unsaved(saved, cx);
    }

    /// Shows a name field in place of the instance's name.
    fn start_rename(&mut self, instance: &Instance, window: &mut Window, cx: &mut Context<Self>) {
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
        let store = InstanceStore::global(cx);
        if store.read(cx).get(&renaming).is_some_and(|inst| inst.name == name) {
            return;
        }
        let saved = store.update(cx, |store, cx| store.rename(&renaming, name, cx));
        log_unsaved(saved, cx);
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
        let select_cell: AnyElement = if active {
            badge(t("instances.active"), BadgeTone::Success, cx).into_any_element()
        } else {
            let id = instance.id.clone();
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
            Some(input) => Input::new(&input).h(px(28.)).into_any_element(),
            None => {
                let target = instance.clone();
                h_flex()
                    // the name gives way, not the button
                    .min_w_0()
                    .gap_1()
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
        let folder = instance.dir();
        let target = instance.clone();
        table_row(index, cx)
            .id(("instance-row", index))
            .py_2()
            .child(cell(0).child(select_cell))
            .child(cell(1).child(name_cell))
            .child(cell(2).child(channel))
            .child(cell(3).child(version.unwrap_or_else(|| "—".to_string())))
            .child(
                cell(4)
                    .id(("instance-path", index))
                    .child(div().min_w_0().truncate().child(path.clone()))
                    .tooltip(tip(path)),
            )
            .child(
                cell(5)
                    .gap_1()
                    .child(
                        hub_button(("instance-folder", index), ButtonKind::Blue, cx)
                            .icon(IconName::FolderOpen)
                            .tooltip(t("instances.open_folder"))
                            .on_click(move |_, _, cx| open_folder(folder.clone(), cx)),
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
                            .on_click(cx.listener(move |this, _, _, cx| this.detach(&target, cx))),
                    ),
            )
            .test_support()
            .into_any_element()
    }
}

impl Render for InstanceManager {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let muted = cx.hub_theme().text_muted();
        let store = InstanceStore::global(cx);
        let list = store.read(cx).list().to_vec();
        let table: AnyElement = if list.is_empty() {
            div().text_color(muted).child(t("instances.none")).into_any_element()
        } else {
            let header = COLUMNS
                .iter()
                .enumerate()
                .map(|(column, (key, _))| cell(column).py_2().children(key.map(t)));
            let mut table = table_card(cx).child(table_header(cx).children(header));
            for (index, instance) in list.iter().enumerate() {
                let active = store.read(cx).active_id() == Some(instance.id.as_str());
                let version = InstanceStore::version_of(&instance.id, cx);
                let busy = ActivityState::global(cx).instance_in_use(&instance.id, true);
                table = table.child(self.row(index, instance, active, version, busy, cx));
            }
            table.into_any_element()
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
                        icon_button(
                            "instance-attach",
                            ButtonKind::Blue,
                            IconName::FolderPlus,
                            "instances.attach",
                            cx,
                        )
                        .on_click(cx.listener(|this, _, window, cx| this.attach(window, cx))),
                    )
                    .child(div().opacity(0.5).child("|"))
                    .child(div().w(px(260.)).child(Input::new(&self.name_input).h(px(39.))))
                    .child(
                        icon_button(
                            "instance-create",
                            ButtonKind::Green,
                            IconName::Plus,
                            "instances.create",
                            cx,
                        )
                        .on_click(cx.listener(|this, _, window, cx| this.create(window, cx))),
                    ),
            )
            .test_support()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::{frame, wait_until};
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
            manager.update(cx, |m, cx| m.attach_folder(dir, cx));
            wait_until(cx, |cx| {
                store.read_with(cx, |s, _| s.list().iter().any(|i| i.name == name))
            });
        }
        let (a, b) = store.read_with(cx, |s, _| (s.list()[0].clone(), s.list()[1].clone()));
        store.read_with(cx, |s, _| assert_eq!(s.active_id(), Some(b.id.as_str())));

        frame(cx, handle, |window, cx| {
            assert!(window.find("instance-manager").visible());
            window.click(("instance-select", 0usize), cx);
        });
        wait_until(cx, |cx| {
            store.read_with(cx, |s, _| s.active_id() == Some(a.id.as_str()))
        });

        cx.update_window(handle.into(), |_, window, cx| {
            manager.update(cx, |m, cx| {
                m.start_rename(&a, window, cx);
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
        manager.update(cx, |m, cx| m.detach(&b, cx));
        cx.run_until_parked();
        store.read_with(cx, |s, _| assert_eq!(s.list().len(), 2));
        cx.update(|cx| job.end(cx));

        frame(cx, handle, |window, cx| {
            window.click(("instance-detach", 1usize), cx);
        });
        wait_until(cx, |cx| store.read_with(cx, |s, _| s.list().len() == 1));
        assert!(second.exists());
    }
}
