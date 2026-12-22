// launching the game, extracting archives, opening folders and links

use std::fs::File;
use std::io::{BufReader, Read};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex, MutexGuard};

use zip::ZipArchive;

use crate::guard::Guard;
use crate::jobs::Jobs;
use crate::library::blocking;
use crate::Result;

/// Stderr kept from a launched game, enough to identify a missing library or a bad
/// interpreter without letting a chatty process grow this unboundedly.
const CHILD_STDERR_CAP: usize = 8 * 1024;

/// How long the error output of a game that exited is still read.
const STDERR_GRACE: std::time::Duration = std::time::Duration::from_secs(2);

/// The game binary's name without extension. Launching is limited to it, inside an
/// instance folder.
const GAME_BINARY: &str = "OpenTaiko";

/// How a game the Hub started ended.
#[derive(Clone, Debug)]
pub struct GameExit {
    pub code: Option<i32>,
    /// Set when the process was killed by a signal (Unix), where `code` is absent.
    pub signal: Option<i32>,
    /// Seconds the process survived, to tell a failed launch from a normal quit hours later.
    pub ran_for_secs: u64,
    /// The first 8 KiB of its error output, trimmed.
    pub stderr: String,
}

impl GameExit {
    pub fn success(&self) -> bool {
        self.code == Some(0)
    }
}

/// Instance folders whose game the Hub started and that is still running, once per copy.
/// Cheap to clone; the app keeps one.
#[derive(Clone, Default)]
pub struct RunningGames(Arc<Mutex<Vec<PathBuf>>>);

impl RunningGames {
    fn list(&self) -> MutexGuard<'_, Vec<PathBuf>> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// True while a game the Hub started from `dir` runs. It writes its save database back
    /// when it exits.
    pub fn is_running(&self, dir: &Path) -> bool {
        self.list()
            .iter()
            .any(|running| crate::migrate::is_same_dir(running, dir))
    }
}

/// Launches the game of an instance. Only the game binary of one of the Hub's instances
/// starts. `on_exit` is called from another thread once the game has exited.
pub async fn launch_game(
    guard: &Guard,
    games: &RunningGames,
    instance_dir: &Path,
    on_exit: impl FnOnce(GameExit) + Send + 'static,
) -> Result<()> {
    // checking the instance reads the disk, which a network drive that went away holds up
    let instance = {
        let guard = guard.clone();
        let dir = instance_dir.to_path_buf();
        blocking(move || guard.instance_dir(dir)).await?
    };
    let path = instance.join(GAME_BINARY);
    let full_path = if cfg!(windows) {
        path.with_extension("exe")
    } else {
        path
    };

    // Release zips are packed on a Windows CI runner, which does not store the unix
    // execute bit, so the extracted game binary is not executable
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if let Ok(meta) = std::fs::metadata(&full_path) {
            let mut perms = meta.permissions();
            perms.set_mode(perms.mode() | 0o111);
            let _ = std::fs::set_permissions(&full_path, perms);
        }
    }

    // stderr captured for the early-exit report
    let mut command = Command::new(&full_path);
    command.current_dir(&instance).stderr(Stdio::piped());
    #[cfg(target_os = "linux")]
    {
        let mut changes = crate::procs::game_env(&crate::procs::utf8_env(), &instance.to_string_lossy());
        // a library path that is not valid UTF-8 is extended as it is
        if let Some(raw) = crate::procs::non_utf8_var("LD_LIBRARY_PATH") {
            changes.retain(|(key, _)| key != "LD_LIBRARY_PATH");
            let rest = crate::procs::without_appimage_entries(&raw);
            let mut path = instance.as_os_str().to_os_string();
            // an empty entry would mean the current folder
            if !rest.is_empty() {
                path.push(":");
                path.push(rest);
            }
            command.env("LD_LIBRARY_PATH", path);
        }
        crate::procs::apply_env(&mut command, changes);
    }
    let mut child = command
        .spawn()
        .map_err(|e| format!("Failed to execute the app: {}", e))?;

    log::info!("Launched {} (pid {})", full_path.display(), child.id());
    games.list().push(instance.clone());

    // the watching thread also reaps the child, which otherwise stays a zombie
    let games = games.clone();
    std::thread::spawn(move || {
        let started = std::time::Instant::now();
        // in its own thread: a program the game started can keep the output open
        let kept = Arc::new(Mutex::new(Vec::<u8>::new()));
        let drained = child.stderr.take().map(|mut stream| {
            let kept = kept.clone();
            let (done, drained) = std::sync::mpsc::channel::<()>();
            std::thread::spawn(move || {
                // the first CHILD_STDERR_CAP bytes are kept, the rest drained, so the
                // child never blocks on a full pipe
                let mut buf = [0u8; 4096];
                while let Ok(n) = stream.read(&mut buf) {
                    if n == 0 {
                        break;
                    }
                    let mut kept = kept.lock().unwrap_or_else(|e| e.into_inner());
                    if kept.len() < CHILD_STDERR_CAP {
                        let room = CHILD_STDERR_CAP - kept.len();
                        kept.extend_from_slice(&buf[..n.min(room)]);
                    }
                }
                let _ = done.send(());
            });
            drained
        });

        let status = child.wait();
        let ran_for_secs = started.elapsed().as_secs();
        {
            let mut running = games.list();
            if let Some(at) = running.iter().position(|dir| dir == &instance) {
                running.remove(at);
            }
        }
        // the last lines a crash wrote, without waiting on a program still holding the output
        if let Some(drained) = drained {
            let _ = drained.recv_timeout(STDERR_GRACE);
        }
        let stderr_tail = String::from_utf8_lossy(&kept.lock().unwrap_or_else(|e| e.into_inner()))
            .trim()
            .to_string();
        let code = status.as_ref().ok().and_then(|s| s.code());
        let success = status.as_ref().map(|s| s.success()).unwrap_or(false);

        // a process killed by a signal reports no exit code
        #[cfg(unix)]
        let signal = {
            use std::os::unix::process::ExitStatusExt;
            status.as_ref().ok().and_then(|s| s.signal())
        };
        #[cfg(not(unix))]
        let signal: Option<i32> = None;

        if success {
            log::info!("The game exited normally after {} s", ran_for_secs);
        } else {
            log::error!(
                "The game exited (code {:?}, signal {:?}) after {} s. stderr: {}",
                code,
                signal,
                ran_for_secs,
                if stderr_tail.is_empty() {
                    "(empty)"
                } else {
                    &stderr_tail
                }
            );
        }
        on_exit(GameExit {
            code,
            signal,
            ran_for_secs,
            stderr: stderr_tail,
        });
    });

    Ok(())
}

/// Extracts an archive next to itself, in a new folder of its own, and returns the archive's
/// top folder. Entries that would land outside the folder are refused. `on_progress` gets the
/// whole percentage as it changes.
pub(crate) async fn unzip_and_get_first_folder(
    jobs: &Jobs,
    job: Option<&str>,
    zip_path: &Path,
    on_progress: impl Fn(f64) + Send + 'static,
) -> Result<PathBuf> {
    let zip_path = zip_path.to_path_buf();
    let cancel = jobs.token(job);

    blocking(move || {
        let file = File::open(&zip_path).map_err(|err| format!("ERR: Failed to open zip file: {}", err))?;
        let mut archive =
            ZipArchive::new(BufReader::new(file)).map_err(|err| format!("ERR: Failed to read zip archive: {}", err))?;

        let total_files = archive.len().max(1);
        let mut extracted_files = 0;
        let mut last_percent = usize::MAX;

        let zip_parent_dir = zip_path
            .parent()
            .ok_or_else(|| "ERR: Could not determine parent directory".to_string())?;

        let mut first_folder: Option<PathBuf> = None;

        for i in 0..archive.len() {
            cancel.check()?;
            let mut file = archive
                .by_index(i)
                .map_err(|err| format!("ERR: Failed to read file in archive: {}", err))?;
            let is_dir = file.name().ends_with('/');

            // `enclosed_name` rejects absolute paths and any ".."
            let relative = match file.enclosed_name() {
                Some(name) => name,
                None => {
                    return Err(format!(
                        "ERR: Refusing archive entry that escapes the destination: {}",
                        file.name()
                    ))
                }
            };
            let out_path = zip_parent_dir.join(&relative);

            // from the first entry in a folder: many zip tools write no folder entries
            if first_folder.is_none() {
                let mut parts = relative.components();
                if let Some(std::path::Component::Normal(top)) = parts.next() {
                    if is_dir || parts.next().is_some() {
                        first_folder = Some(zip_parent_dir.join(top));
                    }
                }
            }

            if is_dir {
                std::fs::create_dir_all(&out_path)
                    .map_err(|err| format!("ERR: Failed to create directory: {}", err))?;
            } else {
                if let Some(parent) = out_path.parent() {
                    std::fs::create_dir_all(parent)
                        .map_err(|err| format!("ERR: Failed to create parent directory: {}", err))?;
                }

                // never over an existing file: the folder is a new one
                let created = std::fs::OpenOptions::new().write(true).create_new(true).open(&out_path);
                let mut out_file = std::io::BufWriter::with_capacity(
                    crate::library::COPY_BUFFER,
                    created.map_err(|err| format!("ERR: Failed to create {}: {}", out_path.display(), err))?,
                );
                std::io::copy(&mut file, &mut out_file)
                    .and_then(|_| std::io::Write::flush(&mut out_file))
                    .map_err(|err| format!("ERR: Failed to write file: {}", err))?;
                drop(out_file);

                // unix permissions, the executable bit of the game binary among them
                #[cfg(unix)]
                if let Some(mode) = file.unix_mode() {
                    use std::os::unix::fs::PermissionsExt;
                    let _ = std::fs::set_permissions(&out_path, std::fs::Permissions::from_mode(mode));
                }
            }

            // only when the whole percentage changes: an archive holds thousands of files
            extracted_files += 1;
            let percent = extracted_files * 100 / total_files;
            if percent != last_percent {
                last_percent = percent;
                on_progress(percent as f64);
            }
        }

        first_folder.ok_or_else(|| "ERR: No folder found in the ZIP archive".to_string())
    })
    .await
}

/// Opens a folder in the system file manager: a managed one, or the log folder.
// only folders: the system opener runs a file that is a program
pub async fn open_folder(guard: Guard, log_dir: Option<PathBuf>, path: PathBuf) -> Result<()> {
    blocking(move || {
        if !log_dir.is_some_and(|d| crate::migrate::is_same_dir(&d, &path)) {
            guard.checked(&path)?;
        }
        if !path.is_dir() {
            return Err(format!("{} is not a folder", path.display()));
        }
        open::that_detached(path).map_err(|e| e.to_string())
    })
    .await
}

/// `<instance>/docs/index.html` when it is a plain file; None when the instance ships no docs.
pub fn docs_index(guard: &Guard, instance_dir: &Path) -> Result<Option<PathBuf>> {
    let dir = guard.instance_dir(instance_dir)?;
    let index = dir.join("docs").join("index.html");
    match std::fs::symlink_metadata(&index) {
        Ok(meta) if meta.is_file() => Ok(Some(guard.checked(&index)?)),
        _ => Ok(None),
    }
}

/// Opens an instance's docs page in the browser.
pub async fn open_docs(guard: Guard, instance_dir: PathBuf) -> Result<()> {
    blocking(move || match docs_index(&guard, &instance_dir)? {
        Some(index) => open::that_detached(index).map_err(|e| e.to_string()),
        None => Err(format!("{} has no docs page", instance_dir.display())),
    })
    .await
}

/// Opens a web link in the browser. Only https links.
pub fn open_url(url: &str) -> Result<()> {
    let parsed = reqwest::Url::parse(url).map_err(|e| format!("Invalid URL {url}: {e}"))?;
    if parsed.scheme() != "https" {
        return Err(format!("Refusing to open {url}").into());
    }
    open::that_detached(parsed.as_str()).map_err(|e| e.to_string().into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    #[tokio::test]
    async fn a_game_outside_the_instances_is_never_launched() {
        let (guard, _hub) = crate::guard::test_guard();
        let games = RunningGames::default();
        let elsewhere = tempfile::tempdir().unwrap();
        guard.allow_for_test(elsewhere.path());
        let refused = launch_game(&guard, &games, elsewhere.path(), |_| {}).await.unwrap_err();
        assert!(refused.to_string().contains("is not one of the Hub's instances"));
        assert!(!games.is_running(elsewhere.path()));
    }

    #[test]
    fn only_https_links_open() {
        assert!(open_url("file:///C:/Windows/notepad.exe").is_err());
        assert!(open_url("http://example.com").is_err());
        assert!(open_url("not a url").is_err());
    }

    #[tokio::test]
    async fn a_file_or_a_folder_elsewhere_is_never_opened() {
        let (guard, _hub) = crate::guard::test_guard();
        let songs = guard.paths().global_songs().unwrap();
        std::fs::create_dir_all(&songs).unwrap();
        std::fs::write(songs.join("run.exe"), "x").unwrap();
        let elsewhere = tempfile::tempdir().unwrap();
        for path in [songs.join("run.exe"), elsewhere.path().to_path_buf()] {
            assert!(open_folder(guard.clone(), None, path).await.is_err());
        }
    }

    #[test]
    fn docs_are_found_only_in_an_instance() {
        let (guard, _hub) = crate::guard::test_guard();
        let game = guard.paths().legacy_instance().unwrap();
        std::fs::create_dir_all(game.join("docs")).unwrap();
        assert_eq!(docs_index(&guard, &game).unwrap(), None);
        // a folder of that name is no page
        std::fs::create_dir_all(game.join("docs").join("index.html")).unwrap();
        assert_eq!(docs_index(&guard, &game).unwrap(), None);
        std::fs::remove_dir(game.join("docs").join("index.html")).unwrap();
        std::fs::write(game.join("docs").join("index.html"), "<html></html>").unwrap();
        assert_eq!(
            docs_index(&guard, &game).unwrap(),
            Some(game.join("docs").join("index.html"))
        );

        let elsewhere = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(elsewhere.path().join("docs")).unwrap();
        std::fs::write(elsewhere.path().join("docs").join("index.html"), "x").unwrap();
        assert!(docs_index(&guard, elsewhere.path()).is_err());
    }

    #[tokio::test]
    async fn docs_open_only_when_an_instance_ships_them() {
        let (guard, _hub) = crate::guard::test_guard();
        let game = guard.paths().legacy_instance().unwrap();
        std::fs::create_dir_all(&game).unwrap();
        let elsewhere = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(elsewhere.path().join("docs")).unwrap();
        std::fs::write(elsewhere.path().join("docs").join("index.html"), "x").unwrap();
        for dir in [game, elsewhere.path().to_path_buf()] {
            assert!(open_docs(guard.clone(), dir).await.is_err());
        }
    }

    fn zip_with(path: &Path, files: &[(&str, &str)]) {
        let mut zip = zip::ZipWriter::new(File::create(path).unwrap());
        for (entry, body) in files {
            zip.start_file(*entry, zip::write::SimpleFileOptions::default())
                .unwrap();
            zip.write_all(body.as_bytes()).unwrap();
        }
        zip.finish().unwrap();
    }

    #[tokio::test]
    async fn an_archive_is_extracted_beside_itself() {
        let tmp = tempfile::tempdir().unwrap();
        let zip = tmp.path().join("OpenTaiko.zip");
        // no folder entry of its own, as many zip tools write them
        zip_with(
            &zip,
            &[
                ("OpenTaiko.Win/OpenTaiko.exe", "game"),
                ("OpenTaiko.Win/Songs/a.tja", "x"),
            ],
        );
        let jobs = Jobs::default();
        let seen = Arc::new(Mutex::new(Vec::new()));
        let sink = seen.clone();
        let top = unzip_and_get_first_folder(&jobs, None, &zip, move |p| sink.lock().unwrap().push(p))
            .await
            .unwrap();
        assert_eq!(top, tmp.path().join("OpenTaiko.Win"));
        assert!(top.join("Songs").join("a.tja").is_file());
        assert_eq!(seen.lock().unwrap().last(), Some(&100.0));
        // never over what is there
        assert!(unzip_and_get_first_folder(&jobs, None, &zip, |_| {}).await.is_err());
    }

    #[tokio::test]
    async fn an_entry_that_escapes_is_refused() {
        let tmp = tempfile::tempdir().unwrap();
        let folder = tmp.path().join("hub").join("tmp");
        std::fs::create_dir_all(&folder).unwrap();
        let zip = folder.join("src.zip");
        zip_with(&zip, &[("../../evil.txt", "x")]);
        let refused = unzip_and_get_first_folder(&Jobs::default(), None, &zip, |_| {}).await;
        assert!(refused.unwrap_err().to_string().contains("escapes"));
        assert!(!tmp.path().join("evil.txt").exists());
    }
}
