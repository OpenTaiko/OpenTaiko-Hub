// startup steps; call order: `install_panic_hook`, `HubPaths::resolve`, `single_instance::acquire`,
// `relocate`, `paths::usable_log_dir`, `logging::init`, `log_startup`, `begin`; at exit `Guard::end_session`

use std::path::Path;
use std::sync::Mutex;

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

/// Moves the Hub's data to its current root folder, before anything creates folders there
/// (the log folder) so the old ones can still move: a dev build's data out of target/debug,
/// and on Linux and macOS the Hub's folders out of Documents itself. The returned lines
/// are printed to stderr now and logged by `log_startup`.
pub fn relocate(paths: &HubPaths) -> Report {
    let registry = paths.instances_file();
    // the roots file is moved to where guard.rs reads it before the relocation rewrites it
    crate::guard::move_into_private_dir(&paths.local_data_dir);
    let roots = paths
        .roots_file()
        .unwrap_or_else(|| paths.local_data_dir.join(crate::guard::INSTANCE_ROOTS));
    #[cfg(debug_assertions)]
    let report = std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(Path::to_path_buf))
        .zip(paths.hub_root.clone())
        .map(|(old_root, new_root)| crate::devdata::migrate_from(&old_root, &new_root, &registry, &roots))
        .unwrap_or_default();
    #[cfg(all(not(debug_assertions), not(target_os = "windows")))]
    let report = match (crate::paths::old_shared_root(), paths.hub_root.as_deref()) {
        (Some(old_root), Some(new_root)) => {
            crate::relocate::migrate_documents_layout(&old_root, new_root, &registry, &roots)
        }
        _ => Report::default(),
    };
    #[cfg(all(not(debug_assertions), target_os = "windows"))]
    let report = {
        let _ = (&registry, &roots);
        Report::default()
    };
    for line in &report.lines {
        eprintln!("{}", line);
    }
    report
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

/// What moving the Hub's data did at startup, kept until the app tells the user once.
#[derive(Default)]
pub struct RelocationNotice(Mutex<Option<Report>>);

impl RelocationNotice {
    /// Keeps `report` when there is something to tell.
    pub fn new(report: &Report) -> Self {
        Self(Mutex::new((!report.is_quiet()).then(|| report.clone())))
    }

    /// The report, once.
    pub fn take(&self) -> Option<Report> {
        self.0.lock().unwrap_or_else(|e| e.into_inner()).take()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_relocation_report_is_told_once_and_only_when_something_moved() {
        assert!(RelocationNotice::new(&Report::default()).take().is_none());
        let tmp = tempfile::tempdir().unwrap();
        let mut report = Report::new(tmp.path());
        report.problem("Could not move x".into());
        let kept = RelocationNotice::new(&report);
        assert_eq!(
            kept.take().map(|r| r.problems),
            Some(vec!["Could not move x".to_string()])
        );
        assert!(kept.take().is_none());
    }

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
