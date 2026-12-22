// startup steps; call order: `install_panic_hook`, `HubPaths::resolve`, `single_instance::acquire`,
// `relocate`, `paths::usable_log_dir`, `logging::init`, `log_startup`, `begin`; at exit `Guard::end_session`

use std::path::Path;

use crate::guard::Guard;
use crate::paths::HubPaths;
use crate::relocate::Report;

/// Records panics in the log before they take the process down: a desktop-launched user
/// never sees stderr.
pub fn install_panic_hook() {
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let location = info
            .location()
            .map(|l| format!("{}:{}", l.file(), l.line()))
            .unwrap_or_else(|| "unknown location".to_string());
        let message = info
            .payload()
            .downcast_ref::<&str>()
            .map(|s| (*s).to_string())
            .or_else(|| info.payload().downcast_ref::<String>().cloned())
            .unwrap_or_else(|| "(no message)".to_string());
        log::error!("PANIC at {}: {}", location, message);
        eprintln!("PANIC at {}: {}", location, message);
        previous(info);
    }));
}

/// Moves the Hub's folders out of Documents on Linux and macOS, before anything creates
/// folders in the new place (the log folder). `log_startup` logs the returned lines.
pub fn relocate(paths: &HubPaths) -> Report {
    #[cfg(all(not(debug_assertions), not(target_os = "windows")))]
    if let (Some(old_root), Some(new_root), Some(roots)) = (
        crate::paths::old_shared_root(),
        paths.hub_root.as_deref(),
        paths.roots_file(),
    ) {
        let report = crate::relocate::migrate_documents_layout(&old_root, new_root, &paths.instances_file(), &roots);
        for line in &report.lines {
            eprintln!("{}", line);
        }
        return report;
    }
    let _ = paths;
    Report::default()
}

/// The first lines of every log: version, OS, log folder, and what the relocation did.
pub fn log_startup(log_dir: Option<&Path>, report: &Report) {
    log::info!(
        "OpenTaiko Hub {} starting on {}",
        crate::paths::VERSION,
        std::env::consts::OS
    );
    match log_dir {
        Some(dir) => log::info!("Logging to {}", dir.display()),
        None => log::warn!("No writable log folder; logging to stderr only"),
    }
    for line in &report.lines {
        log::info!("{}", line);
    }
}

/// Reads the instance folders, records the session, and sweeps what earlier runs left
/// (in a thread of its own).
pub fn begin(paths: HubPaths) -> Guard {
    let guard = Guard::init(paths);
    let paths = guard.paths().clone();
    let instances = guard.instance_roots();
    // Linux and macOS kept tmp in Documents itself before the Hub had a folder
    #[cfg(all(not(debug_assertions), not(target_os = "windows")))]
    let old_tmp = crate::paths::old_shared_root().map(|root| root.join("tmp"));
    #[cfg(any(debug_assertions, target_os = "windows"))]
    let old_tmp = None;
    // after a run that did not end normally, what downloads left before this start
    let deep_before = guard.begin_session().then(std::time::SystemTime::now);
    let write_dirs = guard.atomic_write_dirs();
    std::thread::spawn(move || {
        crate::guard::sweep_leftovers(paths.hub_root.clone(), instances, old_tmp, deep_before);
        for dir in &write_dirs {
            crate::writes::remove_stale_temps(dir);
        }
        crate::scan::prune_cache(&paths.cache_dir.join("scan"));
        crate::download::prune_cache(&paths.cache_dir.join("http"));
    });
    guard
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_first_start_records_the_session_and_no_instance() {
        let tmp = tempfile::tempdir().unwrap();
        let guard = begin(HubPaths::under(tmp.path()));
        assert!(guard.instance_roots().is_empty());
        let roots = guard.paths().roots_file().unwrap();
        assert_eq!(
            std::fs::read_to_string(&roots)
                .map(|t| t.contains("\"instances\":[]"))
                .ok(),
            Some(true)
        );
    }
}
