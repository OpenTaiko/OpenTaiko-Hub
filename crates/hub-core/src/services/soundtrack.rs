//! The OpenTaiko soundtrack catalog and song downloads.

use std::collections::{HashMap, HashSet};
use std::future::Future;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use hub_model::paths::is_plain_rel_path;
use hub_model::soundtrack::{
    branch_url, catalog_url, filter_region, has_plain_paths, indexed_file, parse_branch_commit, parse_tree,
    song_genre_paths, song_install_entries, tree_url, SoundtrackIndex,
};
use hub_model::types::{LocalSong, ScannedGenre, SoundtrackEntry};
use hub_model::validate::valid_soundtrack_slice;

use crate::download::{fetch_cached, install_files, InstallEntry, ProgressFn};
use crate::guard::Guard;
use crate::jobs::Jobs;
use crate::{Error, Result};

/// An index read this recently is used as it is.
const INDEX_MAX_AGE: Duration = Duration::from_secs(10 * 60);
/// An index older than this is dropped when reading a new one fails.
const INDEX_MAX_STALE: Duration = Duration::from_secs(30 * 60);
/// Wait after a failed read before asking GitHub again.
const INDEX_COOLDOWN: Duration = Duration::from_secs(10 * 60);

/// Songs a bulk download runs at once.
pub const BULK_SONG_CONCURRENCY: usize = 3;

/// Genre files kept beside the songs.
const GENRE_FILES: [&str; 2] = ["box.def", "default.png"];

fn songs_dir(guard: &Guard) -> Result<PathBuf> {
    guard
        .paths()
        .global_songs()
        .ok_or_else(|| Error::from("The Hub has no data folder"))
}

// -- catalog and index

/// The catalog from the bytes of soundtrack_info.json, without the songs hidden for `language`.
pub fn parse_catalog(bytes: &[u8], language: &str) -> Result<Vec<SoundtrackEntry>> {
    let valid = valid_soundtrack_slice(bytes).map_err(|e| Error::from(e.to_string()))?;
    if valid.ignored > 0 {
        log::warn!(
            "Ignored {} malformed soundtrack entr{}",
            valid.ignored,
            if valid.ignored == 1 { "y" } else { "ies" }
        );
    }
    Ok(filter_region(valid.items, language))
}

/// Downloads the catalog (cached); `language` is the system language tag.
pub async fn fetch_catalog(cache_dir: &Path, language: &str) -> Result<Vec<SoundtrackEntry>> {
    parse_catalog(&fetch_cached(cache_dir, &catalog_url(), false).await?, language)
}

fn json(url: &str, bytes: &[u8]) -> Result<serde_json::Value> {
    serde_json::from_slice(bytes).map_err(|e| format!("Invalid JSON from {url}: {e}").into())
}

async fn fetch_index_with<F, Fut>(previous: Option<Arc<SoundtrackIndex>>, fetch: &F) -> Result<Arc<SoundtrackIndex>>
where
    F: Fn(String, bool) -> Fut,
    Fut: Future<Output = Result<Vec<u8>>>,
{
    // the head is GitHub's answer of now, never a cached copy
    let url = branch_url();
    let commit =
        parse_branch_commit(&json(&url, &fetch(url.clone(), true).await?)?).map_err(|e| Error::from(e.to_string()))?;
    // GitHub counts every request, so the tree is read only when the head moved
    if let Some(previous) = previous.filter(|p| p.is_at(&commit)) {
        return Ok(previous);
    }
    let url = tree_url(&commit);
    Ok(Arc::new(parse_tree(
        &commit,
        &json(&url, &fetch(url.clone(), false).await?)?,
    )))
}

#[derive(Default)]
struct IndexState {
    index: Option<Arc<SoundtrackIndex>>,
    read_at: Option<Instant>,
    retry_at: Option<Instant>,
}

#[derive(Default)]
struct IndexCell {
    state: Mutex<IndexState>,
    // reads started together share one request
    turn: tokio::sync::Mutex<()>,
}

/// The repository index kept for the session; cheap to clone.
#[derive(Clone, Default)]
pub struct RemoteIndex(Arc<IndexCell>);

impl RemoteIndex {
    fn state(&self) -> std::sync::MutexGuard<'_, IndexState> {
        self.0.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// The index held now, without asking GitHub.
    pub fn current(&self) -> Option<Arc<SoundtrackIndex>> {
        self.state().index.clone()
    }

    // Some(index) when no read is due
    fn settled(&self, now: Instant) -> Option<Option<Arc<SoundtrackIndex>>> {
        let state = self.state();
        let fresh = state.index.is_some() && state.read_at.is_some_and(|t| now.duration_since(t) < INDEX_MAX_AGE);
        let cooling = state.retry_at.is_some_and(|t| now < t);
        (fresh || cooling).then(|| state.index.clone())
    }

    /// The index, read again when old; None: files come from the branch, unchecked.
    // a failed read keeps the old one up to INDEX_MAX_STALE, retried after INDEX_COOLDOWN
    pub async fn ensure(&self, cache_dir: &Path) -> Option<Arc<SoundtrackIndex>> {
        let dir = cache_dir.to_path_buf();
        self.ensure_with(Instant::now, &|url: String, current: bool| {
            let dir = dir.clone();
            async move { fetch_cached(&dir, &url, current).await }
        })
        .await
    }

    async fn ensure_with<F, Fut>(&self, now: impl Fn() -> Instant, fetch: &F) -> Option<Arc<SoundtrackIndex>>
    where
        F: Fn(String, bool) -> Fut,
        Fut: Future<Output = Result<Vec<u8>>>,
    {
        if let Some(index) = self.settled(now()) {
            return index;
        }
        let _turn = self.0.turn.lock().await;
        if let Some(index) = self.settled(now()) {
            return index;
        }
        let read = fetch_index_with(self.current(), fetch).await;
        let mut state = self.state();
        match read {
            Ok(index) => {
                state.index = Some(index);
                state.read_at = Some(now());
            }
            Err(e) => {
                log::error!("Failed to fetch the soundtrack repository tree: {e}");
                let now = now();
                state.retry_at = Some(now + INDEX_COOLDOWN);
                if state.read_at.is_some_and(|t| now.duration_since(t) > INDEX_MAX_STALE) {
                    state.index = None;
                }
            }
        }
        state.index.clone()
    }
}

// -- songs

/// True for a file the game reads as a chart.
pub fn is_chart_file(name: &str) -> bool {
    const CHART_EXTENSIONS: [&str; 7] = ["tja", "tci", "optktci", "tcm", "optktcm", "tct", "optktct"];
    name.rsplit_once('.')
        .is_some_and(|(_, ext)| CHART_EXTENSIONS.iter().any(|c| ext.eq_ignore_ascii_case(c)))
}

/// Removes the chart files of a song folder that `kept` lacks; returns their names.
// compared without case; failures are logged, the update itself is done
pub async fn remove_stale_charts(guard: &Guard, rel_path: &str, kept: &[String]) -> Vec<String> {
    let kept: HashSet<String> = kept.iter().map(|k| k.to_lowercase()).collect();
    let mut removed = Vec::new();
    let result: Result<()> = async {
        let base = songs_dir(guard)?;
        let dir = crate::library::resolve_inside(&base, rel_path)?;
        let mut entries = tokio::fs::read_dir(&dir)
            .await
            .map_err(|e| format!("Could not read {}: {e}", dir.display()))?;
        while let Some(entry) = entries.next_entry().await.map_err(|e| e.to_string())? {
            let Ok(name) = entry.file_name().into_string() else {
                continue;
            };
            let is_file = entry.file_type().await.is_ok_and(|t| t.is_file());
            if !is_file || !is_chart_file(&name) || kept.contains(&name.to_lowercase()) {
                continue;
            }
            crate::library::delete_library_entry(guard, &base, &format!("{rel_path}/{name}")).await?;
            removed.push(name);
        }
        Ok(())
    }
    .await;
    if let Err(e) = result {
        // a file left only shows as a second chart
        log::error!("Could not remove the old charts of {rel_path}: {e}");
    }
    removed
}

/// Why a song was not installed.
#[derive(Debug)]
pub enum SongFailure {
    /// A catalog path could leave the Songs folder; nothing was downloaded.
    UnsafePaths,
    Cancelled,
    Failed(Error),
}

pub use super::PercentFn;

/// Downloads or updates one song in the shared Songs folder; returns what to record.
// `installed` keeps its folder and loses stale charts; genre files: GenreMetadata
pub async fn install_song(
    guard: &Guard,
    jobs: &Jobs,
    job: Option<&str>,
    remote: &RemoteIndex,
    song: &SoundtrackEntry,
    installed: Option<&LocalSong>,
    on_percent: PercentFn,
) -> std::result::Result<LocalSong, SongFailure> {
    let index = remote.ensure(&guard.paths().cache_dir).await;

    // catalog paths decide where files are written
    if !has_plain_paths(song) {
        log::error!(
            "Refusing catalog paths of {}: {} {:?}",
            song.unique_id,
            song.tja_folder_path,
            song.tja_files_path
        );
        return Err(SongFailure::UnsafePaths);
    }
    let base = songs_dir(guard).map_err(SongFailure::Failed)?;
    let rel_path = installed
        .map_or(song.tja_folder_path.as_str(), |l| l.chart_relative_path.as_str())
        .replace('\\', "/");
    let entries = song_install_entries(song, index.as_deref());
    let kept: Vec<String> = entries.iter().map(|e| e.rel_path.clone()).collect();

    let total = song.chart_size * 1024.0 * 1024.0;
    let received = Arc::new(Mutex::new(0i64));
    let progress: ProgressFn = Arc::new(move |p| {
        let mut sum = received.lock().unwrap_or_else(|e| e.into_inner());
        *sum += p.progress;
        on_percent(100.0 * (*sum as f64) / total);
    });
    if let Err(e) = install_files(guard, jobs, job, &base.join(&rel_path), entries, None, progress).await {
        if e.is_cancelled() {
            return Err(SongFailure::Cancelled);
        }
        log::error!("Download of {} failed: {e}", song.unique_id);
        return Err(SongFailure::Failed(e));
    }

    // an update writes the new version's files only; the game lists every chart file
    if installed.is_some() {
        remove_stale_charts(guard, &rel_path, &kept).await;
    }

    Ok(LocalSong {
        chart_md5s: vec![song.tja_md5.clone()],
        // a song the user moved stays where it is
        chart_relative_path: installed.map_or_else(|| song.tja_folder_path.clone(), |l| l.chart_relative_path.clone()),
    })
}

/// A song a bulk run is to download, with its installed copy.
#[derive(Debug, Clone)]
pub struct PendingSong {
    pub song: Arc<SoundtrackEntry>,
    pub installed: Option<LocalSong>,
}

/// One song of a bulk run finished.
#[derive(Debug, Clone)]
pub struct BulkStep {
    pub unique_id: String,
    /// Some when it was installed.
    pub installed: Option<LocalSong>,
    pub done: usize,
    pub failed: usize,
    pub total: usize,
    /// Megabytes of the run still to come.
    pub mb_left: f64,
}

/// How a bulk run ended.
#[derive(Debug, Clone, Default)]
pub struct BulkReport {
    pub done: usize,
    pub failed: usize,
    pub total: usize,
    /// The job was cancelled before every song ran.
    pub cancelled: bool,
    /// Genre folders above the songs that arrived, outermost first, each once.
    pub genres: Vec<String>,
}

/// Percent of a song of a bulk run, by unique id.
pub type SongPercentFn = Arc<dyn Fn(&str, f64) + Send + Sync>;
/// A song of a bulk run finished.
pub type BulkStepFn = Arc<dyn Fn(BulkStep) + Send + Sync>;

/// Downloads songs a few at a time, in order, until the job is cancelled.
pub async fn install_songs(
    guard: &Guard,
    jobs: &Jobs,
    job: Option<&str>,
    remote: &RemoteIndex,
    pending: Vec<PendingSong>,
    on_percent: SongPercentFn,
    on_step: BulkStepFn,
) -> BulkReport {
    let total = pending.len();
    let cancel = jobs.token(job);
    struct Run {
        next: usize,
        report: BulkReport,
        seen: HashSet<String>,
        mb_left: f64,
    }
    let run = Mutex::new(Run {
        next: 0,
        report: BulkReport {
            total,
            ..BulkReport::default()
        },
        seen: HashSet::new(),
        mb_left: pending.iter().map(|p| p.song.chart_size).sum(),
    });
    if total > 0 {
        remote.ensure(&guard.paths().cache_dir).await;
    }

    let (run, pending, cancel, on_percent, on_step) = (&run, &pending, &cancel, &on_percent, &on_step);
    let worker = || async move {
        loop {
            if cancel.is_cancelled() {
                break;
            }
            let Some(item) = ({
                let mut run = run.lock().unwrap_or_else(|e| e.into_inner());
                let item = pending.get(run.next);
                run.next += 1;
                item
            }) else {
                break;
            };
            let id = item.song.unique_id.clone();
            let percent = {
                let (on_percent, id) = (on_percent.clone(), id.clone());
                Arc::new(move |p: f64| on_percent(&id, p)) as PercentFn
            };
            let outcome = install_song(guard, jobs, job, remote, &item.song, item.installed.as_ref(), percent).await;
            let step = {
                let mut run = run.lock().unwrap_or_else(|e| e.into_inner());
                let installed = match outcome {
                    Ok(local) => {
                        run.report.done += 1;
                        for genre in song_genre_paths(&item.song) {
                            if run.seen.insert(genre.clone()) {
                                run.report.genres.push(genre);
                            }
                        }
                        Some(local)
                    }
                    Err(SongFailure::Cancelled) => None,
                    Err(_) => {
                        run.report.failed += 1;
                        None
                    }
                };
                run.mb_left = (run.mb_left - item.song.chart_size).max(0.0);
                BulkStep {
                    unique_id: id,
                    installed,
                    done: run.report.done,
                    failed: run.report.failed,
                    total,
                    mb_left: run.mb_left,
                }
            };
            on_step(step);
        }
    };
    // a few songs at a time, each downloading several files at once
    match total.min(BULK_SONG_CONCURRENCY) {
        0 => {}
        1 => worker().await,
        2 => {
            tokio::join!(worker(), worker());
        }
        _ => {
            tokio::join!(worker(), worker(), worker());
        }
    }
    let mut report = std::mem::take(&mut run.lock().unwrap_or_else(|e| e.into_inner()).report);
    report.cancelled = cancel.is_cancelled();
    report
}

// -- genre folders

/// What `GenreMetadata::ensure` downloaded into one genre folder.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct GenreUpdate {
    pub changed: bool,
    /// Git blob SHA of a box.def written from the index, for the scanned genre.
    pub box_def_sha1: Option<String>,
    /// Same for default.png.
    pub preimage_sha1: Option<String>,
}

#[derive(Default)]
struct GenreState {
    // one genre at a time: songs of one genre would write the same box.def
    turn: tokio::sync::Mutex<()>,
    // genres whose box.def was refreshed without the index this session
    blind: Mutex<HashSet<String>>,
    // (genre, file) to the SHA written since the last scan
    written: Mutex<HashMap<(String, &'static str), String>>,
}

/// Keeps genre box.def and default.png in step with the repository; cheap to clone.
#[derive(Clone, Default)]
pub struct GenreMetadata(Arc<GenreState>);

impl GenreMetadata {
    /// Forgets the SHAs written since the last scan; call after a scan.
    pub fn forget_written(&self) {
        self.0.written.lock().unwrap_or_else(|e| e.into_inner()).clear();
    }

    /// Downloads a genre's box.def and default.png when missing or changed upstream.
    // without the index: box.def once a session, the image only when missing
    pub async fn ensure(
        &self,
        guard: &Guard,
        jobs: &Jobs,
        job: Option<&str>,
        remote: &RemoteIndex,
        genre_path: &str,
        local: Option<&ScannedGenre>,
    ) -> Result<GenreUpdate> {
        let _turn = self.0.turn.lock().await;
        if !is_plain_rel_path(genre_path) {
            return Err(format!("Refusing the genre path {genre_path:?}").into());
        }
        let dir = songs_dir(guard)?.join(genre_path);
        let index = remote.current();
        let mut update = GenreUpdate::default();
        for file in GENRE_FILES {
            let is_box_def = file == "box.def";
            let written = self
                .0
                .written
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .get(&(genre_path.to_string(), file))
                .cloned();
            let local_sha = written.or_else(|| {
                local.and_then(|g| {
                    if is_box_def {
                        g.box_def_sha1.clone()
                    } else {
                        g.preimage_sha1.clone()
                    }
                })
            });
            let remote_file = indexed_file(&format!("{genre_path}/{file}"), index.as_deref());

            let needs = if index.is_some() {
                remote_file.git_sha.is_some() && local_sha != remote_file.git_sha
            } else if is_box_def {
                self.0
                    .blind
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .insert(genre_path.to_string())
            } else {
                !tokio::fs::try_exists(dir.join(file)).await.unwrap_or(false)
            };
            if !needs {
                continue;
            }
            let entry = InstallEntry {
                url: remote_file.url,
                rel_path: file.into(),
                optional: remote_file.git_sha.is_none(),
                git_sha: remote_file.git_sha.clone(),
                size: remote_file.size,
            };
            match install_files(guard, jobs, job, &dir, vec![entry], None, Arc::new(|_| {})).await {
                Ok(report) if report.downloaded.is_empty() => {}
                Ok(_) => {
                    update.changed = true;
                    if let Some(sha) = remote_file.git_sha {
                        self.0
                            .written
                            .lock()
                            .unwrap_or_else(|e| e.into_inner())
                            .insert((genre_path.to_string(), file), sha.clone());
                        if is_box_def {
                            update.box_def_sha1 = Some(sha);
                        } else {
                            update.preimage_sha1 = Some(sha);
                        }
                    }
                }
                Err(e) => log::error!("Failed to update {genre_path}/{file}: {e}"),
            }
        }
        Ok(update)
    }

    /// Refreshes a bulk run's genres (all scanned ones with `every_genre`); returns those changed.
    #[allow(clippy::too_many_arguments)]
    pub async fn refresh_all(
        &self,
        guard: &Guard,
        jobs: &Jobs,
        job: Option<&str>,
        remote: &RemoteIndex,
        downloaded: &[String],
        scanned: &HashMap<String, ScannedGenre>,
        every_genre: bool,
    ) -> Vec<(String, GenreUpdate)> {
        let mut genres: Vec<String> = Vec::new();
        if every_genre && remote.current().is_some() {
            genres.extend(scanned.keys().cloned());
            genres.sort();
        }
        genres.extend(downloaded.iter().cloned());
        let mut seen = HashSet::new();
        genres.retain(|g| seen.insert(g.clone()));

        let cancel = jobs.token(job);
        let mut changed = Vec::new();
        for genre in genres {
            if cancel.is_cancelled() {
                break;
            }
            match self.ensure(guard, jobs, job, remote, &genre, scanned.get(&genre)).await {
                Ok(update) if update.changed => changed.push((genre, update)),
                Ok(_) => {}
                Err(e) => log::error!("Failed to update the genre {genre}: {e}"),
            }
        }
        changed
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::sync::atomic::{AtomicUsize, Ordering};

    const COMMIT: &str = "0123456789abcdef0123456789abcdef01234567";
    const OTHER: &str = "89abcdef0123456789abcdef0123456789abcdef";

    fn entry(id: &str) -> serde_json::Value {
        json!({
            "uniqueId": id, "tjaFolderPath": "01 Pop\\Song", "tjaFilesPath": ["01 Pop\\Song\\song.tja"], "tjaGenreFolder": "01 Pop",
            "tjaMD5": "md5", "chartSize": 1.5, "chartTitle": "Song", "chartDifficulties": { "Oni": 8 }, "chartMakers": {},
            "chartAudioFilePath": "song.ogg"
        })
    }

    #[test]
    fn parses_the_catalog_and_hides_regional_songs() {
        let bytes =
            serde_json::to_vec(&json!([entry("a"), entry("losTPEtAlSwANDERRBHLiXoUNdsetSUnaN"), { "uniqueId": 3 }]))
                .unwrap();
        assert_eq!(parse_catalog(&bytes, "en-US").unwrap().len(), 2);
        let hidden = parse_catalog(&bytes, "zh-CN").unwrap();
        assert_eq!(hidden.iter().map(|s| s.unique_id.as_str()).collect::<Vec<_>>(), ["a"]);
        assert!(parse_catalog(b"{}", "en").is_err());
        assert!(parse_catalog(b"not json", "en").is_err());
    }

    /// A stand-in for GitHub: the branch head is `head`, each request is counted.
    struct FakeGitHub {
        head: Mutex<&'static str>,
        fail: Mutex<bool>,
        branch: AtomicUsize,
        tree: AtomicUsize,
    }

    impl FakeGitHub {
        fn new() -> Arc<Self> {
            Arc::new(Self {
                head: Mutex::new(COMMIT),
                fail: Mutex::new(false),
                branch: 0.into(),
                tree: 0.into(),
            })
        }

        fn fetch(self: &Arc<Self>) -> impl Fn(String, bool) -> std::future::Ready<Result<Vec<u8>>> {
            let this = self.clone();
            move |url: String, current: bool| {
                if *this.fail.lock().unwrap() {
                    return std::future::ready(Err(Error::Http {
                        status: 403,
                        message: "rate limited".into(),
                    }));
                }
                let head = *this.head.lock().unwrap();
                let body = if url == branch_url() {
                    assert!(current, "the head must be GitHub's answer of now");
                    this.branch.fetch_add(1, Ordering::SeqCst);
                    json!({ "commit": { "sha": head } })
                } else {
                    assert_eq!(url, tree_url(head));
                    this.tree.fetch_add(1, Ordering::SeqCst);
                    json!({ "tree": [{ "type": "blob", "path": "01 Pop/box.def", "sha": head, "size": 3 }] })
                };
                std::future::ready(Ok(serde_json::to_vec(&body).unwrap()))
            }
        }
    }

    fn block_on<T>(future: impl Future<Output = T>) -> T {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
            .block_on(future)
    }

    #[test]
    fn reads_the_tree_only_when_the_head_moved() {
        let github = FakeGitHub::new();
        let fetch = github.fetch();
        block_on(async {
            let first = fetch_index_with(None, &fetch).await.unwrap();
            assert_eq!(first.commit, COMMIT);
            assert_eq!(first.files["01 Pop/box.def"].size, Some(3));
            let same = fetch_index_with(Some(first.clone()), &fetch).await.unwrap();
            assert!(Arc::ptr_eq(&first, &same));
            assert_eq!(
                (github.branch.load(Ordering::SeqCst), github.tree.load(Ordering::SeqCst)),
                (2, 1)
            );

            *github.head.lock().unwrap() = OTHER;
            let moved = fetch_index_with(Some(first), &fetch).await.unwrap();
            assert_eq!(moved.commit, OTHER);
            assert_eq!(github.tree.load(Ordering::SeqCst), 2);
        });
    }

    #[test]
    fn a_branch_answer_without_a_commit_fails() {
        let fetch = |_: String, _: bool| std::future::ready(Ok(b"{\"commit\":{}}".to_vec()));
        assert!(block_on(fetch_index_with(None, &fetch)).is_err());
    }

    #[test]
    fn the_session_index_is_reused_kept_through_failures_then_dropped() {
        let github = FakeGitHub::new();
        let fetch = github.fetch();
        let start = Instant::now();
        let clock = Mutex::new(start);
        let now = || *clock.lock().unwrap();
        let advance = |by: Duration| *clock.lock().unwrap() += by;
        let remote = RemoteIndex::default();
        block_on(async {
            assert_eq!(remote.ensure_with(now, &fetch).await.unwrap().commit, COMMIT);
            // fresh: not asked again
            advance(Duration::from_secs(60));
            remote.ensure_with(now, &fetch).await.unwrap();
            assert_eq!(github.branch.load(Ordering::SeqCst), 1);

            // old: asked again; a failure keeps the old index and waits before retrying
            advance(INDEX_MAX_AGE);
            *github.fail.lock().unwrap() = true;
            assert!(remote.ensure_with(now, &fetch).await.is_some());
            *github.fail.lock().unwrap() = false;
            advance(Duration::from_secs(60));
            assert!(remote.ensure_with(now, &fetch).await.is_some());
            assert_eq!(github.branch.load(Ordering::SeqCst), 1);

            // failing past the stale limit drops it
            advance(INDEX_COOLDOWN);
            *github.fail.lock().unwrap() = true;
            advance(INDEX_MAX_STALE);
            assert!(remote.ensure_with(now, &fetch).await.is_none());
            assert!(remote.current().is_none());

            advance(INDEX_COOLDOWN);
            *github.fail.lock().unwrap() = false;
            assert!(remote.ensure_with(now, &fetch).await.is_some());
        });
    }

    #[test]
    fn knows_every_chart_extension_in_any_case() {
        for name in [
            "a.tja",
            "b.TCI",
            "c.optktci",
            "d.Tcm",
            "e.optktcm",
            "f.tct",
            "g.OPTKTCT",
            ".tja",
        ] {
            assert!(is_chart_file(name), "{name}");
        }
        for name in ["song.ogg", "tja", "a.tja.bak", "a.xtja", "box.def"] {
            assert!(!is_chart_file(name), "{name}");
        }
    }

    #[test]
    fn removes_only_chart_files_the_new_version_lacks() {
        let (guard, _tmp) = crate::guard::test_guard();
        let songs = guard.paths().global_songs().unwrap();
        let dir = songs.join("01 Pop").join("Song");
        std::fs::create_dir_all(dir.join("sub.tja")).unwrap();
        for name in ["Song.TJA", "old.tci", "old.optktcm", "song.ogg", "notes.txt"] {
            std::fs::write(dir.join(name), b"x").unwrap();
        }
        let mut removed = block_on(remove_stale_charts(
            &guard,
            "01 Pop/Song",
            &["song.tja".into(), "song.ogg".into()],
        ));
        removed.sort();
        assert_eq!(removed, ["old.optktcm", "old.tci"]);
        let mut left: Vec<_> = std::fs::read_dir(&dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect();
        left.sort();
        assert_eq!(left, ["Song.TJA", "notes.txt", "song.ogg", "sub.tja"]);

        // a missing folder or one outside the library removes nothing
        assert!(block_on(remove_stale_charts(&guard, "missing", &[])).is_empty());
        assert!(block_on(remove_stale_charts(&guard, "../x", &[])).is_empty());
    }

    #[test]
    fn a_song_with_unsafe_catalog_paths_is_refused_before_any_download() {
        let (guard, _tmp) = crate::guard::test_guard();
        let mut song: SoundtrackEntry = serde_json::from_value(entry("a")).unwrap();
        song.tja_files_path = vec!["..\\..\\evil.tja".into()];
        let remote = RemoteIndex::default();
        // a failed index read waits before the next: no request leaves this test
        remote.state().retry_at = Some(Instant::now() + INDEX_COOLDOWN);
        let outcome = block_on(install_song(
            &guard,
            &Jobs::default(),
            None,
            &remote,
            &song,
            None,
            Arc::new(|_| {}),
        ));
        assert!(matches!(outcome, Err(SongFailure::UnsafePaths)));
    }

    #[test]
    fn a_cancelled_bulk_run_starts_no_song() {
        let (guard, _tmp) = crate::guard::test_guard();
        let jobs = Jobs::default();
        jobs.token(Some("bulk"));
        jobs.cancel("bulk");
        let remote = RemoteIndex::default();
        remote.state().retry_at = Some(Instant::now() + INDEX_COOLDOWN);
        let song: Arc<SoundtrackEntry> = Arc::new(serde_json::from_value(entry("a")).unwrap());
        let pending = vec![PendingSong { song, installed: None }];
        let steps = Arc::new(AtomicUsize::new(0));
        let counted = steps.clone();
        let report = block_on(install_songs(
            &guard,
            &jobs,
            Some("bulk"),
            &remote,
            pending,
            Arc::new(|_, _| {}),
            Arc::new(move |_| {
                counted.fetch_add(1, Ordering::SeqCst);
            }),
        ));
        assert!(report.cancelled);
        assert_eq!((report.done, report.failed, report.total), (0, 0, 1));
        assert_eq!(steps.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn a_genre_path_outside_the_library_is_refused() {
        let (guard, _tmp) = crate::guard::test_guard();
        let remote = RemoteIndex::default();
        let genres = GenreMetadata::default();
        assert!(block_on(genres.ensure(&guard, &Jobs::default(), None, &remote, "../x", None)).is_err());
    }

    #[test]
    fn with_an_index_an_up_to_date_genre_downloads_nothing() {
        let (guard, _tmp) = crate::guard::test_guard();
        let github = FakeGitHub::new();
        let remote = RemoteIndex::default();
        block_on(remote.ensure_with(Instant::now, &github.fetch()));
        let local = ScannedGenre {
            rel_path: "01 Pop".into(),
            title: None,
            box_def_sha1: Some(COMMIT.into()),
            preimage_sha1: None,
        };
        // default.png is not in the index and box.def matches: no request
        let update =
            block_on(GenreMetadata::default().ensure(&guard, &Jobs::default(), None, &remote, "01 Pop", Some(&local)))
                .unwrap();
        assert_eq!(update, GenreUpdate::default());
    }
}
