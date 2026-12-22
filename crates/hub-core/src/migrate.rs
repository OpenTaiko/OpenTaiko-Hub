// moves an instance's songs into the shared library
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use crate::fsops::{collect_song_dirs, copy_dir_recursive};
use crate::guard::Guard;
use crate::library::{blocking, resolve_entry_inside};
use crate::scan::{decode_text, directive, is_chart_file, parse_unique_id};
use crate::{Error, Result};
use md5::{Digest, Md5};

#[derive(Clone)]
pub struct SongEntry {
    pub rel_path: String,
    pub unique_id: Option<String>,
    pub title: Option<String>,
    /// Hashes of every chart file (.tja, .optktcm, .optktct), sorted.
    pub md5s: Vec<String>,
    /// Last-edited time of the chart (max mtime of its chart files), unix seconds.
    pub modified: Option<i64>,
}

/// How a song of the instance compares with the library.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum MigrationStatus {
    /// Nothing comparable in the library.
    New,
    /// Same song, same chart hashes.
    Identical,
    /// Same uniqueId or path, other content.
    Conflict,
    /// Its path is taken, or either side holds other songs.
    Blocked,
}

#[derive(Clone)]
pub struct MigrationItem {
    pub status: MigrationStatus,
    pub src: SongEntry,
    pub dest: Option<SongEntry>,
}

#[derive(Clone, Default)]
pub struct MigrationPlan {
    pub items: Vec<MigrationItem>,
    pub new_count: usize,
    pub identical_count: usize,
    /// Songs that go in under a free name: path taken, or other songs inside.
    pub blocked_count: usize,
}

/// What happens to one song of the instance.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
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

#[derive(Clone)]
pub struct MigrationDecision {
    pub src_rel_path: String,
    pub action: MigrationAction,
    pub dest_rel_path: Option<String>,
}

#[derive(Clone, Default)]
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
            md5s.push(hex::encode(Md5::digest(&bytes)));
            if Some(chart) == first_tja {
                let head = &bytes[..bytes.len().min(64 * 1024)];
                title = directive(&decode_text(head), "TITLE:");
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
    // the same folder: every song would be "identical", whose resolution deletes the source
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
    let (mut new_count, mut identical_count, mut blocked_count) = (0, 0, 0);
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
                MigrationStatus::Blocked
            }
            Some(_) if nested => {
                blocked_count += 1;
                MigrationStatus::Blocked
            }
            None => {
                new_count += 1;
                MigrationStatus::New
            }
            Some(dest_entry) if same_charts(dest_entry, &src_entry) => {
                identical_count += 1;
                MigrationStatus::Identical
            }
            Some(_) => MigrationStatus::Conflict,
        };
        items.push(MigrationItem {
            status,
            src: src_entry,
            dest: dest_match,
        });
    }

    MigrationPlan {
        items,
        new_count,
        identical_count,
        blocked_count,
    }
}

/// `is_same_dir` off the UI thread.
pub async fn paths_are_same_dir(a: &Path, b: &Path) -> bool {
    let (a, b) = (a.to_path_buf(), b.to_path_buf());
    blocking(move || Ok::<_, Error>(is_same_dir(&a, &b)))
        .await
        .unwrap_or(false)
}

/// Classifies every song of the Songs folder `src_songs` against `dest_songs`.
// matched by uniqueId, then by relative path; see `MigrationStatus`
pub async fn plan_migration(guard: &Guard, src_songs: &Path, dest_songs: &Path) -> Result<MigrationPlan> {
    let src = guard.songs_dir(src_songs)?;
    let dest = guard.songs_dir(dest_songs)?;
    blocking(move || Ok::<_, Error>(build_plan(&src, &dest))).await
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

    // prune the genre folders just emptied: the game would show them as empty boxes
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

/// True when both paths name the same folder on disk, following symlinks: an instance's Songs
/// folder can be a link to the shared library.
pub(crate) fn is_same_dir(a: &Path, b: &Path) -> bool {
    match (a.canonicalize(), b.canonicalize()) {
        (Ok(ca), Ok(cb)) => ca == cb,
        // An unreadable path cannot be proven different, so fall back to the literal
        // comparison rather than assuming they are distinct.
        _ => a == b,
    }
}

/// Bound of a walk that follows links, which can cycle.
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
        // follows links: a linked-in song folder holds charts too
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
        // anything left unexamined counts as charts
        return !subdirs.is_empty();
    }
    subdirs.iter().any(|sub| contains_chart_within(sub, depth_left - 1))
}

/// Removes the folders below `dir` that hold no file at all, then `dir` when it is empty.
fn prune_empty(dir: &Path) {
    for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        if entry.file_type().is_ok_and(|t| t.is_dir()) {
            prune_empty(&entry.path());
        }
    }
    // fails on a folder that is not empty
    let _ = std::fs::remove_dir(dir);
}

/// Removes the songs shipped in a build's own Songs folder, keeping its box.def-only boxes
/// (X1 Favorite, ...). Returns how many song folders were removed.
pub async fn strip_song_content(guard: &Guard, songs_dir: &Path) -> Result<usize> {
    let dir = guard.checked(songs_dir)?;
    blocking(move || Ok::<_, Error>(strip_songs_in(&dir))).await
}

fn strip_songs_in(base: &Path) -> usize {
    let mut song_dirs = Vec::new();
    collect_song_dirs(base, &mut song_dirs);
    let removed = song_dirs
        .iter()
        // never the Songs folder itself
        .filter(|dir| *dir != base && std::fs::remove_dir_all(dir).is_ok())
        .count();
    // containers that held nothing but those songs
    for entry in std::fs::read_dir(base).into_iter().flatten().flatten() {
        if entry.file_type().is_ok_and(|t| t.is_dir()) {
            prune_empty(&entry.path());
        }
    }
    removed
}

#[derive(Clone)]
pub struct DuplicateFolder {
    pub rel_path: String,
}

/// A chart-less instance folder whose library counterpart holds charts.
fn is_duplicate_box(path: &Path, counterpart: &Path) -> bool {
    !contains_chart(path) && counterpart.is_dir() && !is_same_dir(path, counterpart) && contains_chart(counterpart)
}

/// Finds top-level folders in an instance's Songs folder that hold no chart while the shared
/// library has a folder of the same name that does: the game shows each as an empty box.
// no counterpart, never reported: the game's own boxes (X1 Favorite, ...)
pub async fn find_duplicate_song_folders(
    guard: &Guard,
    instance_songs: &Path,
    global_songs: &Path,
) -> Result<Vec<DuplicateFolder>> {
    let (instance, global) = (guard.songs_dir(instance_songs)?, guard.songs_dir(global_songs)?);
    blocking(move || Ok::<_, Error>(find_duplicates_in(&instance, &global))).await
}

fn find_duplicates_in(src: &Path, dest: &Path) -> Vec<DuplicateFolder> {
    let mut out = Vec::new();
    // never anything when both paths are the same folder
    if !src.is_dir() || !dest.is_dir() || is_same_dir(src, dest) {
        return out;
    }
    let Ok(entries) = std::fs::read_dir(src) else {
        return out;
    };
    for entry in entries.flatten() {
        let is_dir = entry.file_type().is_ok_and(|t| t.is_dir());
        if is_dir && is_duplicate_box(&entry.path(), &dest.join(entry.file_name())) {
            out.push(DuplicateFolder {
                rel_path: entry.file_name().to_string_lossy().to_string(),
            });
        }
    }
    out.sort_by(|a, b| a.rel_path.cmp(&b.rel_path));
    out
}

/// Removes the given top-level folders from an instance's Songs folder, each checked again
/// first: the list may be stale.
pub async fn remove_duplicate_song_folders(
    guard: &Guard,
    instance_songs: &Path,
    global_songs: &Path,
    rel_paths: Vec<String>,
) -> Result<usize> {
    let (instance, global) = (guard.songs_dir(instance_songs)?, guard.songs_dir(global_songs)?);
    blocking(move || remove_duplicates_in(&instance, &global, &rel_paths)).await
}

fn remove_duplicates_in(src: &Path, dest: &Path, rel_paths: &[String]) -> Result<usize, String> {
    if is_same_dir(src, dest) {
        return Err("Refusing to prune: both paths are the same folder".to_string());
    }
    let mut removed = 0;
    for rel in rel_paths {
        // plain child names only, never "." (the Songs folder itself)
        let mut parts = Path::new(rel).components();
        if !matches!(
            (parts.next(), parts.next()),
            (Some(std::path::Component::Normal(_)), None)
        ) || rel.contains('/')
            || rel.contains('\\')
        {
            continue;
        }
        let path = src.join(rel);
        if path.is_dir() && is_duplicate_box(&path, &dest.join(rel)) {
            std::fs::remove_dir_all(&path).map_err(|e| format!("Failed to remove {}: {}", path.display(), e))?;
            removed += 1;
        }
    }
    Ok(removed)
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
    blocking(move || apply_plan(&src, &dest, &decisions)).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn write(path: &Path, content: &str) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, content).unwrap();
    }

    fn item<'a>(plan: &'a MigrationPlan, rel: &str) -> &'a MigrationItem {
        plan.items.iter().find(|i| i.src.rel_path == rel).expect("item present")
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

    /// An instance's Songs folder and the shared one, neither created yet.
    fn songs_folders() -> (tempfile::TempDir, PathBuf, PathBuf) {
        let tmp = tempfile::tempdir().unwrap();
        let (src, dest) = (tmp.path().join("inst/Songs"), tmp.path().join("global/Songs"));
        (tmp, src, dest)
    }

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
            let decisions = vec![decide(src_rel, MigrationAction::UseInstance, dest_rel)];
            assert!(apply_plan(&src, &dest, &decisions).is_err());
        }
        assert!(tmp.path().join("Precious/keep.txt").exists());
    }

    #[test]
    fn migrating_a_folder_onto_itself_is_refused_rather_than_deleting_it() {
        let tmp = tempfile::tempdir().unwrap();
        let songs = tmp.path().join("Songs");
        write(&songs.join("01 Pop/Song/oni.tja"), "TITLE:A\n");

        // The plan must be empty, so the UI never offers the migration...
        let plan = build_plan(&songs, &songs);
        assert!(plan.items.is_empty(), "nothing can be migrated onto itself");

        // ...and applying one anyway must refuse instead of deleting the library.
        let decisions = vec![decide("01 Pop/Song", MigrationAction::KeepGlobal, Some("01 Pop/Song"))];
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

        // ...linked into an otherwise chart-less box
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

        let decisions = vec![decide("01 Pop/Song", MigrationAction::KeepGlobal, Some("01 Pop/Song"))];
        assert!(apply_plan(&instance, &library, &decisions).is_err());
        assert!(library.join("01 Pop/Song/oni.tja").exists(), "the library must survive");
    }

    #[test]
    fn classifies_new_identical_and_conflict() {
        let (_tmp, src, dest) = songs_folders();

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
        assert_eq!(item(&plan, "01 Pop/New").status, MigrationStatus::New);
        assert_eq!(item(&plan, "01 Pop/Same").status, MigrationStatus::Identical);
        let conflict = item(&plan, "01 Pop/Diff");
        assert_eq!(conflict.status, MigrationStatus::Conflict);
        // Conflict is matched by uniqueId even though the global path differs
        assert_eq!(conflict.dest.as_ref().unwrap().rel_path, "05 Anime/DiffElsewhere");
    }

    #[test]
    fn apply_moves_discards_and_replaces_then_empties_instance() {
        let (_tmp, src, dest) = songs_folders();

        write(&src.join("01 Pop/box.def"), "#TITLE:Pop");
        write(&src.join("01 Pop/New/song.tja"), "TITLE:New\n");
        write(&src.join("01 Pop/Same/song.tja"), "TITLE:Same\n");
        write(&dest.join("01 Pop/Same/song.tja"), "TITLE:Same\n");
        write(&src.join("01 Pop/Diff/song.tja"), "TITLE:instance wins\n");
        write(&src.join("01 Pop/Diff/uniqueID.json"), "{\"id\":\"d\"}");
        write(&dest.join("05 Old/Diff/song.tja"), "TITLE:global loses\n");
        write(&dest.join("05 Old/Diff/uniqueID.json"), "{\"id\":\"d\"}");

        let decisions = vec![
            decide("01 Pop/New", MigrationAction::Move, None),
            decide("01 Pop/Same", MigrationAction::KeepGlobal, Some("01 Pop/Same")),
            decide("01 Pop/Diff", MigrationAction::UseInstance, Some("05 Old/Diff")),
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
        let (_tmp, src, dest) = songs_folders();

        write(&src.join("01 Pop/box.def"), "#TITLE:Pop");
        write(&src.join("01 Pop/Moved/song.tja"), "TITLE:Moved\n");
        write(&src.join("01 Pop/Kept/song.tja"), "TITLE:Kept\n");

        // Only migrate one of the two songs
        let decisions = vec![decide("01 Pop/Moved", MigrationAction::Move, None)];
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
        // a container of songs only
        write(&songs.join("Pack/Deep/Song/song.tja"), "TITLE:P\n");

        assert_eq!(strip_songs_in(&songs), 3);
        assert!(!songs.join("Pack").exists());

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
        let (_tmp, src, dest) = songs_folders();

        // A chart sitting directly in Songs/ next to real song folders
        write(&src.join("Stray.tja"), "TITLE:Stray\n");
        write(&src.join("01 Pop/Song A/song.tja"), "TITLE:A\n");

        let plan = build_plan(&src, &dest);
        let paths: Vec<&str> = plan.items.iter().map(|i| i.src.rel_path.as_str()).collect();
        assert_eq!(paths, vec!["01 Pop/Song A"], "the root must not be planned as one song");

        // Migrating moves the song, never the whole Songs folder
        let decisions = vec![decide("01 Pop/Song A", MigrationAction::Move, None)];
        apply_plan(&src, &dest, &decisions).unwrap();
        assert!(src.join("Stray.tja").is_file(), "the loose chart stays where it was");
        assert!(src.is_dir(), "the Songs folder itself is never moved away");
        assert!(dest.join("01 Pop/Song A/song.tja").is_file());
    }

    #[test]
    fn strip_is_a_noop_without_a_songs_folder() {
        let tmp = tempfile::tempdir().unwrap();
        assert_eq!(strip_songs_in(&tmp.path().join("publish/Songs")), 0);
    }

    #[test]
    fn finds_only_chartless_folders_duplicated_in_the_library() {
        let (_tmp, src, dest) = songs_folders();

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

        let found = find_duplicates_in(&src, &dest);
        let names: Vec<&str> = found.iter().map(|f| f.rel_path.as_str()).collect();
        assert_eq!(names, vec!["01 Chapter I", "S1 Dan-i Dojo"]);

        // Removal takes only those, and re-verifies before deleting
        let listed = [
            "01 Chapter I",
            "S1 Dan-i Dojo",
            "X1 Favorite",      // no counterpart: must be refused
            "L2 Custom Charts", // holds a chart: must be refused
            "../escape",        // path traversal: must be refused
        ];
        let removed = remove_duplicates_in(&src, &dest, &listed.map(String::from)).unwrap();
        assert_eq!(removed, 2);
        assert!(!src.join("01 Chapter I").exists());
        assert!(!src.join("S1 Dan-i Dojo").exists());
        assert!(src.join("X1 Favorite/box.def").is_file(), "game boxes must be kept");
        assert!(src.join("L3 Downloaded Songs/box.def").is_file());
        assert!(src.join("L2 Custom Charts/Mine/mine.tja").is_file());
    }

    #[test]
    fn the_songs_folder_itself_is_never_a_duplicate() {
        let (_tmp, src, dest) = songs_folders();
        // A stripped instance library holds no chart, and the shared one does
        write(&src.join("X1 Favorite/box.def"), "#TITLE:Fav");
        write(&dest.join("Pop/Song/song.tja"), "TITLE:S\n");

        let removed = remove_duplicates_in(&src, &dest, &[".".into(), "".into()]).unwrap();
        assert_eq!(removed, 0);
        assert!(src.join("X1 Favorite/box.def").is_file());
    }

    #[test]
    fn a_migration_never_names_a_whole_songs_folder() {
        let (_tmp, src, dest) = songs_folders();
        write(&src.join("Mine/mine.tja"), "TITLE:Mine\n");
        write(&dest.join("Pop/Song/song.tja"), "TITLE:S\n");
        let decision = decide("Mine", MigrationAction::UseInstance, Some("."));
        assert!(apply_plan(&src, &dest, &[decision]).is_err());
        assert!(
            dest.join("Pop/Song/song.tja").is_file(),
            "the shared library must survive"
        );
    }

    #[test]
    fn a_song_at_the_path_of_a_library_collection_is_blocked_and_never_replaces_it() {
        let (_tmp, src, dest) = songs_folders();
        write(&src.join("A/B/a.tja"), "TITLE:Instance\n");
        write(&src.join("A/New/n.tja"), "TITLE:New\n");
        write(&dest.join("A/B/box.def"), "#TITLE:Pack");
        write(&dest.join("A/B/C/x.tja"), "TITLE:Library\n");

        let plan = build_plan(&src, &dest);
        assert_eq!(item(&plan, "A/B").status, MigrationStatus::Blocked);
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
        let (_tmp, src, dest) = songs_folders();
        write(&src.join("Custom/x.tja"), "TITLE:Loose\n");
        write(&dest.join("Custom/Song/y.tja"), "TITLE:Library\n");

        let plan = build_plan(&src, &dest);
        assert_eq!(item(&plan, "Custom").status, MigrationStatus::Blocked);
        assert!(apply_plan(&src, &dest, &[decide("Custom", MigrationAction::Move, None)]).is_err());
        assert_eq!(read(&dest.join("Custom/Song/y.tja")), "TITLE:Library\n");
    }

    #[test]
    fn keep_both_names_avoid_the_paths_other_songs_take() {
        let (_tmp, src, dest) = songs_folders();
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
        let (_tmp, src, dest) = songs_folders();
        write(&src.join("P/Song/s.tja"), "TITLE:Instance\n");
        write(&src.join("P/Song/uniqueID.json"), "{\"id\":\"u\"}");
        write(&dest.join("X/Y/s.tja"), "TITLE:Match\n");
        write(&dest.join("X/Y/uniqueID.json"), "{\"id\":\"u\"}");
        write(&dest.join("P/Song/other.tja"), "TITLE:Bystander\n");
        write(&dest.join("P/Song/uniqueID.json"), "{\"id\":\"v\"}");

        let plan = build_plan(&src, &dest);
        let conflict = item(&plan, "P/Song");
        assert_eq!(conflict.status, MigrationStatus::Conflict);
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
        let (_tmp, src, dest) = songs_folders();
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
        let (_tmp, src, dest) = songs_folders();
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
        let (_tmp, src, dest) = songs_folders();
        write(&src.join("S1 Dan/01 Kyuu/kyuu.optktcm"), "{\"title\":\"edited\"}");
        write(&src.join("S1 Dan/01 Kyuu/uniqueID.json"), "{\"id\":\"dan1\"}");
        write(&dest.join("S1 Dan/01 Kyuu/kyuu.optktcm"), "{\"title\":\"original\"}");
        write(&dest.join("S1 Dan/01 Kyuu/uniqueID.json"), "{\"id\":\"dan1\"}");
        write(&src.join("S1 Dan/02 Same/same.optktcm"), "{\"title\":\"same\"}");
        write(&dest.join("S1 Dan/02 Same/same.optktcm"), "{\"title\":\"same\"}");

        let plan = build_plan(&src, &dest);
        assert_eq!(item(&plan, "S1 Dan/01 Kyuu").status, MigrationStatus::Conflict);
        assert_eq!(item(&plan, "S1 Dan/01 Kyuu").src.md5s.len(), 1);
        assert_eq!(item(&plan, "S1 Dan/02 Same").status, MigrationStatus::Identical);
    }

    #[test]
    fn a_tower_with_a_changed_optktct_is_a_conflict() {
        let (_tmp, src, dest) = songs_folders();
        write(&src.join("T/Tower/t.tja"), "TITLE:Tower\n");
        write(&src.join("T/Tower/t.optktct"), "{\"side\":\"normal\"}");
        write(&dest.join("T/Tower/t.tja"), "TITLE:Tower\n");
        write(&dest.join("T/Tower/t.optktct"), "{\"side\":\"brave\"}");

        let plan = build_plan(&src, &dest);
        let tower = item(&plan, "T/Tower");
        assert_eq!(tower.status, MigrationStatus::Conflict);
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
        let (_tmp, src, dest) = songs_folders();
        write(&src.join("01 Pop/box.def"), "#TITLE:Pop");
        write(&src.join("01 Pop/Moved/song.tja"), "TITLE:Moved\n");
        write(&src.join("01 Pop/Dan/course.optktcm"), "{}");

        apply_plan(&src, &dest, &[decide("01 Pop/Moved", MigrationAction::Move, None)]).unwrap();
        assert!(src.join("01 Pop/Dan/course.optktcm").is_file());
        assert!(dest.join("01 Pop/Moved/song.tja").is_file());
    }

    #[test]
    fn duplicate_boxes_count_dan_and_tower_charts() {
        let (_tmp, src, dest) = songs_folders();
        // instance box with only Dan or tower charts: never a duplicate
        write(&src.join("S1 Dan-i Dojo/box.def"), "#TITLE:Dan");
        write(&src.join("S1 Dan-i Dojo/Mine/mine.optktcm"), "{}");
        write(&dest.join("S1 Dan-i Dojo/Dan/dan.tja"), "TITLE:D\n");
        write(&src.join("S2 Tower/Mine/mine.optktct"), "{}");
        write(&dest.join("S2 Tower/Tower/t.tja"), "TITLE:T\n");
        // library counterpart holding only Dan charts still counts as populated
        write(&src.join("S3 Courses/box.def"), "#TITLE:C");
        write(&dest.join("S3 Courses/Course/c.optktcm"), "{}");

        let found = find_duplicates_in(&src, &dest);
        let names: Vec<&str> = found.iter().map(|f| f.rel_path.as_str()).collect();
        assert_eq!(names, vec!["S3 Courses"]);

        let listed = ["S1 Dan-i Dojo", "S2 Tower", "S3 Courses"].map(String::from);
        let removed = remove_duplicates_in(&src, &dest, &listed).unwrap();
        assert_eq!(removed, 1);
        assert!(src.join("S1 Dan-i Dojo/Mine/mine.optktcm").is_file());
        assert!(src.join("S2 Tower/Mine/mine.optktct").is_file());
        assert!(!src.join("S3 Courses").exists());
    }

    #[test]
    fn a_target_below_a_library_file_is_refused_before_anything_changes() {
        let (_tmp, src, dest) = songs_folders();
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
        let (_tmp, src, dest) = songs_folders();
        // instance: loose chart next to a song of its own
        write(&src.join("Custom/loose.tja"), "TITLE:Loose\n");
        write(&src.join("Custom/Mine/m.tja"), "TITLE:Mine\n");
        write(&dest.join("Custom/loose.tja"), "TITLE:Loose\n");
        // library: changed song holding another song
        write(&src.join("Pop/Song/s.tja"), "TITLE:Instance\n");
        write(&dest.join("Pop/Song/s.tja"), "TITLE:Library\n");
        write(&dest.join("Pop/Song/Extra/e.tja"), "TITLE:Extra\n");

        let plan = build_plan(&src, &dest);
        assert_eq!(item(&plan, "Custom").status, MigrationStatus::Blocked);
        assert_eq!(item(&plan, "Pop/Song").status, MigrationStatus::Blocked);
        assert_eq!((plan.blocked_count, plan.identical_count, plan.new_count), (2, 0, 0));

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
        let (_tmp, src, dest) = songs_folders();
        write(&src.join("Pop/box.def"), "#TITLE:Pop");
        write(&src.join("Pop/notes.txt"), "mine");
        fs::create_dir_all(&dest).unwrap();

        assert!(apply_plan(&src, &dest, &[decide("Pop", MigrationAction::KeepGlobal, None)]).is_err());
        assert!(src.join("Pop/notes.txt").is_file());
    }

    #[test]
    fn keep_global_needs_the_library_copy_still_there() {
        let (_tmp, src, dest) = songs_folders();
        write(&src.join("Pop/Song/s.tja"), "TITLE:Same\n");
        write(&dest.join("Pop/Song/s.tja"), "TITLE:Same\n");
        assert_eq!(
            item(&build_plan(&src, &dest), "Pop/Song").status,
            MigrationStatus::Identical
        );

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
        let (_tmp, src, dest) = songs_folders();
        write(&src.join("Pop/song/s.tja"), "TITLE:Same\n");
        write(&dest.join("Pop/Song/s.tja"), "TITLE:Same\n");

        let plan = build_plan(&src, &dest);
        let same = item(&plan, "Pop/song");
        assert_eq!(same.status, MigrationStatus::Identical);
        assert_eq!(same.dest.as_ref().unwrap().rel_path, "Pop/Song");
    }
}
