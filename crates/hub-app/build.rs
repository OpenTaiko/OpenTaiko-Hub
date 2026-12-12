// windows exe icon and version info
// the manifest comes from gpui (windows-manifest feature): none here

use std::{env, fs, path::PathBuf};

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }

    let manifest_dir = PathBuf::from(env::var("CARGO_MANIFEST_DIR").unwrap());
    let icon = manifest_dir.join("../../packaging/icons/icon.ico");
    println!("cargo:rerun-if-changed={}", icon.display());
    let icon = icon.canonicalize().expect("packaging/icons/icon.ico");

    let version = env::var("CARGO_PKG_VERSION").unwrap();
    let numeric = ["MAJOR", "MINOR", "PATCH"]
        .map(|part| env::var(format!("CARGO_PKG_VERSION_{part}")).unwrap())
        .join(",");
    let company = env::var("CARGO_PKG_AUTHORS").unwrap().replace(':', ", ");

    // id 1: gpui loads the window icon from it
    let rc = format!(
        r#"#pragma code_page(65001)
1 ICON "{icon}"
1 VERSIONINFO
FILEVERSION {numeric},0
PRODUCTVERSION {numeric},0
FILEOS 0x40004
FILETYPE 0x1
BEGIN
  BLOCK "StringFileInfo"
  BEGIN
    BLOCK "040904B0"
    BEGIN
      VALUE "CompanyName", "{company}"
      VALUE "FileDescription", "OpenTaiko Hub"
      VALUE "FileVersion", "{version}"
      VALUE "InternalName", "OpenTaiko-Hub"
      VALUE "OriginalFilename", "OpenTaiko-Hub.exe"
      VALUE "ProductName", "OpenTaiko Hub"
      VALUE "ProductVersion", "{version}"
    END
  END
  BLOCK "VarFileInfo"
  BEGIN
    VALUE "Translation", 0x409, 1200
  END
END
"#,
        icon = rc_escape(&icon.to_string_lossy()),
    );

    let out = PathBuf::from(env::var("OUT_DIR").unwrap()).join("hub.rc");
    fs::write(&out, rc).unwrap();
    embed_resource::compile_for(&out, ["OpenTaiko-Hub"], embed_resource::NONE)
        .manifest_required()
        .unwrap();
}

/// Path as an rc string literal body.
fn rc_escape(path: &str) -> String {
    path.trim_start_matches(r"\\?\").replace('\\', r"\\")
}
