use std::path::Path;

use gpui_kit as gpui;
use gpui_kit::{TestAppContext, WindowHandle, component::Root, test::TestWindowExt as _};

use super::*;
use crate::test_support::{frame, install_test_backend, open_window, wait_until};

const CHART: &str = "TITLE:My Song\nSUBTITLE:--Someone\nBPM:120\nWAVE:song.ogg\nCOURSE:Oni\nLEVEL:8\n#START\n#END\n";

/// Opens the page over a test backend; `setup` gets the shared Songs folder first.
fn open(cx: &mut TestAppContext, setup: impl FnOnce(&Path)) -> (WindowHandle<Root>, Entity<SongsPage>) {
    let base = cx.update(install_test_backend);
    setup(&base.join("hub").join("Songs"));
    let (handle, page) = open_window(cx, |window, cx| cx.new(|cx| SongsPage::new(window, cx)));
    wait_until(cx, |cx| page.read_with(cx, |page, _| !page.scanning));
    (handle, page)
}

fn catalog_entry(id: &str, folder: &str) -> SoundtrackEntry {
    serde_json::from_value(serde_json::json!({
        "uniqueId": id, "tjaFolderPath": folder, "tjaFilesPath": [format!("{folder}\\song.tja")],
        "tjaGenreFolder": folder.split('\\').next().unwrap(), "tjaMD5": "md5", "chartSize": 2.5,
        "chartTitle": id, "chartDifficulties": { "Oni": 7 }, "chartMakers": { "Oni": "Maker" },
        "chartAudioFilePath": "song.ogg"
    }))
    .unwrap()
}

#[gpui::test]
fn an_empty_library_says_so(cx: &mut TestAppContext) {
    let (handle, _) = open(cx, |_| {});
    frame(cx, handle, |window, _| {
        assert!(window.find("page-songs").visible());
        assert!(window.find("songs-nomatch").visible());
        assert!(window.find("songs-intro").visible());
    });
}

#[gpui::test]
fn a_catalog_with_nothing_installed_offers_everything(cx: &mut TestAppContext) {
    let (handle, page) = open(cx, |_| {});
    page.update(cx, |page, cx| {
        page.set_catalog(vec![catalog_entry("a", "01 Pop\\A"), catalog_entry("b", "01 Pop\\B")]);
        cx.notify();
    });
    frame(cx, handle, |_, _| {});
    page.read_with(cx, |page, _| {
        assert_eq!(page.library.total_count, 2);
        assert_eq!(page.library.installed_count, 0);
    });
    cx.update_window(handle.into(), |_, window, _| {
        assert!(window.find("songs-start").visible());
        assert!(window.find("songs-start-get").visible());
    })
    .unwrap();
}

#[gpui::test]
fn a_rescan_of_an_empty_library_lists_the_collections(cx: &mut TestAppContext) {
    let (handle, page) = open(cx, |_| {});
    page.update(cx, |page, cx| {
        page.set_catalog(vec![catalog_entry("a", "01 Pop\\A")]);
        cx.notify();
    });
    frame(cx, handle, |_, _| {});
    assert!(page.read_with(cx, |page, _| page.rows.is_empty()));
    page.update(cx, |page, cx| {
        page.scanning = true;
        cx.notify();
    });
    frame(cx, handle, |_, _| {});
    assert!(page.read_with(cx, |page, _| !page.rows.is_empty()));
    page.update(cx, |page, cx| {
        page.scanning = false;
        cx.notify();
    });
    frame(cx, handle, |_, _| {});
    assert!(page.read_with(cx, |page, _| page.rows.is_empty()));
}

#[gpui::test]
fn a_new_folder_asks_before_dropping_box_def_edits(cx: &mut TestAppContext) {
    let (handle, page) = open(cx, |songs| {
        write_song(songs, "Mine/Song");
    });
    let genres = |cx: &mut TestAppContext| page.read_with(cx, |page, _| page.scanned_genres.len());

    // no edits: the new folder is selected
    let before = genres(cx);
    cx.update_window(handle.into(), |_, window, cx| {
        page.update(cx, |page, cx| {
            page.create_folder(String::new(), "First".into(), window, cx)
        });
    })
    .unwrap();
    wait_until(cx, |cx| genres(cx) > before);
    assert_eq!(
        page.read_with(cx, |page, _| page.selected_folder.clone()).as_deref(),
        Some("First")
    );

    // unsaved edits: the selection stays until the user agrees
    cx.update_window(handle.into(), |_, window, cx| {
        page.update(cx, |page, cx| page.select_folder("Mine".into(), window, cx));
    })
    .unwrap();
    wait_until(cx, |cx| page.read_with(cx, |page, _| page.box_text.is_some()));
    frame(cx, handle, |_, _| {});
    let editor = page.read_with(cx, |page, _| page.box_editor.clone());
    editor.update(cx, |editor, cx| editor.set("#TITLE", "Edited", cx));
    assert!(page.read_with(cx, |page, cx| page.has_unsaved_edits(cx)));
    let before = genres(cx);
    cx.update_window(handle.into(), |_, window, cx| {
        page.update(cx, |page, cx| {
            page.create_folder(String::new(), "Second".into(), window, cx)
        });
    })
    .unwrap();
    wait_until(cx, |cx| genres(cx) > before);
    page.read_with(cx, |page, cx| {
        assert_eq!(page.selected_folder.as_deref(), Some("Mine"));
        assert!(page.has_unsaved_edits(cx));
    });
}

#[gpui::test]
fn a_scanned_chart_opens_and_shows_its_detail(cx: &mut TestAppContext) {
    let (handle, page) = open(cx, |songs| {
        write_song(songs, "My Charts/Song");
    });
    page.read_with(cx, |page, _| {
        assert_eq!(page.library.installed_count, 1);
    });
    frame(cx, handle, |window, cx| {
        window.click("collection-open-My Charts", cx);
    });
    cx.run_until_parked();
    page.read_with(cx, |page, _| {
        assert_eq!(page.selected_folder.as_deref(), Some("My Charts"));
        assert_eq!(page.open_collection.as_deref(), Some("My Charts"));
    });
    frame(cx, handle, |window, cx| {
        window.click("song-row-My Charts/Song", cx);
    });
    cx.run_until_parked();
    page.read_with(cx, |page, _| {
        assert_eq!(page.selected_key.as_deref(), Some("My Charts/Song"));
        assert_eq!(page.selected_folder, None);
        let entry = page.selected_entry().unwrap();
        assert_eq!(entry.status, hub_model::library::EntryStatus::Custom);
    });
    frame(cx, handle, |window, _| {
        assert!(window.find("songs-detail-path").visible());
        assert!(window.find("songs-detail-delete").visible());
    });
}

#[gpui::test]
fn scope_and_search_narrow_the_list(cx: &mut TestAppContext) {
    let (handle, page) = open(cx, |songs| {
        write_song(songs, "Mine/Song");
    });
    frame(cx, handle, |window, cx| {
        assert!(window.try_find("songs-nomatch").is_none());
        window.click("songs-scope-updates", cx);
    });
    cx.run_until_parked();
    frame(cx, handle, |window, cx| {
        assert!(window.find("songs-nomatch").visible());
        window.click("songs-scope-all", cx);
    });
    page.update(cx, |page, cx| page.set_search("nothing like it".into(), cx));
    frame(cx, handle, |window, _| {
        assert!(window.find("songs-nomatch").visible());
    });
    page.update(cx, |page, cx| page.set_search("my song".into(), cx));
    frame(cx, handle, |window, _| {
        assert!(window.try_find("songs-nomatch").is_none());
        assert!(window.find("collection-open-Mine").visible());
    });
}

#[test]
fn box_titles_and_installed_songs() {
    assert_eq!(box_title("#GENRE:x\n#TITLE: Mine \n"), Some("Mine".into()));
    assert_eq!(box_title("#TITLE:   \n"), None);
    let song = ScannedSong {
        rel_path: "a/b".into(),
        unique_id: Some("id".into()),
        title: None,
        tja_md5s: vec!["m".into()],
        difficulties: Vec::new(),
        side: None,
    };
    let installed = installed_of(&[song]);
    assert_eq!(installed["id"].chart_relative_path, "a/b");
}

/// The page over a library with one folder of the user's own, selected.
fn open_own_folder(cx: &mut TestAppContext) -> (WindowHandle<Root>, Entity<SongsPage>) {
    let (handle, page) = open(cx, |songs| write_song(songs, "Mine/Song"));
    show_folder(cx, handle, &page, "Mine");
    wait_until(cx, |cx| page.read_with(cx, |page, _| page.box_text.is_some()));
    (handle, page)
}

fn write_song(songs: &Path, rel: &str) {
    let dir = songs.join(rel);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("song.tja"), CHART).unwrap();
}

fn show_folder(cx: &mut TestAppContext, handle: WindowHandle<Root>, page: &Entity<SongsPage>, rel: &str) {
    frame(cx, handle, |window, cx| {
        page.update(cx, |page, cx| page.select_folder(rel.into(), window, cx))
    });
}

#[gpui::test]
fn a_folder_not_on_disk_offers_its_download(cx: &mut TestAppContext) {
    let (handle, page) = open(cx, |_| {});
    page.update(cx, |page, cx| {
        page.set_catalog(vec![catalog_entry("a", "01 Pop\\A")]);
        cx.notify();
    });
    frame(cx, handle, |_, _| {});
    show_folder(cx, handle, &page, "01 Pop");
    frame(cx, handle, |window, _| {
        assert!(window.find("folder-notice").visible());
        assert!(window.find("folder-get").visible());
        assert!(window.try_find("box-editor").is_none());
        assert!(window.try_find("folder-delete").is_none());
    });
}

#[gpui::test]
fn an_own_folder_shows_its_actions_and_saves_its_form(cx: &mut TestAppContext) {
    let (handle, page) = open_own_folder(cx);
    frame(cx, handle, |window, _| {
        for id in ["folder-open", "folder-new", "folder-delete", "folder-jacket"] {
            assert!(window.find(id).visible(), "{id}");
        }
    });
    let editor = page.read_with(cx, |page, _| page.box_editor.clone());
    let unsaved = |cx: &mut TestAppContext| page.read_with(cx, |page, cx| page.has_unsaved_edits(cx));
    editor.update(cx, |editor, cx| editor.set("#GENRE", "Pop", cx));
    assert!(unsaved(cx));
    frame(cx, handle, |window, cx| {
        page.update(cx, |page, cx| page.discard_edits(window, cx))
    });
    assert!(!unsaved(cx));

    editor.update(cx, |editor, cx| {
        editor.set("#GENRE", "Rock", cx);
        cx.emit(SaveBoxDef(editor.text().unwrap()));
    });
    wait_until(cx, |cx| {
        page.read_with(cx, |page, _| !page.saving_box && page.box_file_exists)
    });
    frame(cx, handle, |_, _| {});
    assert!(!unsaved(cx));

    // asks first
    frame(cx, handle, |window, cx| window.click("folder-delete", cx));
    frame(cx, handle, |window, _| assert!(window.find("dialog").visible()));
}

#[gpui::test]
fn edits_of_a_deleted_folder_do_not_move_to_the_next(cx: &mut TestAppContext) {
    // neither has a box.def
    let (handle, page) = open(cx, |songs| {
        write_song(songs, "Mine/Song");
        write_song(songs, "Other/Song");
    });
    show_folder(cx, handle, &page, "Mine");
    wait_until(cx, |cx| page.read_with(cx, |page, _| page.box_text.is_some()));
    frame(cx, handle, |_, _| {});
    let editor = page.read_with(cx, |page, _| page.box_editor.clone());
    editor.update(cx, |editor, cx| editor.set("#TITLE", "Edited", cx));
    page.update(cx, |page, cx| page.delete_entry("Mine".into(), "Mine".into(), cx));
    wait_until(cx, |cx| page.read_with(cx, |page, _| page.selected_folder.is_none()));
    show_folder(cx, handle, &page, "Other");
    wait_until(cx, |cx| page.read_with(cx, |page, _| page.box_text.is_some()));
    frame(cx, handle, |_, _| {});
    assert_eq!(editor.read_with(cx, |editor, _| editor.text()).as_deref(), Some(""));
}

#[gpui::test]
fn deleting_leaves_a_selection_made_meanwhile(cx: &mut TestAppContext) {
    let (handle, page) = open(cx, |songs| {
        write_song(songs, "Mine/Song");
        write_song(songs, "Other/Song");
    });
    show_folder(cx, handle, &page, "Mine");
    page.update(cx, |page, cx| page.delete_entry("Mine".into(), "Mine".into(), cx));
    show_folder(cx, handle, &page, "Other");
    wait_until(cx, |cx| page.read_with(cx, |page, _| page.all_scanned.len() == 1));
    let selected = page.read_with(cx, |page, _| page.selected_folder.clone());
    assert_eq!(selected.as_deref(), Some("Other"));
}

#[gpui::test]
fn songs_installed_during_a_scan_stay_installed(cx: &mut TestAppContext) {
    let (_, page) = open(cx, |_| {});
    // the scan finds nothing: the song arrives behind it
    page.update(cx, |page, cx| {
        page.crawl_songs(cx);
        let song = LocalSong {
            chart_md5s: vec!["md5".into()],
            chart_relative_path: "01 Pop/A".into(),
        };
        page.record_installed("a".into(), song, false, cx);
    });
    wait_until(cx, |cx| page.read_with(cx, |page, _| !page.scanning));
    assert!(page.read_with(cx, |page, _| page.current_songs.contains_key("a")));
}

#[gpui::test]
fn an_official_folder_is_read_only(cx: &mut TestAppContext) {
    let (handle, page) = open(cx, |songs| write_song(songs, "01 Pop/A"));
    page.update(cx, |page, cx| {
        page.set_catalog(vec![catalog_entry("a", "01 Pop\\A")]);
        cx.notify();
    });
    frame(cx, handle, |_, _| {});
    show_folder(cx, handle, &page, "01 Pop");
    wait_until(cx, |cx| page.read_with(cx, |page, _| page.box_text.is_some()));
    frame(cx, handle, |window, _| {
        assert!(window.find("folder-open").visible());
        for id in ["folder-delete", "folder-jacket", "box-save"] {
            assert!(window.try_find(id).is_none(), "{id}");
        }
    });
}

fn press(cx: &mut TestAppContext, handle: WindowHandle<Root>, key: &str) {
    frame(cx, handle, |window, cx| window.press(key, cx));
    cx.run_until_parked();
}

/// Index of the focused row while `key` is pressed `times` times.
fn focused_rows(
    cx: &mut TestAppContext,
    handle: WindowHandle<Root>,
    page: &Entity<SongsPage>,
    key: &str,
    times: usize,
) -> Vec<Option<usize>> {
    (0..times)
        .map(|_| {
            press(cx, handle, key);
            frame(cx, handle, |window, cx| {
                page.read(cx)
                    .row_focus
                    .iter()
                    .position(|focus| focus.is_focused(window))
            })
        })
        .collect()
}

#[gpui::test]
fn rows_are_reached_by_keyboard_and_tab_leaves_the_list(cx: &mut TestAppContext) {
    let (handle, page) = open(cx, |songs| {
        for i in 0..40 {
            write_song(songs, &format!("Mine/Song {i:02}"));
        }
    });
    frame(cx, handle, |window, cx| {
        let first = page.read(cx).row_focus[0].clone();
        window.focus(&first, cx);
    });
    // opens the collection
    press(cx, handle, "enter");
    frame(cx, handle, |_, _| {});
    let rows = page.read_with(cx, |page, _| page.rows.len());
    assert_eq!(rows, 43);
    assert_eq!(
        page.read_with(cx, |page, _| page.open_collection.clone()).as_deref(),
        Some("Mine")
    );

    // down goes through every song, past the header, and scrolls
    let down = focused_rows(cx, handle, &page, "down", 40);
    assert_eq!(down[..3], [Some(2), Some(3), Some(4)]);
    assert_eq!(down[39], Some(41));
    assert!(page.read_with(cx, |page, _| page.list.logical_scroll_top().item_ix > 10));
    press(cx, handle, "enter");
    assert_eq!(
        page.read_with(cx, |page, _| page.selected_key.clone()).as_deref(),
        Some("Mine/Song 39")
    );
    assert_eq!(focused_rows(cx, handle, &page, "up", 1), [Some(40)]);

    // tab stops only on rows in view, then leaves
    frame(cx, handle, |window, cx| {
        page.update(cx, |page, cx| {
            page.list.scroll_to(gpui_kit::ListOffset::default());
            window.focus(&page.row_focus[0], cx);
        })
    });
    let tabs = focused_rows(cx, handle, &page, "tab", 40);
    let left = tabs.iter().position(Option::is_none).expect("tab leaves the list");
    assert!(left < 30, "{tabs:?}");
}

#[gpui::test]
fn a_crown_opens_the_scores_of_its_chart(cx: &mut TestAppContext) {
    let (handle, page) = open(cx, |_| {});
    page.update(cx, |page, cx| {
        page.set_catalog(vec![catalog_entry("a", "01 Pop\\A"), catalog_entry("b", "01 Pop\\B")]);
        page.set_hof(cx);
    });
    frame(cx, handle, |_, _| {});
    let keys = page.read_with(cx, |page, _| {
        let pop = find_folder(&page.library, "01 Pop").unwrap();
        pop.entries.iter().map(|entry| entry.key.clone()).collect::<Vec<_>>()
    });
    let show = |cx: &mut TestAppContext, key: &str| {
        frame(cx, handle, |window, cx| {
            page.update(cx, |page, cx| page.select_entry(key, window, cx))
        });
    };
    show(cx, &keys[1]);
    frame(cx, handle, |window, _| {
        assert!(window.try_find(("songs-detail-crown", 0usize)).is_none())
    });
    show(cx, &keys[0]);
    frame(cx, handle, |window, cx| {
        window.click(("songs-detail-crown", 0usize), cx)
    });
    frame(cx, handle, |window, _| assert!(window.find("dialog").visible()));
}
