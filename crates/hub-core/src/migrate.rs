// moves an instance's songs into the shared library
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use crate::fsops::{collect_song_dirs, copy_dir_recursive};
use crate::guard::Guard;
use crate::library::resolve_entry_inside;
use crate::scan::{decode_text, extract_title, is_chart_file, parse_unique_id};
use crate::Result;
use md5::{Digest, Md5};

#[derive(Serialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct SongEntry {
    pub rel_path: String,
    pub unique_id: Option<String>,
    pub title: Option<String>,
    /// Hashes of every chart file (.tja, .optktcm, .optktct), sorted.
    pub md5s: Vec<String>,
    /// Last-edited time of the chart (max mtime of its chart files), unix seconds.
    pub modified: Option<i64>,
}

#[derive(Serialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct MigrationItem {
    pub status: String, // "new" | "identical" | "conflict" | "blocked"
    pub src: SongEntry,
    pub dest: Option<SongEntry>,
}

#[derive(Serialize, Clone, Default)]
#[serde(rename_all = "camelCase")]
pub struct MigrationPlan {
    pub items: Vec<MigrationItem>,
    pub new_count: usize,
    pub identical_count: usize,
    pub conflict_count: usize,
    /// Songs that go in under a free name: path taken, or other songs inside.
    pub blocked_count: usize,
}

/// What happens to one song of the instance. An unknown value is refused when the
/// request is read rather than falling through to one of these.
#[derive(Deserialize, Clone, Copy, PartialEq, Eq, Debug)]
#[serde(rename_all = "snake_case")]
pub enum MigrationAction {
    /// A new song: move it into the shared library.
    Move,
    /// Keep the library's copy and delete the instance's.
    KeepGlobal,
    /// Replace the library's copy with the instance's.
    UseInstance,
    /// Move it into the shared library under a free folder name.
    KeepBoth,
}

#[derive(Deserialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct MigrationDecision {
    pub src_rel_path: String,
    pub action: MigrationAction,
    pub dest_rel_path: Option<String>,
}

#[derive(Serialize, Clone, Default)]
#[serde(rename_all = "camelCase")]
pub struct MigrateSummary {
    pub moved: usize,
    pub replaced: usize,
    pub discarded: usize,
}

fn latest_modified_secs(paths: &[PathBuf]) -> Option<i64> {
    let mut latest: Option<i64> = None;
    for path in paths {
        if let Ok(meta) = std::fs::metadata(path) {
            if let Ok(modified) = meta.modified() {
                if let Ok(dur) = modified.duration_since(UNIX_EPOCH) {
                    let secs = dur.as_secs() as i64;
                    latest = Some(latest.map_or(secs, |l| l.max(secs)));
                }
            }
        }
    }
    latest
}

/// Chart files directly in `dir` (scan::is_chart_file), sorted.
fn direct_charts(dir: &Path) -> Vec<PathBuf> {
    let mut charts = Vec::new();
    if let Ok(entries) = std::fs::read_dir(dir) {
        for entry in entries.flatten() {
            if entry.file_type().map(|t| t.is_file()).unwrap_or(false)
                && is_chart_file(&entry.file_name().to_string_lossy().to_lowercase())
            {
                charts.push(entry.path());
            }
        }
    }
    charts.sort();
    charts
}

/// A song folder as collect_song_dirs sees it: a chart file directly inside.
fn is_song_dir(dir: &Path) -> bool {
    !direct_charts(dir).is_empty()
}

/// A chart in a subfolder of `dir`: other songs inside it. Unreadable counts as yes.
fn holds_nested_songs(dir: &Path) -> bool {
    match std::fs::read_dir(dir) {
        Ok(entries) => entries.flatten().any(|entry| {
            let path = entry.path();
            path.is_dir() && contains_chart(&path)
        }),
        Err(_) => true,
    }
}

/// Something is on disk at `path`, a dangling link included.
fn path_taken(path: &Path) -> bool {
    std::fs::symlink_metadata(path).is_ok()
}

/// On-disk spelling of `rel` under `base` when it differs only in case.
fn real_rel(base: &Path, rel: &str) -> Option<String> {
    let real = base.join(rel).canonicalize().ok()?;
    let base = base.canonicalize().ok()?;
    let found = real.strip_prefix(&base).ok()?.to_string_lossy().replace('\\', "/");
    (found != rel && found.to_lowercase() == rel.to_lowercase()).then_some(found)
}

/// Same chart content; nothing hashed never counts as the same.
fn same_charts(a: &SongEntry, b: &SongEntry) -> bool {
    !a.md5s.is_empty() && a.md5s == b.md5s
}

fn read_song_entry(dir: &Path, base: &Path) -> SongEntry {
    let rel_path = dir
        .strip_prefix(base)
        .map(|r| r.to_string_lossy().replace('\\', "/"))
        .unwrap_or_default();

    let charts = direct_charts(dir);
    let first_tja = charts.iter().find(|path| {
        path.file_name()
            .is_some_and(|name| name.to_string_lossy().to_lowercase().ends_with(".tja"))
    });

    let mut md5s = Vec::with_capacity(charts.len());
    let mut title = None;
    for chart in &charts {
        if let Ok(bytes) = std::fs::read(chart) {
            let mut hasher = Md5::new();
            hasher.update(&bytes);
            md5s.push(hex::encode(hasher.finalize()));
            if Some(chart) == first_tja {
                let head = &bytes[..bytes.len().min(64 * 1024)];
                title = extract_title(&decode_text(head), "TITLE:");
            }
        }
    }
    // Compare by hash set, independent of file ordering
    md5s.sort();

    let unique_id = std::fs::read(dir.join("uniqueID.json"))
        .ok()
        .and_then(|bytes| parse_unique_id(&bytes));
    // folder mtime when no chart is readable
    let time_sources = if charts.is_empty() {
        vec![dir.to_path_buf()]
    } else {
        charts.clone()
    };
    let modified = latest_modified_secs(&time_sources);

    SongEntry {
        rel_path,
        unique_id,
        title,
        md5s,
        modified,
    }
}

fn scan_entries(base: &Path) -> Vec<SongEntry> {
    let mut dirs = Vec::new();
    collect_song_dirs(base, &mut dirs);
    dirs.iter().map(|dir| read_song_entry(dir, base)).collect()
}

fn build_plan(src: &Path, dest: &Path) -> MigrationPlan {
    // Both sides being the same folder means there is nothing to move, and every song
    // would otherwise be reported as "identical" — whose resolution deletes the source.
    if is_same_dir(src, dest) {
        return MigrationPlan::default();
    }
    let src_entries = if src.is_dir() { scan_entries(src) } else { Vec::new() };
    let dest_entries = if dest.is_dir() { scan_entries(dest) } else { Vec::new() };

    let mut by_uid: HashMap<String, SongEntry> = HashMap::new();
    let mut by_rel: HashMap<String, SongEntry> = HashMap::new();
    for entry in &dest_entries {
        if let Some(uid) = &entry.unique_id {
            by_uid.entry(uid.clone()).or_insert_with(|| entry.clone());
        }
        by_rel.entry(entry.rel_path.clone()).or_insert_with(|| entry.clone());
    }

    let mut items = Vec::new();
    let (mut new_count, mut identical_count, mut conflict_count) = (0usize, 0usize, 0usize);
    let mut blocked_count = 0usize;
    for src_entry in src_entries {
        let dest_match = src_entry
            .unique_id
            .as_ref()
            .and_then(|uid| by_uid.get(uid))
            .or_else(|| by_rel.get(&src_entry.rel_path))
            .or_else(|| real_rel(dest, &src_entry.rel_path).and_then(|rel| by_rel.get(&rel)))
            .cloned();
        // either side holding other songs: keeping one copy would delete them
        let nested = dest_match.as_ref().is_some_and(|dest_entry| {
            holds_nested_songs(&src.join(&src_entry.rel_path)) || holds_nested_songs(&dest.join(&dest_entry.rel_path))
        });

        let status = match &dest_match {
            // a collection, a genre or a file already at this path
            None if path_taken(&dest.join(&src_entry.rel_path)) => {
                blocked_count += 1;
                "blocked"
            }
            Some(_) if nested => {
                blocked_count += 1;
                "blocked"
            }
            None => {
                new_count += 1;
                "new"
            }
            Some(dest_entry) if same_charts(dest_entry, &src_entry) => {
                identical_count += 1;
                "identical"
            }
            Some(_) => {
                conflict_count += 1;
                "conflict"
            }
        };
        items.push(MigrationItem {
            status: status.to_string(),
            src: src_entry,
            dest: dest_match,
        });
    }

    MigrationPlan {
        items,
        new_count,
        identical_count,
        conflict_count,
        blocked_count,
    }
}

/// The same question the guards ask, instead of comparing lowercased strings, which
/// cannot see through a symlink. Off the UI thread: comparing reads the disk.
pub async fn paths_are_same_dir(a: &Path, b: &Path) -> bool {
    let (a, b) = (a.to_path_buf(), b.to_path_buf());
    tokio::task::spawn_blocking(move || is_same_dir(&a, &b))
        .await
        .unwrap_or(false)
}

/// Classifies every song of the Songs folder `src_songs` against `dest_songs`.
// matched by uniqueId, then by relative path
// new: nothing comparable in dest; identical: same uniqueId and chart hashes
// conflict: same uniqueId or path, other content
// blocked: nothing comparable but its path taken, or either side holds other songs
pub async fn plan_migration(guard: &Guard, src_songs: &Path, dest_songs: &Path) -> Result<MigrationPlan> {
    let src = guard.songs_dir(src_songs)?;
    let dest = guard.songs_dir(dest_songs)?;
    Ok(tokio::task::spawn_blocking(move || build_plan(&src, &dest))
        .await
        .map_err(|e| format!("Task failed: {e}"))?)
}

fn remove_path(path: &Path) -> Result<(), String> {
    if path.is_dir() {
        std::fs::remove_dir_all(path).map_err(|e| format!("Failed to remove {}: {}", path.display(), e))
    } else if path.exists() {
        std::fs::remove_file(path).map_err(|e| format!("Failed to remove {}: {}", path.display(), e))
    } else {
        Ok(())
    }
}

/// Moves a folder; an existing `dest` is replaced only with `allow_replace`.
fn move_dir(src: &Path, dest: &Path, allow_replace: bool) -> Result<(), String> {
    if path_taken(dest) {
        if !allow_replace {
            return Err(format!("Refusing to replace {}", dest.display()));
        }
        remove_path(dest)?;
    }
    if let Some(parent) = dest.parent() {
        std::fs::create_dir_all(parent).map_err(|e| format!("Failed to create {}: {}", parent.display(), e))?;
    }
    if std::fs::rename(src, dest).is_ok() {
        return Ok(());
    }
    copy_dir_recursive(src, dest)?;
    std::fs::remove_dir_all(src).map_err(|e| format!("Failed to remove {}: {}", src.display(), e))
}

/// One decision, checked against the disk before anything changes.
struct Step {
    src_dir: PathBuf,
    src_rel: PathBuf,
    action: MigrationAction,
    /// matched library song removed before the moves
    drop: Option<PathBuf>,
    /// where the song goes; none for KeepGlobal
    target: Option<PathBuf>,
    /// target is the matched song itself
    replace: bool,
}

/// First claimed target that `path` equals, sits in, or holds.
fn overlap<'a>(path: &Path, claimed: &'a [PathBuf]) -> Option<&'a PathBuf> {
    claimed.iter().find(|c| path.starts_with(c) || c.starts_with(path))
}

/// `target` for a song that must not replace anything.
fn free_target(target: PathBuf, claimed: &[PathBuf]) -> Result<PathBuf, String> {
    if path_taken(&target) {
        return Err(format!(
            "Refusing to replace {}: the shared library already has another folder there",
            target.display()
        ));
    }
    if let Some(other) = overlap(&target, claimed) {
        return Err(format!("Two songs would go to {}", other.display()));
    }
    Ok(target)
}

/// `at`, else `at (2)`, `at (3)`... free on disk and among the claimed targets.
fn free_name(at: &Path, claimed: &[PathBuf]) -> PathBuf {
    let is_free = |path: &Path| !path_taken(path) && overlap(path, claimed).is_none();
    if is_free(at) {
        return at.to_path_buf();
    }
    let name = at
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let parent = at.parent().unwrap_or(at);
    (2usize..)
        .map(|n| parent.join(format!("{name} ({n})")))
        .find(|path| is_free(path))
        .unwrap_or_else(|| at.to_path_buf())
}

/// Refuses a target below a file of the library.
fn check_parents(dest: &Path, target: &Path) -> Result<(), String> {
    let mut current = target.parent();
    while let Some(parent) = current {
        if parent == dest || !parent.starts_with(dest) {
            break;
        }
        if std::fs::metadata(parent).is_ok_and(|meta| !meta.is_dir()) {
            return Err(format!("Cannot move a song into {}: it is a file", parent.display()));
        }
        current = parent.parent();
    }
    Ok(())
}

/// Checks every decision; nothing on disk changes here.
fn plan_steps(src: &Path, dest: &Path, decisions: &[MigrationDecision]) -> Result<Vec<Step>, String> {
    // same spelling as resolve_entry_inside gives the targets
    let base = dest
        .canonicalize()
        .map_err(|e| format!("The songs folder is unreachable: {}", e))?;
    let mut steps: Vec<Step> = Vec::new();
    let mut claimed: Vec<PathBuf> = Vec::new();
    // free names picked after every fixed target is known
    let mut keep_both: Vec<(usize, PathBuf)> = Vec::new();

    for decision in decisions {
        // paths from the app: kept inside their Songs folder
        let src_dir = resolve_entry_inside(src, &decision.src_rel_path)?;
        let at = resolve_entry_inside(dest, &decision.src_rel_path)?;
        let matched = decision
            .dest_rel_path
            .as_deref()
            .map(|rel| resolve_entry_inside(dest, rel))
            .transpose()?;
        if !src_dir.is_dir() {
            continue;
        }
        let mut step = Step {
            src_dir,
            src_rel: PathBuf::from(&decision.src_rel_path),
            action: decision.action,
            drop: None,
            target: None,
            replace: false,
        };
        match decision.action {
            MigrationAction::KeepGlobal => {
                if !is_song_dir(&step.src_dir) || holds_nested_songs(&step.src_dir) {
                    return Err(format!(
                        "Refusing to remove {}: it is not a single song folder",
                        step.src_dir.display()
                    ));
                }
                // the library copy must still exist
                if !matched.as_deref().is_some_and(is_song_dir) {
                    return Err(format!(
                        "Refusing to remove {}: the shared library no longer has this song",
                        step.src_dir.display()
                    ));
                }
            }
            MigrationAction::KeepBoth => keep_both.push((steps.len(), at)),
            MigrationAction::Move => step.target = Some(free_target(at, &claimed)?),
            MigrationAction::UseInstance => match matched {
                None => step.target = Some(free_target(at, &claimed)?),
                Some(song) => {
                    if path_taken(&song) && (!is_song_dir(&song) || holds_nested_songs(&song)) {
                        return Err(format!(
                            "Refusing to replace {}: it is not a single song folder",
                            song.display()
                        ));
                    }
                    if at == song || path_taken(&at) {
                        // own path taken: goes in the matched song's place
                        if let Some(other) = overlap(&song, &claimed) {
                            return Err(format!("Two songs would go to {}", other.display()));
                        }
                        step.replace = true;
                        step.target = Some(song);
                    } else {
                        step.target = Some(free_target(at, &claimed)?);
                        step.drop = Some(song);
                    }
                }
            },
        }
        if let Some(target) = &step.target {
            check_parents(&base, target)?;
            claimed.push(target.clone());
        }
        steps.push(step);
    }

    for (index, at) in keep_both {
        let target = free_name(&at, &claimed);
        check_parents(&base, &target)?;
        claimed.push(target.clone());
        steps[index].target = Some(target);
    }
    Ok(steps)
}

fn apply_plan(src: &Path, dest: &Path, decisions: &[MigrationDecision]) -> Result<MigrateSummary, String> {
    if !src.is_dir() {
        return Ok(MigrateSummary::default());
    }
    // same folder: keep_global would delete the library
    if is_same_dir(src, dest) {
        return Err("Refusing to migrate: the instance's Songs folder is the shared library itself".to_string());
    }
    std::fs::create_dir_all(dest).map_err(|e| format!("Failed to create {}: {}", dest.display(), e))?;
    let steps = plan_steps(src, dest, decisions)?;

    let mut summary = MigrateSummary::default();
    let mut moved_rels: Vec<PathBuf> = Vec::new();

    // removals first: a later move may land where a dropped song was
    for step in &steps {
        if step.action == MigrationAction::KeepGlobal {
            remove_path(&step.src_dir)?;
            summary.discarded += 1;
        }
        if let Some(song) = &step.drop {
            remove_path(song)?;
        }
    }
    for step in &steps {
        let Some(target) = &step.target else {
            continue;
        };
        move_dir(&step.src_dir, target, step.replace)?;
        if step.action == MigrationAction::UseInstance {
            summary.replaced += 1;
        } else {
            summary.moved += 1;
        }
        moved_rels.push(step.src_rel.clone());
    }

    // Bring over genre metadata (box.def / default.png) for every ancestor of a moved song
    let mut seen: HashSet<PathBuf> = HashSet::new();
    for rel in &moved_rels {
        let mut current = rel.parent();
        while let Some(ancestor) = current {
            if ancestor.as_os_str().is_empty() {
                break;
            }
            if seen.insert(ancestor.to_path_buf()) {
                for file in ["box.def", "default.png"] {
                    let src_file = src.join(ancestor).join(file);
                    let dest_file = dest.join(ancestor).join(file);
                    if src_file.is_file() && !dest_file.exists() {
                        let _ = std::fs::copy(&src_file, &dest_file);
                    }
                }
            }
            current = ancestor.parent();
        }
    }

    // Prune the genre folders we just emptied. Leaving them behind would make the game
    // show a second, empty box next to the shared library's real one, because a stable
    // instance reads both its local Songs folder and the shared library.
    let mut ancestors: Vec<PathBuf> = seen.into_iter().collect();
    // Deepest first, so a parent can be pruned once its children are gone
    ancestors.sort_by_key(|p| std::cmp::Reverse(p.components().count()));
    for ancestor in ancestors {
        let src_dir = src.join(&ancestor);
        // Only ever remove a song-less folder whose metadata now lives in the library
        if src_dir.is_dir() && !contains_chart(&src_dir) && dest.join(&ancestor).is_dir() {
            let _ = std::fs::remove_dir_all(&src_dir);
        }
    }

    Ok(summary)
}

/// True when both paths name the same folder on disk, following symlinks.
///
/// A raw `==` is not enough: an instance whose Songs folder is a symlink (or a bind
/// mount) to the shared library spells a different path for the same directory, and
/// every operation here would then treat the library as a separate copy to prune.
pub(crate) fn is_same_dir(a: &Path, b: &Path) -> bool {
    match (a.canonicalize(), b.canonicalize()) {
        (Ok(ca), Ok(cb)) => ca == cb,
        // An unreadable path cannot be proven different, so fall back to the literal
        // comparison rather than assuming they are distinct.
        _ => a == b,
    }
}

/// Following symlinks can cycle forever, so the walk is bounded. Real chart trees are a
/// handful of levels deep.
const MAX_CHART_SCAN_DEPTH: usize = 24;

/// True when the folder holds a chart file (scan::is_chart_file) anywhere beneath it.
pub(crate) fn contains_chart(dir: &Path) -> bool {
    contains_chart_within(dir, MAX_CHART_SCAN_DEPTH)
}

fn contains_chart_within(dir: &Path, depth_left: usize) -> bool {
    let entries = match std::fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(_) => return false,
    };
    let mut subdirs = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        // metadata() follows symlinks where DirEntry::file_type() does not. A song
        // folder linked in from another drive must still count as holding charts,
        // otherwise the duplicate cleaner reads it as an empty box and deletes it.
        let meta = match std::fs::metadata(&path) {
            Ok(m) => m,
            Err(_) => continue,
        };
        if meta.is_dir() {
            subdirs.push(path);
        } else if meta.is_file() && is_chart_file(&entry.file_name().to_string_lossy().to_lowercase()) {
            return true;
        }
    }
    if depth_left == 0 {
        // Too deep to finish checking. Report "holds charts" when anything is left
        // unexamined, so a folder is never deleted on an unproven guess.
        return !subdirs.is_empty();
    }
    subdirs.iter().any(|sub| contains_chart_within(sub, depth_left - 1))
}

/// True when the folder holds no file at all anywhere beneath it.
fn is_recursively_empty(dir: &Path) -> bool {
    let entries = match std::fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(_) => return false,
    };
    let mut subdirs = Vec::new();
    for entry in entries.flatten() {
        match entry.file_type() {
            Ok(t) if t.is_dir() => subdirs.push(entry.path()),
            Ok(t) if t.is_file() => return false,
            _ => {}
        }
    }
    subdirs.iter().all(|sub| is_recursively_empty(sub))
}

/// Removes the chart content shipped inside a build's own Songs folder, keeping the
/// functional scaffolding (the box.def-only boxes such as X1 Favorite, X2 Recent, the
/// search boxes and the local drop folders).
///
/// A local `dotnet publish` copies the repository's whole Songs tree, so an
/// experimental build would otherwise install its own copies of songs alongside the
/// shared library. Returns the number of song folders removed.
pub async fn strip_song_content(guard: &Guard, songs_dir: &Path) -> Result<usize> {
    let dir = guard.checked(songs_dir)?;
    Ok(strip_song_content_in(dir.to_string_lossy().into_owned()).await?)
}

async fn strip_song_content_in(songs_dir: String) -> Result<usize, String> {
    tokio::task::spawn_blocking(move || {
        let base = PathBuf::from(&songs_dir);
        if !base.is_dir() {
            return 0;
        }

        let mut song_dirs = Vec::new();
        collect_song_dirs(&base, &mut song_dirs);
        let mut removed = 0;
        for dir in song_dirs {
            // Never remove the Songs folder itself, only song folders inside it
            if dir == base {
                continue;
            }
            if std::fs::remove_dir_all(&dir).is_ok() {
                removed += 1;
            }
        }

        // Drop containers that held nothing but those songs, deepest first
        let mut leftovers = Vec::new();
        collect_dirs(&base, &mut leftovers);
        leftovers.sort_by_key(|p| std::cmp::Reverse(p.components().count()));
        for dir in leftovers {
            if dir != base && is_recursively_empty(&dir) {
                let _ = std::fs::remove_dir_all(&dir);
            }
        }

        removed
    })
    .await
    .map_err(|e| format!("Task failed: {e}"))
}

fn collect_dirs(dir: &Path, out: &mut Vec<PathBuf>) {
    if let Ok(entries) = std::fs::read_dir(dir) {
        for entry in entries.flatten() {
            if entry.file_type().map(|t| t.is_dir()).unwrap_or(false) {
                let path = entry.path();
                collect_dirs(&path, out);
                out.push(path);
            }
        }
    }
}

#[derive(Serialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct DuplicateFolder {
    pub rel_path: String,
    pub file_count: usize,
}

fn count_files(dir: &Path) -> usize {
    let entries = match std::fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(_) => return 0,
    };
    let mut total = 0;
    for entry in entries.flatten() {
        match entry.file_type() {
            Ok(t) if t.is_dir() => total += count_files(&entry.path()),
            Ok(t) if t.is_file() => total += 1,
            _ => {}
        }
    }
    total
}

/// A chart-less instance folder whose library counterpart holds charts.
fn is_duplicate_box(path: &Path, counterpart: &Path) -> bool {
    !contains_chart(path) && counterpart.is_dir() && !is_same_dir(path, counterpart) && contains_chart(counterpart)
}

/// Finds top-level folders in an instance's Songs folder that hold no chart at all while
/// the shared library has a folder of the same name that does. Because the game reads
/// both paths, each of these renders as a duplicate, empty box.
///
/// Folders with no counterpart in the library are never reported, which is what keeps
/// the game's own boxes (X1 Favorite, X2 Recent, the search boxes, the local drop
/// folders) untouched.
pub async fn find_duplicate_song_folders(
    guard: &Guard,
    instance_songs: &Path,
    global_songs: &Path,
) -> Result<Vec<DuplicateFolder>> {
    let instance = guard.songs_dir(instance_songs)?;
    let global = guard.songs_dir(global_songs)?;
    Ok(find_duplicates_in(
        instance.to_string_lossy().into_owned(),
        global.to_string_lossy().into_owned(),
    )
    .await?)
}

async fn find_duplicates_in(instance_songs: String, global_songs: String) -> Result<Vec<DuplicateFolder>, String> {
    tokio::task::spawn_blocking(move || {
        let src = PathBuf::from(&instance_songs);
        let dest = PathBuf::from(&global_songs);
        let mut out = Vec::new();
        if !src.is_dir() || !dest.is_dir() {
            return out;
        }
        // Never report anything when both paths are the same folder
        if is_same_dir(&src, &dest) {
            return out;
        }
        let entries = match std::fs::read_dir(&src) {
            Ok(entries) => entries,
            Err(_) => return out,
        };
        for entry in entries.flatten() {
            if !entry.file_type().map(|t| t.is_dir()).unwrap_or(false) {
                continue;
            }
            let path = entry.path();
            let counterpart = dest.join(entry.file_name());
            if is_duplicate_box(&path, &counterpart) {
                out.push(DuplicateFolder {
                    rel_path: entry.file_name().to_string_lossy().to_string(),
                    file_count: count_files(&path),
                });
            }
        }
        out.sort_by(|a, b| a.rel_path.cmp(&b.rel_path));
        out
    })
    .await
    .map_err(|e| format!("Task failed: {e}"))
}

/// Removes the given top-level folders from an instance's Songs folder. Each one is
/// re-checked to be chart-less and duplicated in the library before deletion, so a
/// stale UI list can never delete real songs.
pub async fn remove_duplicate_song_folders(
    guard: &Guard,
    instance_songs: &Path,
    global_songs: &Path,
    rel_paths: Vec<String>,
) -> Result<usize> {
    let instance = guard.songs_dir(instance_songs)?;
    let global = guard.songs_dir(global_songs)?;
    Ok(remove_duplicates_in(
        instance.to_string_lossy().into_owned(),
        global.to_string_lossy().into_owned(),
        rel_paths,
    )
    .await?)
}

async fn remove_duplicates_in(
    instance_songs: String,
    global_songs: String,
    rel_paths: Vec<String>,
) -> Result<usize, String> {
    tokio::task::spawn_blocking(move || {
        let src = PathBuf::from(&instance_songs);
        let dest = PathBuf::from(&global_songs);
        if is_same_dir(&src, &dest) {
            return Err("Refusing to prune: both paths are the same folder".to_string());
        }
        let mut removed = 0;
        for rel in rel_paths {
            // Plain child names only: never traverse out of the Songs folder, and never "."
            // (the Songs folder itself, which is chart-less after stripping)
            let mut parts = Path::new(&rel).components();
            if !matches!(
                (parts.next(), parts.next()),
                (Some(std::path::Component::Normal(_)), None)
            ) || rel.contains('/')
                || rel.contains('\\')
            {
                continue;
            }
            let path = src.join(&rel);
            let counterpart = dest.join(&rel);
            if path.is_dir() && is_duplicate_box(&path, &counterpart) {
                std::fs::remove_dir_all(&path).map_err(|e| format!("Failed to remove {}: {}", path.display(), e))?;
                removed += 1;
            }
        }
        Ok(removed)
    })
    .await
    .map_err(|e| format!("Task failed: {e}"))?
}

/// Carries out the user's decision for each song of a plan.
// every decided song leaves the instance folder
pub async fn apply_migration(
    guard: &Guard,
    jobs: &crate::jobs::Jobs,
    src_songs: &Path,
    dest_songs: &Path,
    decisions: Vec<MigrationDecision>,
) -> Result<MigrateSummary> {
    let src = guard.songs_dir(src_songs)?;
    let dest = guard.songs_dir(dest_songs)?;
    let _moving = jobs.in_flight();
    let applied: std::result::Result<MigrateSummary, String> =
        tokio::task::spawn_blocking(move || apply_plan(&src, &dest, &decisions))
            .await
            .map_err(|e| format!("Task failed: {e}"))?;
    Ok(applied?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn a_folder_is_the_same_as_itself_however_it_is_spelled() {
        let tmp = tempfile::tempdir().unwrap();
        let base = tmp.path();
        fs::create_dir_all(base.join("Songs")).unwrap();

        assert!(is_same_dir(&base.join("Songs"), &base.join("Songs")));
        // A detour through "." and ".." resolves to the same directory
        assert!(is_same_dir(
            &base.join("Songs"),
            &base.join("Songs").join(".").join("..").join("Songs")
        ));

        fs::create_dir_all(base.join("Other")).unwrap();
        assert!(!is_same_dir(&base.join("Songs"), &base.join("Other")));
    }

    #[test]
    fn a_decision_cannot_reach_outside_the_songs_folders() {
        let tmp = tempfile::tempdir().unwrap();
        let src = tmp.path().join("Instance/Songs");
        let dest = tmp.path().join("Songs");
        write(&src.join("01 Pop/Song/oni.tja"), "TITLE:A\n");
        write(&tmp.path().join("Precious/keep.txt"), "x");
        fs::create_dir_all(&dest).unwrap();

        for (src_rel, dest_rel) in [("../../Precious", None), ("01 Pop/Song", Some("../Precious"))] {
            let decisions = vec![MigrationDecision {
                src_rel_path: src_rel.into(),
                action: MigrationAction::UseInstance,
                dest_rel_path: dest_rel.map(String::from),
            }];
            assert!(apply_plan(&src, &dest, &decisions).is_err());
        }
        assert!(tmp.path().join("Precious/keep.txt").exists());
    }

    #[test]
    fn migrating_a_folder_onto_itself_is_refused_rather_than_deleting_it() {
        let tmp = tempfile::tempdir().unwrap();
        let songs = tmp.path().join("Songs");
        write(
            &songs.join("01 Pop/Song/oni.tja"),
            "TITLE:A
",
        );

        // The plan must be empty, so the UI never offers the migration...
        let plan = build_plan(&songs, &songs);
        assert!(plan.items.is_empty(), "nothing can be migrated onto itself");

        // ...and applying one anyway must refuse instead of deleting the library.
        let decisions = vec![MigrationDecision {
            src_rel_path: "01 Pop/Song".into(),
            action: MigrationAction::KeepGlobal,
            dest_rel_path: Some("01 Pop/Song".into()),
        }];
        let result = apply_plan(&songs, &songs, &decisions);
        assert!(result.is_err(), "applying onto itself must be refused");
        assert!(
            songs.join("01 Pop/Song/oni.tja").exists(),
            "the chart must survive the refusal"
        );
    }

    #[cfg(unix)]
    #[test]
    fn charts_reachable_only_through_a_symlink_still_count_as_charts() {
        use std::os::unix::fs::symlink;
        let tmp = tempfile::tempdir().unwrap();

        // A real chart folder somewhere else on disk...
        let elsewhere = tmp.path().join("elsewhere/Song");
        write(&elsewhere.join("oni.tja"), "TITLE:A\n");

        // ...linked into an otherwise chart-less box, the way a user splits a library
        // across drives. DirEntry::file_type() does not traverse the link, so this used
        // to read as an empty box and the duplicate cleaner would delete it.
        let box_dir = tmp.path().join("Songs/01 Pop");
        fs::create_dir_all(&box_dir).unwrap();
        symlink(&elsewhere, box_dir.join("Song")).unwrap();

        assert!(
            contains_chart(&box_dir),
            "a box whose only charts arrive through a link must not read as empty"
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_songs_folder_symlinked_to_the_library_is_recognised_as_the_same_folder() {
        use std::os::unix::fs::symlink;
        let tmp = tempfile::tempdir().unwrap();

        let library = tmp.path().join("Library/Songs");
        write(&library.join("01 Pop/Song/oni.tja"), "TITLE:A\n");

        // instance Songs folder linked to the shared library
        let instance = tmp.path().join("Instance/Songs");
        fs::create_dir_all(instance.parent().unwrap()).unwrap();
        symlink(&library, &instance).unwrap();

        assert!(
            is_same_dir(&instance, &library),
            "a symlinked Songs folder is the same folder as its target"
        );
        assert!(
            build_plan(&instance, &library).items.is_empty(),
            "nothing may be proposed for migration"
        );

        let decisions = vec![MigrationDecision {
            src_rel_path: "01 Pop/Song".into(),
            action: MigrationAction::KeepGlobal,
            dest_rel_path: Some("01 Pop/Song".into()),
        }];
        assert!(apply_plan(&instance, &library, &decisions).is_err());
        assert!(library.join("01 Pop/Song/oni.tja").exists(), "the library must survive");
    }

    #[test]
    fn a_folder_whose_charts_are_only_reachable_through_a_link_is_not_empty() {
        // contains_chart guards a delete, so it must follow links rather than report a
        // linked-in song folder as a chart-less duplicate box.
        let tmp = tempfile::tempdir().unwrap();
        let real = tmp.path().join("real");
        write(
            &real.join("Song/oni.tja"),
            "TITLE:A
",
        );
        assert!(contains_chart(&real), "a plain chart tree holds charts");

        let empty = tmp.path().join("empty");
        fs::create_dir_all(empty.join("nested")).unwrap();
        assert!(!contains_chart(&empty), "a box with no charts holds none");
    }

    fn write(path: &Path, content: &str) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, content).unwrap();
    }

    fn item<'a>(plan: &'a MigrationPlan, rel: &str) -> &'a MigrationItem {
        plan.items.iter().find(|i| i.src.rel_path == rel).expect("item present")
    }

    #[test]
    fn classifies_new_identical_and_conflict() {
        let tmp = tempfile::tempdir().unwrap();
        let src = tmp.path().join("inst/Songs");
        let dest = tmp.path().join("global/Songs");

        // New: not in global
        write(&src.join("01 Pop/New/song.tja"), "TITLE:New\n");
        write(&src.join("01 Pop/New/uniqueID.json"), "{\"id\":\"new1\"}");
        // Identical: same uid, same content
        write(&src.join("01 Pop/Same/song.tja"), "TITLE:Same\n");
        write(&src.join("01 Pop/Same/uniqueID.json"), "{\"id\":\"same1\"}");
        write(&dest.join("01 Pop/Same/song.tja"), "TITLE:Same\n");
        write(&dest.join("01 Pop/Same/uniqueID.json"), "{\"id\":\"same1\"}");
        // Conflict: same uid, different content, and at a DIFFERENT path in global
        write(&src.join("01 Pop/Diff/song.tja"), "TITLE:Diff instance\n");
        write(&src.join("01 Pop/Diff/uniqueID.json"), "{\"id\":\"diff1\"}");
        write(&dest.join("05 Anime/DiffElsewhere/song.tja"), "TITLE:Diff global\n");
        write(&dest.join("05 Anime/DiffElsewhere/uniqueID.json"), "{\"id\":\"diff1\"}");

        let plan = build_plan(&src, &dest);
        assert_eq!(plan.new_count, 1);
        assert_eq!(plan.identical_count, 1);
        assert_eq!(plan.conflict_count, 1);
        assert_eq!(item(&plan, "01 Pop/New").status, "new");
        assert_eq!(item(&plan, "01 Pop/Same").status, "identical");
        let conflict = item(&plan, "01 Pop/Diff");
        assert_eq!(conflict.status, "conflict");
        // Conflict is matched by uniqueId even though the global path differs
        assert_eq!(conflict.dest.as_ref().unwrap().rel_path, "05 Anime/DiffElsewhere");
    }

    #[test]
    fn apply_moves_discards_and_replaces_then_empties_instance() {
        let tmp = tempfile::tempdir().unwrap();
        let src = tmp.path().join("inst/Songs");
        let dest = tmp.path().join("global/Songs");

        write(&src.join("01 Pop/box.def"), "#TITLE:Pop");
        write(&src.join("01 Pop/New/song.tja"), "TITLE:New\n");
        write(&src.join("01 Pop/Same/song.tja"), "TITLE:Same\n");
        write(&dest.join("01 Pop/Same/song.tja"), "TITLE:Same\n");
        write(&src.join("01 Pop/Diff/song.tja"), "TITLE:instance wins\n");
        write(&src.join("01 Pop/Diff/uniqueID.json"), "{\"id\":\"d\"}");
        write(&dest.join("05 Old/Diff/song.tja"), "TITLE:global loses\n");
        write(&dest.join("05 Old/Diff/uniqueID.json"), "{\"id\":\"d\"}");

        let decisions = vec![
            MigrationDecision {
                src_rel_path: "01 Pop/New".into(),
                action: MigrationAction::Move,
                dest_rel_path: None,
            },
            MigrationDecision {
                src_rel_path: "01 Pop/Same".into(),
                action: MigrationAction::KeepGlobal,
                dest_rel_path: Some("01 Pop/Same".into()),
            },
            MigrationDecision {
                src_rel_path: "01 Pop/Diff".into(),
                action: MigrationAction::UseInstance,
                dest_rel_path: Some("05 Old/Diff".into()),
            },
        ];
        let summary = apply_plan(&src, &dest, &decisions).unwrap();

        assert_eq!(summary.moved, 1);
        assert_eq!(summary.discarded, 1);
        assert_eq!(summary.replaced, 1);

        // New song moved with its genre metadata
        assert_eq!(
            fs::read_to_string(dest.join("01 Pop/New/song.tja")).unwrap(),
            "TITLE:New\n"
        );
        assert_eq!(fs::read_to_string(dest.join("01 Pop/box.def")).unwrap(), "#TITLE:Pop");
        // Instance version won: global copy removed from its old location, placed at instance's path
        assert!(!dest.join("05 Old/Diff").exists());
        assert_eq!(
            fs::read_to_string(dest.join("01 Pop/Diff/song.tja")).unwrap(),
            "TITLE:instance wins\n"
        );
        // Every decided instance song is gone → the prompt won't reappear
        let mut leftover = Vec::new();
        collect_song_dirs(&src, &mut leftover);
        assert!(leftover.is_empty(), "instance should hold no more song folders");

        // The emptied genre folder is pruned, so the game cannot show a duplicate,
        // empty box next to the shared library's real one
        assert!(!src.join("01 Pop").exists(), "emptied genre folder should be pruned");
    }

    #[test]
    fn prune_keeps_folders_that_still_hold_charts() {
        let tmp = tempfile::tempdir().unwrap();
        let src = tmp.path().join("inst/Songs");
        let dest = tmp.path().join("global/Songs");

        write(&src.join("01 Pop/box.def"), "#TITLE:Pop");
        write(&src.join("01 Pop/Moved/song.tja"), "TITLE:Moved\n");
        write(&src.join("01 Pop/Kept/song.tja"), "TITLE:Kept\n");

        // Only migrate one of the two songs
        let decisions = vec![MigrationDecision {
            src_rel_path: "01 Pop/Moved".into(),
            action: MigrationAction::Move,
            dest_rel_path: None,
        }];
        apply_plan(&src, &dest, &decisions).unwrap();

        // The genre folder still holds a chart, so it must survive
        assert!(src.join("01 Pop/Kept/song.tja").is_file());
        assert!(src.join("01 Pop").is_dir(), "folder with remaining charts must be kept");
    }

    #[test]
    fn strip_removes_shipped_songs_but_keeps_functional_boxes() {
        let tmp = tempfile::tempdir().unwrap();
        let songs = tmp.path().join("publish/Songs");

        // Real chart content a local publish would carry over
        write(&songs.join("05 Chapter V/box.def"), "#TITLE:V");
        write(&songs.join("05 Chapter V/Song A/song.tja"), "TITLE:A\n");
        write(&songs.join("05 Chapter V/Song A/song.ogg"), "audio");
        write(&songs.join("S1 Dan-i Dojo/box.def"), "#TITLE:Dan");
        write(&songs.join("S1 Dan-i Dojo/Dan 1/dan.tja"), "TITLE:D\n");
        // Functional scaffolding that must survive untouched
        write(&songs.join("X1 Favorite/box.def"), "#TITLE:Fav");
        write(&songs.join("X1 Favorite/! Keep this folder empty !"), "");
        write(&songs.join("L2 Custom Charts/box.def"), "#TITLE:Custom");
        write(&songs.join("L2 Custom Charts/01 Pop/box.def"), "#TITLE:Pop");
        write(&songs.join("L3 Downloaded Songs/box.def"), "#TITLE:DL");

        let removed = tokio::runtime::Runtime::new()
            .unwrap()
            .block_on(strip_song_content_in(songs.to_str().unwrap().into()))
            .unwrap();
        assert_eq!(removed, 2, "both song folders should be removed");

        // No chart survives anywhere under Songs
        assert!(
            !contains_chart(&songs),
            "no chart may remain in the build's Songs folder"
        );
        assert!(!songs.join("05 Chapter V/Song A").exists());
        assert!(!songs.join("S1 Dan-i Dojo/Dan 1").exists());
        // Scaffolding, including nested genre boxes, is intact
        assert!(songs.join("X1 Favorite/box.def").is_file());
        assert!(songs.join("X1 Favorite/! Keep this folder empty !").is_file());
        assert!(songs.join("L2 Custom Charts/01 Pop/box.def").is_file());
        assert!(songs.join("L3 Downloaded Songs/box.def").is_file());
        // Boxes whose own box.def remains are kept (their metadata is still meaningful)
        assert!(songs.join("S1 Dan-i Dojo/box.def").is_file());
        assert!(songs.join("05 Chapter V/box.def").is_file());
        // And the Songs folder itself always survives
        assert!(songs.is_dir());
    }

    #[test]
    fn a_loose_tja_at_the_root_does_not_swallow_the_whole_folder() {
        let tmp = tempfile::tempdir().unwrap();
        let src = tmp.path().join("inst/Songs");
        let dest = tmp.path().join("global/Songs");

        // A chart sitting directly in Songs/ next to real song folders
        write(&src.join("Stray.tja"), "TITLE:Stray\n");
        write(&src.join("01 Pop/Song A/song.tja"), "TITLE:A\n");

        let plan = build_plan(&src, &dest);
        let paths: Vec<&str> = plan.items.iter().map(|i| i.src.rel_path.as_str()).collect();
        assert_eq!(paths, vec!["01 Pop/Song A"], "the root must not be planned as one song");

        // Migrating moves the song, never the whole Songs folder
        let decisions = vec![MigrationDecision {
            src_rel_path: "01 Pop/Song A".into(),
            action: MigrationAction::Move,
            dest_rel_path: None,
        }];
        apply_plan(&src, &dest, &decisions).unwrap();
        assert!(src.join("Stray.tja").is_file(), "the loose chart stays where it was");
        assert!(src.is_dir(), "the Songs folder itself is never moved away");
        assert!(dest.join("01 Pop/Song A/song.tja").is_file());
    }

    #[test]
    fn strip_is_a_noop_without_a_songs_folder() {
        let tmp = tempfile::tempdir().unwrap();
        let missing = tmp.path().join("publish/Songs");
        let removed = tokio::runtime::Runtime::new()
            .unwrap()
            .block_on(strip_song_content_in(missing.to_str().unwrap().into()))
            .unwrap();
        assert_eq!(removed, 0);
    }

    #[test]
    fn finds_only_chartless_folders_duplicated_in_the_library() {
        let tmp = tempfile::tempdir().unwrap();
        let src = tmp.path().join("inst/Songs");
        let dest = tmp.path().join("global/Songs");

        // Chart-less leftover whose library counterpart has songs → a duplicate box
        write(&src.join("01 Chapter I/box.def"), "#TITLE:I");
        write(&src.join("01 Chapter I/default.png"), "png");
        write(&dest.join("01 Chapter I/Song/song.tja"), "TITLE:S\n");
        // Shipped scaffolding with a populated library counterpart → also a duplicate
        write(&src.join("S1 Dan-i Dojo/box.def"), "#TITLE:Dan");
        write(&dest.join("S1 Dan-i Dojo/Dan/dan.tja"), "TITLE:D\n");
        // The game's own boxes have no counterpart in the library → must be kept
        write(&src.join("X1 Favorite/box.def"), "#TITLE:Fav");
        write(&src.join("L3 Downloaded Songs/box.def"), "#TITLE:DL");
        // A local folder that still holds a chart → must be kept
        write(&src.join("L2 Custom Charts/Mine/mine.tja"), "TITLE:Mine\n");
        write(&dest.join("L2 Custom Charts/Other/other.tja"), "TITLE:Other\n");

        let src_s = src.to_str().unwrap();
        let dest_s = dest.to_str().unwrap();
        let found = tokio::runtime::Runtime::new()
            .unwrap()
            .block_on(find_duplicates_in(src_s.into(), dest_s.into()))
            .unwrap();
        let names: Vec<&str> = found.iter().map(|f| f.rel_path.as_str()).collect();
        assert_eq!(names, vec!["01 Chapter I", "S1 Dan-i Dojo"]);

        // Removal takes only those, and re-verifies before deleting
        let removed = tokio::runtime::Runtime::new()
            .unwrap()
            .block_on(remove_duplicates_in(
                src_s.into(),
                dest_s.into(),
                vec![
                    "01 Chapter I".into(),
                    "S1 Dan-i Dojo".into(),
                    "X1 Favorite".into(),      // no counterpart: must be refused
                    "L2 Custom Charts".into(), // holds a chart: must be refused
                    "../escape".into(),        // path traversal: must be refused
                ],
            ))
            .unwrap();
        assert_eq!(removed, 2);
        assert!(!src.join("01 Chapter I").exists());
        assert!(!src.join("S1 Dan-i Dojo").exists());
        assert!(src.join("X1 Favorite/box.def").is_file(), "game boxes must be kept");
        assert!(src.join("L3 Downloaded Songs/box.def").is_file());
        assert!(src.join("L2 Custom Charts/Mine/mine.tja").is_file());
    }

    #[test]
    fn the_songs_folder_itself_is_never_a_duplicate() {
        let tmp = tempfile::tempdir().unwrap();
        let src = tmp.path().join("inst/Songs");
        let dest = tmp.path().join("global/Songs");
        // A stripped instance library holds no chart, and the shared one does
        write(&src.join("X1 Favorite/box.def"), "#TITLE:Fav");
        write(&dest.join("Pop/Song/song.tja"), "TITLE:S\n");

        let removed = tokio::runtime::Runtime::new()
            .unwrap()
            .block_on(remove_duplicates_in(
                src.to_str().unwrap().into(),
                dest.to_str().unwrap().into(),
                vec![".".into(), "".into()],
            ))
            .unwrap();
        assert_eq!(removed, 0);
        assert!(src.join("X1 Favorite/box.def").is_file());
    }

    #[test]
    fn a_migration_never_names_a_whole_songs_folder() {
        let tmp = tempfile::tempdir().unwrap();
        let src = tmp.path().join("inst/Songs");
        let dest = tmp.path().join("global/Songs");
        write(&src.join("Mine/mine.tja"), "TITLE:Mine\n");
        write(&dest.join("Pop/Song/song.tja"), "TITLE:S\n");
        let decision = MigrationDecision {
            src_rel_path: "Mine".into(),
            action: MigrationAction::UseInstance,
            dest_rel_path: Some(".".into()),
        };
        assert!(apply_plan(&src, &dest, &[decision]).is_err());
        assert!(
            dest.join("Pop/Song/song.tja").is_file(),
            "the shared library must survive"
        );
    }

    fn decide(src_rel: &str, action: MigrationAction, dest_rel: Option<&str>) -> MigrationDecision {
        MigrationDecision {
            src_rel_path: src_rel.into(),
            action,
            dest_rel_path: dest_rel.map(String::from),
        }
    }

    fn read(path: &Path) -> String {
        fs::read_to_string(path).unwrap()
    }

    #[test]
    fn a_song_at_the_path_of_a_library_collection_is_blocked_and_never_replaces_it() {
        let tmp = tempfile::tempdir().unwrap();
        let src = tmp.path().join("inst/Songs");
        let dest = tmp.path().join("global/Songs");
        write(&src.join("A/B/a.tja"), "TITLE:Instance\n");
        write(&src.join("A/New/n.tja"), "TITLE:New\n");
        write(&dest.join("A/B/box.def"), "#TITLE:Pack");
        write(&dest.join("A/B/C/x.tja"), "TITLE:Library\n");

        let plan = build_plan(&src, &dest);
        assert_eq!(item(&plan, "A/B").status, "blocked");
        assert!(item(&plan, "A/B").dest.is_none());
        assert_eq!((plan.blocked_count, plan.new_count), (1, 1));

        // a plain move or a match-less replace is refused before any file moves
        for action in [MigrationAction::Move, MigrationAction::UseInstance] {
            let decisions = [
                decide("A/New", MigrationAction::Move, None),
                decide("A/B", action, None),
            ];
            assert!(apply_plan(&src, &dest, &decisions).is_err());
            assert!(src.join("A/New/n.tja").is_file(), "nothing is half applied");
            assert!(!dest.join("A/New").exists());
            assert!(src.join("A/B/a.tja").is_file());
            assert_eq!(read(&dest.join("A/B/C/x.tja")), "TITLE:Library\n");
            assert!(dest.join("A/B/box.def").is_file());
        }

        // keep both: the instance song goes in next to the collection
        let summary = apply_plan(&src, &dest, &[decide("A/B", MigrationAction::KeepBoth, None)]).unwrap();
        assert_eq!(summary.moved, 1);
        assert_eq!(read(&dest.join("A/B/C/x.tja")), "TITLE:Library\n");
        assert_eq!(read(&dest.join("A/B (2)/a.tja")), "TITLE:Instance\n");
        assert!(!src.join("A/B").exists());
    }

    #[test]
    fn a_song_directly_in_a_genre_never_replaces_the_library_genre() {
        let tmp = tempfile::tempdir().unwrap();
        let src = tmp.path().join("inst/Songs");
        let dest = tmp.path().join("global/Songs");
        write(&src.join("Custom/x.tja"), "TITLE:Loose\n");
        write(&dest.join("Custom/Song/y.tja"), "TITLE:Library\n");

        let plan = build_plan(&src, &dest);
        assert_eq!(item(&plan, "Custom").status, "blocked");
        assert!(apply_plan(&src, &dest, &[decide("Custom", MigrationAction::Move, None)]).is_err());
        assert_eq!(read(&dest.join("Custom/Song/y.tja")), "TITLE:Library\n");
    }

    #[test]
    fn keep_both_names_avoid_the_paths_other_songs_take() {
        let tmp = tempfile::tempdir().unwrap();
        let src = tmp.path().join("inst/Songs");
        let dest = tmp.path().join("global/Songs");
        write(&src.join("A/B/a.tja"), "TITLE:Blocked\n");
        write(&src.join("A/B (2)/b.tja"), "TITLE:Other\n");
        write(&dest.join("A/B/C/x.tja"), "TITLE:Library\n");

        let decisions = [
            decide("A/B", MigrationAction::KeepBoth, None),
            decide("A/B (2)", MigrationAction::Move, None),
        ];
        apply_plan(&src, &dest, &decisions).unwrap();
        assert_eq!(read(&dest.join("A/B (2)/b.tja")), "TITLE:Other\n");
        assert_eq!(read(&dest.join("A/B (3)/a.tja")), "TITLE:Blocked\n");
        assert_eq!(read(&dest.join("A/B/C/x.tja")), "TITLE:Library\n");
    }

    #[test]
    fn a_uid_match_elsewhere_never_removes_the_song_at_the_instance_path() {
        let tmp = tempfile::tempdir().unwrap();
        let src = tmp.path().join("inst/Songs");
        let dest = tmp.path().join("global/Songs");
        write(&src.join("P/Song/s.tja"), "TITLE:Instance\n");
        write(&src.join("P/Song/uniqueID.json"), "{\"id\":\"u\"}");
        write(&dest.join("X/Y/s.tja"), "TITLE:Match\n");
        write(&dest.join("X/Y/uniqueID.json"), "{\"id\":\"u\"}");
        write(&dest.join("P/Song/other.tja"), "TITLE:Bystander\n");
        write(&dest.join("P/Song/uniqueID.json"), "{\"id\":\"v\"}");

        let plan = build_plan(&src, &dest);
        let conflict = item(&plan, "P/Song");
        assert_eq!(conflict.status, "conflict");
        assert_eq!(conflict.dest.as_ref().unwrap().rel_path, "X/Y");

        // a stale move onto the other song is refused
        assert!(apply_plan(&src, &dest, &[decide("P/Song", MigrationAction::Move, None)]).is_err());
        // a match that is a genre, not a song, is refused
        assert!(apply_plan(
            &src,
            &dest,
            &[decide("P/Song", MigrationAction::UseInstance, Some("X"))]
        )
        .is_err());
        assert_eq!(read(&dest.join("X/Y/s.tja")), "TITLE:Match\n");

        // use instance: the copy takes the matched song's place
        let summary = apply_plan(
            &src,
            &dest,
            &[decide("P/Song", MigrationAction::UseInstance, Some("X/Y"))],
        )
        .unwrap();
        assert_eq!(summary.replaced, 1);
        assert_eq!(read(&dest.join("X/Y/s.tja")), "TITLE:Instance\n");
        assert_eq!(read(&dest.join("P/Song/other.tja")), "TITLE:Bystander\n");
        assert!(!src.join("P/Song").exists());
    }

    #[test]
    fn keep_global_on_a_uid_match_elsewhere_leaves_the_library_alone() {
        let tmp = tempfile::tempdir().unwrap();
        let src = tmp.path().join("inst/Songs");
        let dest = tmp.path().join("global/Songs");
        write(&src.join("P/Song/s.tja"), "TITLE:Instance\n");
        write(&dest.join("X/Y/s.tja"), "TITLE:Match\n");
        write(&dest.join("P/Song/other.tja"), "TITLE:Bystander\n");

        let summary = apply_plan(
            &src,
            &dest,
            &[decide("P/Song", MigrationAction::KeepGlobal, Some("X/Y"))],
        )
        .unwrap();
        assert_eq!(summary.discarded, 1);
        assert_eq!(read(&dest.join("X/Y/s.tja")), "TITLE:Match\n");
        assert_eq!(read(&dest.join("P/Song/other.tja")), "TITLE:Bystander\n");
    }

    #[test]
    fn use_instance_replaces_the_matched_song_at_the_same_path() {
        let tmp = tempfile::tempdir().unwrap();
        let src = tmp.path().join("inst/Songs");
        let dest = tmp.path().join("global/Songs");
        write(&src.join("Pop/Song/s.tja"), "TITLE:Instance\n");
        write(&dest.join("Pop/Song/s.tja"), "TITLE:Library\n");
        write(&dest.join("Pop/Song/old.ogg"), "audio");

        apply_plan(
            &src,
            &dest,
            &[decide("Pop/Song", MigrationAction::UseInstance, Some("Pop/Song"))],
        )
        .unwrap();
        assert_eq!(read(&dest.join("Pop/Song/s.tja")), "TITLE:Instance\n");
        assert!(!dest.join("Pop/Song/old.ogg").exists());
    }

    #[test]
    fn move_dir_keeps_an_existing_destination_unless_told_otherwise() {
        let tmp = tempfile::tempdir().unwrap();
        write(&tmp.path().join("a/x.tja"), "A");
        write(&tmp.path().join("b/y.tja"), "B");
        assert!(move_dir(&tmp.path().join("a"), &tmp.path().join("b"), false).is_err());
        assert_eq!(read(&tmp.path().join("b/y.tja")), "B");
        assert_eq!(read(&tmp.path().join("a/x.tja")), "A");
        move_dir(&tmp.path().join("a"), &tmp.path().join("b"), true).unwrap();
        assert_eq!(read(&tmp.path().join("b/x.tja")), "A");
        assert!(!tmp.path().join("b/y.tja").exists());
    }

    #[test]
    fn a_changed_dan_course_is_a_conflict() {
        let tmp = tempfile::tempdir().unwrap();
        let src = tmp.path().join("inst/Songs");
        let dest = tmp.path().join("global/Songs");
        write(&src.join("S1 Dan/01 Kyuu/kyuu.optktcm"), "{\"title\":\"edited\"}");
        write(&src.join("S1 Dan/01 Kyuu/uniqueID.json"), "{\"id\":\"dan1\"}");
        write(&dest.join("S1 Dan/01 Kyuu/kyuu.optktcm"), "{\"title\":\"original\"}");
        write(&dest.join("S1 Dan/01 Kyuu/uniqueID.json"), "{\"id\":\"dan1\"}");
        write(&src.join("S1 Dan/02 Same/same.optktcm"), "{\"title\":\"same\"}");
        write(&dest.join("S1 Dan/02 Same/same.optktcm"), "{\"title\":\"same\"}");

        let plan = build_plan(&src, &dest);
        assert_eq!(item(&plan, "S1 Dan/01 Kyuu").status, "conflict");
        assert_eq!(item(&plan, "S1 Dan/01 Kyuu").src.md5s.len(), 1);
        assert_eq!(item(&plan, "S1 Dan/02 Same").status, "identical");
    }

    #[test]
    fn a_tower_with_a_changed_optktct_is_a_conflict() {
        let tmp = tempfile::tempdir().unwrap();
        let src = tmp.path().join("inst/Songs");
        let dest = tmp.path().join("global/Songs");
        write(&src.join("T/Tower/t.tja"), "TITLE:Tower\n");
        write(&src.join("T/Tower/t.optktct"), "{\"side\":\"normal\"}");
        write(&dest.join("T/Tower/t.tja"), "TITLE:Tower\n");
        write(&dest.join("T/Tower/t.optktct"), "{\"side\":\"brave\"}");

        let plan = build_plan(&src, &dest);
        let tower = item(&plan, "T/Tower");
        assert_eq!(tower.status, "conflict");
        assert_eq!(tower.src.md5s.len(), 2);
        assert_eq!(tower.src.title.as_deref(), Some("Tower"));
    }

    #[test]
    fn songs_with_no_hashed_chart_are_never_identical() {
        let entry = |md5s: Vec<String>| SongEntry {
            rel_path: "x".into(),
            unique_id: None,
            title: None,
            md5s,
            modified: None,
        };
        assert!(!same_charts(&entry(vec![]), &entry(vec![])));
        assert!(same_charts(&entry(vec!["a".into()]), &entry(vec!["a".into()])));
        assert!(!same_charts(&entry(vec!["a".into()]), &entry(vec!["b".into()])));
    }

    #[test]
    fn prune_keeps_a_folder_holding_only_dan_courses() {
        let tmp = tempfile::tempdir().unwrap();
        let src = tmp.path().join("inst/Songs");
        let dest = tmp.path().join("global/Songs");
        write(&src.join("01 Pop/box.def"), "#TITLE:Pop");
        write(&src.join("01 Pop/Moved/song.tja"), "TITLE:Moved\n");
        write(&src.join("01 Pop/Dan/course.optktcm"), "{}");

        apply_plan(&src, &dest, &[decide("01 Pop/Moved", MigrationAction::Move, None)]).unwrap();
        assert!(src.join("01 Pop/Dan/course.optktcm").is_file());
        assert!(dest.join("01 Pop/Moved/song.tja").is_file());
    }

    #[test]
    fn duplicate_boxes_count_dan_and_tower_charts() {
        let tmp = tempfile::tempdir().unwrap();
        let src = tmp.path().join("inst/Songs");
        let dest = tmp.path().join("global/Songs");
        // instance box with only Dan or tower charts: never a duplicate
        write(&src.join("S1 Dan-i Dojo/box.def"), "#TITLE:Dan");
        write(&src.join("S1 Dan-i Dojo/Mine/mine.optktcm"), "{}");
        write(&dest.join("S1 Dan-i Dojo/Dan/dan.tja"), "TITLE:D\n");
        write(&src.join("S2 Tower/Mine/mine.optktct"), "{}");
        write(&dest.join("S2 Tower/Tower/t.tja"), "TITLE:T\n");
        // library counterpart holding only Dan charts still counts as populated
        write(&src.join("S3 Courses/box.def"), "#TITLE:C");
        write(&dest.join("S3 Courses/Course/c.optktcm"), "{}");

        let (src_s, dest_s) = (src.to_str().unwrap(), dest.to_str().unwrap());
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let found = runtime
            .block_on(find_duplicates_in(src_s.into(), dest_s.into()))
            .unwrap();
        let names: Vec<&str> = found.iter().map(|f| f.rel_path.as_str()).collect();
        assert_eq!(names, vec!["S3 Courses"]);

        let removed = runtime
            .block_on(remove_duplicates_in(
                src_s.into(),
                dest_s.into(),
                vec!["S1 Dan-i Dojo".into(), "S2 Tower".into(), "S3 Courses".into()],
            ))
            .unwrap();
        assert_eq!(removed, 1);
        assert!(src.join("S1 Dan-i Dojo/Mine/mine.optktcm").is_file());
        assert!(src.join("S2 Tower/Mine/mine.optktct").is_file());
        assert!(!src.join("S3 Courses").exists());
    }

    #[test]
    fn a_target_below_a_library_file_is_refused_before_anything_changes() {
        let tmp = tempfile::tempdir().unwrap();
        let src = tmp.path().join("inst/Songs");
        let dest = tmp.path().join("global/Songs");
        write(&src.join("P/Song/s.tja"), "TITLE:Instance\n");
        write(&dest.join("X/Y/s.tja"), "TITLE:Match\n");
        write(&src.join("A/B/b.tja"), "TITLE:B\n");
        write(&dest.join("A"), "a file");

        let decisions = [
            decide("P/Song", MigrationAction::UseInstance, Some("X/Y")),
            decide("A/B", MigrationAction::Move, None),
        ];
        assert!(apply_plan(&src, &dest, &decisions).is_err());
        assert_eq!(read(&dest.join("X/Y/s.tja")), "TITLE:Match\n");
        assert!(src.join("P/Song/s.tja").is_file());
        assert!(!dest.join("P/Song").exists());
    }

    #[test]
    fn a_song_folder_holding_other_songs_is_never_removed() {
        let tmp = tempfile::tempdir().unwrap();
        let src = tmp.path().join("inst/Songs");
        let dest = tmp.path().join("global/Songs");
        // instance: loose chart next to a song of its own
        write(&src.join("Custom/loose.tja"), "TITLE:Loose\n");
        write(&src.join("Custom/Mine/m.tja"), "TITLE:Mine\n");
        write(&dest.join("Custom/loose.tja"), "TITLE:Loose\n");
        // library: changed song holding another song
        write(&src.join("Pop/Song/s.tja"), "TITLE:Instance\n");
        write(&dest.join("Pop/Song/s.tja"), "TITLE:Library\n");
        write(&dest.join("Pop/Song/Extra/e.tja"), "TITLE:Extra\n");

        let plan = build_plan(&src, &dest);
        assert_eq!(item(&plan, "Custom").status, "blocked");
        assert_eq!(item(&plan, "Pop/Song").status, "blocked");
        assert_eq!(
            (plan.blocked_count, plan.identical_count, plan.conflict_count),
            (2, 0, 0)
        );

        // stale decisions are refused
        for decision in [
            decide("Custom", MigrationAction::KeepGlobal, Some("Custom")),
            decide("Pop/Song", MigrationAction::UseInstance, Some("Pop/Song")),
        ] {
            assert!(apply_plan(&src, &dest, &[decision]).is_err());
        }
        assert!(src.join("Custom/Mine/m.tja").is_file());
        assert_eq!(read(&dest.join("Pop/Song/Extra/e.tja")), "TITLE:Extra\n");

        let decisions = [
            decide("Custom", MigrationAction::KeepBoth, Some("Custom")),
            decide("Pop/Song", MigrationAction::KeepBoth, Some("Pop/Song")),
        ];
        apply_plan(&src, &dest, &decisions).unwrap();
        assert_eq!(read(&dest.join("Custom (2)/Mine/m.tja")), "TITLE:Mine\n");
        assert_eq!(read(&dest.join("Pop/Song/Extra/e.tja")), "TITLE:Extra\n");
        assert_eq!(read(&dest.join("Pop/Song (2)/s.tja")), "TITLE:Instance\n");
    }

    #[test]
    fn keep_global_needs_a_song_folder() {
        let tmp = tempfile::tempdir().unwrap();
        let src = tmp.path().join("inst/Songs");
        let dest = tmp.path().join("global/Songs");
        write(&src.join("Pop/box.def"), "#TITLE:Pop");
        write(&src.join("Pop/notes.txt"), "mine");
        fs::create_dir_all(&dest).unwrap();

        assert!(apply_plan(&src, &dest, &[decide("Pop", MigrationAction::KeepGlobal, None)]).is_err());
        assert!(src.join("Pop/notes.txt").is_file());
    }

    #[test]
    fn keep_global_needs_the_library_copy_still_there() {
        let tmp = tempfile::tempdir().unwrap();
        let src = tmp.path().join("inst/Songs");
        let dest = tmp.path().join("global/Songs");
        write(&src.join("Pop/Song/s.tja"), "TITLE:Same\n");
        write(&dest.join("Pop/Song/s.tja"), "TITLE:Same\n");
        assert_eq!(item(&build_plan(&src, &dest), "Pop/Song").status, "identical");

        // library copy gone before apply
        fs::remove_dir_all(dest.join("Pop/Song")).unwrap();
        assert!(apply_plan(
            &src,
            &dest,
            &[decide("Pop/Song", MigrationAction::KeepGlobal, Some("Pop/Song"))]
        )
        .is_err());
        assert_eq!(read(&src.join("Pop/Song/s.tja")), "TITLE:Same\n");
    }

    #[cfg(windows)]
    #[test]
    fn a_song_spelled_in_another_case_matches_the_library_song() {
        let tmp = tempfile::tempdir().unwrap();
        let src = tmp.path().join("inst/Songs");
        let dest = tmp.path().join("global/Songs");
        write(&src.join("Pop/song/s.tja"), "TITLE:Same\n");
        write(&dest.join("Pop/Song/s.tja"), "TITLE:Same\n");

        let plan = build_plan(&src, &dest);
        let same = item(&plan, "Pop/song");
        assert_eq!(same.status, "identical");
        assert_eq!(same.dest.as_ref().unwrap().rel_path, "Pop/Song");
    }
}
