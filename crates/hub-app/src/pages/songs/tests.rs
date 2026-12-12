use std::path::Path;

use gpui_kit as gpui;
use gpui_kit::{TestAppContext, WindowHandle, component::Root, test::TestWindowExt as _};

use super::*;
use crate::test_support::{install_test_backend, open_window, wait_until};

const CHART: &str = "TITLE:My Song\nSUBTITLE:--Someone\nBPM:120\nWAVE:song.ogg\nCOURSE:Oni\nLEVEL:8\n#START\n#END\n";

/// Opens the page over a test backend; `setup` gets the shared Songs folder first.
fn open(cx: &mut TestAppContext, setup: impl FnOnce(&Path)) -> (WindowHandle<Root>, Entity<SongsPage>) {
    let base = cx.update(install_test_backend);
    setup(&base.join("hub").join("Songs"));
    let (handle, page) = open_window(cx, |window, cx| cx.new(|cx| SongsPage::new(window, cx)));
    wait_until(cx, |cx| page.read_with(cx, |page, _| !page.scanning()));
    (handle, page)
}

fn frame(cx: &mut TestAppContext, handle: WindowHandle<Root>) {
    cx.update_window(handle.into(), |_, window, cx| window.render_frame(cx))
        .unwrap();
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
    frame(cx, handle);
    cx.update_window(handle.into(), |_, window, _| {
        assert!(window.find("page-songs").visible());
        assert!(window.find("songs-nomatch").visible());
        assert!(window.find("songs-intro").visible());
    })
    .unwrap();
}

#[gpui::test]
fn a_catalog_with_nothing_installed_offers_everything(cx: &mut TestAppContext) {
    let (handle, page) = open(cx, |_| {});
    page.update(cx, |page, cx| {
        page.set_catalog(vec![catalog_entry("a", "01 Pop\\A"), catalog_entry("b", "01 Pop\\B")]);
        cx.notify();
    });
    frame(cx, handle);
    page.read_with(cx, |page, _| {
        assert_eq!(page.library().total_count, 2);
        assert_eq!(page.library().installed_count, 0);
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
    frame(cx, handle);
    assert!(page.read_with(cx, |page, _| page.rows.is_empty()));
    page.update(cx, |page, cx| {
        page.scanning = true;
        cx.notify();
    });
    frame(cx, handle);
    assert!(page.read_with(cx, |page, _| !page.rows.is_empty()));
    page.update(cx, |page, cx| {
        page.scanning = false;
        cx.notify();
    });
    frame(cx, handle);
    assert!(page.read_with(cx, |page, _| page.rows.is_empty()));
}

#[gpui::test]
fn a_new_folder_asks_before_dropping_box_def_edits(cx: &mut TestAppContext) {
    let (handle, page) = open(cx, |songs| {
        let dir = songs.join("Mine").join("Song");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("song.tja"), CHART).unwrap();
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
    frame(cx, handle);
    let editor = page.read_with(cx, |page, cx| page.folder_detail.read(cx).editor().clone());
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
        let dir = songs.join("My Charts").join("Song");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("song.tja"), CHART).unwrap();
    });
    page.read_with(cx, |page, _| {
        assert_eq!(page.library().installed_count, 1);
    });
    frame(cx, handle);
    cx.update_window(handle.into(), |_, window, cx| {
        window.click("collection-open-My Charts", cx);
    })
    .unwrap();
    cx.run_until_parked();
    page.read_with(cx, |page, _| {
        assert_eq!(page.selected_folder.as_deref(), Some("My Charts"));
        assert_eq!(page.open_collection.as_deref(), Some("My Charts"));
    });
    frame(cx, handle);
    cx.update_window(handle.into(), |_, window, cx| {
        window.click("song-row-My Charts/Song", cx);
    })
    .unwrap();
    cx.run_until_parked();
    page.read_with(cx, |page, _| {
        assert_eq!(page.selected_key.as_deref(), Some("My Charts/Song"));
        assert_eq!(page.selected_folder, None);
        let entry = page.selected_entry().unwrap();
        assert_eq!(entry.status, hub_model::library::EntryStatus::Custom);
    });
    frame(cx, handle);
    cx.update_window(handle.into(), |_, window, _| {
        assert!(window.find("songs-detail-path").visible());
        assert!(window.find("songs-detail-delete").visible());
    })
    .unwrap();
}

#[gpui::test]
fn scope_and_search_narrow_the_list(cx: &mut TestAppContext) {
    let (handle, page) = open(cx, |songs| {
        let dir = songs.join("Mine").join("Song");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("song.tja"), CHART).unwrap();
    });
    frame(cx, handle);
    cx.update_window(handle.into(), |_, window, cx| {
        assert!(window.try_find("songs-nomatch").is_none());
        window.click("songs-scope-updates", cx);
    })
    .unwrap();
    cx.run_until_parked();
    frame(cx, handle);
    cx.update_window(handle.into(), |_, window, cx| {
        assert!(window.find("songs-nomatch").visible());
        window.click("songs-scope-all", cx);
    })
    .unwrap();
    page.update(cx, |page, cx| page.set_search("nothing like it".into(), cx));
    frame(cx, handle);
    cx.update_window(handle.into(), |_, window, _| {
        assert!(window.find("songs-nomatch").visible());
    })
    .unwrap();
    page.update(cx, |page, cx| page.set_search("my song".into(), cx));
    frame(cx, handle);
    cx.update_window(handle.into(), |_, window, _| {
        assert!(window.try_find("songs-nomatch").is_none());
        assert!(window.find("collection-open-Mine").visible());
    })
    .unwrap();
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
