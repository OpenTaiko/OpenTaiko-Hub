//! Build sources: GitHub releases and experimental builds (prereleases, InDev branches).

use serde_json::Value;

use crate::repos::{api_url, encode_uri_component, GAME_REPO};
use crate::types::{BuildOption, GitHubRelease};
use crate::versions::is_version_below;

/// A branch build of a version that is not released yet.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct IndevBuild {
    pub branch: &'static str,
    pub label: &'static str,
    /// The version this branch will become; offered until it is released.
    pub version: &'static str,
}

/// Each entry is listed only while its `version` is unreleased, so a branch drops off the
/// list on its release day without touching instances already built from it.
pub const INDEV_BUILDS: [IndevBuild; 1] = [IndevBuild {
    branch: "0.6.1-skinning-characters",
    label: "InDev 0.6.1",
    version: "0.6.1",
}];

/// Fallbacks for instances recorded before the branch was stored on them.
pub const INDEV_BRANCH: &str = INDEV_BUILDS[0].branch;
pub const INDEV_LABEL: &str = INDEV_BUILDS[0].label;

/// The version a branch build is recorded as until the built game's own can be read.
pub fn indev_version(branch: &str) -> Option<String> {
    INDEV_BUILDS
        .iter()
        .find(|b| b.branch == branch)
        .map(|b| format!("{}.0", b.version))
}

/// `latest` release of the game.
pub fn latest_release_url() -> String {
    format!("{}/releases/latest", api_url(&GAME_REPO))
}

/// The newest 15 releases, prereleases included.
pub fn recent_releases_url() -> String {
    format!("{}/releases?per_page=15", api_url(&GAME_REPO))
}

pub fn release_by_tag_url(tag: &str) -> String {
    format!("{}/releases/tags/{}", api_url(&GAME_REPO), encode_uri_component(tag))
}

pub fn branch_url(branch: &str) -> String {
    format!("{}/branches/{branch}", api_url(&GAME_REPO))
}

/// Head commit of a branch from GitHub's branch answer.
pub fn parse_branch_head(raw: &Value) -> Option<String> {
    raw.get("commit")?.get("sha")?.as_str().map(str::to_string)
}

/// Experimental sources: InDev branches whose target version is not released, then the
/// newest non-draft prerelease. `releases` is None when the list could not be fetched.
/// A branch needs a known latest release, so none is offered without one.
pub fn experimental_options(latest_tag: Option<&str>, releases: Option<&[GitHubRelease]>) -> Vec<BuildOption> {
    let mut options = Vec::new();
    if latest_tag.is_some_and(|t| !t.is_empty()) {
        for build in INDEV_BUILDS {
            if is_version_below(latest_tag, build.version) {
                options.push(BuildOption::Indev {
                    branch: build.branch.into(),
                    label: build.label.into(),
                });
            }
        }
    }
    if let Some(prerelease) = releases.and_then(|r| r.iter().find(|r| r.prerelease && !r.draft)) {
        options.push(BuildOption::Prerelease {
            tag: prerelease.tag_name.clone(),
            label: prerelease.tag_name.clone(),
        });
    }
    options
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn release(tag: &str, prerelease: bool, draft: bool) -> GitHubRelease {
        GitHubRelease {
            tag_name: tag.into(),
            prerelease,
            draft,
            assets: vec![],
        }
    }

    #[test]
    fn records_a_branch_build_as_its_target_version() {
        assert_eq!(indev_version(INDEV_BRANCH).as_deref(), Some("0.6.1.0"));
        assert_eq!(indev_version("other"), None);
    }

    #[test]
    fn offers_an_indev_branch_until_its_version_is_released() {
        let indev = BuildOption::Indev {
            branch: INDEV_BRANCH.into(),
            label: INDEV_LABEL.into(),
        };
        assert_eq!(experimental_options(Some("0.6.0.83"), None), vec![indev]);
        assert!(experimental_options(Some("0.6.1.0"), None).is_empty());
        assert!(experimental_options(Some("0.7.0.1"), None).is_empty());
        // unknown latest release: nothing offered
        assert!(experimental_options(None, None).is_empty());
        assert!(experimental_options(Some("nope"), None).is_empty());
    }

    #[test]
    fn offers_the_first_published_prerelease() {
        let releases = [
            release("0.7.0.3", false, false),
            release("0.7.0.2-draft", true, true),
            release("0.7.0.2-rc", true, false),
            release("0.7.0.1-rc", true, false),
        ];
        let options = experimental_options(Some("0.7.0.1"), Some(&releases));
        assert_eq!(
            options,
            vec![BuildOption::Prerelease {
                tag: "0.7.0.2-rc".into(),
                label: "0.7.0.2-rc".into()
            }]
        );
    }

    #[test]
    fn builds_the_api_addresses() {
        assert_eq!(
            latest_release_url(),
            "https://api.github.com/repos/0AuBSQ/OpenTaiko/releases/latest"
        );
        assert_eq!(
            recent_releases_url(),
            "https://api.github.com/repos/0AuBSQ/OpenTaiko/releases?per_page=15"
        );
        assert_eq!(
            release_by_tag_url("a b"),
            "https://api.github.com/repos/0AuBSQ/OpenTaiko/releases/tags/a%20b"
        );
        assert_eq!(
            branch_url("main"),
            "https://api.github.com/repos/0AuBSQ/OpenTaiko/branches/main"
        );
    }

    #[test]
    fn reads_the_branch_head() {
        assert_eq!(
            parse_branch_head(&json!({ "commit": { "sha": "abc" } })).as_deref(),
            Some("abc")
        );
        assert_eq!(parse_branch_head(&json!({ "message": "Not Found" })), None);
    }
}
