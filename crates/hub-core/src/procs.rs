// the dotnet build of the experimental branch, and the environment of child processes
use std::collections::HashMap;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::sync::Arc;
use std::time::{Duration, Instant};

use hub_model::indev::{PUBLISH_DIR, SOURCE_DIR};

use crate::jobs::Jobs;
use crate::library::blocking;
use crate::Result;

/// Where a build sends its output lines, in batches.
pub type OutputFn = Arc<dyn Fn(Vec<String>) + Send + Sync>;

// a desktop session's PATH usually lacks the .NET SDK
#[cfg(unix)]
fn augmented_tool_path(base_path: &str, home: Option<&str>) -> String {
    let mut dirs: Vec<String> = base_path
        .split(':')
        .filter(|s| !s.is_empty())
        .map(|s| s.to_string())
        .collect();

    for candidate in tool_dirs(home) {
        if !dirs.iter().any(|dir| dir == &candidate) {
            dirs.push(candidate);
        }
    }
    dirs.join(":")
}

/// The value of `key` when it is not valid UTF-8, which `utf8_env` leaves out.
#[cfg(unix)]
pub(crate) fn non_utf8_var(key: &str) -> Option<std::ffi::OsString> {
    std::env::var_os(key).filter(|value| value.to_str().is_none())
}

/// `list` without the entries inside the mounted AppImage.
#[cfg(unix)]
pub(crate) fn without_appimage_entries(list: &std::ffi::OsStr) -> std::ffi::OsString {
    use std::os::unix::ffi::{OsStrExt, OsStringExt};
    let appdir = std::env::var_os("APPDIR").filter(|dir| !dir.is_empty() && std::env::var_os("APPIMAGE").is_some());
    std::ffi::OsString::from_vec(strip_entries(
        list.as_bytes(),
        appdir.as_ref().map(|dir| dir.as_bytes()),
    ))
}

/// The entries of a `:`-separated list not starting with `prefix`, empty ones dropped.
#[cfg(unix)]
fn strip_entries(list: &[u8], prefix: Option<&[u8]>) -> Vec<u8> {
    let kept: Vec<&[u8]> = list
        .split(|&b| b == b':')
        .filter(|entry| !entry.is_empty() && prefix.is_none_or(|prefix| !entry.starts_with(prefix)))
        .collect();
    kept.join(&b':')
}

/// `list` with `dirs` added after it, kept as raw bytes.
#[cfg(unix)]
fn extend_raw_path(mut list: std::ffi::OsString, dirs: &[String]) -> std::ffi::OsString {
    for dir in dirs {
        list.push(":");
        list.push(dir);
    }
    list
}

/// Where the .NET SDK is installed, beyond what a desktop session's PATH holds.
#[cfg(unix)]
fn tool_dirs(home: Option<&str>) -> Vec<String> {
    let mut candidates = vec![
        "/usr/local/bin".to_string(),
        "/usr/share/dotnet".to_string(),
        "/usr/lib/dotnet".to_string(),
        "/opt/dotnet".to_string(),
        "/snap/bin".to_string(),
        // macOS: the official installer, and Homebrew on Apple Silicon
        "/usr/local/share/dotnet".to_string(),
        "/opt/homebrew/bin".to_string(),
    ];
    if let Some(home) = home {
        candidates.push(format!("{}/.dotnet", home));
    }
    candidates
}

/// A change to a child process's environment: `None` removes the variable.
pub(crate) type EnvChange = (String, Option<String>);

/// Hub environment without non-UTF-8 variables (env::vars panics on them).
// those still reach the child unchanged
#[cfg_attr(not(unix), allow(dead_code))]
pub(crate) fn utf8_env() -> HashMap<String, String> {
    utf8_only(std::env::vars_os())
}

fn utf8_only(vars: impl Iterator<Item = (std::ffi::OsString, std::ffi::OsString)>) -> HashMap<String, String> {
    vars.filter_map(|(key, value)| Some((key.into_string().ok()?, value.into_string().ok()?)))
        .collect()
}

/// Undoes what an AppImage sets up for the Hub itself: a child process must not load the
/// image's libraries. Path lists keep their entries outside the image.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub(crate) fn appimage_cleanup(env: &HashMap<String, String>) -> Vec<EnvChange> {
    let mut changes = Vec::new();
    let Some(appdir) = env
        .get("APPDIR")
        .filter(|dir| !dir.is_empty() && env.contains_key("APPIMAGE"))
    else {
        return changes;
    };
    for (key, value) in env {
        if matches!(key.as_str(), "APPDIR" | "APPIMAGE" | "ARGV0" | "OWD" | "GDK_BACKEND") {
            changes.push((key.clone(), None));
        } else if value.contains(appdir.as_str()) {
            let kept: Vec<&str> = value
                .split(':')
                .filter(|part| !part.is_empty() && !part.starts_with(appdir.as_str()))
                .collect();
            changes.push((key.clone(), (!kept.is_empty()).then(|| kept.join(":"))));
        }
    }
    changes.sort();
    changes
}

/// The environment the game gets on Linux, as from its official launcher
/// (special/linux_installer_standalone.bash): the libraries beside the game, ANGLE on Vulkan.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub(crate) fn game_env(env: &HashMap<String, String>, game_dir: &str) -> Vec<EnvChange> {
    let mut changes = appimage_cleanup(env);
    let inherited_ld = match changes.iter().find(|(key, _)| key == "LD_LIBRARY_PATH") {
        Some((_, value)) => value.clone(),
        None => env.get("LD_LIBRARY_PATH").cloned(),
    };
    changes.retain(|(key, _)| key != "LD_LIBRARY_PATH");
    let ld = match inherited_ld.filter(|v| !v.is_empty()) {
        Some(rest) => format!("{game_dir}:{rest}"),
        None => game_dir.to_string(),
    };
    changes.push(("SDL_VIDEODRIVER".into(), None));
    changes.push(("StoreValue".into(), None));
    changes.push(("LD_LIBRARY_PATH".into(), Some(ld)));
    changes.push(("ANGLE_DEFAULT_PLATFORM".into(), Some("vulkan".into())));
    changes
}

#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub(crate) fn apply_env(cmd: &mut Command, changes: Vec<EnvChange>) {
    for (key, value) in changes {
        match value {
            Some(value) => cmd.env(key, value),
            None => cmd.env_remove(key),
        };
    }
}

/// How often collected output lines are sent to the app.
const OUTPUT_INTERVAL: Duration = Duration::from_millis(100);
/// A batch is sent early once it holds this many lines.
const OUTPUT_BATCH_MAX: usize = 500;
/// How long the last output of a finished build is waited for.
const OUTPUT_GRACE: Duration = Duration::from_secs(5);

/// Stops a process and everything it started.
fn kill_tree(child: &mut std::process::Child) {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        let _ = Command::new("taskkill")
            .args(["/PID", &child.id().to_string(), "/T", "/F"])
            .creation_flags(CREATE_NO_WINDOW)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }
    #[cfg(unix)]
    {
        // the child leads its own process group (see run_dotnet)
        if let Ok(group) = libc::pid_t::try_from(child.id()) {
            // SAFETY: a system call taking two integers; nothing is borrowed
            unsafe {
                libc::killpg(group, libc::SIGKILL);
            }
        }
    }
    let _ = child.kill();
    let _ = child.wait();
}

/// Collects lines from `rx` and hands them to `send` in batches: every `interval`, or as
/// soon as `max` lines are waiting. Returns once every sender is gone and the last lines
/// were sent, so a quiet stretch still delivers what arrived before it.
fn batch_lines(rx: Receiver<String>, interval: Duration, max: usize, mut send: impl FnMut(Vec<String>)) {
    let mut batch: Vec<String> = Vec::new();
    let mut last_sent = Instant::now();
    loop {
        let wait = interval.saturating_sub(last_sent.elapsed());
        let closed = match rx.recv_timeout(wait) {
            Ok(line) => {
                batch.push(line);
                false
            }
            Err(RecvTimeoutError::Timeout) => false,
            Err(RecvTimeoutError::Disconnected) => true,
        };
        if !batch.is_empty() && (closed || batch.len() >= max || last_sent.elapsed() >= interval) {
            send(std::mem::take(&mut batch));
            last_sent = Instant::now();
        } else if last_sent.elapsed() >= interval {
            last_sent = Instant::now();
        }
        if closed {
            return;
        }
    }
}

/// The game's publish command, run in the source folder.
// short output paths: the default publish folder pushes skins past the windows path limit
// no node reuse or compiler server: they hold the output pipes open
fn publish_args(build_dir: &Path, rid: &str) -> Vec<String> {
    vec![
        "publish".into(),
        "OpenTaiko/OpenTaiko.csproj".into(),
        "--configuration".into(),
        "Release".into(),
        "--self-contained".into(),
        "-p:PublishSingleFile=true".into(),
        "--runtime".into(),
        rid.into(),
        "--output".into(),
        build_dir.join(PUBLISH_DIR).to_string_lossy().into_owned(),
        format!(
            "-p:OutDir={}{}",
            build_dir.join("b").display(),
            std::path::MAIN_SEPARATOR
        ),
        "-nodeReuse:false".into(),
        "-p:UseSharedCompilation=false".into(),
    ]
}

/// Files MSBuild, NuGet and the SDK look for in every folder above the project.
const INHERITED_BUILD_FILES: [&str; 7] = [
    "directory.build.props",
    "directory.build.targets",
    "directory.build.rsp",
    "directory.packages.props",
    "directory.solution.props",
    "nuget.config",
    "global.json",
];

/// The first of INHERITED_BUILD_FILES in the folder holding `build_dir`, where another
/// program can leave one.
fn inherited_build_file(build_dir: &Path) -> Option<PathBuf> {
    std::fs::read_dir(build_dir.parent()?)
        .ok()?
        .flatten()
        .map(|entry| entry.path())
        .find(|path| {
            path.file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| INHERITED_BUILD_FILES.contains(&n.to_ascii_lowercase().as_str()))
        })
}

/// Lists the installed .NET SDKs, one per line, as `dotnet --list-sdks` prints them.
/// Returns dotnet's exit code.
pub async fn list_dotnet_sdks(jobs: &Jobs, job: Option<&str>, on_output: OutputFn) -> Result<i32> {
    let cancel = jobs.token(job);
    let _running = jobs.in_flight();
    run_dotnet(vec!["--list-sdks".into()], None, cancel, on_output).await
}

/// Builds the game for `rid` from the source in `s` of `build_dir`; the published game lands
/// in `p` beside it. Returns dotnet's exit code.
pub async fn publish_game(
    jobs: &Jobs,
    job: Option<&str>,
    build_dir: &Path,
    rid: &str,
    on_output: OutputFn,
) -> Result<i32> {
    let cancel = jobs.token(job);
    if let Some(found) = inherited_build_file(build_dir) {
        return Err(format!("Refusing to build: {} would be read by the build", found.display()).into());
    }
    // closing the window waits until a cancelled build is gone
    let _running = jobs.in_flight();
    let src = build_dir.join(SOURCE_DIR);
    run_dotnet(publish_args(build_dir, rid), Some(src), cancel, on_output).await
}

/// Runs `dotnet` and streams its output.
async fn run_dotnet(
    args: Vec<String>,
    cwd: Option<PathBuf>,
    cancel: crate::jobs::CancelToken,
    on_output: OutputFn,
) -> Result<i32> {
    blocking(move || {
        let mut cmd = Command::new("dotnet");
        cmd.args(&args)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        if let Some(dir) = &cwd {
            cmd.current_dir(dir);
        }
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            cmd.creation_flags(CREATE_NO_WINDOW);
        }
        #[cfg(unix)]
        {
            // A group of its own, so cancelling stops the compilers it starts too
            use std::os::unix::process::CommandExt;
            cmd.process_group(0);
            let env = utf8_env();
            let cleanup = appimage_cleanup(&env);
            // PATH as the AppImage cleanup leaves it, before adding the dotnet locations
            let base = match cleanup.iter().find(|(key, _)| key == "PATH") {
                Some((_, value)) => value.clone().unwrap_or_default(),
                None => env.get("PATH").cloned().unwrap_or_default(),
            };
            apply_env(&mut cmd, cleanup);
            let home = env.get("HOME").map(String::as_str);
            match non_utf8_var("PATH") {
                // extended as it is
                Some(raw) => cmd.env(
                    "PATH",
                    extend_raw_path(without_appimage_entries(&raw), &tool_dirs(home)),
                ),
                None => cmd.env("PATH", augmented_tool_path(&base, home)),
            };
        }

        let mut child = cmd.spawn().map_err(|e| format!("Failed to start dotnet: {e}"))?;

        // batched: each message redraws, and MSBuild prints thousands of lines
        let (tx, rx) = mpsc::channel::<String>();
        let readers: Vec<_> = [
            child
                .stdout
                .take()
                .map(|s| Box::new(s) as Box<dyn std::io::Read + Send>),
            child
                .stderr
                .take()
                .map(|s| Box::new(s) as Box<dyn std::io::Read + Send>),
        ]
        .into_iter()
        .flatten()
        .map(|stream| {
            let tx = tx.clone();
            std::thread::spawn(move || {
                for line in BufReader::new(stream).lines().map_while(Result::ok) {
                    if tx.send(line).is_err() {
                        break;
                    }
                }
            })
        })
        .collect();
        drop(tx);
        let batcher =
            std::thread::spawn(move || batch_lines(rx, OUTPUT_INTERVAL, OUTPUT_BATCH_MAX, |lines| on_output(lines)));

        // Polled rather than waited on, so a cancelled build can be stopped
        let status = loop {
            if let Some(status) = child
                .try_wait()
                .map_err(|e| format!("Failed to wait for dotnet: {e}"))?
            {
                break status;
            }
            if cancel.is_cancelled() {
                // stop the whole process tree
                kill_tree(&mut child);
                // the readers are not waited for: another process can hold a pipe open
                return Err(crate::jobs::CANCELLED.to_string());
            }
            std::thread::sleep(Duration::from_millis(200));
        };
        // last output lines, bounded wait
        let until = Instant::now() + OUTPUT_GRACE;
        while readers.iter().any(|r| !r.is_finished()) && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(50));
        }
        if readers.iter().all(|r| r.is_finished()) {
            let _ = batcher.join();
        }
        Ok(status.code().unwrap_or(-1))
    })
    .await
}

#[cfg(test)]
mod env_tests {
    use super::*;

    #[cfg(unix)]
    #[test]
    fn a_raw_path_list_loses_the_appimage_entries() {
        let list = b"/tmp/.mount_Hub/usr/lib:/home/ren\xe9/lib::/usr/lib";
        assert_eq!(
            strip_entries(list, Some(b"/tmp/.mount_Hub")),
            b"/home/ren\xe9/lib:/usr/lib".to_vec()
        );
        assert_eq!(
            strip_entries(list, None),
            b"/tmp/.mount_Hub/usr/lib:/home/ren\xe9/lib:/usr/lib".to_vec()
        );
        assert!(strip_entries(b"/tmp/.mount_Hub/usr/lib", Some(b"/tmp/.mount_Hub")).is_empty());
    }

    #[cfg(unix)]
    #[test]
    fn a_path_that_is_not_utf8_keeps_its_entries() {
        use std::os::unix::ffi::{OsStrExt, OsStringExt};
        let raw = std::ffi::OsString::from_vec(b"/home/ren\xe9/bin:/usr/bin".to_vec());
        let path = extend_raw_path(raw, &tool_dirs(Some("/home/user")));
        let bytes = path.as_bytes();
        assert!(bytes.starts_with(b"/home/ren\xe9/bin:/usr/bin:"));
        assert!(bytes.ends_with(b":/home/user/.dotnet"));
    }

    #[test]
    fn a_variable_that_is_not_utf8_is_left_out_instead_of_panicking() {
        use std::ffi::OsString;
        #[cfg(unix)]
        let invalid = {
            use std::os::unix::ffi::OsStringExt;
            OsString::from_vec(vec![b'/', 0xE9, b't', b'e'])
        };
        #[cfg(windows)]
        let invalid = {
            use std::os::windows::ffi::OsStringExt;
            OsString::from_wide(&[0x2F, 0xD800, 0x74])
        };
        let vars = vec![
            (OsString::from("PATH"), OsString::from("/usr/bin")),
            (OsString::from("OLD_LOCALE_DIR"), invalid),
        ];
        let env = utf8_only(vars.into_iter());
        assert_eq!(env.len(), 1);
        assert_eq!(env.get("PATH").map(String::as_str), Some("/usr/bin"));
    }

    fn env(pairs: &[(&str, &str)]) -> HashMap<String, String> {
        pairs.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect()
    }

    fn value<'a>(changes: &'a [EnvChange], key: &str) -> Option<&'a Option<String>> {
        changes.iter().find(|(k, _)| k == key).map(|(_, v)| v)
    }

    #[test]
    fn outside_an_appimage_nothing_is_cleaned() {
        assert!(appimage_cleanup(&env(&[("PATH", "/usr/bin"), ("GDK_BACKEND", "wayland")])).is_empty());
    }

    #[test]
    fn an_appimage_keeps_only_paths_outside_the_image() {
        let changes = appimage_cleanup(&env(&[
            ("APPIMAGE", "/home/u/Hub.AppImage"),
            ("APPDIR", "/tmp/.mount_Hub"),
            ("XDG_DATA_DIRS", "/tmp/.mount_Hub/usr/share:/usr/share"),
            ("GSETTINGS_SCHEMA_DIR", "/tmp/.mount_Hub/usr/share/glib-2.0/schemas"),
            ("GDK_BACKEND", "x11"),
            ("HOME", "/home/u"),
        ]));
        assert_eq!(value(&changes, "XDG_DATA_DIRS"), Some(&Some("/usr/share".into())));
        assert_eq!(value(&changes, "GSETTINGS_SCHEMA_DIR"), Some(&None));
        assert_eq!(value(&changes, "GDK_BACKEND"), Some(&None));
        assert_eq!(value(&changes, "APPDIR"), Some(&None));
        assert_eq!(value(&changes, "HOME"), None);
    }

    #[test]
    fn the_game_gets_the_official_launcher_environment() {
        let changes = game_env(
            &env(&[("SDL_VIDEODRIVER", "x11"), ("LD_LIBRARY_PATH", "/opt/lib")]),
            "/games/optk",
        );
        assert_eq!(
            value(&changes, "LD_LIBRARY_PATH"),
            Some(&Some("/games/optk:/opt/lib".into()))
        );
        assert_eq!(value(&changes, "SDL_VIDEODRIVER"), Some(&None));
        assert_eq!(value(&changes, "ANGLE_DEFAULT_PLATFORM"), Some(&Some("vulkan".into())));
    }

    #[test]
    fn the_game_does_not_inherit_the_appimage_libraries() {
        let changes = game_env(
            &env(&[
                ("APPIMAGE", "/home/u/Hub.AppImage"),
                ("APPDIR", "/tmp/.mount_Hub"),
                ("LD_LIBRARY_PATH", "/tmp/.mount_Hub/usr/lib"),
            ]),
            "/games/optk",
        );
        assert_eq!(value(&changes, "LD_LIBRARY_PATH"), Some(&Some("/games/optk".into())));
        assert_eq!(changes.iter().filter(|(k, _)| k == "LD_LIBRARY_PATH").count(), 1);
    }
}

#[cfg(test)]
mod batch_tests {
    use super::batch_lines;
    use std::sync::mpsc;
    use std::time::Duration;

    #[test]
    fn lines_arrive_in_order_in_few_batches() {
        let (tx, rx) = mpsc::channel();
        for i in 0..1000 {
            tx.send(i.to_string()).unwrap();
        }
        drop(tx);
        let mut batches: Vec<Vec<String>> = Vec::new();
        batch_lines(rx, Duration::from_secs(60), 300, |b| batches.push(b));
        // Capped at 300 per batch, and the remainder is sent when the senders close
        assert_eq!(
            batches.iter().map(Vec::len).collect::<Vec<_>>(),
            vec![300, 300, 300, 100]
        );
        let all: Vec<String> = batches.concat();
        assert_eq!(all, (0..1000).map(|i| i.to_string()).collect::<Vec<_>>());
    }

    #[test]
    fn a_line_before_a_quiet_stretch_is_sent_without_waiting_for_more() {
        let (tx, rx) = mpsc::channel();
        let handle = std::thread::spawn(move || {
            let mut batches = Vec::new();
            batch_lines(rx, Duration::from_millis(20), 500, |b| batches.push(b));
            batches
        });
        tx.send("first".to_string()).unwrap();
        // Fifty intervals: a busy test machine can be slow to run the batching thread
        std::thread::sleep(Duration::from_millis(1000));
        tx.send("second".to_string()).unwrap();
        drop(tx);
        let batches = handle.join().unwrap();
        assert_eq!(batches, vec![vec!["first".to_string()], vec!["second".to_string()]]);
    }
}

#[cfg(test)]
mod arg_tests {
    use super::{inherited_build_file, publish_args};
    use std::path::Path;

    #[test]
    fn the_publish_writes_only_into_its_build_folder() {
        let build = Path::new("/hub/tmp/1a2b3c4d");
        let args = publish_args(build, "linux-x64");
        assert_eq!(&args[..2], ["publish", "OpenTaiko/OpenTaiko.csproj"]);
        assert!(args.windows(2).any(|w| w[0] == "--runtime" && w[1] == "linux-x64"));
        assert!(args
            .windows(2)
            .any(|w| w[0] == "--output" && Path::new(&w[1]) == build.join("p")));
        assert!(args
            .iter()
            .any(|a| a.starts_with("-p:OutDir=") && a.contains("1a2b3c4d")));
        assert!(args.contains(&"-nodeReuse:false".to_string()));
        assert!(args.contains(&"-p:UseSharedCompilation=false".to_string()));
    }

    #[test]
    fn a_build_file_left_beside_the_build_folder_stops_the_build() {
        let tmp = tempfile::tempdir().unwrap();
        let build = tmp.path().join("tmp").join("1a2b3c4d");
        std::fs::create_dir_all(&build).unwrap();
        // above the Hub's temporary folder, or from the game's own source
        std::fs::write(tmp.path().join("global.json"), "{}").unwrap();
        std::fs::write(build.join("NuGet.Config"), "").unwrap();
        assert_eq!(inherited_build_file(&build), None);

        let planted = tmp.path().join("tmp").join("Directory.Build.Targets");
        std::fs::write(&planted, "<Project/>").unwrap();
        assert_eq!(inherited_build_file(&build), Some(planted));
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[test]
    fn appends_dotnet_locations_without_dropping_existing() {
        let result = augmented_tool_path("/usr/bin:/bin", Some("/home/user"));
        // Existing entries stay first and in order
        assert!(result.starts_with("/usr/bin:/bin"));
        // Common dotnet locations get appended
        assert!(result.split(':').any(|d| d == "/usr/share/dotnet"));
        assert!(result.split(':').any(|d| d == "/snap/bin"));
        assert!(result.split(':').any(|d| d == "/home/user/.dotnet"));
    }

    #[test]
    fn does_not_duplicate_already_present_dirs() {
        let result = augmented_tool_path("/usr/local/bin:/usr/bin", None);
        assert_eq!(result.split(':').filter(|d| *d == "/usr/local/bin").count(), 1);
        // Without HOME, no ~/.dotnet entry is added
        assert!(!result.split(':').any(|d| d.ends_with("/.dotnet")));
    }
}
