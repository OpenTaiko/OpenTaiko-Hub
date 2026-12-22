// moving folders and finding song folders
use std::path::{Path, PathBuf};

use crate::guard::Guard;
use crate::jobs::Jobs;
use crate::library::blocking;

pub(crate) fn copy_dir_recursive(src: &Path, dest: &Path) -> Result<(), String> {
    std::fs::create_dir_all(dest).map_err(|e| format!("Failed to create {}: {}", dest.display(), e))?;
    for entry in std::fs::read_dir(src)
        .map_err(|e| format!("Failed to read {}: {}", src.display(), e))?
        .flatten()
    {
        let src_path = entry.path();
        let dest_path = dest.join(entry.file_name());
        let file_type = entry
            .file_type()
            .map_err(|e| format!("Failed to stat {}: {}", src_path.display(), e))?;
        if file_type.is_dir() {
            copy_dir_recursive(&src_path, &dest_path)?;
        } else if file_type.is_file() {
            std::fs::copy(&src_path, &dest_path)
                .map_err(|e| format!("Failed to copy {}: {}", src_path.display(), e))?;
        }
    }
    Ok(())
}

fn merge_move(src: &Path, dest: &Path) -> Result<(), String> {
    if src.is_dir() {
        if dest.is_file() {
            std::fs::remove_file(dest).map_err(|e| format!("Failed to remove {}: {}", dest.display(), e))?;
        }
        if !dest.exists() && std::fs::rename(src, dest).is_ok() {
            return Ok(());
        }
        std::fs::create_dir_all(dest).map_err(|e| format!("Failed to create {}: {}", dest.display(), e))?;
        for entry in std::fs::read_dir(src)
            .map_err(|e| format!("Failed to read {}: {}", src.display(), e))?
            .flatten()
        {
            merge_move(&entry.path(), &dest.join(entry.file_name()))?;
        }
        let _ = std::fs::remove_dir(src);
        Ok(())
    } else {
        if dest.exists() {
            std::fs::remove_file(dest).map_err(|e| format!("Failed to replace {}: {}", dest.display(), e))?;
        }
        if std::fs::rename(src, dest).is_ok() {
            return Ok(());
        }
        std::fs::copy(src, dest).map_err(|e| format!("Failed to copy {}: {}", src.display(), e))?;
        std::fs::remove_file(src).map_err(|e| format!("Failed to remove {}: {}", src.display(), e))?;
        Ok(())
    }
}

/// Moves the content of `src` into `dest` (merging into existing folders, replacing existing
/// files), then removes the emptied `src`.
pub(crate) async fn merge_move_dir(guard: &Guard, jobs: &Jobs, src: &Path, dest: &Path) -> crate::Result<()> {
    let (src, dest) = (guard.checked(src)?, guard.checked(dest)?);
    // cut off, an install would leave the instance half old, half new
    let _moving = jobs.in_flight();
    blocking(move || merge_move_dir_sync(&src, &dest)).await
}

/// Finds the song folders under `base`: folders directly holding a chart file
/// (scan::is_chart_file). They move as a whole.
// `base` itself is never one: a loose .tja in Songs would make the library one song
pub(crate) fn collect_song_dirs(base: &Path, out: &mut Vec<PathBuf>) {
    collect_song_dirs_from(base, base, out);
}

fn collect_song_dirs_from(dir: &Path, base: &Path, out: &mut Vec<PathBuf>) {
    let entries = match std::fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(_) => return,
    };
    let mut subdirs = Vec::new();
    let mut has_chart = false;
    for entry in entries.flatten() {
        let file_type = match entry.file_type() {
            Ok(t) => t,
            Err(_) => continue,
        };
        if file_type.is_dir() {
            subdirs.push(entry.path());
        } else if file_type.is_file() && crate::scan::is_chart_file(&entry.file_name().to_string_lossy().to_lowercase())
        {
            has_chart = true;
        }
    }
    if has_chart && dir != base {
        out.push(dir.to_path_buf());
        return;
    }
    for sub in subdirs {
        collect_song_dirs_from(&sub, base, out);
    }
}

fn merge_move_dir_sync(src: &Path, dest: &Path) -> Result<(), String> {
    if !src.is_dir() {
        return Err(format!("Source folder not found: {}", src.display()));
    }
    // it would be walked into as it is filled
    if crate::guard::resolve_existing(dest).starts_with(crate::guard::resolve_existing(src)) {
        return Err(format!("Refusing to move {} into itself", src.display()));
    }
    std::fs::create_dir_all(dest).map_err(|e| format!("Failed to create {}: {}", dest.display(), e))?;
    for entry in std::fs::read_dir(src)
        .map_err(|e| format!("Failed to read {}: {}", src.display(), e))?
        .flatten()
    {
        merge_move(&entry.path(), &dest.join(entry.file_name()))?;
    }
    let _ = std::fs::remove_dir(src);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn write(path: &Path, content: &str) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, content).unwrap();
    }

    #[test]
    fn merge_move_merges_and_replaces() {
        let tmp = tempfile::tempdir().unwrap();
        let src = tmp.path().join("src");
        let dest = tmp.path().join("dest");
        write(&src.join("a.txt"), "new-a");
        write(&src.join("sub/b.txt"), "new-b");
        write(&dest.join("a.txt"), "old-a");
        write(&dest.join("sub/keep.txt"), "keep");

        merge_move_dir_sync(&src, &dest).unwrap();

        assert_eq!(fs::read_to_string(dest.join("a.txt")).unwrap(), "new-a");
        assert_eq!(fs::read_to_string(dest.join("sub/b.txt")).unwrap(), "new-b");
        assert_eq!(fs::read_to_string(dest.join("sub/keep.txt")).unwrap(), "keep");
        assert!(!src.exists(), "source should be gone after the move");
    }

    #[test]
    fn a_folder_is_never_moved_into_itself() {
        let tmp = tempfile::tempdir().unwrap();
        let src = tmp.path().join("src");
        write(&src.join("a.txt"), "a");
        for dest in [src.clone(), src.join("sub"), src.join("sub").join("deeper")] {
            assert!(merge_move_dir_sync(&src, &dest).is_err());
        }
        assert_eq!(fs::read_to_string(src.join("a.txt")).unwrap(), "a");
        // A sibling that merely starts with the same letters is fine
        merge_move_dir_sync(&src, &tmp.path().join("src2")).unwrap();
    }
}
