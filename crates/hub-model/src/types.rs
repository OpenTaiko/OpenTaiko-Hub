//! Shared data shapes (catalog entries, scan results, releases, instances) and their JSON names.

use std::collections::BTreeMap;

use serde::{Deserialize, Deserializer, Serialize};
use serde_json::Value;

// ---------------------------------------------------------------------------------------
// Lenient field readers: a field of the wrong type is dropped, never an error
// ---------------------------------------------------------------------------------------

fn string_map<'de, D: Deserializer<'de>>(d: D, strict: bool) -> Result<BTreeMap<String, String>, D::Error> {
    match Value::deserialize(d)? {
        Value::Object(map) => Ok(map
            .into_iter()
            .filter_map(|(k, v)| match v {
                Value::String(s) => Some((k, s)),
                _ => None,
            })
            .collect()),
        _ if strict => Err(serde::de::Error::custom("not an object")),
        _ => Ok(BTreeMap::new()),
    }
}

fn required_string_map<'de, D: Deserializer<'de>>(d: D) -> Result<BTreeMap<String, String>, D::Error> {
    string_map(d, true)
}

fn lenient_string_map<'de, D: Deserializer<'de>>(d: D) -> Result<BTreeMap<String, String>, D::Error> {
    string_map(d, false)
}

fn required_number_map<'de, D: Deserializer<'de>>(d: D) -> Result<BTreeMap<String, f64>, D::Error> {
    match Value::deserialize(d)? {
        Value::Object(map) => Ok(map
            .into_iter()
            .filter_map(|(k, v)| v.as_f64().map(|n| (k, n)))
            .collect()),
        _ => Err(serde::de::Error::custom("not an object")),
    }
}

fn lenient_string<'de, D: Deserializer<'de>>(d: D) -> Result<Option<String>, D::Error> {
    Ok(match Value::deserialize(d)? {
        Value::String(s) => Some(s),
        _ => None,
    })
}

/// A value of an unknown shape reads as not set, rather than losing the whole record.
fn lenient<'de, D: Deserializer<'de>, T: serde::de::DeserializeOwned>(d: D) -> Result<Option<T>, D::Error> {
    Ok(serde_json::from_value(Value::deserialize(d)?).ok())
}

// ---------------------------------------------------------------------------------------
// Platform
// ---------------------------------------------------------------------------------------

/// Operating system as game releases name it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum HubOs {
    Win,
    Linux,
    Mac,
    Unsupported,
}

impl HubOs {
    /// The system the Hub runs on.
    pub fn current() -> HubOs {
        if cfg!(target_os = "windows") {
            HubOs::Win
        } else if cfg!(target_os = "linux") {
            HubOs::Linux
        } else if cfg!(target_os = "macos") {
            HubOs::Mac
        } else {
            HubOs::Unsupported
        }
    }

    /// "Win", "Linux", "Mac" or "Unsupported".
    pub fn as_str(self) -> &'static str {
        match self {
            HubOs::Win => "Win",
            HubOs::Linux => "Linux",
            HubOs::Mac => "Mac",
            HubOs::Unsupported => "Unsupported",
        }
    }
}

// ---------------------------------------------------------------------------------------
// Song catalog and the local library
// ---------------------------------------------------------------------------------------

/// A chart's course.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum Course {
    Easy,
    Normal,
    Hard,
    Oni,
    Edit,
    Tower,
    Dan,
}

impl Course {
    /// The five courses a normal chart has, in the order the game lists them.
    pub const MAIN: [Course; 5] = [Course::Easy, Course::Normal, Course::Hard, Course::Oni, Course::Edit];
    pub const ALL: [Course; 7] = [
        Course::Easy,
        Course::Normal,
        Course::Hard,
        Course::Oni,
        Course::Edit,
        Course::Tower,
        Course::Dan,
    ];

    /// "Easy", "Normal", ...
    pub fn name(self) -> &'static str {
        match self {
            Course::Easy => "Easy",
            Course::Normal => "Normal",
            Course::Hard => "Hard",
            Course::Oni => "Oni",
            Course::Edit => "Edit",
            Course::Tower => "Tower",
            Course::Dan => "Dan",
        }
    }

    /// Exact (case-sensitive) course name; custom .tja course names give None.
    pub fn from_name(name: &str) -> Option<Course> {
        Course::ALL.into_iter().find(|c| c.name() == name)
    }
}

/// Level per course; a course the chart lacks is absent.
pub type Levels = BTreeMap<Course, f64>;

/// One song of the soundtrack catalog (soundtrack_info.json).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SoundtrackEntry {
    pub unique_id: String,
    /// Folder of the chart inside the soundtrack repository, backslash separated.
    pub tja_folder_path: String,
    /// Every file of the chart, as repository paths.
    pub tja_files_path: Vec<String>,
    pub tja_genre_folder: String,
    #[serde(rename = "tjaMD5")]
    pub tja_md5: String,
    /// Size in megabytes.
    pub chart_size: f64,
    /// Default title, usually romanized.
    pub chart_title: String,
    /// Translated titles keyed by uppercase language code ("JA", "ZH", ...).
    #[serde(default, deserialize_with = "lenient_string_map")]
    pub chart_titles: BTreeMap<String, String>,
    #[serde(default, deserialize_with = "lenient_string")]
    pub chart_subtitle: Option<String>,
    #[serde(default, deserialize_with = "lenient_string_map")]
    pub chart_subtitles: BTreeMap<String, String>,
    /// Level per course name, as written in the catalog.
    #[serde(deserialize_with = "required_number_map")]
    pub chart_difficulties: BTreeMap<String, f64>,
    #[serde(deserialize_with = "required_string_map")]
    pub chart_makers: BTreeMap<String, String>,
    pub chart_audio_file_path: String,
    #[serde(default, deserialize_with = "lenient_string")]
    pub chart_jacket_file_path: Option<String>,
}

impl SoundtrackEntry {
    /// The catalog's levels for the courses the Hub knows.
    pub fn levels(&self) -> Levels {
        self.chart_difficulties
            .iter()
            .filter_map(|(name, level)| Course::from_name(name).map(|c| (c, *level)))
            .collect()
    }
}

/// A catalog song found in the shared library.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LocalSong {
    #[serde(rename = "chartMD5s")]
    pub chart_md5s: Vec<String>,
    pub chart_relative_path: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScannedDifficulty {
    /// A course name for the standard courses; custom .tja course names pass through as is.
    pub course: String,
    pub level: f64,
}

/// Side of a Tower chart: "Ex" is Spicy, "Normal" is Sweet.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum TowerSide {
    Ex,
    Normal,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScannedSong {
    pub rel_path: String,
    pub unique_id: Option<String>,
    pub title: Option<String>,
    pub tja_md5s: Vec<String>,
    pub difficulties: Vec<ScannedDifficulty>,
    /// Set for Tower charts that declare a SIDE.
    pub side: Option<TowerSide>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScannedGenre {
    pub rel_path: String,
    pub title: Option<String>,
    pub box_def_sha1: Option<String>,
    pub preimage_sha1: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScanResult {
    pub base_exists: bool,
    pub songs: Vec<ScannedSong>,
    pub genres: Vec<ScannedGenre>,
}

// ---------------------------------------------------------------------------------------
// Instances and builds
// ---------------------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum BuildChannel {
    Stable,
    Experimental,
}

/// Where an experimental build came from.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase", rename_all_fields = "camelCase")]
pub enum ExperimentalBuild {
    Indev {
        branch: String,
        label: String,
        /// Commit the instance was built from.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        sha: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        built_at: Option<String>,
    },
    Prerelease {
        tag: String,
        label: String,
    },
}

/// What the build picker offers.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum BuildOption {
    Stable,
    Indev { branch: String, label: String },
    Prerelease { tag: String, label: String },
}

/// One game folder the Hub manages (instances.json).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Instance {
    pub id: String,
    #[serde(default)]
    pub name: String,
    pub path: String,
    /// None until a build has been installed into the folder.
    #[serde(default, deserialize_with = "lenient")]
    pub channel: Option<BuildChannel>,
    #[serde(default, deserialize_with = "lenient")]
    pub experimental: Option<ExperimentalBuild>,
    #[serde(default)]
    pub created_at: String,
    /// Build chosen when the instance was created; installed on first use, then cleared.
    #[serde(default, deserialize_with = "lenient", skip_serializing_if = "Option::is_none")]
    pub pending_install: Option<BuildOption>,
    /// Fields of other Hub versions, kept as they are.
    #[serde(flatten)]
    pub extra: serde_json::Map<String, Value>,
}

impl Instance {
    pub fn dir(&self) -> std::path::PathBuf {
        std::path::PathBuf::from(&self.path)
    }

    /// The instance's own Songs folder.
    pub fn songs_dir(&self) -> std::path::PathBuf {
        self.dir().join(crate::paths::SONGS_DIR)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InstanceRegistry {
    pub version: u32,
    pub active_id: Option<String>,
    pub instances: Vec<Instance>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GitHubAsset {
    pub name: String,
    pub browser_download_url: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GitHubRelease {
    pub tag_name: String,
    pub prerelease: bool,
    pub draft: bool,
    pub assets: Vec<GitHubAsset>,
}

// ---------------------------------------------------------------------------------------
// Hall of Fame and artist databases
// ---------------------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HoFScore {
    pub player: String,
    pub status: String,
    pub score: i64,
    pub grade: String,
    pub good_count: i64,
    pub ok_count: i64,
    pub bad_count: i64,
    pub video_link: Option<String>,
    pub image_link: Option<String>,
    pub list_points: i64,
    pub rank: u32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ArtistLinks {
    pub artist: String,
    pub youtube: Option<String>,
    pub soundcloud: Option<String>,
    pub spotify: Option<String>,
    pub bandcamp: Option<String>,
    pub bilibili: Option<String>,
    pub other: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SongArtists {
    pub artists: Vec<ArtistLinks>,
    pub link: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn course_names_round_trip() {
        for course in Course::ALL {
            assert_eq!(Course::from_name(course.name()), Some(course));
        }
        assert_eq!(Course::from_name("oni"), None);
        assert_eq!(Course::from_name("Custom"), None);
    }

    #[test]
    fn catalog_entry_reads_its_json_names() {
        let entry: SoundtrackEntry = serde_json::from_value(json!({
            "uniqueId": "a", "tjaFolderPath": "Pop\\A", "tjaFilesPath": ["Pop\\A\\a.tja"],
            "tjaGenreFolder": "Pop", "tjaMD5": "x", "chartSize": 2.5, "chartTitle": "A",
            "chartTitles": { "JA": "あ" }, "chartDifficulties": { "Oni": 8, "Custom": 3 },
            "chartMakers": { "Oni": "me" }, "chartAudioFilePath": "a.ogg", "someFieldAddedLater": true
        }))
        .unwrap();
        assert_eq!(entry.tja_md5, "x");
        assert_eq!(entry.chart_titles["JA"], "あ");
        assert_eq!(entry.levels(), Levels::from([(Course::Oni, 8.0)]));
        assert_eq!(entry.chart_subtitle, None);
    }

    #[test]
    fn build_option_uses_a_kind_tag() {
        let option: BuildOption =
            serde_json::from_value(json!({ "kind": "indev", "branch": "b", "label": "L" })).unwrap();
        assert_eq!(
            option,
            BuildOption::Indev {
                branch: "b".into(),
                label: "L".into()
            }
        );
        assert_eq!(
            serde_json::to_value(BuildOption::Stable).unwrap(),
            json!({ "kind": "stable" })
        );
    }

    #[test]
    fn instance_reads_the_registry_shape() {
        let registry: InstanceRegistry = serde_json::from_value(json!({
            "version": 1, "activeId": "i1",
            "instances": [{
                "id": "i1", "name": "Main", "path": "C:\\Game", "channel": "experimental",
                "experimental": { "kind": "indev", "branch": "b", "label": "L", "builtAt": "t" },
                "createdAt": "2026-01-01T00:00:00Z"
            }]
        }))
        .unwrap();
        let instance = &registry.instances[0];
        assert!(instance.extra.is_empty());
        assert_eq!(instance.channel, Some(BuildChannel::Experimental));
        assert_eq!(
            instance.experimental,
            Some(ExperimentalBuild::Indev {
                branch: "b".into(),
                label: "L".into(),
                sha: None,
                built_at: Some("t".into())
            })
        );
        assert_eq!(instance.pending_install, None);
    }

    #[test]
    fn instance_keeps_unknown_fields_and_drops_unknown_shapes() {
        let instance: Instance = serde_json::from_value(json!({
            "id": "i1", "path": "/games/a", "channel": "nightly", "experimental": { "kind": "other" },
            "pendingInstall": 3, "future": { "a": 1 }
        }))
        .unwrap();
        assert_eq!((instance.name.as_str(), instance.created_at.as_str()), ("", ""));
        assert_eq!(
            (
                instance.channel,
                instance.experimental.as_ref(),
                instance.pending_install.as_ref()
            ),
            (None, None, None)
        );
        assert_eq!(instance.extra.get("future"), Some(&json!({ "a": 1 })));
        let saved = serde_json::to_value(&instance).unwrap();
        assert_eq!(saved["future"], json!({ "a": 1 }));
        assert!(saved.get("pendingInstall").is_none());
        assert_eq!(saved["channel"], Value::Null);
        assert_eq!(instance.songs_dir(), std::path::Path::new("/games/a").join("Songs"));
    }
}
