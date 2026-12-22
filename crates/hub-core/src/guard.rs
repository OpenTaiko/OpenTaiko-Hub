// folders the Hub may write to, delete in, or launch from
//
// which instance folders are the Hub's: its own list (instance-roots.json), narrowed by instances.json

use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};

use crate::library::blocking;
use crate::paths::HubPaths;
use crate::writes::{backup_path, INSTANCE_LIST};
use crate::Result;

/// Instance folders the Hub created, or the user picked, in the shape of the instance list.
pub const INSTANCE_ROOTS: &str = "instance-roots.json";

/// Folders of the Hub root the Hub works in. The root itself is not managed: on Windows
/// it is the install folder, which holds the Hub's own executable.
const ROOT_FOLDERS: [&str; 3] = ["Songs", "tmp", "OpenTaiko"];

/// Leftover temporary folders older than this are removed at startup (see `sweep_leftovers`).
const STALE_TMP: Duration = Duration::from_secs(6 * 60 * 60);

/// Path checks for every operation, and the instance folders allowed this session.
/// Cheap to clone.
#[derive(Clone)]
pub struct Guard(Arc<Inner>);

struct Inner {
    paths: HubPaths,
    /// Those in INSTANCE_ROOTS that the instance list still names. Only methods here add
    /// to it.
    roots: Mutex<Vec<PathBuf>>,
    #[cfg(test)]
    extra: Mutex<Vec<PathBuf>>,
}

/// Spellings of `root`: as it was built, and as the disk has it.
fn spellings_of(root: Option<&Path>) -> Vec<PathBuf> {
    let Some(root) = root else { return Vec::new() };
    let mut out = vec![root.to_path_buf()];
    if let Ok(real) = std::fs::canonicalize(root) {
        if real != root {
            out.push(real);
        }
    }
    out
}

/// The paths of `key` in an instance list; `None` when it is missing or cannot be read.
pub(crate) fn listed_paths(file: &Path, key: &str) -> Option<Vec<PathBuf>> {
    let json: serde_json::Value = serde_json::from_slice(&std::fs::read(file).ok()?).ok()?;
    let list = json.get(key).and_then(|list| list.as_array());
    Some(
        list.into_iter()
            .flatten()
            .filter_map(|entry| entry.get("path")?.as_str())
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
            .collect(),
    )
}

fn read_instances(file: &Path) -> Option<Vec<PathBuf>> {
    listed_paths(file, "instances")
}

/// The instance list, or its copy when it cannot be read.
fn listed_instances(config: &Path) -> Option<Vec<PathBuf>> {
    let list = config.join(INSTANCE_LIST);
    read_instances(&list).or_else(|| read_instances(&backup_path(&list)))
}

/// `<app local data>.private`, holding the instance folders allowed and the session state.
// beside the app folder: on macOS that is the config folder
pub(crate) fn private_dir_for(local_data: &Path) -> Option<PathBuf> {
    let name = local_data.file_name()?.to_string_lossy();
    Some(local_data.with_file_name(format!("{name}.private")))
}

/// The Hub's list of instance folders, for the app local data folder `local_data`.
pub fn roots_file_for(local_data: &Path) -> Option<PathBuf> {
    private_dir_for(local_data).map(|dir| dir.join(INSTANCE_ROOTS))
}

/// A listed folder accepted the first time the Hub keeps its own list: one it made in its
/// folder, or one holding the game.
// Config.ini is not enough: many programs keep one
fn seedable(paths: &HubPaths, dir: &Path) -> bool {
    let name = dir.file_name().and_then(|n| n.to_str()).unwrap_or("");
    let in_root = dir.parent().is_some_and(|parent| {
        spellings_of(paths.hub_root.as_deref())
            .iter()
            .any(|root| same_path(root, parent))
    });
    let made_by_hub = in_root && (name == "OpenTaiko" || name.strip_prefix("OpenTaiko-").is_some_and(is_uuid));
    made_by_hub || (is_acceptable_instance_dir(paths, dir) && holds_a_game(dir))
}

fn holds_a_game(dir: &Path) -> bool {
    ["OpenTaiko.exe", "OpenTaiko"]
        .iter()
        .any(|name| dir.join(name).is_file())
}

fn write_roots(file: &Path, roots: &[PathBuf], pending: &[PathBuf]) -> Result<(), String> {
    let entries = |paths: &[PathBuf]| {
        paths
            .iter()
            .map(|p| serde_json::json!({ "path": p }))
            .collect::<Vec<_>>()
    };
    let json = serde_json::json!({ "version": 1, "instances": entries(roots), "pending": entries(pending) });
    crate::writes::write_atomic(file, json.to_string().as_bytes())
}

/// Folders of the instance list that could not be reached when it was taken over.
fn read_pending(file: &Path) -> Vec<PathBuf> {
    listed_paths(file, "pending").unwrap_or_default()
}

/// The instance folders allowed this session, of those `registered` (the instance list) names.
///
/// The first time, the folders of the instance list that `seedable` accepts are recorded.
/// One not reachable then (a drive not connected) waits in "pending" until found.
// an unreadable instance list is not recorded: a later start can still take it over
fn load_roots(file: &Path, registered: Option<&[PathBuf]>, seedable: impl Fn(&Path) -> bool) -> Vec<PathBuf> {
    if !file.exists() {
        let Some(registered) = registered else {
            return Vec::new();
        };
        let (reachable, pending): (Vec<PathBuf>, Vec<PathBuf>) =
            registered.iter().cloned().partition(|dir| dir.exists());
        let roots: Vec<PathBuf> = reachable.into_iter().filter(|dir| seedable(dir)).collect();
        if let Err(e) = write_roots(file, &roots, &pending) {
            log::warn!("Could not record the instance folders: {}", e);
        }
        return roots;
    }
    let Some(mut saved) = read_instances(file) else {
        log::warn!(
            "Could not read {}; no instance folder is allowed this session",
            file.display()
        );
        return Vec::new();
    };
    let pending = read_pending(file);
    if !pending.is_empty() {
        let (found, still): (Vec<PathBuf>, Vec<PathBuf>) = pending.into_iter().partition(|dir| dir.exists());
        if !found.is_empty() {
            saved.extend(found.into_iter().filter(|dir| seedable(dir)));
            if let Err(e) = write_roots(file, &saved, &still) {
                log::warn!("Could not record the instance folders: {}", e);
            }
        }
    }
    // a detached folder is not allowed, but stays on file: the instance list may be damaged
    match registered {
        Some(registered) => saved
            .into_iter()
            .filter(|root| registered.iter().any(|r| same_path(r, root)))
            .collect(),
        None => saved,
    }
}

impl Guard {
    /// Reads the instance folders the Hub may use. Called once at startup, after the
    /// relocation (startup.rs).
    pub fn init(paths: HubPaths) -> Self {
        let mut roots = Vec::new();
        if let Some(file) = paths.roots_file() {
            let config = &paths.config_dir;
            // no list at all: a fresh install, recorded as no instances
            let listed = listed_instances(config);
            let list = config.join(INSTANCE_LIST);
            let fresh = listed.is_none() && !list.exists() && !backup_path(&list).exists();
            let registered = if fresh { Some(Vec::new()) } else { listed };
            roots = load_roots(&file, registered.as_deref(), |dir| seedable(&paths, dir));
        }
        Self::with_roots(paths, roots)
    }

    pub(crate) fn with_roots(paths: HubPaths, roots: Vec<PathBuf>) -> Self {
        Self(Arc::new(Inner {
            paths,
            roots: Mutex::new(roots),
            #[cfg(test)]
            extra: Mutex::new(Vec::new()),
        }))
    }

    pub fn paths(&self) -> &HubPaths {
        &self.0.paths
    }

    /// Spellings of the Hub root: as resolved, and as the disk has it.
    fn root_spellings(&self) -> Vec<PathBuf> {
        spellings_of(self.0.paths.hub_root.as_deref())
    }

    /// The instance folders allowed this session.
    pub fn instance_roots(&self) -> Vec<PathBuf> {
        self.0.roots.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    /// The folders `checked` accepts paths in, besides the Hub's temporary folders.
    fn managed_dirs(&self) -> Vec<PathBuf> {
        let mut dirs: Vec<PathBuf> = self
            .root_spellings()
            .iter()
            .flat_map(|root| ROOT_FOLDERS.map(|folder| root.join(folder)))
            .collect();
        dirs.push(self.0.paths.config_dir.clone());
        dirs.extend(self.instance_roots());
        #[cfg(test)]
        dirs.extend(self.0.extra.lock().unwrap().iter().cloned());
        dirs
    }

    /// Adds an instance folder to the ones the Hub may use, now and on later starts.
    fn remember_root(&self, dir: &Path) -> Result<(), String> {
        let file = self
            .0
            .paths
            .roots_file()
            .ok_or("The Hub's data folder could not be resolved")?;
        // held from reading the file to writing it
        let mut roots = self.0.roots.lock().unwrap_or_else(|e| e.into_inner());
        add_root_in(&file, dir)?;
        if !roots.iter().any(|p| same_path(p, dir)) {
            roots.push(dir.to_path_buf());
        }
        Ok(())
    }
}

/// Records `dir` in the roots `file`; a damaged file is never written over.
fn add_root_in(file: &Path, dir: &Path) -> Result<(), String> {
    let mut saved = match read_instances(file) {
        Some(saved) => saved,
        None if file.exists() => {
            return Err(format!(
                "{} cannot be read; the Hub's list of instance folders is left as it is",
                file.display()
            ))
        }
        None => Vec::new(),
    };
    if !saved.iter().any(|p| same_path(p, dir)) {
        saved.push(dir.to_path_buf());
        write_roots(file, &saved, &read_pending(file))?;
    }
    Ok(())
}

impl Guard {
    /// Refuses a path outside the folders the Hub manages.
    pub fn checked(&self, raw: impl AsRef<Path>) -> Result<PathBuf> {
        let path = raw.as_ref().to_path_buf();
        if !is_plain_absolute(&path) {
            return Err(format!("Refusing an unexpected path: {}", path.display()).into());
        }
        let real = resolve_existing(&path);
        if self.inside_hub_tmp(&real) || self.managed_dirs().iter().any(|dir| holds(dir, &real)) {
            Ok(path)
        } else {
            Err(format!("{} is outside the folders the Hub manages", path.display()).into())
        }
    }

    /// The folder of one of the Hub's instances: one it created or the user attached, or
    /// the game folder of Hub 0.1 in the Hub root. Anything else, a temporary folder in
    /// particular, is refused.
    pub fn instance_dir(&self, raw: impl AsRef<Path>) -> Result<PathBuf> {
        let dir = self.checked(raw)?;
        let legacy = self
            .root_spellings()
            .into_iter()
            .any(|root| same_path(&root.join("OpenTaiko"), &dir));
        // outside the lock: comparing reads the disk
        let attached = self.instance_roots().iter().any(|root| same_path(root, &dir));
        if legacy || attached {
            Ok(dir)
        } else {
            Err(format!("{} is not one of the Hub's instances", dir.display()).into())
        }
    }

    /// A Songs folder the library operations may change: the shared library, or the Songs
    /// folder of one of the instances.
    pub fn songs_dir(&self, raw: impl AsRef<Path>) -> Result<PathBuf> {
        let dir = self.checked(raw)?;
        let shared = self
            .root_spellings()
            .iter()
            .any(|root| same_path(&root.join("Songs"), &dir));
        let of_instance = dir
            .file_name()
            .and_then(|n| n.to_str())
            .is_some_and(|n| n.eq_ignore_ascii_case("Songs"))
            && dir.parent().is_some_and(|parent| self.instance_dir(parent).is_ok());
        if shared || of_instance {
            Ok(dir)
        } else {
            Err(format!("{} is not one of the Hub's Songs folders", dir.display()).into())
        }
    }

    /// A temporary folder the Hub named: one in its own tmp folder, or a build folder in
    /// the system temp folder (`otk-<8 hex>`).
    pub fn is_hub_tmp_dir(&self, dir: &Path) -> bool {
        let name = dir.file_name().and_then(|n| n.to_str()).unwrap_or("");
        let Some(container) = dir.parent() else { return false };
        (is_hub_tmp_name(name)
            && self
                .root_spellings()
                .iter()
                .any(|root| same_path(&root.join("tmp"), container)))
            || (is_build_dir_name(name) && same_path(&std::env::temp_dir(), container))
    }

    /// True when `path` is one of the Hub's temporary folders (see `is_hub_tmp_dir`) or
    /// lies inside one.
    pub fn inside_hub_tmp(&self, path: &Path) -> bool {
        path.ancestors().any(|dir| self.is_hub_tmp_dir(dir))
    }

    /// Registers a folder the user picked as an instance folder. Refuses a folder that
    /// holds the home folder, the Hub's own folder or its settings.
    pub fn attach_instance_dir(&self, dir: &Path) -> Result<PathBuf> {
        if !is_acceptable_instance_dir(&self.0.paths, dir) {
            return Err(format!("{} cannot be used as an instance folder", dir.display()).into());
        }
        self.remember_root(dir)?;
        Ok(dir.to_path_buf())
    }

    /// Creates the folder of a new instance (`OpenTaiko-<uuid>`) in the Hub root and registers it.
    pub async fn create_instance_dir(&self) -> Result<PathBuf> {
        let name = format!("OpenTaiko-{}", uuid::Uuid::new_v4());
        let dir = self.0.paths.require_root()?.join(name);
        let guard = self.clone();
        blocking(move || {
            std::fs::create_dir_all(&dir).map_err(|e| format!("Failed to create {}: {}", dir.display(), e))?;
            guard.remember_root(&dir)?;
            Ok::<_, String>(dir)
        })
        .await
    }
}

/// Spelled the way the disk has it, compared component by component, and without regard
/// to case on Windows.
pub(crate) fn path_key(path: &Path) -> Vec<String> {
    resolve_existing(path)
        .components()
        .map(|c| {
            let part = c.as_os_str().to_string_lossy();
            if cfg!(windows) {
                part.to_lowercase()
            } else {
                part.into_owned()
            }
        })
        .collect()
}

pub(crate) fn same_path(a: &Path, b: &Path) -> bool {
    path_key(a) == path_key(b)
}

/// True when `dir` is `other` or one of the folders holding it.
fn holds(dir: &Path, other: &Path) -> bool {
    path_key(other).starts_with(&path_key(dir))
}

/// Folders an instance folder may not hold: the user's home folder, the Hub's own folder
/// and its settings.
fn protected_dirs(paths: &HubPaths) -> Vec<PathBuf> {
    [
        dirs::home_dir(),
        paths.hub_root.clone(),
        Some(paths.config_dir.clone()),
        Some(paths.local_data_dir.clone()),
    ]
    .into_iter()
    .flatten()
    .collect()
}

fn holds_any(dir: &Path, protected: &[PathBuf]) -> bool {
    protected.iter().any(|p| holds(dir, p))
}

fn is_acceptable_instance_dir(paths: &HubPaths, dir: &Path) -> bool {
    dir.is_absolute() && dir.is_dir() && !holds_any(dir, &protected_dirs(paths))
}

/// Files the user picks in a dialog, by kind.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PickKind {
    /// Chart jackets and genre box art.
    Image,
    /// Chart archives to import.
    ChartArchive,
    /// An exported save to import.
    Save,
}

impl PickKind {
    /// Extensions the dialog filter offers.
    pub fn extensions(self) -> &'static [&'static str] {
        match self {
            PickKind::Image => &["png", "jpg", "jpeg", "webp"],
            PickKind::ChartArchive => &["zip"],
            PickKind::Save => &["optksave", "json"],
        }
    }
}

/// Extension of an exported save (`export_save` in writes.rs).
pub const EXPORT_SAVE_EXTENSION: &str = "optksave";

pub(crate) fn has_extension(path: &Path, extensions: &[&str]) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| extensions.iter().any(|x| x.eq_ignore_ascii_case(e)))
}

/// Exported saves are small; a larger file is not one.
const MAX_SAVE_FILE: u64 = 16 * 1024 * 1024;

/// Reads an exported save the user picked, as text.
pub async fn read_save_file(path: PathBuf) -> Result<String> {
    blocking(move || {
        let size = std::fs::metadata(&path)
            .map_err(|e| format!("Could not read {}: {}", path.display(), e))?
            .len();
        if size > MAX_SAVE_FILE {
            return Err(format!("{} is too large to be a save", path.display()));
        }
        let bytes = std::fs::read(&path).map_err(|e| format!("Could not read {}: {}", path.display(), e))?;
        Ok(save_text(&bytes))
    })
    .await
}

/// A save file's text, without the byte order mark editors add.
fn save_text(bytes: &[u8]) -> String {
    let bytes = bytes.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(bytes);
    String::from_utf8_lossy(bytes).into_owned()
}

/// Canonicalizes the deepest part of `path` that exists and appends the rest, so a path
/// about to be created is compared the same way as one that exists.
pub(crate) fn resolve_existing(path: &Path) -> PathBuf {
    let mut existing = path.to_path_buf();
    let mut rest = Vec::new();
    while !existing.exists() {
        match (existing.file_name().map(|n| n.to_os_string()), existing.parent()) {
            (Some(name), Some(parent)) => {
                rest.push(name);
                existing = parent.to_path_buf();
            }
            _ => return path.to_path_buf(),
        }
    }
    let mut out = std::fs::canonicalize(&existing).unwrap_or(existing);
    for name in rest.into_iter().rev() {
        out.push(name);
    }
    out
}

/// Absolute, and no "..": checked lexically before anything touches the disk.
fn is_plain_absolute(path: &Path) -> bool {
    path.is_absolute() && !path.components().any(|c| matches!(c, Component::ParentDir))
}

pub(crate) fn is_hex(s: &str) -> bool {
    !s.is_empty() && s.chars().all(|c| c.is_ascii_hexdigit())
}

pub(crate) fn is_uuid(s: &str) -> bool {
    let parts: Vec<&str> = s.split('-').collect();
    parts.len() == 5 && parts.iter().map(|p| p.len()).eq([8, 4, 4, 4, 12]) && parts.iter().all(|p| is_hex(p))
}

/// Names the Hub gives its folders in `tmp`: a UUID, its first 8 digits (experimental
/// builds), or `indev-<uuid>` from older versions.
fn is_hub_tmp_name(name: &str) -> bool {
    (name.len() == 8 && is_hex(name)) || is_uuid(name) || name.strip_prefix("indev-").is_some_and(is_uuid)
}

/// Experimental builds fall back to `<system temp>/otk-<8 hex>` when the Hub folder is
/// too deep for the Windows path limit.
fn is_build_dir_name(name: &str) -> bool {
    name.strip_prefix("otk-").is_some_and(|id| id.len() == 8 && is_hex(id))
}

/// Deepest path the game's source tree reaches below its own root, with headroom.
const BUILD_TREE_DEPTH: usize = 160;
/// Windows refuses longer paths unless long paths are enabled in the registry.
const WINDOWS_MAX_PATH: usize = 259;

impl Guard {
    /// A new folder to compile an experimental build in (not created): `<hub>/tmp/<8 hex>`,
    /// or `<system temp>/otk-<8 hex>` on Windows when the Hub folder is too deep for the
    /// game's source tree and the temp folder is shorter.
    pub fn new_build_dir(&self) -> Result<PathBuf> {
        let id: String = uuid::Uuid::new_v4().simple().to_string()[..8].to_string();
        let preferred = self.0.paths.require_root()?.join("tmp").join(&id);
        let length = |p: &Path| p.as_os_str().len();
        if !cfg!(windows) || length(&preferred) + 1 + BUILD_TREE_DEPTH <= WINDOWS_MAX_PATH {
            return Ok(preferred);
        }
        let fallback = std::env::temp_dir().join(format!("otk-{id}"));
        Ok(if length(&fallback) < length(&preferred) {
            fallback
        } else {
            preferred
        })
    }
}

fn is_stale(path: &Path, now: SystemTime) -> bool {
    std::fs::metadata(path)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|modified| now.duration_since(modified).ok())
        .is_some_and(|age| age >= STALE_TMP)
}

/// Names Hub 0.2 gave its temporary folders in ~/Documents/tmp, in lower case as it wrote
/// them.
fn is_old_hub_tmp_name(name: &str) -> bool {
    is_hub_tmp_name(name) && name == name.to_ascii_lowercase()
}

/// Archives Hub 0.2 downloaded into its temporary folders.
const OLD_HUB_ARCHIVES: [&str; 3] = ["OpenTaiko.zip", "src.zip", "skin.zip"];

/// What Hub 0.2 left in ~/Documents/tmp on Linux and macOS: a folder holding only what the
/// Hub puts there (its archives, a release `OpenTaiko…`, the build folders `s`, `p`, `b`).
// that folder may be the user's own: a name such as 20240101 is not enough
fn is_old_hub_tmp(dir: &Path) -> bool {
    let Some(name) = dir.file_name().and_then(|n| n.to_str()) else {
        return false;
    };
    if name.starts_with("indev-") {
        return true;
    }
    let Ok(entries) = std::fs::read_dir(dir) else {
        return false;
    };
    let mut entries = entries.flatten().peekable();
    entries.peek().is_some()
        && entries.all(|entry| {
            let entry_name = entry.file_name().to_string_lossy().into_owned();
            if entry.file_type().is_ok_and(|t| t.is_dir()) {
                matches!(entry_name.as_str(), "s" | "p" | "b") || entry_name.starts_with("OpenTaiko")
            } else {
                OLD_HUB_ARCHIVES.contains(&entry_name.as_str())
            }
        })
}

fn no_more_checks(_: &Path) -> bool {
    true
}

/// Removes the folders of `dir` older than STALE_TMP that `name_ok` and `content_ok` accept.
// name first: the system temp folder is large
fn remove_stale_in(dir: &Path, name_ok: fn(&str) -> bool, content_ok: fn(&Path) -> bool, now: SystemTime) -> usize {
    let Ok(entries) = std::fs::read_dir(dir) else { return 0 };
    let mut removed = 0;
    for entry in entries.flatten() {
        if !entry.file_name().to_str().is_some_and(name_ok) || !entry.file_type().is_ok_and(|t| t.is_dir()) {
            continue;
        }
        let path = entry.path();
        if !is_stale(&path, now) || !content_ok(&path) {
            continue;
        }
        match std::fs::remove_dir_all(&path) {
            Ok(()) => removed += 1,
            Err(e) => log::warn!("Could not remove leftover temporary folder {}: {}", path.display(), e),
        }
    }
    removed
}

/// Cleans up what a crash left of downloads and file writes in `dir`: partial files are
/// removed, files set aside are put back when their replacement never arrived.
// only files changed `before` this run's start; links are not followed
fn clean_stale_downloads(dir: &Path, before: SystemTime) -> Sweep {
    let Ok(entries) = std::fs::read_dir(dir) else {
        // unreadable: swept again at the next start
        return Sweep {
            cleaned: 0,
            complete: !dir.exists(),
        };
    };
    let mut sweep = Sweep {
        cleaned: 0,
        complete: true,
    };
    let mut files = Vec::new();
    for entry in entries.flatten() {
        let Ok(kind) = entry.file_type() else { continue };
        if kind.is_dir() {
            let inner = clean_stale_downloads(&entry.path(), before);
            sweep.cleaned += inner.cleaned;
            sweep.complete &= inner.complete;
        } else {
            files.push((entry, kind));
        }
    }
    // between a commit's two renames, a file set aside is not dated yet
    let _commits = crate::download::commit_lock();
    for (entry, kind) in files {
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().into_owned();
        let stale = || {
            kind.is_file()
                && entry
                    .metadata()
                    .and_then(|m| m.modified())
                    .is_ok_and(|modified| modified < before)
        };
        let partial = name.ends_with(crate::download::PART_SUFFIX) || crate::writes::is_temp_name(&name);
        let outcome = if partial && stale() {
            Some(std::fs::remove_file(&path))
        } else if let Some(original) = name.strip_suffix(crate::download::OLD_SUFFIX).filter(|_| stale()) {
            let dest = path.with_file_name(original);
            Some(if dest.exists() {
                std::fs::remove_file(&path)
            } else {
                std::fs::rename(&path, &dest)
            })
        } else {
            None
        };
        match outcome {
            Some(Ok(())) => sweep.cleaned += 1,
            Some(Err(e)) => {
                log::warn!("Could not clean up {}: {}", path.display(), e);
                sweep.complete = false;
            }
            None => {}
        }
    }
    sweep
}

/// Files cleaned up, and whether every folder and file could be handled.
#[derive(Debug, PartialEq)]
struct Sweep {
    cleaned: usize,
    complete: bool,
}

/// Removes what a crashed run left: temporary folders older than STALE_TMP and, after a run
/// that did not end normally, what its downloads left before `deep_before`.
// old_tmp: where Linux and macOS kept tmp before the Hub had its own folder
pub fn sweep_leftovers(
    root: Option<PathBuf>,
    instances: Vec<PathBuf>,
    old_tmp: Option<PathBuf>,
    deep_before: Option<SystemTime>,
) {
    let now = SystemTime::now();
    let mut removed = 0;
    let mut cleaned = 0;
    if let Some(root) = &root {
        removed += remove_stale_in(&root.join("tmp"), is_hub_tmp_name, no_more_checks, now);
    }
    if let Some(old_tmp) = old_tmp {
        removed += remove_stale_in(&old_tmp, is_old_hub_tmp_name, is_old_hub_tmp, now);
    }
    removed += remove_stale_in(&std::env::temp_dir(), is_build_dir_name, no_more_checks, now);
    if let Some(before) = deep_before {
        let mut trees: Vec<PathBuf> = root
            .iter()
            .flat_map(|r| [r.join("Songs"), r.join("OpenTaiko")])
            .collect();
        // Hub 0.1's game folder is usually registered as an instance as well
        for instance in instances {
            if !trees.iter().any(|tree| same_path(tree, &instance)) {
                trees.push(instance);
            }
        }
        let mut complete = true;
        for tree in &trees {
            let sweep = clean_stale_downloads(tree, before);
            cleaned += sweep.cleaned;
            complete &= sweep.complete;
        }
        // a drive not connected or a file held open: again at the next start
        if complete {
            SWEEP_OWED.store(false, Ordering::SeqCst);
        }
    }
    if removed > 0 {
        log::info!("Removed {} leftover temporary folder(s)", removed);
    }
    if cleaned > 0 {
        log::info!("Cleaned up {} file(s) left by interrupted downloads", cleaned);
    }
}

/// "running" from start to exit, "stopped" after a normal exit.
// a development build may run beside an installed Hub
const SESSION_FILE: &str = if cfg!(debug_assertions) {
    "session-dev"
} else {
    "session"
};

fn session_file(paths: &HubPaths) -> Option<PathBuf> {
    private_dir_for(&paths.local_data_dir).map(|dir| dir.join(SESSION_FILE))
}

/// A sweep of what the previous run left has not finished yet.
static SWEEP_OWED: AtomicBool = AtomicBool::new(false);

/// Set when closing cut work off (see jobs.rs): what it was writing may be left behind.
static CUT_OFF: AtomicBool = AtomicBool::new(false);

/// Records that closing stopped work under way, so the next start sweeps.
pub fn mark_cut_off() {
    CUT_OFF.store(true, Ordering::SeqCst);
}

impl Guard {
    /// Records that the Hub is running. True when the previous run did not end normally.
    pub fn begin_session(&self) -> bool {
        let unclean = session_file(&self.0.paths).is_none_or(|file| begin_session_in(&file));
        SWEEP_OWED.store(unclean, Ordering::SeqCst);
        unclean
    }

    /// Records the exit, however the Hub exits. With leftovers possible the session stays
    /// "running", so the next start sweeps.
    pub fn end_session(&self, jobs: &crate::jobs::Jobs) {
        if let Some(file) = session_file(&self.0.paths) {
            let leftovers =
                SWEEP_OWED.load(Ordering::SeqCst) || CUT_OFF.load(Ordering::SeqCst) || jobs.work_under_way();
            end_session_in(&file, leftovers);
        }
    }

    /// The folders `writes::write_atomic` writes into: the settings folder, the private
    /// folder, and each instance.
    pub fn atomic_write_dirs(&self) -> Vec<PathBuf> {
        let paths = &self.0.paths;
        let mut dirs: Vec<PathBuf> = [Some(paths.config_dir.clone()), private_dir_for(&paths.local_data_dir)]
            .into_iter()
            .flatten()
            .collect();
        dirs.extend(self.instance_roots());
        dirs.extend(paths.legacy_instance());
        dirs
    }

    #[cfg(test)]
    pub(crate) fn allow_for_test(&self, dir: &Path) {
        self.0.extra.lock().unwrap().push(dir.to_path_buf());
    }

    #[cfg(test)]
    pub(crate) fn register_for_test(&self, dir: &Path) {
        self.0.roots.lock().unwrap().push(dir.to_path_buf());
    }
}

fn begin_session_in(file: &Path) -> bool {
    let ended_normally = std::fs::read_to_string(file).is_ok_and(|state| state == "stopped");
    if let Err(e) = crate::writes::write_atomic(file, b"running") {
        log::warn!("Could not record the session: {}", e);
    }
    !ended_normally
}

fn end_session_in(file: &Path, leftovers_possible: bool) {
    if leftovers_possible {
        log::info!("Leftovers may remain; the next start looks for them");
        return;
    }
    if let Err(e) = crate::writes::write_atomic(file, b"stopped") {
        log::warn!("Could not record the end of the session: {}", e);
    }
}

/// A guard over a Hub laid out in a temporary folder, for tests. No folder outside the
/// Hub's own is allowed and no instance registered until a test says so.
#[cfg(test)]
pub(crate) fn test_guard() -> (Guard, tempfile::TempDir) {
    let tmp = tempfile::tempdir().unwrap();
    (Guard::with_roots(HubPaths::under(tmp.path()), Vec::new()), tmp)
}

/// A build folder in the system temp folder for a test; removed with the value.
#[cfg(test)]
pub(crate) struct TempBuildDir(pub PathBuf);

#[cfg(test)]
impl TempBuildDir {
    pub(crate) fn new() -> Self {
        static NEXT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        let nanos = SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.subsec_nanos());
        let id = nanos
            ^ std::process::id().rotate_left(16)
            ^ NEXT.fetch_add(0x9e37_79b9, std::sync::atomic::Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("otk-{id:08x}"));
        std::fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }
}

#[cfg(test)]
impl Drop for TempBuildDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_registered_folder_is_an_instance() {
        let (guard, _hub) = test_guard();
        let tmp = tempfile::tempdir().unwrap();
        let (registered, other) = (tmp.path().join("A"), tmp.path().join("B"));
        std::fs::create_dir_all(&registered).unwrap();
        std::fs::create_dir_all(&other).unwrap();

        // Neither registered nor in a managed folder
        assert!(guard.instance_dir(&registered).is_err());
        guard.register_for_test(&registered);
        assert!(guard.instance_dir(&registered).is_ok());
        // Managed (a temporary folder, the library) but not an instance
        guard.allow_for_test(tmp.path());
        assert!(guard.instance_dir(&other).is_err());
        assert!(guard.instance_dir(registered.join("..").join("B")).is_err());
        assert!(guard.instance_dir(registered.join("..").join("A")).is_err());
    }

    #[test]
    fn only_managed_folders_pass() {
        let (guard, hub) = test_guard();
        let paths = guard.paths().clone();
        let root = paths.hub_root.clone().unwrap();
        for ok in [
            root.join("Songs").join("Pop"),
            root.join("tmp").join("x"),
            paths.config_dir.join("settings.json"),
        ] {
            assert!(guard.checked(&ok).is_ok(), "{}", ok.display());
        }
        // The root itself holds the Hub's own executable on Windows
        for refused in [
            root.join("OpenTaiko-Hub.exe"),
            root.clone(),
            hub.path().join("elsewhere"),
            PathBuf::from("Songs"),
        ] {
            assert!(guard.checked(&refused).is_err(), "{}", refused.display());
        }
    }

    // beside the app local data folder, which on macOS is the config folder
    #[test]
    fn the_private_folder_is_never_managed() {
        let tmp = tempfile::tempdir().unwrap();
        let mut paths = HubPaths::under(tmp.path());
        paths.local_data_dir = paths.config_dir.clone();
        let guard = Guard::with_roots(paths.clone(), Vec::new());
        let private = private_dir_for(&paths.local_data_dir).unwrap();
        std::fs::create_dir_all(&private).unwrap();
        assert!(guard.checked(paths.config_dir.join("settings.json")).is_ok());
        for path in [
            private.join(INSTANCE_ROOTS),
            private.join("session.123-4.tmp"),
            private.clone(),
        ] {
            assert!(guard.checked(&path).is_err(), "{}", path.display());
        }
    }

    #[test]
    fn a_new_build_folder_is_one_the_hub_recognises() {
        let (guard, _hub) = test_guard();
        let dir = guard.new_build_dir().unwrap();
        assert!(guard.is_hub_tmp_dir(&dir), "{}", dir.display());
        assert_ne!(dir, guard.new_build_dir().unwrap());
    }

    #[test]
    fn only_folders_named_by_the_hub_count_as_temporary() {
        assert!(is_hub_tmp_name("1a2b3c4d"));
        assert!(is_hub_tmp_name("0f8fad5b-d9cb-469f-a165-70867728950e"));
        assert!(is_hub_tmp_name("indev-0f8fad5b-d9cb-469f-a165-70867728950e"));
        assert!(!is_hub_tmp_name("my stuff"));
        assert!(!is_hub_tmp_name("1a2b3c4"));
        assert!(!is_hub_tmp_name("1a2b3c4z"));
        assert!(!is_hub_tmp_name("0f8fad5b-d9cb-469f-a165-70867728950"));
        assert!(!is_hub_tmp_name("indev-"));

        assert!(is_build_dir_name("otk-1a2b3c4d"));
        assert!(!is_build_dir_name("otk-1a2b3c4d5"));
        assert!(!is_build_dir_name("1a2b3c4d"));
    }

    #[test]
    fn a_path_with_a_parent_step_is_never_plain() {
        let tmp = tempfile::tempdir().unwrap();
        assert!(is_plain_absolute(&tmp.path().join("Songs")));
        assert!(!is_plain_absolute(&tmp.path().join("Songs").join("..").join("x")));
        assert!(!is_plain_absolute(Path::new("Songs")));
    }

    #[test]
    fn a_missing_path_resolves_through_its_existing_parent() {
        let tmp = tempfile::tempdir().unwrap();
        let real = std::fs::canonicalize(tmp.path()).unwrap();
        let resolved = resolve_existing(&tmp.path().join("a").join("b.txt"));
        assert_eq!(resolved, real.join("a").join("b.txt"));
    }

    #[test]
    fn only_old_folders_with_hub_names_are_swept() {
        let tmp = tempfile::tempdir().unwrap();
        for name in ["1a2b3c4d", "mine"] {
            std::fs::create_dir(tmp.path().join(name)).unwrap();
        }
        // Nothing is old enough yet
        assert_eq!(
            remove_stale_in(tmp.path(), is_hub_tmp_name, no_more_checks, SystemTime::now()),
            0
        );
        // Seen from seven hours later, only the Hub-named folder goes
        let later = SystemTime::now() + Duration::from_secs(7 * 60 * 60);
        assert_eq!(remove_stale_in(tmp.path(), is_hub_tmp_name, no_more_checks, later), 1);
        assert!(!tmp.path().join("1a2b3c4d").exists());
        assert!(tmp.path().join("mine").exists());
    }

    #[test]
    fn the_old_documents_tmp_loses_only_what_the_hub_left() {
        let tmp = tempfile::tempdir().unwrap();
        let hub_build = tmp.path().join("1a2b3c4d");
        std::fs::create_dir_all(hub_build.join("s").join("OpenTaiko")).unwrap();
        std::fs::write(hub_build.join("src.zip"), "PK").unwrap();
        let hub_download = tmp.path().join("0f8fad5b-d9cb-469f-a165-70867728950e");
        std::fs::create_dir_all(hub_download.join("OpenTaiko.Linux.x64")).unwrap();
        std::fs::create_dir_all(
            tmp.path()
                .join("indev-0f8fad5b-d9cb-469f-a165-70867728950e")
                .join("anything"),
        )
        .unwrap();
        let dated = tmp.path().join("20240101");
        std::fs::create_dir_all(&dated).unwrap();
        std::fs::write(dated.join("photo.jpg"), "mine").unwrap();
        let upper = tmp.path().join("CAFEBABE");
        std::fs::create_dir_all(upper.join("s")).unwrap();
        // empty, or holding only the user's own archives
        let empty = tmp.path().join("20240102");
        std::fs::create_dir_all(&empty).unwrap();
        let backups = tmp.path().join("20240103");
        std::fs::create_dir_all(&backups).unwrap();
        std::fs::write(backups.join("backup.zip"), "PK").unwrap();

        let later = SystemTime::now() + Duration::from_secs(7 * 60 * 60);
        assert_eq!(
            remove_stale_in(tmp.path(), is_old_hub_tmp_name, is_old_hub_tmp, later),
            3
        );
        assert!(dated.join("photo.jpg").exists());
        assert!(upper.exists() && empty.exists() && backups.join("backup.zip").exists());
        assert!(!hub_build.exists() && !hub_download.exists());
    }

    #[test]
    fn interrupted_downloads_are_cleaned_up_whatever_their_age() {
        let tmp = tempfile::tempdir().unwrap();
        let song = tmp.path().join("Pop").join("Song");
        std::fs::create_dir_all(&song).unwrap();
        // A partial download, a replaced file whose replacement arrived, and one whose
        // replacement never did
        std::fs::write(song.join("song.ogg.hubpart"), "half").unwrap();
        std::fs::write(song.join("song.tja"), "new").unwrap();
        std::fs::write(song.join("song.tja.hubold"), "old").unwrap();
        std::fs::write(song.join("jacket.png.hubold"), "original").unwrap();
        std::fs::write(song.join("notes.part"), "the user's").unwrap();
        // a chart being written when the run ended
        std::fs::write(song.join("song.tja.4321-7.tmp"), "half").unwrap();

        // Written after this run started: a download under way
        let hour_ago = SystemTime::now() - Duration::from_secs(60 * 60);
        assert_eq!(
            clean_stale_downloads(tmp.path(), hour_ago),
            Sweep {
                cleaned: 0,
                complete: true
            }
        );
        // Written before it, a moment ago: left by the run that ended
        let started = SystemTime::now() + Duration::from_secs(1);
        assert_eq!(
            clean_stale_downloads(tmp.path(), started),
            Sweep {
                cleaned: 4,
                complete: true
            }
        );
        // A tree that is not there has nothing to sweep
        assert!(clean_stale_downloads(&tmp.path().join("absent"), started).complete);

        let mut names: Vec<String> = std::fs::read_dir(&song)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        assert_eq!(names, ["jacket.png", "notes.part", "song.tja"]);
        assert_eq!(std::fs::read_to_string(song.join("song.tja")).unwrap(), "new");
        assert_eq!(std::fs::read_to_string(song.join("jacket.png")).unwrap(), "original");
    }

    #[test]
    fn a_damaged_roots_file_is_never_written_over() {
        let tmp = tempfile::tempdir().unwrap();
        let file = tmp.path().join(INSTANCE_ROOTS);
        let (a, b) = (tmp.path().join("A"), tmp.path().join("B"));
        // No file yet: one is written, then added to, once per folder
        add_root_in(&file, &a).unwrap();
        add_root_in(&file, &b).unwrap();
        add_root_in(&file, &a).unwrap();
        assert_eq!(read_instances(&file), Some(vec![a.clone(), b]));
        // Damaged: refused, and left as it is
        std::fs::write(&file, "{ cut short").unwrap();
        assert!(add_root_in(&file, &a).is_err());
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "{ cut short");
    }

    #[test]
    fn only_the_hub_songs_folders_take_library_commands() {
        let (guard, _hub) = test_guard();
        let tmp = tempfile::tempdir().unwrap();
        let instance = tmp.path().join("Game");
        let build = tmp.path().join("Build").join("s").join("OpenTaiko");
        for dir in [instance.join("Songs"), build.clone()] {
            std::fs::create_dir_all(dir).unwrap();
        }
        guard.allow_for_test(tmp.path());
        // Managed, but not a Songs folder of an instance: a build folder in particular
        assert!(guard.songs_dir(instance.join("Songs")).is_err());
        guard.register_for_test(&instance);
        assert!(guard.songs_dir(instance.join("Songs")).is_ok());
        assert!(guard.songs_dir(&instance).is_err());
        assert!(guard.songs_dir(&build).is_err());
        assert!(guard.songs_dir(guard.paths().global_songs().unwrap()).is_ok());
    }

    #[test]
    fn the_hub_temporary_folders_are_recognised_with_what_they_hold() {
        let (guard, _hub) = test_guard();
        let temp = TempBuildDir::new();
        assert!(guard.inside_hub_tmp(&temp.0));
        assert!(guard.inside_hub_tmp(&temp.0.join("s").join("OpenTaiko")));
        assert!(!guard.inside_hub_tmp(&std::env::temp_dir()));
        assert!(!guard.inside_hub_tmp(&std::env::temp_dir().join("elsewhere").join("x")));
        // and every path in them is managed
        assert!(guard.checked(temp.0.join("s")).is_ok());
    }

    #[test]
    fn a_save_is_read_as_text() {
        assert_eq!(
            save_text(b"\xEF\xBB\xBF{\"format\":\"optk-save\"}"),
            "{\"format\":\"optk-save\"}"
        );
        assert_eq!(save_text(b"{\"n\":\"\xFF\"}"), "{\"n\":\"\u{FFFD}\"}");
    }

    #[test]
    fn instance_paths_are_read_from_the_registry() {
        let tmp = tempfile::tempdir().unwrap();
        let registry = tmp.path().join(INSTANCE_LIST);
        let abs = tmp.path().join("Game");
        let json = serde_json::json!({
            "version": 1,
            "instances": [ { "path": abs }, { "path": "relative/one" }, { "name": "no path" } ]
        });
        std::fs::write(&registry, json.to_string()).unwrap();
        assert_eq!(read_instances(&registry), Some(vec![abs]));
        assert_eq!(read_instances(&tmp.path().join("absent.json")), None);
    }

    #[test]
    fn the_instance_list_never_adds_an_instance_folder() {
        let tmp = tempfile::tempdir().unwrap();
        let file = tmp.path().join("data").join(INSTANCE_ROOTS);
        let (a, b, c) = (tmp.path().join("A"), tmp.path().join("B"), tmp.path().join("C"));
        for dir in [&a, &b, &c] {
            std::fs::create_dir_all(dir).unwrap();
        }

        // The first start takes over the folders of the instance list that `seedable`
        // accepts, and records them
        let seedable = |dir: &Path| dir == a || dir == b;
        let page = [a.clone(), b.clone(), tmp.path().to_path_buf()];
        assert_eq!(load_roots(&file, Some(&page), seedable), vec![a.clone(), b.clone()]);
        assert_eq!(read_instances(&file), Some(vec![a.clone(), b.clone()]));

        // Later, a folder only the instance list names is not allowed, and one the instance
        // list dropped (a detached instance) is not allowed this session but kept on file
        let page = [a.clone(), c.clone(), tmp.path().to_path_buf()];
        assert_eq!(load_roots(&file, Some(&page), |_: &Path| true), vec![a.clone()]);
        assert_eq!(read_instances(&file), Some(vec![a.clone(), b.clone()]));

        // An instance list that cannot be read hides nothing the Hub recorded
        assert_eq!(load_roots(&file, None, |_: &Path| true), vec![a, b]);
    }

    #[test]
    fn a_folder_not_reachable_at_the_first_start_is_taken_over_once_found() {
        let tmp = tempfile::tempdir().unwrap();
        let file = tmp.path().join("data").join(INSTANCE_ROOTS);
        let (here, usb) = (tmp.path().join("Here"), tmp.path().join("Usb").join("OpenTaiko"));
        std::fs::create_dir_all(&here).unwrap();
        let page = [here.clone(), usb.clone()];
        assert_eq!(load_roots(&file, Some(&page), |_: &Path| true), vec![here.clone()]);
        assert_eq!(read_pending(&file), vec![usb.clone()]);

        // Still away: nothing changes
        assert_eq!(load_roots(&file, Some(&page), |_: &Path| true), vec![here.clone()]);
        // Found, and holding the game
        std::fs::create_dir_all(&usb).unwrap();
        assert_eq!(
            load_roots(&file, Some(&page), |_: &Path| true),
            vec![here.clone(), usb.clone()]
        );
        assert!(read_pending(&file).is_empty());
        // Found but not an instance: dropped, never taken over
        let file2 = tmp.path().join("data2").join(INSTANCE_ROOTS);
        let other = tmp.path().join("Other");
        load_roots(&file2, Some(std::slice::from_ref(&other)), |_: &Path| true);
        std::fs::create_dir_all(&other).unwrap();
        assert!(load_roots(&file2, Some(&[other]), |_: &Path| false).is_empty());
        assert!(read_pending(&file2).is_empty());
    }

    #[test]
    fn only_a_folder_that_looks_like_an_instance_is_taken_over() {
        let (guard, _hub) = test_guard();
        let paths = guard.paths();
        let tmp = tempfile::tempdir().unwrap();
        let game = tmp.path().join("Games").join("OpenTaiko");
        let settings_only = tmp.path().join("Old");
        let anything = tmp.path().join("Desktop").join("x");
        for dir in [&game, &settings_only, &anything] {
            std::fs::create_dir_all(dir).unwrap();
        }
        std::fs::write(
            game.join(if cfg!(windows) { "OpenTaiko.exe" } else { "OpenTaiko" }),
            "game",
        )
        .unwrap();
        std::fs::write(settings_only.join("Config.ini"), "[System]").unwrap();
        assert!(seedable(paths, &game));
        // Many programs keep a Config.ini: not enough to be taken for a game folder
        assert!(!seedable(paths, &settings_only));
        assert!(!seedable(paths, &anything));
        assert!(!seedable(paths, &tmp.path().join("missing")));
        // An instance folder the Hub made in its own folder, empty while its install waits
        let root = paths.hub_root.clone().unwrap();
        assert!(seedable(
            paths,
            &root.join("OpenTaiko-0f8fad5b-d9cb-469f-a165-70867728950e")
        ));
        assert!(!seedable(paths, &root.join("Songs")));
    }

    #[test]
    fn a_picked_folder_holding_the_hub_is_never_an_instance() {
        let (guard, _hub) = test_guard();
        let root = guard.paths().hub_root.clone().unwrap();
        std::fs::create_dir_all(root.join("Songs")).unwrap();
        assert!(guard.attach_instance_dir(&root).is_err());
        assert!(guard.attach_instance_dir(root.parent().unwrap()).is_err());
        let game = tempfile::tempdir().unwrap();
        assert_eq!(guard.attach_instance_dir(game.path()).unwrap(), game.path());
        assert!(guard.instance_dir(game.path()).is_ok());
        // and on later starts
        assert_eq!(
            read_instances(&guard.paths().roots_file().unwrap()),
            Some(vec![game.path().to_path_buf()])
        );
    }

    #[tokio::test]
    async fn a_new_instance_folder_is_made_in_the_hub_folder() {
        let (guard, _hub) = test_guard();
        let dir = guard.create_instance_dir().await.unwrap();
        assert!(dir.is_dir());
        assert_eq!(dir.parent(), guard.paths().hub_root.as_deref());
        assert!(guard.instance_dir(&dir).is_ok());
        // a name later starts take over
        assert!(seedable(guard.paths(), &dir));
    }

    #[test]
    fn the_private_folder_is_beside_the_app_folder() {
        let local = Path::new("/home/u/.local/share/com.opentaiko.hub");
        assert_eq!(
            private_dir_for(local),
            Some(PathBuf::from("/home/u/.local/share/com.opentaiko.hub.private"))
        );
        assert_eq!(
            roots_file_for(local),
            Some(PathBuf::from("/home/u/.local/share/com.opentaiko.hub.private").join(INSTANCE_ROOTS))
        );
    }

    #[test]
    fn only_a_run_that_did_not_end_normally_asks_for_a_deep_sweep() {
        let tmp = tempfile::tempdir().unwrap();
        let file = tmp.path().join("data").join(SESSION_FILE);
        // The first run of a version that records sessions: nothing says how the last ended
        assert!(begin_session_in(&file));
        // Still "running": that run never ended normally
        assert!(begin_session_in(&file));
        // An exit with a sweep still owed, or after a close that cut work off, is not a
        // normal one: the next start sweeps
        end_session_in(&file, true);
        assert!(begin_session_in(&file));
        end_session_in(&file, false);
        assert!(!begin_session_in(&file));
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "running");
    }

    #[test]
    fn an_unreadable_list_records_nothing() {
        let tmp = tempfile::tempdir().unwrap();
        let file = tmp.path().join("data").join(INSTANCE_ROOTS);
        // No instance list to take over: nothing is recorded, so a later start still can
        assert!(load_roots(&file, None, |_: &Path| true).is_empty());
        assert!(!file.exists());

        // A damaged record allows nothing and is left for the user to look at
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(&file, "{ not json").unwrap();
        assert!(load_roots(&file, Some(&[tmp.path().join("A")]), |_: &Path| true).is_empty());
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "{ not json");
    }

    #[test]
    fn the_instance_list_falls_back_on_its_copy() {
        let tmp = tempfile::tempdir().unwrap();
        let game = tmp.path().join("Game");
        let list = serde_json::json!({ "instances": [ { "path": game } ] }).to_string();
        std::fs::write(tmp.path().join("instances.json.bak"), &list).unwrap();
        assert!(listed_instances(&tmp.path().join("absent")).is_none());

        std::fs::write(tmp.path().join(INSTANCE_LIST), "{ cut short").unwrap();
        assert_eq!(listed_instances(tmp.path()), Some(vec![game.clone()]));
        std::fs::write(tmp.path().join(INSTANCE_LIST), list.replace("Game", "Other")).unwrap();
        assert_eq!(listed_instances(tmp.path()), Some(vec![tmp.path().join("Other")]));
    }

    #[test]
    fn only_folders_the_hub_named_are_its_temporary_ones() {
        let (guard, _hub) = test_guard();
        let temp = std::env::temp_dir();
        assert!(guard.is_hub_tmp_dir(&temp.join("otk-1a2b3c4d")));
        assert!(!guard.is_hub_tmp_dir(&temp.join("1a2b3c4d")));
        assert!(!guard.is_hub_tmp_dir(&temp.join("otk-1a2b3c4d").join("x")));
        let root = guard.paths().hub_root.clone().unwrap();
        assert!(guard.is_hub_tmp_dir(&root.join("tmp").join("0f8fad5b-d9cb-469f-a165-70867728950e")));
        assert!(guard.is_hub_tmp_dir(&root.join("tmp").join("1a2b3c4d")));
        assert!(!guard.is_hub_tmp_dir(&root.join("tmp").join("mine")));
        assert!(!guard.is_hub_tmp_dir(&root.join("OpenTaiko")));
    }

    #[tokio::test]
    async fn a_picked_save_is_read_when_small_enough() {
        let tmp = tempfile::tempdir().unwrap();
        let save = tmp.path().join("mine.optksave");
        std::fs::write(&save, b"\xEF\xBB\xBF{}").unwrap();
        assert_eq!(read_save_file(save).await.unwrap(), "{}");
        let big = tmp.path().join("big.json");
        std::fs::File::create(&big).unwrap().set_len(MAX_SAVE_FILE + 1).unwrap();
        assert!(read_save_file(big).await.is_err());
    }

    #[test]
    fn a_folder_holding_a_protected_one_is_told_apart() {
        let tmp = tempfile::tempdir().unwrap();
        let inner = tmp.path().join("Hub").join("Songs");
        std::fs::create_dir_all(&inner).unwrap();
        assert!(holds(tmp.path(), &inner));
        assert!(holds(&inner, &inner));
        assert!(!holds(&inner, tmp.path()));
        assert!(!holds(&tmp.path().join("Hu"), &inner));
        assert!(same_path(&inner, &tmp.path().join("Hub").join("Songs").join(".")));
    }
}
