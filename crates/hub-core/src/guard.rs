// Which folders the Hub writes to, deletes in, or launches from.
//
// Every operation that writes, deletes or launches something checks its paths against
// the folders the Hub manages: the Hub root's Songs, tmp and OpenTaiko folders, the
// settings folder, the build folders it names, and its instances. A path read from a
// damaged instance list, a catalog or an archive cannot reach anything else.
//
// Which instance folders are the Hub's is decided by its own list in the private folder
// (instance-roots.json), written only when the Hub creates a folder or the user picks
// one. The instance list in the settings folder only narrows it down.

use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};

use crate::paths::HubPaths;
use crate::Result;

/// The instance list in the app config folder (instances.rs).
const INSTANCE_REGISTRY: &str = "instances.json";

/// Instance folders the Hub created, or the user picked, kept in the private folder in
/// the same shape as the instance list.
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

/// The instance folders a list names, or `None` when it is missing or cannot be read.
fn read_instances(registry: &Path) -> Option<Vec<PathBuf>> {
    let text = std::fs::read_to_string(registry).ok()?;
    let json = serde_json::from_str::<serde_json::Value>(&text).ok()?;
    Some(
        json.get("instances")
            .and_then(|list| list.as_array())
            .map(|list| {
                list.iter()
                    .filter_map(|inst| inst.get("path")?.as_str())
                    .map(PathBuf::from)
                    .filter(|p| p.is_absolute())
                    .collect()
            })
            .unwrap_or_default(),
    )
}

#[cfg(test)]
fn registered_instances(registry: &Path) -> Vec<PathBuf> {
    read_instances(registry).unwrap_or_default()
}

/// The instance list, or the copy writes.rs keeps of it when it cannot be read: the
/// instance registry falls back on that copy too.
fn listed_instances(config: &Path) -> Option<Vec<PathBuf>> {
    read_instances(&config.join(INSTANCE_REGISTRY))
        .or_else(|| read_instances(&config.join(format!("{INSTANCE_REGISTRY}.bak"))))
}

/// The folder holding the Hub's own records (the instance folders it allows, the session
/// state): `<app local data>.private`, beside the app local data folder rather than in it.
/// On macOS the app local data folder is the config folder.
pub(crate) fn private_dir_for(local_data: &Path) -> Option<PathBuf> {
    let name = local_data.file_name()?.to_string_lossy();
    Some(local_data.with_file_name(format!("{name}.private")))
}

/// Where the Hub keeps its list of instance folders, for `local_data`, the app local data
/// folder. Also used before the app starts, by the relocation of Linux and macOS data.
pub fn roots_file_for(local_data: &Path) -> Option<PathBuf> {
    private_dir_for(local_data).map(|dir| dir.join(INSTANCE_ROOTS))
}

/// Moves the Hub's own files from where earlier versions kept them, in the app local data
/// folder (`local_data`) and then in its `private` subfolder, into the private folder, and
/// removes the session files left there. Before anything reads them: the relocation of
/// Linux and macOS data rewrites the roots file, and rewrote the old one, which nothing
/// read any more, while the instances it had moved were refused.
pub fn move_into_private_dir(local_data: &Path) {
    let Some(new) = roots_file_for(local_data) else { return };
    let old_private = local_data.join("private");
    for old in [old_private.join(INSTANCE_ROOTS), local_data.join(INSTANCE_ROOTS)] {
        move_roots_file(Some(&old), &new);
    }
    for leftover in [
        old_private.join("session"),
        old_private.join("session-dev"),
        local_data.join("session"),
    ] {
        let _ = std::fs::remove_file(leftover);
    }
    // Only when empty
    let _ = std::fs::remove_dir(&old_private);
}

/// A folder of the instance list taken over on the first start of a Hub that keeps its
/// own: one the Hub made in its folder (`OpenTaiko-<uuid>`, or Hub 0.1's `OpenTaiko`), or
/// a folder that holds the game and could be attached. A `Config.ini` is not enough: many
/// programs keep one.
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
    let Ok(text) = std::fs::read_to_string(file) else {
        return Vec::new();
    };
    let Ok(json) = serde_json::from_str::<serde_json::Value>(&text) else {
        return Vec::new();
    };
    json.get("pending")
        .and_then(|list| list.as_array())
        .map(|list| {
            list.iter()
                .filter_map(|e| e.get("path")?.as_str())
                .map(PathBuf::from)
                .collect()
        })
        .unwrap_or_default()
}

/// The instance folders the Hub may use, of those `registered` (the instance list) names.
///
/// The first time, before the Hub kept a list of its own, the folders the instance list
/// names are taken over, those `seedable` accepts only. A folder that cannot be reached
/// then (on a drive not connected) is kept aside, and taken over once it is found holding
/// the game: it used to be dropped for good. An instance list that cannot be read takes
/// over nothing and is not recorded, so a later start can still take it over; recording
/// it as empty cut off every instance.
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
    // Detaching an instance only edits the instance list, so a folder it no longer names
    // is not allowed this session. Nothing is removed from the file: the instance list
    // cannot be relied on, for instance after a crash while it was being written.
    match registered {
        Some(registered) => saved
            .into_iter()
            .filter(|root| registered.iter().any(|r| same_path(r, root)))
            .collect(),
        None => saved,
    }
}

/// Moves the roots file from where it was kept before into the private folder. A file
/// that cannot be moved is copied, so its folders are not taken over again from the instance list.
fn move_roots_file(old: Option<&Path>, new: &Path) {
    let Some(old) = old.filter(|old| old.is_file() && !new.exists()) else {
        return;
    };
    let moved = new
        .parent()
        .map_or(Ok(()), std::fs::create_dir_all)
        .and_then(|()| std::fs::rename(old, new).or_else(|_| std::fs::copy(old, new).map(|_| ())));
    if let Err(e) = moved {
        log::warn!("Could not move {} to {}: {}", old.display(), new.display(), e);
    }
}

impl Guard {
    /// Reads the instance folders the Hub may use. Called once at startup, after the
    /// relocation (startup.rs).
    pub fn init(paths: HubPaths) -> Self {
        let mut roots = Vec::new();
        if let Some(file) = paths.roots_file() {
            move_into_private_dir(&paths.local_data_dir);
            let config = &paths.config_dir;
            // No list at all is a fresh install: recorded as no instances at once
            let listed = listed_instances(config);
            let fresh = listed.is_none()
                && ![INSTANCE_REGISTRY.to_string(), format!("{INSTANCE_REGISTRY}.bak")]
                    .iter()
                    .any(|name| config.join(name).exists());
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
        // Held from reading the file to writing it: an attach and a create at the same
        // time each wrote the file as they had read it, and one of the two folders was lost
        let mut roots = self.0.roots.lock().unwrap_or_else(|e| e.into_inner());
        add_root_in(&file, dir)?;
        if !roots.iter().any(|p| same_path(p, dir)) {
            roots.push(dir.to_path_buf());
        }
        Ok(())
    }
}

/// Records `dir` in the roots `file`. A damaged file is left as it is: read as empty, it
/// was written over with this one folder, and every instance it recorded was lost.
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
        // Compared outside the lock: comparing reads the disk, which an instance on a
        // network drive that went away can hold up for a long time
        let attached = self.instance_roots().iter().any(|root| same_path(root, &dir));
        if legacy || attached {
            Ok(dir)
        } else {
            Err(format!("{} is not one of the Hub's instances", dir.display()).into())
        }
    }

    /// A Songs folder the library operations may change: the Hub's shared library, or the
    /// Songs folder of one of its instances. A chart archive imported into a build folder
    /// would put its files where the compiler reads them.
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

    /// The source folder of an experimental build: `s` inside a build folder the Hub
    /// named, in its own tmp folder or in the system temp folder, holding the game's
    /// project.
    pub fn build_source_dir(&self, raw: impl AsRef<Path>) -> Result<PathBuf> {
        let src = self.checked(raw)?;
        let build = src.parent().filter(|_| src.file_name().is_some_and(|n| n == "s"));
        let name = build.and_then(|b| b.file_name()).and_then(|n| n.to_str()).unwrap_or("");
        let container = build.and_then(Path::parent);
        let in_hub_tmp = name.len() == 8
            && is_hex(name)
            && container.is_some_and(|c| self.root_spellings().iter().any(|root| same_path(&root.join("tmp"), c)));
        let in_system_temp = is_build_dir_name(name) && container.is_some_and(|c| same_path(&std::env::temp_dir(), c));
        if !(in_hub_tmp || in_system_temp) || !src.join("OpenTaiko").join("OpenTaiko.csproj").is_file() {
            return Err(format!("Refusing to build in {}", src.display()).into());
        }
        Ok(src)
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

    /// Creates the folder of a new instance in the Hub root and registers it. The name
    /// must look like one the Hub gives (`OpenTaiko-<uuid>`).
    pub async fn create_instance_dir(&self, folder_name: &str) -> Result<PathBuf> {
        if !folder_name.strip_prefix("OpenTaiko-").is_some_and(is_uuid) {
            return Err(format!("Refusing an unexpected instance name: {}", folder_name).into());
        }
        let dir = self.0.paths.require_root()?.join(folder_name);
        let guard = self.clone();
        Ok(crate::library::blocking(move || {
            std::fs::create_dir_all(&dir).map_err(|e| format!("Failed to create {}: {}", dir.display(), e))?;
            guard.remember_root(&dir)?;
            Ok(dir)
        })
        .await?)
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
    /// Extensions the dialog filter offers, and that a picked file must have.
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

fn has_extension(path: &Path, extensions: &[&str]) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| extensions.iter().any(|x| x.eq_ignore_ascii_case(e)))
}

/// Checks a file picked in a dialog: a name typed into the dialog is not held to its
/// filter.
pub fn check_picked(path: &Path, kind: PickKind) -> Result<PathBuf> {
    if has_extension(path, kind.extensions()) && path.is_file() {
        Ok(path.to_path_buf())
    } else {
        Err(format!("{} cannot be used here", path.display()).into())
    }
}

/// Exported saves are small; a larger file is not one.
const MAX_SAVE_FILE: u64 = 16 * 1024 * 1024;

/// Reads an exported save the user picked, as text.
pub async fn read_save_file(path: PathBuf) -> Result<String> {
    let path = check_picked(&path, PickKind::Save)?;
    Ok(crate::library::blocking(move || {
        let size = std::fs::metadata(&path)
            .map_err(|e| format!("Could not read {}: {}", path.display(), e))?
            .len();
        if size > MAX_SAVE_FILE {
            return Err(format!("{} is too large to be a save", path.display()));
        }
        let bytes = std::fs::read(&path).map_err(|e| format!("Could not read {}: {}", path.display(), e))?;
        Ok(save_text(&bytes))
    })
    .await?)
}

/// A save file's text: without a byte order mark, which editors add and JSON does not
/// allow, and with invalid bytes replaced rather than failing on an untranslated error.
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

fn is_hex(s: &str) -> bool {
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

/// What Hub 0.2 left in ~/Documents/tmp on Linux and macOS. That folder may be the user's
/// own, where a name alone also matched folders such as `20240101`, so a folder there must
/// also hold something of the Hub's (the archives it downloaded, an extracted release
/// `OpenTaiko…`, the folders of a build `s`, `p`, `b`) and nothing else. An empty folder,
/// or one holding only the user's own archives, used to pass.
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

/// Removes the folders of `dir` older than STALE_TMP that `name_ok` accepts and then
/// `content_ok`. The name is looked at first: the system temp folder holds thousands of
/// entries, and each used to be looked up on disk before its name was even read.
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

/// What a download left beside the files it was replacing (download.rs), when a crash,
/// a forced quit or a power cut stopped it: partial files, removed, and old files set
/// aside, put back when their replacement never arrived. Only files last changed
/// `before` (this run's start): anything later belongs to a download under way. Symbolic
/// links are not followed.
fn clean_stale_downloads(dir: &Path, before: SystemTime) -> Sweep {
    let Ok(entries) = std::fs::read_dir(dir) else {
        // A tree that is not there has nothing to sweep; one that cannot be read does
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
    // Not while a commit is moving files in this process: between its two renames, a file
    // set aside is not dated yet, and was taken for a leftover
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
        let outcome = if name.ends_with(crate::download::PART_SUFFIX) && stale() {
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

/// What a sweep of interrupted downloads did: how many files it cleaned up, and whether it
/// got through everything (a folder it could not read, a file it could not remove or put
/// back, and it did not).
#[derive(Debug, PartialEq)]
struct Sweep {
    cleaned: usize,
    complete: bool,
}

/// A download or build stopped by a crash, a forced quit or a power cut never reaches the
/// cleanup that removes its folder, and one such folder can hold a whole game build.
/// Anything older than the longest operation the Hub runs is one of those. The age check
/// leaves alone a folder a second Hub window may still be writing to, and the name check
/// matters on Linux and macOS, where `tmp` sits in ~/Documents and may be the user's own.
/// Downloads go straight into the library and the instances (`instances`), where what
/// such a download leaves is cleaned up as well. `old_tmp` is where Linux and macOS kept
/// tmp before the Hub had a folder of its own, which nothing would empty any more.
///
/// Downloads leave something behind only when the Hub did not end normally: the library
/// and every instance were otherwise walked file by file at every start, over twenty
/// thousand entries on a modest install, to find nothing. After such an end,
/// `deep_before` is this run's start, and what downloads left before it is cleaned up,
/// however recent: with the 6-hour rule of the temporary folders, a restart soon after a
/// crash found nothing old enough, and nothing ever swept again.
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
        // Only once everything was swept: a drive not connected, or a file held open, is
        // looked at again at the next start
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

/// Says, in the private folder, whether the Hub is running: "running" from start to exit,
/// "stopped" after a normal exit. A development build has its own: it shares the app's
/// folders with an installed Hub, and may run beside it.
const SESSION_FILE: &str = if cfg!(debug_assertions) {
    "session-dev"
} else {
    "session"
};

fn session_file(paths: &HubPaths) -> Option<PathBuf> {
    private_dir_for(&paths.local_data_dir).map(|dir| dir.join(SESSION_FILE))
}

/// Set while a sweep of what the previous run left is owed: until it has run to the end,
/// the session is not recorded as ended normally, so a close during it does not cancel it.
static SWEEP_OWED: AtomicBool = AtomicBool::new(false);

/// Set when closing cut work off (see jobs.rs): what it was writing may be left behind.
static CUT_OFF: AtomicBool = AtomicBool::new(false);

/// Records that closing stopped work under way, so the next start sweeps.
pub fn mark_cut_off() {
    CUT_OFF.store(true, Ordering::SeqCst);
}

impl Guard {
    /// Records that the Hub is running. True when the previous run did not end normally
    /// (a crash, a forced quit, a power cut, a close that cut work off), or when no run of
    /// this version recorded anything.
    pub fn begin_session(&self) -> bool {
        let unclean = session_file(&self.0.paths).is_none_or(|file| begin_session_in(&file));
        SWEEP_OWED.store(unclean, Ordering::SeqCst);
        unclean
    }

    /// Records the exit: a normal one, unless a sweep is still owed, closing cut work off,
    /// or work is still under way, in which case the session stays "running" and the next
    /// start sweeps. Called when the app exits, however it exits.
    ///
    /// A shutdown, a restart for updates, a logoff (Windows) or Cmd+Q (macOS) end the Hub
    /// without the close prompt, and were recorded as a normal exit while downloads ran,
    /// so what they left was never swept.
    pub fn end_session(&self, jobs: &crate::jobs::Jobs) {
        if let Some(file) = session_file(&self.0.paths) {
            let leftovers =
                SWEEP_OWED.load(Ordering::SeqCst) || CUT_OFF.load(Ordering::SeqCst) || jobs.work_under_way();
            end_session_in(&file, leftovers);
        }
    }

    /// The folders `writes::write_atomic` writes into: the settings folder, the private
    /// folder, and each instance (its save database and version.json).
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

/// A build folder in the system temp folder for a test, named as the Hub names them, at
/// random, and removed with the value even when the test fails: named after the process
/// and removed on its last line, one left by a failed run could fail a later one.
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
    fn only_the_source_folder_of_a_build_the_hub_named_is_built() {
        let (guard, _hub) = test_guard();
        let temp = TempBuildDir::new();
        let build = temp.0.clone();
        let project = build.join("s").join("OpenTaiko");
        std::fs::create_dir_all(&project).unwrap();
        let src = build.join("s");

        // No project in it yet
        assert!(guard.build_source_dir(&src).is_err());
        std::fs::write(project.join("OpenTaiko.csproj"), "<Project/>").unwrap();
        assert!(guard.build_source_dir(&src).is_ok());
        // Not the `s` folder itself
        assert!(guard.build_source_dir(&project).is_err());

        // The same layout in a folder the Hub did not name
        let other = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(other.path().join("s").join("OpenTaiko")).unwrap();
        std::fs::write(
            other.path().join("s").join("OpenTaiko").join("OpenTaiko.csproj"),
            "<Project/>",
        )
        .unwrap();
        guard.allow_for_test(other.path());
        assert!(guard.build_source_dir(other.path().join("s")).is_err());

        // A build folder in the Hub's own tmp
        let local = guard
            .paths()
            .hub_root
            .clone()
            .unwrap()
            .join("tmp")
            .join("1a2b3c4d")
            .join("s");
        std::fs::create_dir_all(local.join("OpenTaiko")).unwrap();
        std::fs::write(local.join("OpenTaiko").join("OpenTaiko.csproj"), "<Project/>").unwrap();
        assert!(guard.build_source_dir(&local).is_ok());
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

    // ~/Documents/tmp may be the user's own folder, where a name such as 20240101 is all
    // hexadecimal digits too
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
        // Empty, or holding only the user's own archives: these used to go too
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

    // A restart soon after a crash is the usual one: what the crash left is minutes old,
    // and a sweep requiring six hours found nothing, then never ran again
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
                cleaned: 3,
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
        assert_eq!(registered_instances(&file), vec![a.clone(), b]);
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
        let registry = tmp.path().join(INSTANCE_REGISTRY);
        let abs = tmp.path().join("Game");
        let json = serde_json::json!({
            "version": 1,
            "instances": [ { "path": abs }, { "path": "relative/one" }, { "name": "no path" } ]
        });
        std::fs::write(&registry, json.to_string()).unwrap();
        assert_eq!(registered_instances(&registry), vec![abs]);
        assert!(registered_instances(&tmp.path().join("absent.json")).is_empty());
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
        assert_eq!(registered_instances(&file), vec![a.clone(), b.clone()]);

        // Later, a folder only the instance list names is not allowed, and one the instance
        // list dropped (a detached instance) is not allowed this session but kept on file
        let page = [a.clone(), c.clone(), tmp.path().to_path_buf()];
        assert_eq!(load_roots(&file, Some(&page), |_: &Path| true), vec![a.clone()]);
        assert_eq!(registered_instances(&file), vec![a.clone(), b.clone()]);

        // An instance list that cannot be read hides nothing the Hub recorded
        assert_eq!(load_roots(&file, None, |_: &Path| true), vec![a, b]);
    }

    // An instance on a drive not connected at the first start used to be dropped for good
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

    // An instance list can name any folder, and the first start of a Hub keeping its own
    // list took over every one that held no protected folder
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
            registered_instances(&guard.paths().roots_file().unwrap()),
            vec![game.path().to_path_buf()]
        );
    }

    #[test]
    fn a_new_instance_folder_is_made_in_the_hub_folder() {
        let (guard, _hub) = test_guard();
        let runtime = tokio::runtime::Builder::new_current_thread().build().unwrap();
        assert!(runtime.block_on(guard.create_instance_dir("Elsewhere")).is_err());
        assert!(runtime
            .block_on(guard.create_instance_dir("OpenTaiko-../../x"))
            .is_err());
        let dir = runtime
            .block_on(guard.create_instance_dir("OpenTaiko-0f8fad5b-d9cb-469f-a165-70867728950e"))
            .unwrap();
        assert!(dir.is_dir());
        assert!(guard.instance_dir(&dir).is_ok());
    }

    // Beside the app local data folder, which on macOS is the config folder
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
    fn the_hub_files_move_from_both_earlier_places() {
        for earlier in ["", "private"] {
            let tmp = tempfile::tempdir().unwrap();
            let local = tmp.path().join("com.opentaiko.hub");
            std::fs::create_dir_all(local.join("private")).unwrap();
            std::fs::write(local.join(earlier).join(INSTANCE_ROOTS), "{}").unwrap();
            std::fs::write(local.join("private").join("session"), "running").unwrap();
            move_into_private_dir(&local);
            assert_eq!(
                std::fs::read_to_string(roots_file_for(&local).unwrap()).unwrap(),
                "{}",
                "{earlier}"
            );
            assert!(!local.join(earlier).join(INSTANCE_ROOTS).exists());
            assert!(!local.join("private").exists(), "the emptied folder goes");
        }
    }

    #[test]
    fn the_roots_file_moves_into_the_private_folder_once() {
        let tmp = tempfile::tempdir().unwrap();
        let (old, new) = (
            tmp.path().join(INSTANCE_ROOTS),
            tmp.path().join("private").join(INSTANCE_ROOTS),
        );
        std::fs::write(&old, r#"{"instances":[]}"#).unwrap();
        move_roots_file(Some(&old), &new);
        assert!(!old.exists());
        assert_eq!(std::fs::read_to_string(&new).unwrap(), r#"{"instances":[]}"#);
        // A file already in place is never replaced by an old one
        std::fs::write(&old, "old").unwrap();
        move_roots_file(Some(&old), &new);
        assert_eq!(std::fs::read_to_string(&new).unwrap(), r#"{"instances":[]}"#);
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
        std::fs::write(tmp.path().join(format!("{INSTANCE_REGISTRY}.bak")), &list).unwrap();
        assert!(listed_instances(&tmp.path().join("absent")).is_none());

        std::fs::write(tmp.path().join(INSTANCE_REGISTRY), "{ cut short").unwrap();
        assert_eq!(listed_instances(tmp.path()), Some(vec![game.clone()]));
        std::fs::write(tmp.path().join(INSTANCE_REGISTRY), list.replace("Game", "Other")).unwrap();
        assert_eq!(listed_instances(tmp.path()), Some(vec![tmp.path().join("Other")]));
    }

    #[test]
    fn only_folders_the_hub_named_hold_archives_to_extract() {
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

    #[test]
    fn a_picked_file_must_have_an_offered_extension() {
        let images = PickKind::Image.extensions();
        assert!(has_extension(Path::new("/a/jacket.PNG"), images));
        assert!(!has_extension(Path::new("/a/OpenTaiko.exe"), images));
        assert!(!has_extension(Path::new("/a/png"), images));

        let tmp = tempfile::tempdir().unwrap();
        let (jacket, program) = (tmp.path().join("jacket.png"), tmp.path().join("OpenTaiko.exe"));
        std::fs::write(&jacket, "x").unwrap();
        std::fs::write(&program, "x").unwrap();
        assert!(check_picked(&jacket, PickKind::Image).is_ok());
        assert!(check_picked(&program, PickKind::Image).is_err());
        assert!(check_picked(&jacket, PickKind::ChartArchive).is_err());
        assert!(check_picked(&tmp.path().join("missing.png"), PickKind::Image).is_err());
    }

    #[test]
    fn a_picked_save_is_read_when_small_enough() {
        let tmp = tempfile::tempdir().unwrap();
        let save = tmp.path().join("mine.optksave");
        std::fs::write(&save, b"\xEF\xBB\xBF{}").unwrap();
        let runtime = tokio::runtime::Builder::new_current_thread().build().unwrap();
        assert_eq!(runtime.block_on(read_save_file(save)).unwrap(), "{}");
        let big = tmp.path().join("big.json");
        std::fs::File::create(&big).unwrap().set_len(MAX_SAVE_FILE + 1).unwrap();
        assert!(runtime.block_on(read_save_file(big)).is_err());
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
