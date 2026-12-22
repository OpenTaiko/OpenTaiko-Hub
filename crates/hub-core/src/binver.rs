// game version read from the built binary
use pelite::pe32::Pe as Pe32;
use pelite::pe64::Pe as Pe64;
use pelite::FileMap;
use std::path::Path;

use crate::guard::Guard;
use crate::library::blocking;
use crate::{Error, Result};

const GAME_DLL_NAME: &str = "OpenTaiko.dll";

fn version_from_info(version_info: pelite::resources::version_info::VersionInfo) -> (Option<String>, Option<String>) {
    let version = version_info.fixed().map(|fixed| {
        let v = fixed.dwFileVersion;
        format!("{}.{}.{}.{}", v.Major, v.Minor, v.Patch, v.Build)
    });

    let mut original_filename: Option<String> = None;
    for lang in version_info.translation() {
        if let Some(value) = version_info.value(*lang, "OriginalFilename") {
            let trimmed = value.trim_end_matches('\0').trim().to_string();
            if !trimmed.is_empty() {
                original_filename = Some(trimmed);
                break;
            }
        }
    }

    (version, original_filename)
}

fn version_from_pe(data: &[u8]) -> Option<(String, Option<String>)> {
    let (version, original_filename) = match pelite::PeFile::from_bytes(data).ok()? {
        pelite::Wrap::T32(pe) => version_from_info(pe.resources().ok()?.version_info().ok()?),
        pelite::Wrap::T64(pe) => version_from_info(pe.resources().ok()?.version_info().ok()?),
    };
    version.map(|v| (v, original_filename))
}

/// Scans a .NET single-file bundle (or any blob) for embedded PE images and returns the
/// file version of the one matching `want_filename`.
fn scan_embedded_pe_version(data: &[u8], want_filename: &str) -> Option<String> {
    let finder = memchr::memmem::Finder::new(b"MZ");
    for offset in finder.find_iter(data) {
        if offset + 0x40 > data.len() {
            break;
        }
        let e_lfanew = u32::from_le_bytes([
            data[offset + 0x3C],
            data[offset + 0x3D],
            data[offset + 0x3E],
            data[offset + 0x3F],
        ]) as usize;
        // Sanity bounds: managed images keep the PE header close to the DOS header
        if !(0x40..=0x1000).contains(&e_lfanew) || offset + e_lfanew + 4 > data.len() {
            continue;
        }
        if &data[offset + e_lfanew..offset + e_lfanew + 4] != b"PE\0\0" {
            continue;
        }
        if let Some((version, Some(original))) = version_from_pe(&data[offset..]) {
            if original.eq_ignore_ascii_case(want_filename) {
                return Some(version);
            }
        }
    }
    None
}

fn version_from_file(path: &Path) -> Option<String> {
    let map = FileMap::open(path).ok()?;
    let data = map.as_ref();
    // windows apphost: its own version resource
    if let Some((version, _)) = version_from_pe(data) {
        return Some(version);
    }
    // linux single-file bundle: the embedded OpenTaiko.dll
    scan_embedded_pe_version(data, GAME_DLL_NAME)
}

/// The version of the game in `instance_dir`, read from its binary. `None` when no build
/// is there or none can be read.
async fn get_game_version(guard: &Guard, instance_dir: &Path) -> Result<Option<String>> {
    let dir = guard.checked(instance_dir)?;
    let found = move || {
        ["OpenTaiko.exe", "OpenTaiko.dll", "OpenTaiko"]
            .iter()
            .map(|name| dir.join(name))
            .filter(|path| path.is_file())
            .find_map(|path| version_from_file(&path))
    };
    blocking(move || Ok::<_, Error>(found())).await
}

/// The instance's version: from the game binary, else from version.json.
pub async fn read_instance_version(guard: &Guard, instance_dir: &Path) -> Option<String> {
    match get_game_version(guard, instance_dir).await {
        Ok(Some(version)) => return Some(version),
        Ok(None) => {}
        Err(e) => log::error!("get_game_version failed: {e}"),
    }
    let file = instance_dir.join("version.json");
    let text = tokio::fs::read_to_string(file).await.ok()?;
    let json: serde_json::Value = serde_json::from_str(&text).ok()?;
    json.get("version")?.as_str().map(String::from)
}

#[cfg(test)]
mod tests {
    use super::*;

    //   OTK_TEST_GAME_BINARY=<path> OTK_TEST_GAME_VERSION=<expected> cargo test -- --ignored
    // worth both a Linux single-file release and a Windows build: they are read differently
    #[test]
    #[ignore = "needs OTK_TEST_GAME_BINARY and OTK_TEST_GAME_VERSION"]
    fn reads_the_version_of_a_real_game_binary() {
        let path = std::env::var_os("OTK_TEST_GAME_BINARY").expect("OTK_TEST_GAME_BINARY is not set");
        let expected = std::env::var("OTK_TEST_GAME_VERSION").expect("OTK_TEST_GAME_VERSION is not set");
        let version = version_from_file(Path::new(&path));
        assert_eq!(version.as_deref(), Some(expected.as_str()));
    }
}
