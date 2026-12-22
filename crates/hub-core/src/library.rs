// song library edits: folders and archive imports

use std::fs;
use std::io::{BufWriter, Read, Write};
use std::path::{Component, Path, PathBuf};

use sha1::{Digest, Sha1};
use zip::ZipArchive;

use crate::guard::{has_extension, Guard};
use crate::scan::{decode_text, directive, parse_unique_id};
use crate::writes::write_atomic;
use crate::{Error, Result};

/// Write buffer for files extracted from an archive.
pub(crate) const COPY_BUFFER: usize = 256 * 1024;

/// Runs file work on tokio's blocking pool.
pub(crate) async fn blocking<T, E>(work: impl FnOnce() -> Result<T, E> + Send + 'static) -> Result<T>
where
    T: Send + 'static,
    E: Into<Error> + Send + 'static,
{
    tokio::task::spawn_blocking(work)
        .await
        .map_err(|e| Error::from(format!("Task failed: {e}")))?
        .map_err(Into::into)
}

/// [`blocking`] on the folder `rel` of the Songs folder `base`.
async fn in_library<T: Send + 'static>(
    guard: &Guard,
    base: &Path,
    rel: &str,
    work: impl FnOnce(PathBuf) -> Result<T, String> + Send + 'static,
) -> Result<T> {
    let (guard, base, rel) = (guard.clone(), base.to_path_buf(), rel.to_string());
    blocking(move || {
        guard.songs_dir(&base)?;
        work(resolve_inside(&base, &rel)?)
    })
    .await
}

/// Joins `rel` onto `base` and refuses anything that leaves it.
// target may not exist yet: components checked, base canonicalized
pub(crate) fn resolve_inside(base: &Path, rel: &str) -> Result<PathBuf, String> {
    let rel_path = Path::new(rel);
    if rel_path.is_absolute() {
        return Err("An absolute path is not allowed here".into());
    }
    for part in rel_path.components() {
        match part {
            Component::Normal(_) => {}
            Component::CurDir => {}
            _ => return Err(format!("Refusing a path that leaves the library: {}", rel)),
        }
    }
    let base = base
        .canonicalize()
        .map_err(|e| format!("The songs folder is unreachable: {}", e))?;
    let joined = base.join(rel_path);
    // a link or junction inside the library leads wherever it points
    if !crate::guard::resolve_existing(&joined).starts_with(&base) {
        return Err(format!("Refusing a path that leads out of the library: {}", rel));
    }
    Ok(joined)
}

/// `resolve_inside` for deletes, moves and replaces; refuses `base` itself ("" or ".").
pub(crate) fn resolve_entry_inside(base: &Path, rel: &str) -> Result<PathBuf, String> {
    if !Path::new(rel)
        .components()
        .any(|part| matches!(part, Component::Normal(_)))
    {
        return Err(format!("Refusing a path that names the whole folder: {:?}", rel));
    }
    resolve_inside(base, rel)
}

/// Names a user types, or that come out of an archive, become one safe path segment.
pub(crate) fn sanitize_name(raw: &str) -> String {
    let cleaned: String = raw
        .chars()
        .map(|c| {
            if "\\/:*?\"<>|".contains(c) || c.is_control() {
                '_'
            } else {
                c
            }
        })
        .collect();
    // Windows also rejects a trailing dot or space.
    let trimmed = cleaned.trim().trim_end_matches('.').trim().to_string();
    if trimmed.is_empty() {
        "Untitled".to_string()
    } else {
        trimmed
    }
}

/// Adds " (2)", " (3)"… until the name is free.
fn unique_dir(parent: &Path, name: &str) -> PathBuf {
    let candidate = parent.join(name);
    if !candidate.exists() {
        return candidate;
    }
    for n in 2..1000 {
        let next = parent.join(format!("{} ({})", name, n));
        if !next.exists() {
            return next;
        }
    }
    parent.join(format!("{} ({})", name, stamp()))
}

fn stamp() -> u128 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0)
}

const ALPHABET: &[u8] = b"abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789";

/// A uniqueID for a chart without one: digest of `seed` and the clock, soundtrack alphabet.
pub(crate) fn generate_unique_id(seed: &str) -> String {
    let mut hasher = Sha1::new();
    hasher.update(seed.as_bytes());
    hasher.update(stamp().to_le_bytes());
    let digest = hasher.finalize();
    digest
        .iter()
        .cycle()
        .take(32)
        .enumerate()
        .map(|(i, b)| ALPHABET[(*b as usize + i * 7) % ALPHABET.len()] as char)
        .collect()
}

// ── Genre metadata ──────────────────────────────────────────────────────────────────

/// A genre folder's box.def (`read_box_def`).
#[derive(Clone, Debug, Default)]
pub struct BoxDef {
    pub file_exists: bool,
    pub text: String,
}

/// Reads the box.def of the genre folder `rel_path` in the Songs folder `base`; empty when
/// the folder or the file is missing.
pub async fn read_box_def(guard: &Guard, base: &Path, rel_path: &str) -> Result<BoxDef> {
    in_library(guard, base, rel_path, |dir| {
        Ok(fs::read(dir.join("box.def")).map_or_else(
            |_| BoxDef::default(),
            |bytes| BoxDef {
                file_exists: true,
                text: decode_text(&bytes),
            },
        ))
    })
    .await
}

/// Writes the box.def of an existing genre folder, in the encoding it already had.
pub async fn write_box_def(guard: &Guard, base: &Path, rel_path: &str, text: String) -> Result<()> {
    in_library(guard, base, rel_path, move |dir| {
        if !dir.is_dir() {
            return Err("That folder is not on disk yet".into());
        }
        let file = dir.join("box.def");
        let old = fs::read(&file).ok();
        write_atomic(&file, &box_def_bytes(old.as_deref(), &text))
    })
    .await
}

const UTF8_BOM: &[u8] = b"\xEF\xBB\xBF";

/// box.def bytes for `text`, in the encoding of `old` where the game can read it.
// game reads box.def as Shift_JIS unless it starts with a BOM
fn box_def_bytes(old: Option<&[u8]>, text: &str) -> Vec<u8> {
    let text = text.strip_prefix('\u{FEFF}').unwrap_or(text);
    let with_bom = || [UTF8_BOM, text.as_bytes()].concat();
    match old {
        Some(old) if old.starts_with(UTF8_BOM) => with_bom(),
        Some(old) if std::str::from_utf8(old).is_err() => {
            let (encoded, _, unmappable) = encoding_rs::SHIFT_JIS.encode(text);
            // characters outside Shift_JIS: utf-8 with a BOM
            if unmappable {
                with_bom()
            } else {
                encoded.into_owned()
            }
        }
        _ if text.is_ascii() => text.as_bytes().to_vec(),
        _ => with_bom(),
    }
}

// ── Folders ─────────────────────────────────────────────────────────────────────────

/// Creates a genre folder named after `name` in `parent_rel`, with a box.def. Returns its
/// path relative to `base`, forward-slashed.
pub async fn create_genre_folder(guard: &Guard, base: &Path, parent_rel: &str, name: &str) -> Result<String> {
    let title = sanitize_name(name);
    let root = base.to_path_buf();
    in_library(guard, base, parent_rel, move |parent| {
        fs::create_dir_all(&parent).map_err(|e| format!("Could not reach that folder: {}", e))?;
        let dir = unique_dir(&parent, &title);
        fs::create_dir(&dir).map_err(|e| format!("Could not create the folder: {}", e))?;

        // #GENRE drives genre unlockables
        let text = format!("#TITLE:{title}\r\n#GENRE:{title}\r\n#BOXCOLOR:#ffffff\r\n");
        let _ = fs::write(dir.join("box.def"), box_def_bytes(None, &text));

        let root = root
            .canonicalize()
            .map_err(|e| format!("The songs folder is unreachable: {}", e))?;
        Ok(dir
            .strip_prefix(&root)
            .map(|p| p.to_string_lossy().replace('\\', "/"))
            .unwrap_or(title))
    })
    .await
}

/// Deletes one folder inside the library, with everything under it.
pub async fn delete_library_entry(guard: &Guard, base: &Path, rel_path: &str) -> Result<()> {
    let (guard, base, rel_path) = (guard.clone(), base.to_path_buf(), rel_path.to_string());
    blocking(move || {
        guard.songs_dir(&base)?;
        // never the library itself
        let dir = resolve_entry_inside(&base, &rel_path)?;
        if !dir.exists() {
            return Ok(());
        }
        if !dir.is_dir() {
            return fs::remove_file(&dir).map_err(|e| format!("Could not delete: {}", e));
        }
        fs::remove_dir_all(&dir).map_err(|e| format!("Could not delete the folder: {}", e))
    })
    .await
}

/// Image formats the game reads for a genre's box art.
const JACKET_EXTS: [&str; 4] = ["png", "jpg", "jpeg", "webp"];

/// Copies the image `source` into `dir` as `<stem>.<ext>`, then removes the older ones: the
/// game takes whichever it finds first. Returns the new name.
fn replace_image(dir: &Path, stem: &str, source: &Path) -> Result<String, String> {
    let ext = source
        .extension()
        .map(|e| e.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default();
    if !JACKET_EXTS.contains(&ext.as_str()) {
        return Err(format!("{} is not an image the game can read", ext));
    }
    let name = format!("{stem}.{}", if ext == "jpeg" { "jpg" } else { &ext });

    let bytes = fs::read(source).map_err(|e| format!("Could not read the image: {}", e))?;
    let dest = dir.join(&name);
    // write_atomic would write over the linked file
    if dest.is_symlink() {
        fs::remove_file(&dest).map_err(|e| format!("Could not replace the old image: {}", e))?;
    }
    write_atomic(&dest, &bytes)?;
    for old in JACKET_EXTS.map(|ext| format!("{stem}.{ext}")) {
        let path = dir.join(&old);
        if old != name && path.is_file() {
            fs::remove_file(&path).map_err(|e| format!("Could not replace the old image: {}", e))?;
        }
    }
    Ok(name)
}

/// Copies an image in as default.<ext>, the genre's box art; returns the new name.
pub async fn set_folder_jacket(guard: &Guard, base: &Path, rel_path: &str, source: &Path) -> Result<String> {
    let source = source.to_path_buf();
    in_library(guard, base, rel_path, move |dir| {
        if !dir.is_dir() {
            return Err("That folder is not on disk yet".into());
        }
        replace_image(&dir, "default", &source)
    })
    .await
}

// ── A chart's own media ─────────────────────────────────────────────────────────────

/// Audio formats the game reads for a chart's preview and song.
const AUDIO_EXTS: [&str; 4] = ["ogg", "mp3", "wav", "flac"];

/// A chart's own jacket and audio (`read_song_media`).
#[derive(Clone, Debug, Default)]
pub struct SongMedia {
    /// Both are paths relative to the chart folder, forward-slashed, or None when the
    /// chart ships neither a named file nor anything the extension list recognises.
    pub preimage: Option<String>,
    pub audio: Option<String>,
}

fn is_tja(path: &Path) -> bool {
    path.is_file() && has_extension(path, &["tja"])
}

/// The first .tja in a folder, by name.
fn first_tja(dir: &Path) -> Option<PathBuf> {
    let files = fs::read_dir(dir).ok()?.flatten().map(|e| e.path());
    files.filter(|p| is_tja(p)).min()
}

/// A file a .tja header names, if it is inside the chart folder and really there.
fn named_file(dir: &Path, value: &str) -> Option<String> {
    let rel = value.trim().replace('\\', "/");
    if rel.is_empty() || !is_safe_entry(&rel) {
        return None;
    }
    let mut full = dir.to_path_buf();
    for part in rel.split('/') {
        full.push(part);
    }
    full.is_file().then_some(rel)
}

/// The first file in the folder, by name, whose extension is in `exts`.
fn any_with_ext(dir: &Path, exts: &[&str]) -> Option<String> {
    let files = fs::read_dir(dir).ok()?.flatten().map(|e| e.path());
    files
        .filter(|p| p.is_file() && has_extension(p, exts))
        .filter_map(|p| p.file_name().map(|n| n.to_string_lossy().into_owned()))
        .min()
}

/// Bytes of the file at `rel_path` in the library `base`; None when there is no such file.
pub async fn read_library_file(guard: &Guard, base: &Path, rel_path: &str) -> Result<Option<Vec<u8>>> {
    in_library(guard, base, rel_path, |path| {
        if !path.is_file() {
            return Ok(None);
        }
        fs::read(&path)
            .map(Some)
            .map_err(|e| format!("Could not read {}: {e}", path.display()))
    })
    .await
}

/// The Hub's shared Songs folder, created when missing.
pub async fn ensure_global_songs(guard: &Guard) -> Result<PathBuf> {
    let dir = guard.paths().global_songs().ok_or("The Hub has no data folder")?;
    tokio::fs::create_dir_all(&dir)
        .await
        .map_err(|e| format!("Could not create {}: {e}", dir.display()))?;
    guard.songs_dir(&dir)
}

/// A chart's jacket and audio on disk; the .tja header first, then the lone file present.
pub async fn read_song_media(guard: &Guard, base: &Path, rel_path: &str) -> Result<SongMedia> {
    in_library(guard, base, rel_path, |dir| {
        let header = first_tja(&dir)
            .and_then(|p| fs::read(p).ok())
            .map(|bytes| decode_text(&bytes))
            .unwrap_or_default();
        let media = |key: &str, exts: &[&str]| {
            directive(&header, key)
                // as Hub 0.3 wrote it
                .or_else(|| directive(&header, &format!("#{key}")))
                .and_then(|v| named_file(&dir, &v))
                .or_else(|| any_with_ext(&dir, exts))
        };
        Ok(SongMedia {
            preimage: media("PREIMAGE:", &JACKET_EXTS),
            audio: media("WAVE:", &AUDIO_EXTS),
        })
    })
    .await
}

/// True when `line` is the .tja header `key`. The game trims the name.
fn is_header(line: &[u8], key: &str) -> bool {
    let colon = line.iter().position(|&b| b == b':');
    colon.is_some_and(|at| line[..at].trim_ascii().eq_ignore_ascii_case(key.as_bytes()))
}

/// Sets the `PREIMAGE:` line; the other lines keep their bytes, whatever the encoding.
fn with_preimage(tja: &[u8], name: &str) -> Vec<u8> {
    if tja.starts_with(b"\xFF\xFE") || tja.starts_with(b"\xFE\xFF") {
        // utf-16: comes back as utf-8 with a BOM
        return with_preimage(&[UTF8_BOM, decode_text(tja).as_bytes()].concat(), name);
    }
    let body = tja.strip_prefix(UTF8_BOM).unwrap_or(tja);
    let bom = &tja[..tja.len() - body.len()];
    let eol: &[u8] = if body.windows(2).any(|w| w == b"\r\n") {
        b"\r\n"
    } else {
        b"\n"
    };
    // "#PREIMAGE:": written by Hub 0.3, not read by the game
    let is_preimage = |line: &[u8]| is_header(line, "PREIMAGE") || is_header(line, "#PREIMAGE");
    let mut lines: Vec<&[u8]> = body.split_inclusive(|&b| b == b'\n').collect();
    let header = [b"PREIMAGE:", name.as_bytes()].concat();
    let new_line;
    if let Some(at) = lines.iter().position(|line| is_preimage(line)) {
        let ends = lines[at].ends_with(b"\n");
        new_line = [&header[..], if ends { eol } else { b"" }].concat();
        // the game takes the last one
        let after = lines.split_off(at + 1);
        lines[at] = &new_line;
        lines.extend(after.into_iter().filter(|line| !is_preimage(line)));
    } else {
        let at = lines
            .iter()
            .position(|line| is_header(line, "TITLE"))
            .map_or(0, |i| i + 1);
        let unfinished = at > 0 && !lines[at - 1].ends_with(b"\n");
        new_line = if unfinished {
            [eol, &header[..]].concat()
        } else {
            [&header[..], eol].concat()
        };
        lines.insert(at, &new_line);
    }
    [bom, &lines.concat()[..]].concat()
}

/// Copies a chosen image into a chart folder as its jacket and points every .tja there at
/// it. Returns the file name written.
pub async fn set_song_preimage(guard: &Guard, base: &Path, rel_path: &str, source: &Path) -> Result<String> {
    let source = source.to_path_buf();
    in_library(guard, base, rel_path, move |dir| {
        if !dir.is_dir() {
            return Err("That chart is not on disk".into());
        }
        let name = replace_image(&dir, "preimage", &source)?;
        // every .tja: a chart can be split across files
        let entries = fs::read_dir(&dir).map_err(|e| format!("Could not read the chart folder: {}", e))?;
        for path in entries.flatten().map(|e| e.path()).filter(|p| is_tja(p)) {
            let Ok(tja) = fs::read(&path) else { continue };
            write_atomic(&path, &with_preimage(&tja, &name))?;
        }
        Ok(name)
    })
    .await
}

// ── Importing dropped archives ──────────────────────────────────────────────────────

/// What `import_chart_archives` did.
#[derive(Clone, Debug, Default)]
pub struct ImportReport {
    /// Charts added.
    pub charts: usize,
    /// Archives that held no .tja at all.
    pub rejected: Vec<String>,
}

/// Rejects an archive path that would write outside the destination folder.
fn is_safe_entry(name: &str) -> bool {
    if name.starts_with('/') || name.contains(':') {
        return false;
    }
    !name.split('/').any(|part| part == "..")
}

/// Which folder inside the archive a chart lives in. "" means the archive root.
fn chart_dirs(names: &[String]) -> Vec<String> {
    let mut dirs: Vec<String> = names
        .iter()
        .filter(|n| n.to_lowercase().ends_with(".tja"))
        .map(|n| match n.rfind('/') {
            Some(i) => n[..i].to_string(),
            None => String::new(),
        })
        .collect();
    dirs.sort();
    dirs.dedup();
    dirs
}

/// The files of the chart in `dir`: everything under it, minus deeper chart folders.
fn files_for<'a>(names: &'a [String], dir: &str, all_dirs: &[String]) -> Vec<&'a String> {
    let prefix = if dir.is_empty() {
        String::new()
    } else {
        format!("{}/", dir)
    };
    names
        .iter()
        .filter(|name| {
            if !name.starts_with(&prefix) || name.ends_with('/') {
                return false;
            }
            let deeper = all_dirs.iter().any(|other| {
                other.len() > dir.len() && other.starts_with(&prefix) && name.starts_with(&format!("{}/", other))
            });
            !deeper
        })
        .collect()
}

fn import_one(archive_path: &Path, dest_parent: &Path, report: &mut ImportReport) -> Result<(), String> {
    let file = fs::File::open(archive_path).map_err(|e| format!("Could not open the archive: {}", e))?;
    let mut zip = ZipArchive::new(std::io::BufReader::new(file))
        .map_err(|e| format!("That file is not a readable zip: {}", e))?;

    // names decoded from their raw bytes: the crate reads those without the UTF-8 flag as
    // CP437, and its enclosed_name() checks that reading
    let mut names: Vec<String> = Vec::new();
    let mut index_of: std::collections::HashMap<String, usize> = std::collections::HashMap::new();
    for i in 0..zip.len() {
        let entry = zip
            .by_index(i)
            .map_err(|e| format!("Could not read the archive: {}", e))?;
        if entry.is_dir() {
            continue;
        }
        let decoded = decode_text(entry.name_raw()).replace('\\', "/");
        if !is_safe_entry(&decoded) {
            return Err(format!(
                "Refusing an archive entry that escapes the folder: {}",
                decoded
            ));
        }
        index_of.insert(decoded.clone(), i);
        names.push(decoded);
    }

    let dirs = chart_dirs(&names);
    if dirs.is_empty() {
        // Not a chart: nothing here is a .tja.
        report.rejected.push(
            archive_path
                .file_name()
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_default(),
        );
        return Ok(());
    }

    let archive_stem = archive_path
        .file_stem()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_else(|| "Chart".to_string());

    for dir in &dirs {
        // A chart at the archive root has no folder of its own, so one is made for it.
        let folder_name = if dir.is_empty() {
            sanitize_name(&archive_stem)
        } else {
            sanitize_name(dir.rsplit('/').next().unwrap_or(dir))
        };
        let dest = unique_dir(dest_parent, &folder_name);
        fs::create_dir_all(&dest).map_err(|e| format!("Could not create the chart folder: {}", e))?;

        let prefix = if dir.is_empty() {
            String::new()
        } else {
            format!("{}/", dir)
        };
        let mut has_id = false;

        for name in files_for(&names, dir, &dirs) {
            let inner = name.strip_prefix(&prefix).unwrap_or(name);
            if inner.is_empty() {
                continue;
            }
            let out = dest.join(inner);
            if let Some(parent) = out.parent() {
                fs::create_dir_all(parent).map_err(|e| format!("Could not create a folder: {}", e))?;
            }

            let index = *index_of
                .get(name.as_str())
                .ok_or_else(|| format!("{} vanished from the archive", name))?;
            let mut entry = zip
                .by_index(index)
                .map_err(|e| format!("Could not read {} from the archive: {}", name, e))?;

            let write_error = |e: std::io::Error| format!("Could not write {}: {}", inner, e);
            if inner.eq_ignore_ascii_case("uniqueid.json") {
                let mut bytes = Vec::new();
                entry
                    .read_to_end(&mut bytes)
                    .map_err(|e| format!("Could not read {}: {}", name, e))?;
                has_id = parse_unique_id(&bytes).is_some();
                fs::write(&out, &bytes).map_err(write_error)?;
            } else {
                let mut file = BufWriter::with_capacity(COPY_BUFFER, fs::File::create(&out).map_err(write_error)?);
                std::io::copy(&mut entry, &mut file).map_err(write_error)?;
                file.flush().map_err(write_error)?;
            }
        }

        if !has_id {
            let seed = dest.to_string_lossy().to_string();
            let id = generate_unique_id(&seed);
            fs::write(dest.join("uniqueID.json"), format!("{{\"id\":\"{}\"}}", id))
                .map_err(|e| format!("Could not write uniqueID.json: {}", e))?;
        }

        report.charts += 1;
    }

    Ok(())
}

/// Imports chart archives the user picked or dropped into the folder `rel_path` of the
/// Songs folder `base`. Entry names are untrusted: each is checked to stay inside.
pub async fn import_chart_archives(
    guard: &Guard,
    base: &Path,
    rel_path: &str,
    archives: Vec<PathBuf>,
) -> Result<ImportReport> {
    in_library(guard, base, rel_path, move |dest| {
        if !dest.is_dir() {
            return Err("That folder is not on disk yet".into());
        }
        let mut report = ImportReport::default();
        for path in archives {
            if has_extension(&path, &["zip"]) {
                import_one(&path, &dest, &mut report)?;
            } else {
                let name = path.file_name().unwrap_or(path.as_os_str());
                report.rejected.push(name.to_string_lossy().into_owned());
            }
        }
        Ok(report)
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use zip::write::SimpleFileOptions;

    fn zip_with(dir: &Path, name: &str, files: &[(&str, &str)]) -> PathBuf {
        let path = dir.join(name);
        let file = fs::File::create(&path).unwrap();
        let mut zip = zip::ZipWriter::new(file);
        for (entry, body) in files {
            zip.start_file(*entry, SimpleFileOptions::default()).unwrap();
            zip.write_all(body.as_bytes()).unwrap();
        }
        zip.finish().unwrap();
        path
    }

    /// Imports `files` as the archive `name` into Songs/Custom, twice when asked.
    fn import(name: &str, files: &[(&str, &str)], times: usize) -> (ImportReport, tempfile::TempDir, PathBuf) {
        let tmp = tempfile::tempdir().unwrap();
        let songs = tmp.path().join("Songs").join("Custom");
        fs::create_dir_all(&songs).unwrap();
        let zip = zip_with(tmp.path(), name, files);
        let mut report = ImportReport::default();
        for _ in 0..times {
            import_one(&zip, &songs, &mut report).unwrap();
        }
        (report, tmp, songs)
    }

    #[tokio::test]
    async fn library_files_are_read_inside_the_library_only() {
        let (guard, _hub) = crate::guard::test_guard();
        let songs = ensure_global_songs(&guard).await.unwrap();
        assert!(songs.is_dir());
        fs::create_dir_all(songs.join("Pop")).unwrap();
        fs::write(songs.join("Pop").join("default.png"), "png").unwrap();
        let read = |rel: &'static str| read_library_file(&guard, &songs, rel);
        assert_eq!(read("Pop/default.png").await.unwrap(), Some(b"png".to_vec()));
        assert_eq!(read("Pop/default.jpg").await.unwrap(), None);
        // a folder is no file
        assert_eq!(read("Pop").await.unwrap(), None);
        assert!(read("../outside.png").await.is_err());
        let elsewhere = tempfile::tempdir().unwrap();
        fs::write(elsewhere.path().join("a.png"), "x").unwrap();
        assert!(read_library_file(&guard, elsewhere.path(), "a.png").await.is_err());
    }

    #[test]
    fn a_path_that_climbs_out_of_the_library_is_refused() {
        let tmp = tempfile::tempdir().unwrap();
        assert!(resolve_inside(tmp.path(), "../escape").is_err());
        assert!(resolve_inside(tmp.path(), "ok/inside").is_ok());
    }

    #[cfg(unix)]
    #[test]
    fn a_link_out_of_the_library_is_not_followed() {
        let tmp = tempfile::tempdir().unwrap();
        let (library, outside) = (tmp.path().join("Songs"), tmp.path().join("outside"));
        fs::create_dir_all(&library).unwrap();
        fs::create_dir_all(&outside).unwrap();
        std::os::unix::fs::symlink(&outside, library.join("link")).unwrap();
        assert!(resolve_inside(&library, "link/box.def").is_err());
        assert!(resolve_entry_inside(&library, "link").is_err());
        assert!(resolve_inside(&library, "real/box.def").is_ok());
    }

    #[cfg(windows)]
    #[test]
    fn a_junction_out_of_the_library_is_not_followed() {
        let tmp = tempfile::tempdir().unwrap();
        let (library, outside) = (tmp.path().join("Songs"), tmp.path().join("outside"));
        fs::create_dir_all(&library).unwrap();
        fs::create_dir_all(&outside).unwrap();
        // needs no privilege, unlike a directory symlink
        let made = std::process::Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .arg(library.join("link"))
            .arg(&outside)
            .output()
            .unwrap();
        assert!(
            made.status.success(),
            "mklink /J failed: {}",
            String::from_utf8_lossy(&made.stdout)
        );
        assert!(resolve_inside(&library, "link\\box.def").is_err());
        assert!(resolve_entry_inside(&library, "link").is_err());
        assert!(resolve_inside(&library, "real\\box.def").is_ok());
    }

    #[test]
    fn the_folder_itself_is_never_an_entry_in_it() {
        let tmp = tempfile::tempdir().unwrap();
        for rel in ["", ".", "./", "./.", " "] {
            let refused = resolve_entry_inside(tmp.path(), rel).is_err();
            // A blank name is a real (if odd) folder name; the others are the folder itself
            assert_eq!(refused, rel != " ", "{rel:?}");
        }
        assert!(resolve_entry_inside(tmp.path(), "./Pop").is_ok());
        assert!(resolve_entry_inside(tmp.path(), "../x").is_err());
    }

    #[test]
    fn names_become_one_safe_segment() {
        assert_eq!(sanitize_name("a/b:c"), "a_b_c");
        assert_eq!(sanitize_name("  trailing.  "), "trailing");
        assert_eq!(sanitize_name("   "), "Untitled");
    }

    #[test]
    fn generated_ids_differ_and_are_alphanumeric() {
        let a = generate_unique_id("one");
        let b = generate_unique_id("two");
        assert_ne!(a, b);
        assert_eq!(a.len(), 32);
        assert!(a.chars().all(|c| c.is_ascii_alphanumeric()));
    }

    #[test]
    fn a_chart_at_the_archive_root_gets_a_folder_of_its_own() {
        let (report, _tmp, songs) = import("My Song.zip", &[("song.tja", "TITLE:A\n"), ("song.ogg", "x")], 1);
        assert_eq!(report.charts, 1);
        // named after the archive
        assert!(songs.join("My Song/song.tja").is_file());
        assert!(songs.join("My Song/song.ogg").is_file());
    }

    #[test]
    fn a_chart_already_in_a_folder_keeps_that_folder() {
        let (_, _tmp, songs) = import("pack.zip", &[("Nice Chart/song.tja", "TITLE:Nice\n")], 1);
        assert!(songs.join("Nice Chart/song.tja").is_file());
        assert!(!songs.join("pack").exists());
    }

    #[test]
    fn every_chart_in_a_pack_is_installed_separately() {
        let files = [
            ("A/a.tja", "TITLE:A\n"),
            ("A/a.ogg", "x"),
            ("B/deeper/b.tja", "TITLE:B\n"),
            ("readme.txt", "not a chart"),
        ];
        let (report, _tmp, songs) = import("pack.zip", &files, 1);
        assert_eq!(report.charts, 2);
        assert!(songs.join("A/a.tja").is_file());
        assert!(songs.join("A/a.ogg").is_file());
        assert!(songs.join("deeper/b.tja").is_file());
        // the loose readme belongs to no chart
        assert!(!songs.join("A/readme.txt").exists());
    }

    fn preimage_in(tja: &str, name: &str) -> String {
        String::from_utf8(with_preimage(tja.as_bytes(), name)).unwrap()
    }

    #[test]
    fn a_preimage_line_replaces_the_old_one_and_leaves_the_rest_alone() {
        let tja = "TITLE:Song\r\nPREIMAGE:old.png\r\nBPM:120\r\nCOURSE:Oni\r\n";
        let out = preimage_in(tja, "preimage.jpg");
        assert_eq!(out, "TITLE:Song\r\nPREIMAGE:preimage.jpg\r\nBPM:120\r\nCOURSE:Oni\r\n");
    }

    #[test]
    fn an_old_preimage_line_becomes_a_header() {
        let old = "#PREIMAGE:old.png\r\nTITLE:Song\r\nBPM:120\r\n";
        let new = "PREIMAGE:p.png\r\nTITLE:Song\r\nBPM:120\r\n";
        assert_eq!(preimage_in(old, "p.png"), new);
        // one line is left, the game takes the last
        let both = "TITLE:Song\nPREIMAGE:a.png\n#PREIMAGE:b.png\nBPM:120\n PREIMAGE : c.png\n";
        assert_eq!(preimage_in(both, "p.png"), "TITLE:Song\nPREIMAGE:p.png\nBPM:120\n");
        // other titles and comments are not the TITLE header
        let titles = "//TITLE:x\nTITLEJA:x\nSUBTITLE:x\nTITLE:Song\n";
        assert_eq!(preimage_in(titles, "p.png"), format!("{titles}PREIMAGE:p.png\n"));
    }

    #[tokio::test]
    async fn the_media_a_header_names_wins_over_the_first_file() {
        let (guard, _hub, dir, _) = chart_folder(b"");
        for name in ["a.png", "b.png", "c.png", "a.ogg", "b.ogg", "c.ogg"] {
            fs::write(dir.join(name), "x").unwrap();
        }
        for (tja, picked) in [
            ("TITLE:A\n", "a"),
            ("TITLE:A\nPREIMAGE:b.png\nWAVE:b.ogg\n", "b"),
            ("#PREIMAGE:b.png\n#WAVE:b.ogg\nTITLE:A\n", "b"),
            ("#PREIMAGE:b.png\n#WAVE:b.ogg\nPREIMAGE:c.png\nWAVE:c.ogg\n", "c"),
        ] {
            fs::write(dir.join("song.tja"), tja).unwrap();
            let media = read_song_media(&guard, dir.parent().unwrap(), "Chart").await.unwrap();
            assert_eq!(media.preimage, Some(format!("{picked}.png")), "{tja}");
            assert_eq!(media.audio, Some(format!("{picked}.ogg")), "{tja}");
        }
    }

    #[tokio::test]
    async fn a_json_chart_is_left_as_it_is() {
        let (guard, _hub, dir, picked) = chart_folder(b"");
        fs::remove_file(dir.join("song.tja")).unwrap();
        let json = "{\"title\":\"A\",\"preimage\":\"a.png\"}";
        for name in ["song.tci", "song.optktci", "dan.optktcm", "tower.optktct"] {
            fs::write(dir.join(name), json).unwrap();
        }
        let songs = dir.parent().unwrap();
        set_song_preimage(&guard, songs, "Chart", &picked).await.unwrap();
        for name in ["song.tci", "song.optktci", "dan.optktcm", "tower.optktct"] {
            assert_eq!(fs::read_to_string(dir.join(name)).unwrap(), json, "{name}");
        }
    }

    #[test]
    fn a_missing_preimage_line_lands_in_the_header_not_at_the_end() {
        let tja = "TITLE:Song\nBPM:120\nCOURSE:Oni\n#START\n#END\n";
        let out = preimage_in(tja, "preimage.png");
        let lines: Vec<&str> = out.lines().collect();
        assert_eq!(lines[0], "TITLE:Song");
        assert_eq!(lines[1], "PREIMAGE:preimage.png");
        assert_eq!(lines[2], "BPM:120");
    }

    /// A Songs folder with one chart folder, and an image to pick.
    fn chart_folder(tja: &[u8]) -> (Guard, tempfile::TempDir, PathBuf, PathBuf) {
        let (guard, hub) = crate::guard::test_guard();
        let dir = guard.paths().global_songs().unwrap().join("Chart");
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("song.tja"), tja).unwrap();
        let picked = hub.path().join("picked.jpg");
        fs::write(&picked, "new").unwrap();
        (guard, hub, dir, picked)
    }

    #[tokio::test]
    async fn a_chart_that_cannot_be_decoded_keeps_its_other_bytes() {
        // 0x81 0x20 is no Shift_JIS character
        let rest = [
            &b"BPM:120\r\n//"[..],
            &[0x83, 0x5E, 0x81, 0x20, 0xFF],
            b"\r\n#START\r\n",
        ]
        .concat();
        let tja = [&b"TITLE:"[..], &[0x83, 0x5E], b"\r\n", &rest].concat();
        let (guard, _hub, dir, picked) = chart_folder(&tja);
        let songs = dir.parent().unwrap();
        set_song_preimage(&guard, songs, "Chart", &picked).await.unwrap();
        let expected = [&b"TITLE:"[..], &[0x83, 0x5E], b"\r\nPREIMAGE:preimage.jpg\r\n", &rest].concat();
        assert_eq!(fs::read(dir.join("song.tja")).unwrap(), expected);
    }

    #[tokio::test]
    async fn a_chart_keeps_its_bom() {
        let (guard, _hub, dir, picked) = chart_folder("\u{feff}TITLE:曲\nPREIMAGE:old.png\n".as_bytes());
        set_song_preimage(&guard, dir.parent().unwrap(), "Chart", &picked)
            .await
            .unwrap();
        let text = fs::read_to_string(dir.join("song.tja")).unwrap();
        assert_eq!(text, "\u{feff}TITLE:曲\nPREIMAGE:preimage.jpg\n");
    }

    #[tokio::test]
    async fn the_old_image_stays_when_the_new_one_cannot_be_written() {
        let (guard, _hub, dir, picked) = chart_folder(b"");
        let songs = dir.parent().unwrap().to_path_buf();
        for stem in ["default", "preimage"] {
            fs::write(dir.join(format!("{stem}.png")), "old").unwrap();
            // a folder where the new image goes
            fs::create_dir_all(dir.join(format!("{stem}.jpg")).join("x")).unwrap();
        }
        assert!(set_folder_jacket(&guard, &songs, "Chart", &picked).await.is_err());
        assert!(set_song_preimage(&guard, &songs, "Chart", &picked).await.is_err());
        for stem in ["default", "preimage"] {
            assert_eq!(fs::read(dir.join(format!("{stem}.png"))).unwrap(), b"old", "{stem}");
        }
    }

    // a second name of the same file sees a write in place, not a replacement
    #[tokio::test]
    async fn box_def_and_charts_are_replaced_whole() {
        let (guard, _hub, dir, picked) = chart_folder(b"TITLE:A\n");
        let songs = dir.parent().unwrap().to_path_buf();
        fs::write(dir.join("box.def"), "#TITLE:Old").unwrap();
        for name in ["box.def", "song.tja"] {
            fs::hard_link(dir.join(name), dir.join(format!("{name}.before"))).unwrap();
        }
        write_box_def(&guard, &songs, "Chart", "#TITLE:New".into())
            .await
            .unwrap();
        set_song_preimage(&guard, &songs, "Chart", &picked).await.unwrap();
        assert_eq!(fs::read(dir.join("box.def")).unwrap(), b"#TITLE:New");
        assert_eq!(fs::read(dir.join("box.def.before")).unwrap(), b"#TITLE:Old");
        assert_eq!(fs::read(dir.join("song.tja.before")).unwrap(), b"TITLE:A\n");
    }

    #[test]
    fn a_header_with_no_title_still_gets_its_preimage() {
        assert_eq!(preimage_in("TITLE:A", "p.png"), "TITLE:A\nPREIMAGE:p.png");
        assert_eq!(preimage_in("preimage:old.png", "p.png"), "PREIMAGE:p.png");
        let out = preimage_in("BPM:120\n", "preimage.png");
        assert_eq!(out, "PREIMAGE:preimage.png\nBPM:120\n");
    }

    #[tokio::test]
    async fn an_image_that_is_a_link_is_replaced_not_written_through() {
        let (guard, hub, dir, picked) = chart_folder(b"TITLE:A\n");
        let songs = dir.parent().unwrap().to_path_buf();
        let own = hub.path().join("own.jpg");
        fs::write(&own, "mine").unwrap();
        for name in ["default.jpg", "preimage.jpg"] {
            #[cfg(unix)]
            std::os::unix::fs::symlink(&own, dir.join(name)).unwrap();
            // needs developer mode
            #[cfg(windows)]
            if std::os::windows::fs::symlink_file(&own, dir.join(name)).is_err() {
                return;
            }
        }
        set_folder_jacket(&guard, &songs, "Chart", &picked).await.unwrap();
        set_song_preimage(&guard, &songs, "Chart", &picked).await.unwrap();
        assert_eq!(fs::read(&own).unwrap(), b"mine");
        for name in ["default.jpg", "preimage.jpg"] {
            assert!(!dir.join(name).is_symlink());
            assert_eq!(fs::read(dir.join(name)).unwrap(), b"new");
        }
    }

    #[test]
    fn a_utf16_chart_stays_readable() {
        let text = "\u{feff}TITLE:曲\r\nBPM:120\r\n";
        let units: Vec<u16> = text.encode_utf16().collect();
        let little: Vec<u8> = units.iter().flat_map(|u| u.to_le_bytes()).collect();
        let big: Vec<u8> = units.iter().flat_map(|u| u.to_be_bytes()).collect();
        for tja in [little, big] {
            let out = with_preimage(&tja, "p.png");
            assert_eq!(decode_text(&out), "TITLE:曲\r\nPREIMAGE:p.png\r\nBPM:120\r\n");
        }
    }

    #[test]
    fn a_named_media_file_outside_the_chart_folder_is_ignored() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        fs::write(dir.join("ok.ogg"), b"x").unwrap();
        assert_eq!(named_file(dir, "ok.ogg"), Some("ok.ogg".to_string()));
        assert_eq!(named_file(dir, "../ok.ogg"), None);
        assert_eq!(named_file(dir, "missing.ogg"), None);
    }

    #[test]
    fn an_entry_that_climbs_out_is_refused() {
        assert!(!is_safe_entry("../evil.tja"));
        assert!(!is_safe_entry("/abs/evil.tja"));
        assert!(!is_safe_entry("C:/evil.tja"));
        assert!(!is_safe_entry("a/../../b.tja"));
        assert!(is_safe_entry("Song/chart.tja"));
        assert!(is_safe_entry("chart.tja"));
    }

    #[test]
    fn a_shift_jis_entry_name_is_not_mojibake() {
        // A zip written without the UTF-8 flag stores names in the local codepage,
        // which the crate reads as CP437 and mangles.
        let jp = "ふるさと";
        let bytes = encoding_rs::SHIFT_JIS.encode(jp).0.into_owned();
        assert!(std::str::from_utf8(&bytes).is_err(), "fixture must not be UTF-8");
        assert_eq!(decode_text(&bytes), jp);
    }

    #[test]
    fn an_archive_with_no_tja_is_rejected_rather_than_extracted() {
        let (report, _tmp, songs) = import("photos.zip", &[("a.png", "x"), ("b.txt", "y")], 1);
        assert_eq!((report.charts, report.rejected), (0, vec!["photos.zip".to_string()]));
        assert_eq!(fs::read_dir(&songs).unwrap().count(), 0);
    }

    #[test]
    fn a_chart_without_an_id_is_given_one_and_one_with_an_id_keeps_it() {
        let (_, _tmp, songs) = import("bare.zip", &[("s.tja", "TITLE:Bare\n")], 1);
        let written = fs::read(songs.join("bare/uniqueID.json")).unwrap();
        assert!(parse_unique_id(&written).is_some());

        let id = "{\"id\":\"already-here\"}";
        let (_, _tmp, songs) = import("kept.zip", &[("s.tja", "TITLE:Kept\n"), ("uniqueID.json", id)], 1);
        assert_eq!(fs::read_to_string(songs.join("kept/uniqueID.json")).unwrap(), id);
    }

    #[test]
    fn importing_the_same_archive_twice_does_not_overwrite_the_first() {
        let (_, _tmp, songs) = import("dup.zip", &[("s.tja", "TITLE:Dup\n")], 2);
        assert!(songs.join("dup").is_dir());
        assert!(songs.join("dup (2)").is_dir());
    }

    #[test]
    fn a_shift_jis_box_def_is_not_rewritten_as_utf8() {
        let original = encoding_rs::SHIFT_JIS.encode("#TITLE:ポップス\r\n").0.into_owned();
        assert!(
            std::str::from_utf8(&original).is_err(),
            "the fixture must not be valid UTF-8"
        );
        let text = "#TITLE:ロック\r\n";
        let back = box_def_bytes(Some(&original), text);
        assert!(std::str::from_utf8(&back).is_err(), "must still be Shift_JIS");
        assert_eq!(decode_text(&back), text);
        // outside Shift_JIS: utf-8 with a BOM
        let korean = box_def_bytes(Some(&original), "#TITLE:노래\r\n");
        assert!(korean.starts_with(UTF8_BOM));
        assert_eq!(decode_text(&korean), "#TITLE:노래\r\n");
    }

    #[test]
    fn a_box_def_keeps_its_bom() {
        let original = [UTF8_BOM, "#TITLE:ポップ\r\n".as_bytes()].concat();
        let back = box_def_bytes(Some(&original), "#TITLE:ロック\r\n");
        assert_eq!(back, [UTF8_BOM, "#TITLE:ロック\r\n".as_bytes()].concat());
        // never doubled
        let back = box_def_bytes(Some(&original), "\u{FEFF}#TITLE:A\r\n");
        assert_eq!(back, [UTF8_BOM, b"#TITLE:A\r\n"].concat());
        // ascii text keeps the BOM too
        assert!(box_def_bytes(Some(b"\xEF\xBB\xBF#TITLE:A"), "#TITLE:B").starts_with(UTF8_BOM));
    }

    #[test]
    fn non_ascii_text_in_a_plain_or_new_box_def_gets_a_bom() {
        assert_eq!(box_def_bytes(None, "#TITLE:Pop"), b"#TITLE:Pop");
        assert_eq!(box_def_bytes(Some(b"#TITLE:Old"), "#TITLE:Pop"), b"#TITLE:Pop");
        for old in [None, Some(&b"#TITLE:Old"[..])] {
            let back = box_def_bytes(old, "#TITLE:ポップ");
            assert_eq!(back, [UTF8_BOM, "#TITLE:ポップ".as_bytes()].concat());
        }
    }

    #[tokio::test]
    async fn a_new_genre_folder_with_a_japanese_name_gets_a_bom() {
        let (guard, _hub) = crate::guard::test_guard();
        let songs = guard.paths().global_songs().unwrap();
        fs::create_dir_all(&songs).unwrap();
        let rel = create_genre_folder(&guard, &songs, "", "ポップ").await.unwrap();
        let bytes = fs::read(songs.join(&rel).join("box.def")).unwrap();
        assert!(bytes.starts_with(UTF8_BOM));
        let rel = create_genre_folder(&guard, &songs, "", "Pop").await.unwrap();
        let bytes = fs::read(songs.join(&rel).join("box.def")).unwrap();
        assert!(bytes.starts_with(b"#TITLE:Pop"));
    }

    #[tokio::test]
    async fn a_new_jacket_replaces_every_old_one() {
        let (guard, _hub, dir, picked) = chart_folder(b"");
        for name in ["default.png", "default.webp", "default.jpg"] {
            fs::write(dir.join(name), "old").unwrap();
        }
        let jpeg = picked.with_extension("JPEG");
        fs::rename(&picked, &jpeg).unwrap();
        let name = set_folder_jacket(&guard, dir.parent().unwrap(), "Chart", &jpeg)
            .await
            .unwrap();
        assert_eq!(name, "default.jpg");
        assert_eq!(fs::read(dir.join(&name)).unwrap(), b"new");
        assert!(!dir.join("default.png").exists() && !dir.join("default.webp").exists());
        // not an image
        let tja = dir.join("song.tja");
        assert!(set_folder_jacket(&guard, dir.parent().unwrap(), "Chart", &tja)
            .await
            .is_err());
    }
}
