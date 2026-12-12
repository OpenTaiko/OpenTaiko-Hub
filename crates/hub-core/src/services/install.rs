//! Installing and updating game builds.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use hub_model::builds::{experimental_options, latest_release_url, recent_releases_url, release_by_tag_url};
use hub_model::install::game_executable;
pub use hub_model::install::{InstallStage, ZipOptions};
use hub_model::paths::BuildTarget;
use hub_model::types::{GitHubAsset, GitHubRelease, HubOs};
use hub_model::validate::{valid_release, valid_release_list};
use serde_json::Value;

use crate::download::{download_file, fetch_cached, ProgressFn, ProgressPayload};
use crate::guard::Guard;
use crate::instances::{BuildChannel, BuildOption, ExperimentalBuild, Instance};
use crate::jobs::Jobs;
use crate::{Error, Result};

/// What an install reports as it goes.
#[derive(Clone, Debug, PartialEq)]
pub enum InstallEvent {
    Stage(InstallStage),
    /// Percent, or None while no percentage is known.
    Progress(Option<f64>),
}

pub type InstallEventFn = Arc<dyn Fn(InstallEvent) + Send + Sync>;

/// Why an install or a build did not finish.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum InstallError {
    /// The release has no download for this system; `system` is the target label ("Linux x64").
    #[error("This release has no build for {system}")]
    NoBuildForSystem { system: String },
    /// The game executable is missing once the files are in place.
    #[error("The installed build is incomplete: the game executable is missing")]
    Incomplete,
    /// No .NET SDK 8 or later to build with.
    #[error("Building requires the .NET SDK 8 or later")]
    MissingDotnetSdk,
    /// GitHub named no head commit for the branch.
    #[error("The latest commit of {branch} could not be read")]
    BranchHead { branch: String },
    /// The build ended with a non-zero exit code.
    #[error("The build exited with code {code}")]
    BuildExit { code: i32 },
    #[error(transparent)]
    Failed(#[from] Error),
}

impl InstallError {
    pub fn is_cancelled(&self) -> bool {
        matches!(self, InstallError::Failed(e) if e.is_cancelled())
    }
}

/// Which release build `install_release` installs.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ReleaseBuild {
    Stable,
    Prerelease { tag: String, label: String },
}

/// What a finished install leaves: the instance record's new build fields and the version
/// read from the game.
#[derive(Clone, Debug, PartialEq)]
pub struct InstalledBuild {
    pub channel: BuildChannel,
    pub experimental: Option<ExperimentalBuild>,
    /// For `Instances::record_version`.
    pub version: Option<String>,
    /// Linking the shared Songs folder failed (already logged).
    pub link_error: Option<Error>,
}

impl InstalledBuild {
    /// For `Instances::update`.
    pub fn apply(&self, instance: &mut Instance) {
        instance.channel = Some(self.channel);
        instance.experimental = self.experimental.clone();
    }
}

/// The channel an instance gets when a build is picked for it.
pub fn picked_channel(option: &BuildOption) -> BuildChannel {
    match option {
        BuildOption::Stable => BuildChannel::Stable,
        _ => BuildChannel::Experimental,
    }
}

// ---------------------------------------------------------------------------------------
// Releases
// ---------------------------------------------------------------------------------------

async fn fetch_json(cache_dir: &Path, url: &str, current: bool) -> Result<Value> {
    let bytes = fetch_cached(cache_dir, url, current).await?;
    parse_json(url, &bytes)
}

fn parse_json(url: &str, bytes: &[u8]) -> Result<Value> {
    serde_json::from_slice(bytes).map_err(|e| Error::from(format!("Unexpected answer from {url}: {e}")))
}

fn release_of(raw: &Value) -> Result<GitHubRelease> {
    valid_release(raw).map_err(|e| Error::from(e.to_string()))
}

/// The game's latest stable release. `cache_dir` is `HubPaths::cache_dir`.
pub async fn fetch_latest_release(cache_dir: &Path) -> Result<GitHubRelease> {
    release_of(&fetch_json(cache_dir, &latest_release_url(), false).await?)
}

/// One release of the game by its tag.
pub async fn fetch_release_by_tag(cache_dir: &Path, tag: &str) -> Result<GitHubRelease> {
    release_of(&fetch_json(cache_dir, &release_by_tag_url(tag), false).await?)
}

/// Experimental sources for the build picker. A failed release list is logged and only
/// leaves the prerelease out.
pub async fn fetch_experimental_options(cache_dir: &Path, latest_tag: Option<&str>) -> Vec<BuildOption> {
    let releases = fetch_json(cache_dir, &recent_releases_url(), false)
        .await
        .and_then(|raw| valid_release_list(&raw).map_err(|e| Error::from(e.to_string())));
    options_from(latest_tag, releases)
}

fn options_from(latest_tag: Option<&str>, releases: Result<Vec<GitHubRelease>>) -> Vec<BuildOption> {
    let releases = releases
        .map_err(|e| log::error!("Failed to list prereleases: {e}"))
        .ok();
    experimental_options(latest_tag, releases.as_deref())
}

/// The release's download for `target`. Releases exist for Windows and Linux x64 only.
pub fn find_asset<'a>(release: &'a GitHubRelease, target: &BuildTarget) -> Result<&'a GitHubAsset, InstallError> {
    release
        .assets
        .iter()
        .find(|asset| asset.name.ends_with(&target.asset_suffix))
        .ok_or_else(|| InstallError::NoBuildForSystem {
            system: target.label.clone(),
        })
}

// ---------------------------------------------------------------------------------------
// Steps
// ---------------------------------------------------------------------------------------

/// True when the instance holds the game executable; a missing one means an interrupted
/// install or a broken build.
pub async fn is_install_complete(instance_dir: &Path, os: HubOs) -> bool {
    tokio::fs::try_exists(instance_dir.join(game_executable(os)))
        .await
        .unwrap_or(false)
}

pub async fn verify_install(instance_dir: &Path, os: HubOs) -> Result<(), InstallError> {
    if is_install_complete(instance_dir, os).await {
        Ok(())
    } else {
        Err(InstallError::Incomplete)
    }
}

/// version.json, read by Hub versions before 0.2. Best-effort: a failure is logged.
pub async fn write_version_json(guard: &Guard, instance_dir: &Path, version: Option<String>, os: HubOs) {
    if let Err(e) = crate::writes::write_version_json(guard, instance_dir, version, os.as_str().to_string()).await {
        log::error!("Failed to write version.json: {e}");
    }
}

/// Percent of a download, None when the server announced no size.
pub fn download_percent(progress: &ProgressPayload) -> Option<f64> {
    (progress.total > 0).then(|| 100.0 * progress.progress_total as f64 / progress.total as f64)
}

/// Downloads a zip and merges its content into `dest` through a temporary folder of the
/// Hub's. Fails with `Error::Cancelled` when `job` was cancelled before the files started
/// moving (the `Install` stage). Game releases and skin packages both install through here.
pub async fn install_zip(
    guard: &Guard,
    jobs: &Jobs,
    job: &str,
    url: &str,
    dest: &Path,
    options: ZipOptions,
    on_event: &InstallEventFn,
) -> Result<()> {
    let tmp_dir = guard.checked(
        guard
            .paths()
            .require_root()?
            .join("tmp")
            .join(uuid::Uuid::new_v4().to_string()),
    )?;
    tokio::fs::create_dir_all(&tmp_dir)
        .await
        .map_err(|e| format!("Could not create {}: {e}", tmp_dir.display()))?;
    let zip_path = tmp_dir.join("package.zip");
    let installed = async {
        on_event(InstallEvent::Stage(InstallStage::Download));
        let events = on_event.clone();
        let progress: ProgressFn =
            Arc::new(move |p: ProgressPayload| events(InstallEvent::Progress(download_percent(&p))));
        download_file(guard, jobs, Some(job), url, &zip_path, None, progress).await?;
        install_downloaded(guard, jobs, job, &tmp_dir, &zip_path, dest, options, on_event).await
    }
    .await;
    // already gone after a flat archive's move
    let _ = tokio::fs::remove_dir_all(&tmp_dir).await;
    installed
}

/// The steps of `install_zip` after the download.
#[allow(clippy::too_many_arguments)]
async fn install_downloaded(
    guard: &Guard,
    jobs: &Jobs,
    job: &str,
    tmp_dir: &Path,
    zip_path: &Path,
    dest: &Path,
    options: ZipOptions,
    on_event: &InstallEventFn,
) -> Result<()> {
    on_event(InstallEvent::Stage(InstallStage::Extract));
    on_event(InstallEvent::Progress(None));
    let events = on_event.clone();
    let top = crate::game::unzip_and_get_first_folder(guard, jobs, Some(job), zip_path, move |percent| {
        events(InstallEvent::Progress(Some(percent)))
    })
    .await?;

    on_event(InstallEvent::Stage(InstallStage::Install));
    on_event(InstallEvent::Progress(None));
    tokio::fs::remove_file(zip_path)
        .await
        .map_err(|e| format!("Could not remove {}: {e}", zip_path.display()))?;
    // a flat archive's files are the extraction folder's own content
    let source: PathBuf = if options.flat { tmp_dir.to_path_buf() } else { top };
    if options.strip_songs {
        crate::migrate::strip_song_content(guard, &source.join("Songs")).await?;
    }
    crate::fsops::merge_move_dir(guard, jobs, &source, dest).await
}

/// A release zip into an instance folder, without the build's own songs, then checked.
pub async fn download_and_install_zip(
    guard: &Guard,
    jobs: &Jobs,
    job: &str,
    url: &str,
    instance_dir: &Path,
    on_event: &InstallEventFn,
) -> Result<(), InstallError> {
    install_zip(guard, jobs, job, url, instance_dir, ZipOptions::RELEASE, on_event).await?;
    verify_install(instance_dir, HubOs::current()).await
}

/// After a build is in place: links the shared Songs folder and reads the game's version.
/// A failed link is logged and returned.
pub async fn finish_install(guard: &Guard, instance_dir: &Path) -> (Option<String>, Option<Error>) {
    let version = crate::binver::read_instance_version(guard, instance_dir).await;
    let include_local = crate::instances::keeps_local_songs(version.as_deref());
    let link_error = crate::instances::link_global_songs(guard, instance_dir, include_local)
        .await
        .err();
    if let Some(e) = &link_error {
        log::error!("Failed to link the global Songs folder: {e}");
    }
    (version, link_error)
}

// ---------------------------------------------------------------------------------------
// Flows
// ---------------------------------------------------------------------------------------

/// Installs `release` into the instance folder, writes version.json, links the shared
/// Songs folder and reads the version. The caller then applies the result to the
/// instance record.
pub async fn install_release(
    guard: &Guard,
    jobs: &Jobs,
    job: &str,
    instance_dir: &Path,
    release: &GitHubRelease,
    build: ReleaseBuild,
    on_event: &InstallEventFn,
) -> Result<InstalledBuild, InstallError> {
    let url = find_asset(release, &BuildTarget::current())?
        .browser_download_url
        .clone();
    on_event(InstallEvent::Progress(Some(0.0)));
    download_and_install_zip(guard, jobs, job, &url, instance_dir, on_event).await?;
    let (recorded, channel, experimental) = match build {
        ReleaseBuild::Stable => (release.tag_name.clone(), BuildChannel::Stable, None),
        ReleaseBuild::Prerelease { tag, label } => (
            tag.clone(),
            BuildChannel::Experimental,
            Some(ExperimentalBuild::Prerelease { tag, label }),
        ),
    };
    write_version_json(guard, instance_dir, Some(recorded), HubOs::current()).await;
    let (version, link_error) = finish_install(guard, instance_dir).await;
    Ok(InstalledBuild {
        channel,
        experimental,
        version,
        link_error,
    })
}

/// The latest stable release (fetched beforehand, see `fetch_latest_release`).
pub async fn install_stable(
    guard: &Guard,
    jobs: &Jobs,
    job: &str,
    instance_dir: &Path,
    latest: &GitHubRelease,
    on_event: &InstallEventFn,
) -> Result<InstalledBuild, InstallError> {
    install_release(guard, jobs, job, instance_dir, latest, ReleaseBuild::Stable, on_event).await
}

/// A prerelease by its tag, looked up first.
pub async fn install_prerelease(
    guard: &Guard,
    jobs: &Jobs,
    job: &str,
    instance_dir: &Path,
    tag: &str,
    label: &str,
    on_event: &InstallEventFn,
) -> Result<InstalledBuild, InstallError> {
    let release = fetch_release_by_tag(&guard.paths().cache_dir, tag).await?;
    let build = ReleaseBuild::Prerelease {
        tag: tag.to_string(),
        label: label.to_string(),
    };
    install_release(guard, jobs, job, instance_dir, &release, build, on_event).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use std::sync::Mutex;

    fn release(json: Value) -> GitHubRelease {
        release_of(&json).unwrap()
    }

    #[test]
    fn finds_the_download_for_the_system() {
        let latest = release(serde_json::json!({
            "tag_name": "0.6.0.83",
            "assets": [
                { "name": "OpenTaiko.Win.x64.zip", "browser_download_url": "https://github.com/0AuBSQ/OpenTaiko/releases/download/0.6.0.83/OpenTaiko.Win.x64.zip" },
                { "name": "OpenTaiko.Linux.x64.zip", "browser_download_url": "https://github.com/0AuBSQ/OpenTaiko/releases/download/0.6.0.83/OpenTaiko.Linux.x64.zip" }
            ]
        }));
        let linux = BuildTarget::new(HubOs::Linux, hub_model::paths::HubArch::X64);
        assert_eq!(find_asset(&latest, &linux).unwrap().name, "OpenTaiko.Linux.x64.zip");
        let mac = BuildTarget::new(HubOs::Mac, hub_model::paths::HubArch::Arm64);
        assert_eq!(
            find_asset(&latest, &mac).unwrap_err(),
            InstallError::NoBuildForSystem {
                system: "Mac arm64".into()
            }
        );
    }

    #[test]
    fn an_answer_that_is_not_a_release_is_an_error() {
        assert!(release_of(&serde_json::json!({ "message": "API rate limit exceeded" })).is_err());
        let error = parse_json("https://api.github.com/x", b"<html>").unwrap_err();
        assert!(error
            .to_string()
            .starts_with("Unexpected answer from https://api.github.com/x"));
    }

    #[test]
    fn a_failed_release_list_still_offers_the_branch_builds() {
        let options = options_from(
            Some("0.6.0.83"),
            Err(Error::Http {
                status: 403,
                message: "HTTP error status: 403".into(),
            }),
        );
        assert!(matches!(options.as_slice(), [BuildOption::Indev { .. }]));
        let listed = vec![release(
            serde_json::json!({ "tag_name": "0.7.0.1-rc", "prerelease": true, "assets": [] }),
        )];
        let options = options_from(Some("0.7.0.0"), Ok(listed));
        assert_eq!(
            options,
            vec![BuildOption::Prerelease {
                tag: "0.7.0.1-rc".into(),
                label: "0.7.0.1-rc".into()
            }]
        );
        assert!(options_from(None, Ok(vec![])).is_empty());
    }

    #[test]
    fn the_percentage_needs_an_announced_size() {
        let payload = |done, total| ProgressPayload {
            progress: 0,
            progress_total: done,
            total,
            transfer_speed: 0,
        };
        assert_eq!(download_percent(&payload(50, 200)), Some(25.0));
        assert_eq!(download_percent(&payload(50, 0)), None);
    }

    #[test]
    fn a_picked_build_sets_the_channel() {
        assert_eq!(picked_channel(&BuildOption::Stable), BuildChannel::Stable);
        assert_eq!(
            picked_channel(&BuildOption::Prerelease {
                tag: "t".into(),
                label: "t".into()
            }),
            BuildChannel::Experimental
        );
    }

    #[test]
    fn the_result_is_applied_to_the_instance_record() {
        let mut instance: Instance = serde_json::from_value(serde_json::json!({
            "id": "a", "path": "/games/a", "channel": "experimental",
            "experimental": { "kind": "prerelease", "tag": "t", "label": "t" }
        }))
        .unwrap();
        let installed = InstalledBuild {
            channel: BuildChannel::Stable,
            experimental: None,
            version: None,
            link_error: None,
        };
        installed.apply(&mut instance);
        assert_eq!(
            (instance.channel, instance.experimental),
            (Some(BuildChannel::Stable), None)
        );
    }

    fn zip_with(path: &Path, files: &[(&str, &str)]) {
        let mut zip = zip::ZipWriter::new(std::fs::File::create(path).unwrap());
        for (entry, body) in files {
            zip.start_file(*entry, zip::write::SimpleFileOptions::default())
                .unwrap();
            zip.write_all(body.as_bytes()).unwrap();
        }
        zip.finish().unwrap();
    }

    fn recorder() -> (InstallEventFn, Arc<Mutex<Vec<InstallEvent>>>) {
        let seen = Arc::new(Mutex::new(Vec::new()));
        let sink = seen.clone();
        (Arc::new(move |event| sink.lock().unwrap().push(event)), seen)
    }

    /// An instance folder the guard accepts, and a Hub temporary folder holding `zip`.
    fn setup(files: &[(&str, &str)]) -> (Guard, tempfile::TempDir, PathBuf, PathBuf, PathBuf) {
        let (guard, hub) = crate::guard::test_guard();
        let instance = hub
            .path()
            .join("hub")
            .join("OpenTaiko-0f8fad5b-d9cb-469f-a165-70867728950e");
        std::fs::create_dir_all(&instance).unwrap();
        guard.register_for_test(&instance);
        let tmp_dir = guard.paths().tmp_dir().unwrap().join(uuid::Uuid::new_v4().to_string());
        std::fs::create_dir_all(&tmp_dir).unwrap();
        let zip = tmp_dir.join("package.zip");
        zip_with(&zip, files);
        crate::download::remember_downloaded_for_test(&zip);
        (guard, hub, instance, tmp_dir, zip)
    }

    #[test]
    fn a_release_is_installed_without_its_songs() {
        let exe = game_executable(HubOs::current());
        let (guard, _hub, instance, tmp_dir, zip) = setup(&[
            (&format!("OpenTaiko.Win.x64/{exe}"), "game"),
            ("OpenTaiko.Win.x64/Songs/01 Pop/Song/song.tja", "chart"),
            ("OpenTaiko.Win.x64/Songs/X1 Favorite/box.def", "box"),
        ]);
        std::fs::write(instance.join("Config.ini"), "kept").unwrap();
        let jobs = Jobs::default();
        let (events, seen) = recorder();
        let runtime = tokio::runtime::Builder::new_current_thread().build().unwrap();
        runtime
            .block_on(install_downloaded(
                &guard,
                &jobs,
                "home",
                &tmp_dir,
                &zip,
                &instance,
                ZipOptions::RELEASE,
                &events,
            ))
            .unwrap();
        assert_eq!(std::fs::read_to_string(instance.join(exe)).unwrap(), "game");
        assert_eq!(std::fs::read_to_string(instance.join("Config.ini")).unwrap(), "kept");
        assert!(!instance.join("Songs").join("01 Pop").exists());
        assert!(instance.join("Songs").join("X1 Favorite").join("box.def").is_file());
        assert!(!zip.exists());
        assert!(runtime.block_on(is_install_complete(&instance, HubOs::current())));
        let seen = seen.lock().unwrap();
        let stages: Vec<_> = seen
            .iter()
            .filter(|e| matches!(e, InstallEvent::Stage(_)))
            .cloned()
            .collect();
        assert_eq!(
            stages,
            [
                InstallEvent::Stage(InstallStage::Extract),
                InstallEvent::Stage(InstallStage::Install)
            ]
        );
        assert!(seen.contains(&InstallEvent::Progress(Some(100.0))));
    }

    #[test]
    fn a_flat_package_is_installed_from_its_root() {
        let (guard, _hub, instance, tmp_dir, zip) = setup(&[("System/Skin/a.png", "png"), ("SkinConfig.ini", "ini")]);
        let skin = instance.join("System").join("Mine");
        std::fs::create_dir_all(&skin).unwrap();
        let jobs = Jobs::default();
        let (events, _) = recorder();
        let runtime = tokio::runtime::Builder::new_current_thread().build().unwrap();
        runtime
            .block_on(install_downloaded(
                &guard,
                &jobs,
                "skin",
                &tmp_dir,
                &zip,
                &skin,
                ZipOptions::SKIN,
                &events,
            ))
            .unwrap();
        assert!(skin.join("System").join("Skin").join("a.png").is_file());
        assert!(skin.join("SkinConfig.ini").is_file());
        assert!(!skin.join("package.zip").exists());
    }

    #[test]
    fn an_install_into_an_unmanaged_folder_is_refused() {
        let (guard, _hub, _instance, tmp_dir, zip) = setup(&[("OpenTaiko/a.txt", "x")]);
        let elsewhere = tempfile::tempdir().unwrap();
        let jobs = Jobs::default();
        let (events, _) = recorder();
        let runtime = tokio::runtime::Builder::new_current_thread().build().unwrap();
        let refused = runtime.block_on(install_downloaded(
            &guard,
            &jobs,
            "home",
            &tmp_dir,
            &zip,
            elsewhere.path(),
            ZipOptions::RELEASE,
            &events,
        ));
        assert!(refused.is_err());
        assert!(!elsewhere.path().join("a.txt").exists());
    }

    #[test]
    fn a_cancelled_extraction_moves_nothing() {
        let (guard, _hub, instance, tmp_dir, zip) = setup(&[("OpenTaiko/a.txt", "x")]);
        let jobs = Jobs::default();
        let prompt = crate::jobs::ClosePrompt {
            title: String::new(),
            message: String::new(),
            close: String::new(),
            keep: String::new(),
        };
        jobs.begin("home", prompt);
        jobs.cancel("home");
        let (events, _) = recorder();
        let runtime = tokio::runtime::Builder::new_current_thread().build().unwrap();
        let error = runtime
            .block_on(install_downloaded(
                &guard,
                &jobs,
                "home",
                &tmp_dir,
                &zip,
                &instance,
                ZipOptions::RELEASE,
                &events,
            ))
            .unwrap_err();
        assert!(error.is_cancelled());
        assert!(InstallError::from(error).is_cancelled());
        assert!(!instance.join("a.txt").exists());
    }

    #[test]
    fn an_install_without_the_game_is_incomplete() {
        let dir = tempfile::tempdir().unwrap();
        let runtime = tokio::runtime::Builder::new_current_thread().build().unwrap();
        assert_eq!(
            runtime.block_on(verify_install(dir.path(), HubOs::Win)),
            Err(InstallError::Incomplete)
        );
        std::fs::write(dir.path().join("OpenTaiko.exe"), "x").unwrap();
        assert_eq!(runtime.block_on(verify_install(dir.path(), HubOs::Win)), Ok(()));
        assert!(!runtime.block_on(is_install_complete(dir.path(), HubOs::Linux)));
    }
}
