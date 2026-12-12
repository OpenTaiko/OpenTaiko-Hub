// Native filesystem operations: fast merge-moves for installing builds (rename first,
// copy+delete fallback for cross-device moves). Song-library migration lives in
// migrate.rs and reuses the shared helpers exposed here.
use std::path::{Path, PathBuf};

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

/// Moves the CONTENT of `src` into `dest` (merging into existing folders, replacing
/// existing files), then removes the emptied `src`.
///
/// Only what the Hub extracted or built in its own temporary folders is moved, so files
/// imported anywhere cannot be moved beside the game, or into a build. Into a build
/// folder, only the source archive just extracted goes, and its file list is kept for
/// `publish_game` to check the folder against.
pub async fn merge_move_dir(
    guard: &crate::guard::Guard,
    jobs: &crate::jobs::Jobs,
    src: &Path,
    dest: &Path,
) -> crate::Result<()> {
    // Both ends are written to: the source is emptied and removed
    let src_path = guard.checked(src)?;
    let dest_path = guard.checked(dest)?;
    if !guard.inside_hub_tmp(&src_path) {
        return Err(format!("Refusing to move {}: not a folder the Hub prepared", src.display()).into());
    }
    let into_build = guard.inside_hub_tmp(&dest_path);
    if into_build && !crate::download::take_extracted(&src_path) {
        return Err(format!(
            "Refusing to move {} into {}: not the source the Hub extracted",
            src.display(),
            dest.display()
        )
        .into());
    }
    // Cut off by a closing window, an install would leave the instance half old, half new
    let _moving = jobs.in_flight();
    let (src, dest) = (
        src_path.to_string_lossy().into_owned(),
        dest_path.to_string_lossy().into_owned(),
    );
    Ok(tokio::task::spawn_blocking(move || {
        if into_build {
            crate::procs::remember_source(&dest_path, files_under(&src_path));
        }
        merge_move_dir_sync(&src, &dest)
    })
    .await
    .map_err(|e| format!("Task failed: {e}"))??)
}

/// Every file under `dir`, relative to it. Links are not followed.
pub(crate) fn files_under(dir: &Path) -> std::collections::HashSet<std::path::PathBuf> {
    let mut files = std::collections::HashSet::new();
    let mut pending = vec![dir.to_path_buf()];
    while let Some(folder) = pending.pop() {
        let Ok(entries) = std::fs::read_dir(&folder) else {
            continue;
        };
        for entry in entries.flatten() {
            let Ok(kind) = entry.file_type() else { continue };
            let path = entry.path();
            if kind.is_dir() {
                pending.push(path);
            } else if let Ok(relative) = path.strip_prefix(dir) {
                files.insert(relative.to_path_buf());
            }
        }
    }
    files
}

/// A song folder is a directory that directly contains at least one chart file
/// (scan::is_chart_file: a .tja, or a Dan course or tower of the game's own).
/// Song folders are moved as a whole, so nested content stays intact.
///
/// The starting folder itself is never reported as a song: a loose .tja dropped into a
/// Songs folder would otherwise make the whole library look like a single song.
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

pub fn merge_move_dir_sync(src: &str, dest: &str) -> Result<(), String> {
    let src_path = PathBuf::from(src);
    let dest_path = PathBuf::from(dest);
    if !src_path.is_dir() {
        return Err(format!("Source folder not found: {}", src));
    }
    // A destination inside the source would be walked into as it is filled, until the
    // stack overflowed and took the whole Hub down
    if crate::guard::resolve_existing(&dest_path).starts_with(crate::guard::resolve_existing(&src_path)) {
        return Err(format!("Refusing to move {} into itself", src));
    }
    std::fs::create_dir_all(&dest_path).map_err(|e| format!("Failed to create {}: {}", dest_path.display(), e))?;
    for entry in std::fs::read_dir(&src_path)
        .map_err(|e| format!("Failed to read {}: {}", src_path.display(), e))?
        .flatten()
    {
        merge_move(&entry.path(), &dest_path.join(entry.file_name()))?;
    }
    let _ = std::fs::remove_dir(&src_path);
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

        merge_move_dir_sync(src.to_str().unwrap(), dest.to_str().unwrap()).unwrap();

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
            assert!(merge_move_dir_sync(src.to_str().unwrap(), dest.to_str().unwrap()).is_err());
        }
        assert_eq!(fs::read_to_string(src.join("a.txt")).unwrap(), "a");
        // A sibling that merely starts with the same letters is fine
        merge_move_dir_sync(src.to_str().unwrap(), tmp.path().join("src2").to_str().unwrap()).unwrap();
    }
}
