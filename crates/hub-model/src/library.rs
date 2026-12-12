//! Song library tree: scanned charts and catalog songs merged, with counts and edit rights.
//!
//! A catalog entry's `tjaFolderPath` is the path it installs to under the shared Songs
//! folder, so both sources share one tree. Counts never depend on a scope or search.

use std::cmp::Ordering;
use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

pub use crate::format::format_size;
use crate::types::{Course, Levels, LocalSong, ScannedGenre, ScannedSong, SoundtrackEntry, TowerSide};

/// The five courses a normal chart has, in the order the game lists them.
pub const MAIN_COURSES: [Course; 5] = Course::MAIN;
pub const ALL_COURSES: [Course; 7] = Course::ALL;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EntryStatus {
    Available,
    Installed,
    Outdated,
    Custom,
}

/// What the scope switch above the list shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Scope {
    All,
    Installed,
    Updates,
}

/// What a folder's sort prefix says the collection is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CollectionKind {
    Chapter,
    Dojo,
    Collab,
    Event,
    Extra,
    Plain,
}

/// Dan and Tower collections take user content though the soundtrack owns them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Special {
    Dan,
    Tower,
}

#[derive(Debug, Clone, PartialEq)]
pub struct LibraryEntry {
    /// Stable per row: the install path on disk, else the catalog id.
    pub key: String,
    pub label: String,
    pub subtitle: Option<String>,
    /// Folder of this chart relative to the shared Songs folder, "/" separated.
    pub rel_path: String,
    pub status: EntryStatus,
    pub installed: bool,
    pub levels: Levels,
    /// In the Secret Vault: shown as the game shows it ([`vault_slots`]).
    pub vault: bool,
    pub side: Option<TowerSide>,
    pub catalog: Option<Arc<SoundtrackEntry>>,
    pub local: Option<LocalSong>,
    /// Download size in MB; only meaningful for something not yet on disk.
    pub download_mb: f64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct LibraryFolder {
    pub name: String,
    /// box.def title when there is one, else the folder name with its sort prefix cut.
    pub label: String,
    /// The raw on-disk name.
    pub raw_name: String,
    pub kind: CollectionKind,
    pub rel_path: String,
    pub children: BTreeMap<String, LibraryFolder>,
    pub entries: Vec<LibraryEntry>,
    /// Totals over every descendant.
    pub installed_count: usize,
    pub total_count: usize,
    pub outdated_count: usize,
    /// MB still to download under here, updates included.
    pub pending_mb: f64,
    /// Charts still to download under here, updates included.
    pub pending_count: usize,
    pub exists_locally: bool,
    /// The scanner found this exact folder on disk, even when it holds no charts.
    pub on_disk: bool,
    /// The soundtrack owns this folder, at any depth.
    pub official: bool,
    pub special: Option<Special>,
    /// A subfolder may be created here.
    pub can_add_folder: bool,
    /// A chart may be dropped here.
    pub can_add_charts: bool,
}

impl LibraryFolder {
    /// Children in display order.
    pub fn sorted_children(&self) -> Vec<&LibraryFolder> {
        let mut list: Vec<&LibraryFolder> = self.children.values().collect();
        list.sort_by(|a, b| compare_names(&a.name, &b.name));
        list
    }

    // every field but the entries and children
    fn shell(&self) -> LibraryFolder {
        LibraryFolder {
            name: self.name.clone(),
            label: self.label.clone(),
            raw_name: self.raw_name.clone(),
            kind: self.kind,
            rel_path: self.rel_path.clone(),
            children: BTreeMap::new(),
            entries: Vec::new(),
            installed_count: self.installed_count,
            total_count: self.total_count,
            outdated_count: self.outdated_count,
            pending_mb: self.pending_mb,
            pending_count: self.pending_count,
            exists_locally: self.exists_locally,
            on_disk: self.on_disk,
            official: self.official,
            special: self.special,
            can_add_folder: self.can_add_folder,
            can_add_charts: self.can_add_charts,
        }
    }
}

/// Name order for lists: case-insensitive, then exact.
pub fn compare_names(a: &str, b: &str) -> Ordering {
    a.to_lowercase().cmp(&b.to_lowercase()).then_with(|| a.cmp(b))
}

/// Removes the game's inline colour markup (`<c.#d3d3d3>名人</c>`) from a title, for display.
pub fn strip_color_tags(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find('<') {
        out.push_str(&rest[..at]);
        let tag = &rest[at + 1..];
        match color_tag_len(tag) {
            Some(len) => rest = &tag[len..],
            None => {
                out.push('<');
                rest = tag;
            }
        }
    }
    out.push_str(rest);
    out.trim().to_string()
}

// length after '<' of "/?c(\.[^>]*)?>" (case-insensitive), when it is one
fn color_tag_len(tag: &str) -> Option<usize> {
    let b = tag.as_bytes();
    let mut i = usize::from(b.first() == Some(&b'/'));
    if !matches!(b.get(i), Some(b'c' | b'C')) {
        return None;
    }
    i += 1;
    match b.get(i)? {
        b'>' => Some(i + 1),
        b'.' => tag[i..].find('>').map(|end| i + end + 1),
        _ => None,
    }
}

/// Splits the game's sort prefix ("01 Chapter I", "S1 Dan-i Dojo", "L1 Collaborations")
/// off a folder name.
pub fn read_prefix(name: &str) -> (CollectionKind, String) {
    let plain = || (CollectionKind::Plain, name.to_string());
    let b = name.as_bytes();
    let digits = |from: usize, max: usize| b[from..].iter().take(max).take_while(|c| c.is_ascii_digit()).count();

    let token_len = if b.first().is_some_and(u8::is_ascii_digit) {
        digits(0, 2)
    } else if matches!(b.first(), Some(b'S' | b'L' | b'E' | b'C')) {
        1 + digits(1, 2)
    } else {
        return plain();
    };
    let token = &name[..token_len];
    let after = &name[token_len..];
    let rest = after.trim_start_matches(is_prefix_separator);
    if rest.len() == after.len() || rest.trim().is_empty() {
        return plain();
    }
    let kind = if token.bytes().all(|c| c.is_ascii_digit()) {
        CollectionKind::Chapter
    } else {
        match b[0] {
            b'S' => CollectionKind::Dojo,
            b'L' => CollectionKind::Collab,
            b'E' => CollectionKind::Event,
            _ => CollectionKind::Extra,
        }
    };
    (kind, rest.trim().to_string())
}

fn is_prefix_separator(c: char) -> bool {
    c.is_whitespace() || matches!(c, '.' | '_' | '-' | '\u{feff}')
}

fn make_folder(name: &str, rel_path: &str) -> LibraryFolder {
    let (kind, label) = read_prefix(name);
    LibraryFolder {
        name: name.to_string(),
        label: strip_color_tags(&label),
        raw_name: name.to_string(),
        kind,
        rel_path: rel_path.to_string(),
        children: BTreeMap::new(),
        entries: Vec::new(),
        installed_count: 0,
        total_count: 0,
        outdated_count: 0,
        pending_mb: 0.0,
        pending_count: 0,
        exists_locally: false,
        on_disk: false,
        official: false,
        special: None,
        can_add_folder: false,
        can_add_charts: false,
    }
}

fn folder_at<'a>(root: &'a mut LibraryFolder, rel_path: &str) -> &'a mut LibraryFolder {
    let mut node = root;
    let mut walked = String::new();
    for part in rel_path.split('/').filter(|p| !p.is_empty()) {
        if !walked.is_empty() {
            walked.push('/');
        }
        walked.push_str(part);
        node = node
            .children
            .entry(part.to_string())
            .or_insert_with(|| make_folder(part, &walked));
    }
    node
}

fn parent_of(rel_path: &str) -> &str {
    rel_path.rfind('/').map_or("", |at| &rel_path[..at])
}

/// The soundtrack stores paths with backslashes; on disk the Hub uses "/".
pub fn catalog_rel_path(entry: &SoundtrackEntry) -> String {
    entry.tja_folder_path.replace('\\', "/")
}

fn scanned_levels(song: &ScannedSong) -> Levels {
    song.difficulties
        .iter()
        .filter_map(|d| Course::from_name(&d.course).map(|c| (c, d.level)))
        .collect()
}

/// Display name for an entry (None for a custom chart), with its fallback.
pub type LabelFn<'a> = dyn Fn(Option<&SoundtrackEntry>, &str) -> String + 'a;

/// Subtitle shown under an entry's name.
pub type SubtitleFn<'a> = dyn Fn(&SoundtrackEntry) -> Option<String> + 'a;

/// Everything [`build_library_tree`] reads.
pub struct BuildInput<'a> {
    pub scanned: &'a [ScannedSong],
    pub genres: &'a [ScannedGenre],
    pub catalog: &'a [Arc<SoundtrackEntry>],
    /// uniqueId to the chart as installed; written the moment a download finishes, so a
    /// fresh download stops reading as available before the next scan.
    pub installed: &'a HashMap<String, LocalSong>,
    pub label_for: &'a LabelFn<'a>,
    pub subtitle_for: Option<&'a SubtitleFn<'a>>,
}

fn clean_subtitle(subtitle: Option<String>) -> Option<String> {
    Some(strip_color_tags(&subtitle.unwrap_or_default())).filter(|s| !s.is_empty())
}

pub fn build_library_tree(input: &BuildInput) -> LibraryFolder {
    let BuildInput {
        scanned,
        genres,
        catalog,
        installed,
        label_for,
        subtitle_for,
    } = input;
    let by_id: HashMap<&str, &Arc<SoundtrackEntry>> = catalog.iter().map(|e| (e.unique_id.as_str(), e)).collect();
    let mut root = make_folder("", "");

    for genre in *genres {
        let node = folder_at(&mut root, &genre.rel_path);
        node.on_disk = true;
        if let Some(title) = genre.title.as_deref().filter(|t| !t.is_empty()) {
            node.label = strip_color_tags(title);
        }
    }

    // every ancestor of every catalog chart belongs to the soundtrack
    for entry in *catalog {
        let rel = catalog_rel_path(entry);
        let mut walked = String::new();
        for part in parent_of(&rel).split('/').filter(|p| !p.is_empty()) {
            if !walked.is_empty() {
                walked.push('/');
            }
            walked.push_str(part);
            folder_at(&mut root, &walked).official = true;
        }
    }

    // charts on disk first: a chart that exists wins over its catalog entry
    let mut seen: std::collections::HashSet<&str> = std::collections::HashSet::new();
    for song in *scanned {
        let id = song.unique_id.as_deref().filter(|id| !id.is_empty());
        let entry = id.and_then(|id| by_id.get(id)).copied();
        if let Some(id) = id {
            seen.insert(id);
        }

        // the freshest hashes win: a finished download is in `installed` before the next scan
        let local = id.and_then(|id| installed.get(id));
        let hashes: &[String] = match local {
            Some(l) if !l.chart_md5s.is_empty() => &l.chart_md5s,
            _ => &song.tja_md5s,
        };
        let status = match entry {
            None => EntryStatus::Custom,
            Some(e) if hashes.contains(&e.tja_md5) => EntryStatus::Installed,
            Some(_) => EntryStatus::Outdated,
        };

        let fallback = song
            .title
            .clone()
            .unwrap_or_else(|| song.rel_path.rsplit('/').next().unwrap_or(&song.rel_path).to_string());
        let subtitle = match (entry, subtitle_for) {
            (Some(e), Some(f)) => clean_subtitle(f(e)),
            _ => None,
        };
        folder_at(&mut root, parent_of(&song.rel_path))
            .entries
            .push(LibraryEntry {
                key: song.rel_path.clone(),
                label: strip_color_tags(&label_for(entry.map(|e| &**e), &fallback)),
                subtitle,
                rel_path: song.rel_path.clone(),
                status,
                installed: true,
                levels: scanned_levels(song),
                vault: false,
                side: song.side,
                catalog: entry.cloned(),
                local: local.cloned(),
                download_mb: if status == EntryStatus::Outdated {
                    entry.map_or(0.0, |e| e.chart_size)
                } else {
                    0.0
                },
            });
    }

    for entry in *catalog {
        if seen.contains(entry.unique_id.as_str()) {
            continue;
        }
        // a download that just finished is in `installed` but not in the scan yet
        let just_installed = installed.get(&entry.unique_id);
        let rel_path = match just_installed {
            Some(l) => l.chart_relative_path.replace('\\', "/"),
            None => catalog_rel_path(entry),
        };
        let subtitle = subtitle_for.and_then(|f| clean_subtitle(f(entry)));
        folder_at(&mut root, parent_of(&rel_path)).entries.push(LibraryEntry {
            key: entry.unique_id.clone(),
            label: strip_color_tags(&label_for(Some(entry), &entry.chart_title)),
            subtitle,
            rel_path,
            status: if just_installed.is_some() {
                EntryStatus::Installed
            } else {
                EntryStatus::Available
            },
            installed: just_installed.is_some(),
            levels: entry.levels(),
            vault: false,
            side: None,
            catalog: Some(entry.clone()),
            local: just_installed.cloned(),
            download_mb: if just_installed.is_some() {
                0.0
            } else {
                entry.chart_size
            },
        });
    }

    mark_vault(&mut root, false);
    tally(&mut root);
    grant_edits(&mut root, None, 0);
    root
}

// the genre the game shows the way it shows its vault
const VAULT_GENRE: &str = "Secret Vault";

fn mark_vault(node: &mut LibraryFolder, in_vault: bool) {
    let vault = in_vault || node.label == VAULT_GENRE;
    for entry in &mut node.entries {
        entry.vault = vault;
    }
    for child in node.children.values_mut() {
        mark_vault(child, vault);
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct VaultChart {
    pub course: Course,
    pub level: f64,
}

/// A vault chart's levels where the game puts them: its Oni (EX) and Edit (EXEX) charts
/// only, and a lone chart under EXEX whichever course it is.
pub fn vault_slots(levels: &Levels) -> [Option<VaultChart>; 2] {
    let charts: Vec<VaultChart> = [Course::Oni, Course::Edit]
        .into_iter()
        .filter_map(|course| levels.get(&course).map(|&level| VaultChart { course, level }))
        .collect();
    match charts.as_slice() {
        [a, b] => [Some(*a), Some(*b)],
        [a] => [None, Some(*a)],
        _ => [None, None],
    }
}

// any chart under here uses a course only that collection type has
fn uses_course(node: &LibraryFolder, course: Course) -> bool {
    node.entries.iter().any(|e| e.levels.contains_key(&course))
        || node.children.values().any(|c| uses_course(c, course))
}

// The soundtrack's collections are off limits, with two exceptions at the top of a
// collection: Dan takes new subfolders but no charts of its own, and Tower takes new
// subfolders and songs inside its existing tower folders. Anything the user made is theirs.
fn grant_edits(node: &mut LibraryFolder, inherited: Option<Special>, depth: usize) {
    let mut special = inherited;
    if special.is_none() && node.official && depth == 1 {
        if uses_course(node, Course::Dan) {
            special = Some(Special::Dan);
        } else if uses_course(node, Course::Tower) {
            special = Some(Special::Tower);
        }
    }
    node.special = special;

    (node.can_add_folder, node.can_add_charts) = if !node.official {
        (true, true)
    } else if depth == 1 && special.is_some() {
        (true, false)
    } else if special == Some(Special::Tower) {
        (false, true)
    } else {
        (false, false)
    };

    for child in node.children.values_mut() {
        grant_edits(child, special, depth + 1);
    }
}

fn tally(node: &mut LibraryFolder) {
    node.installed_count = 0;
    node.total_count = 0;
    node.outdated_count = 0;
    node.pending_mb = 0.0;
    node.pending_count = 0;
    node.exists_locally = node.on_disk;

    for entry in &node.entries {
        node.total_count += 1;
        if entry.installed {
            node.installed_count += 1;
            node.exists_locally = true;
        }
        if entry.status == EntryStatus::Outdated {
            node.outdated_count += 1;
        }
        if entry.catalog.is_some() && (!entry.installed || entry.status == EntryStatus::Outdated) {
            node.pending_count += 1;
        }
        node.pending_mb += entry.download_mb;
    }
    for child in node.children.values_mut() {
        tally(child);
        node.total_count += child.total_count;
        node.installed_count += child.installed_count;
        node.outdated_count += child.outdated_count;
        node.pending_mb += child.pending_mb;
        node.pending_count += child.pending_count;
        if child.exists_locally {
            node.exists_locally = true;
        }
    }
}

/// Everything under a folder a download would fetch: charts not installed and charts
/// whose upstream copy changed.
pub fn pending_under(node: &LibraryFolder) -> Vec<Arc<SoundtrackEntry>> {
    fn walk(folder: &LibraryFolder, out: &mut Vec<Arc<SoundtrackEntry>>) {
        for entry in &folder.entries {
            if let Some(catalog) = &entry.catalog {
                if !entry.installed || entry.status == EntryStatus::Outdated {
                    out.push(catalog.clone());
                }
            }
        }
        for child in folder.children.values() {
            walk(child, out);
        }
    }
    let mut out = Vec::new();
    walk(node, &mut out);
    out
}

fn matches_scope(entry: &LibraryEntry, scope: Scope) -> bool {
    match scope {
        Scope::Installed => entry.installed,
        Scope::Updates => entry.status == EntryStatus::Outdated,
        Scope::All => true,
    }
}

/// The rows to display. The counts stay those of the whole library; only `entries` and
/// `children` are narrowed. None when nothing under the folder survives. `extra_terms`
/// gives more lowercase search terms for an entry.
pub fn view_of(
    node: &LibraryFolder,
    scope: Scope,
    needle: &str,
    extra_terms: &dyn Fn(&LibraryEntry) -> Vec<String>,
) -> Option<LibraryFolder> {
    let term = needle.trim().to_lowercase();
    let folder_matches =
        !term.is_empty() && (node.label.to_lowercase().contains(&term) || node.raw_name.to_lowercase().contains(&term));

    let entries: Vec<LibraryEntry> = node
        .entries
        .iter()
        .filter(|entry| {
            if !matches_scope(entry, scope) {
                return false;
            }
            if term.is_empty() || folder_matches {
                return true;
            }
            entry.label.to_lowercase().contains(&term)
                || entry
                    .subtitle
                    .as_deref()
                    .is_some_and(|s| s.to_lowercase().contains(&term))
                || extra_terms(entry).iter().any(|t| t.contains(&term))
        })
        .cloned()
        .collect();

    let children: BTreeMap<String, LibraryFolder> = node
        .children
        .iter()
        .filter_map(|(name, child)| {
            view_of(child, scope, if folder_matches { "" } else { needle }, extra_terms)
                .map(|kept| (name.clone(), kept))
        })
        .collect();

    // an empty folder the user made stays visible, except under Updates
    let empty_but_real =
        node.on_disk && node.total_count == 0 && scope != Scope::Updates && (term.is_empty() || folder_matches);
    if entries.is_empty() && children.is_empty() && !empty_but_real {
        return None;
    }
    Some(LibraryFolder {
        entries,
        children,
        ..node.shell()
    })
}

/// How many rows this folder would show, so a bar can say "3 matches" while collapsed.
pub fn shown_under(node: &LibraryFolder) -> usize {
    node.entries.len() + node.children.values().map(shown_under).sum::<usize>()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn chart(unique_id: &str, folder: &str, levels: serde_json::Value) -> Arc<SoundtrackEntry> {
        Arc::new(
            serde_json::from_value(json!({
                "uniqueId": unique_id, "tjaFolderPath": folder, "tjaFilesPath": [],
                "tjaGenreFolder": folder.split('\\').next().unwrap(), "tjaMD5": "md5-new", "chartSize": 1,
                "chartTitle": unique_id, "chartTitles": {}, "chartSubtitle": "", "chartSubtitles": {},
                "chartDifficulties": levels, "chartMakers": {}, "chartAudioFilePath": ""
            }))
            .unwrap(),
        )
    }

    fn scanned(rel_path: &str, unique_id: Option<&str>, md5: &str) -> ScannedSong {
        ScannedSong {
            rel_path: rel_path.into(),
            unique_id: unique_id.map(Into::into),
            title: None,
            tja_md5s: vec![md5.into()],
            difficulties: vec![],
            side: None,
        }
    }

    fn build(scanned: &[ScannedSong], genres: &[ScannedGenre], catalog: &[Arc<SoundtrackEntry>]) -> LibraryFolder {
        build_with(scanned, genres, catalog, &HashMap::new())
    }

    fn build_with(
        scanned: &[ScannedSong],
        genres: &[ScannedGenre],
        catalog: &[Arc<SoundtrackEntry>],
        installed: &HashMap<String, LocalSong>,
    ) -> LibraryFolder {
        build_library_tree(&BuildInput {
            scanned,
            genres,
            catalog,
            installed,
            label_for: &|_entry, fallback| fallback.to_string(),
            subtitle_for: None,
        })
    }

    fn entries_of(root: &LibraryFolder) -> Vec<&LibraryEntry> {
        let mut out: Vec<&LibraryEntry> = root.entries.iter().collect();
        for child in root.children.values() {
            out.extend(entries_of(child));
        }
        out
    }

    fn genre(rel_path: &str, title: Option<&str>) -> ScannedGenre {
        ScannedGenre {
            rel_path: rel_path.into(),
            title: title.map(Into::into),
            box_def_sha1: None,
            preimage_sha1: None,
        }
    }

    fn lv(pairs: &[(Course, f64)]) -> Levels {
        pairs.iter().copied().collect()
    }

    #[test]
    fn vault_charts_show_two_under_ex_and_exex_and_a_lone_one_under_exex() {
        let chart = |course, level| Some(VaultChart { course, level });
        assert_eq!(
            vault_slots(&lv(&[(Course::Oni, 3.0), (Course::Edit, 5.0)])),
            [chart(Course::Oni, 3.0), chart(Course::Edit, 5.0)]
        );
        assert_eq!(
            vault_slots(&lv(&[(Course::Edit, 2.5)])),
            [None, chart(Course::Edit, 2.5)]
        );
        assert_eq!(vault_slots(&lv(&[(Course::Oni, 1.0)])), [None, chart(Course::Oni, 1.0)]);
        // the game shows the vault's EX and EXEX charts only
        assert_eq!(
            vault_slots(&lv(&[(Course::Easy, 1.0), (Course::Hard, 4.0), (Course::Edit, 0.0)])),
            [None, chart(Course::Edit, 0.0)]
        );
        assert_eq!(vault_slots(&Levels::new()), [None, None]);
    }

    #[test]
    fn vault_charts_are_the_charts_of_the_secret_vault_genre() {
        let catalog = [
            chart(
                "vault007",
                "S3 Secret Vault\\X007 - Vaulterbomb",
                json!({ "Edit": 5, "Oni": 3 }),
            ),
            chart(
                "citys",
                "01 OpenTaiko Chapter I\\001 - CITYSCAPE",
                json!({ "Oni": 6, "Edit": 9 }),
            ),
        ];
        let root = build(&[], &[], &catalog);
        let vault: BTreeMap<&str, bool> = entries_of(&root).iter().map(|e| (e.key.as_str(), e.vault)).collect();
        assert_eq!(vault, BTreeMap::from([("vault007", true), ("citys", false)]));
    }

    #[test]
    fn strips_the_games_color_markup() {
        assert_eq!(strip_color_tags("<c.#d3d3d3>名人</c>"), "名人");
        assert_eq!(strip_color_tags("  <C>a</C> b <c.x>c "), "a b c");
        assert_eq!(strip_color_tags("1 < 2 and <b>bold</b>"), "1 < 2 and <b>bold</b>");
        assert_eq!(strip_color_tags("<c.unterminated"), "<c.unterminated");
        assert_eq!(strip_color_tags("<cx>keep</cx>"), "<cx>keep</cx>");
    }

    #[test]
    fn reads_the_sort_prefix_of_a_folder_name() {
        let read = |n| read_prefix(n);
        assert_eq!(
            read("01 OpenTaiko Chapter I"),
            (CollectionKind::Chapter, "OpenTaiko Chapter I".into())
        );
        assert_eq!(read("S1 Dan-i Dojo"), (CollectionKind::Dojo, "Dan-i Dojo".into()));
        assert_eq!(
            read("L1 Collaborations"),
            (CollectionKind::Collab, "Collaborations".into())
        );
        assert_eq!(read("E02 Events"), (CollectionKind::Event, "Events".into()));
        assert_eq!(read("C3_Extras"), (CollectionKind::Extra, "Extras".into()));
        assert_eq!(read("7-x"), (CollectionKind::Chapter, "x".into()));
        // no prefix, no separator, nothing after it, three digits, or lowercase
        assert_eq!(read("Songs").0, CollectionKind::Plain);
        assert_eq!(read("S1Dojo").0, CollectionKind::Plain);
        assert_eq!(read("01 ").0, CollectionKind::Plain);
        assert_eq!(read("123 Foo").0, CollectionKind::Plain);
        assert_eq!(read("s1 Dojo").0, CollectionKind::Plain);
        assert_eq!(read("Secret Vault"), (CollectionKind::Plain, "Secret Vault".into()));
        assert_eq!(read("S Secret Vault"), (CollectionKind::Dojo, "Secret Vault".into()));
        assert_eq!(read("").0, CollectionKind::Plain);
    }

    #[test]
    fn titles_a_folder_from_its_box_def_or_its_name() {
        let catalog = [chart("a", "01 Chapter\\Song", json!({}))];
        let root = build(&[], &[genre("01 Chapter", Some("<c.#fff>Fancy</c>"))], &catalog);
        let folder = &root.children["01 Chapter"];
        assert_eq!(folder.label, "Fancy");
        assert_eq!(folder.raw_name, "01 Chapter");
        assert_eq!(folder.kind, CollectionKind::Chapter);
        assert!(folder.on_disk && folder.official);
    }

    #[test]
    fn a_chart_on_disk_wins_over_its_catalog_entry() {
        let catalog = [
            chart("same", "Pop\\Same", json!({ "Oni": 7 })),
            chart("old", "Pop\\Old", json!({})),
            chart("new", "Pop\\New", json!({})),
        ];
        let scanned = [
            scanned("Pop/Same", Some("same"), "md5-new"),
            scanned("Pop/Old", Some("old"), "md5-old"),
            scanned("Pop/Mine", None, "x"),
        ];
        let root = build(&scanned, &[], &catalog);
        let status: BTreeMap<&str, EntryStatus> =
            entries_of(&root).iter().map(|e| (e.key.as_str(), e.status)).collect();
        assert_eq!(
            status,
            BTreeMap::from([
                ("Pop/Same", EntryStatus::Installed),
                ("Pop/Old", EntryStatus::Outdated),
                ("Pop/Mine", EntryStatus::Custom),
                ("new", EntryStatus::Available),
            ])
        );
        let pop = &root.children["Pop"];
        assert_eq!(
            (
                pop.total_count,
                pop.installed_count,
                pop.outdated_count,
                pop.pending_count
            ),
            (4, 3, 1, 2)
        );
        assert_eq!(pop.pending_mb, 2.0);
        // only catalog charts are ever fetched
        let ids: Vec<_> = pending_under(&root).iter().map(|e| e.unique_id.clone()).collect();
        assert_eq!(ids.len(), 2);
        assert!(ids.contains(&"old".to_string()) && ids.contains(&"new".to_string()));
    }

    #[test]
    fn a_fresh_download_reads_as_installed_before_the_next_scan() {
        let catalog = [chart("a", "Pop\\A", json!({})), chart("b", "Pop\\B", json!({}))];
        // b is in the scan with an old hash; the download wrote the new one
        let scanned = [scanned("Pop/B", Some("b"), "md5-old")];
        let installed = HashMap::from([
            (
                "a".to_string(),
                LocalSong {
                    chart_md5s: vec!["md5-new".into()],
                    chart_relative_path: "Pop\\A".into(),
                },
            ),
            (
                "b".to_string(),
                LocalSong {
                    chart_md5s: vec!["md5-new".into()],
                    chart_relative_path: "Pop\\B".into(),
                },
            ),
        ]);
        let root = build_with(&scanned, &[], &catalog, &installed);
        let by_key: BTreeMap<&str, &LibraryEntry> =
            entries_of(&root).into_iter().map(|e| (e.key.as_str(), e)).collect();
        assert_eq!(by_key["a"].status, EntryStatus::Installed);
        assert!(by_key["a"].installed && by_key["a"].local.is_some());
        assert_eq!(by_key["a"].rel_path, "Pop/A");
        assert_eq!(by_key["Pop/B"].status, EntryStatus::Installed);
        assert_eq!(root.children["Pop"].pending_count, 0);
    }

    #[test]
    fn scanned_and_catalog_levels_keep_only_known_courses() {
        let catalog = [chart("a", "Pop\\A", json!({ "Oni": 8, "Weird": 2 }))];
        let mut song = scanned("Pop/B", None, "x");
        song.difficulties = vec![
            crate::types::ScannedDifficulty {
                course: "Edit".into(),
                level: 9.5,
            },
            crate::types::ScannedDifficulty {
                course: "Custom".into(),
                level: 1.0,
            },
        ];
        let root = build(&[song], &[], &catalog);
        let by_key: BTreeMap<&str, &LibraryEntry> =
            entries_of(&root).into_iter().map(|e| (e.key.as_str(), e)).collect();
        assert_eq!(by_key["a"].levels, lv(&[(Course::Oni, 8.0)]));
        assert_eq!(by_key["Pop/B"].levels, lv(&[(Course::Edit, 9.5)]));
        // a scanned chart without a title is named by its folder
        assert_eq!(by_key["Pop/B"].label, "B");
    }

    #[test]
    fn grants_edits_by_who_owns_the_folder() {
        let catalog = [
            chart("pop", "01 Chapter\\Pop", json!({ "Oni": 5 })),
            chart("dan1", "S1 Dojo\\Dan 1\\Chart", json!({ "Dan": 1 })),
            chart("tower1", "S2 Tower\\Tower A\\Floor", json!({ "Tower": 1 })),
        ];
        let root = build(&[], &[genre("Mine", None)], &catalog);
        let node = |path: &[&str]| path.iter().fold(&root, |n, p| &n.children[*p]);

        let mine = node(&["Mine"]);
        assert!(!mine.official && mine.can_add_folder && mine.can_add_charts);
        let chapter = node(&["01 Chapter"]);
        assert!(chapter.official && !chapter.can_add_folder && !chapter.can_add_charts);
        let dojo = node(&["S1 Dojo"]);
        assert_eq!(dojo.special, Some(Special::Dan));
        assert!(dojo.can_add_folder && !dojo.can_add_charts);
        let dan1 = node(&["S1 Dojo", "Dan 1"]);
        assert!(!dan1.can_add_folder && !dan1.can_add_charts);
        let tower = node(&["S2 Tower"]);
        assert_eq!(tower.special, Some(Special::Tower));
        assert!(tower.can_add_folder && !tower.can_add_charts);
        let tower_a = node(&["S2 Tower", "Tower A"]);
        assert!(!tower_a.can_add_folder && tower_a.can_add_charts);
    }

    #[test]
    fn views_narrow_the_rows_but_never_the_counts() {
        let catalog = [
            chart("a", "Pop\\Apple", json!({})),
            chart("b", "Rock\\Banana", json!({})),
        ];
        let scanned = [scanned("Pop/Apple", Some("a"), "md5-new")];
        let root = build(&scanned, &[], &catalog);
        let none = |_: &LibraryEntry| Vec::new();

        let all = view_of(&root, Scope::All, "", &none).unwrap();
        assert_eq!(shown_under(&all), 2);

        let installed = view_of(&root, Scope::Installed, "", &none).unwrap();
        assert_eq!(shown_under(&installed), 1);
        assert!(!installed.children.contains_key("Rock"));
        // counts of the whole library
        assert_eq!(installed.total_count, 2);
        assert_eq!(installed.children["Pop"].total_count, 1);

        assert!(view_of(&root, Scope::Updates, "", &none).is_none());

        let found = view_of(&root, Scope::All, " APPLE ", &none).unwrap();
        assert_eq!(shown_under(&found), 1);
        assert!(found.children.contains_key("Pop") && !found.children.contains_key("Rock"));

        // a folder name that matches keeps everything inside it
        let by_folder = view_of(&root, Scope::All, "pop", &none).unwrap();
        assert_eq!(shown_under(&by_folder), 1);
        assert_eq!(by_folder.children["Pop"].entries.len(), 1);

        // extra terms (other spellings) match too
        let extra = |e: &LibraryEntry| {
            if e.key == "b" {
                vec!["バナナ".to_string()]
            } else {
                vec![]
            }
        };
        assert_eq!(shown_under(&view_of(&root, Scope::All, "バナナ", &extra).unwrap()), 1);
        assert!(view_of(&root, Scope::All, "zzz", &none).is_none());
    }

    #[test]
    fn an_empty_folder_the_user_made_stays_visible_except_under_updates() {
        let root = build(&[], &[genre("Fresh", None)], &[]);
        let none = |_: &LibraryEntry| Vec::new();
        let all = view_of(&root, Scope::All, "", &none).unwrap();
        assert!(all.children.contains_key("Fresh"));
        assert!(view_of(&root, Scope::Updates, "", &none).is_none());
        // a search the folder does not match hides it
        assert!(view_of(&root, Scope::All, "x", &none).is_none());
        assert!(view_of(&root, Scope::All, "fres", &none).is_some());
    }

    #[test]
    fn sorts_folders_ignoring_case() {
        let root = build(&[], &[genre("b", None), genre("A", None), genre("c", None)], &[]);
        let names: Vec<_> = root.sorted_children().iter().map(|c| c.name.clone()).collect();
        assert_eq!(names, ["A", "b", "c"]);
    }
}
