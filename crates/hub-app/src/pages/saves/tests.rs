use std::path::PathBuf;

use gpui_kit as gpui;
use gpui_kit::{AppContext as _, Entity, TestAppContext, WindowHandle, component::Root, test::TestWindowExt as _};

use super::*;
use crate::{
    activity::ActivityState,
    test_support::{self, wait_until},
};

/// Saves.db3 with Alice (slot 1), Bob (slot 2) and a reserve save.
const FIXTURE: &[u8] = include_bytes!("fixture.db3");

/// A test backend whose game folder (adopted as the instance) holds `db`.
fn open(cx: &mut TestAppContext, db: Option<&[u8]>) -> (WindowHandle<Root>, Entity<SavesPage>, PathBuf) {
    let dir = cx.update(|cx| {
        let base = test_support::install_test_backend(cx);
        let paths = hub_core::HubPaths::under(&base);
        paths.legacy_instance().unwrap()
    });
    if let Some(db) = db {
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join(saves::SAVES_DB), db).unwrap();
    }
    let (handle, page) = test_support::open_window(cx, |window, cx| cx.new(|cx| SavesPage::new(window, cx)));
    (handle, page, dir)
}

fn slots(page: &Entity<SavesPage>, cx: &mut TestAppContext) -> Vec<(i64, Option<i64>)> {
    page.read_with(cx, |page, _| page.saves().iter().map(|s| (s.save_id, s.slot)).collect())
}

fn idle(page: &Entity<SavesPage>, cx: &mut TestAppContext) -> bool {
    page.read_with(cx, |page, _| !page.is_busy() && !page.is_loading())
}

#[gpui::test]
fn without_an_instance_nothing_loads(cx: &mut TestAppContext) {
    let (handle, page, _) = open(cx, None);
    cx.update_window(handle.into(), |_, window, cx| {
        window.render_frame(cx);
        assert!(window.find("page-saves").visible());
        assert!(window.find("saves-none").visible());
        assert!(window.find("saves-reload").visible());
        assert!(window.try_find(("saves-row", 1u64)).is_none());
    })
    .unwrap();
    page.read_with(cx, |page, _| {
        assert!(page.saves().is_empty() && page.version().is_none() && !page.is_loading())
    });
}

#[gpui::test]
fn lists_creates_moves_and_deletes_saves(cx: &mut TestAppContext) {
    let (handle, page, dir) = open(cx, Some(FIXTURE));
    wait_until(cx, |cx| idle(&page, cx) && !slots(&page, cx).is_empty());
    assert_eq!(slots(&page, cx), [(1, Some(0)), (2, Some(1)), (3, None)]);
    page.read_with(cx, |page, _| assert_eq!(page.version(), Some("v0.6.1.0")));
    cx.update_window(handle.into(), |_, window, cx| {
        window.render_frame(cx);
        assert!(window.find(("saves-row", 1u64)).visible());
        assert!(window.find(("saves-export", 1u64)).visible());
        // slotted saves cannot be deleted
        assert!(window.try_find(("saves-delete", 1u64)).is_none());
        assert!(window.find(("saves-delete", 3u64)).visible());
        window.click("saves-create", cx);
    })
    .unwrap();
    wait_until(cx, |cx| idle(&page, cx) && slots(&page, cx).len() == 4);
    assert!(cx.update(|cx| ActivityState::global(cx).is_idle()));
    assert_eq!(std::fs::read_dir(dir.join("SavesBackup")).unwrap().count(), 1);

    // moving Alice to slot 2 swaps with Bob, in place
    page.update(cx, |page, cx| page.rebind(1, 1, cx));
    wait_until(cx, |cx| idle(&page, cx));
    assert_eq!(slots(&page, cx)[..3], [(1, Some(1)), (2, Some(0)), (3, None)]);

    cx.update_window(handle.into(), |_, window, cx| {
        window.render_frame(cx);
        window.click(("saves-delete", 3u64), cx);
    })
    .unwrap();
    cx.run_until_parked();
    cx.update_window(handle.into(), |_, window, cx| {
        window.render_frame(cx);
        window.click("dialog-confirm", cx);
    })
    .unwrap();
    wait_until(cx, |cx| idle(&page, cx) && slots(&page, cx).len() == 3);
    assert!(slots(&page, cx).iter().all(|(id, _)| *id != 3));
}

#[gpui::test]
fn a_move_finished_after_a_switch_leaves_the_rows(cx: &mut TestAppContext) {
    let (_, page, _) = open(cx, Some(FIXTURE));
    wait_until(cx, |cx| idle(&page, cx) && !slots(&page, cx).is_empty());
    page.update(cx, |page, cx| {
        page.rebind(1, 1, cx);
        // another instance selected while the move runs
        if let Some(target) = &mut page.target {
            target.id = "other".into();
        }
    });
    wait_until(cx, |cx| idle(&page, cx));
    assert_eq!(slots(&page, cx), [(1, Some(0)), (2, Some(1)), (3, None)]);
}

#[gpui::test]
fn a_damaged_database_shows_the_error(cx: &mut TestAppContext) {
    let (handle, page, _) = open(cx, Some(b"not a database at all"));
    wait_until(cx, |cx| idle(&page, cx));
    page.read_with(cx, |page, _| assert!(page.load_error.is_some()));
    cx.update_window(handle.into(), |_, window, cx| {
        window.render_frame(cx);
        assert!(window.find("saves-load-error").visible());
        assert!(window.try_find("saves-none").is_none());
    })
    .unwrap();
}

#[test]
fn slot_labels_count_from_one() {
    assert_eq!(slot_label(Some(0)), t_args("saves.slot_n", &[("n", 1.into())]));
    assert_eq!(slot_label(None), t("saves.slot_reserve"));
}
