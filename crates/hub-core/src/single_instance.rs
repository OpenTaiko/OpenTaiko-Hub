// one Hub at a time: lock file and local socket

use std::fs::{File, OpenOptions, TryLockError};
use std::io::{BufRead, BufReader, Write};
use std::path::Path;
use std::time::Duration;

use interprocess::local_socket::{prelude::*, ListenerOptions, Name, Stream};

use crate::paths::HubPaths;

const LOCK_FILE: &str = "hub.lock";
const SHOW: &str = "show";

/// Another Hub runs; it was asked to show its window.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AlreadyRunning {
    /// The running Hub did not answer.
    pub unreachable: bool,
}

impl std::fmt::Display for AlreadyRunning {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Another OpenTaiko Hub is running")?;
        if self.unreachable {
            f.write_str(" but could not be reached")?;
        }
        Ok(())
    }
}

impl std::error::Error for AlreadyRunning {}

/// Held for as long as the Hub runs.
pub struct InstanceGuard {
    _lock: Option<File>,
    warnings: Vec<String>,
}

impl InstanceGuard {
    fn unlocked(warning: String) -> Self {
        Self {
            _lock: None,
            warnings: vec![warning],
        }
    }

    /// Warnings from `acquire`, for the log once it exists.
    pub fn take_warnings(&mut self) -> Vec<String> {
        std::mem::take(&mut self.warnings)
    }
}

/// Makes this Hub the one that runs, or asks the running one to show itself. `on_show` is
/// called from a background thread each time a later start asks. Debug builds always run:
/// they share the installed Hub's folders and must start beside it.
// runs before the logger: warnings are kept on the guard
pub fn acquire(paths: &HubPaths, on_show: impl Fn() + Send + 'static) -> Result<InstanceGuard, AlreadyRunning> {
    if cfg!(debug_assertions) {
        return Ok(InstanceGuard {
            _lock: None,
            warnings: Vec::new(),
        });
    }
    acquire_in(&paths.local_data_dir, on_show)
}

fn acquire_in(dir: &Path, on_show: impl Fn() + Send + 'static) -> Result<InstanceGuard, AlreadyRunning> {
    let lock = std::fs::create_dir_all(dir).and_then(|()| {
        OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(dir.join(LOCK_FILE))
    });
    let lock = match lock {
        Ok(file) => file,
        Err(e) => {
            // never the reason the Hub does not start
            return Ok(InstanceGuard::unlocked(format!(
                "Could not open {}: {e}; not checking for another Hub",
                dir.join(LOCK_FILE).display()
            )));
        }
    };
    match lock.try_lock() {
        Ok(()) => {}
        Err(TryLockError::WouldBlock) => {
            return Err(AlreadyRunning {
                unreachable: !ask_to_show(dir),
            });
        }
        Err(TryLockError::Error(e)) => {
            return Ok(InstanceGuard::unlocked(format!(
                "Could not lock {}: {e}; not checking for another Hub",
                dir.join(LOCK_FILE).display()
            )));
        }
    }
    let mut warnings = Vec::new();
    match socket_name(dir).and_then(|name| ListenerOptions::new().name(name).try_overwrite(true).create_sync()) {
        Ok(listener) => {
            std::thread::spawn(move || {
                for conn in listener.incoming().filter_map(Result::ok) {
                    let mut line = String::new();
                    if BufReader::new(conn).read_line(&mut line).is_ok() && line.trim() == SHOW {
                        on_show();
                    }
                }
            });
        }
        Err(e) => warnings.push(format!("Could not listen for later starts: {e}")),
    }
    Ok(InstanceGuard {
        _lock: Some(lock),
        warnings,
    })
}

/// Tells the running Hub to show itself; false when it never answered.
// it may still be starting: a few tries
fn ask_to_show(dir: &Path) -> bool {
    for _ in 0..20 {
        if let Ok(mut stream) = socket_name(dir).and_then(Stream::connect) {
            let _ = stream.write_all(format!("{SHOW}\n").as_bytes());
            return true;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    false
}

/// Per user: named pipes are shared by the whole machine, so the name carries a digest of
/// the user's own folder.
#[cfg(windows)]
fn socket_name(dir: &Path) -> std::io::Result<Name<'static>> {
    use sha1::Digest;
    let digest = hex::encode(sha1::Sha1::digest(dir.to_string_lossy().as_bytes()));
    let name = std::ffi::OsString::from(format!("{}-{}", crate::paths::APP_IDENTIFIER, &digest[..16]));
    Ok(name
        .to_ns_name::<interprocess::local_socket::GenericNamespaced>()?
        .into_owned())
}

/// A socket file in the user's own folder.
#[cfg(not(windows))]
fn socket_name(dir: &Path) -> std::io::Result<Name<'static>> {
    let path: std::path::PathBuf = dir.join("hub.sock");
    Ok(path
        .to_fs_name::<interprocess::local_socket::GenericFilePath>()?
        .into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;

    #[test]
    fn a_second_start_shows_the_first_and_stops() {
        let tmp = tempfile::tempdir().unwrap();
        let (shown, seen) = mpsc::channel();
        let mut first = acquire_in(tmp.path(), move || shown.send(()).unwrap()).expect("the first start runs");
        assert!(first.take_warnings().is_empty());
        assert_eq!(
            acquire_in(tmp.path(), || {}).err(),
            Some(AlreadyRunning { unreachable: false })
        );
        seen.recv_timeout(Duration::from_secs(5))
            .expect("the first Hub was asked to show itself");
        drop(first);
        // once the first is gone, a new start runs
        assert!(acquire_in(tmp.path(), || {}).is_ok());
    }

    #[test]
    fn an_unusable_lock_folder_keeps_a_warning() {
        let tmp = tempfile::tempdir().unwrap();
        // a file where the folder should be
        let blocked = tmp.path().join("blocked");
        std::fs::write(&blocked, "").unwrap();
        let mut guard = acquire_in(&blocked, || {}).expect("the Hub still starts");
        let warnings = guard.take_warnings();
        assert_eq!(warnings.len(), 1);
        assert!(warnings[0].starts_with("Could not open"), "{warnings:?}");
        assert!(guard.take_warnings().is_empty());
    }

    #[test]
    fn names_an_unreachable_hub() {
        assert_eq!(
            AlreadyRunning { unreachable: true }.to_string(),
            "Another OpenTaiko Hub is running but could not be reached"
        );
    }
}
