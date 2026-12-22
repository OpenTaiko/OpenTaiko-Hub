//! Song transfer dialog.

use std::{collections::HashMap, path::PathBuf, rc::Rc, sync::Arc};

use gpui_kit::{
    AnyElement, App, AppContext as _, Context, Entity, FontWeight, InteractiveElement as _, IntoElement,
    ParentElement as _, Render, SharedString, StatefulInteractiveElement as _, Styled as _, Task, TestSupportExt as _,
    Window,
    assets::IconName,
    component::{Disableable as _, Icon, WindowExt as _, dialog::DialogId, h_flex, radio::Radio, v_flex},
    div,
    prelude::*,
    px,
};
use hub_core::migrate::{
    MigrationAction, MigrationDecision, MigrationItem, MigrationPlan, MigrationStatus, SongEntry, apply_migration,
    plan_migration,
};
use hub_model::{
    format::{DateTime, format_date_time},
    titles::localized_title,
    types::SoundtrackEntry,
};

use super::MigrationCandidate;
use crate::{
    activity::{ActivityArea, start_job},
    components::{
        BadgeTone, ButtonKind, Toast, WindowCallback, badge, dialog::hub_dialog, divider, hub_button, icon_button,
        progress_bar, show_toast, tip,
    },
    errors::error_toast,
    fonts,
    i18n::{t, t_args},
    runtime,
    state::backend,
    theme::{HubThemeExt as _, Palette},
};

/// Catalog entries by unique id, for song names.
pub type CatalogById = Arc<HashMap<String, Arc<SoundtrackEntry>>>;

/// What happens to each song of the plan.
pub fn decisions(plan: &MigrationPlan, choices: &HashMap<String, MigrationAction>) -> Vec<MigrationDecision> {
    plan.items
        .iter()
        .map(|item| MigrationDecision {
            src_rel_path: item.src.rel_path.clone(),
            action: match item.status {
                MigrationStatus::New => MigrationAction::Move,
                MigrationStatus::Identical => MigrationAction::KeepGlobal,
                // path taken by another library folder: goes in under a free name
                MigrationStatus::Blocked => MigrationAction::KeepBoth,
                MigrationStatus::Conflict => choices
                    .get(&item.src.rel_path)
                    .copied()
                    .unwrap_or(MigrationAction::KeepGlobal),
            },
            dest_rel_path: item.dest.as_ref().map(|d| d.rel_path.clone()),
        })
        .collect()
}

/// Name of a song: its catalog title, the chart's title, else its folder.
pub fn song_label(entry: &SongEntry, catalog: &HashMap<String, Arc<SoundtrackEntry>>) -> String {
    if let Some(song) = entry.unique_id.as_ref().and_then(|id| catalog.get(id)) {
        return localized_title(song, Some(hub_i18n::locale()));
    }
    if let Some(title) = &entry.title {
        return title.clone();
    }
    entry
        .rel_path
        .rsplit('/')
        .next()
        .filter(|name| !name.is_empty())
        .unwrap_or(&entry.rel_path)
        .to_string()
}

/// First chart hash, shortened, with how many more there are.
pub fn short_hash(entry: Option<&SongEntry>) -> String {
    let Some(first) = entry.and_then(|e| e.md5s.first()) else {
        return "—".into();
    };
    let head: String = first.chars().take(10).collect();
    let more = entry.map_or(0, |e| e.md5s.len() - 1);
    if more > 0 { format!("{head} +{more}") } else { head }
}

/// Last edit of a song in local time.
pub fn edited_date(entry: Option<&SongEntry>) -> String {
    let modified = entry.and_then(|e| e.modified);
    let Some(at) = modified.and_then(|secs| jiff::Timestamp::from_second(secs).ok()) else {
        return "—".into();
    };
    let at = jiff::tz::TimeZone::system().to_datetime(at);
    let date_time = DateTime {
        year: at.year().into(),
        month: at.month() as u32,
        day: at.day() as u32,
        hour: at.hour() as u32,
        minute: at.minute() as u32,
        second: at.second() as u32,
    };
    format_date_time(date_time, hub_i18n::locale())
}

/// One conflict as shown; index 0 is the shared library, 1 the instance.
struct ConflictRow {
    src_rel: String,
    label: String,
    hashes: [String; 2],
    dates: [String; 2],
}

impl ConflictRow {
    fn new(item: &MigrationItem, catalog: &HashMap<String, Arc<SoundtrackEntry>>) -> Self {
        let (global, instance) = (item.dest.as_ref(), Some(&item.src));
        Self {
            src_rel: item.src.rel_path.clone(),
            label: song_label(&item.src, catalog),
            hashes: [short_hash(global), short_hash(instance)],
            dates: [edited_date(global), edited_date(instance)],
        }
    }
}

pub struct MigrationDialog {
    candidate: MigrationCandidate,
    global: PathBuf,
    catalog: CatalogById,
    applying: bool,
    plan: Option<MigrationPlan>,
    /// built with the plan
    rows: Vec<ConflictRow>,
    /// conflict choices by source path
    choices: HashMap<String, MigrationAction>,
    on_close: WindowCallback,
    on_applied: WindowCallback,
    dialog_id: Option<DialogId>,
    task: Option<Task<()>>,
}

/// Opens the dialog and reads the plan; `on_applied` runs after a transfer, `on_close` on dismiss.
pub fn open_migration(
    window: &mut Window,
    cx: &mut App,
    candidate: MigrationCandidate,
    global_songs: PathBuf,
    catalog: CatalogById,
    on_close: impl Fn(&mut Window, &mut App) + 'static,
    on_applied: impl Fn(&mut Window, &mut App) + 'static,
) -> Entity<MigrationDialog> {
    let view = cx.new(|_| MigrationDialog {
        candidate,
        global: global_songs,
        catalog,
        applying: false,
        plan: None,
        rows: Vec::new(),
        choices: HashMap::new(),
        on_close: Rc::new(on_close),
        on_applied: Rc::new(on_applied),
        dialog_id: None,
        task: None,
    });
    let body = view.clone();
    let id = window.open_dialog(cx, move |dialog, _, cx| {
        let this = body.read(cx);
        let busy = this.applying;
        let title = t_args(
            "songs.migrate.modal_title",
            &[("instance", this.candidate.instance.name.clone().into())],
        );
        let on_close = this.on_close.clone();
        let footer = this.plan.is_some().then(|| this.footer(body.clone(), cx));
        hub_dialog(dialog, title, 900., cx)
            .keyboard(!busy)
            .overlay_closable(!busy)
            .close_button(!busy)
            .on_close(move |_, window, cx| on_close(window, cx))
            .child(body.clone())
            .when_some(footer, |dialog, footer| dialog.footer(footer))
    });
    view.update(cx, |view, cx| {
        view.dialog_id = Some(id);
        view.load(window, cx);
    });
    view
}

impl MigrationDialog {
    /// Closes this dialog only; another may sit on top.
    fn close(&self, window: &mut Window, cx: &mut App) {
        if let Some(id) = self.dialog_id {
            window.close_dialog_by_id(id, cx);
        }
    }

    fn load(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let backend = backend(cx);
        let guard = backend.guard.clone();
        let (src, dest) = (self.candidate.src_path.clone(), self.global.clone());
        self.task = Some(runtime::spawn_on_window(
            window,
            cx,
            async move { plan_migration(&guard, &src, &dest).await },
            |this, result, window, cx| {
                match runtime::settled(result) {
                    Ok(plan) => this.set_plan(plan, cx),
                    Err(error) => {
                        show_toast(cx, error_toast("songs.migrate.error", &error));
                        this.close(window, cx);
                        (this.on_close)(window, cx);
                    }
                }
                cx.notify();
            },
        ));
    }

    /// Shows a plan; conflicts keep the shared library's copy until chosen otherwise.
    pub fn set_plan(&mut self, plan: MigrationPlan, cx: &mut Context<Self>) {
        self.choices = conflicts(&plan)
            .map(|item| (item.src.rel_path.clone(), MigrationAction::KeepGlobal))
            .collect();
        self.rows = conflicts(&plan)
            .map(|item| ConflictRow::new(item, &self.catalog))
            .collect();
        self.plan = Some(plan);
        cx.notify();
    }

    pub fn choice(&self, src_rel: &str) -> MigrationAction {
        self.choices
            .get(src_rel)
            .copied()
            .unwrap_or(MigrationAction::KeepGlobal)
    }

    pub fn choose(&mut self, src_rel: &str, action: MigrationAction, cx: &mut Context<Self>) {
        self.choices.insert(src_rel.to_string(), action);
        cx.notify();
    }

    pub fn set_all(&mut self, action: MigrationAction, cx: &mut Context<Self>) {
        for choice in self.choices.values_mut() {
            *choice = action;
        }
        cx.notify();
    }

    /// Carries out the plan under a Songs job, so closing the window waits for the move.
    pub fn apply(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.applying {
            return;
        }
        let Some(plan) = &self.plan else {
            return;
        };
        let backend = backend(cx);
        let (guard, jobs) = (backend.guard.clone(), backend.jobs.clone());
        let decisions = decisions(plan, &self.choices);
        let (src, dest) = (self.candidate.src_path.clone(), self.global.clone());
        self.applying = true;
        let job = start_job(ActivityArea::Songs, Some(&self.candidate.instance.id), false, cx);
        cx.notify();
        self.task = Some(runtime::spawn_on_window(
            window,
            cx,
            async move { apply_migration(&guard, &jobs, &src, &dest, decisions).await },
            move |this, result, window, cx| {
                job.end(cx);
                this.applying = false;
                match runtime::settled(result) {
                    Ok(summary) => {
                        let message = t_args(
                            "songs.migrate.applied",
                            &[
                                ("moved", summary.moved.into()),
                                ("replaced", summary.replaced.into()),
                                ("discarded", summary.discarded.into()),
                            ],
                        );
                        show_toast(cx, Toast::success(message));
                        this.close(window, cx);
                        (this.on_applied)(window, cx);
                    }
                    Err(error) => {
                        show_toast(cx, error_toast("songs.migrate.error", &error));
                    }
                }
                cx.notify();
            },
        ));
    }

    fn footer(&self, view: Entity<Self>, cx: &App) -> AnyElement {
        let busy = self.applying;
        let on_close = self.on_close.clone();
        let dialog_id = self.dialog_id;
        h_flex()
            .w_full()
            .justify_end()
            .gap(px(12.))
            .child(
                hub_button("migrate-cancel", ButtonKind::Gray, cx)
                    .label(t("common.cancel"))
                    .disabled(busy)
                    .on_click(move |_, window, cx| {
                        if let Some(id) = dialog_id {
                            window.close_dialog_by_id(id, cx);
                        }
                        on_close(window, cx);
                    }),
            )
            .child(
                icon_button(
                    "migrate-apply",
                    ButtonKind::Green,
                    IconName::ArrowLeftRight,
                    "songs.migrate.apply",
                    cx,
                )
                .disabled(busy)
                .on_click(move |_, window, cx| {
                    view.update(cx, |view, cx| view.apply(window, cx));
                }),
            )
            .into_any_element()
    }

    fn option(&self, row: &ConflictRow, index: usize, action: MigrationAction, cx: &mut Context<Self>) -> AnyElement {
        let hub = cx.hub_theme();
        let primary = hub.shade(Palette::Primary, 500);
        let selected = self.choice(&row.src_rel) == action;
        let (side, tone, side_ix, tag) = match action {
            MigrationAction::UseInstance => (t("songs.migrate.col_instance"), BadgeTone::Warning, 1, "instance"),
            _ => (t("songs.migrate.col_global"), BadgeTone::Primary, 0, "global"),
        };
        let id = SharedString::from(format!("migrate-{index}-{tag}"));
        let rel = row.src_rel.clone();
        let pick = rel.clone();
        h_flex()
            .id(id.clone())
            .items_start()
            .gap(px(8.))
            .px(px(10.))
            .py(px(8.))
            .rounded(px(5.))
            .border_1()
            .cursor_pointer()
            .map(|row| {
                if selected {
                    row.border_color(primary).bg(primary.opacity(0.08))
                } else {
                    row.border_color(gpui_kit::rgb(0x808080).opacity(0.3))
                }
            })
            .on_click(cx.listener(move |this, _, _, cx| this.choose(&rel, action, cx)))
            .child(
                Radio::new(SharedString::from(format!("{id}-radio")))
                    .checked(selected)
                    .on_click(cx.listener(move |this, _, _, cx| this.choose(&pick, action, cx))),
            )
            .child(
                v_flex()
                    .gap(px(3.))
                    .text_size(px(12.8))
                    .items_start()
                    .child(badge(side, tone, cx))
                    .child(
                        h_flex()
                            .gap(px(4.))
                            .opacity(0.8)
                            .child(format!("{}:", t("songs.migrate.hash")))
                            .child(
                                div()
                                    .font_family(fonts::mono())
                                    .text_size(px(12.))
                                    .child(row.hashes[side_ix].clone()),
                            ),
                    )
                    .child(
                        div()
                            .opacity(0.8)
                            .child(format!("{}: {}", t("songs.migrate.edited"), row.dates[side_ix])),
                    ),
            )
            .test_support()
            .into_any_element()
    }
}

fn conflicts(plan: &MigrationPlan) -> impl Iterator<Item = &MigrationItem> {
    plan.items
        .iter()
        .filter(|item| item.status == MigrationStatus::Conflict)
}

impl Render for MigrationDialog {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let root = v_flex().id("migration").w_full().gap_4();
        let Some(plan) = self.plan.as_ref() else {
            let bar = div()
                .h(px(96.))
                .flex()
                .items_center()
                .child(progress_bar("migration-loading", None, cx));
            return root.child(bar).test_support();
        };
        let (new_count, identical_count) = (plan.new_count, plan.identical_count);
        let blocked: Vec<String> = plan
            .items
            .iter()
            .filter(|item| item.status == MigrationStatus::Blocked)
            .map(|item| item.src.rel_path.clone())
            .collect();
        let hub = cx.hub_theme();
        let conflicting = &self.rows;

        let mut summary = v_flex().gap_1().text_sm();
        if new_count > 0 {
            summary = summary.child(
                h_flex()
                    .gap_2()
                    .items_center()
                    .child(Icon::new(IconName::Plus).text_color(hub.shade(Palette::Success, 500)))
                    .child(t_args("songs.migrate.summary_new", &[("count", new_count.into())])),
            );
        }
        if identical_count > 0 {
            summary = summary.child(
                h_flex()
                    .gap_2()
                    .items_center()
                    .child(Icon::new(IconName::Equal).text_color(hub.text().opacity(0.6)))
                    .child(t_args(
                        "songs.migrate.summary_identical",
                        &[("count", identical_count.into())],
                    )),
            );
        }
        if !blocked.is_empty() {
            summary = summary.child(
                v_flex()
                    .id("migration-blocked")
                    .gap_1()
                    .child(
                        h_flex()
                            .gap_2()
                            .items_center()
                            .child(Icon::new(IconName::FolderPlus).text_color(hub.shade(Palette::Warning, 500)))
                            .child(t_args(
                                "songs.migrate.summary_blocked",
                                &[("count", blocked.len().into())],
                            )),
                    )
                    .children(blocked.into_iter().map(|rel| {
                        div()
                            .pl(px(24.))
                            .text_xs()
                            .opacity(0.7)
                            .font_family(fonts::mono())
                            .child(rel)
                    }))
                    .test_support(),
            );
        }
        if new_count == 0 && identical_count == 0 && plan.blocked_count == 0 && conflicting.is_empty() {
            summary = summary.child(
                div()
                    .id("migration-nothing")
                    .opacity(0.7)
                    .child(t("songs.migrate.nothing"))
                    .test_support(),
            );
        }

        let mut root = root.child(summary);
        if !conflicting.is_empty() {
            let head = h_flex()
                .w_full()
                .flex_wrap()
                .items_center()
                .justify_between()
                .gap_2()
                .child(
                    v_flex()
                        .child(div().font_weight(FontWeight::BOLD).child(t_args(
                            "songs.migrate.conflicts_title",
                            &[("count", conflicting.len().into())],
                        )))
                        .child(div().text_sm().opacity(0.7).child(t("songs.migrate.conflicts_hint"))),
                )
                .child(
                    h_flex()
                        .gap_2()
                        .child(
                            hub_button("migrate-all-global", ButtonKind::Blue, cx)
                                .label(t("songs.migrate.bulk_keep_global"))
                                .on_click(cx.listener(|this, _, _, cx| this.set_all(MigrationAction::KeepGlobal, cx))),
                        )
                        .child(
                            hub_button("migrate-all-instance", ButtonKind::Blue, cx)
                                .label(t("songs.migrate.bulk_use_instance"))
                                .on_click(cx.listener(|this, _, _, cx| this.set_all(MigrationAction::UseInstance, cx))),
                        ),
                );
            let warning = hub.shade(Palette::Warning, 500);
            let rows: Vec<_> = conflicting
                .iter()
                .enumerate()
                .map(|(index, row)| {
                    let rel = SharedString::from(row.src_rel.clone());
                    v_flex()
                        .id(SharedString::from(format!("migrate-row-{index}")))
                        .px(px(12.))
                        .py(px(10.))
                        .rounded(px(6.))
                        .border_1()
                        .border_color(gpui_kit::rgb(0x808080).opacity(0.25))
                        .child(
                            h_flex()
                                .id(SharedString::from(format!("migrate-title-{index}")))
                                .items_center()
                                .gap_2()
                                .mb(px(7.))
                                .font_weight(FontWeight::SEMIBOLD)
                                .tooltip(tip(rel))
                                .child(Icon::new(IconName::TriangleAlert).text_color(warning))
                                .child(row.label.clone()),
                        )
                        .child(
                            div()
                                .grid()
                                .grid_cols(2)
                                .gap_2()
                                .child(self.option(row, index, MigrationAction::KeepGlobal, cx))
                                .child(self.option(row, index, MigrationAction::UseInstance, cx)),
                        )
                        .test_support()
                })
                .collect();
            root = root
                .child(divider(cx))
                .child(head)
                .child(v_flex().gap(px(10.)).children(rows));
        }
        root.test_support()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::{frame, wait_until};
    use gpui_kit as gpui;
    use gpui_kit::{TestAppContext, test::TestWindowExt as _};
    use hub_core::Instance;
    use std::cell::Cell;

    fn entry(rel: &str, md5s: &[&str], uid: Option<&str>) -> SongEntry {
        SongEntry {
            rel_path: rel.into(),
            unique_id: uid.map(str::to_string),
            title: None,
            md5s: md5s.iter().map(|s| s.to_string()).collect(),
            modified: None,
        }
    }

    fn plan() -> MigrationPlan {
        let item = |status, src: SongEntry, dest: Option<SongEntry>| MigrationItem { status, src, dest };
        MigrationPlan {
            items: vec![
                item(MigrationStatus::New, entry("Pop/A", &["aa"], None), None),
                item(
                    MigrationStatus::Identical,
                    entry("Pop/B", &["bb"], None),
                    Some(entry("Pop/B", &["bb"], None)),
                ),
                item(
                    MigrationStatus::Conflict,
                    entry("Pop/C", &["c1"], None),
                    Some(entry("Pop/C2", &["c2"], None)),
                ),
                item(MigrationStatus::Blocked, entry("Pop/D", &["dd"], None), None),
            ],
            new_count: 1,
            identical_count: 1,
            blocked_count: 1,
        }
    }

    #[test]
    fn decisions_follow_status_then_choice() {
        let plan = plan();
        let mut choices = HashMap::new();
        let actions = |choices: &HashMap<String, MigrationAction>| {
            decisions(&plan, choices)
                .into_iter()
                .map(|d| (d.src_rel_path, d.action, d.dest_rel_path))
                .collect::<Vec<_>>()
        };
        assert_eq!(
            actions(&choices),
            vec![
                ("Pop/A".into(), MigrationAction::Move, None),
                ("Pop/B".into(), MigrationAction::KeepGlobal, Some("Pop/B".into())),
                ("Pop/C".into(), MigrationAction::KeepGlobal, Some("Pop/C2".into())),
                ("Pop/D".into(), MigrationAction::KeepBoth, None),
            ]
        );
        choices.insert("Pop/C".to_string(), MigrationAction::UseInstance);
        assert_eq!(actions(&choices)[2].1, MigrationAction::UseInstance);
        // a blocked song never follows a conflict choice
        choices.insert("Pop/D".to_string(), MigrationAction::UseInstance);
        assert_eq!(actions(&choices)[3].1, MigrationAction::KeepBoth);
    }

    #[test]
    fn songs_are_named_and_hashed() {
        let mut song = entry("Pop/Folder", &["0123456789abcdef", "ff"], None);
        let catalog = HashMap::new();
        assert_eq!(song_label(&song, &catalog), "Folder");
        song.title = Some("Title".into());
        assert_eq!(song_label(&song, &catalog), "Title");
        assert_eq!(short_hash(Some(&song)), "0123456789 +1");
        assert_eq!(short_hash(Some(&entry("x", &["abc"], None))), "abc");
        assert_eq!(short_hash(None), "—");
        assert_eq!(edited_date(None), "—");
        // noon UTC, in any time zone
        song.modified = Some(1_797_076_800);
        assert!(edited_date(Some(&song)).contains("2026"));
    }

    fn candidate(src: PathBuf) -> MigrationCandidate {
        MigrationCandidate {
            instance: serde_json::from_value::<Instance>(serde_json::json!({
                "id": "inst", "name": "Mine", "path": src.parent().unwrap().to_string_lossy()
            }))
            .unwrap(),
            count: 3,
            src_path: src,
        }
    }

    #[gpui::test]
    fn a_refused_plan_closes_the_dialog(cx: &mut TestAppContext) {
        let handle = crate::test_support::open_blank(cx);
        let closed = Rc::new(Cell::new(0));
        let applied = Rc::new(Cell::new(0));
        let (c, a) = (closed.clone(), applied.clone());
        let outside = std::env::temp_dir().join("hub-app-migration-outside").join("Songs");
        cx.update_window(handle.into(), |_, window, cx| {
            let global = backend(cx).paths.global_songs().unwrap();
            open_migration(
                window,
                cx,
                candidate(outside),
                global,
                Arc::default(),
                move |_, _| c.set(c.get() + 1),
                move |_, _| a.set(a.get() + 1),
            );
            // another dialog above it stays open
            window.open_dialog(cx, |dialog, _, _| {
                dialog.child(div().id("on-top").child("x").test_support())
            });
        })
        .unwrap();
        wait_until(cx, |_| closed.get() > 0);
        assert_eq!((closed.get(), applied.get()), (1, 0));
        frame(cx, handle, |window, _| {
            assert!(window.try_find("migration").is_none());
            assert!(window.find("on-top").visible());
        });
    }

    #[gpui::test]
    fn conflicts_take_one_choice_each_or_all_at_once(cx: &mut TestAppContext) {
        let handle = crate::test_support::open_blank(cx);
        let dialog = cx
            .update_window(handle.into(), |_, window, cx| {
                let view = cx.new(|_| MigrationDialog {
                    candidate: candidate(PathBuf::from("/x/Songs")),
                    global: PathBuf::from("/g/Songs"),
                    catalog: Arc::default(),
                    applying: false,
                    plan: None,
                    rows: Vec::new(),
                    choices: HashMap::new(),
                    on_close: Rc::new(|_, _| {}),
                    on_applied: Rc::new(|_, _| {}),
                    dialog_id: None,
                    task: None,
                });
                let body = view.clone();
                window.open_dialog(cx, move |dialog, _, _| dialog.child(body.clone()));
                view
            })
            .unwrap();
        dialog.update(cx, |d, cx| d.set_plan(plan(), cx));
        frame(cx, handle, |window, cx| {
            assert!(window.find("migrate-row-0").visible());
            assert!(window.find("migration-blocked").visible());
            assert!(
                window.try_find("migrate-row-1").is_none(),
                "blocked songs take no choice"
            );
            window.click("migrate-0-instance", cx);
        });
        cx.run_until_parked();
        assert_eq!(
            dialog.read_with(cx, |d, _| d.choice("Pop/C")),
            MigrationAction::UseInstance
        );
        frame(cx, handle, |window, cx| {
            window.click("migrate-all-global", cx);
        });
        cx.run_until_parked();
        assert_eq!(
            dialog.read_with(cx, |d, _| d.choice("Pop/C")),
            MigrationAction::KeepGlobal
        );
    }
}
