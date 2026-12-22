//! Saves sub-tab: save slots of the selected instance, export and import.

use std::{cell::RefCell, future::Future, path::PathBuf};

use futures::channel::oneshot;
use gpui_kit::{
    AnyElement, App, AsyncApp, AsyncWindowContext, Context, Div, FontWeight, InteractiveElement as _, IntoElement,
    ParentElement as _, Render, SharedString, StatefulInteractiveElement as _, Styled as _, Subscription,
    TestSupportExt as _, WeakEntity, Window,
    assets::IconName,
    component::{
        Disableable as _, Icon, Sizable as _,
        button::Button,
        h_flex,
        menu::{DropdownMenu as _, PopupMenuItem},
        skeleton::Skeleton,
        v_flex,
    },
    div,
    prelude::FluentBuilder as _,
    px,
};
use hub_core::{
    Error, Guard, Jobs, PickKind, RunningGames,
    guard::EXPORT_SAVE_EXTENSION,
    services::saves::{self, ImportResult, PortableSave, SLOT_COUNT, SaveEdit, SaveSummary, SavesView},
};

use crate::{
    activity::{ActivityArea, start_job},
    components::{
        BadgeTone, ButtonKind, Confirm, Toast, badge, card, confirm, h3, hub_button, icon_button, show_toast,
        table_card, table_header, table_row, tip,
    },
    errors::{describe, error_toast},
    files, fonts,
    i18n::{t, t_args},
    instances::InstanceStore,
    runtime,
    state::backend,
    theme::HubThemeExt as _,
};

#[cfg(test)]
mod tests;

/// Column widths; the player takes the rest.
const SLOT_W: f32 = 140.;
const UID_W: f32 = 100.;
const ACTIONS_W: f32 = 220.;

#[derive(Clone, Debug, PartialEq, Eq)]
struct Target {
    id: String,
    dir: PathBuf,
}

/// Why the last load failed.
struct LoadError {
    timed_out: bool,
    error: Error,
}

/// What an edit's outcome does to the page.
#[derive(Default)]
struct Finish {
    toast: Option<Toast>,
    /// rows moved in place: (save id, new slot)
    slots: Vec<(i64, Option<i64>)>,
    /// silent reload before the page is free again
    reload: bool,
}

impl Finish {
    fn toast(toast: Toast) -> Self {
        Self {
            toast: Some(toast),
            ..Self::default()
        }
    }

    fn reload(toast: Option<Toast>) -> Self {
        Self {
            toast,
            reload: true,
            ..Self::default()
        }
    }
}

/// `Slot n` for a playable slot (0-4), `Reserve` otherwise.
fn slot_label(slot: Option<i64>) -> SharedString {
    match slot {
        Some(n) => t_args("saves.slot_n", &[("n", (n + 1).into())]),
        None => t("saves.slot_reserve"),
    }
}

fn notify(cx: &mut AsyncApp, toast: Toast) {
    cx.update(|cx| show_toast(cx, toast));
}

/// Opens a confirm dialog; the receiver gets `()` on confirm and fails when dismissed.
fn ask(window: &mut Window, cx: &mut App, texts: Confirm) -> oneshot::Receiver<()> {
    let (tx, rx) = oneshot::channel();
    let tx = RefCell::new(Some(tx));
    confirm(window, cx, texts, move |_, _| {
        if let Some(tx) = tx.borrow_mut().take() {
            tx.send(()).ok();
        }
    });
    rx
}

pub struct SavesPage {
    target: Option<Target>,
    saves: Vec<SaveSummary>,
    version: Option<String>,
    loading: bool,
    load_error: Option<LoadError>,
    /// held from the click until the edit and its reload are over
    busy: bool,
    /// newest load; older results are dropped
    load_token: u64,
    _store: Subscription,
}

impl SavesPage {
    pub fn new(_window: &mut Window, cx: &mut Context<Self>) -> Self {
        let subscription = cx.observe(&InstanceStore::global(cx), |this: &mut Self, _, cx| {
            // reload on a change of instance only
            let target = Self::active_target(cx);
            if target.as_ref().map(|t| &t.id) != this.target.as_ref().map(|t| &t.id) {
                this.target = target;
                if this.target.is_some() {
                    this.load(false, cx);
                }
            }
        });
        let mut page = Self {
            target: Self::active_target(cx),
            saves: Vec::new(),
            version: None,
            loading: false,
            load_error: None,
            busy: false,
            load_token: 0,
            _store: subscription,
        };
        page.load(false, cx);
        page
    }

    fn active_target(cx: &App) -> Option<Target> {
        let active = InstanceStore::active_instance(cx)?;
        Some(Target {
            dir: active.dir(),
            id: active.id,
        })
    }

    /// Reads the save list again, rows cleared while reading.
    pub fn reload(&mut self, cx: &mut Context<Self>) {
        self.load(false, cx);
    }

    /// `after_edit`: rows stay while reading, and the page is free again at the end.
    fn load(&mut self, after_edit: bool, cx: &mut Context<Self>) {
        let Some(target) = self.target.clone() else {
            if after_edit {
                self.release(cx);
            }
            return;
        };
        self.load_token += 1;
        let token = self.load_token;
        if !after_edit {
            self.loading = true;
            self.saves.clear();
            self.version = None;
        }
        self.load_error = None;
        let guard = backend(cx).guard.clone();
        runtime::spawn_on(
            cx,
            async move { saves::load_saves(&guard, &target.dir).await },
            move |this, out, cx| {
                if after_edit {
                    this.busy = false;
                }
                if token == this.load_token {
                    match runtime::settled(out) {
                        Ok(Some(SavesView { version, saves })) => {
                            this.version = Some(version);
                            this.saves = saves;
                        }
                        Ok(None) => {}
                        Err(error) => {
                            log::error!("Failed to read the save database: {error}");
                            this.load_error = Some(LoadError {
                                timed_out: saves::is_timed_out(&error),
                                error,
                            });
                        }
                    }
                    this.loading = false;
                }
                cx.notify();
            },
        )
        .detach();
        cx.notify();
    }

    /// Takes the busy flag for the selected instance; None when busy or without one.
    fn begin(&mut self, cx: &mut Context<Self>) -> Option<Target> {
        if self.busy {
            return None;
        }
        let target = self.target.clone()?;
        self.busy = true;
        cx.notify();
        Some(target)
    }

    fn release(&mut self, cx: &mut Context<Self>) {
        self.busy = false;
        cx.notify();
    }

    /// Runs an edit of Saves.db3 under a job; `done` turns its result into what follows.
    // the job ends and the toast shows even when the page is gone by then
    fn spawn_edit<T, F>(
        &mut self,
        target: Target,
        cx: &mut Context<Self>,
        work: impl FnOnce(Guard, RunningGames, Jobs, PathBuf) -> F,
        error_key: &'static str,
        reload_on_error: bool,
        done: impl FnOnce(T) -> Finish + 'static,
    ) where
        T: Send + 'static,
        F: Future<Output = hub_core::Result<SaveEdit<T>>> + Send + 'static,
    {
        let job = start_job(ActivityArea::Home, Some(&target.id), false, cx);
        let b = backend(cx);
        let work = work(b.guard.clone(), b.games.clone(), b.jobs.clone(), target.dir);
        let work = runtime::run(work);
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let out = work.await;
            cx.update(|cx| job.end(cx));
            let finish = match out {
                Ok(SaveEdit::GameRunning) => Finish::toast(Toast::warning(t("saves.error.game_running"))),
                Ok(SaveEdit::NoDatabase) => Finish::toast(Toast::error(t("saves.error.no_db"))),
                Ok(SaveEdit::Done(result)) => done(result),
                Err(error) => {
                    log::error!("Save edit failed: {error}");
                    Finish {
                        toast: Some(error_toast(error_key, &error)),
                        slots: Vec::new(),
                        reload: reload_on_error,
                    }
                }
            };
            let Finish { toast, slots, reload } = finish;
            if let Some(toast) = toast {
                cx.update(|cx| show_toast(cx, toast));
            }
            this.update(cx, |this, cx| {
                // save ids repeat across instances
                if this.target.as_ref().is_some_and(|t| t.id == target.id) {
                    for (save_id, slot) in slots {
                        if let Some(row) = this.saves.iter_mut().find(|s| s.save_id == save_id) {
                            row.slot = slot;
                        }
                    }
                }
                if reload {
                    this.load(true, cx);
                } else {
                    this.release(cx);
                }
            })
            .ok();
        })
        .detach();
    }

    /// Adds an empty reserve save.
    pub fn create(&mut self, cx: &mut Context<Self>) {
        let Some(target) = self.begin(cx) else {
            return;
        };
        let name = t("saves.new_name").to_string();
        self.spawn_edit(
            target,
            cx,
            move |guard, games, jobs, dir| async move { saves::create_save_in(&guard, &games, &jobs, &dir, &name).await },
            "saves.error.create",
            false,
            |created| {
                Finish::reload(Some(Toast::success(t_args(
                    "saves.success.created",
                    &[("name", created.name.into())],
                ))))
            },
        );
    }

    /// Asks, then deletes a reserve save; slotted saves are never deleted.
    pub fn delete(&mut self, entry: &SaveSummary, window: &mut Window, cx: &mut Context<Self>) {
        if entry.slot.is_some() {
            return;
        }
        let texts = Confirm {
            title: t("saves.confirm_delete_title"),
            message: t_args("saves.confirm_delete", &[("name", entry.name.as_str().into())]),
            confirm_label: t("saves.delete"),
            cancel_label: t("common.cancel"),
            danger: true,
        };
        let (page, save_id) = (cx.entity().downgrade(), entry.save_id);
        confirm(window, cx, texts, move |_, cx| {
            page.update(cx, |page, cx| page.run_delete(save_id, cx)).ok();
        });
    }

    fn run_delete(&mut self, save_id: i64, cx: &mut Context<Self>) {
        let Some(target) = self.begin(cx) else {
            return;
        };
        self.spawn_edit(
            target,
            cx,
            move |guard, games, jobs, dir| async move { saves::delete_save_in(&guard, &games, &jobs, &dir, save_id).await },
            "saves.error.delete",
            false,
            |deleted| {
                let toast = deleted
                    .deleted
                    .then(|| Toast::success(t_args("saves.success.deleted", &[("name", deleted.name.into())])));
                Finish::reload(toast)
            },
        );
    }

    /// Moves a save to slot `target_slot` (0-4); the save there takes its place.
    pub fn rebind(&mut self, save_id: i64, target_slot: i64, cx: &mut Context<Self>) {
        let Some(from_slot) = self.saves.iter().find(|s| s.save_id == save_id).map(|s| s.slot) else {
            return;
        };
        // the menu offers the current slot too
        if from_slot == Some(target_slot) {
            return;
        }
        let Some(target) = self.begin(cx) else {
            return;
        };
        self.spawn_edit(
            target,
            cx,
            move |guard, games, jobs, dir| async move {
                saves::rebind_save_in(&guard, &games, &jobs, &dir, save_id, target_slot).await
            },
            "saves.error.rebind",
            // resync the selectors with the file
            true,
            move |result| {
                if !result.changed {
                    return Finish::default();
                }
                let mut slots = vec![(save_id, Some(target_slot))];
                if let Some(other) = result.swapped_with_id {
                    slots.push((other, from_slot));
                }
                let toast = if result.swapped {
                    t_args(
                        "saves.success.rebind_swap",
                        &[
                            ("a", result.name.into()),
                            ("b", result.swapped_with.unwrap_or_default().into()),
                        ],
                    )
                } else {
                    t_args("saves.success.rebind", &[("name", result.name.into())])
                };
                Finish {
                    toast: Some(Toast::success(toast)),
                    slots,
                    reload: false,
                }
            },
        );
    }

    /// Writes one save to a file the user picks.
    pub fn export(&mut self, entry: &SaveSummary, window: &mut Window, cx: &mut Context<Self>) {
        let Some(target) = self.begin(cx) else {
            return;
        };
        let guard = backend(cx).guard.clone();
        let entry = entry.clone();
        cx.spawn_in(window, async move |this, cx: &mut AsyncWindowContext| {
            match write_export(guard, target, &entry, cx).await {
                Ok(true) => notify(
                    cx,
                    Toast::success(t_args("saves.success.export", &[("name", entry.name.as_str().into())])),
                ),
                Ok(false) => {}
                Err(error) => {
                    log::error!("Save export failed: {error}");
                    notify(cx, error_toast("saves.error.export", &error));
                }
            }
            this.update(cx, |this, cx| this.release(cx)).ok();
        })
        .detach();
    }

    /// Merges a picked save file into `entry`, after a confirm.
    pub fn import(&mut self, entry: &SaveSummary, window: &mut Window, cx: &mut Context<Self>) {
        let Some(target) = self.begin(cx) else {
            return;
        };
        let games = backend(cx).games.clone();
        let entry = entry.clone();
        cx.spawn_in(window, async move |this, cx: &mut AsyncWindowContext| {
            let portable = pick_and_confirm(&target, &entry, games, cx).await;
            this.update(cx, |this, cx| match portable {
                Some(portable) => this.run_import(target, entry, portable, cx),
                None => this.release(cx),
            })
            .ok();
        })
        .detach();
    }

    fn run_import(&mut self, target: Target, entry: SaveSummary, portable: PortableSave, cx: &mut Context<Self>) {
        let save_id = entry.save_id;
        self.spawn_edit(
            target,
            cx,
            move |guard, games, jobs, dir| async move {
                saves::import_save_in(&guard, &games, &jobs, &dir, &portable, save_id).await
            },
            "saves.error.import",
            false,
            move |result| match result {
                ImportResult::Imported(imported) => Finish::reload(Some(Toast::success(t_args(
                    "saves.success.imported_into",
                    &[
                        ("name", imported.name.into()),
                        ("slot", slot_label(entry.slot).to_string().into()),
                    ],
                )))),
                ImportResult::Newer { imported, current } => Finish::toast(Toast::error(t_args(
                    "saves.error.newer",
                    &[("imported", imported.into()), ("current", current.into())],
                ))),
            },
        );
    }

    fn version_cell(&self, cx: &App) -> AnyElement {
        let hub = cx.hub_theme();
        if self.loading {
            Skeleton::new()
                .flex_1()
                .max_w(px(320.))
                .rounded(hub.radius_base())
                .into_any_element()
        } else if self.load_error.is_some() {
            div()
                .text_color(hub.error_text())
                .child(t("saves.error.load"))
                .into_any_element()
        } else if let Some(version) = &self.version {
            badge(version.clone(), BadgeTone::Primary, cx).into_any_element()
        } else {
            div()
                .id("saves-none")
                .text_color(hub.text_muted())
                .child(t("saves.no_saves"))
                .test_support()
                .into_any_element()
        }
    }

    fn slot_menu(&self, entry: &SaveSummary, cx: &Context<Self>) -> AnyElement {
        let current = entry.slot;
        let save_id = entry.save_id;
        let page = cx.entity().downgrade();
        let button = Button::new(("saves-slot", save_id as u64))
            .outline()
            .small()
            .min_w(px(112.))
            .label(slot_label(current))
            .dropdown_caret(true)
            .disabled(self.busy)
            .tooltip(t("saves.rebind_hint"));
        if self.busy {
            return button.into_any_element();
        }
        button
            .dropdown_menu(move |menu, _, _| {
                // reserve is shown for reserve saves, never offered as a target
                let mut menu = menu;
                if current.is_none() {
                    menu = menu.item(PopupMenuItem::new(t("saves.slot_reserve")).checked(true).disabled(true));
                }
                for slot in 0..SLOT_COUNT {
                    let page = page.clone();
                    menu = menu.item(
                        PopupMenuItem::new(slot_label(Some(slot)))
                            .checked(current == Some(slot))
                            .on_click(move |_, _, cx| {
                                page.update(cx, |page, cx| page.rebind(save_id, slot, cx)).ok();
                            }),
                    );
                }
                menu
            })
            .into_any_element()
    }

    fn header(&self, cx: &App) -> Div {
        table_header(cx)
            .px_2()
            .py_2()
            .gap_3()
            .child(div().flex_none().w(px(SLOT_W)).truncate().child(t("saves.col.slot")))
            .child(div().flex_1().min_w_0().truncate().child(t("saves.col.player")))
            .child(div().flex_none().w(px(UID_W)).truncate().child(t("saves.col.uid")))
            .child(div().flex_none().w(px(ACTIONS_W)))
    }

    fn row(&self, ix: usize, entry: &SaveSummary, cx: &mut Context<Self>) -> AnyElement {
        let id = entry.save_id as u64;
        let uid: SharedString = if entry.save_uid.is_empty() {
            "-".into()
        } else {
            entry.save_uid.chars().take(8).collect::<String>().into()
        };
        let full_uid: SharedString = entry.save_uid.clone().into();
        let mut actions = h_flex()
            .flex_none()
            .w(px(ACTIONS_W))
            .justify_end()
            .gap_2()
            .child({
                let entry = entry.clone();
                icon_button(
                    ("saves-export", id),
                    ButtonKind::Green,
                    IconName::FileOutput,
                    "saves.export",
                    cx,
                )
                .disabled(self.busy)
                .on_click(cx.listener(move |this, _, window, cx| this.export(&entry, window, cx)))
            })
            .child({
                let entry = entry.clone();
                icon_button(
                    ("saves-import", id),
                    ButtonKind::Blue,
                    IconName::FileInput,
                    "saves.import",
                    cx,
                )
                .disabled(self.busy)
                .on_click(cx.listener(move |this, _, window, cx| this.import(&entry, window, cx)))
            });
        // only reserve saves: the game needs its 5 slots filled
        if entry.slot.is_none() {
            let entry = entry.clone();
            actions = actions.child(
                hub_button(("saves-delete", id), ButtonKind::Red, cx)
                    .icon(Icon::new(IconName::Trash))
                    .tooltip(t("saves.delete"))
                    .disabled(self.busy)
                    .on_click(cx.listener(move |this, _, window, cx| this.delete(&entry, window, cx))),
            );
        }
        table_row(ix, cx)
            .id(("saves-row", id))
            .px_2()
            .py_1()
            .gap_3()
            .items_center()
            .child(div().flex_none().w(px(SLOT_W)).child(self.slot_menu(entry, cx)))
            .child(div().flex_1().min_w_0().truncate().child(entry.name.clone()))
            .child(
                div()
                    .id(("saves-uid", id))
                    .flex_none()
                    .w(px(UID_W))
                    .font_family(fonts::mono())
                    .text_xs()
                    .opacity(0.75)
                    .child(uid)
                    .when(!full_uid.is_empty(), |this| this.tooltip(tip(full_uid))),
            )
            .child(actions)
            .test_support()
            .into_any_element()
    }
}

/// Asks where to export a save, then writes it; false when closed or without a database.
async fn write_export(
    guard: Guard,
    target: Target,
    entry: &SaveSummary,
    cx: &mut AsyncWindowContext,
) -> hub_core::Result<bool> {
    let save_id = entry.save_id;
    let read = runtime::run(async move { saves::export_save_json(&guard, &target.dir, save_id).await });
    let Some(json) = read.await? else {
        notify(cx, Toast::error(t("saves.error.no_db")));
        return Ok(false);
    };
    let (filter, name) = (t("files.optk_save"), saves::export_file_name(&entry.name));
    let Ok(dialog) = cx.update(|window, _| files::save(window, &filter, EXPORT_SAVE_EXTENSION, &name)) else {
        return Ok(false);
    };
    let Some(path) = runtime::run(async { Ok(dialog.await) }).await? else {
        return Ok(false);
    };
    runtime::run(hub_core::writes::export_save(path, json)).await?;
    Ok(true)
}

/// The import steps before the edit: game check, file, parse and confirm.
// toasts its own failures; None when the import stops
async fn pick_and_confirm(
    target: &Target,
    entry: &SaveSummary,
    games: RunningGames,
    cx: &mut AsyncWindowContext,
) -> Option<PortableSave> {
    let dir = target.dir.clone();
    let running = runtime::run_blocking(move || Ok(games.is_running(&dir)))
        .await
        .unwrap_or(false);
    if running {
        notify(cx, Toast::warning(t("saves.error.game_running")));
        return None;
    }
    let dialog = cx
        .update(|window, _| files::pick(window, &t("files.optk_save"), PickKind::Save, false))
        .ok()?;
    let read = match runtime::run(async { Ok(dialog.await.pop()) }).await {
        Ok(None) => return None,
        Ok(Some(path)) => runtime::run(hub_core::guard::read_save_file(path)).await,
        Err(error) => Err(error),
    };
    let text = match read {
        Ok(text) => text,
        Err(error) => {
            log::error!("Save import failed: {error}");
            notify(cx, error_toast("saves.error.import", &error));
            return None;
        }
    };
    let Some(portable) = PortableSave::parse(&text) else {
        notify(cx, Toast::error(t("saves.error.invalid_file")));
        return None;
    };
    // the receiving save, so a mis-clicked row is caught
    let texts = Confirm {
        title: t("saves.confirm_title"),
        message: t_args(
            "saves.confirm_import",
            &[
                ("slot", slot_label(entry.slot).to_string().into()),
                ("current", entry.name.as_str().into()),
                ("imported", portable.player_name().into()),
            ],
        ),
        confirm_label: t("saves.import"),
        cancel_label: t("common.cancel"),
        danger: false,
    };
    let answer = cx.update(|window, cx| ask(window, cx, texts)).ok()?;
    answer.await.ok()?;
    Some(portable)
}

impl Render for SavesPage {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let muted = cx.hub_theme().text_muted();
        let toolbar = h_flex()
            .w_full()
            .gap_3()
            .flex_wrap()
            .items_center()
            .child(
                div()
                    .whitespace_nowrap()
                    .font_weight(FontWeight::BOLD)
                    .child(t("saves.current_version")),
            )
            .child(self.version_cell(cx))
            .child(div().flex_1())
            // never disabled by loading: the tab stays recoverable
            .child(
                icon_button(
                    "saves-reload",
                    ButtonKind::Blue,
                    IconName::RotateCw,
                    "common.reload",
                    cx,
                )
                .disabled(self.busy)
                .on_click(cx.listener(|this, _, _, cx| this.reload(cx))),
            )
            .child(
                icon_button("saves-create", ButtonKind::Green, IconName::Plus, "saves.create", cx)
                    .disabled(self.busy)
                    .on_click(cx.listener(|this, _, _, cx| this.create(cx))),
            );

        let mut body = v_flex()
            .p_4()
            .gap_4()
            .child(
                v_flex()
                    .child(h3(t("saves.title"), cx))
                    .child(div().text_color(muted).child(t("saves.description"))),
            )
            .child(toolbar);

        // the cause in plain words when known, else the error as it came
        if let Some(load_error) = &self.load_error {
            let text = if load_error.timed_out {
                t("saves.error.timeout").to_string()
            } else {
                describe(&load_error.error)
            };
            body = body.child(
                div()
                    .id("saves-load-error")
                    .text_sm()
                    .text_color(muted)
                    .child(text)
                    .test_support(),
            );
        }

        if !self.loading && !self.saves.is_empty() {
            let rows: Vec<_> = self
                .saves
                .iter()
                .enumerate()
                .map(|(ix, entry)| self.row(ix, entry, cx))
                .collect();
            body = body.child(table_card(cx).child(self.header(cx)).children(rows));
        }

        body = body.child(
            h_flex()
                .gap_2()
                .text_sm()
                .text_color(muted)
                .child(Icon::new(IconName::Info).size(px(14.)))
                .child(t("saves.hint")),
        );

        card(cx).id("page-saves").w_full().child(body).test_support()
    }
}
