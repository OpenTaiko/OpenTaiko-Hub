//! Songs dialogs and panels.

use gpui_kit::{AnyElement, App, Context, IntoElement as _, Window};
use hub_model::types::Course;

use super::{
    SongsPage, audio_player::SongAudio, base_or_toast, migration::open_migration, name_prompt::open_name_prompt,
};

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

    /// Unsaved folder settings, which a new selection would drop.
    pub(super) fn has_unsaved_edits(&self, cx: &App) -> bool {
        self.selected_folder_node().is_some_and(|node| node.on_disk) && self.box_editor.read(cx).is_unsaved()
    }

    pub(super) fn discard_edits(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.box_editor.update(cx, |editor, cx| editor.discard(window, cx));
    }

    /// Asks for the name of a new folder under `parent_rel`, then creates it.
    pub fn new_folder(&mut self, parent_rel: String, window: &mut Window, cx: &mut Context<Self>) {
        let page = cx.entity().downgrade();
        let taken = self.taken_under(&parent_rel);
        open_name_prompt(window, cx, taken, move |name, window, cx| {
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
        let Some(global) = base_or_toast("songs.migrate.error", cx) else {
            return;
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
