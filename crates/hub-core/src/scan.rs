// song library scanner: hashes, titles, levels and genre metadata
use md5::{Digest, Md5};
use serde::{Deserialize, Serialize};
use sha1::Sha1;
use std::collections::BTreeMap;
use std::fs::{DirEntry, Metadata};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{mpsc, Arc};
use std::time::{Duration, Instant, UNIX_EPOCH};

use crate::guard::Guard;
use crate::library::blocking;
use crate::{Error, Result};

use hub_model::library::compare_names;
pub use hub_model::types::{ScanResult, ScannedDifficulty, ScannedGenre, ScannedSong, TowerSide};

/// A scan report, for live display.
#[derive(Clone, Debug)]
pub struct ScanProgress {
    pub songs_found: usize,
    /// Songs since the last report; empty unless the scan streams them.
    pub batch: Vec<ScannedSong>,
}

/// Where a scan reports its progress.
pub type ScanProgressFn = Arc<dyn Fn(ScanProgress) + Send + Sync>;

/// UTF-8 (with optional BOM) first, Shift_JIS fallback — same heuristic the game uses
/// for most text files.
pub(crate) fn decode_text(bytes: &[u8]) -> String {
    let bytes = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(bytes);
    match std::str::from_utf8(bytes) {
        Ok(s) => s.to_string(),
        Err(_) => encoding_rs::SHIFT_JIS.decode(bytes).0.to_string(),
    }
}

fn normalize_course(raw: &str) -> String {
    match raw.trim().to_lowercase().as_str() {
        "0" | "easy" => "Easy".to_string(),
        "1" | "normal" | "futsuu" => "Normal".to_string(),
        "2" | "hard" | "muzukashii" => "Hard".to_string(),
        "3" | "oni" => "Oni".to_string(),
        "4" | "edit" | "ura" | "uraoni" | "ura oni" | "ura-oni" => "Edit".to_string(),
        "5" | "tower" => "Tower".to_string(),
        "6" | "dan" | "dan-i" => "Dan".to_string(),
        other => {
            let mut chars = other.chars();
            match chars.next() {
                Some(first) => first.to_uppercase().collect::<String>() + chars.as_str(),
                None => String::new(),
            }
        }
    }
}

/// Returns the value of a `KEY:` line (case-insensitive), stripped of an inline `//`
/// comment. TJA keywords/values are ASCII, so this parses raw bytes and covers the whole
/// file (course headers can sit far past the metadata block).
fn directive_value(line: &[u8], key: &[u8]) -> Option<String> {
    let mut start = 0;
    while start < line.len() && matches!(line[start], b' ' | b'\t' | b'\r' | 0xEF | 0xBB | 0xBF) {
        start += 1;
    }
    let rest = &line[start..];
    if rest.len() < key.len() || !rest[..key.len()].eq_ignore_ascii_case(key) {
        return None;
    }
    let mut value = &rest[key.len()..];
    if let Some(pos) = value.windows(2).position(|w| w == b"//") {
        value = &value[..pos];
    }
    Some(String::from_utf8_lossy(value).trim().to_string())
}

/// The game treats any side that is not the Ex/Spicy one as the Sweet side.
fn normalize_side(raw: &str) -> TowerSide {
    match raw.trim().to_lowercase().as_str() {
        "2" | "ex" | "ura" => TowerSide::Ex,
        _ => TowerSide::Normal,
    }
}

/// The SIDE: of a tower chart — "Ex" is the Spicy side, otherwise Sweet.
fn parse_side(bytes: &[u8]) -> Option<TowerSide> {
    for line in bytes.split(|&b| b == b'\n') {
        if let Some(value) = directive_value(line, b"SIDE:") {
            if !value.is_empty() {
                return Some(normalize_side(&value));
            }
        }
    }
    None
}

/// Parses the per-course LEVEL values from a .tja. When a LEVEL appears before any
/// COURSE header, it belongs to the default Oni course.
fn parse_difficulties(bytes: &[u8]) -> Vec<ScannedDifficulty> {
    let mut result: Vec<ScannedDifficulty> = Vec::new();
    let mut current = "Oni".to_string();
    for line in bytes.split(|&b| b == b'\n') {
        if let Some(value) = directive_value(line, b"COURSE:") {
            current = normalize_course(&value);
        } else if let Some(value) = directive_value(line, b"LEVEL:") {
            if let Ok(level) = value.parse::<f64>() {
                if let Some(existing) = result.iter_mut().find(|d| d.course == current) {
                    existing.level = level;
                } else {
                    result.push(ScannedDifficulty {
                        course: current.clone(),
                        level,
                    });
                }
            }
        }
    }
    result
}

/// Value of the first `prefix` line that has one ("TITLE:", "#TITLE:").
pub(crate) fn directive(text: &str, prefix: &str) -> Option<String> {
    text.lines()
        .filter_map(|line| line.trim_start_matches('\u{feff}').trim().strip_prefix(prefix))
        .map(str::trim)
        .find(|value| !value.is_empty())
        .map(String::from)
}

/// Start of git's hash of a file of `len` bytes ("blob <len>\\0", then the content).
pub(crate) fn git_hasher(len: u64) -> Sha1 {
    let mut hasher = Sha1::new();
    hasher.update(format!("blob {len}\0").as_bytes());
    hasher
}

/// Git blob SHA-1, as in the GitHub trees API.
pub(crate) fn git_blob_sha1(bytes: &[u8]) -> String {
    hex::encode(git_hasher(bytes.len() as u64).chain_update(bytes).finalize())
}

pub(crate) fn parse_unique_id(bytes: &[u8]) -> Option<String> {
    let text = decode_text(bytes);
    // Some uniqueID.json files in the wild contain stray control characters
    let cleaned: String = text.chars().filter(|c| !c.is_control()).collect();
    let value: serde_json::Value = serde_json::from_str(cleaned.trim()).ok()?;
    value.get("id")?.as_str().map(|s| s.to_string())
}

/// A file as a scan saw it: when its size and modification time are unchanged, what was
/// read from it is still right.
#[derive(Serialize, Deserialize, Clone, PartialEq, Debug)]
struct Stamp {
    name: String,
    len: u64,
    modified: u64,
}

impl Stamp {
    fn new(name: &str, meta: &Metadata) -> Option<Self> {
        let modified = meta.modified().ok()?.duration_since(UNIX_EPOCH).ok()?.as_nanos();
        Some(Stamp {
            name: name.to_string(),
            len: meta.len(),
            modified: u64::try_from(modified).ok()?,
        })
    }

    /// From the folder listing, which holds size and date on Windows; `name` as it is opened.
    fn of(entry: &DirEntry, name: &str) -> Option<Self> {
        let listed = entry.file_type().is_ok_and(|t| t.is_file());
        // a link's own size and date say nothing of its file
        let meta = if listed {
            entry.metadata()
        } else {
            std::fs::metadata(entry.path())
        };
        Self::new(name, &meta.ok()?)
    }
}

const CACHE_VERSION: u32 = 1;

#[derive(Serialize, Deserialize, Clone)]
struct CachedSong {
    stamps: Vec<Stamp>,
    song: ScannedSong,
}

#[derive(Serialize, Deserialize, Clone)]
struct CachedGenre {
    stamps: Vec<Stamp>,
    genre: ScannedGenre,
}

/// Per-folder results of the last scan; only changed folders are read again.
// tied to the hub version: a parser fix reaches unchanged songs
// sorted maps: an unchanged cache is written the same way
#[derive(Serialize, Deserialize)]
struct ScanCache {
    version: u32,
    #[serde(default)]
    hub: String,
    /// The library this cache is of, for removing the caches of libraries that are gone.
    #[serde(default)]
    root: Option<PathBuf>,
    songs: BTreeMap<String, CachedSong>,
    genres: BTreeMap<String, CachedGenre>,
}

impl Default for ScanCache {
    fn default() -> Self {
        Self {
            version: CACHE_VERSION,
            hub: env!("CARGO_PKG_VERSION").to_string(),
            root: None,
            songs: BTreeMap::new(),
            genres: BTreeMap::new(),
        }
    }
}

impl ScanCache {
    fn is_current(&self) -> bool {
        self.version == CACHE_VERSION && self.hub == env!("CARGO_PKG_VERSION")
    }

    fn is_empty(&self) -> bool {
        self.songs.is_empty() && self.genres.is_empty()
    }

    /// The cache on disk, and its bytes as they are, to tell whether it changed.
    fn load(path: &Path) -> (Self, Vec<u8>) {
        let bytes = std::fs::read(path).unwrap_or_default();
        let cache = serde_json::from_slice::<ScanCache>(&bytes)
            .ok()
            .filter(ScanCache::is_current)
            .unwrap_or_default();
        (cache, bytes)
    }
}

/// A scan cache unused this long, of a library not found, is removed.
const CACHE_UNUSED: Duration = Duration::from_secs(30 * 24 * 60 * 60);

/// Removes the scan caches of libraries not found, once unused for CACHE_UNUSED (the drive may
/// be unplugged), and temporary files a crash left.
pub fn prune_cache(dir: &Path) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    for entry in entries.flatten() {
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().into_owned();
        let stale = if name.ends_with(".tmp") {
            crate::download::older_than(&path, Duration::from_secs(24 * 60 * 60))
        } else if name.ends_with(".json") && crate::download::older_than(&path, CACHE_UNUSED) {
            let root = std::fs::read(&path)
                .ok()
                .and_then(|bytes| serde_json::from_slice::<ScanCache>(&bytes).ok())
                .and_then(|cache| cache.root);
            root.is_none_or(|root| !root.is_dir())
        } else {
            false
        };
        if stale {
            if let Err(e) = std::fs::remove_file(&path) {
                log::warn!("Could not remove {}: {}", path.display(), e);
            }
        }
    }
}

/// A song or genre folder of the library.
struct Folder {
    dir: PathBuf,
    rel_path: String,
    stamps: Vec<Stamp>,
    /// sorted; empty for a genre folder
    charts: Vec<PathBuf>,
    has_box_def: bool,
    has_preimage: bool,
}

/// What a folder holds.
enum Found {
    Song(ScannedSong),
    Genre(ScannedGenre),
}

impl Folder {
    fn read(&self) -> Found {
        if self.charts.is_empty() {
            Found::Genre(read_genre(
                &self.dir,
                &self.rel_path,
                self.has_box_def,
                self.has_preimage,
            ))
        } else {
            Found::Song(read_song(&self.dir, &self.rel_path, &self.charts))
        }
    }

    /// The last scan's result while the files are unchanged.
    fn cached(&self, cache: &ScanCache) -> Option<Found> {
        if self.charts.is_empty() {
            let cached = cache.genres.get(&self.rel_path)?;
            (cached.stamps == self.stamps).then(|| Found::Genre(cached.genre.clone()))
        } else {
            let cached = cache.songs.get(&self.rel_path)?;
            (cached.stamps == self.stamps).then(|| Found::Song(cached.song.clone()))
        }
    }
}

struct Scan<'a> {
    base: &'a Path,
    previous: &'a ScanCache,
    /// in walk order
    folders: Vec<Folder>,
    /// per folder; None until read
    found: Vec<Option<Found>>,
    /// folders already counted in a report
    reported: usize,
    songs_found: usize,
    /// Whether progress events carry the songs, or only the counts
    stream_songs: bool,
    pending: Vec<ScannedSong>,
    last_emit: Instant,
    emit: &'a mut dyn FnMut(ScanProgress),
}

impl Scan<'_> {
    /// Reports in walk order: up to the first folder not read yet.
    fn report(&mut self) {
        while let Some(Some(found)) = self.found.get(self.reported) {
            if let Found::Song(song) = found {
                self.songs_found += 1;
                if self.stream_songs {
                    self.pending.push(song.clone());
                }
            }
            self.reported += 1;
            self.emit(false);
        }
        self.emit(false);
    }

    fn emit(&mut self, force: bool) {
        // time-based batching; size cap bounds one event
        let due = self.last_emit.elapsed().as_millis() >= 150 || self.pending.len() >= 500;
        if !force && !due {
            return;
        }
        (self.emit)(ScanProgress {
            songs_found: self.songs_found,
            batch: std::mem::take(&mut self.pending),
        });
        self.last_emit = Instant::now();
    }

    /// Lists the folders under `dir`; unchanged ones are taken from the cache.
    fn walk(&mut self, dir: PathBuf) {
        self.report();
        let Ok(entries) = std::fs::read_dir(&dir) else { return };

        let mut subdirs: Vec<(String, PathBuf)> = Vec::new();
        let mut charts: Vec<(PathBuf, Option<Stamp>)> = Vec::new();
        let (mut unique_id, mut box_def, mut preimage) = (None, None, None);
        for entry in entries.flatten() {
            let Ok(file_type) = entry.file_type() else { continue };
            let file_name = entry.file_name().to_string_lossy().into_owned();
            if file_type.is_dir() {
                subdirs.push((file_name, entry.path()));
                continue;
            }
            let name = file_name.to_lowercase();
            if name == "uniqueid.json" {
                // the exact name first, where both can exist
                if unique_id.is_none() || file_name == "uniqueID.json" {
                    unique_id = Some(entry);
                }
            } else if !file_type.is_file() {
                continue;
            } else if is_chart_file(&name) {
                charts.push((entry.path(), Stamp::of(&entry, &file_name)));
            } else if name == "box.def" {
                box_def = Some(entry);
            } else if name == "default.png" {
                preimage = Some(entry);
            }
        }

        let rel_path = dir
            .strip_prefix(self.base)
            .map(|r| r.to_string_lossy().replace('\\', "/"))
            .unwrap_or_default();
        // the library root is never a song: a loose .tja in Songs/ would end the walk
        if !rel_path.is_empty() {
            // one song: its subfolders (replays, extra assets) belong to it
            let is_song = !charts.is_empty();
            charts.sort_by(|a, b| a.0.cmp(&b.0));
            let (charts, mut stamps): (Vec<_>, Vec<_>) = charts.into_iter().unzip();
            let (has_box_def, has_preimage) = (box_def.is_some(), preimage.is_some());
            if is_song {
                stamps.push(unique_id.and_then(|entry| Stamp::of(&entry, "uniqueID.json")));
            } else {
                stamps.push(box_def.and_then(|entry| Stamp::of(&entry, "box.def")));
                stamps.push(preimage.and_then(|entry| Stamp::of(&entry, "default.png")));
            }
            let folder = Folder {
                dir,
                rel_path,
                stamps: stamps.into_iter().flatten().collect(),
                charts,
                has_box_def,
                has_preimage,
            };
            self.found.push(folder.cached(self.previous));
            self.folders.push(folder);
            self.report();
            if is_song {
                return;
            }
        }
        subdirs.sort_by(|a, b| compare_names(&a.0, &b.0));
        for (_, sub) in subdirs {
            self.walk(sub);
        }
    }

    /// Reads the folders the cache did not have.
    // side by side: an antivirus checks each new file as it is opened
    fn read_new(&mut self) {
        let folders = std::mem::take(&mut self.folders);
        let new: Vec<usize> = (0..folders.len()).filter(|&ix| self.found[ix].is_none()).collect();
        let threads = std::thread::available_parallelism().map_or(4, |n| n.get().clamp(4, 8));
        let (new, to_read, next) = (&new, &folders, &AtomicUsize::new(0));
        let (tx, rx) = mpsc::channel();
        std::thread::scope(|scope| {
            for _ in 0..threads.min(new.len()) {
                let tx = tx.clone();
                scope.spawn(move || {
                    while let Some(&ix) = new.get(next.fetch_add(1, Ordering::Relaxed)) {
                        if tx.send((ix, to_read[ix].read())).is_err() {
                            break;
                        }
                    }
                });
            }
            drop(tx);
            for (ix, found) in rx {
                #[cfg(test)]
                if matches!(found, Found::Song(_)) {
                    SONGS_READ.with(|read| read.set(read.get() + 1));
                }
                self.found[ix] = Some(found);
                self.report();
            }
        });
        self.folders = folders;
    }
}

#[cfg(test)]
thread_local! {
    // Song folders read by scans of this thread, for tests to tell a count from a scan
    static SONGS_READ: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// .tja, Dan course (.optktcm) or tower (.optktct); name in lower case.
pub(crate) fn is_chart_file(name: &str) -> bool {
    [".tja", ".optktcm", ".optktct"]
        .iter()
        .any(|extension| name.ends_with(extension))
}

/// What a Dan course (.optktcm) or tower (.optktct) says of itself. A tower has no title
/// of its own: its song's is in the catalog.
#[derive(Deserialize, Default)]
struct JsonChart {
    title: Option<String>,
    level: Option<f64>,
    side: Option<String>,
}

/// The title, levels and tower side of a game JSON chart, under `course` (Dan or Tower).
fn read_json_chart(bytes: &[u8], course: &str) -> (Option<String>, Vec<ScannedDifficulty>, Option<TowerSide>) {
    let bytes = bytes.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(bytes);
    let chart: JsonChart = serde_json::from_slice(bytes).unwrap_or_default();
    let difficulties = chart
        .level
        .map(|level| ScannedDifficulty {
            course: course.to_string(),
            level,
        })
        .into_iter()
        .collect();
    (
        chart.title.filter(|t| !t.trim().is_empty()),
        difficulties,
        chart.side.as_deref().map(normalize_side),
    )
}

/// Reads a song folder: the hash of each chart, and the title, levels and tower side of
/// the first.
fn read_song(dir: &Path, rel_path: &str, chart_files: &[PathBuf]) -> ScannedSong {
    let mut tja_md5s = Vec::with_capacity(chart_files.len());
    let mut title = None;
    let mut difficulties = Vec::new();
    let mut side = None;
    for (index, chart) in chart_files.iter().enumerate() {
        if let Ok(bytes) = std::fs::read(chart) {
            tja_md5s.push(hex::encode(Md5::digest(&bytes)));
            if index == 0 {
                let extension = chart
                    .extension()
                    .and_then(|e| e.to_str())
                    .unwrap_or("")
                    .to_ascii_lowercase();
                (title, difficulties, side) = match extension.as_str() {
                    "optktcm" => read_json_chart(&bytes, "Dan"),
                    "optktct" => read_json_chart(&bytes, "Tower"),
                    _ => {
                        let head = &bytes[..bytes.len().min(64 * 1024)];
                        (
                            directive(&decode_text(head), "TITLE:"),
                            parse_difficulties(&bytes),
                            parse_side(&bytes),
                        )
                    }
                };
            }
        }
    }
    let unique_id = std::fs::read(dir.join("uniqueID.json"))
        .ok()
        .and_then(|bytes| parse_unique_id(&bytes));
    ScannedSong {
        rel_path: rel_path.to_string(),
        unique_id,
        title,
        tja_md5s,
        difficulties,
        side,
    }
}

fn read_genre(dir: &Path, rel_path: &str, has_box_def: bool, has_preimage: bool) -> ScannedGenre {
    let mut box_def_sha1 = None;
    let mut title = None;
    if has_box_def {
        if let Ok(bytes) = std::fs::read(dir.join("box.def")) {
            box_def_sha1 = Some(git_blob_sha1(&bytes));
            title = directive(&decode_text(&bytes), "#TITLE:");
        }
    }
    let preimage_sha1 = if has_preimage {
        std::fs::read(dir.join("default.png"))
            .ok()
            .map(|bytes| git_blob_sha1(&bytes))
    } else {
        None
    };
    ScannedGenre {
        rel_path: rel_path.to_string(),
        title,
        box_def_sha1,
        preimage_sha1,
    }
}

/// Where the scan cache of the library at `base` is kept.
fn cache_file(cache_dir: &Path, base: &Path) -> PathBuf {
    let key = std::fs::canonicalize(base).unwrap_or_else(|_| base.to_path_buf());
    let name = hex::encode(Sha1::digest(key.to_string_lossy().as_bytes()));
    cache_dir.join("scan").join(format!("{name}.json"))
}

/// Scans the library at `base_dir`; reports carry songs when `stream_songs` is set and there
/// is no cache yet.
pub async fn scan_songs(
    guard: &Guard,
    base_dir: &Path,
    stream_songs: bool,
    on_progress: ScanProgressFn,
) -> Result<ScanResult> {
    let base = guard.checked(base_dir)?;
    let cache_path = cache_file(&guard.paths().cache_dir, &base);
    blocking(move || {
        if !base.is_dir() {
            return Ok::<_, Error>(ScanResult::default());
        }
        let (previous, previous_bytes) = ScanCache::load(&cache_path);
        let stream = stream_songs && previous.is_empty();
        let (songs, genres, mut cache) = collect_tree(&base, &previous, stream, &mut |p| on_progress(p));
        cache.root = Some(base.clone());
        // best effort: without it the next scan reads everything again
        let saved = serde_json::to_vec(&cache).map_err(|e| e.to_string()).and_then(|bytes| {
            // unchanged: only dated, for `prune_cache`
            if bytes == previous_bytes {
                crate::download::touch(&cache_path).map_err(|e| e.to_string())
            } else {
                crate::writes::write_atomic(&cache_path, &bytes)
            }
        });
        if let Err(e) = saved {
            log::warn!("Could not keep the scan cache: {}", e);
        }
        Ok(ScanResult { songs, genres })
    })
    .await
}

fn count_songs_in(base: &Path) -> usize {
    let mut found = Vec::new();
    crate::fsops::collect_song_dirs(base, &mut found);
    found.len()
}

/// Song folders under base_dir, counted without reading them.
pub async fn count_songs(guard: &Guard, base_dir: &Path) -> Result<usize> {
    let base = guard.checked(base_dir)?;
    blocking(move || Ok::<_, Error>(count_songs_in(&base))).await
}

/// Walks the library under `base`, streaming progress through `emit`, and returns the
/// full set of scanned songs and genre folders, and the cache for the next scan.
fn collect_tree(
    base: &Path,
    previous: &ScanCache,
    stream_songs: bool,
    emit: &mut dyn FnMut(ScanProgress),
) -> (Vec<ScannedSong>, Vec<ScannedGenre>, ScanCache) {
    let mut scan = Scan {
        base,
        previous,
        folders: Vec::new(),
        found: Vec::new(),
        reported: 0,
        songs_found: 0,
        stream_songs,
        pending: Vec::new(),
        last_emit: Instant::now(),
        emit,
    };
    scan.walk(base.to_path_buf());
    scan.read_new();
    scan.emit(true);

    let (mut songs, mut genres, mut cache) = (Vec::new(), Vec::new(), ScanCache::default());
    for (folder, found) in scan.folders.into_iter().zip(scan.found) {
        let (rel_path, stamps) = (folder.rel_path, folder.stamps);
        match found {
            Some(Found::Song(song)) => {
                songs.push(song.clone());
                cache.songs.insert(rel_path, CachedSong { stamps, song });
            }
            Some(Found::Genre(genre)) => {
                genres.push(genre.clone());
                cache.genres.insert(rel_path, CachedGenre { stamps, genre });
            }
            None => {}
        }
    }
    (songs, genres, cache)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn git_blob_sha1_matches_known_vectors() {
        // `git hash-object` of empty content and of "hello\n"
        assert_eq!(git_blob_sha1(b""), "e69de29bb2d1d6434b8b29ae775ad8c2e48c5391");
        assert_eq!(git_blob_sha1(b"hello\n"), "ce013625030ba8dba906f756967f9e9ca394464a");
    }

    #[test]
    fn reads_titles_of_charts_and_box_defs() {
        assert_eq!(
            directive("// comment\nTITLE:Test Song\nSUBTITLE:--x", "TITLE:"),
            Some("Test Song".to_string())
        );
        assert_eq!(
            directive("#TITLE:J-Pop\n#GENRE:01\n", "#TITLE:"),
            Some("J-Pop".to_string())
        );
        assert_eq!(directive("no title here\nTITLE: \n", "TITLE:"), None);
    }

    #[test]
    fn decodes_utf8_bom_and_shift_jis() {
        let with_bom = [0xEF, 0xBB, 0xBF, b'T', b'I', b'T', b'L', b'E', b':', b'A'];
        assert_eq!(decode_text(&with_bom), "TITLE:A");
        // "タイトル" in Shift_JIS
        let sjis = [0x83, 0x5E, 0x83, 0x43, 0x83, 0x67, 0x83, 0x8B];
        assert_eq!(decode_text(&sjis), "タイトル");
    }

    #[test]
    fn parses_unique_id_with_control_chars() {
        assert_eq!(parse_unique_id(b"{\"id\": \"abc123\"}"), Some("abc123".to_string()));
        assert_eq!(
            parse_unique_id(b"\xEF\xBB\xBF{\"id\": \"abc123\"}\x00"),
            Some("abc123".to_string())
        );
        assert_eq!(parse_unique_id(b"not json"), None);
    }

    fn write(path: &std::path::Path, content: &str) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, content).unwrap();
    }

    #[test]
    fn parses_named_and_numeric_courses() {
        let tja = "TITLE:X\nCOURSE:Oni\nLEVEL:9\n#START\n#END\nCOURSE:2\nLEVEL:6 // comment\n";
        let diffs = parse_difficulties(tja.as_bytes());
        assert_eq!(diffs.len(), 2);
        assert!(diffs.iter().any(|d| d.course == "Oni" && d.level == 9.0));
        assert!(diffs.iter().any(|d| d.course == "Hard" && d.level == 6.0));
    }

    #[test]
    fn level_before_course_defaults_to_oni() {
        let diffs = parse_difficulties(b"TITLE:X\nLEVEL:8\n");
        assert_eq!(diffs.len(), 1);
        assert_eq!(diffs[0].course, "Oni");
        assert_eq!(diffs[0].level, 8.0);
    }

    #[test]
    fn parses_fractional_levels() {
        let diffs = parse_difficulties(b"COURSE:Oni\nLEVEL:10.6\n");
        assert_eq!(diffs.len(), 1);
        assert!((diffs[0].level - 10.6).abs() < 1e-9);
    }

    #[test]
    fn parses_tower_side() {
        assert_eq!(parse_side(b"TITLE:T\nSIDE:Ex\nCOURSE:Tower\n"), Some(TowerSide::Ex));
        assert_eq!(parse_side(b"SIDE:2\n"), Some(TowerSide::Ex));
        assert_eq!(parse_side(b"SIDE:1\n"), Some(TowerSide::Normal));
        // Anything that is not the Ex side is the Sweet side
        assert_eq!(parse_side(b"SIDE:whatever\n"), Some(TowerSide::Normal));
        assert_eq!(parse_side(b"TITLE:no side\n"), None);
    }

    #[test]
    fn a_loose_tja_at_the_library_root_does_not_hide_the_songs() {
        let tmp = tempfile::tempdir().unwrap();
        let base = tmp.path();

        // a chart straight in Songs/ must not end the walk
        write(&base.join("Stray.tja"), "TITLE:Stray\n");
        write(&base.join("01 Pop/box.def"), "#TITLE:Pop");
        write(&base.join("01 Pop/Song A/song.tja"), "TITLE:A\n");
        write(&base.join("02 Anime/Song B/song.tja"), "TITLE:B\n");

        let (songs, genres, _) = collect_tree(base, &ScanCache::default(), true, &mut |_| {});

        let mut paths: Vec<&str> = songs.iter().map(|s| s.rel_path.as_str()).collect();
        paths.sort();
        assert_eq!(
            paths,
            vec!["01 Pop/Song A", "02 Anime/Song B"],
            "songs below the root must still be found"
        );
        // The root itself is never a song, so it never appears as one
        assert!(!songs.iter().any(|s| s.rel_path.is_empty()));
        let genre_paths: Vec<&str> = genres.iter().map(|g| g.rel_path.as_str()).collect();
        assert!(genre_paths.contains(&"01 Pop"));
    }

    #[test]
    fn song_with_asset_and_replay_subfolders_is_one_song_not_folders() {
        let tmp = tempfile::tempdir().unwrap();
        let base = tmp.path();

        // A genre folder holding one song that ships extra subfolders
        write(&base.join("01 Pop/box.def"), "#TITLE:Pop");
        write(&base.join("01 Pop/Adulation/oni.tja"), "TITLE:Adulation\n");
        write(&base.join("01 Pop/Adulation/uniqueID.json"), "{\"id\":\"adu\"}");
        // Its asset + replay subfolders must NOT become their own songs/genres
        write(&base.join("01 Pop/Adulation/assets/bg.png"), "img");
        write(&base.join("01 Pop/Adulation/replay/p1.rpl"), "replay");

        let (songs, genres, _) = collect_tree(base, &ScanCache::default(), true, &mut |_| {});

        // Exactly one song, at the song folder itself
        assert_eq!(songs.len(), 1);
        assert_eq!(songs[0].rel_path, "01 Pop/Adulation");
        assert_eq!(songs[0].unique_id.as_deref(), Some("adu"));

        // The only genre is the real one; the song's subfolders are not listed
        let genre_paths: Vec<&str> = genres.iter().map(|g| g.rel_path.as_str()).collect();
        assert_eq!(genre_paths, vec!["01 Pop"]);
        assert!(!genre_paths.iter().any(|p| p.contains("Adulation")));
    }

    #[test]
    fn dan_courses_and_towers_are_songs_hashed_like_the_catalog() {
        let tmp = tempfile::tempdir().unwrap();
        let base = tmp.path();
        let dan =
            "\u{feff}{\n\t\"title\": \"初級\",\n\t\"subtitle\": \"Tenth Kyuu\",\n\t\"level\": 1,\n\t\"charts\": []\n}";
        let tower = "{\n\t\"id\": \"abc\",\n\t\"difficulty\": \"normal\",\n\t\"level\": 2,\n\t\"life\": 9,\n\t\"side\": \"ex\"\n}";
        write(&base.join("S1 Dan-i Dojo/01. 10th Kyuu/10thKyuu.optktcm"), dan);
        write(
            &base.join("S1 Dan-i Dojo/01. 10th Kyuu/uniqueID.json"),
            "{\"id\":\"dan10\"}",
        );
        write(&base.join("S2 Taiko Towers/Next To You/tower.OPTKTCT"), tower);

        let (songs, genres, _) = collect_tree(base, &ScanCache::default(), false, &mut |_| {});
        let song = |rel: &str| {
            songs
                .iter()
                .find(|s| s.rel_path == rel)
                .unwrap_or_else(|| panic!("{rel} not found"))
        };
        let md5 = |text: &str| hex::encode(Md5::digest(text.as_bytes()));

        let dan_song = song("S1 Dan-i Dojo/01. 10th Kyuu");
        assert_eq!(dan_song.unique_id.as_deref(), Some("dan10"));
        assert_eq!(dan_song.tja_md5s, vec![md5(dan)]);
        assert_eq!(dan_song.title.as_deref(), Some("初級"));
        assert_eq!(
            dan_song
                .difficulties
                .iter()
                .map(|d| (d.course.as_str(), d.level))
                .collect::<Vec<_>>(),
            vec![("Dan", 1.0)]
        );

        let tower_song = song("S2 Taiko Towers/Next To You");
        assert_eq!(tower_song.tja_md5s, vec![md5(tower)]);
        assert_eq!(tower_song.title, None);
        assert_eq!(
            tower_song
                .difficulties
                .iter()
                .map(|d| (d.course.as_str(), d.level))
                .collect::<Vec<_>>(),
            vec![("Tower", 2.0)]
        );
        assert_eq!(tower_song.side, Some(TowerSide::Ex));

        // neither is a genre folder
        let mut genre_paths: Vec<&str> = genres.iter().map(|g| g.rel_path.as_str()).collect();
        genre_paths.sort();
        assert_eq!(genre_paths, vec!["S1 Dan-i Dojo", "S2 Taiko Towers"]);

        // Migration moves them as songs too
        let mut dirs = Vec::new();
        crate::fsops::collect_song_dirs(base, &mut dirs);
        dirs.sort();
        assert_eq!(
            dirs,
            vec![
                base.join("S1 Dan-i Dojo/01. 10th Kyuu"),
                base.join("S2 Taiko Towers/Next To You")
            ]
        );
    }

    #[test]
    fn a_cache_kept_on_disk_is_used_and_a_changed_date_is_noticed() {
        let tmp = tempfile::tempdir().unwrap();
        let base = tmp.path().join("Songs");
        let chart = base.join("01 Pop/A/a.tja");
        write(&chart, "TITLE:A\n");
        let written = std::fs::metadata(&chart).unwrap().modified().unwrap();

        let (_, _, cache) = collect_tree(&base, &ScanCache::default(), false, &mut |_| {});
        let file = tmp.path().join("cache.json");
        std::fs::write(&file, serde_json::to_vec(&cache).unwrap()).unwrap();
        let (loaded, bytes) = ScanCache::load(&file);
        assert!(!loaded.is_empty());
        assert_eq!(
            bytes,
            serde_json::to_vec(&loaded).unwrap(),
            "reloaded, the cache would be written again"
        );

        // Same size and date: taken from the cache, not read
        let set_date = |date: std::time::SystemTime| {
            std::fs::File::options()
                .write(true)
                .open(&chart)
                .unwrap()
                .set_modified(date)
                .unwrap()
        };
        write(&chart, "TITLE:Z\n");
        set_date(written);
        let (songs, _, _) = collect_tree(&base, &loaded, false, &mut |_| {});
        assert_eq!(songs[0].title.as_deref(), Some("A"));

        // Another date: read again
        set_date(written + Duration::from_secs(60));
        let (songs, _, _) = collect_tree(&base, &loaded, false, &mut |_| {});
        assert_eq!(songs[0].title.as_deref(), Some("Z"));
    }

    #[test]
    fn a_folder_unchanged_since_the_last_scan_is_not_read_again() {
        let tmp = tempfile::tempdir().unwrap();
        let base = tmp.path();
        write(&base.join("01 Pop/box.def"), "#TITLE:Pop");
        write(&base.join("01 Pop/A/a.tja"), "TITLE:A\n");
        write(&base.join("01 Pop/B/b.tja"), "TITLE:B\n");

        let (_, _, mut cache) = collect_tree(base, &ScanCache::default(), true, &mut |_| {});
        assert_eq!(cache.songs.len(), 2);
        assert_eq!(cache.genres.len(), 1);

        // What the cache says is used as long as the files match it
        cache.songs.get_mut("01 Pop/A").unwrap().song.title = Some("From the cache".into());
        let (songs, _, _) = collect_tree(base, &cache, true, &mut |_| {});
        let a = songs.iter().find(|s| s.rel_path == "01 Pop/A").unwrap();
        assert_eq!(a.title.as_deref(), Some("From the cache"));

        // A chart rewritten (another size) is read again
        write(&base.join("01 Pop/A/a.tja"), "TITLE:A, edited\n");
        let (songs, _, next) = collect_tree(base, &cache, true, &mut |_| {});
        let a = songs.iter().find(|s| s.rel_path == "01 Pop/A").unwrap();
        assert_eq!(a.title.as_deref(), Some("A, edited"));

        // A song gone from the disk is gone from the next cache
        std::fs::remove_dir_all(base.join("01 Pop/B")).unwrap();
        let (_, _, after) = collect_tree(base, &next, true, &mut |_| {});
        assert!(!after.songs.contains_key("01 Pop/B"));
    }

    #[test]
    fn progress_carries_songs_only_when_they_are_shown_live() {
        let tmp = tempfile::tempdir().unwrap();
        write(&tmp.path().join("01 Pop/A/a.tja"), "TITLE:A\n");
        for stream in [true, false] {
            let mut streamed = 0;
            let (songs, _, _) = collect_tree(tmp.path(), &ScanCache::default(), stream, &mut |progress| {
                streamed += progress.batch.len();
            });
            assert_eq!(songs.len(), 1);
            assert_eq!(streamed, if stream { 1 } else { 0 });
        }
    }

    // linux lists a folder in no order; windows puts "_" after the letters
    #[test]
    fn folders_are_walked_in_name_order() {
        let tmp = tempfile::tempdir().unwrap();
        for name in ["b", "A", "_c", "Song 10", "Song 02"] {
            write(&tmp.path().join(format!("Mine/{name}/a.tja")), "TITLE:Song\n");
        }
        let (songs, _, _) = collect_tree(tmp.path(), &ScanCache::default(), false, &mut |_| {});
        let names: Vec<_> = songs.iter().map(|s| s.rel_path.as_str()).collect();
        assert_eq!(names, ["Mine/_c", "Mine/A", "Mine/b", "Mine/Song 02", "Mine/Song 10"]);
    }

    #[test]
    fn songs_read_side_by_side_keep_the_walk_order() {
        let tmp = tempfile::tempdir().unwrap();
        for i in 0..120 {
            let song = format!("{:02} Genre/Song {i:03}", i % 7);
            // sizes differ, so do the reading times
            let chart = format!("TITLE:{i}\n{}", "0,\n".repeat((i * 37 % 50) * 200));
            write(&tmp.path().join(&song).join("a.tja"), &chart);
            write(&tmp.path().join(format!("{:02} Genre/box.def", i % 7)), "#TITLE:G\n");
        }
        let (mut streamed, mut counts) = (Vec::new(), Vec::new());
        let (songs, genres, cache) = collect_tree(tmp.path(), &ScanCache::default(), true, &mut |p| {
            counts.push(p.songs_found);
            streamed.extend(p.batch);
        });
        assert_eq!((songs.len(), genres.len()), (120, 7));
        assert_eq!(streamed, songs);
        assert!(counts.is_sorted());
        assert_eq!(counts.last(), Some(&120));
        // the walk alone gives the same order
        let (again, _, _) = collect_tree(tmp.path(), &cache, false, &mut |_| {});
        assert_eq!(again, songs);
    }

    #[cfg(unix)]
    #[test]
    fn a_linked_id_file_is_stamped_by_its_target() {
        let tmp = tempfile::tempdir().unwrap();
        let base = tmp.path().join("Songs");
        let id = tmp.path().join("id.json");
        write(&base.join("01/A/a.tja"), "TITLE:A\n");
        write(&id, r#"{"id":"one"}"#);
        std::os::unix::fs::symlink(&id, base.join("01/A/uniqueID.json")).unwrap();
        let (songs, _, cache) = collect_tree(&base, &ScanCache::default(), false, &mut |_| {});
        assert_eq!(songs[0].unique_id.as_deref(), Some("one"));
        write(&id, r#"{"id":"another"}"#);
        let (songs, _, _) = collect_tree(&base, &cache, false, &mut |_| {});
        assert_eq!(songs[0].unique_id.as_deref(), Some("another"));
    }

    #[test]
    fn songs_are_counted_without_being_read() {
        let tmp = tempfile::tempdir().unwrap();
        for rel in ["Loose.tja", "01 Pop/A/a.tja", "01 Pop/A/extra/x.tja", "02/B/b.tja"] {
            write(&tmp.path().join(rel), "TITLE:Song\n");
        }
        let read = || SONGS_READ.with(|read| read.get());
        let before = read();
        assert_eq!(count_songs_in(tmp.path()), 2);
        assert_eq!(read(), before);
        // And the counter does see a scan's reads
        let _ = collect_tree(tmp.path(), &ScanCache::default(), false, &mut |_| {});
        assert!(read() > before);
    }

    #[test]
    fn the_caches_of_libraries_that_are_gone_are_removed() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("scan");
        std::fs::create_dir_all(&dir).unwrap();
        let library = tmp.path().join("Songs");
        std::fs::create_dir_all(&library).unwrap();
        let write =
            |name: &str, cache: &ScanCache| std::fs::write(dir.join(name), serde_json::to_vec(cache).unwrap()).unwrap();

        let gone = tmp.path().join("Old Songs");
        write(
            "kept.json",
            &ScanCache {
                root: Some(library.clone()),
                ..ScanCache::default()
            },
        );
        write(
            "moved.json",
            &ScanCache {
                root: Some(gone.clone()),
                ..ScanCache::default()
            },
        );
        // A drive not plugged in at this start: its cache was used a moment ago
        write(
            "unplugged.json",
            &ScanCache {
                root: Some(gone.clone()),
                ..ScanCache::default()
            },
        );
        // Another Hub's cache of a library that exists, replaced by its next scan
        write(
            "other.json",
            &ScanCache {
                hub: "0.2.10".into(),
                root: Some(library.clone()),
                ..ScanCache::default()
            },
        );
        // Written by a Hub that recorded no library
        write(
            "unknown.json",
            &ScanCache {
                hub: "0.2.10".into(),
                ..ScanCache::default()
            },
        );
        std::fs::write(dir.join("kept.json.1-1.tmp"), "half").unwrap();
        let long_ago = std::time::SystemTime::now() - Duration::from_secs(40 * 24 * 60 * 60);
        for name in ["kept.json", "moved.json", "other.json", "unknown.json"] {
            std::fs::File::options()
                .write(true)
                .open(dir.join(name))
                .unwrap()
                .set_modified(long_ago)
                .unwrap();
        }

        prune_cache(&dir);
        let mut left: Vec<String> = std::fs::read_dir(&dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        left.sort();
        // A temporary file only goes once it is a day old
        assert_eq!(left, ["kept.json", "kept.json.1-1.tmp", "other.json", "unplugged.json"]);
    }

    #[test]
    fn a_cache_is_tied_to_the_hub_that_wrote_it() {
        assert!(ScanCache::default().is_current());
        assert!(!ScanCache {
            hub: "0.2.10".into(),
            ..ScanCache::default()
        }
        .is_current());
        // The same content is written the same way, so an unchanged cache is not rewritten
        let filled = |keys: &[&str]| {
            let mut cache = ScanCache::default();
            for key in keys {
                let genre = ScannedGenre {
                    rel_path: key.to_string(),
                    title: None,
                    box_def_sha1: None,
                    preimage_sha1: None,
                };
                cache.genres.insert(
                    key.to_string(),
                    CachedGenre {
                        stamps: Vec::new(),
                        genre,
                    },
                );
            }
            serde_json::to_vec(&cache).unwrap()
        };
        assert_eq!(filled(&["x", "y", "z"]), filled(&["z", "x", "y"]));
    }
}
