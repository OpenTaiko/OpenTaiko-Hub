//! Songs tab: the shared song library.

use std::{
    cell::RefCell,
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
    rc::Rc,
    sync::Arc,
    time::Duration,
};

use gpui_kit::{
    AppContext as _, Context, Entity, ExternalPaths, Image, InteractiveElement as _, IntoElement, ListAlignment,
    ListState, ParentElement as _, Render, SharedString, Styled as _, Subscription, Task, TestSupportExt as _, Window,
    component::{
        h_flex,
        input::{InputEvent, InputState},
        v_flex,
    },
    px,
};
use hub_core::{
    Error, Guard, Instance, Jobs, PickKind,
    migrate::DuplicateFolder,
    services::{
        hof::HallOfFame,
        soundtrack::{BulkReport, BulkStep, GenreMetadata, GenreUpdate, PendingSong, RemoteIndex, SongFailure},
    },
};
use hub_model::{
    library::{BuildInput, LibraryEntry, LibraryFolder, Scope, build_library_tree, pending_under, view_of},
    soundtrack::song_genre_paths,
    titles::{localized_title, title_search_terms},
    types::{Course, LocalSong, ScannedGenre, ScannedSong, SongArtists, SoundtrackEntry},
};

use crate::{
    activity::{ActivityArea, Job, start_job},
    components::{Confirm, Toast, confirm, instance_bar::open_folder, push_toast_later},
    errors::{describe, error_toast},
    i18n::{t, t_args},
    instances::InstanceStore,
    runtime::{self, TaskPanicked},
    state::Backend,
};

mod art;
mod detail;
mod header;
mod hof_dialog;
mod parts;
mod rows;

pub mod audio_player;
pub mod box_def_editor;
pub mod folder_detail;
pub mod migration;
pub mod name_prompt;

use art::ArtCache;
use rows::Row;

/// Live scan results are shown this often.
const LIVE_SCAN_FLUSH: Duration = Duration::from_millis(300);
/// Songs a bulk run finished are folded into the library this often.
const INSTALLED_FLUSH: Duration = Duration::from_millis(250);
/// Typing waits this long before the view is rebuilt.
const SEARCH_DELAY: Duration = Duration::from_millis(150);
/// Folder images, in the order the game looks for them.
const JACKET_NAMES: [&str; 3] = ["default.png", "default.jpg", "default.webp"];

/// What the header shows while a bulk download runs.
#[derive(Clone, Debug, PartialEq)]
pub struct BulkStatus {
    pub done: usize,
    pub total: usize,
    pub mb_left: f64,
    /// After a cancel: only the genre folders of the songs that arrived are finished.
    pub finishing: bool,
}

/// An instance whose own Songs folder holds charts to move to the shared library.
#[derive(Clone, Debug)]
pub struct MigrationCandidate {
    pub instance: Instance,
    pub count: usize,
    pub src_path: PathBuf,
}

/// An instance with chart-less folders the shared library already provides.
#[derive(Clone)]
pub struct DuplicateCandidate {
    pub instance: Instance,
    pub src_path: PathBuf,
    pub global_songs: PathBuf,
    pub folders: Vec<DuplicateFolder>,
}

/// Songs found while a scan runs, shown on a first scan.
#[derive(Default)]
struct LiveScan {
    songs: Vec<ScannedSong>,
    found: usize,
    dirty: bool,
}

enum BulkMsg {
    Percent(String, f64),
    Step(BulkStep),
}

/// Songs tab.
pub struct SongsPage {
    // soundtrack
    catalog: Vec<Arc<SoundtrackEntry>>,
    catalog_by_id: Arc<HashMap<String, Arc<SoundtrackEntry>>>,
    search_terms: HashMap<String, Vec<String>>,
    catalog_failed: bool,
    // library on disk
    current_songs: HashMap<String, LocalSong>,
    all_scanned: Vec<ScannedSong>,
    scanned_genres: HashMap<String, ScannedGenre>,
    scan_found: usize,
    scanning: bool,
    scan_gen: u64,
    live: LiveScan,
    scan_task: Option<Task<()>>,
    flush_task: Option<Task<()>>,
    // tree, view and rows
    library: LibraryFolder,
    view: Option<LibraryFolder>,
    tree_locale: &'static str,
    tree_dirty: bool,
    view_dirty: bool,
    rows_dirty: bool,
    /// library_empty() when the rows were built
    rows_built_empty: bool,
    rows: Rc<Vec<Row>>,
    row_keys: Vec<String>,
    list: ListState,
    // browser
    scope: Scope,
    search: String,
    search_input: Entity<InputState>,
    search_locale: &'static str,
    search_task: Option<Task<()>>,
    open_collection: Option<String>,
    sub_open: HashSet<String>,
    selected_key: Option<String>,
    selected_folder: Option<String>,
    // folder panel
    box_text: Option<String>,
    box_file_exists: bool,
    saving_box: bool,
    importing: bool,
    drop_active: bool,
    folder_jacket: Option<Arc<Image>>,
    // song media
    media_for: Option<String>,
    song_jacket: Option<Arc<Image>>,
    song_audio: Option<PathBuf>,
    // downloads
    progress: HashMap<String, f64>,
    bulk_busy: bool,
    bulk_status: Option<BulkStatus>,
    bulk_job: Option<Job>,
    bulk_cancel_requested: bool,
    active_single: usize,
    remote: RemoteIndex,
    genres: GenreMetadata,
    installed_pending: HashMap<String, LocalSong>,
    installed_timer: Option<Task<()>>,
    // hall of fame, artists
    hof: Option<Arc<HallOfFame>>,
    artists: Arc<HashMap<String, SongArtists>>,
    // other instances
    migration_candidates: Vec<MigrationCandidate>,
    duplicate_candidates: Vec<DuplicateCandidate>,
    duplicate_busy: bool,
    migration_open: bool,
    /// a check ran over a loaded instance list
    instances_checked: bool,
    art: ArtCache,
    player: Entity<audio_player::AudioPlayer>,
    folder_detail: Entity<folder_detail::FolderDetail>,
    _subscriptions: Vec<Subscription>,
}

/// Shared Songs folder, or the error the old `GetGlobalSongsPath` gave.
fn songs_base(cx: &gpui_kit::App) -> Result<PathBuf, Error> {
    cx.try_global::<Backend>()
        .and_then(|backend| backend.paths.global_songs())
        .ok_or_else(|| Error::from("The Hub has no data folder"))
}

/// Handles the background work needs.
fn handles(cx: &gpui_kit::App) -> (Guard, Jobs, PathBuf) {
    let backend = cx.global::<Backend>();
    (
        backend.guard.clone(),
        backend.jobs.clone(),
        backend.paths.cache_dir.clone(),
    )
}

/// A task result with a panic turned into an error.
fn settled<T>(result: Result<Result<T, Error>, TaskPanicked>) -> Result<T, Error> {
    result.unwrap_or_else(|panic| Err(Error::from(panic.to_string())))
}

/// uniqueId to the chart as installed, from scanned songs.
fn installed_of(songs: &[ScannedSong]) -> HashMap<String, LocalSong> {
    songs
        .iter()
        .filter_map(|song| {
            let id = song.unique_id.clone()?;
            Some((
                id,
                LocalSong {
                    chart_md5s: song.tja_md5s.clone(),
                    chart_relative_path: song.rel_path.clone(),
                },
            ))
        })
        .collect()
}

/// The first `#TITLE:` value of a box.def, trimmed; None when empty.
fn box_title(text: &str) -> Option<String> {
    text.lines()
        .find_map(|line| line.strip_prefix("#TITLE:"))
        .map(str::trim)
        .filter(|t| !t.is_empty())
        .map(String::from)
}

pub(crate) fn find_entry<'a>(node: &'a LibraryFolder, key: &str) -> Option<&'a LibraryEntry> {
    node.entries
        .iter()
        .find(|e| e.key == key)
        .or_else(|| node.children.values().find_map(|c| find_entry(c, key)))
}

pub(crate) fn find_folder<'a>(node: &'a LibraryFolder, rel_path: &str) -> Option<&'a LibraryFolder> {
    if node.rel_path == rel_path {
        return Some(node);
    }
    node.children.values().find_map(|c| find_folder(c, rel_path))
}

/// Reads a picture in the library; None when it is absent or unreadable.
async fn read_image(guard: &Guard, base: &Path, rel: &str) -> Option<Arc<Image>> {
    let bytes = hub_core::library::read_library_file(guard, base, rel).await.ok()??;
    art::image_of(bytes).map(Arc::new)
}

/// `name` inside the library folder `rel` ("" is the library itself).
fn rel_join(rel: &str, name: &str) -> String {
    if rel.is_empty() {
        name.to_string()
    } else {
        format!("{rel}/{name}")
    }
}

/// Asks for files of `kind` in a native dialog.
async fn pick_paths(filter: String, kind: PickKind, multiple: bool) -> Vec<PathBuf> {
    let dialog = rfd::AsyncFileDialog::new().add_filter(filter, kind.extensions());
    if multiple {
        dialog
            .pick_files()
            .await
            .unwrap_or_default()
            .into_iter()
            .map(|f| f.path().to_path_buf())
            .collect()
    } else {
        dialog
            .pick_file()
            .await
            .map(|f| vec![f.path().to_path_buf()])
            .unwrap_or_default()
    }
}

/// Picked files after the extension check; the first refused one is the error.
fn checked_picks(paths: Vec<PathBuf>, kind: PickKind) -> Result<Vec<PathBuf>, Error> {
    paths.iter().map(|p| hub_core::guard::check_picked(p, kind)).collect()
}

impl SongsPage {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let mut page = Self::empty(window, cx);
        page.crawl_songs(cx);
        // no network in unit tests
        if !cfg!(test) {
            page.load_catalog(true, cx);
        }
        page
    }

    /// The page with nothing loaded.
    fn empty(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let search_input = cx.new(|cx| InputState::new(window, cx));
        let (player, folder_detail, folder_events) = parts::make_views(window, cx);
        let mut subscriptions = vec![
            cx.subscribe(&search_input, |this, input, event: &InputEvent, cx| {
                if matches!(event, InputEvent::Change) {
                    let value = input.read(cx).value().to_string();
                    this.queue_search(value, cx);
                }
            }),
            folder_events,
            // decoded pictures live in the app until released
            cx.on_release(|this, cx| {
                art::replace_image(&mut this.folder_jacket, None, cx);
                this.release_media(cx);
                this.art.clear(cx);
            }),
        ];
        // migration check once the instance list is read
        if let Some(store) = InstanceStore::try_global(cx) {
            subscriptions.push(cx.observe(&store, |this, store, cx| {
                if store.read(cx).ready() && !this.instances_checked && !this.scanning {
                    this.check_migrations(cx);
                }
            }));
        }
        Self {
            catalog: Vec::new(),
            catalog_by_id: Arc::default(),
            search_terms: HashMap::new(),
            catalog_failed: false,
            current_songs: HashMap::new(),
            all_scanned: Vec::new(),
            scanned_genres: HashMap::new(),
            scan_found: 0,
            scanning: false,
            scan_gen: 0,
            live: LiveScan::default(),
            scan_task: None,
            flush_task: None,
            library: build_library_tree(&BuildInput {
                scanned: &[],
                genres: &[],
                catalog: &[],
                installed: &HashMap::new(),
                label_for: &|_, fallback| fallback.to_string(),
                subtitle_for: None,
            }),
            view: None,
            tree_locale: "",
            tree_dirty: true,
            view_dirty: true,
            rows_dirty: true,
            rows_built_empty: false,
            rows: Rc::new(Vec::new()),
            row_keys: Vec::new(),
            list: ListState::new(0, ListAlignment::Top, px(600.)),
            scope: Scope::All,
            search: String::new(),
            search_input,
            search_locale: "",
            search_task: None,
            open_collection: None,
            sub_open: HashSet::new(),
            selected_key: None,
            selected_folder: None,
            box_text: None,
            box_file_exists: false,
            saving_box: false,
            importing: false,
            drop_active: false,
            folder_jacket: None,
            media_for: None,
            song_jacket: None,
            song_audio: None,
            progress: HashMap::new(),
            bulk_busy: false,
            bulk_status: None,
            bulk_job: None,
            bulk_cancel_requested: false,
            active_single: 0,
            remote: RemoteIndex::default(),
            genres: GenreMetadata::default(),
            installed_pending: HashMap::new(),
            installed_timer: None,
            hof: None,
            artists: Arc::default(),
            migration_candidates: Vec::new(),
            duplicate_candidates: Vec::new(),
            duplicate_busy: false,
            migration_open: false,
            instances_checked: false,
            art: ArtCache::default(),
            player,
            folder_detail,
            _subscriptions: subscriptions,
        }
    }

    // -- state read by the views

    fn song_busy(&self) -> bool {
        self.active_single > 0
    }

    /// Rows are blocked while scanning or while a bulk run owns them.
    fn rows_disabled(&self) -> bool {
        self.bulk_busy || self.scanning
    }

    /// A folder run needs the tab to itself.
    fn bulk_disabled(&self) -> bool {
        self.bulk_busy || self.song_busy() || self.scanning
    }

    fn library_empty(&self) -> bool {
        !self.scanning && self.library.installed_count == 0 && self.library.total_count > 0
    }

    pub fn scanning(&self) -> bool {
        self.scanning
    }

    pub fn library(&self) -> &LibraryFolder {
        &self.library
    }

    pub fn selected_entry(&self) -> Option<&LibraryEntry> {
        self.selected_key
            .as_deref()
            .and_then(|key| find_entry(&self.library, key))
    }

    pub fn selected_folder_node(&self) -> Option<&LibraryFolder> {
        self.selected_folder
            .as_deref()
            .and_then(|rel| find_folder(&self.library, rel))
    }

    // -- catalog, hall of fame, artists

    fn load_catalog(&mut self, then_extras: bool, cx: &mut Context<Self>) {
        self.catalog_failed = false;
        cx.notify();
        let (_, _, cache) = handles(cx);
        let language = hub_i18n::system_language_tag();
        runtime::spawn_on(
            cx,
            async move { hub_core::services::soundtrack::fetch_catalog(&cache, &language).await },
            move |this, result, cx| {
                match settled(result) {
                    Ok(list) => this.set_catalog(list),
                    Err(error) => {
                        log::error!("Failed to fetch the soundtrack catalog: {error}");
                        this.set_catalog(Vec::new());
                        this.catalog_failed = true;
                    }
                }
                if then_extras {
                    this.load_hall_of_fame(cx);
                    this.load_artists(cx);
                }
                cx.notify();
            },
        )
        .detach();
    }

    /// Replaces the catalog.
    pub fn set_catalog(&mut self, list: Vec<SoundtrackEntry>) {
        self.catalog = list.into_iter().map(Arc::new).collect();
        self.catalog_by_id = Arc::new(self.catalog.iter().map(|s| (s.unique_id.clone(), s.clone())).collect());
        self.search_terms = self
            .catalog
            .iter()
            .map(|s| (s.unique_id.clone(), title_search_terms(s)))
            .collect();
        self.tree_dirty = true;
    }

    fn load_hall_of_fame(&mut self, cx: &mut Context<Self>) {
        let (_, _, cache) = handles(cx);
        runtime::spawn_on(
            cx,
            async move { hub_core::services::hof::load_hall_of_fame(&cache).await },
            |this, result, cx| match settled(result) {
                Ok(hof) => {
                    this.hof = Some(Arc::new(hof));
                    cx.notify();
                }
                Err(error) => log::error!("Failed to load HoF data: {error}"),
            },
        )
        .detach();
    }

    fn load_artists(&mut self, cx: &mut Context<Self>) {
        let (_, _, cache) = handles(cx);
        runtime::spawn_on(
            cx,
            async move { hub_core::services::artists::load_song_artists(&cache).await },
            |this, result, cx| match settled(result) {
                Ok(map) => {
                    this.artists = Arc::new(map);
                    cx.notify();
                }
                Err(error) => log::error!("Failed to load artist info: {error}"),
            },
        )
        .detach();
    }

    // -- scan

    /// Scans the shared Songs folder; a first scan shows songs as they are found.
    pub fn crawl_songs(&mut self, cx: &mut Context<Self>) {
        self.scanning = true;
        self.scan_found = 0;
        self.scan_gen += 1;
        self.live = LiveScan::default();
        self.flush_task = None;
        cx.notify();
        let generation = self.scan_gen;
        // a library already on screen stays until the result replaces it
        let show_live = self.all_scanned.is_empty();
        let base = match songs_base(cx) {
            Ok(base) => base,
            Err(error) => {
                push_toast_later(cx, error_toast("songs.error.scan_failed", &error));
                self.scanning = false;
                self.check_migrations(cx);
                return;
            }
        };
        let (guard, _, _) = handles(cx);
        let (tx, rx) = runtime::progress_channel::<hub_core::scan::ScanEvent>();
        runtime::drain_progress(cx, rx, move |this, event, cx| {
            this.on_scan_event(generation, show_live, event, cx)
        })
        .detach();
        self.scan_task = Some(runtime::spawn_on(
            cx,
            async move {
                let on_event: hub_core::scan::ScanEventFn = Arc::new(move |event| {
                    tx.send(event).ok();
                });
                hub_core::scan::scan_songs(&guard, &base, Some(show_live), on_event).await
            },
            move |this, result, cx| this.scan_done(generation, settled(result), cx),
        ));
    }

    fn on_scan_event(
        &mut self,
        generation: u64,
        show_live: bool,
        event: hub_core::scan::ScanEvent,
        cx: &mut Context<Self>,
    ) {
        if generation != self.scan_gen || !self.scanning {
            return;
        }
        let hub_core::scan::ScanEvent::Progress { songs_found, batch, .. } = event;
        self.live.found = songs_found;
        if !batch.is_empty() {
            self.live.songs.extend(batch);
            self.live.dirty = true;
        }
        if self.flush_task.is_none() {
            self.flush_task = Some(cx.spawn(async move |this, cx| {
                cx.background_executor().timer(LIVE_SCAN_FLUSH).await;
                this.update(cx, |this, cx| {
                    this.flush_task = None;
                    if generation != this.scan_gen || !this.scanning {
                        return;
                    }
                    this.scan_found = this.live.found;
                    if this.live.dirty && show_live {
                        this.live.dirty = false;
                        this.all_scanned = this.live.songs.clone();
                        this.current_songs = installed_of(&this.all_scanned);
                        this.tree_dirty = true;
                    }
                    cx.notify();
                })
                .ok();
            }));
        }
    }

    fn scan_done(
        &mut self,
        generation: u64,
        result: Result<hub_core::scan::ScanResult, Error>,
        cx: &mut Context<Self>,
    ) {
        if generation != self.scan_gen {
            return;
        }
        self.flush_task = None;
        match result {
            Ok(result) => {
                // the result is authoritative; events were for live display
                self.all_scanned = result.songs;
                self.current_songs = installed_of(&self.all_scanned);
                self.scanned_genres = result.genres.into_iter().map(|g| (g.rel_path.clone(), g)).collect();
                self.scan_found = self.all_scanned.len();
                self.genres.forget_written();
                self.tree_dirty = true;
            }
            Err(error) => {
                push_toast_later(cx, error_toast("songs.error.scan_failed", &error));
            }
        }
        self.live = LiveScan::default();
        self.scanning = false;
        self.check_migrations(cx);
        cx.notify();
    }

    // -- other instances

    /// Looks inside every instance for songs to move and for duplicate empty folders.
    fn check_migrations(&mut self, cx: &mut Context<Self>) {
        let store = InstanceStore::try_global(cx);
        self.instances_checked = store.as_ref().is_some_and(|s| s.read(cx).ready());
        let instances: Vec<Instance> = store.map(|store| store.read(cx).list().to_vec()).unwrap_or_default();
        let Ok(global) = songs_base(cx) else {
            log::error!("Migration check failed: the Hub has no data folder");
            return;
        };
        let (guard, _, _) = handles(cx);
        runtime::spawn_on(
            cx,
            async move {
                let mut migrations = Vec::new();
                for inst in &instances {
                    let src = inst.songs_dir();
                    // resolves links: a Songs folder linked to the library is the library
                    if hub_core::migrate::paths_are_same_dir(&src, &global).await {
                        continue;
                    }
                    match hub_core::scan::count_songs(&guard, &src).await {
                        Ok(count) if count > 0 => migrations.push(MigrationCandidate {
                            instance: inst.clone(),
                            count,
                            src_path: src,
                        }),
                        Ok(_) => {}
                        Err(error) => {
                            log::error!("Migration check failed for {}: {error}", inst.name)
                        }
                    }
                }
                let mut duplicates = Vec::new();
                for inst in &instances {
                    let src = inst.songs_dir();
                    match hub_core::migrate::find_duplicate_song_folders(&guard, &src, &global).await {
                        Ok(folders) if !folders.is_empty() => duplicates.push(DuplicateCandidate {
                            instance: inst.clone(),
                            src_path: src,
                            global_songs: global.clone(),
                            folders,
                        }),
                        Ok(_) => {}
                        Err(error) => {
                            log::error!("Duplicate check failed for {}: {error}", inst.name)
                        }
                    }
                }
                (migrations, duplicates)
            },
            |this, result, cx| {
                if let Ok((migrations, duplicates)) = result {
                    this.migration_candidates = migrations;
                    this.duplicate_candidates = duplicates;
                    cx.notify();
                }
            },
        )
        .detach();
    }

    fn clean_duplicates(&mut self, instance_id: String, cx: &mut Context<Self>) {
        if self.duplicate_busy {
            return;
        }
        let Some(candidate) = self
            .duplicate_candidates
            .iter()
            .find(|c| c.instance.id == instance_id)
            .cloned()
        else {
            return;
        };
        self.duplicate_busy = true;
        cx.notify();
        let (guard, _, _) = handles(cx);
        runtime::spawn_on(
            cx,
            async move {
                let rels = candidate.folders.iter().map(|f| f.rel_path.clone()).collect();
                hub_core::migrate::remove_duplicate_song_folders(
                    &guard,
                    &candidate.src_path,
                    &candidate.global_songs,
                    rels,
                )
                .await
            },
            move |this, result, cx| {
                match settled(result) {
                    Ok(removed) => {
                        push_toast_later(
                            cx,
                            Toast::success(t_args(
                                "songs.duplicates.success",
                                &[("count", (removed as f64).into())],
                            )),
                        );
                        this.duplicate_candidates.retain(|c| c.instance.id != instance_id);
                    }
                    Err(error) => push_toast_later(cx, error_toast("songs.duplicates.error", &error)),
                }
                this.duplicate_busy = false;
                cx.notify();
            },
        )
        .detach();
    }

    fn dismiss_duplicates(&mut self, instance_id: &str, cx: &mut Context<Self>) {
        self.duplicate_candidates.retain(|c| c.instance.id != instance_id);
        cx.notify();
    }

    fn dismiss_migration(&mut self, instance_id: &str, cx: &mut Context<Self>) {
        self.migration_candidates.retain(|c| c.instance.id != instance_id);
        cx.notify();
    }

    /// Called once a migration was applied: the instance is emptied, so it drops out.
    pub fn migration_applied(&mut self, instance_id: &str, cx: &mut Context<Self>) {
        self.migration_candidates.retain(|c| c.instance.id != instance_id);
        self.migration_open = false;
        self.crawl_songs(cx);
    }

    // -- tree

    /// Rebuilds what changed.
    fn refresh(&mut self, cx: &mut Context<Self>) {
        let locale = hub_i18n::locale();
        if self.tree_dirty || self.tree_locale != locale {
            let genres: Vec<ScannedGenre> = self.scanned_genres.values().cloned().collect();
            let label_for = |entry: Option<&SoundtrackEntry>, fallback: &str| match entry {
                Some(entry) => localized_title(entry, Some(locale)),
                None => fallback.to_string(),
            };
            let subtitle_for = |entry: &SoundtrackEntry| entry.chart_subtitle.clone();
            self.library = build_library_tree(&BuildInput {
                scanned: &self.all_scanned,
                genres: &genres,
                catalog: &self.catalog,
                installed: &self.current_songs,
                label_for: &label_for,
                subtitle_for: Some(&subtitle_for),
            });
            self.tree_locale = locale;
            self.tree_dirty = false;
            self.view_dirty = true;
        }
        if self.view_dirty {
            let terms = &self.search_terms;
            let extra = |entry: &LibraryEntry| -> Vec<String> {
                entry
                    .catalog
                    .as_ref()
                    .and_then(|c| terms.get(&c.unique_id).cloned())
                    .unwrap_or_default()
            };
            self.view = view_of(&self.library, self.scope, &self.search, &extra);
            self.view_dirty = false;
            self.rows_dirty = true;
        }
        // library_empty() also flips with `scanning`
        let empty = self.library_empty();
        if self.rows_dirty || empty != self.rows_built_empty {
            let rows = match &self.view {
                Some(view) if !empty => rows::build_rows(view, self.open_collection.as_deref(), &self.sub_open),
                _ => Vec::new(),
            };
            self.rows_built_empty = empty;
            let keys: Vec<String> = rows.iter().map(Row::key).collect();
            let (range, count) = rows::splice_range(&self.row_keys, &keys);
            if !range.is_empty() || count > 0 {
                self.list.splice(range, count);
            }
            self.row_keys = keys;
            self.rows = Rc::new(rows);
            self.rows_dirty = false;
            self.request_genre_art(cx);
        }
        self.sync_media(cx);
    }

    /// Fetches the repository art of the official collections in the rows.
    fn request_genre_art(&mut self, cx: &mut Context<Self>) {
        if cfg!(test) {
            return;
        }
        let urls: Vec<String> = self
            .rows
            .iter()
            .filter_map(|row| match row {
                Row::Collection { info, .. } if info.official => art::genre_art_url(&info.rel_path),
                _ => None,
            })
            .collect();
        for url in urls {
            self.fetch_art(url, true, cx);
        }
    }

    /// Fetches a song jacket of the soundtrack repository once.
    fn request_art(&mut self, url: String, cx: &mut Context<Self>) {
        self.fetch_art(url, false, cx);
    }

    /// Fetches a picture of the soundtrack repository once; `keep` exempts it from the jacket limit.
    fn fetch_art(&mut self, url: String, keep: bool, cx: &mut Context<Self>) {
        if cfg!(test) || !self.art.claim(&url) {
            return;
        }
        let (_, _, cache) = handles(cx);
        let fetch_url = url.clone();
        runtime::spawn_on(
            cx,
            async move { hub_core::download::fetch_cached(&cache, &fetch_url, false).await.ok() },
            move |this, result, cx| {
                this.art.store(url, result.ok().flatten(), keep, cx);
                cx.notify();
            },
        )
        .detach();
    }

    fn set_scope(&mut self, scope: Scope, cx: &mut Context<Self>) {
        if self.scope != scope {
            self.scope = scope;
            self.view_dirty = true;
            cx.notify();
        }
    }

    fn queue_search(&mut self, value: String, cx: &mut Context<Self>) {
        if value.is_empty() {
            // a cleared box applies at once
            self.search_task = None;
            self.set_search(value, cx);
            return;
        }
        self.search_task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(SEARCH_DELAY).await;
            this.update(cx, |this, cx| this.set_search(value, cx)).ok();
        }));
    }

    pub fn set_search(&mut self, value: String, cx: &mut Context<Self>) {
        if self.search != value {
            self.search = value;
            self.view_dirty = true;
            cx.notify();
        }
    }

    fn toggle_collection(&mut self, rel: &str, depth: usize, window: &mut Window, cx: &mut Context<Self>) {
        if depth == 0 {
            // only one top collection open at a time; its nested ones start closed
            self.open_collection = if self.open_collection.as_deref() == Some(rel) {
                None
            } else {
                Some(rel.to_string())
            };
            self.sub_open.clear();
        } else if !self.sub_open.remove(rel) {
            self.sub_open.insert(rel.to_string());
        }
        self.rows_dirty = true;
        cx.notify();
        self.select_folder(rel.to_string(), window, cx);
    }

    // -- selection

    /// Runs `then` now, or after the user agreed to drop unsaved folder settings.
    fn confirm_discard(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
        then: impl FnOnce(&mut Self, &mut Window, &mut Context<Self>) + 'static,
    ) {
        if !self.has_unsaved_edits(cx) {
            then(self, window, cx);
            return;
        }
        let page = cx.entity().downgrade();
        let slot = Rc::new(RefCell::new(Some(then)));
        confirm(
            window,
            cx,
            Confirm {
                title: t("songs.box.discard_title"),
                message: t("songs.box.discard_message"),
                confirm_label: t("songs.box.discard"),
                cancel_label: t("common.cancel"),
                danger: true,
            },
            move |window, cx| {
                let Some(then) = slot.borrow_mut().take() else {
                    return;
                };
                page.update(cx, |this, cx| {
                    this.discard_edits(window, cx);
                    then(this, window, cx);
                })
                .ok();
            },
        );
    }

    pub fn select_entry(&mut self, key: &str, window: &mut Window, cx: &mut Context<Self>) {
        if self.selected_key.as_deref() == Some(key) {
            return;
        }
        let key = key.to_string();
        self.confirm_discard(window, cx, move |this, _, cx| {
            this.selected_key = Some(key);
            this.selected_folder = None;
            art::replace_image(&mut this.folder_jacket, None, cx);
            cx.notify();
        });
    }

    pub fn select_folder(&mut self, rel: String, window: &mut Window, cx: &mut Context<Self>) {
        if self.selected_folder.as_deref() == Some(rel.as_str()) {
            return;
        }
        self.confirm_discard(window, cx, move |this, _, cx| this.show_folder(rel, cx));
    }

    /// Selects a folder and reads its image and box.def.
    fn show_folder(&mut self, rel: String, cx: &mut Context<Self>) {
        let on_disk =
            find_folder(&self.library, &rel).is_none_or(|f| f.on_disk) || self.scanned_genres.contains_key(&rel);
        self.selected_folder = Some(rel.clone());
        self.selected_key = None;
        self.box_text = None;
        self.box_file_exists = false;
        self.load_folder_jacket(rel.clone(), cx);
        cx.notify();
        if !on_disk {
            return;
        }
        let Ok(base) = songs_base(cx) else {
            self.box_text = Some(String::new());
            return;
        };
        let (guard, _, _) = handles(cx);
        let for_rel = rel.clone();
        runtime::spawn_on(
            cx,
            async move { hub_core::library::read_box_def(&guard, &base, &for_rel).await },
            move |this, result, cx| {
                // the selection may have moved on
                if this.selected_folder.as_deref() != Some(rel.as_str()) {
                    return;
                }
                match settled(result) {
                    Ok(info) => {
                        this.box_file_exists = info.file_exists;
                        this.box_text = Some(info.text);
                    }
                    Err(error) => {
                        log::error!("Could not read box.def: {error}");
                        this.box_text = Some(String::new());
                    }
                }
                cx.notify();
            },
        )
        .detach();
    }

    fn load_folder_jacket(&mut self, rel: String, cx: &mut Context<Self>) {
        art::replace_image(&mut self.folder_jacket, None, cx);
        let Ok(base) = songs_base(cx) else {
            return;
        };
        let (guard, _, _) = handles(cx);
        let folder = rel.clone();
        runtime::spawn_on(
            cx,
            async move {
                for name in JACKET_NAMES {
                    if let Some(image) = read_image(&guard, &base, &rel_join(&folder, name)).await {
                        return Some(image);
                    }
                }
                None
            },
            move |this, result, cx| {
                if this.selected_folder.as_deref() != Some(rel.as_str()) {
                    return;
                }
                art::replace_image(&mut this.folder_jacket, result.ok().flatten(), cx);
                cx.notify();
            },
        )
        .detach();
    }

    /// Keeps the selected chart's jacket and audio in step with the selection.
    fn sync_media(&mut self, cx: &mut Context<Self>) {
        let wanted = self
            .selected_entry()
            .filter(|e| e.installed)
            .map(|e| e.rel_path.clone());
        match wanted {
            None => {
                if self.media_for.is_some() {
                    self.release_media(cx);
                }
            }
            Some(rel) if self.media_for.as_deref() != Some(rel.as_str()) => self.load_song_media(rel, cx),
            Some(_) => {}
        }
    }

    fn release_media(&mut self, cx: &mut gpui_kit::App) {
        self.media_for = None;
        art::replace_image(&mut self.song_jacket, None, cx);
        self.song_audio = None;
    }

    fn load_song_media(&mut self, rel: String, cx: &mut Context<Self>) {
        self.release_media(cx);
        self.media_for = Some(rel.clone());
        let Ok(base) = songs_base(cx) else {
            return;
        };
        let (guard, _, _) = handles(cx);
        let for_rel = rel.clone();
        runtime::spawn_on(
            cx,
            async move {
                let media = hub_core::library::read_song_media(&guard, &base, &for_rel).await?;
                let jacket = match &media.preimage {
                    Some(name) => read_image(&guard, &base, &rel_join(&for_rel, name)).await,
                    None => None,
                };
                Ok::<_, Error>((jacket, media.audio.map(|name| base.join(&for_rel).join(name))))
            },
            move |this, result, cx| {
                if this.media_for.as_deref() != Some(rel.as_str()) {
                    return;
                }
                match settled(result) {
                    Ok((jacket, audio)) => {
                        art::replace_image(&mut this.song_jacket, jacket, cx);
                        this.song_audio = audio;
                    }
                    Err(error) => log::error!("Could not read the chart media: {error}"),
                }
                cx.notify();
            },
        )
        .detach();
    }

    // -- folders

    /// Names already used under `parent_rel`, lowercased.
    pub fn taken_under(&self, parent_rel: &str) -> HashSet<String> {
        let parent = if parent_rel.is_empty() {
            Some(&self.library)
        } else {
            find_folder(&self.library, parent_rel)
        };
        let mut names = HashSet::new();
        for child in parent.into_iter().flat_map(|p| p.children.values()) {
            names.insert(child.raw_name.to_lowercase());
            names.insert(child.label.to_lowercase());
        }
        names
    }

    /// Creates a genre folder and selects it.
    pub fn create_folder(&mut self, parent_rel: String, wanted: String, window: &mut Window, cx: &mut Context<Self>) {
        let base = match songs_base(cx) {
            Ok(base) => base,
            Err(error) => {
                push_toast_later(cx, error_toast("songs.folder.create_failed", &error));
                return;
            }
        };
        let (guard, _, _) = handles(cx);
        let name = wanted.clone();
        runtime::spawn_on_window(
            window,
            cx,
            async move { hub_core::library::create_genre_folder(&guard, &base, &parent_rel, &name).await },
            move |this, result, window, cx| match settled(result) {
                Ok(created) => {
                    push_toast_later(
                        cx,
                        Toast::success(t_args("songs.folder.created", &[("name", wanted.as_str().into())])),
                    );
                    // an empty folder adds no charts: registered without a rescan
                    this.scanned_genres.insert(
                        created.clone(),
                        ScannedGenre {
                            rel_path: created.clone(),
                            title: Some(wanted),
                            box_def_sha1: None,
                            preimage_sha1: None,
                        },
                    );
                    this.tree_dirty = true;
                    cx.notify();
                    // declined: selection and edits stay
                    this.confirm_discard(window, cx, move |this, _, cx| this.show_folder(created, cx));
                }
                Err(error) => push_toast_later(cx, error_toast("songs.folder.create_failed", &error)),
            },
        )
        .detach();
    }

    /// Asks, then deletes a folder and everything under it.
    pub fn delete_folder(&mut self, rel: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(folder) = find_folder(&self.library, rel) else {
            return;
        };
        let (label, count) = (folder.label.clone(), folder.installed_count);
        let message = t_args(
            "songs.folder.delete_confirm",
            &[("name", label.as_str().into()), ("count", (count as f64).into())],
        );
        self.ask_delete(rel.to_string(), label, message, true, window, cx);
    }

    /// Asks, then deletes a chart of the user's own.
    pub fn delete_song(&mut self, key: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(entry) = find_entry(&self.library, key) else {
            return;
        };
        let (rel, label) = (entry.rel_path.clone(), entry.label.clone());
        let message = t_args("songs.folder.delete_song_confirm", &[("name", label.as_str().into())]);
        self.ask_delete(rel, label, message, false, window, cx);
    }

    fn ask_delete(
        &mut self,
        rel: String,
        label: String,
        message: SharedString,
        folder: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let page = cx.entity().downgrade();
        confirm(
            window,
            cx,
            Confirm {
                title: t("songs.folder.delete"),
                message,
                confirm_label: t("songs.folder.delete"),
                cancel_label: t("common.cancel"),
                danger: true,
            },
            move |_, cx| {
                let (rel, label) = (rel.clone(), label.clone());
                page.update(cx, |this, cx| this.delete_entry(rel, label, folder, cx))
                    .ok();
            },
        );
    }

    fn delete_entry(&mut self, rel: String, label: String, folder: bool, cx: &mut Context<Self>) {
        let base = match songs_base(cx) {
            Ok(base) => base,
            Err(error) => {
                push_toast_later(cx, error_toast("songs.folder.delete_failed", &error));
                return;
            }
        };
        let (guard, _, _) = handles(cx);
        let for_rel = rel.clone();
        runtime::spawn_on(
            cx,
            async move { hub_core::library::delete_library_entry(&guard, &base, &for_rel).await },
            move |this, result, cx| {
                match settled(result) {
                    Ok(()) => {
                        push_toast_later(
                            cx,
                            Toast::success(t_args("songs.folder.deleted", &[("name", label.as_str().into())])),
                        );
                        if folder {
                            this.selected_folder = None;
                        } else {
                            this.selected_key = None;
                        }
                        this.drop_under(&rel);
                    }
                    Err(error) => push_toast_later(cx, error_toast("songs.folder.delete_failed", &error)),
                }
                cx.notify();
            },
        )
        .detach();
    }

    /// Forgets everything under a deleted path, without a rescan.
    fn drop_under(&mut self, rel: &str) {
        let under = |p: &str| p == rel || p.starts_with(&format!("{rel}/"));
        self.all_scanned.retain(|song| !under(&song.rel_path));
        self.current_songs.retain(|_, song| !under(&song.chart_relative_path));
        self.scanned_genres.retain(|path, _| !under(path));
        self.tree_dirty = true;
    }

    /// Saves the selected folder's box.def.
    pub fn save_box_def(&mut self, text: String, cx: &mut Context<Self>) {
        let Some(rel) = self.selected_folder_node().map(|f| f.rel_path.clone()) else {
            return;
        };
        let base = match songs_base(cx) {
            Ok(base) => base,
            Err(error) => {
                push_toast_later(cx, error_toast("songs.folder.box_save_failed", &error));
                return;
            }
        };
        self.saving_box = true;
        cx.notify();
        let (guard, _, _) = handles(cx);
        let (for_rel, for_text) = (rel.clone(), text.clone());
        runtime::spawn_on(
            cx,
            async move { hub_core::library::write_box_def(&guard, &base, &for_rel, for_text).await },
            move |this, result, cx| {
                match settled(result) {
                    Ok(()) => {
                        if this.selected_folder.as_deref() == Some(rel.as_str()) {
                            this.box_file_exists = true;
                            this.box_text = Some(text.clone());
                        }
                        push_toast_later(cx, Toast::success(t("songs.folder.box_saved")));
                        // only the folder's own title can have moved
                        if let Some(known) = this.scanned_genres.get_mut(&rel) {
                            known.title = box_title(&text);
                            this.tree_dirty = true;
                        }
                    }
                    Err(error) => push_toast_later(cx, error_toast("songs.folder.box_save_failed", &error)),
                }
                this.saving_box = false;
                cx.notify();
            },
        )
        .detach();
    }

    /// Opens a collection, or one song's folder, of the shared library.
    pub fn open_genre_folder(&mut self, rel: &str, cx: &mut Context<Self>) {
        let path = match songs_base(cx) {
            Ok(base) if rel.is_empty() => base,
            Ok(base) => base.join(rel),
            Err(error) => {
                push_toast_later(cx, error_toast("songs.error.open_folder", &error));
                return;
            }
        };
        open_folder(path, cx);
    }

    /// Creates the shared Songs folder when missing, then opens it.
    pub fn open_songs_folder(&mut self, cx: &mut Context<Self>) {
        let (guard, _, _) = handles(cx);
        runtime::spawn_on(
            cx,
            async move { hub_core::library::ensure_global_songs(&guard).await },
            |_, result, cx| match settled(result) {
                Ok(path) => open_folder(path, cx),
                Err(error) => push_toast_later(cx, error_toast("songs.error.open_folder", &error)),
            },
        )
        .detach();
    }

    // -- imports and pictures

    /// The selected folder when archives may be dropped into it.
    fn drop_target(&self) -> Option<String> {
        self.selected_folder_node()
            .filter(|f| f.on_disk && f.can_add_charts)
            .map(|f| f.rel_path.clone())
    }

    fn on_drop_paths(&mut self, paths: Vec<PathBuf>, cx: &mut Context<Self>) {
        self.drop_active = false;
        cx.notify();
        match self.drop_target() {
            Some(rel) => self.import_archives(rel, paths, cx),
            None => push_toast_later(cx, Toast::warning(t("songs.folder.drop_needs_folder"))),
        }
    }

    /// Extracts chart archives into `rel`.
    pub fn import_archives(&mut self, rel: String, archives: Vec<PathBuf>, cx: &mut Context<Self>) {
        if archives.is_empty() || self.importing {
            return;
        }
        let base = match songs_base(cx) {
            Ok(base) => base,
            Err(error) => {
                push_toast_later(cx, error_toast("songs.folder.import_failed", &error));
                return;
            }
        };
        self.importing = true;
        let job = start_job(ActivityArea::Songs, None, false, cx);
        cx.notify();
        let (guard, _, _) = handles(cx);
        runtime::spawn_on(
            cx,
            async move { hub_core::library::import_chart_archives(&guard, &base, &rel, archives).await },
            move |this, result, cx| {
                match settled(result) {
                    Ok(report) => {
                        if !report.charts.is_empty() {
                            push_toast_later(
                                cx,
                                Toast::success(t_args(
                                    "songs.folder.imported",
                                    &[("count", (report.charts.len() as f64).into())],
                                )),
                            );
                            this.crawl_songs(cx);
                        }
                        if !report.rejected.is_empty() {
                            push_toast_later(
                                cx,
                                Toast::error(t_args(
                                    "songs.folder.import_rejected",
                                    &[("names", report.rejected.join(", ").into())],
                                )),
                            );
                        }
                    }
                    Err(error) => push_toast_later(cx, error_toast("songs.folder.import_failed", &error)),
                }
                this.importing = false;
                job.end(cx);
                cx.notify();
            },
        )
        .detach();
    }

    /// Picks chart archives for `rel`, then imports them.
    pub fn pick_archives(&mut self, rel: String, cx: &mut Context<Self>) {
        let filter = t("files.chart_archives").to_string();
        runtime::spawn_on(
            cx,
            pick_paths(filter, PickKind::ChartArchive, true),
            move |this, result, cx| {
                let picked = result
                    .map_err(|panic| Error::from(panic.to_string()))
                    .and_then(|paths| checked_picks(paths, PickKind::ChartArchive));
                match picked {
                    Ok(paths) => this.import_archives(rel, paths, cx),
                    Err(error) => push_toast_later(cx, error_toast("songs.folder.import_failed", &error)),
                }
            },
        )
        .detach();
    }

    /// Picks an image and makes it the folder's box art.
    pub fn pick_jacket(&mut self, rel: String, cx: &mut Context<Self>) {
        self.pick_image(
            cx,
            move |guard, base, source| async move {
                let name = hub_core::library::set_folder_jacket(&guard, &base, &rel, &source).await?;
                Ok((name, rel))
            },
            |this, rel, cx| this.load_folder_jacket(rel, cx),
        );
    }

    /// Picks an image and makes it a chart's own jacket.
    pub fn pick_song_preimage(&mut self, rel: String, cx: &mut Context<Self>) {
        self.pick_image(
            cx,
            move |guard, base, source| async move {
                let name = hub_core::library::set_song_preimage(&guard, &base, &rel, &source).await?;
                Ok((name, rel))
            },
            |this, rel, cx| this.load_song_media(rel, cx),
        );
    }

    fn pick_image<F, Fut>(
        &mut self,
        cx: &mut Context<Self>,
        apply: F,
        reload: impl FnOnce(&mut Self, String, &mut Context<Self>) + 'static,
    ) where
        F: FnOnce(Guard, PathBuf, PathBuf) -> Fut + Send + 'static,
        Fut: std::future::Future<Output = Result<(String, String), Error>> + Send,
    {
        let filter = t("files.images").to_string();
        let (guard, _, _) = handles(cx);
        let base = songs_base(cx);
        runtime::spawn_on(
            cx,
            async move {
                let Some(picked) = pick_paths(filter, PickKind::Image, false).await.pop() else {
                    return Ok(None);
                };
                let source = hub_core::guard::check_picked(&picked, PickKind::Image)?;
                apply(guard, base?, source).await.map(Some)
            },
            move |this, result, cx| match settled(result) {
                Ok(None) => {}
                Ok(Some((name, rel))) => {
                    push_toast_later(
                        cx,
                        Toast::success(t_args("songs.box.jacket_saved", &[("name", name.into())])),
                    );
                    reload(this, rel, cx);
                }
                Err(error) => push_toast_later(cx, error_toast("songs.box.jacket_failed", &error)),
            },
        )
        .detach();
    }

    // -- downloads

    fn apply_genre_updates(&mut self, updates: impl IntoIterator<Item = (String, GenreUpdate)>) {
        for (path, update) in updates {
            if update.box_def_sha1.is_none() && update.preimage_sha1.is_none() {
                continue;
            }
            let genre = self.scanned_genres.entry(path.clone()).or_insert_with(|| ScannedGenre {
                rel_path: path,
                title: None,
                box_def_sha1: None,
                preimage_sha1: None,
            });
            if let Some(sha) = update.box_def_sha1 {
                genre.box_def_sha1 = Some(sha);
            }
            if let Some(sha) = update.preimage_sha1 {
                genre.preimage_sha1 = Some(sha);
            }
            self.tree_dirty = true;
        }
    }

    fn flush_installed(&mut self, cx: &mut Context<Self>) {
        self.installed_timer = None;
        if self.installed_pending.is_empty() {
            return;
        }
        self.current_songs.extend(self.installed_pending.drain());
        self.tree_dirty = true;
        cx.notify();
    }

    fn record_installed(&mut self, id: String, song: LocalSong, batched: bool, cx: &mut Context<Self>) {
        self.installed_pending.insert(id, song);
        if !batched {
            self.flush_installed(cx);
        } else if self.installed_timer.is_none() {
            self.installed_timer = Some(cx.spawn(async move |this, cx| {
                cx.background_executor().timer(INSTALLED_FLUSH).await;
                this.update(cx, |this, cx| this.flush_installed(cx)).ok();
            }));
        }
    }

    /// Downloads or updates one song; several may run at once.
    pub fn download_song(&mut self, song: Arc<SoundtrackEntry>, cx: &mut Context<Self>) {
        // the scan's result would clobber this download's bookkeeping
        if self.scanning {
            push_toast_later(cx, Toast::warning(t("songs.error.scanning")));
            return;
        }
        let id = song.unique_id.clone();
        if self.bulk_busy || self.progress.contains_key(&id) {
            return;
        }
        self.active_single += 1;
        let job = start_job(ActivityArea::Songs, None, false, cx);
        self.progress.insert(id.clone(), 0.);
        cx.notify();

        let installed = self.current_songs.get(&id).cloned();
        let genre_paths = song_genre_paths(&song);
        let locals: HashMap<String, ScannedGenre> = genre_paths
            .iter()
            .filter_map(|g| self.scanned_genres.get(g).map(|s| (g.clone(), s.clone())))
            .collect();
        let (guard, jobs, _) = handles(cx);
        let (remote, genres) = (self.remote.clone(), self.genres.clone());
        let job_id = job.id().to_string();

        let (tx, rx) = runtime::progress_channel::<f64>();
        let progress_id = id.clone();
        runtime::drain_progress(cx, rx, move |this, percent, _| {
            if let Some(shown) = this.progress.get_mut(&progress_id) {
                *shown = percent;
            }
        })
        .detach();
        runtime::spawn_on(
            cx,
            async move {
                let on_percent: hub_core::services::soundtrack::PercentFn = Arc::new(move |p| {
                    tx.send(p).ok();
                });
                let outcome = hub_core::services::soundtrack::install_song(
                    &guard,
                    &jobs,
                    Some(&job_id),
                    &remote,
                    &song,
                    installed.as_ref(),
                    on_percent,
                )
                .await;
                // box.def and art of every genre folder above the song
                let mut updates = Vec::new();
                if outcome.is_ok() {
                    for genre in genre_paths {
                        match genres
                            .ensure(&guard, &jobs, Some(&job_id), &remote, &genre, locals.get(&genre))
                            .await
                        {
                            Ok(update) => updates.push((genre, update)),
                            Err(error) => log::error!("Failed to update the genre {genre}: {error}"),
                        }
                    }
                }
                (outcome, updates)
            },
            move |this, result, cx| {
                this.progress.remove(&id);
                this.active_single = this.active_single.saturating_sub(1);
                job.end(cx);
                let failed_abort = t("dl.error.failed_abort");
                match result {
                    Err(panic) => push_toast_later(cx, Toast::error(failed_abort).details(panic.to_string())),
                    Ok((outcome, updates)) => {
                        this.apply_genre_updates(updates);
                        match outcome {
                            Ok(local) => {
                                push_toast_later(cx, Toast::success(t("songs.success.download_complete")));
                                this.record_installed(id, local, false, cx);
                            }
                            Err(SongFailure::Cancelled) => {}
                            Err(SongFailure::UnsafePaths) => push_toast_later(cx, Toast::error(failed_abort)),
                            Err(SongFailure::Failed(error)) => push_toast_later(
                                cx,
                                Toast::error(format!("{failed_abort}<br>{}", describe(&error)))
                                    .details(error.to_string()),
                            ),
                        }
                    }
                }
                cx.notify();
            },
        )
        .detach();
    }

    /// Downloads what a folder of the current view is missing (a collection's Get).
    pub fn download_view_folder(&mut self, rel: &str, cx: &mut Context<Self>) {
        let pending = self
            .view
            .as_ref()
            .and_then(|view| find_folder(view, rel))
            .map(pending_under)
            .unwrap_or_default();
        self.download_pending(pending, cx);
    }

    /// Downloads what a folder of the library is missing, updates included.
    pub fn download_folder(&mut self, rel: &str, cx: &mut Context<Self>) {
        let pending = find_folder(&self.library, rel).map(pending_under).unwrap_or_default();
        self.download_pending(pending, cx);
    }

    fn download_pending(&mut self, pending: Vec<Arc<SoundtrackEntry>>, cx: &mut Context<Self>) {
        if self.scanning {
            push_toast_later(cx, Toast::warning(t("songs.error.scanning")));
            return;
        }
        if self.bulk_busy || self.song_busy() || pending.is_empty() {
            return;
        }
        self.bulk_busy = true;
        self.bulk_cancel_requested = false;
        let job = start_job(ActivityArea::Songs, None, false, cx);
        self.bulk_job = Some(job.clone());
        let total = pending.len();
        self.bulk_status = Some(BulkStatus {
            done: 0,
            total,
            mb_left: pending.iter().map(|s| s.chart_size).sum(),
            finishing: false,
        });
        cx.notify();

        let items: Vec<PendingSong> = pending
            .into_iter()
            .map(|song| PendingSong {
                installed: self.current_songs.get(&song.unique_id).cloned(),
                song,
            })
            .collect();
        let (guard, jobs, _) = handles(cx);
        let remote = self.remote.clone();
        let job_id = job.id().to_string();
        let (tx, rx) = runtime::progress_channel::<BulkMsg>();
        runtime::drain_progress(cx, rx, |this, message, cx| match message {
            BulkMsg::Percent(id, percent) => {
                if this.bulk_busy {
                    this.progress.insert(id, percent);
                }
            }
            BulkMsg::Step(step) => {
                this.progress.remove(&step.unique_id);
                if let Some(local) = step.installed {
                    this.record_installed(step.unique_id.clone(), local, true, cx);
                }
                if let Some(status) = this.bulk_status.as_mut().filter(|s| !s.finishing) {
                    status.done = step.done;
                    status.mb_left = step.mb_left;
                }
            }
        })
        .detach();
        let step_tx = tx.clone();
        runtime::spawn_on(
            cx,
            async move {
                hub_core::services::soundtrack::install_songs(
                    &guard,
                    &jobs,
                    Some(&job_id),
                    &remote,
                    items,
                    Arc::new(move |id: &str, p| {
                        tx.send(BulkMsg::Percent(id.to_string(), p)).ok();
                    }),
                    Arc::new(move |step| {
                        step_tx.send(BulkMsg::Step(step)).ok();
                    }),
                )
                .await
            },
            move |this, result, cx| {
                let report = result.unwrap_or_else(|panic| {
                    log::error!("Bulk download failed: {panic}");
                    BulkReport {
                        total,
                        ..BulkReport::default()
                    }
                });
                this.bulk_done(report, job, cx);
            },
        )
        .detach();
    }

    fn bulk_done(&mut self, report: BulkReport, job: Job, cx: &mut Context<Self>) {
        self.flush_installed(cx);
        // bulk progress bars of songs cut off by a cancel
        self.progress.clear();
        let values = [
            ("count", (report.done as f64).into()),
            ("total", (report.total as f64).into()),
            ("failed", (report.failed as f64).into()),
        ];
        let toast = if report.cancelled {
            Toast::warning(t_args("bulk.cancelled", &values))
        } else if report.failed > 0 {
            Toast::error(t_args("bulk.failed", &values))
        } else {
            Toast::success(t_args("bulk.done", &values))
        };
        push_toast_later(cx, toast);

        // box.def of arrived songs, own job
        let mut metadata_job = job.clone();
        if report.cancelled {
            job.end(cx);
            metadata_job = start_job(ActivityArea::Songs, None, false, cx);
            self.bulk_job = Some(metadata_job.clone());
            self.bulk_cancel_requested = false;
            self.bulk_status = Some(BulkStatus {
                done: report.done,
                total: report.total,
                mb_left: 0.,
                finishing: true,
            });
        }
        cx.notify();
        let (guard, jobs, _) = handles(cx);
        let (remote, genres) = (self.remote.clone(), self.genres.clone());
        let scanned = self.scanned_genres.clone();
        let every_genre = !report.cancelled;
        let job_id = metadata_job.id().to_string();
        runtime::spawn_on(
            cx,
            async move {
                genres
                    .refresh_all(
                        &guard,
                        &jobs,
                        Some(&job_id),
                        &remote,
                        &report.genres,
                        &scanned,
                        every_genre,
                    )
                    .await
            },
            move |this, result, cx| {
                if let Ok(changed) = result {
                    let count = changed.len();
                    this.apply_genre_updates(changed);
                    if count > 0 {
                        push_toast_later(
                            cx,
                            Toast::success(t_args("songs.metadata.updated", &[("count", (count as f64).into())])),
                        );
                    }
                }
                metadata_job.end(cx);
                job.end(cx);
                this.bulk_job = None;
                this.bulk_status = None;
                this.bulk_busy = false;
                cx.notify();
            },
        )
        .detach();
    }

    /// Stops a bulk run; the header says it is cancelling until it stops.
    pub fn cancel_bulk(&mut self, cx: &mut Context<Self>) {
        self.bulk_cancel_requested = true;
        if let Some(job) = &self.bulk_job {
            job.cancel();
        }
        cx.notify();
    }

    // -- hall of fame

    fn open_hof(&mut self, song: Arc<SoundtrackEntry>, course: Course, window: &mut Window, cx: &mut Context<Self>) {
        let Some(hof) = self.hof.clone() else {
            return;
        };
        match hof.chart_scores(&song.unique_id, course) {
            Ok(Some(chart)) => {
                let rank = hof.rank(&song.unique_id, course);
                hof_dialog::open(window, cx, &song, course, rank, chart);
            }
            Ok(None) => {}
            Err(error) => log::error!("Could not read the Hall of Fame scores: {error}"),
        }
    }
}

impl Render for SongsPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.refresh(cx);
        let locale = hub_i18n::locale();
        if self.search_locale != locale {
            self.search_locale = locale;
            let placeholder = t("songs.library.search");
            self.search_input
                .update(cx, |input, cx| input.set_placeholder(placeholder, window, cx));
        }
        if self.drop_active && !cx.has_active_drag() {
            self.drop_active = false;
        }

        let banners = self.render_banners(cx);
        let header = self.render_header(cx);
        let collections = self.render_collections(cx);
        self.sync_player(window, cx);
        let detail = self.render_detail(window, cx);
        v_flex()
            .id("page-songs")
            .size_full()
            .gap_2()
            .on_drag_move::<ExternalPaths>(cx.listener(|this, _, _, cx| {
                let usable = this.drop_target().is_some();
                if this.drop_active != usable {
                    this.drop_active = usable;
                    cx.notify();
                }
            }))
            .on_file_drop_exit(cx.listener(|this, _, _, cx| {
                this.drop_active = false;
                cx.notify();
            }))
            .on_drop(cx.listener(|this, paths: &ExternalPaths, _, cx| this.on_drop_paths(paths.paths().to_vec(), cx)))
            .children(banners)
            .child(header)
            .child(
                h_flex()
                    .flex_1()
                    .min_h(px(260.))
                    .gap(px(10.))
                    .items_start()
                    .child(collections)
                    .child(detail),
            )
            .test_support()
    }
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod jacket_tests {
    use gpui_kit as gpui;
    use gpui_kit::{TestAppContext, WindowHandle, component::Root, test::TestWindowExt as _};

    use super::*;
    use crate::test_support::{install_test_backend, open_window, wait_until};

    const CHART: &str = "TITLE:Song\nWAVE:song.ogg\nCOURSE:Oni\nLEVEL:8\n#START\n#END\n";

    fn frame(cx: &mut TestAppContext, handle: WindowHandle<Root>) {
        cx.update_window(handle.into(), |_, window, cx| window.render_frame(cx))
            .unwrap();
    }

    fn click(cx: &mut TestAppContext, handle: WindowHandle<Root>, id: &'static str) {
        frame(cx, handle);
        cx.update_window(handle.into(), |_, window, cx| {
            window.click(id, cx);
        })
        .unwrap();
        cx.run_until_parked();
    }

    /// Waits for the picture in `slot`, draws it, and checks its decoded copy is cached.
    fn shown(
        cx: &mut TestAppContext,
        handle: WindowHandle<Root>,
        page: &Entity<SongsPage>,
        slot: fn(&SongsPage) -> Option<Arc<Image>>,
    ) -> Arc<Image> {
        // the selection's media loads on render
        wait_until(cx, |cx| {
            frame(cx, handle);
            page.read_with(cx, |page, _| slot(page).is_some())
        });
        frame(cx, handle);
        let image = page.read_with(cx, |page, _| slot(page).unwrap());
        assert!(cx.update(|cx| image.is_asset_cached(cx)));
        image
    }

    #[gpui::test]
    fn jackets_free_their_decoded_copy_once_off_screen(cx: &mut TestAppContext) {
        let base = cx.update(install_test_backend);
        let songs = base.join("hub").join("Songs");
        for (name, seed) in [("A", 1), ("B", 2)] {
            let dir = songs.join("Mine").join(name);
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(dir.join("song.tja"), CHART).unwrap();
            std::fs::write(dir.join("jacket.png"), art::tests::picture(seed)).unwrap();
        }
        std::fs::write(songs.join("Mine").join("default.png"), art::tests::picture(0)).unwrap();
        let (handle, page) = open_window(cx, |window, cx| cx.new(|cx| SongsPage::new(window, cx)));
        wait_until(cx, |cx| page.read_with(cx, |page, _| !page.scanning()));

        click(cx, handle, "collection-open-Mine");
        let folder = shown(cx, handle, &page, |page| page.folder_jacket.clone());

        click(cx, handle, "song-row-Mine/A");
        let first = shown(cx, handle, &page, |page| page.song_jacket.clone());
        assert!(!cx.update(|cx| folder.is_asset_cached(cx)));

        click(cx, handle, "song-row-Mine/B");
        let second = shown(cx, handle, &page, |page| {
            page.song_jacket
                .clone()
                .filter(|_| page.media_for.as_deref() == Some("Mine/B"))
        });
        assert!(!cx.update(|cx| first.is_asset_cached(cx)));

        drop(page);
        cx.update_window(handle.into(), |_, window, _| window.remove_window())
            .unwrap();
        cx.run_until_parked();
        assert!(!cx.update(|cx| second.is_asset_cached(cx)));
    }
}
