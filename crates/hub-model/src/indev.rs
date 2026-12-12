//! Building the game from source (InDev builds): stages and the SDK check.

use crate::repos::{source_zip_url, GAME_REPO};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BuildStage {
    CheckSdk,
    Fetch,
    Download,
    Extract,
    Build,
    Install,
}

/// Source archive name inside the build folder.
pub const SOURCE_ZIP_NAME: &str = "src.zip";
/// Folder the source is moved to: one letter, every character counts against the Windows path limit.
pub const SOURCE_DIR: &str = "s";
/// Folder the build publishes into, beside the source.
pub const PUBLISH_DIR: &str = "p";

/// Source archive of one commit of the game.
pub fn game_source_zip_url(sha: &str) -> String {
    source_zip_url(&GAME_REPO, sha)
}

/// True when `dotnet --list-sdks` lists an SDK the game builds with (8 or later).
pub fn has_dotnet_sdk<S: AsRef<str>>(lines: &[S]) -> bool {
    lines.iter().any(|line| {
        let line = line.as_ref().trim();
        let digits: String = line.chars().take_while(|c| c.is_ascii_digit()).collect();
        !digits.is_empty()
            && line[digits.len()..].starts_with('.')
            && digits.parse::<u64>().is_ok_and(|major| major >= 8)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_an_sdk_of_version_8_or_later() {
        assert!(has_dotnet_sdk(&["8.0.100 [C:\\Program Files\\dotnet\\sdk]"]));
        assert!(has_dotnet_sdk(&["6.0.400 [x]", "  9.0.1 [y]"]));
        assert!(has_dotnet_sdk(&["10.0.0 [x]"]));
        assert!(!has_dotnet_sdk(&["7.0.400 [x]"]));
        assert!(!has_dotnet_sdk(&["8 [x]"]));
        assert!(!has_dotnet_sdk::<&str>(&[]));
        assert!(!has_dotnet_sdk(&["No SDKs were found."]));
    }

    #[test]
    fn source_archive_is_the_games_commit() {
        assert_eq!(
            game_source_zip_url("abc"),
            "https://codeload.github.com/0AuBSQ/OpenTaiko/zip/abc"
        );
    }
}
