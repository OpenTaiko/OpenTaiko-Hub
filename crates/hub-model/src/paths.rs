//! Pure path rules: catalog path checks, build target, build folder length.

use crate::types::HubOs;

/// Shared Songs library folder, inside the Hub's root.
pub const SONGS_DIR: &str = "Songs";
/// Scratch folder, inside the Hub's root.
pub const TMP_DIR: &str = "tmp";
/// Pre-0.2 single-instance game folder, adopted as the first instance on upgrade.
pub const LEGACY_INSTANCE_DIR: &str = "OpenTaiko";

/// A relative path from a remote catalog, safe to join onto a folder on disk: not empty,
/// no drive letter, no leading slash, no ".." step.
pub fn is_plain_rel_path(p: &str) -> bool {
    let b = p.as_bytes();
    if b.is_empty() || b[0] == b'/' || b[0] == b'\\' {
        return false;
    }
    if b.len() >= 2 && b[0].is_ascii_alphabetic() && b[1] == b':' {
        return false;
    }
    !p.split(['\\', '/']).any(|part| part == "..")
}

/// CPU architecture, as game releases and .NET name it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HubArch {
    X64,
    Arm64,
    Unsupported,
}

impl HubArch {
    /// The CPU the Hub runs on.
    pub fn current() -> HubArch {
        if cfg!(target_arch = "x86_64") {
            HubArch::X64
        } else if cfg!(target_arch = "aarch64") {
            HubArch::Arm64
        } else {
            HubArch::Unsupported
        }
    }

    /// "x64", "arm64" or "Unsupported".
    pub fn as_str(self) -> &'static str {
        match self {
            HubArch::X64 => "x64",
            HubArch::Arm64 => "arm64",
            HubArch::Unsupported => "Unsupported",
        }
    }
}

/// What a game build is made for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BuildTarget {
    /// Release asset suffix, "Linux.x64.zip".
    pub asset_suffix: String,
    /// .NET runtime identifier of an experimental build, "linux-x64".
    pub rid: String,
    /// "Linux x64".
    pub label: String,
}

impl BuildTarget {
    pub fn new(os: HubOs, arch: HubArch) -> BuildTarget {
        let rid_os = match os {
            HubOs::Win => "win",
            HubOs::Linux => "linux",
            HubOs::Mac => "osx",
            HubOs::Unsupported => "unsupported",
        };
        BuildTarget {
            asset_suffix: format!("{}.{}.zip", os.as_str(), arch.as_str()),
            rid: format!("{rid_os}-{}", arch.as_str()),
            label: format!("{} {}", os.as_str(), arch.as_str()),
        }
    }

    /// The system and CPU the Hub runs on.
    pub fn current() -> BuildTarget {
        BuildTarget::new(HubOs::current(), HubArch::current())
    }
}

/// Deepest path the game's source tree reaches below its own root, with headroom.
pub const BUILD_TREE_DEPTH: usize = 160;
/// Windows refuses longer paths unless long paths are enabled.
pub const WINDOWS_MAX_PATH: usize = 259;

fn utf16_len(s: &str) -> usize {
    s.encode_utf16().count()
}

/// True when the game's source tree fits below `build_dir` (always true off Windows).
pub fn build_path_fits(os: HubOs, build_dir: &str) -> bool {
    os != HubOs::Win || utf16_len(build_dir) + 1 + BUILD_TREE_DEPTH <= WINDOWS_MAX_PATH
}

/// True when `fallback` is worth using over `preferred` for a build folder.
pub fn is_shorter_build_path(preferred: &str, fallback: &str) -> bool {
    utf16_len(fallback) < utf16_len(preferred)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_plain_relative_catalog_paths() {
        assert!(is_plain_rel_path("01 Pop\\Song\\song.tja"));
        assert!(is_plain_rel_path("Characters/Name/a.png"));
        assert!(is_plain_rel_path("Re..Zero"));
    }

    #[test]
    fn refuses_anything_that_could_place_a_file_elsewhere() {
        assert!(!is_plain_rel_path(""));
        assert!(!is_plain_rel_path("..\\..\\Windows\\x.dll"));
        assert!(!is_plain_rel_path("Pop/../../x"));
        assert!(!is_plain_rel_path("C:\\Windows\\x.dll"));
        assert!(!is_plain_rel_path("/etc/passwd"));
        assert!(!is_plain_rel_path("\\\\server\\share"));
        assert!(!is_plain_rel_path("c:x"));
    }

    #[test]
    fn names_the_build_target_like_releases_and_dotnet_do() {
        let t = BuildTarget::new(HubOs::Linux, HubArch::X64);
        assert_eq!(
            (t.asset_suffix.as_str(), t.rid.as_str(), t.label.as_str()),
            ("Linux.x64.zip", "linux-x64", "Linux x64")
        );
        let t = BuildTarget::new(HubOs::Mac, HubArch::Arm64);
        assert_eq!(
            (t.asset_suffix.as_str(), t.rid.as_str()),
            ("Mac.arm64.zip", "osx-arm64")
        );
        assert_eq!(BuildTarget::new(HubOs::Win, HubArch::X64).rid, "win-x64");
    }

    #[test]
    fn only_windows_limits_the_build_folder_length() {
        let short = "C:\\Hub\\tmp\\ab12cd34";
        let long = format!("C:\\{}", "x".repeat(120));
        assert!(build_path_fits(HubOs::Win, short));
        assert!(!build_path_fits(HubOs::Win, &long));
        assert!(build_path_fits(HubOs::Linux, &long));
        // 259 = path + separator + 160
        assert!(build_path_fits(HubOs::Win, &"x".repeat(98)));
        assert!(!build_path_fits(HubOs::Win, &"x".repeat(99)));
    }

    #[test]
    fn prefers_a_strictly_shorter_fallback() {
        assert!(is_shorter_build_path("C:\\long\\path", "C:\\t"));
        assert!(!is_shorter_build_path("C:\\t", "C:\\t"));
    }
}
