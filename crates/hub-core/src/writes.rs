// hub file writes (settings, instances, saves)

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use crate::guard::{has_extension, Guard};
use crate::library::blocking;
use crate::Result;
use hub_model::types::HubOs;

pub(crate) const INSTANCE_LIST: &str = "instances.json";
pub(crate) const SAVES_DB: &str = "Saves.db3";
/// Copies of Saves.db3, in the instance folder.
const BACKUP_DIR: &str = "SavesBackup";
const KEEP_BACKUPS: usize = 20;

/// Unique temp name beside `path`.
fn temp_path(path: &Path) -> PathBuf {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let mut name = path.file_name().unwrap_or_default().to_os_string();
    // file systems stop at 255
    if name.len() > 200 {
        name = Path::new("long")
            .with_extension(path.extension().unwrap_or_default())
            .into();
    }
    name.push(format!(
        ".{}-{}.tmp",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    path.with_file_name(name)
}

/// True for a name `temp_path` gives: `<file>.<pid>-<n>.tmp`.
pub(crate) fn is_temp_name(name: &str) -> bool {
    let Some((file, id)) = name.strip_suffix(".tmp").and_then(|rest| rest.rsplit_once('.')) else {
        return false;
    };
    let Some((pid, n)) = id.split_once('-') else {
        return false;
    };
    (ATOMIC_FILES.contains(&file) || has_extension(Path::new(file), &ATOMIC_EXTENSIONS))
        && [pid, n]
            .iter()
            .all(|part| !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit()))
}

/// Files written by write_atomic; only their temps are removed.
const ATOMIC_FILES: [&str; 10] = [
    INSTANCE_LIST,
    "instances.json.bak",
    "settings.json",
    SAVES_DB,
    "version.json",
    "Config.ini",
    "box.def",
    crate::guard::INSTANCE_ROOTS,
    "session",
    "session-dev",
];
/// The same for charts and their images.
const ATOMIC_EXTENSIONS: [&str; 4] = ["tja", "png", "jpg", "webp"];

/// How old a temporary file of `write_atomic` must be before it is taken for a leftover.
const STALE_TEMP: std::time::Duration = std::time::Duration::from_secs(24 * 60 * 60);

/// Removes day-old write_atomic temps in `dir`.
pub fn remove_stale_temps(dir: &Path) {
    let Ok(entries) = fs::read_dir(dir) else { return };
    for entry in entries.flatten() {
        let path = entry.path();
        let leftover = entry.file_name().to_str().is_some_and(is_temp_name)
            && entry.file_type().is_ok_and(|t| t.is_file())
            && crate::download::older_than(&path, STALE_TEMP);
        if leftover {
            if let Err(e) = fs::remove_file(&path) {
                log::warn!("Could not remove {}: {}", path.display(), e);
            }
        }
    }
}

/// Write to a temp file, sync, rename over `path`, or over what it links to.
pub(crate) fn write_atomic(path: &Path, bytes: &[u8]) -> Result<(), String> {
    let linked = path.is_symlink().then(|| fs::canonicalize(path).ok()).flatten();
    let path = linked.as_deref().unwrap_or(path);
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("Could not create {}: {}", parent.display(), e))?;
    }
    let old = fs::metadata(path).ok().map(|meta| meta.permissions());
    // a rename would replace it on Linux and macOS
    if old.as_ref().is_some_and(fs::Permissions::readonly) {
        return Err(format!("Could not write {}: permission denied", path.display()));
    }
    let tmp = temp_path(path);
    let written = fs::File::create(&tmp)
        .and_then(|mut file| {
            #[cfg(unix)]
            if let Some(old) = old {
                // not possible on every file system
                let _ = file.set_permissions(old);
            }
            file.write_all(bytes)?;
            file.sync_all()
        })
        .and_then(|()| fs::rename(&tmp, path));
    written.map_err(|e| {
        let _ = fs::remove_file(&tmp);
        format!("Could not write {}: {}", path.display(), e)
    })
}

/// Writes the instance list into `config_dir`, keeping a copy of the previous one. Blocking.
pub(crate) fn write_instance_list(config_dir: &Path, contents: &str) -> Result<(), String> {
    let path = config_dir.join(INSTANCE_LIST);
    keep_backup(&path);
    write_atomic(&path, contents.as_bytes())
}

/// Where the previous instance list is kept.
pub(crate) fn backup_path(path: &Path) -> PathBuf {
    let mut name = path.file_name().unwrap_or_default().to_os_string();
    name.push(".bak");
    path.with_file_name(name)
}

/// Copy of a valid instance list as .bak.
fn keep_backup(path: &Path) {
    let Ok(text) = fs::read_to_string(path) else { return };
    if serde_json::from_str::<serde_json::Value>(&text).is_ok() {
        if let Err(e) = write_atomic(&backup_path(path), text.as_bytes()) {
            log::warn!("Could not keep a copy of {}: {}", path.display(), e);
        }
    }
}

/// Writes version.json into an instance folder. A failure is only logged.
// read when the game binary has no readable version; marks the folder as the Hub's
pub async fn write_version_json(guard: &Guard, instance_dir: &Path, version: Option<String>, build: HubOs) {
    let written = async {
        let dir = guard.instance_dir(instance_dir)?;
        let text = serde_json::json!({ "version": version, "build": build.as_str() }).to_string();
        blocking(move || write_atomic(&dir.join("version.json"), text.as_bytes())).await
    };
    if let Err(e) = written.await {
        log::error!("Failed to write version.json: {e}");
    }
}

/// Name of the copy of Saves.db3 taken before a change, in local time.
fn backup_name() -> String {
    let now = jiff::ZonedDateTime::now();
    format!("Saves-{}-{:03}.db3", now.strftime("%Y%m%d-%H%M%S"), now.millisecond())
}

/// `Saves-YYYYMMDD-HHMMSS-mmm.db3`, the name of a save backup.
fn is_backup_name(name: &str) -> bool {
    let Some(stamp) = name.strip_prefix("Saves-").and_then(|n| n.strip_suffix(".db3")) else {
        return false;
    };
    let parts: Vec<&str> = stamp.split('-').collect();
    parts.len() == 3
        && parts.iter().map(|p| p.len()).eq([8, 6, 3])
        && parts.iter().all(|p| p.bytes().all(|b| b.is_ascii_digit()))
}

/// Copies the current database aside, keeps the newest KEEP_BACKUPS copies, then replaces
/// the database. If the copy cannot be made, nothing is written.
fn replace_saves(instance: &Path, backup_name: &str, bytes: &[u8]) -> Result<(), String> {
    let db = instance.join(SAVES_DB);
    let backups = instance.join(BACKUP_DIR);
    fs::create_dir_all(&backups).map_err(|e| format!("Could not create {}: {}", backups.display(), e))?;
    fs::copy(&db, backups.join(backup_name)).map_err(|e| format!("Could not back up {}: {}", db.display(), e))?;

    // Names sort by date, so the oldest come first
    let mut names: Vec<String> = fs::read_dir(&backups)
        .map(|entries| {
            entries
                .flatten()
                .filter_map(|e| e.file_name().into_string().ok())
                .filter(|n| is_backup_name(n))
                .collect()
        })
        .unwrap_or_default();
    names.sort();
    for name in names.iter().take(names.len().saturating_sub(KEEP_BACKUPS)) {
        if let Err(e) = fs::remove_file(backups.join(name)) {
            log::warn!("Could not remove old save backup {}: {}", name, e);
        }
    }

    write_atomic(&db, bytes)
}

/// Replaces the Saves.db3 of the instance folder `dir` with `bytes`, keeping a copy of the
/// current one in SavesBackup. Refused while the game the Hub started there runs.
pub(crate) async fn write_saves(games: &crate::game::RunningGames, dir: PathBuf, bytes: Vec<u8>) -> Result<()> {
    if !bytes.starts_with(b"SQLite format 3\0") {
        return Err("The save database is not an SQLite database".into());
    }
    // the game writes its own copy back on exit
    if games.is_running(&dir) {
        return Err("OpenTaiko is running in this instance; close it before changing its saves".into());
    }
    blocking(move || replace_saves(&dir, &backup_name(), &bytes)).await
}

/// Writes an exported save (JSON) to the path the user chose in a save dialog.
pub async fn export_save(path: PathBuf, contents: String) -> Result<()> {
    blocking(move || write_atomic(&path, contents.as_bytes())).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_atomic_write_replaces_and_leaves_no_temporary_file() {
        let tmp = tempfile::tempdir().unwrap();
        let file = tmp.path().join("deep").join("a.json");
        write_atomic(&file, b"one").unwrap();
        write_atomic(&file, b"two").unwrap();
        assert_eq!(fs::read(&file).unwrap(), b"two");
        let names: Vec<_> = fs::read_dir(file.parent().unwrap())
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert_eq!(names, ["a.json"]);
    }

    #[test]
    fn writes_of_one_file_at_once_do_not_collide() {
        let tmp = tempfile::tempdir().unwrap();
        let file = tmp.path().join("instances.json");
        assert_ne!(temp_path(&file), temp_path(&file));
        let writers: Vec<_> = (0..8)
            .map(|i| {
                let file = file.clone();
                std::thread::spawn(move || write_atomic(&file, format!("{{\"n\":{i}}}").as_bytes()))
            })
            .collect();
        for writer in writers {
            // rename races may fail on windows; a missing temp file may not
            if let Err(e) = writer.join().unwrap() {
                assert!(!e.contains("(os error 2)"), "{e}");
            }
        }
        let text = fs::read_to_string(&file).unwrap();
        assert!(serde_json::from_str::<serde_json::Value>(&text).is_ok(), "{text}");
    }

    #[test]
    fn only_old_temporary_files_of_atomic_writes_are_removed() {
        let tmp = tempfile::tempdir().unwrap();
        let file = tmp.path().join("Saves.db3");
        let temp = temp_path(&file);
        assert!(is_temp_name(&temp.file_name().unwrap().to_string_lossy()));
        for name in [
            "Saves.db3",
            "notes.tmp",
            "Saves.db3.tmp",
            "Saves.db3.12-x.tmp",
            "a.1-2.tmp.bak",
            "mine.txt.12-3.tmp",
        ] {
            assert!(!is_temp_name(name), "{name}");
        }
        for name in ["song.TJA.12-3.tmp", "box.def.1-2.tmp", "default.png.1-2.tmp"] {
            assert!(is_temp_name(name), "{name}");
        }
        let left = tmp.path().join("Saves.db3.4321-7.tmp");
        for path in [&file, &temp, &left, &tmp.path().join("notes.tmp")] {
            fs::write(path, "x").unwrap();
        }
        let day_ago = std::time::SystemTime::now() - std::time::Duration::from_secs(25 * 60 * 60);
        for path in [&left, &file, &tmp.path().join("notes.tmp")] {
            fs::File::options()
                .write(true)
                .open(path)
                .unwrap()
                .set_modified(day_ago)
                .unwrap();
        }
        remove_stale_temps(tmp.path());
        // A recent one may belong to a write under way
        assert!(!left.exists() && temp.exists() && file.exists() && tmp.path().join("notes.tmp").exists());
    }

    #[tokio::test]
    async fn an_export_replaces_the_chosen_file_whole() {
        let tmp = tempfile::tempdir().unwrap();
        let file = tmp.path().join("mine.optksave");
        fs::write(&file, r#"{"old":true}"#).unwrap();
        export_save(file.clone(), r#"{"new":1}"#.into()).await.unwrap();
        assert_eq!(fs::read_to_string(&file).unwrap(), r#"{"new":1}"#);
        let names: Vec<_> = fs::read_dir(tmp.path())
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert_eq!(names, ["mine.optksave"]);
    }

    #[tokio::test]
    async fn only_an_sqlite_database_is_written_as_saves() {
        let tmp = tempfile::tempdir().unwrap();
        fs::write(tmp.path().join(SAVES_DB), "current").unwrap();
        for bytes in [&b"PK\x03\x04zip"[..], b"SQLite format 3", b""] {
            let games = crate::game::RunningGames::default();
            assert!(write_saves(&games, tmp.path().into(), bytes.into()).await.is_err());
        }
        assert_eq!(fs::read(tmp.path().join(SAVES_DB)).unwrap(), b"current");
    }

    #[cfg(unix)]
    #[test]
    fn a_replaced_file_keeps_its_permissions() {
        use std::os::unix::fs::PermissionsExt;
        let tmp = tempfile::tempdir().unwrap();
        let file = tmp.path().join("Config.ini");
        fs::write(&file, "old").unwrap();
        fs::set_permissions(&file, fs::Permissions::from_mode(0o660)).unwrap();
        write_atomic(&file, b"new").unwrap();
        assert_eq!(fs::metadata(&file).unwrap().permissions().mode() & 0o777, 0o660);
    }

    #[test]
    fn a_file_with_the_longest_name_is_written() {
        let tmp = tempfile::tempdir().unwrap();
        let file = tmp.path().join(format!("{}.tja", "a".repeat(251)));
        write_atomic(&file, b"one").unwrap();
        write_atomic(&file, b"two").unwrap();
        assert_eq!(fs::read(&file).unwrap(), b"two");
        assert!(is_temp_name(&temp_path(&file).file_name().unwrap().to_string_lossy()));
    }

    #[test]
    fn a_read_only_file_is_not_replaced() {
        let tmp = tempfile::tempdir().unwrap();
        let file = tmp.path().join("Config.ini");
        fs::write(&file, "old").unwrap();
        let writable = fs::metadata(&file).unwrap().permissions();
        let mut locked = writable.clone();
        locked.set_readonly(true);
        fs::set_permissions(&file, locked).unwrap();
        assert!(write_atomic(&file, b"new").is_err());
        assert_eq!(fs::read(&file).unwrap(), b"old");
        assert_eq!(fs::read_dir(tmp.path()).unwrap().count(), 1);
        fs::set_permissions(&file, writable).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn a_link_is_written_through() {
        let tmp = tempfile::tempdir().unwrap();
        let (file, link) = (tmp.path().join("real.ini"), tmp.path().join("Config.ini"));
        fs::write(&file, "old").unwrap();
        std::os::unix::fs::symlink(&file, &link).unwrap();
        write_atomic(&link, b"new").unwrap();
        assert!(link.is_symlink());
        assert_eq!(fs::read(&file).unwrap(), b"new");
    }

    #[test]
    fn only_a_readable_instance_list_is_kept_as_the_copy() {
        let tmp = tempfile::tempdir().unwrap();
        let list = tmp.path().join(INSTANCE_LIST);
        fs::write(&list, r#"{"instances":[]}"#).unwrap();
        keep_backup(&list);
        assert_eq!(fs::read_to_string(backup_path(&list)).unwrap(), r#"{"instances":[]}"#);
        // A broken list leaves the good copy alone
        fs::write(&list, r#"{"instances":["#).unwrap();
        keep_backup(&list);
        assert_eq!(fs::read_to_string(backup_path(&list)).unwrap(), r#"{"instances":[]}"#);
    }

    #[test]
    fn only_backup_names_the_hub_gives_are_accepted() {
        assert!(is_backup_name("Saves-20261019-142501-007.db3") && is_backup_name(&backup_name()));
        assert!(!is_backup_name("Saves-20261019-142501.db3"));
        assert!(!is_backup_name("Saves-2026101x-142501-007.db3"));
        assert!(!is_backup_name("../Saves-20261019-142501-007.db3"));
        assert!(!is_backup_name("Saves.db3"));
    }

    #[test]
    fn saves_are_backed_up_and_old_backups_pruned() {
        let tmp = tempfile::tempdir().unwrap();
        let backups = tmp.path().join(BACKUP_DIR);
        fs::create_dir_all(&backups).unwrap();
        for i in 0..KEEP_BACKUPS {
            fs::write(backups.join(format!("Saves-20250101-000000-{:03}.db3", i)), b"old").unwrap();
        }
        fs::write(backups.join("mine.txt"), b"kept").unwrap();
        fs::write(tmp.path().join(SAVES_DB), b"current").unwrap();

        replace_saves(tmp.path(), "Saves-20261019-142501-007.db3", b"new").unwrap();

        assert_eq!(fs::read(tmp.path().join(SAVES_DB)).unwrap(), b"new");
        assert_eq!(
            fs::read(backups.join("Saves-20261019-142501-007.db3")).unwrap(),
            b"current"
        );
        assert!(!backups.join("Saves-20250101-000000-000.db3").exists());
        assert!(backups.join("Saves-20250101-000000-001.db3").exists());
        assert!(backups.join("mine.txt").exists());
    }

    #[test]
    fn nothing_is_written_when_no_backup_can_be_made() {
        let tmp = tempfile::tempdir().unwrap();
        // No Saves.db3 to copy
        assert!(replace_saves(tmp.path(), "Saves-20261019-142501-007.db3", b"new").is_err());
        assert!(!tmp.path().join(SAVES_DB).exists());
    }
}
