//! The official soundtrack: catalog address, repository file index, files of one song.

use std::collections::HashMap;

use serde_json::Value;
use thiserror::Error;

use crate::install::InstallEntry;
use crate::paths::is_plain_rel_path;
use crate::repos::{api_url, raw_url, raw_url_at, SOUNDTRACK_REPO};
use crate::types::SoundtrackEntry;

/// Songs not offered in some regions: (language, hidden unique ids).
const REGION_HIDDEN: [(&str, &[&str]); 1] = [("zh-CN", &["losTPEtAlSwANDERRBHLiXoUNdsetSUnaN"])];

pub fn catalog_url() -> String {
    raw_url(&SOUNDTRACK_REPO, "soundtrack_info.json")
}

/// Branch answer of the GitHub API: gives the head commit.
pub fn branch_url() -> String {
    format!("{}/branches/{}", api_url(&SOUNDTRACK_REPO), SOUNDTRACK_REPO.branch)
}

/// File tree of one commit.
pub fn tree_url(commit: &str) -> String {
    format!("{}/git/trees/{commit}?recursive=1", api_url(&SOUNDTRACK_REPO))
}

/// Drops the songs hidden in the user's region (a language tag like "zh-CN").
pub fn filter_region(catalog: Vec<SoundtrackEntry>, language: &str) -> Vec<SoundtrackEntry> {
    let hidden = REGION_HIDDEN
        .iter()
        .find(|(l, _)| *l == language)
        .map_or(&[][..], |(_, ids)| *ids);
    if hidden.is_empty() {
        return catalog;
    }
    catalog
        .into_iter()
        .filter(|s| !hidden.contains(&s.unique_id.as_str()))
        .collect()
}

#[derive(Debug, Error)]
pub enum IndexError {
    #[error("No commit in {0}")]
    NoCommit(String),
}

/// One file of the repository: git blob SHA and size.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IndexedBlob {
    pub sha: String,
    pub size: Option<u64>,
}

/// The soundtrack repository's files at one commit.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SoundtrackIndex {
    /// The commit read; a listed file is downloaded from that same commit.
    pub commit: String,
    /// Repository path ("/" separated) to blob.
    pub files: HashMap<String, IndexedBlob>,
}

/// Head commit from the branch answer; it must be a full 40-digit hex SHA.
pub fn parse_branch_commit(raw: &Value) -> Result<String, IndexError> {
    let sha = raw.get("commit").and_then(|c| c.get("sha")).and_then(Value::as_str);
    match sha {
        Some(sha) if sha.len() == 40 && sha.bytes().all(|b| b.is_ascii_hexdigit()) => Ok(sha.to_string()),
        _ => Err(IndexError::NoCommit(branch_url())),
    }
}

/// The index from a tree answer: its blobs only.
pub fn parse_tree(commit: &str, raw: &Value) -> SoundtrackIndex {
    let files = raw
        .get("tree")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter(|entry| entry.get("type").and_then(Value::as_str) == Some("blob"))
        .filter_map(|entry| {
            let path = entry.get("path")?.as_str()?;
            let sha = entry.get("sha")?.as_str()?;
            let size = entry.get("size").and_then(Value::as_u64);
            Some((
                path.to_string(),
                IndexedBlob {
                    sha: sha.to_string(),
                    size,
                },
            ))
        })
        .collect();
    SoundtrackIndex {
        commit: commit.to_string(),
        files,
    }
}

impl SoundtrackIndex {
    /// True when this index was read at `commit`, so asking for the tree again is useless.
    pub fn is_at(&self, commit: &str) -> bool {
        self.commit == commit
    }
}

/// URL of a repository path (the catalog writes backslashes), on the branch or at one commit.
pub fn soundtrack_file_url(repo_path: &str, commit: Option<&str>) -> String {
    let path = repo_path.replace('\\', "/");
    match commit {
        Some(commit) => raw_url_at(&SOUNDTRACK_REPO, commit, &path),
        None => raw_url(&SOUNDTRACK_REPO, &path),
    }
}

/// A repository file with the URL to download that very file from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IndexedFile {
    pub url: String,
    pub git_sha: Option<String>,
    pub size: Option<u64>,
}

/// The blob SHA and size of a repository path, and its URL at the index's commit. A path
/// the index does not list (a song newer than it) comes from the branch, unchecked.
pub fn indexed_file(repo_path: &str, index: Option<&SoundtrackIndex>) -> IndexedFile {
    let file = index.and_then(|i| i.files.get(repo_path));
    IndexedFile {
        url: soundtrack_file_url(repo_path, file.and(index).map(|i| i.commit.as_str())),
        git_sha: file.map(|f| f.sha.clone()),
        size: file.and_then(|f| f.size),
    }
}

/// The files of a song, placed relative to its folder. A file listed outside the song's
/// folder keeps only its name, so it cannot land elsewhere. A song the index does not list
/// whole comes whole from the branch, so one song never mixes two versions.
pub fn song_install_entries(song: &SoundtrackEntry, index: Option<&SoundtrackIndex>) -> Vec<InstallEntry> {
    let repo_paths: Vec<String> = song.tja_files_path.iter().map(|p| p.replace('\\', "/")).collect();
    let usable = index.filter(|i| repo_paths.iter().all(|p| i.files.contains_key(p)));
    let folder = &song.tja_folder_path;
    song.tja_files_path
        .iter()
        .zip(&repo_paths)
        .map(|(file_path, repo_path)| {
            let inside = file_path
                .strip_prefix(folder.as_str())
                .is_some_and(|rest| rest.starts_with(['\\', '/']));
            let local = if inside {
                &file_path[folder.len() + 1..]
            } else {
                file_path.rsplit('\\').next().unwrap_or(file_path)
            };
            let file = indexed_file(repo_path, usable);
            InstallEntry {
                url: file.url,
                rel_path: local.replace('\\', "/"),
                git_sha: file.git_sha,
                size: file.size,
                optional: false,
            }
        })
        .collect()
}

/// Every genre folder above a song, outermost first ("A", "A/B").
pub fn song_genre_paths(song: &SoundtrackEntry) -> Vec<String> {
    let parts: Vec<&str> = song.tja_folder_path.split('\\').collect();
    (1..parts.len()).map(|n| parts[..n].join("/")).collect()
}

/// False when a catalog path of the song could place a file outside the Songs folder
/// (refuse the download).
pub fn has_plain_paths(song: &SoundtrackEntry) -> bool {
    is_plain_rel_path(&song.tja_folder_path) && song.tja_files_path.iter().all(|p| is_plain_rel_path(p))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const COMMIT: &str = "0123456789abcdef0123456789abcdef01234567";
    const RAW: &str = "https://raw.githubusercontent.com/OpenTaiko/OpenTaiko-Soundtrack";

    fn song(folder: &str, files: &[&str]) -> SoundtrackEntry {
        serde_json::from_value(json!({
            "uniqueId": "id", "tjaFolderPath": folder, "tjaFilesPath": files, "tjaGenreFolder": "", "tjaMD5": "",
            "chartSize": 1, "chartTitle": "", "chartDifficulties": {}, "chartMakers": {}, "chartAudioFilePath": ""
        }))
        .unwrap()
    }

    fn index(files: &[(&str, &str, Option<u64>)]) -> SoundtrackIndex {
        SoundtrackIndex {
            commit: COMMIT.into(),
            files: files
                .iter()
                .map(|(p, sha, size)| {
                    (
                        p.to_string(),
                        IndexedBlob {
                            sha: sha.to_string(),
                            size: *size,
                        },
                    )
                })
                .collect(),
        }
    }

    #[test]
    fn places_files_relative_to_the_song_folder_with_forward_slashes() {
        let entries = song_install_entries(
            &song("01 Pop\\Song", &["01 Pop\\Song\\song.tja", "01 Pop\\Song\\sub\\a.ogg"]),
            None,
        );
        let rel: Vec<_> = entries.iter().map(|e| e.rel_path.as_str()).collect();
        assert_eq!(rel, ["song.tja", "sub/a.ogg"]);
        assert_eq!(entries[0].url, format!("{RAW}/main/01 Pop/Song/song.tja"));
        assert_eq!(entries[0].git_sha, None);
    }

    #[test]
    fn keeps_only_the_name_of_a_file_listed_outside_the_song_folder() {
        let entries = song_install_entries(&song("01 Pop\\Song", &["02 Other\\Elsewhere\\x.ogg"]), None);
        assert_eq!(entries[0].rel_path, "x.ogg");
    }

    #[test]
    fn does_not_treat_a_sibling_folder_sharing_the_prefix_as_the_song_folder() {
        let entries = song_install_entries(&song("01 Pop\\Song", &["01 Pop\\Song2\\x.ogg"]), None);
        assert_eq!(entries[0].rel_path, "x.ogg");
    }

    #[test]
    fn downloads_an_indexed_song_from_the_commit_its_blob_shas_were_read_at() {
        let index = index(&[
            ("01 Pop/Song/song.tja", "abc", Some(1234)),
            ("01 Pop/Song/song.ogg", "def", None),
        ]);
        let entries = song_install_entries(
            &song("01 Pop\\Song", &["01 Pop\\Song\\song.tja", "01 Pop\\Song\\song.ogg"]),
            Some(&index),
        );
        let shas: Vec<_> = entries.iter().map(|e| e.git_sha.as_deref()).collect();
        assert_eq!(shas, [Some("abc"), Some("def")]);
        assert_eq!(entries.iter().map(|e| e.size).collect::<Vec<_>>(), [Some(1234), None]);
        assert_eq!(entries[0].url, format!("{RAW}/{COMMIT}/01 Pop/Song/song.tja"));
    }

    #[test]
    fn takes_a_song_the_index_does_not_list_whole_from_the_branch() {
        let index = index(&[("01 Pop/Song/song.tja", "abc", Some(1234))]);
        let entries = song_install_entries(
            &song("01 Pop\\Song", &["01 Pop\\Song\\song.tja", "01 Pop\\Song\\renamed.ogg"]),
            Some(&index),
        );
        let urls: Vec<_> = entries.iter().map(|e| e.url.clone()).collect();
        assert_eq!(
            urls,
            [
                format!("{RAW}/main/01 Pop/Song/song.tja"),
                format!("{RAW}/main/01 Pop/Song/renamed.ogg")
            ]
        );
        assert_eq!(
            entries.iter().map(|e| e.git_sha.clone()).collect::<Vec<_>>(),
            [None, None]
        );
    }

    #[test]
    fn lists_every_genre_folder_above_a_song_outermost_first() {
        assert_eq!(song_genre_paths(&song("A\\B\\Song", &[])), ["A", "A/B"]);
        assert!(song_genre_paths(&song("Song", &[])).is_empty());
    }

    #[test]
    fn turns_repository_backslashes_into_url_slashes() {
        assert_eq!(
            soundtrack_file_url("A\\B\\box.def", None),
            format!("{RAW}/main/A/B/box.def")
        );
        assert_eq!(soundtrack_file_url("A/B", Some("abc")), format!("{RAW}/abc/A/B"));
    }

    #[test]
    fn reads_the_head_commit_of_the_branch() {
        assert_eq!(
            parse_branch_commit(&json!({ "commit": { "sha": COMMIT } })).unwrap(),
            COMMIT
        );
        for bad in [
            json!({}),
            json!({ "commit": {} }),
            json!({ "commit": { "sha": "abc" } }),
            json!({ "commit": { "sha": "z".repeat(40) } }),
        ] {
            assert!(parse_branch_commit(&bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn indexes_the_blobs_of_a_tree() {
        let index = parse_tree(
            COMMIT,
            &json!({ "tree": [
                { "type": "tree", "path": "A", "sha": "t" },
                { "type": "blob", "path": "A/x.tja", "sha": "s1", "size": 12 },
                { "type": "blob", "path": "A/y.ogg", "sha": "s2" }
            ] }),
        );
        assert_eq!(index.files.len(), 2);
        assert_eq!(
            index.files["A/x.tja"],
            IndexedBlob {
                sha: "s1".into(),
                size: Some(12)
            }
        );
        assert_eq!(index.files["A/y.ogg"].size, None);
        assert!(index.is_at(COMMIT));
        assert!(parse_tree(COMMIT, &json!({})).files.is_empty());
    }

    #[test]
    fn hides_songs_in_their_region() {
        let hidden = song("A\\B", &[]);
        let mut hidden = hidden;
        hidden.unique_id = "losTPEtAlSwANDERRBHLiXoUNdsetSUnaN".into();
        let shown = song("A\\C", &[]);
        assert_eq!(
            filter_region(vec![hidden.clone(), shown.clone()], "zh-CN"),
            vec![shown.clone()]
        );
        assert_eq!(filter_region(vec![hidden.clone(), shown.clone()], "en-US").len(), 2);
    }

    #[test]
    fn refuses_catalog_paths_that_could_leave_the_songs_folder() {
        assert!(has_plain_paths(&song("A\\B", &["A\\B\\x.tja"])));
        assert!(!has_plain_paths(&song("A\\B", &["..\\x.tja"])));
        assert!(!has_plain_paths(&song("C:\\B", &[])));
    }
}
