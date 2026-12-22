//! Installing a game build: stages, file entries, completeness check.

use crate::types::HubOs;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InstallStage {
    Download,
    Extract,
    Install,
}

/// One file to download into a folder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstallEntry {
    pub url: String,
    /// Destination relative to the folder the files are installed into.
    pub rel_path: String,
    /// Upstream git blob SHA: an identical local file is kept instead of downloaded.
    pub git_sha: Option<String>,
    /// Upstream size: a local file of another size is not read to be compared.
    pub size: Option<u64>,
    /// May be missing upstream; a 404 is reported as absent instead of failing.
    pub optional: bool,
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
}
