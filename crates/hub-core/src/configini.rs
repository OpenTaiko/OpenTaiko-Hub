// Config.ini link to the shared Songs folder
// game reads Config.ini as Shift_JIS: all reads and writes here use it
use encoding_rs::SHIFT_JIS;
use std::path::{Component, Path, PathBuf};

use crate::writes::write_atomic;

fn normalize_for_compare(path: &str) -> String {
    let normalized = path.trim().replace('\\', "/");
    let normalized = normalized.trim_end_matches('/').to_string();
    if cfg!(windows) {
        normalized.to_lowercase()
    } else {
        normalized
    }
}

fn fits_shift_jis(text: &str) -> bool {
    !SHIFT_JIS.encode(text).2
}

/// Resolves `..` and `.` from the text alone, without touching the disk.
fn lexical_normalize(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for part in path.components() {
        match part {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            other => out.push(other),
        }
    }
    out
}

fn same_component(a: &Component, b: &Component) -> bool {
    let (a, b) = (a.as_os_str().to_string_lossy(), b.as_os_str().to_string_lossy());
    if cfg!(windows) {
        a.eq_ignore_ascii_case(&b)
    } else {
        a == b
    }
}

/// `to` written relative to `from_dir`, or None when they share no root (two
/// Windows drives) or either is not absolute.
fn relative_path(from_dir: &Path, to: &Path) -> Option<PathBuf> {
    if !from_dir.is_absolute() || !to.is_absolute() {
        return None;
    }
    let from_norm = lexical_normalize(from_dir);
    let to_norm = lexical_normalize(to);
    let from: Vec<Component> = from_norm.components().collect();
    let to: Vec<Component> = to_norm.components().collect();
    // Both must start from the same root: the same drive on Windows, "/" elsewhere
    let root_len = |parts: &[Component]| {
        parts
            .iter()
            .take_while(|p| matches!(p, Component::Prefix(_) | Component::RootDir))
            .count()
    };
    let root = root_len(&from);
    if root == 0 || root_len(&to) != root || !from[..root].iter().zip(&to[..root]).all(|(a, b)| same_component(a, b)) {
        return None;
    }
    let common = from.iter().zip(&to).take_while(|(a, b)| same_component(a, b)).count();
    let mut out = PathBuf::new();
    for _ in common..from.len() {
        out.push("..");
    }
    for part in &to[common..] {
        out.push(part);
    }
    Some(out)
}

/// What a TJAPath entry points to, however it is written. Relative entries are relative to the
/// game's folder, as the game reads them.
fn entry_key(instance_dir: &Path, entry: &str) -> String {
    let path = Path::new(entry.trim());
    let resolved = if path.is_absolute() {
        lexical_normalize(path)
    } else {
        lexical_normalize(&instance_dir.join(path))
    };
    normalize_for_compare(&resolved.to_string_lossy())
}

/// How `songs` is written in the TJAPath of the game in `instance_dir`: in full, or relative to
/// the game's folder when Shift_JIS cannot store the full path. None when neither fits.
fn songs_entry(instance_dir: &Path, songs: &str) -> Option<String> {
    let sep = std::path::MAIN_SEPARATOR;
    let trimmed = songs.trim_end_matches(['/', '\\']);
    let absolute = format!("{}{}", trimmed, sep);
    if fits_shift_jis(&absolute) {
        return Some(absolute);
    }
    let relative = format!(
        "{}{}",
        relative_path(instance_dir, Path::new(trimmed))?.to_string_lossy(),
        sep
    );
    fits_shift_jis(&relative).then_some(relative)
}

const KEY: &str = "TJAPath=";

/// The lines of `Config.ini`; `None` when there is no such file.
fn read_ini(path: &Path) -> Result<Option<Vec<String>>, String> {
    if !path.is_file() {
        return Ok(None);
    }
    let bytes = std::fs::read(path).map_err(|e| format!("Failed to read Config.ini: {}", e))?;
    let (text, _, _) = SHIFT_JIS.decode(&bytes);
    Ok(Some(text.replace("\r\n", "\n").split('\n').map(String::from).collect()))
}

fn write_ini(path: &Path, lines: &[String]) -> Result<(), String> {
    write_atomic(path, &SHIFT_JIS.encode(&lines.join("\r\n")).0)
}

/// The TJAPath line, and its entries.
fn find_entries(lines: &[String]) -> Option<(usize, Vec<String>)> {
    let index = lines.iter().position(|line| line.trim_start().starts_with(KEY))?;
    let entries = lines[index].trim_start()[KEY.len()..]
        .split(';')
        .map(|entry| entry.trim().to_string())
        .filter(|entry| !entry.is_empty())
        .collect();
    Some((index, entries))
}

/// Replaces the TJAPath entry naming `old` with `new`, however the entry was written. Returns
/// whether anything changed.
pub(crate) fn repoint_songs_entry(instance_dir: &Path, old: &Path, new: &Path) -> Result<bool, String> {
    let ini_path = instance_dir.join("Config.ini");
    let Some(mut lines) = read_ini(&ini_path)? else {
        return Ok(false);
    };
    let Some((index, mut entries)) = find_entries(&lines) else {
        return Ok(false);
    };
    let old_key = entry_key(instance_dir, &old.to_string_lossy());
    let mut named: Vec<&mut String> = entries
        .iter_mut()
        .filter(|entry| entry_key(instance_dir, entry) == old_key)
        .collect();
    if named.is_empty() {
        return Ok(false);
    }
    let replacement = songs_entry(instance_dir, &new.to_string_lossy())
        .ok_or_else(|| format!("{} cannot be stored in Config.ini (Shift_JIS)", new.display()))?;
    for entry in &mut named {
        entry.clone_from(&replacement);
    }
    lines[index] = format!("{KEY}{}", entries.join(";"));
    write_ini(&ini_path, &lines)?;
    Ok(true)
}

/// Ensures `[System] TJAPath` in the instance's `Config.ini` names the shared Songs folder,
/// after the entries already there. Without `include_local` the default local `Songs` entry
/// is removed; custom paths are kept. Returns the resulting value.
// an error naming Shift_JIS (`Error::is_songs_path_unstorable`) is one the user can act on
pub async fn ensure_config_tjapath(
    guard: &crate::guard::Guard,
    instance_dir: &Path,
    include_local: bool,
) -> crate::Result<String> {
    let dir = guard.instance_dir(instance_dir)?;
    let songs = guard.paths().require_root()?.join("Songs");
    crate::library::blocking(move || write_tjapath(&dir, &songs.to_string_lossy(), include_local)).await
}

/// A TJAPath entry is one of a `;`-separated list on one line.
fn fits_one_entry(path: &str) -> bool {
    !path.chars().any(|c| c == ';' || c.is_control())
}

fn write_tjapath(dir: &Path, songs: &str, include_local: bool) -> Result<String, String> {
    if !dir.is_dir() {
        return Err(format!("Instance folder not found: {}", dir.display()));
    }
    if !fits_one_entry(songs) {
        return Err(format!("The songs path cannot be written into Config.ini: {songs}"));
    }
    let global_entry = songs_entry(dir, songs).ok_or_else(|| {
        format!("The songs path contains characters that cannot be stored in Config.ini (Shift_JIS): {songs}")
    })?;
    let local_entry = format!("Songs{}", std::path::MAIN_SEPARATOR);

    let ini_path = dir.join("Config.ini");
    let mut lines = read_ini(&ini_path)?.unwrap_or_else(|| vec!["[System]".to_string()]);
    let value = if let Some((index, mut entries)) = find_entries(&lines) {
        let before = entries.len();
        if !include_local {
            let local = normalize_for_compare(&local_entry);
            entries.retain(|entry| normalize_for_compare(entry) != local);
        }
        let global_key = entry_key(dir, &global_entry);
        let listed = entries.iter().any(|entry| entry_key(dir, entry) == global_key);
        if listed && entries.len() == before {
            // the user's file is left untouched
            return Ok(entries.join(";"));
        }
        if !listed {
            entries.push(global_entry);
        }
        let value = entries.join(";");
        lines[index] = format!("{KEY}{value}");
        value
    } else {
        let value = if include_local {
            format!("{local_entry};{global_entry}")
        } else {
            global_entry
        };
        let system = lines
            .iter()
            .position(|line| line.trim() == "[System]")
            .unwrap_or_else(|| {
                lines.push("[System]".to_string());
                lines.len() - 1
            });
        lines.insert(system + 1, format!("{KEY}{value}"));
        value
    };
    write_ini(&ini_path, &lines)?;
    Ok(value)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn creates_config_with_local_and_global_paths() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        let sep = std::path::MAIN_SEPARATOR;

        let value = write_tjapath(dir, "D:/Global/Songs", true).unwrap();
        assert_eq!(value, format!("Songs{sep};D:/Global/Songs{sep}"));

        let bytes = std::fs::read(tmp.path().join("Config.ini")).unwrap();
        let (text, _, _) = SHIFT_JIS.decode(&bytes);
        assert!(text.contains("[System]"));
        assert!(text.contains(&format!("TJAPath=Songs{sep};D:/Global/Songs{sep}")));
    }

    #[test]
    fn is_idempotent_and_preserves_existing_entries() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();

        // Existing Shift_JIS Config.ini with a comment, another key, and a custom path
        let original = "[System]\r\n; 譜面フォルダ\r\nTJAPath=Songs\\;E:\\custom\\\r\nFullScreen=0\r\n";
        let (encoded, _, _) = SHIFT_JIS.encode(original);
        std::fs::write(tmp.path().join("Config.ini"), &encoded).unwrap();

        let first = write_tjapath(dir, "D:/Global/Songs", true).unwrap();
        let second = write_tjapath(dir, "D:/Global/Songs", true).unwrap();
        assert_eq!(first, second, "second call must not change the value");
        assert_eq!(first.matches("D:/Global/Songs").count(), 1, "no duplicate entries");

        let bytes = std::fs::read(tmp.path().join("Config.ini")).unwrap();
        let (text, _, _) = SHIFT_JIS.decode(&bytes);
        assert!(text.contains("; 譜面フォルダ"), "comments must survive the rewrite");
        assert!(text.contains("E:\\custom\\"), "existing custom paths must survive");
        assert!(text.contains("FullScreen=0"), "other keys must survive");
    }

    #[test]
    fn a_path_that_would_add_an_entry_or_a_line_is_refused() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        for songs in [
            "D:/Songs\r\nSkinPath=\\\\host\\share",
            "D:/a;\\\\host\\share",
            "D:/a\tb",
        ] {
            assert!(write_tjapath(dir, songs, true).is_err(), "{songs:?}");
        }
        assert!(!tmp.path().join("Config.ini").exists());
    }

    #[test]
    fn rejects_paths_not_representable_in_shift_jis() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        // é is not representable in Shift_JIS
        assert!(write_tjapath(dir, "D:/Généreux/Songs", true).is_err());
    }

    #[test]
    fn experimental_mode_drops_local_songs_but_keeps_custom_paths() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        let sep = std::path::MAIN_SEPARATOR;

        // Fresh file: only the global path
        let value = write_tjapath(dir, "D:/Global/Songs", false).unwrap();
        assert_eq!(value, format!("D:/Global/Songs{sep}"));

        // Existing file with the bundled Songs entry and a custom path
        let original = "[System]\r\nTJAPath=Songs\\;E:\\custom\\\r\n";
        let (encoded, _, _) = SHIFT_JIS.encode(original);
        std::fs::write(tmp.path().join("Config.ini"), &encoded).unwrap();

        let value = write_tjapath(dir, "D:/Global/Songs", false).unwrap();
        assert!(
            !value.split(';').any(|e| e == "Songs\\" || e == "Songs/"),
            "local Songs must be removed"
        );
        assert!(value.contains("E:\\custom\\"), "custom paths must be kept");
        assert!(value.contains("D:/Global/Songs"), "global path must be present");

        // Idempotent
        let again = write_tjapath(dir, "D:/Global/Songs", false).unwrap();
        assert_eq!(value, again);
    }

    // Korean is not in Shift_JIS
    #[test]
    fn a_path_shift_jis_cannot_store_is_written_relative_to_the_game() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("문서");
        let instance = root.join("OpenTaiko-1");
        std::fs::create_dir_all(&instance).unwrap();
        let sep = std::path::MAIN_SEPARATOR;

        let songs = root.join("Songs").to_string_lossy().into_owned();
        let value = write_tjapath(&instance, &songs, false).unwrap();
        assert_eq!(value, format!("..{sep}Songs{sep}"));

        // Written again with the same folder, it is recognised and not added twice
        let again = write_tjapath(&instance, &songs, false).unwrap();
        assert_eq!(again, value);
    }

    #[test]
    fn an_entry_for_the_same_folder_written_differently_is_not_added_twice() {
        let tmp = tempfile::tempdir().unwrap();
        let instance = tmp.path().join("OpenTaiko-1");
        std::fs::create_dir_all(&instance).unwrap();
        let sep = std::path::MAIN_SEPARATOR;
        let ini = format!("[System]\r\nTJAPath=..{sep}Songs{sep}\r\n");
        std::fs::write(instance.join("Config.ini"), ini.as_bytes()).unwrap();

        let songs = tmp.path().join("Songs").to_string_lossy().into_owned();
        let value = write_tjapath(&instance, &songs, false).unwrap();
        assert_eq!(value, format!("..{sep}Songs{sep}"));
    }

    // a second name of the same file sees a write in place, not a replacement
    #[test]
    fn config_ini_is_replaced_whole() {
        let tmp = tempfile::tempdir().unwrap();
        let (ini, before) = (tmp.path().join("Config.ini"), tmp.path().join("before.ini"));
        let old = tmp.path().join("Old");
        std::fs::write(&ini, format!("[System]\r\nTJAPath={}\r\n", old.display())).unwrap();
        for step in ["link", "repoint"] {
            let _ = std::fs::remove_file(&before);
            std::fs::hard_link(&ini, &before).unwrap();
            let text = std::fs::read(&ini).unwrap();
            if step == "link" {
                write_tjapath(tmp.path(), "D:/Global/Songs", true).unwrap();
            } else {
                assert!(repoint_songs_entry(tmp.path(), &old, &tmp.path().join("New")).unwrap());
            }
            assert_ne!(std::fs::read(&ini).unwrap(), text, "{step}");
            assert_eq!(std::fs::read(&before).unwrap(), text, "{step}");
        }
    }

    #[test]
    fn a_relative_path_needs_a_shared_root() {
        let tmp = tempfile::tempdir().unwrap();
        let a = tmp.path().join("x").join("game");
        let b = tmp.path().join("Songs");
        let rel = relative_path(&a, &b).unwrap();
        assert_eq!(rel, Path::new("..").join("..").join("Songs"));
        assert!(relative_path(&a, Path::new("Songs")).is_none());
        #[cfg(windows)]
        assert!(relative_path(Path::new("C:\\Games\\x"), Path::new("D:\\Songs")).is_none());
    }
}
