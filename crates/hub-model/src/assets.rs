//! Skins, characters and puchicharas: catalog entries, install folders and download entries.

use serde_json::{Map, Value};

use crate::install::InstallEntry;
use crate::paths::is_plain_rel_path;
use crate::repos::{page_url, raw_url, SKINS_REPO};
use crate::validate::is_string_array;

pub const ASSETS_INFO_FILE: &str = "assets_info.json";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum AssetType {
    Skins,
    Characters,
    Puchicharas,
}

impl AssetType {
    pub const ALL: [AssetType; 3] = [AssetType::Skins, AssetType::Characters, AssetType::Puchicharas];

    /// Key of the type in assets_info.json.
    pub fn catalog_key(self) -> &'static str {
        match self {
            AssetType::Skins => "Skins",
            AssetType::Characters => "Characters",
            AssetType::Puchicharas => "Puchicharas",
        }
    }

    /// Prefix of the type's catalog fields ("skin" or "chara").
    pub fn prefix(self) -> &'static str {
        match self {
            AssetType::Skins => "skin",
            AssetType::Characters | AssetType::Puchicharas => "chara",
        }
    }

    /// Folder of the type inside an instance, "/" separated.
    pub fn base_dir(self) -> &'static str {
        match self {
            AssetType::Skins => "System",
            AssetType::Characters => "Global/Characters",
            AssetType::Puchicharas => "Global/PuchiChara",
        }
    }
}

/// One catalog entry; the catalog prefixes its keys with "skin" or "chara".
#[derive(Debug, Clone, PartialEq)]
pub struct AssetInfo {
    pub name: String,
    pub folder: String,
    pub folder_path: Option<String>,
    pub version: String,
    pub resolution: Option<String>,
    pub creator: Option<String>,
    pub preview_image: Option<String>,
    /// Size in megabytes.
    pub size: f64,
    pub files_path: Vec<String>,
}

impl AssetInfo {
    /// Reads the entry of one type; None when a field the Hub relies on is missing or mistyped.
    pub fn from_catalog_object(asset_type: AssetType, entry: &Map<String, Value>) -> Option<AssetInfo> {
        let p = asset_type.prefix();
        let string = |name: &str| {
            entry
                .get(&format!("{p}{name}"))
                .and_then(Value::as_str)
                .map(str::to_string)
        };
        let files = entry.get(&format!("{p}FilesPath"));
        if !is_string_array(files) {
            return None;
        }
        Some(AssetInfo {
            name: string("Name")?,
            folder: string("Folder")?,
            folder_path: string("FolderPath"),
            version: string("Version")?,
            resolution: string("Resolution"),
            creator: string("Creator"),
            preview_image: string("PreviewImage"),
            size: entry.get(&format!("{p}Size"))?.as_f64()?,
            files_path: files?
                .as_array()?
                .iter()
                .filter_map(|v| v.as_str().map(str::to_string))
                .collect(),
        })
    }

    /// The catalog paths that decide where files are written; each must be a plain relative path.
    pub fn catalog_paths(&self, asset_type: AssetType) -> Vec<&str> {
        let mut paths = vec![self.folder.as_str()];
        if asset_type != AssetType::Skins {
            paths.extend(self.files_path.iter().map(String::as_str));
        }
        paths
    }

    /// False when a catalog path could place a file outside the instance (refuse the install).
    pub fn has_plain_paths(&self, asset_type: AssetType) -> bool {
        self.catalog_paths(asset_type).into_iter().all(is_plain_rel_path)
    }

    /// Name of the skin's package in the skins release: spaces to dots, parentheses dropped.
    pub fn skin_zip_name(&self) -> String {
        format!("{}.zip", self.folder.replace(['(', ')'], "").replace(' ', "."))
    }

    /// Download address of the skin's package.
    pub fn skin_zip_url(&self) -> String {
        page_url(
            &SKINS_REPO,
            &format!("releases/download/system-assets/{}", self.skin_zip_name()),
        )
    }

    /// Files of a character or puchichara, to install into `<instance>/<base_dir>`; the first
    /// folder of each catalog path is the repository's own and is dropped.
    pub fn character_install_entries(&self) -> Vec<InstallEntry> {
        self.files_path
            .iter()
            .map(|file| {
                let rel = match file.split_once('\\') {
                    Some((first, rest)) if !first.is_empty() => rest,
                    _ => file.as_str(),
                };
                InstallEntry::new(
                    raw_url(&SKINS_REPO, &format!("Global/{}", file.replace('\\', "/"))),
                    rel.replace('\\', "/"),
                )
            })
            .collect()
    }
}

/// False for a folder name whose removal would reach above the asset's own folder.
pub fn is_safe_asset_folder(folder: &str) -> bool {
    !folder.split(['\\', '/']).any(|part| part.is_empty() || part == ".")
}

/// Catalog of every type.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct AssetCatalog {
    pub skins: Vec<AssetInfo>,
    pub characters: Vec<AssetInfo>,
    pub puchicharas: Vec<AssetInfo>,
}

impl AssetCatalog {
    pub fn list(&self, asset_type: AssetType) -> &[AssetInfo] {
        match asset_type {
            AssetType::Skins => &self.skins,
            AssetType::Characters => &self.characters,
            AssetType::Puchicharas => &self.puchicharas,
        }
    }

    pub fn list_mut(&mut self, asset_type: AssetType) -> &mut Vec<AssetInfo> {
        match asset_type {
            AssetType::Skins => &mut self.skins,
            AssetType::Characters => &mut self.characters,
            AssetType::Puchicharas => &mut self.puchicharas,
        }
    }
}

/// An asset found inside the instance.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LocalAsset {
    pub folder_name: String,
    pub version: String,
}

/// True when the instance has exactly this catalog version of the asset.
pub fn has_this_version(info: &AssetInfo, local: Option<&LocalAsset>) -> bool {
    local.is_some_and(|l| l.version == info.version)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn chara() -> AssetInfo {
        let value = json!({
            "charaName": "C", "charaFolder": "Miku (2)", "charaVersion": "0.6.0", "charaSize": 1.5,
            "charaFilesPath": ["Characters\\Miku\\a.png", "Characters\\Miku\\sub\\b.png"]
        });
        AssetInfo::from_catalog_object(AssetType::Characters, value.as_object().unwrap()).unwrap()
    }

    #[test]
    fn reads_the_prefixed_fields_of_its_type() {
        let value = json!({ "skinName": "S", "skinFolder": "S", "skinVersion": "1", "skinSize": 3, "skinFilesPath": [], "skinCreator": "me" });
        let skin = AssetInfo::from_catalog_object(AssetType::Skins, value.as_object().unwrap()).unwrap();
        assert_eq!(skin.creator.as_deref(), Some("me"));
        assert!(AssetInfo::from_catalog_object(AssetType::Characters, value.as_object().unwrap()).is_none());
    }

    #[test]
    fn names_the_skin_package_like_the_release_assets() {
        let mut info = chara();
        info.folder = "Cool Skin (v2)".into();
        assert_eq!(info.skin_zip_name(), "Cool.Skin.v2.zip");
        assert_eq!(
            info.skin_zip_url(),
            "https://github.com/OpenTaiko/OpenTaiko-Skins/releases/download/system-assets/Cool.Skin.v2.zip"
        );
    }

    #[test]
    fn drops_the_repository_folder_of_character_files() {
        let entries = chara().character_install_entries();
        assert_eq!(entries[0].rel_path, "Miku/a.png");
        assert_eq!(entries[1].rel_path, "Miku/sub/b.png");
        assert_eq!(
            entries[0].url,
            "https://raw.githubusercontent.com/OpenTaiko/OpenTaiko-Skins/main/Global/Characters/Miku/a.png"
        );
    }

    #[test]
    fn refuses_catalog_paths_that_could_leave_the_instance() {
        let mut info = chara();
        assert!(info.has_plain_paths(AssetType::Characters));
        info.files_path.push("..\\..\\x.dll".into());
        assert!(!info.has_plain_paths(AssetType::Characters));
        // skins only check their folder
        assert!(info.has_plain_paths(AssetType::Skins));
        info.folder = "..".into();
        assert!(!info.has_plain_paths(AssetType::Skins));
    }

    #[test]
    fn deletes_only_the_assets_own_folder() {
        assert!(is_safe_asset_folder("Skin"));
        assert!(is_safe_asset_folder("A/B"));
        assert!(!is_safe_asset_folder("."));
        assert!(!is_safe_asset_folder(""));
        assert!(!is_safe_asset_folder("A//B"));
        assert!(!is_safe_asset_folder("A/./B"));
    }

    #[test]
    fn types_map_to_their_instance_folders() {
        assert_eq!(AssetType::Skins.base_dir(), "System");
        assert_eq!(AssetType::Puchicharas.base_dir(), "Global/PuchiChara");
        assert_eq!(AssetType::Puchicharas.prefix(), "chara");
    }

    #[test]
    fn local_version_must_match() {
        let info = chara();
        let local = LocalAsset {
            folder_name: "Miku (2)".into(),
            version: "0.6.0".into(),
        };
        assert!(has_this_version(&info, Some(&local)));
        assert!(!has_this_version(&info, None));
    }
}
