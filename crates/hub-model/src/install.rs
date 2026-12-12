//! Installing a game build: stages, file entries, completeness check.

use serde::{Deserialize, Serialize};

use crate::types::HubOs;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InstallStage {
    Download,
    Extract,
    Install,
}

/// One file to download into a folder.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InstallEntry {
    pub url: String,
    /// Destination relative to the folder the files are installed into.
    pub rel_path: String,
    /// Upstream git blob SHA: an identical local file is kept instead of downloaded.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub git_sha: Option<String>,
    /// Upstream size: a local file of another size is not read to be compared.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub size: Option<u64>,
    /// May be missing upstream; a 404 is reported as absent instead of failing.
    #[serde(default, skip_serializing_if = "is_false")]
    pub optional: bool,
}

fn is_false(value: &bool) -> bool {
    !*value
}

impl InstallEntry {
    /// An entry with no SHA, size or optional flag.
    pub fn new(url: impl Into<String>, rel_path: impl Into<String>) -> InstallEntry {
        InstallEntry {
            url: url.into(),
            rel_path: rel_path.into(),
            git_sha: None,
            size: None,
            optional: false,
        }
    }
}

/// Options of a zip install.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ZipOptions {
    /// The archive holds its files at its root (a skin package), not in one top folder.
    pub flat: bool,
    /// Drop the archive's Songs folder: songs live in the shared library.
    pub strip_songs: bool,
}

impl ZipOptions {
    /// A game release: a build's own songs are never installed.
    pub const RELEASE: ZipOptions = ZipOptions {
        flat: false,
        strip_songs: true,
    };
    /// A skin package.
    pub const SKIN: ZipOptions = ZipOptions {
        flat: true,
        strip_songs: false,
    };
}

/// The game executable's file name on this system.
pub fn game_executable(os: HubOs) -> &'static str {
    if os == HubOs::Win {
        "OpenTaiko.exe"
    } else {
        "OpenTaiko"
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_the_executable_per_system() {
        assert_eq!(game_executable(HubOs::Win), "OpenTaiko.exe");
        assert_eq!(game_executable(HubOs::Linux), "OpenTaiko");
        assert_eq!(game_executable(HubOs::Mac), "OpenTaiko");
    }

    #[test]
    fn entry_serializes_with_the_backend_names() {
        let mut entry = InstallEntry::new("https://x/y", "a/b.tja");
        entry.git_sha = Some("abc".into());
        assert_eq!(
            serde_json::to_value(&entry).unwrap(),
            serde_json::json!({ "url": "https://x/y", "relPath": "a/b.tja", "gitSha": "abc" })
        );
    }
}
