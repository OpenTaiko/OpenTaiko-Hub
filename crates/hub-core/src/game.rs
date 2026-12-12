// Launching the game, archives of a downloaded build, and opening folders and links.

use std::fs::File;
use std::io::{BufReader, Read};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex, MutexGuard};

use serde::Serialize;
use zip::ZipArchive;

use crate::guard::Guard;
use crate::jobs::Jobs;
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
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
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

    /// True while a game the Hub started from `dir` runs. A game started some other way
    /// is not known. The game keeps its save database open and writes it back when it
    /// exits, which undid any change made meanwhile.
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
        tokio::task::spawn_blocking(move || guard.instance_dir(dir))
            .await
            .map_err(|e| format!("Task failed: {e}"))??
    };
    let path = instance.join(GAME_BINARY);
    let full_path = if cfg!(windows) {
        path.with_extension("exe")
    } else {
        path
    };
    let dir = full_path
        .parent()
        .ok_or("Failed to extract directory from path")?
        .to_path_buf();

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
    command.current_dir(&dir).stderr(Stdio::piped());
    #[cfg(target_os = "linux")]
    {
        let mut changes = crate::procs::game_env(&crate::procs::utf8_env(), &dir.to_string_lossy());
        // a library path that is not valid UTF-8 is extended as it is
        if let Some(raw) = crate::procs::non_utf8_var("LD_LIBRARY_PATH") {
            changes.retain(|(key, _)| key != "LD_LIBRARY_PATH");
            let rest = crate::procs::without_appimage_entries(&raw);
            let mut path = dir.as_os_str().to_os_string();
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
        // Read in a thread of its own: the game is over when it exits, which is not when
        // its error output closes. A program it started (a file manager it opened a folder
        // in) keeps that open.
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

/// Extracts an archive `download::download_file` placed in a temporary folder of the Hub,
/// next to itself, and returns the archive's top folder. Entries that would land outside
/// the folder are refused. `on_progress` gets the whole percentage as it changes.
pub async fn unzip_and_get_first_folder(
    guard: &Guard,
    jobs: &Jobs,
    job: Option<&str>,
    zip_path: &Path,
    on_progress: impl Fn(f64) + Send + 'static,
) -> Result<PathBuf> {
    // the archive is extracted next to itself, so only one the Hub downloaded into a
    // temporary folder of its own (see archive_to_extract)
    let zip_path = crate::download::archive_to_extract(guard, zip_path).map_err(|e| format!("ERR: {}", e))?;
    let cancel = jobs.token(job);

    let extracted: std::result::Result<PathBuf, String> = tokio::task::spawn_blocking(move || {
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

            // Refuse entries that escape the extraction folder. `enclosed_name` rejects
            // absolute paths and any "..", which a crafted or corrupted archive could
            // otherwise use to write anywhere the user can write.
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

            // The archive's top folder, taken from the first entry that sits in a folder.
            // Many zip tools write no entries for folders themselves.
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

                // Buffered, and never over an existing file: the folder is a fresh one, and
                // nothing in it is to be replaced.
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

        let first_folder = first_folder.ok_or_else(|| "ERR: No folder found in the ZIP archive".to_string())?;
        // the one folder that may then be moved into a build folder (fsops.rs)
        crate::download::remember_extracted(&first_folder);
        Ok(first_folder)
    })
    .await
    .map_err(|err| format!("ERR: Task failed: {}", err))?;
    Ok(extracted?)
}

/// Opens a folder in the system file manager. Only folders: handing a file to the system
/// opener runs it when it is a program. The log folder may be opened too.
pub fn open_folder(guard: &Guard, log_dir: Option<&Path>, path: &Path) -> Result<()> {
    let is_log_dir = log_dir.is_some_and(|d| crate::migrate::is_same_dir(d, path));
    if !is_log_dir {
        guard.checked(path)?;
    }
    if !path.is_dir() {
        return Err(format!("{} is not a folder", path.display()).into());
    }
    open::that_detached(path).map_err(|e| e.to_string().into())
}

/// [`open_folder`] on the blocking pool.
pub async fn open_folder_async(guard: Guard, log_dir: Option<PathBuf>, path: PathBuf) -> Result<()> {
    tokio::task::spawn_blocking(move || open_folder(&guard, log_dir.as_deref(), &path))
        .await
        .map_err(|e| format!("Task failed: {e}"))?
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

/// Opens an instance's docs page found by [`docs_index`] in the browser.
pub fn open_docs(guard: &Guard, index: &Path) -> Result<()> {
    let instance = index
        .parent()
        .filter(|docs| docs.file_name().is_some_and(|name| name == "docs"))
        .and_then(Path::parent);
    let found = match instance {
        Some(instance) if index.file_name().is_some_and(|name| name == "index.html") => docs_index(guard, instance)?,
        _ => None,
    };
    let Some(index) = found else {
        return Err(format!("{} is not a docs page", index.display()).into());
    };
    open::that_detached(&index).map_err(|e| e.to_string().into())
}

/// [`open_docs`] on the blocking pool.
pub async fn open_docs_async(guard: Guard, index: PathBuf) -> Result<()> {
    tokio::task::spawn_blocking(move || open_docs(&guard, &index))
        .await
        .map_err(|e| format!("Task failed: {e}"))?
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

    #[test]
    fn a_game_outside_the_instances_is_never_launched() {
        let (guard, _hub) = crate::guard::test_guard();
        let games = RunningGames::default();
        let elsewhere = tempfile::tempdir().unwrap();
        guard.allow_for_test(elsewhere.path());
        let runtime = tokio::runtime::Builder::new_current_thread().build().unwrap();
        let refused = runtime.block_on(launch_game(&guard, &games, elsewhere.path(), |_| {}));
        assert!(refused
            .unwrap_err()
            .to_string()
            .contains("is not one of the Hub's instances"));
        assert!(!games.is_running(elsewhere.path()));
    }

    #[test]
    fn only_https_links_open() {
        assert!(open_url("file:///C:/Windows/notepad.exe").is_err());
        assert!(open_url("http://example.com").is_err());
        assert!(open_url("not a url").is_err());
    }

    #[test]
    fn a_file_is_never_opened_as_a_folder() {
        let (guard, _hub) = crate::guard::test_guard();
        let songs = guard.paths().global_songs().unwrap();
        std::fs::create_dir_all(&songs).unwrap();
        std::fs::write(songs.join("run.exe"), "x").unwrap();
        assert!(open_folder(&guard, None, &songs.join("run.exe")).is_err());
        let elsewhere = tempfile::tempdir().unwrap();
        assert!(open_folder(&guard, None, elsewhere.path()).is_err());
    }

    #[tokio::test]
    async fn the_async_openers_keep_the_checks() {
        let (guard, _hub) = crate::guard::test_guard();
        let songs = guard.paths().global_songs().unwrap();
        std::fs::create_dir_all(&songs).unwrap();
        std::fs::write(songs.join("run.exe"), "x").unwrap();
        assert!(open_folder_async(guard.clone(), None, songs.join("run.exe"))
            .await
            .is_err());
        let elsewhere = tempfile::tempdir().unwrap();
        assert!(open_folder_async(guard.clone(), None, elsewhere.path().to_path_buf())
            .await
            .is_err());
        std::fs::create_dir_all(elsewhere.path().join("docs")).unwrap();
        std::fs::write(elsewhere.path().join("docs").join("index.html"), "x").unwrap();
        let index = elsewhere.path().join("docs").join("index.html");
        assert!(open_docs_async(guard, index).await.is_err());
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

    #[test]
    fn only_an_instance_docs_page_opens() {
        let (guard, _hub) = crate::guard::test_guard();
        let game = guard.paths().legacy_instance().unwrap();
        std::fs::create_dir_all(game.join("docs")).unwrap();
        std::fs::write(game.join("run.html"), "x").unwrap();
        std::fs::write(game.join("docs").join("other.html"), "x").unwrap();
        // the checks fail before anything opens
        assert!(open_docs(&guard, &game.join("run.html")).is_err());
        assert!(open_docs(&guard, &game.join("docs").join("other.html")).is_err());
        assert!(open_docs(&guard, &game.join("docs").join("index.html")).is_err());
        let elsewhere = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(elsewhere.path().join("docs")).unwrap();
        std::fs::write(elsewhere.path().join("docs").join("index.html"), "x").unwrap();
        assert!(open_docs(&guard, &elsewhere.path().join("docs").join("index.html")).is_err());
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

    #[test]
    fn a_downloaded_archive_is_extracted_beside_itself() {
        let (guard, _hub) = crate::guard::test_guard();
        let jobs = Jobs::default();
        let folder = guard
            .paths()
            .tmp_dir()
            .unwrap()
            .join("0f8fad5b-d9cb-469f-a165-70867728950e");
        std::fs::create_dir_all(&folder).unwrap();
        let zip = folder.join("OpenTaiko.zip");
        // no folder entry of its own, as many zip tools write them
        zip_with(
            &zip,
            &[
                ("OpenTaiko.Win/OpenTaiko.exe", "game"),
                ("OpenTaiko.Win/Songs/a.tja", "x"),
            ],
        );
        crate::download::remember_downloaded_for_test(&zip);
        let runtime = tokio::runtime::Builder::new_current_thread().build().unwrap();
        let seen = Arc::new(Mutex::new(Vec::new()));
        let sink = seen.clone();
        let top = runtime
            .block_on(unzip_and_get_first_folder(&guard, &jobs, None, &zip, move |p| {
                sink.lock().unwrap().push(p)
            }))
            .unwrap();
        assert_eq!(top, folder.join("OpenTaiko.Win"));
        assert!(top.join("Songs").join("a.tja").is_file());
        assert_eq!(seen.lock().unwrap().last(), Some(&100.0));
        // once only
        assert!(runtime
            .block_on(unzip_and_get_first_folder(&guard, &jobs, None, &zip, |_| {}))
            .is_err());
    }

    #[test]
    fn an_entry_that_escapes_is_refused() {
        let (guard, _hub) = crate::guard::test_guard();
        let jobs = Jobs::default();
        let folder = guard.paths().tmp_dir().unwrap().join("1a2b3c4d");
        std::fs::create_dir_all(&folder).unwrap();
        let zip = folder.join("src.zip");
        zip_with(&zip, &[("../../evil.txt", "x")]);
        crate::download::remember_downloaded_for_test(&zip);
        let runtime = tokio::runtime::Builder::new_current_thread().build().unwrap();
        let refused = runtime.block_on(unzip_and_get_first_folder(&guard, &jobs, None, &zip, |_| {}));
        assert!(refused.unwrap_err().to_string().contains("escapes"));
        assert!(!folder.parent().unwrap().parent().unwrap().join("evil.txt").exists());
    }
}
