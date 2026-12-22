//! Catalog path checks and the build target.

use crate::types::HubOs;

/// Shared Songs library folder, inside the Hub's root.
pub const SONGS_DIR: &str = "Songs";

/// A relative path from a remote catalog, safe to join onto a folder on disk: not empty,
/// no drive letter, no leading slash, no ".." step.
// percent-encoded dots and separators: a url would read them as such
pub fn is_plain_rel_path(p: &str) -> bool {
    let b = p.as_bytes();
    if b.is_empty() || b[0] == b'/' || b[0] == b'\\' {
        return false;
    }
    if b.len() >= 2 && b[0].is_ascii_alphabetic() && b[1] == b':' {
        return false;
    }
    let lower = p.to_ascii_lowercase();
    if ["%2e", "%2f", "%5c"].iter().any(|code| lower.contains(code)) || p.contains(['\t', '\n', '\r']) {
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

    // the url crate reads these as ".." and leaves the branch, the server decodes the rest
    #[test]
    fn refuses_percent_encoded_dots_and_separators() {
        let main = "https://raw.githubusercontent.com/OpenTaiko/OpenTaiko-Soundtrack/main/";
        for dots in ["%2e%2e", "%2E%2e", ".%2e", "%2E."] {
            let path = format!("{dots}/0123456/x.tja");
            let url = url::Url::parse(&format!("{main}{path}")).unwrap();
            assert!(!url.as_str().starts_with(main), "{url}");
            assert!(!is_plain_rel_path(&path), "{path}");
        }
        for path in [
            "Pop/%2e/x.tja",
            "Pop%2f..%2fx",
            "Pop%5C..%5Cx",
            "%2Fetc/passwd",
            ".\t./x.tja",
        ] {
            assert!(!is_plain_rel_path(path), "{path}");
        }
        // names with a plain %
        for path in [
            "01 Pop\\100% Love\\song.tja",
            "50%/x.tja",
            "%/x",
            "2%20off/x.tja",
            "100%25/x.tja",
        ] {
            assert!(is_plain_rel_path(path), "{path}");
        }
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
}
