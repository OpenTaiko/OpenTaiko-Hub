//! Experimental builds compiled from source.

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use hub_model::builds::{branch_url, indev_version, parse_branch_head, INDEV_BRANCH, INDEV_LABEL};
pub use hub_model::indev::BuildStage;
use hub_model::indev::{game_source_zip_url, has_dotnet_sdk, PUBLISH_DIR, SOURCE_DIR, SOURCE_ZIP_NAME};
use hub_model::paths::BuildTarget;
use hub_model::types::HubOs;

use super::install::{finish_install, verify_install, write_version_json, InstallError, InstalledBuild};
use crate::download::{download_file, fetch_cached, ProgressFn, ProgressPayload};
use crate::guard::Guard;
use crate::instances::{BuildChannel, ExperimentalBuild};
use crate::jobs::Jobs;
use crate::procs::OutputFn;
use crate::{Error, Result};

/// Compiler output kept for the log when a build fails.
pub const BUILD_LOG_LINES: usize = 200;

/// Where to get the SDK the game builds with.
pub const DOTNET_DOWNLOAD_URL: &str = "https://dotnet.microsoft.com/download/dotnet/8.0";

/// What a build reports as it goes.
#[derive(Clone, Debug, PartialEq)]
pub enum BuildEvent {
    Stage(BuildStage),
    /// Percent, or None while no percentage is known.
    Progress(Option<f64>),
    /// Source archive bytes received so far, and the rate per second (codeload sends no size).
    Transfer {
        bytes: u64,
        per_second: u64,
    },
    /// Compiler output, a batch of lines at a time.
    Output(Vec<String>),
}

pub type BuildEventFn = Arc<dyn Fn(BuildEvent) + Send + Sync>;

/// A failed build and the stage it failed in.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
#[error("{error}")]
pub struct BuildError {
    pub stage: BuildStage,
    pub error: InstallError,
}

impl BuildError {
    pub fn is_cancelled(&self) -> bool {
        self.error.is_cancelled()
    }
}

/// Head commit of a game branch, asked of GitHub now (never an old copy): a build of an
/// old commit would be recorded as the current one.
pub async fn fetch_branch_head_sha(cache_dir: &Path, branch: &str) -> Result<Option<String>> {
    let url = branch_url(branch);
    let bytes = fetch_cached(cache_dir, &url, true).await?;
    let raw: serde_json::Value =
        serde_json::from_slice(&bytes).map_err(|e| Error::from(format!("Unexpected answer from {url}: {e}")))?;
    Ok(parse_branch_head(&raw))
}

/// The last BUILD_LOG_LINES lines of compiler output.
#[derive(Default)]
struct OutputTail(VecDeque<String>);

impl OutputTail {
    fn push(&mut self, lines: &[String]) {
        self.0.extend(lines.iter().cloned());
        let excess = self.0.len().saturating_sub(BUILD_LOG_LINES);
        self.0.drain(..excess);
    }
}

/// Builds `branch` at its head commit and installs the result into the instance folder.
/// Returns the commit built. From the `Install` stage on the files are moving into the
/// instance, and cancelling no longer stops it.
pub async fn build_and_install(
    guard: &Guard,
    jobs: &Jobs,
    job: &str,
    instance_dir: &Path,
    branch: &str,
    on_event: &BuildEventFn,
) -> Result<String, BuildError> {
    let mut stage = BuildStage::CheckSdk;
    let mut build_dir: Option<PathBuf> = None;
    let closed = Arc::new(AtomicBool::new(false));
    let tail = Arc::new(Mutex::new(OutputTail::default()));
    let output: OutputFn = {
        let (closed, tail, events) = (closed.clone(), tail.clone(), on_event.clone());
        Arc::new(move |lines: Vec<String>| {
            if closed.load(Ordering::SeqCst) {
                return;
            }
            tail.lock().unwrap_or_else(|e| e.into_inner()).push(&lines);
            events(BuildEvent::Output(lines));
        })
    };

    let built = build_steps(
        guard,
        jobs,
        job,
        instance_dir,
        branch,
        on_event,
        output,
        &mut stage,
        &mut build_dir,
    )
    .await;

    // lines a cancelled build still sends are dropped
    closed.store(true, Ordering::SeqCst);
    if let Some(dir) = build_dir {
        let _ = tokio::fs::remove_dir_all(&dir).await;
    }
    built.map_err(|error| {
        let tail = tail.lock().unwrap_or_else(|e| e.into_inner());
        if !tail.0.is_empty() && !error.is_cancelled() {
            let lines: Vec<&str> = tail.0.iter().map(String::as_str).collect();
            log::error!(
                "Experimental build failed ({error}). Last {} lines of build output:\n{}",
                lines.len(),
                lines.join("\n")
            );
        }
        BuildError { stage, error }
    })
}

#[allow(clippy::too_many_arguments)]
async fn build_steps(
    guard: &Guard,
    jobs: &Jobs,
    job: &str,
    instance_dir: &Path,
    branch: &str,
    on_event: &BuildEventFn,
    output: OutputFn,
    stage: &mut BuildStage,
    build_dir: &mut Option<PathBuf>,
) -> Result<String, InstallError> {
    let mut enter = |next: BuildStage| {
        *stage = next;
        on_event(BuildEvent::Stage(next));
    };

    // 1. the game targets net8.0
    enter(BuildStage::CheckSdk);
    on_event(BuildEvent::Progress(None));
    let sdk_lines = Arc::new(Mutex::new(Vec::<String>::new()));
    let sink = sdk_lines.clone();
    let sdk_output: OutputFn =
        Arc::new(move |lines: Vec<String>| sink.lock().unwrap_or_else(|e| e.into_inner()).extend(lines));
    let exit_code = crate::procs::list_dotnet_sdks(jobs, Some(job), sdk_output).await;
    let lines = sdk_lines.lock().unwrap_or_else(|e| e.into_inner()).clone();
    if !sdk_found(exit_code, &lines)? {
        return Err(InstallError::MissingDotnetSdk);
    }

    // 2. the head commit, so the source and the update check agree
    enter(BuildStage::Fetch);
    let sha = fetch_branch_head_sha(&guard.paths().cache_dir, branch)
        .await?
        .ok_or_else(|| InstallError::BranchHead {
            branch: branch.to_string(),
        })?;

    // 3. the source archive of that commit
    enter(BuildStage::Download);
    on_event(BuildEvent::Progress(None));
    on_event(BuildEvent::Transfer {
        bytes: 0,
        per_second: 0,
    });
    let dir = guard.new_build_dir()?;
    *build_dir = Some(dir.clone());
    tokio::fs::create_dir_all(&dir)
        .await
        .map_err(|e| Error::from(format!("Could not create {}: {e}", dir.display())))?;
    let src_zip = dir.join(SOURCE_ZIP_NAME);
    let events = on_event.clone();
    let progress: ProgressFn = Arc::new(move |p: ProgressPayload| {
        // progress_total restarts with a retried transfer
        events(BuildEvent::Transfer {
            bytes: p.progress_total,
            per_second: p.transfer_speed,
        });
        events(BuildEvent::Progress(super::install::download_percent(&p)));
    });
    download_file(
        guard,
        jobs,
        Some(job),
        &game_source_zip_url(&sha),
        &src_zip,
        Some(3),
        progress,
    )
    .await?;

    // 4. extract into a one-letter folder: the Windows path limit counts every character
    enter(BuildStage::Extract);
    on_event(BuildEvent::Progress(Some(0.0)));
    let events = on_event.clone();
    let extracted = crate::game::unzip_and_get_first_folder(guard, jobs, Some(job), &src_zip, move |percent| {
        events(BuildEvent::Progress(Some(percent)))
    })
    .await?;
    tokio::fs::remove_file(&src_zip)
        .await
        .map_err(|e| Error::from(format!("Could not remove {}: {e}", src_zip.display())))?;
    let src_folder = dir.join(SOURCE_DIR);
    crate::fsops::merge_move_dir(guard, jobs, &extracted, &src_folder).await?;

    // 5. build; the game lands in PUBLISH_DIR beside the source
    enter(BuildStage::Build);
    on_event(BuildEvent::Progress(None));
    let rid = BuildTarget::current().rid;
    let code = crate::procs::publish_game(guard, jobs, Some(job), &src_folder, &rid, output).await?;
    if code != 0 {
        return Err(InstallError::BuildExit { code });
    }

    // 6. install
    enter(BuildStage::Install);
    install_published(guard, jobs, &dir, instance_dir, HubOs::current()).await?;
    Ok(sha)
}

/// Whether `dotnet --list-sdks` found an SDK to build with. A failure to run dotnet reads
/// as none; a cancelled listing stays cancelled.
fn sdk_found(exit_code: Result<i32>, lines: &[String]) -> Result<bool, InstallError> {
    let code = match exit_code {
        Ok(code) => code,
        Err(e) if e.is_cancelled() => return Err(e.into()),
        Err(e) => {
            log::warn!("Could not list the .NET SDKs: {e}");
            -1
        }
    };
    Ok(code == 0 && has_dotnet_sdk(lines))
}

/// Moves a build's publish output (without its songs) into the instance, checks it, and
/// adds the branch's docs when it ships them.
async fn install_published(
    guard: &Guard,
    jobs: &Jobs,
    build_dir: &Path,
    instance_dir: &Path,
    os: HubOs,
) -> Result<(), InstallError> {
    let publish_dir = build_dir.join(PUBLISH_DIR);
    // a local publish carries the repository's whole Songs tree
    crate::migrate::strip_song_content(guard, &publish_dir.join("Songs")).await?;
    crate::fsops::merge_move_dir(guard, jobs, &publish_dir, instance_dir).await?;
    verify_install(instance_dir, os).await?;
    let docs = build_dir.join(SOURCE_DIR).join("OpenTaiko").join("docs");
    if tokio::fs::try_exists(&docs).await.unwrap_or(false) {
        crate::fsops::merge_move_dir(guard, jobs, &docs, &instance_dir.join("docs")).await?;
    }
    Ok(())
}

/// Builds and installs an InDev branch (`INDEV_BRANCH` and `INDEV_LABEL` when not given),
/// then writes version.json, links the shared Songs folder and reads the version. The
/// caller applies the result to the instance record.
pub async fn install_indev(
    guard: &Guard,
    jobs: &Jobs,
    job: &str,
    instance_dir: &Path,
    branch: Option<&str>,
    label: Option<&str>,
    on_event: &BuildEventFn,
) -> Result<InstalledBuild, BuildError> {
    let branch = branch.unwrap_or(INDEV_BRANCH);
    let label = label.unwrap_or(INDEV_LABEL);
    let sha = build_and_install(guard, jobs, job, instance_dir, branch, on_event).await?;
    let os = HubOs::current();
    write_version_json(guard, instance_dir, indev_version(branch), os).await;
    let (version, link_error) = finish_install(guard, instance_dir).await;
    if let Some(version) = &version {
        write_version_json(guard, instance_dir, Some(version.clone()), os).await;
    }
    Ok(InstalledBuild {
        channel: BuildChannel::Experimental,
        experimental: Some(ExperimentalBuild::Indev {
            branch: branch.to_string(),
            label: label.to_string(),
            sha: Some(sha),
            built_at: Some(crate::instances::now_iso()),
        }),
        version,
        link_error,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_sdk_check_reads_dotnets_answer() {
        let lines = |l: &[&str]| l.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(sdk_found(Ok(0), &lines(&["8.0.100 [C:\\dotnet\\sdk]"])), Ok(true));
        assert_eq!(sdk_found(Ok(0), &lines(&["7.0.400 [x]"])), Ok(false));
        assert_eq!(sdk_found(Ok(1), &lines(&["8.0.100 [x]"])), Ok(false));
        // dotnet not installed
        assert_eq!(
            sdk_found(Err(Error::from("Failed to start dotnet: not found")), &[]),
            Ok(false)
        );
        assert!(sdk_found(Err(Error::Cancelled), &[]).unwrap_err().is_cancelled());
    }

    #[test]
    fn only_the_last_lines_are_kept() {
        let mut tail = OutputTail::default();
        tail.push(&(0..150).map(|n| n.to_string()).collect::<Vec<_>>());
        tail.push(&(150..260).map(|n| n.to_string()).collect::<Vec<_>>());
        assert_eq!(tail.0.len(), BUILD_LOG_LINES);
        assert_eq!(tail.0.front().map(String::as_str), Some("60"));
        assert_eq!(tail.0.back().map(String::as_str), Some("259"));
    }

    /// An instance folder the guard accepts and a build folder in the Hub's tmp folder.
    fn setup() -> (Guard, tempfile::TempDir, PathBuf, PathBuf) {
        let (guard, hub) = crate::guard::test_guard();
        let instance = hub
            .path()
            .join("hub")
            .join("OpenTaiko-0f8fad5b-d9cb-469f-a165-70867728950e");
        std::fs::create_dir_all(&instance).unwrap();
        guard.register_for_test(&instance);
        let build = guard.paths().tmp_dir().unwrap().join("1a2b3c4d");
        std::fs::create_dir_all(build.join(PUBLISH_DIR)).unwrap();
        (guard, hub, instance, build)
    }

    fn write(path: &Path, text: &str) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }

    #[test]
    fn a_published_build_is_installed_with_its_docs_and_without_its_songs() {
        let (guard, _hub, instance, build) = setup();
        let publish = build.join(PUBLISH_DIR);
        write(&publish.join("OpenTaiko.exe"), "game");
        write(
            &publish.join("Songs").join("01 Pop").join("Song").join("song.tja"),
            "chart",
        );
        write(
            &build.join(SOURCE_DIR).join("OpenTaiko").join("docs").join("index.md"),
            "docs",
        );
        let runtime = tokio::runtime::Builder::new_current_thread().build().unwrap();
        runtime
            .block_on(install_published(
                &guard,
                &Jobs::default(),
                &build,
                &instance,
                HubOs::Win,
            ))
            .unwrap();
        assert_eq!(std::fs::read_to_string(instance.join("OpenTaiko.exe")).unwrap(), "game");
        assert!(!instance.join("Songs").join("01 Pop").exists());
        assert_eq!(
            std::fs::read_to_string(instance.join("docs").join("index.md")).unwrap(),
            "docs"
        );
    }

    #[test]
    fn a_build_without_the_game_is_incomplete() {
        let (guard, _hub, instance, build) = setup();
        write(&build.join(PUBLISH_DIR).join("OpenTaiko.dll"), "lib");
        let runtime = tokio::runtime::Builder::new_current_thread().build().unwrap();
        let error = runtime
            .block_on(install_published(
                &guard,
                &Jobs::default(),
                &build,
                &instance,
                HubOs::Win,
            ))
            .unwrap_err();
        assert_eq!(error, InstallError::Incomplete);
    }

    #[test]
    fn a_failure_names_its_stage() {
        let error = BuildError {
            stage: BuildStage::Build,
            error: InstallError::BuildExit { code: 1 },
        };
        assert_eq!(error.to_string(), "The build exited with code 1");
        assert!(!error.is_cancelled());
        assert!(BuildError {
            stage: BuildStage::Download,
            error: Error::Cancelled.into()
        }
        .is_cancelled());
    }
}
