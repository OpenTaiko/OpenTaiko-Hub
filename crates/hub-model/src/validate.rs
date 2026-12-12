//! Shape checks for network catalogs: a malformed entry is dropped, never the whole list.

use serde_json::{Map, Value};
use thiserror::Error;

use crate::assets::{AssetCatalog, AssetInfo, AssetType};
use crate::types::{GitHubAsset, GitHubRelease, SoundtrackEntry};

#[derive(Debug, Error)]
pub enum ValidateError {
    #[error("The soundtrack catalog is not a list")]
    SoundtrackNotList,
    #[error("The asset catalog is not an object")]
    AssetsNotObject,
    #[error("The answer is not a GitHub release")]
    NotRelease,
    #[error("The answer is not a list of GitHub releases")]
    NotReleaseList,
    #[error("Invalid JSON: {0}")]
    Json(#[from] serde_json::Error),
}

/// Entries that passed, and how many were dropped (for the log).
#[derive(Debug, Clone, PartialEq)]
pub struct Validated<T> {
    pub items: Vec<T>,
    pub ignored: usize,
}

pub(crate) fn is_string_array(v: Option<&Value>) -> bool {
    matches!(v, Some(Value::Array(list)) if list.iter().all(Value::is_string))
}

/// Keeps the entries that are objects and pass `valid`.
fn keep_valid<T>(list: &[Value], valid: impl Fn(&Map<String, Value>) -> Option<T>) -> Validated<T> {
    let items: Vec<T> = list
        .iter()
        .filter_map(|entry| entry.as_object().and_then(&valid))
        .collect();
    let ignored = list.len() - items.len();
    Validated { items, ignored }
}

/// Soundtrack catalog (a list of songs); songs missing a field the Hub reads are dropped.
pub fn valid_soundtrack(raw: &Value) -> Result<Validated<SoundtrackEntry>, ValidateError> {
    let list = raw.as_array().ok_or(ValidateError::SoundtrackNotList)?;
    Ok(keep_valid(list, |entry| {
        serde_json::from_value(Value::Object(entry.clone())).ok()
    }))
}

/// [`valid_soundtrack`] on the raw bytes of the file.
pub fn valid_soundtrack_slice(bytes: &[u8]) -> Result<Validated<SoundtrackEntry>, ValidateError> {
    valid_soundtrack(&serde_json::from_slice(bytes)?)
}

/// Asset catalog; a missing type gives an empty list. Also returns how many entries were dropped.
pub fn valid_asset_catalog(raw: &Value) -> Result<(AssetCatalog, usize), ValidateError> {
    let object = raw.as_object().ok_or(ValidateError::AssetsNotObject)?;
    let mut catalog = AssetCatalog::default();
    let mut ignored = 0;
    for asset_type in AssetType::ALL {
        let Some(Value::Array(list)) = object.get(asset_type.catalog_key()) else {
            continue;
        };
        let kept = keep_valid(list, |entry| AssetInfo::from_catalog_object(asset_type, entry));
        ignored += kept.ignored;
        *catalog.list_mut(asset_type) = kept.items;
    }
    Ok((catalog, ignored))
}

/// [`valid_asset_catalog`] on the raw bytes of the file.
pub fn valid_asset_catalog_slice(bytes: &[u8]) -> Result<(AssetCatalog, usize), ValidateError> {
    valid_asset_catalog(&serde_json::from_slice(bytes)?)
}

// A rate-limit message or an error page is not a release
fn as_release(raw: &Value) -> Option<GitHubRelease> {
    let object = raw.as_object()?;
    let tag_name = object.get("tag_name")?.as_str()?.to_string();
    let assets = object.get("assets")?.as_array()?;
    let assets = keep_valid(assets, |a| {
        Some(GitHubAsset {
            name: a.get("name")?.as_str()?.to_string(),
            browser_download_url: a.get("browser_download_url")?.as_str()?.to_string(),
        })
    })
    .items;
    Some(GitHubRelease {
        tag_name,
        prerelease: object.get("prerelease") == Some(&Value::Bool(true)),
        draft: object.get("draft") == Some(&Value::Bool(true)),
        assets,
    })
}

/// One GitHub release; anything else is refused.
pub fn valid_release(raw: &Value) -> Result<GitHubRelease, ValidateError> {
    as_release(raw).ok_or(ValidateError::NotRelease)
}

/// A list of GitHub releases; entries that are not releases are dropped.
pub fn valid_release_list(raw: &Value) -> Result<Vec<GitHubRelease>, ValidateError> {
    let list = raw.as_array().ok_or(ValidateError::NotReleaseList)?;
    Ok(list.iter().filter_map(as_release).collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn good_song() -> Value {
        json!({
            "uniqueId": "a", "tjaFolderPath": "Pop\\A", "tjaFilesPath": ["Pop\\A\\a.tja"], "tjaGenreFolder": "Pop",
            "tjaMD5": "x", "chartSize": 2.5, "chartTitle": "A", "chartDifficulties": { "Oni": 8 }, "chartMakers": {},
            "chartAudioFilePath": "a.ogg", "someFieldAddedLater": true
        })
    }

    #[test]
    fn soundtrack_keeps_valid_entries_including_unknown_fields() {
        let valid = valid_soundtrack(&json!([good_song()])).unwrap();
        assert_eq!(valid.ignored, 0);
        assert_eq!(valid.items.len(), 1);
        assert_eq!(valid.items[0].unique_id, "a");
        assert_eq!(valid.items[0].chart_size, 2.5);
    }

    #[test]
    fn soundtrack_drops_an_entry_missing_a_field_the_hub_relies_on() {
        let mut no_folder = good_song();
        no_folder.as_object_mut().unwrap().remove("tjaFolderPath");
        let mut bad_files = good_song();
        bad_files["uniqueId"] = json!("b");
        bad_files["tjaFilesPath"] = json!(["ok", 3]);
        let mut bad_levels = good_song();
        bad_levels["chartDifficulties"] = json!([]);
        let valid = valid_soundtrack(&json!([good_song(), no_folder, bad_files, bad_levels, null, "text"])).unwrap();
        let ids: Vec<_> = valid.items.iter().map(|s| s.unique_id.as_str()).collect();
        assert_eq!(ids, ["a"]);
        assert_eq!(valid.ignored, 5);
    }

    #[test]
    fn soundtrack_refuses_something_that_is_not_a_list() {
        assert!(valid_soundtrack(&json!({ "songs": [] })).is_err());
    }

    #[test]
    fn soundtrack_reads_from_bytes() {
        let bytes = serde_json::to_vec(&json!([good_song()])).unwrap();
        assert_eq!(valid_soundtrack_slice(&bytes).unwrap().items.len(), 1);
        assert!(valid_soundtrack_slice(b"not json").is_err());
    }

    #[test]
    fn asset_catalog_checks_each_list_with_its_own_field_prefix() {
        let skin =
            json!({ "skinName": "S", "skinFolder": "S", "skinVersion": "0.6.0", "skinSize": 10, "skinFilesPath": [] });
        let chara = json!({
            "charaName": "C", "charaFolder": "C", "charaVersion": "0.6.0", "charaSize": 1,
            "charaFilesPath": ["Characters\\C\\a.png"]
        });
        let (catalog, ignored) = valid_asset_catalog(&json!({
            "Skins": [skin, chara], "Characters": [chara, skin], "Puchicharas": [chara]
        }))
        .unwrap();
        assert_eq!(ignored, 2);
        assert_eq!(catalog.skins.len(), 1);
        assert_eq!(catalog.skins[0].folder, "S");
        assert_eq!(catalog.characters.len(), 1);
        assert_eq!(catalog.characters[0].files_path, ["Characters\\C\\a.png"]);
        assert_eq!(catalog.puchicharas.len(), 1);
    }

    #[test]
    fn asset_catalog_gives_an_empty_list_for_a_missing_type() {
        let skin =
            json!({ "skinName": "S", "skinFolder": "S", "skinVersion": "0.6.0", "skinSize": 10, "skinFilesPath": [] });
        let (catalog, _) = valid_asset_catalog(&json!({ "Skins": [skin] })).unwrap();
        assert!(catalog.characters.is_empty());
        assert!(valid_asset_catalog(&json!([])).is_err());
    }

    #[test]
    fn release_keeps_a_release_and_drops_malformed_assets() {
        let release = valid_release(&json!({
            "tag_name": "0.6.0.83", "prerelease": false,
            "assets": [
                { "name": "OpenTaiko.Win.x64.zip", "browser_download_url": "https://github.com/x/y.zip" },
                { "name": "broken" }
            ]
        }))
        .unwrap();
        assert_eq!(release.tag_name, "0.6.0.83");
        assert!(!release.draft);
        let names: Vec<_> = release.assets.iter().map(|a| a.name.as_str()).collect();
        assert_eq!(names, ["OpenTaiko.Win.x64.zip"]);
    }

    #[test]
    fn release_refuses_an_answer_that_is_not_a_release() {
        assert!(valid_release(&json!({ "message": "API rate limit exceeded" })).is_err());
        assert!(valid_release(&Value::Null).is_err());
        let list = valid_release_list(&json!([{ "tag_name": "a", "assets": [] }, { "message": "x" }])).unwrap();
        let tags: Vec<_> = list.iter().map(|r| r.tag_name.as_str()).collect();
        assert_eq!(tags, ["a"]);
        assert!(valid_release_list(&json!({ "message": "x" })).is_err());
    }
}
