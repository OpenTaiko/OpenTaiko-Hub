//! Songs dialogs and panels.

use gpui_kit::{
    AnyElement, AppContext as _, Context, Entity, IntoElement as _, ParentElement as _, Styled as _, Subscription,
    Window, div, px,
};
use hub_model::types::Course;

use super::{
    SongsPage,
    audio_player::{AudioPlayer, SongAudio},
    detail::PANEL_W,
    folder_detail::{FolderDetail, FolderDetailEvent, FolderNode, FolderProps},
    migration::open_migration,
    name_prompt::{NamePrompt, open_name_prompt},
    songs_base,
};
use crate::{components::push_toast_later, errors::error_toast, i18n::t};

/// The player and the folder panel, made once with the page.
pub(super) fn make_views(
    window: &mut Window,
    cx: &mut Context<SongsPage>,
) -> (Entity<AudioPlayer>, Entity<FolderDetail>, Subscription) {
    let player = cx.new(|cx| AudioPlayer::new(window, cx));
    let folder = cx.new(|cx| FolderDetail::new(window, cx));
    let subscription = cx.subscribe_in(
        &folder,
        window,
        |this: &mut SongsPage, _, event: &FolderDetailEvent, window, cx| match event.clone() {
            FolderDetailEvent::SaveBox(text) => this.save_box_def(text, cx),
            FolderDetailEvent::OpenFolder(rel) => this.open_genre_folder(&rel, cx),
            FolderDetailEvent::GetFolder(rel) => this.download_folder(&rel, cx),
            FolderDetailEvent::NewFolder(rel) => this.new_folder(rel, window, cx),
            FolderDetailEvent::Delete(rel) => this.delete_folder(&rel, window, cx),
            FolderDetailEvent::PickArchives(rel) => this.pick_archives(rel, cx),
            FolderDetailEvent::PickJacket(rel) => this.pick_jacket(rel, cx),
        },
    );
    (player, folder, subscription)
}

impl SongsPage {
    /// What the player should hold for the selection; None stops it.
    fn wanted_audio(&self) -> Option<SongAudio> {
        if self.selected_folder.is_some() {
            return None;
        }
        let entry = self.selected_entry()?;
        // a Dan course is a list of other songs: nothing of its own to play
        let is_dan = entry.levels.contains_key(&Course::Dan);
        let local = if self.media_for.as_deref() == Some(entry.rel_path.as_str()) {
            self.song_audio.clone()
        } else {
            None
        };
        let playable = !is_dan && (entry.catalog.is_some() || local.is_some());
        playable.then(|| SongAudio {
            catalog: entry.catalog.clone(),
            title: entry.label.clone(),
            subtitle: entry.subtitle.clone(),
            local,
        })
    }

    /// Hands the player its song, or stops it.
    pub(super) fn sync_player(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let song = self.wanted_audio();
        self.player.update(cx, |player, cx| player.set_song(song, window, cx));
    }

    /// Preview player of the selected song.
    pub(super) fn render_player(&mut self) -> Option<AnyElement> {
        self.wanted_audio()
            .is_some()
            .then(|| self.player.clone().into_any_element())
    }

    /// Panel of the selected folder.
    pub(super) fn render_folder_detail(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let node = self.selected_folder_node().map(FolderNode::from).unwrap_or_default();
        let props = FolderProps {
            node,
            box_text: self.box_text.clone(),
            box_file_exists: self.box_file_exists,
            saving: self.saving_box,
            busy: self.bulk_busy || self.song_busy() || self.scanning,
            drop_active: self.drop_active,
            importing: self.importing,
            scanning: self.scanning,
            jacket: self.folder_jacket.clone(),
        };
        self.folder_detail
            .update(cx, |panel, cx| panel.set_props(props, window, cx));
        div()
            .flex_none()
            .w(px(PANEL_W))
            .h_full()
            .child(self.folder_detail.clone())
            .into_any_element()
    }

    /// Unsaved folder settings, which a new selection would drop.
    pub(super) fn has_unsaved_edits(&self, cx: &gpui_kit::App) -> bool {
        self.selected_folder.is_some() && self.folder_detail.read(cx).is_unsaved(cx)
    }

    pub(super) fn discard_edits(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.folder_detail.update(cx, |panel, cx| panel.discard(window, cx));
    }

    /// Asks for the name of a new folder under `parent_rel`, then creates it.
    pub fn new_folder(&mut self, parent_rel: String, window: &mut Window, cx: &mut Context<Self>) {
        let page = cx.entity().downgrade();
        let prompt = NamePrompt {
            title: t("songs.folder.new_folder"),
            label: t("songs.folder.new_prompt"),
            placeholder: t("songs.folder.new_placeholder"),
            confirm: t("songs.folder.create"),
            taken: self.taken_under(&parent_rel),
        };
        open_name_prompt(window, cx, prompt, move |name, window, cx| {
            let parent = parent_rel.clone();
            page.update(cx, |this, cx| this.create_folder(parent, name, window, cx))
                .ok();
        });
    }

    /// Opens the transfer dialog of one instance; conflicts are decided there.
    pub(super) fn open_migration(&mut self, instance_id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(candidate) = self
            .migration_candidates
            .iter()
            .find(|c| c.instance.id == instance_id)
            .cloned()
        else {
            return;
        };
        let global = match songs_base(cx) {
            Ok(global) => global,
            Err(error) => {
                push_toast_later(cx, error_toast("songs.migrate.error", &error));
                return;
            }
        };
        self.migration_open = true;
        cx.notify();
        let (closed, applied) = (cx.entity().downgrade(), cx.entity().downgrade());
        let id = instance_id.to_string();
        open_migration(
            window,
            cx,
            candidate,
            global,
            self.catalog_by_id.clone(),
            move |_, cx| {
                closed
                    .update(cx, |this, cx| {
                        this.migration_open = false;
                        cx.notify();
                    })
                    .ok();
            },
            move |_, cx| {
                applied.update(cx, |this, cx| this.migration_applied(&id, cx)).ok();
            },
        );
    }
}
