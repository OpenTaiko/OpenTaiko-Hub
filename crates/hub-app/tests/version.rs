// packaging config version against the workspace version

use std::path::Path;

#[test]
fn packager_config_has_the_workspace_version() {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../packaging/Packager.toml");
    let config = std::fs::read_to_string(&path).expect("packaging/Packager.toml");
    // top-level key, before the first table
    let version = config
        .lines()
        .take_while(|line| !line.trim_start().starts_with('['))
        .find_map(|line| {
            let (key, value) = line.split_once('=')?;
            (key.trim() == "version").then(|| value.trim().trim_matches('"').to_string())
        })
        .expect("version in packaging/Packager.toml");
    assert_eq!(
        version,
        env!("CARGO_PKG_VERSION"),
        "packaging/Packager.toml version differs from [workspace.package] in Cargo.toml"
    );
}
