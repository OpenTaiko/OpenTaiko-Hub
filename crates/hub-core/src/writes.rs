// hub file writes (settings, instances, saves)

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use crate::guard::Guard;
use crate::library::blocking;
use crate::Result;

/// The Hub's own files in the app config folder: the instance list and the preferences.
const SETTINGS_FILES: [&str; 2] = [INSTANCE_LIST, "settings.json"];

const SAVES_DB: &str = "Saves.db3";
/// Copies of Saves.db3 taken before each change, in the instance folder.
const BACKUP_DIR: &str = "SavesBackup";
const KEEP_BACKUPS: usize = 20;

/// Unique temp name beside `path`.
fn temp_path(path: &Path) -> PathBuf {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let mut name = path.file_name().unwrap_or_default().to_os_string();
    name.push(format!(
        ".{}-{}.tmp",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    path.with_file_name(name)
}

/// True for a name `temp_path` gives: `<file>.<pid>-<n>.tmp`.
fn is_temp_name(name: &str) -> bool {
    let Some((file, id)) = name.strip_suffix(".tmp").and_then(|rest| rest.rsplit_once('.')) else {
        return false;
    };
    let Some((pid, n)) = id.split_once('-') else {
        return false;
    };
    ATOMIC_FILES.contains(&file)
        && [pid, n]
            .iter()
            .all(|part| !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit()))
}

/// Files written by write_atomic; only their temps are removed.
const ATOMIC_FILES: [&str; 8] = [
    "instances.json",
    "instances.json.bak",
    "settings.json",
    "Saves.db3",
    "version.json",
    crate::guard::INSTANCE_ROOTS,
    "session",
    "session-dev",
];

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

/// Write to a temp file, sync, rename over `path`.
pub(crate) fn write_atomic(path: &Path, bytes: &[u8]) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("Could not create {}: {}", parent.display(), e))?;
    }
    let tmp = temp_path(path);
    let written = fs::File::create(&tmp)
        .and_then(|mut file| {
            file.write_all(bytes)?;
            file.sync_all()
        })
        .and_then(|()| fs::rename(&tmp, path));
    written.map_err(|e| {
        let _ = fs::remove_file(&tmp);
        format!("Could not write {}: {}", path.display(), e)
    })
}

/// Writes one of the Hub's settings files (the instance list, or the preferences) into
/// `config_dir`. Blocking: call it off the UI thread.
pub fn write_settings_file(config_dir: &Path, name: &str, contents: &str) -> Result<()> {
    if !SETTINGS_FILES.contains(&name) {
        return Err(format!("Refusing to write {}", name).into());
    }
    serde_json::from_str::<serde_json::Value>(contents).map_err(|e| format!("{} is not valid JSON: {}", name, e))?;
    let path = config_dir.join(name);
    if name == INSTANCE_LIST {
        keep_backup(&path);
    }
    Ok(write_atomic(&path, contents.as_bytes())?)
}

pub(crate) const INSTANCE_LIST: &str = "instances.json";

/// Where the previous instance list is kept.
fn backup_path(path: &Path) -> PathBuf {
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

/// version.json in an instance folder, which Hub versions before 0.2 read.
pub async fn write_version_json(
    guard: &Guard,
    instance_dir: &Path,
    version: Option<String>,
    build: String,
) -> Result<()> {
    let dir = guard.instance_dir(instance_dir)?;
    let text = serde_json::json!({ "version": version, "build": build }).to_string();
    Ok(blocking(move || write_atomic(&dir.join("version.json"), text.as_bytes())).await?)
}

/// `Saves-YYYYMMDD-HHMMSS-mmm.db3`, the name of a save backup.
pub fn is_backup_name(name: &str) -> bool {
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

/// Every SQLite database starts with these bytes.
const SQLITE_HEADER: &[u8] = b"SQLite format 3\0";

fn is_sqlite_database(bytes: &[u8]) -> bool {
    bytes.starts_with(SQLITE_HEADER)
}

/// Replaces an instance's Saves.db3 with `bytes`, keeping a copy of the current one as
/// `backup` in SavesBackup. Refused while the game the Hub started there runs.
pub async fn write_saves(
    guard: &Guard,
    games: &crate::game::RunningGames,
    instance_dir: &Path,
    backup: &str,
    bytes: Vec<u8>,
) -> Result<()> {
    if !is_backup_name(backup) {
        return Err("No valid backup name given".into());
    }
    if !is_sqlite_database(&bytes) {
        return Err("The save database is not an SQLite database".into());
    }
    let dir = guard.instance_dir(instance_dir)?;
    // The game would write its own copy back on exit, undoing this one
    if games.is_running(&dir) {
        return Err("OpenTaiko is running in this instance; close it before changing its saves".into());
    }
    let backup = backup.to_string();
    Ok(blocking(move || replace_saves(&dir, &backup, &bytes)).await?)
}

/// Writes an exported save (JSON) to the path the user chose in a save dialog.
pub async fn export_save(path: PathBuf, contents: String) -> Result<()> {
    serde_json::from_str::<serde_json::Value>(&contents)
        .map_err(|e| format!("The exported save is not valid JSON: {}", e))?;
    Ok(blocking(move || write_atomic(&path, contents.as_bytes())).await?)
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
        ] {
            assert!(!is_temp_name(name), "{name}");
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
        assert!(export_save(file.clone(), "{not json".into()).await.is_err());
        assert_eq!(fs::read_to_string(&file).unwrap(), r#"{"old":true}"#);
        export_save(file.clone(), r#"{"new":1}"#.into()).await.unwrap();
        assert_eq!(fs::read_to_string(&file).unwrap(), r#"{"new":1}"#);
        let names: Vec<_> = fs::read_dir(tmp.path())
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert_eq!(names, ["mine.optksave"]);
    }

    #[test]
    fn only_an_sqlite_database_is_written_as_saves() {
        assert!(is_sqlite_database(b"SQLite format 3\0\x10\x00rest"));
        assert!(!is_sqlite_database(b"PK\x03\x04zip"));
        assert!(!is_sqlite_database(b"SQLite format 3"));
        assert!(!is_sqlite_database(b""));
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
        assert!(is_backup_name("Saves-20261019-142501-007.db3"));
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
        // The oldest went, the newest stayed, and other files are left alone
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
