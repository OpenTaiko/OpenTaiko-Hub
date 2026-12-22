//! Home overview: install, update and launch.

use std::{collections::VecDeque, time::Duration};

use gpui_kit::{
    App, AsyncApp, Context, Div, FontWeight, InteractiveElement as _, IntoElement, ParentElement as _, Render,
    ScrollHandle, SharedString, StatefulInteractiveElement as _, Styled as _, Subscription, Task, TestSupportExt as _,
    WeakEntity, Window,
    assets::IconName,
    component::{Disableable as _, Icon, button::Button, h_flex, skeleton::Skeleton, v_flex},
    div, img,
    prelude::FluentBuilder as _,
    px,
};
use hub_core::{
    BuildChannel, BuildOption, Error, ExperimentalBuild, GameExit, Instance,
    services::{
        indev::{self, BUILD_LOG_LINES, BuildError, BuildEvent, BuildStage, DOTNET_DOWNLOAD_URL},
        install::{self, InstallError, InstallEvent, InstallStage, InstalledBuild, ReleaseBuild},
    },
};
use hub_model::{
    builds::INDEV_BRANCH,
    format::format_bytes,
    types::{GitHubRelease, HubOs},
    versions::game_update_needs_skins,
};

use crate::{
    activity::{ActivityArea, ActivityState, Job, start_job},
    browser::open_url,
    components::{
        ButtonKind, Confirm, Toast, ToastAction, cancel_button, card, confirm, divider, icon_button, open_build_picker,
        progress_bar, show_toast, spinner,
    },
    errors, fonts,
    i18n::{t, t_args},
    instances::{InstanceStore, warn_unlinked},
    runtime::{self, ProgressSender, run_with_reports},
    state::backend,
    theme::{HubThemeExt as _, RED_500, rgb},
};

/// Time the launch button stays busy while the game shows its window.
const LAUNCH_SETTLE: Duration = Duration::from_secs(3);

/// A game that ran this long played a session (seconds).
const SESSION_SECS: u64 = 5;

/// The install running now, Hub-wide.
struct Running {
    instance: Instance,
    job: Job,
    /// false once the files move into the instance
    cancellable: bool,
    cancelling: bool,
    /// percent; None draws an indeterminate bar
    progress: Option<f32>,
    stage: Option<BuildStage>,
    /// bytes received, and per second
    transfer: (u64, u64),
}

pub struct Overview {
    os: HubOs,
    // latest stable release
    latest: Option<GitHubRelease>,
    latest_loading: bool,
    latest_failed: bool,
    // selected instance
    version_loading: bool,
    version_loaded_for: Option<String>,
    indev_latest_sha: Option<String>,
    indev_failed: bool,
    // install or build
    running: Option<Running>,
    build_log: VecDeque<String>,
    /// keeps the build output on screen after a failure
    build_failed: bool,
    log_scroll: ScrollHandle,
    pending_started_for: Option<String>,
    launching: bool,
    exits: ProgressSender<GameExit>,
    latest_task: Option<Task<()>>,
    state_task: Option<Task<()>>,
    indev_task: Option<Task<()>>,
    install_task: Option<Task<()>>,
    prompt_task: Option<Task<()>>,
    pending_task: Option<Task<()>>,
    launch_task: Option<Task<()>>,
    settle_task: Option<Task<()>>,
    _exit_drain: Task<()>,
    _subscriptions: [Subscription; 2],
}

/// Branch, label and commit of a branch-built instance.
fn indev_of(instance: &Instance) -> Option<(&str, &str, Option<&str>)> {
    if instance.channel != Some(BuildChannel::Experimental) {
        return None;
    }
    match &instance.experimental {
        Some(ExperimentalBuild::Indev { branch, label, sha, .. }) => Some((branch, label, sha.as_deref())),
        _ => None,
    }
}

fn is_prerelease(instance: &Instance) -> bool {
    instance.channel == Some(BuildChannel::Experimental)
        && matches!(instance.experimental, Some(ExperimentalBuild::Prerelease { .. }))
}

fn experimental_label(instance: &Instance) -> Option<&str> {
    match &instance.experimental {
        Some(ExperimentalBuild::Indev { label, .. } | ExperimentalBuild::Prerelease { label, .. }) => Some(label),
        None => None,
    }
}

fn short_sha(sha: &str) -> String {
    sha.chars().take(7).collect()
}

fn stage_key(stage: BuildStage) -> &'static str {
    match stage {
        BuildStage::CheckSdk => "home.experimental.stage.check_sdk",
        BuildStage::Fetch => "home.experimental.stage.fetch",
        BuildStage::Download => "home.experimental.stage.download",
        BuildStage::Extract => "home.experimental.stage.extract",
        BuildStage::Build => "home.experimental.stage.build",
        BuildStage::Install => "home.experimental.stage.install",
    }
}

/// Text and raw details of an install failure.
fn install_error_text(error: &InstallError) -> (String, String) {
    let text = match error {
        InstallError::Failed(error) => return (errors::describe(error), error.to_string()),
        InstallError::NoBuildForSystem { system } => {
            t_args("errors.no_build_for_system", &[("system", system.into())]).to_string()
        }
        InstallError::Incomplete => t("home.error.incomplete_build").to_string(),
        InstallError::MissingDotnetSdk => t("home.experimental.requires_dotnet").to_string(),
        InstallError::BranchHead { .. } => t("home.error.branch_head").to_string(),
        InstallError::BuildExit { code } => t_args("home.error.build_exit", &[("code", (*code).into())]).to_string(),
    };
    (text.clone(), text)
}

/// The toast for a game that ended badly; None for a normal quit.
pub fn game_exit_toast(exit: &GameExit) -> Option<Toast> {
    let played = exit.ran_for_secs >= SESSION_SECS;
    // a signal death without a code ends many games on Linux, once a session happened
    if exit.code == Some(0) || (played && exit.code.is_none()) {
        return None;
    }
    let reason = match (exit.signal, exit.code) {
        (Some(signal), _) => t_args("home.error.game_signal", &[("signal", signal.into())]),
        (None, Some(code)) => t_args("home.error.game_code", &[("code", code.into())]),
        (None, None) => t_args("home.error.game_code", &[("code", "?".into())]),
    };
    let message = if played {
        let mins = ((exit.ran_for_secs as f64 / 60.).round() as u64).max(1);
        t_args(
            "home.error.game_crashed",
            &[
                ("mins", mins.into()),
                ("reason", reason.to_string().into()),
                ("detail", "".into()),
            ],
        )
    } else {
        t_args(
            "home.error.game_exited",
            &[("reason", reason.to_string().into()), ("detail", "".into())],
        )
    };
    let details = if exit.stderr.is_empty() {
        reason.to_string()
    } else {
        exit.stderr.clone()
    };
    Some(
        Toast::error(message.trim_end().to_string())
            .details(details)
            .action(ToastAction::open_log_folder()),
    )
}

/// Reads the latest release again.
async fn fetch_latest(this: &WeakEntity<Overview>, cx: &mut AsyncApp) -> Option<GitHubRelease> {
    let cache = this
        .update(cx, |this, cx| {
            this.latest_failed = false;
            this.latest_loading = true;
            cx.notify();
            backend(cx).paths.cache_dir.clone()
        })
        .ok()?;
    let result = runtime::run(async move { install::fetch_latest_release(&cache).await }).await;
    this.update(cx, |this, cx| this.latest_fetched(result, cx))
        .ok()
        .flatten()
}

/// The latest release, read first when unknown.
async fn ensure_latest(this: &WeakEntity<Overview>, cx: &mut AsyncApp) -> Option<GitHubRelease> {
    if let Some(latest) = this.read_with(cx, |this, _| this.latest.clone()).ok()? {
        return Some(latest);
    }
    fetch_latest(this, cx).await
}

/// A failure of a release install, told as a failed download.
fn download_error(error: InstallError) -> BuildError {
    BuildError {
        stage: BuildStage::Download,
        error,
    }
}

/// Records an install in the instance list and reads its version.
async fn record_install(cx: &mut AsyncApp, instance: &Instance, installed: &InstalledBuild) -> Result<(), Error> {
    let store = cx.update(|cx| InstanceStore::global(cx));
    let applied = installed.clone();
    let update = store.update(cx, |store, cx| {
        store.update(&instance.id, move |inst| applied.apply(inst), cx)
    });
    update.await?;
    if let Some(error) = &installed.link_error {
        cx.update(|cx| warn_unlinked(&instance.name, error, cx));
    }
    let read = store.update(cx, |store, cx| store.refresh_version(&instance.id, cx));
    read.await;
    Ok(())
}

impl Overview {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let store = InstanceStore::global(cx);
        let subscriptions = [
            cx.observe_in(&store, window, |this, _, _, cx| this.instance_changed(cx)),
            cx.observe_global_in::<ActivityState>(window, |this, _, cx| this.start_pending_if_due(cx)),
        ];
        let (exits, exit_rx) = runtime::progress_channel::<GameExit>();
        let exit_drain = runtime::drain_progress(cx, exit_rx, |_, exit, cx| {
            if let Some(toast) = game_exit_toast(&exit) {
                show_toast(cx, toast);
            }
        });
        let mut this = Self {
            os: HubOs::current(),
            latest: None,
            latest_loading: true,
            latest_failed: false,
            version_loading: false,
            version_loaded_for: None,
            indev_latest_sha: None,
            indev_failed: false,
            running: None,
            build_log: VecDeque::new(),
            build_failed: false,
            log_scroll: ScrollHandle::new(),
            pending_started_for: None,
            launching: false,
            exits,
            latest_task: None,
            state_task: None,
            indev_task: None,
            install_task: None,
            prompt_task: None,
            pending_task: None,
            launch_task: None,
            settle_task: None,
            _exit_drain: exit_drain,
            _subscriptions: subscriptions,
        };
        // no network in tests
        if !cfg!(test) {
            this.try_fetch_latest(cx);
        }
        this.instance_changed(cx);
        this
    }

    /// Tag of the latest stable release, once read.
    pub fn latest_version(&self) -> Option<&str> {
        self.latest.as_ref().map(|r| r.tag_name.as_str())
    }

    /// Shows a fetched latest release; a failure is reported.
    fn latest_fetched(
        &mut self,
        result: Result<GitHubRelease, Error>,
        cx: &mut Context<Self>,
    ) -> Option<GitHubRelease> {
        match result {
            Ok(release) => self.latest = Some(release),
            Err(error) => {
                self.latest_failed = true;
                show_toast(cx, errors::error_toast("home.error.fetch_release", &error));
            }
        }
        self.latest_loading = false;
        cx.notify();
        self.latest.clone()
    }

    /// Sets the latest release as if fetched; tests only.
    #[cfg(test)]
    pub fn set_latest(&mut self, release: Option<GitHubRelease>, cx: &mut Context<Self>) {
        self.latest_failed = release.is_none();
        self.latest = release;
        self.latest_loading = false;
        cx.notify();
    }

    /// Shows an install in `instance` as if it ran; tests only.
    #[cfg(test)]
    pub(crate) fn set_running(
        &mut self,
        instance: Instance,
        progress: Option<f32>,
        log: Vec<String>,
        cx: &mut Context<Self>,
    ) {
        self.begin_install(&instance, cx).expect("nothing else runs");
        self.on_build_event(BuildEvent::Output(log), cx);
        self.on_build_event(BuildEvent::Progress(progress.map(f64::from)), cx);
    }

    /// Asks again for the newest release or branch commit, whichever the instance follows.
    fn check_updates(&mut self, cx: &mut Context<Self>) {
        match InstanceStore::active_instance(cx).as_ref().and_then(indev_of) {
            Some(_) => self.check_indev_update(cx),
            None => self.try_fetch_latest(cx),
        }
    }

    fn try_fetch_latest(&mut self, cx: &mut Context<Self>) {
        self.latest_task = Some(cx.spawn(async move |this, cx| {
            fetch_latest(&this, cx).await;
        }));
    }

    fn instance_changed(&mut self, cx: &mut Context<Self>) {
        if let Some(instance) = InstanceStore::active_instance(cx)
            && self.version_loaded_for.as_deref() != Some(instance.id.as_str())
        {
            self.version_loaded_for = Some(instance.id.clone());
            self.load_instance_state(cx);
        }
        self.start_pending_if_due(cx);
        cx.notify();
    }

    /// Rereads the selected instance's version and, for a branch build, the branch head.
    pub fn load_instance_state(&mut self, cx: &mut Context<Self>) {
        let Some(instance) = InstanceStore::active_instance(cx) else {
            return;
        };
        // a finished build's output belongs to the instance it ran in
        if self.running.is_none() {
            self.reset_build_output();
        }
        self.version_loading = true;
        self.indev_latest_sha = None;
        self.indev_failed = false;
        let read = InstanceStore::global(cx).update(cx, |store, cx| store.refresh_version(&instance.id, cx));
        self.state_task = Some(cx.spawn(async move |this, cx| {
            read.await;
            this.update(cx, |this, cx| {
                this.version_loading = false;
                if InstanceStore::active_instance(cx).as_ref().and_then(indev_of).is_some() {
                    this.check_indev_update(cx);
                }
                cx.notify();
            })
            .ok();
        }));
        cx.notify();
    }

    /// Reads the head commit of the selected instance's branch.
    pub fn check_indev_update(&mut self, cx: &mut Context<Self>) {
        let Some(instance) = InstanceStore::active_instance(cx) else {
            return;
        };
        let Some((branch, _, _)) = indev_of(&instance) else {
            return;
        };
        let branch = if branch.is_empty() {
            INDEV_BRANCH.to_string()
        } else {
            branch.to_string()
        };
        self.indev_failed = false;
        cx.notify();
        // no network in tests
        if cfg!(test) {
            return;
        }
        let cache = backend(cx).paths.cache_dir.clone();
        let id = instance.id.clone();
        self.indev_task = Some(runtime::spawn_on(
            cx,
            async move { indev::fetch_branch_head_sha(&cache, &branch).await },
            move |this, out, cx| {
                // a stale answer for another instance is dropped
                if InstanceStore::active_instance(cx).is_some_and(|i| i.id == id) {
                    this.indev_checked(runtime::settled(out), cx);
                }
            },
        ));
    }

    fn indev_checked(&mut self, head: Result<Option<String>, Error>, cx: &mut Context<Self>) {
        self.indev_latest_sha = head.unwrap_or_else(|error| {
            log::error!("Failed to check the experimental branch: {error}");
            None
        });
        self.indev_failed = self.indev_latest_sha.is_none();
        cx.notify();
    }

    fn reset_build_output(&mut self) {
        self.build_log.clear();
        self.build_failed = false;
    }

    /// Starts the build chosen for the selected instance, once nothing else writes there.
    fn start_pending_if_due(&mut self, cx: &mut Context<Self>) {
        let Some(instance) = InstanceStore::active_instance(cx) else {
            return;
        };
        if instance.pending_install.is_none()
            || self.running.is_some()
            || ActivityState::global(cx).instance_in_use(&instance.id, true)
            || self.pending_started_for.as_deref() == Some(instance.id.as_str())
        {
            return;
        }
        self.pending_started_for = Some(instance.id.clone());
        self.start_pending(instance, cx);
    }

    fn start_pending(&mut self, instance: Instance, cx: &mut Context<Self>) {
        let clear = InstanceStore::global(cx).update(cx, |store, cx| {
            store.update(&instance.id, |inst| inst.pending_install = None, cx)
        });
        self.pending_task = Some(cx.spawn(async move |this, cx| {
            if let Err(error) = clear.await {
                log::error!("Could not start the chosen install: {error}");
                return;
            }
            let Some(build) = instance.pending_install.clone() else {
                return;
            };
            // the instance is passed on: the selection may change meanwhile
            this.update(cx, |this, cx| this.install(build, instance, cx)).ok();
        }));
    }

    /// Opens the build picker: for the selected instance, or a new one on first run.
    pub fn open_picker(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let this = cx.entity().downgrade();
        open_build_picker(
            window,
            cx,
            move |build, _, cx| match InstanceStore::active_instance(cx) {
                Some(instance) => Self::build_picked(this.clone(), instance, build, cx),
                None => Self::first_install(build, cx),
            },
            |_, _| {},
        );
    }

    /// The picked build becomes the instance's pending install.
    fn build_picked(this: WeakEntity<Self>, instance: Instance, build: BuildOption, cx: &mut App) -> Task<()> {
        this.update(cx, |this, _| this.pending_started_for = None).ok();
        let update = InstanceStore::global(cx).update(cx, |store, cx| store.set_pending(&instance.id, build, cx));
        cx.spawn(async move |_| {
            if let Err(error) = update.await {
                log::error!("Could not record the chosen build: {error}");
            }
        })
    }

    /// First run: a new instance with the picked build pending.
    fn first_install(build: BuildOption, cx: &mut App) -> Task<()> {
        let create = InstanceStore::global(cx).update(cx, |store, cx| store.create(None, build, cx));
        cx.spawn(async move |cx| {
            if let Err(error) = create.await {
                cx.update(|cx| show_toast(cx, errors::error_toast("instances.error.create_failed", &error)));
            }
        })
    }

    /// Claims the Hub-wide install slot for `instance`.
    fn begin_install(&mut self, instance: &Instance, cx: &mut Context<Self>) -> Option<Job> {
        if self.running.is_some() {
            show_toast(cx, Toast::warning(t("home.error.already_downloading")));
            return None;
        }
        if ActivityState::global(cx).instance_in_use(&instance.id, true) {
            show_toast(cx, Toast::warning(t("home.error.instance_busy")));
            return None;
        }
        let job = start_job(ActivityArea::Home, Some(&instance.id), true, cx);
        self.running = Some(Running {
            instance: instance.clone(),
            job: job.clone(),
            cancellable: true,
            cancelling: false,
            progress: None,
            stage: None,
            transfer: (0, 0),
        });
        self.reset_build_output();
        cx.notify();
        Some(job)
    }

    fn end_install(&mut self, cx: &mut Context<Self>) {
        if let Some(running) = self.running.take() {
            running.job.end(cx);
        }
        cx.notify();
    }

    /// Asks the running install to stop; the button says so until it does.
    pub fn cancel_install(&mut self, cx: &mut Context<Self>) {
        if let Some(running) = self.running.as_mut().filter(|r| r.cancellable) {
            running.cancelling = true;
            running.job.cancel();
        }
        cx.notify();
    }

    fn report_install_error(&self, key: &str, error: &InstallError, cx: &mut Context<Self>) {
        if error.is_cancelled() {
            show_toast(cx, Toast::warning(t("jobs.install_cancelled")));
            return;
        }
        // nothing failed: the release has no build for this system
        if let InstallError::NoBuildForSystem { system } = error {
            let message = t_args("errors.no_build_for_system", &[("system", system.into())]);
            show_toast(cx, Toast::error(message));
            return;
        }
        let (text, raw) = install_error_text(error);
        let mut toast = Toast::error(t_args(key, &[("error", text.into())])).details(raw);
        // a build writes its whole output to the log
        if key == "home.error.build_failed" {
            toast = toast.action(ToastAction::open_log_folder());
        }
        show_toast(cx, toast);
    }

    fn on_install_event(&mut self, event: InstallEvent, cx: &mut Context<Self>) {
        match event {
            InstallEvent::Progress(percent) => self.on_build_event(BuildEvent::Progress(percent), cx),
            InstallEvent::Stage(InstallStage::Download) => {}
            InstallEvent::Stage(InstallStage::Extract) => {
                show_toast(cx, Toast::success(t("home.success.unzipping")));
            }
            InstallEvent::Stage(InstallStage::Install) => {
                show_toast(cx, Toast::success(t("home.success.installing")));
                if let Some(running) = &mut self.running {
                    running.cancellable = false;
                }
            }
        }
    }

    fn on_build_event(&mut self, event: BuildEvent, _cx: &mut Context<Self>) {
        let Some(running) = &mut self.running else {
            return;
        };
        match event {
            BuildEvent::Stage(stage) => {
                running.stage = Some(stage);
                // the files move into the instance: stopping now leaves it half old, half new
                running.cancellable &= stage != BuildStage::Install;
            }
            BuildEvent::Progress(percent) => running.progress = percent.map(|p| p as f32),
            BuildEvent::Transfer { bytes, per_second } => running.transfer = (bytes, per_second),
            BuildEvent::Output(lines) => {
                self.build_log.extend(lines);
                let excess = self.build_log.len().saturating_sub(BUILD_LOG_LINES);
                self.build_log.drain(..excess);
                self.log_scroll.scroll_to_bottom();
            }
        }
    }

    /// Installs `build` into `instance`: a release, or a branch built from source.
    fn install(&mut self, build: BuildOption, instance: Instance, cx: &mut Context<Self>) {
        let Some(job) = self.begin_install(&instance, cx) else {
            return;
        };
        let (guard, jobs) = (backend(cx).guard.clone(), backend(cx).jobs.clone());
        let (job, dir) = (job.id().to_string(), instance.dir());
        self.install_task = Some(cx.spawn(async move |this, cx| {
            let built = match build {
                BuildOption::Stable => {
                    let Some(latest) = ensure_latest(&this, cx).await else {
                        // the lookup already said why
                        this.update(cx, |this, cx| this.end_install(cx)).ok();
                        return;
                    };
                    let work = move |events| async move {
                        install::install_release(&guard, &jobs, &job, &dir, &latest, ReleaseBuild::Stable, &events)
                            .await
                            .map_err(download_error)
                    };
                    run_with_reports(&this, cx, work, Self::on_install_event).await
                }
                BuildOption::Prerelease { tag, label } => {
                    let work = move |events| async move {
                        install::install_prerelease(&guard, &jobs, &job, &dir, &tag, &label, &events)
                            .await
                            .map_err(download_error)
                    };
                    run_with_reports(&this, cx, work, Self::on_install_event).await
                }
                BuildOption::Indev { branch, label } => {
                    let work = move |events| async move {
                        indev::install_indev(&guard, &jobs, &job, &dir, Some(&branch), Some(&label), &events).await
                    };
                    run_with_reports(&this, cx, work, Self::on_build_event).await
                }
            };
            let mut outcome = built.unwrap_or_else(|panic| Err(download_error(InstallError::Failed(panic.into()))));
            if let Ok(installed) = &outcome
                && let Err(error) = record_install(cx, &instance, installed).await
            {
                outcome = Err(BuildError {
                    stage: BuildStage::Install,
                    error: InstallError::Failed(error),
                });
            }
            this.update(cx, |this, cx| {
                this.install_ended(&instance, outcome, cx);
                this.end_install(cx);
            })
            .ok();
        }));
    }

    fn install_ended(
        &mut self,
        instance: &Instance,
        outcome: Result<InstalledBuild, BuildError>,
        cx: &mut Context<Self>,
    ) {
        let BuildError { stage, error } = match outcome {
            Ok(installed) => {
                // branch head of the built instance only
                if let Some(ExperimentalBuild::Indev { sha, .. }) = installed.experimental
                    && InstanceStore::active_instance(cx).is_some_and(|selected| selected.id == instance.id)
                {
                    self.indev_failed = sha.is_none();
                    self.indev_latest_sha = sha;
                }
                return show_toast(cx, Toast::success(t("home.success.installed")));
            }
            Err(error) => error,
        };
        if error == InstallError::MissingDotnetSdk {
            let page = ToastAction::new(t("jobs.dotnet_page"), |_, cx| open_url(DOTNET_DOWNLOAD_URL, cx));
            return show_toast(cx, Toast::error(t("home.experimental.requires_dotnet")).action(page));
        }
        // the output stays on screen; the log has it too
        self.build_failed = !self.build_log.is_empty() && !error.is_cancelled();
        // an install failing after a good build is no build failure
        let key = if stage == BuildStage::Build {
            "home.error.build_failed"
        } else {
            "home.error.download_failed"
        };
        self.report_install_error(key, &error, cx);
    }

    /// Installs the latest release into the selected instance.
    fn install_stable(&mut self, cx: &mut Context<Self>) {
        if let Some(instance) = InstanceStore::active_instance(cx) {
            self.install(BuildOption::Stable, instance, cx);
        }
    }

    /// [`Self::install_stable`] once confirmed.
    fn confirm_install(&self, label_key: &str, message: SharedString, window: &mut Window, cx: &mut Context<Self>) {
        let this = cx.entity().downgrade();
        let texts = Confirm {
            title: t(label_key),
            message,
            confirm_label: t(label_key),
            cancel_label: t("common.cancel"),
            danger: false,
        };
        confirm(window, cx, texts, move |_, cx| {
            this.update(cx, |this, cx| this.install_stable(cx)).ok();
        });
    }

    /// Update to the latest release, asking first when the skins would need one too.
    pub fn update_stable(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let version = InstanceStore::active_instance(cx).and_then(|i| InstanceStore::version_of(&i.id, cx));
        if game_update_needs_skins(version.as_deref(), self.latest_version()) {
            self.confirm_install("home.button.update", t("home.warn.skin_update_confirm"), window, cx);
        } else {
            self.install_stable(cx);
        }
    }

    /// Reinstall of the same release; a newer one is pointed at the update button.
    pub fn redownload_stable(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.prompt_task = Some(cx.spawn_in(window, async move |this, cx| {
            let Some(latest) = ensure_latest(&this, cx).await else {
                return;
            };
            this.update_in(cx, |this, window, cx| {
                this.redownload_checked(latest.tag_name, window, cx)
            })
            .ok();
        }));
    }

    fn redownload_checked(&mut self, tag: String, window: &mut Window, cx: &mut Context<Self>) {
        let version = InstanceStore::active_instance(cx).and_then(|i| InstanceStore::version_of(&i.id, cx));
        if version.as_deref() != Some(tag.as_str()) {
            let message = t_args(
                "home.warn.newer_release",
                &[
                    ("version", tag.into()),
                    ("button", t("home.button.update").to_string().into()),
                ],
            );
            show_toast(cx, Toast::warning(message));
            return;
        }
        let message = t_args("home.warn.redownload_confirm", &[("version", tag.into())]);
        self.confirm_install("home.button.redownload", message, window, cx);
    }

    fn rebuild_indev(&mut self, cx: &mut Context<Self>) {
        let Some(instance) = InstanceStore::active_instance(cx) else {
            return;
        };
        if let Some((branch, label, _)) = indev_of(&instance) {
            let build = BuildOption::Indev {
                branch: branch.to_string(),
                label: label.to_string(),
            };
            self.install(build, instance, cx);
        }
    }

    /// Starts the selected instance's game; ignores clicks until it is under way.
    pub fn launch(&mut self, cx: &mut Context<Self>) {
        let Some(instance) = InstanceStore::active_instance(cx) else {
            return;
        };
        if self.launching {
            return;
        }
        self.launching = true;
        cx.notify();
        let (guard, games) = (backend(cx).guard.clone(), backend(cx).games.clone());
        let exits = self.exits.clone();
        let dir = instance.dir();
        self.launch_task = Some(runtime::spawn_on(
            cx,
            async move {
                hub_core::game::launch_game(&guard, &games, &dir, move |exit| {
                    exits.send(exit).ok();
                })
                .await
            },
            |this, out, cx| {
                match runtime::settled(out) {
                    Ok(()) => {
                        this.settle_task = Some(cx.spawn(async move |this, cx| {
                            cx.background_executor().timer(LAUNCH_SETTLE).await;
                            this.update(cx, |this, cx| {
                                this.launching = false;
                                cx.notify();
                            })
                            .ok();
                        }));
                    }
                    Err(error) => {
                        this.launching = false;
                        show_toast(cx, errors::error_toast("home.error.launch", &error));
                    }
                }
                cx.notify();
            },
        ));
    }

    fn launch_button(&self, cx: &Context<Self>) -> Button {
        icon_button(
            "overview-launch",
            ButtonKind::Blue,
            IconName::Rocket,
            "home.button.launch",
            cx,
        )
        .loading(self.launching)
        .disabled(self.launching)
        .on_click(cx.listener(|this, _, _, cx| this.launch(cx)))
    }

    fn first_run(&self, cx: &mut Context<Self>) -> Div {
        let muted = cx.hub_theme().text_muted();
        let root = backend(cx)
            .paths
            .hub_root
            .as_ref()
            .map(|root| root.display().to_string());
        v_flex()
            .p_4()
            .gap_3()
            .items_center()
            .text_center()
            .child(div().font_weight(FontWeight::BOLD).child(t("home.first_run_text")))
            .child(
                icon_button(
                    "overview-first-install",
                    ButtonKind::Green,
                    IconName::Download,
                    "home.first_run_install",
                    cx,
                )
                .on_click(cx.listener(|this, _, window, cx| this.open_picker(window, cx))),
            )
            .when_some(root, |this, folder| {
                this.child(
                    div()
                        .text_sm()
                        .text_color(muted)
                        .child(t_args("home.first_run_folder", &[("folder", folder.into())])),
                )
            })
    }

    /// Progress of the install in this instance.
    fn progress_view(&self, row: Div, running: &Running, cx: &mut Context<Self>) -> Div {
        let muted = cx.hub_theme().text_muted();
        let locale = hub_i18n::locale();
        let stage = running.stage.map(|stage| {
            let (bytes, per_second) = running.transfer;
            let amount = (stage == BuildStage::Download && bytes > 0).then(|| {
                let mut amount = format!("· {}", format_bytes(bytes as f64, locale));
                if per_second > 0 {
                    amount.push_str(&format!("\u{a0}·\u{a0}{}/s", format_bytes(per_second as f64, locale)));
                }
                div().text_color(muted).child(amount)
            });
            h_flex()
                .gap_1()
                .mb_1()
                .text_sm()
                .child(Icon::new(IconName::FlaskConical).size(px(14.)))
                .child(t(stage_key(stage)))
                .children(amount)
        });
        row.child(v_flex().w_full().mt(px(9.)).children(stage).child(progress_bar(
            "overview-progress",
            running.progress,
            cx,
        )))
        .children(running.cancellable.then(|| {
            cancel_button("overview-cancel", running.cancelling, cx)
                .on_click(cx.listener(|this, _, _, cx| this.cancel_install(cx)))
        }))
    }

    /// Version, then the actions for the installed build.
    fn version_view(&self, row: Div, instance: &Instance, cx: &mut Context<Self>) -> Div {
        let muted = cx.hub_theme().text_muted();
        let version = InstanceStore::version_of(&instance.id, cx);
        let indev = indev_of(instance);
        let text = match &version {
            Some(version) if instance.channel == Some(BuildChannel::Experimental) => {
                let label = experimental_label(instance)
                    .map(SharedString::from)
                    .unwrap_or_else(|| t("instances.channel.experimental"));
                let sha = indev
                    .and_then(|(_, _, sha)| sha)
                    .map(|sha| format!("\u{a0}@{}", short_sha(sha)))
                    .unwrap_or_default();
                format!("{version} ({label}{sha})").into()
            }
            Some(version) => format!("{version} ({})", self.os.as_str()).into(),
            None => t("home.label.no_version_found"),
        };
        let button = |id: &'static str, kind, icon, label| icon_button(id, kind, icon, label, cx);
        let update = || {
            let (kind, icon) = (ButtonKind::Green, IconName::RotateCw);
            button("overview-update", kind, icon, "home.button.update")
        };
        let row = row.child(div().child(text)).child(
            button(
                "overview-reload",
                ButtonKind::Blue,
                IconName::RotateCw,
                "home.button.reload",
            )
            .on_click(cx.listener(|this, _, _, cx| this.load_instance_state(cx))),
        );
        let latest = self.latest_version();
        let row = if version.is_none() {
            // empty instance: pick a build
            row.child(
                button(
                    "overview-install",
                    ButtonKind::Green,
                    IconName::Download,
                    "home.button.install",
                )
                .on_click(cx.listener(|this, _, window, cx| this.open_picker(window, cx))),
            )
        } else if let Some((_, _, built)) = indev {
            let behind = self.indev_latest_sha.as_deref().is_some_and(|head| Some(head) != built);
            let build = if behind {
                update()
            } else {
                button(
                    "overview-rebuild",
                    ButtonKind::Gray,
                    IconName::Hammer,
                    "home.button.rebuild",
                )
            };
            row.child(self.launch_button(cx))
                .child(build.on_click(cx.listener(|this, _, _, cx| this.rebuild_indev(cx))))
        } else if is_prerelease(instance) {
            row.child(self.launch_button(cx)).child(
                button(
                    "overview-change-build",
                    ButtonKind::Gray,
                    IconName::GitBranch,
                    "home.button.change_build",
                )
                .on_click(cx.listener(|this, _, window, cx| this.open_picker(window, cx))),
            )
        } else if latest.is_some() && latest != version.as_deref() {
            row.child(self.launch_button(cx))
                .child(update().on_click(cx.listener(|this, _, window, cx| this.update_stable(window, cx))))
                .children(game_update_needs_skins(version.as_deref(), latest).then(|| {
                    div()
                        .id("overview-skin-note")
                        .text_color(rgb(RED_500))
                        .child(t("home.warn.skin_update"))
                        .test_support()
                }))
        } else {
            row.child(self.launch_button(cx)).child(
                button(
                    "overview-redownload",
                    ButtonKind::Gray,
                    IconName::Download,
                    "home.button.redownload",
                )
                .on_click(cx.listener(|this, _, window, cx| this.redownload_stable(window, cx))),
            )
        };
        // an install in another instance: say where its progress is
        row.children(self.running.as_ref().map(|running| {
            let name = running.instance.name.clone();
            h_flex()
                .gap_1()
                .text_sm()
                .text_color(muted)
                .child(spinner(px(16.), muted, cx))
                .child(t_args("jobs.installing_into", &[("name", name.into())]))
        }))
    }

    fn current_row(&self, instance: &Instance, cx: &mut Context<Self>) -> Div {
        let row = info_row("home.label.current_version");
        match &self.running {
            _ if self.version_loading => row.child(Skeleton::new().flex_1()),
            Some(running) if running.instance.id == instance.id => self.progress_view(row, running, cx),
            _ => self.version_view(row, instance, cx),
        }
    }

    /// Newest release, or newest commit of the instance's branch.
    fn latest_row(&self, instance: &Instance, cx: &mut Context<Self>) -> Div {
        let hub = cx.hub_theme();
        let (key, failed, latest) = match indev_of(instance) {
            Some((_, name, built)) => {
                let latest = self.indev_latest_sha.as_deref().map(|sha| {
                    let (color, note) = if Some(sha) == built {
                        (hub.text_muted(), "home.experimental.up_to_date")
                    } else {
                        let color = if hub.is_dark() { 0xEAB308 } else { 0xA16207 };
                        (rgb(color), "home.experimental.update_available")
                    };
                    let note = div().text_color(color).child(t(note));
                    (format!("{name} @{}", short_sha(sha)), Some(note))
                });
                ("home.label.latest_experimental", self.indev_failed, latest)
            }
            None => {
                let latest = self.latest_version().filter(|_| !self.latest_loading);
                let latest = latest.map(|version| (version.to_string(), None));
                ("home.label.latest_version", self.latest_failed, latest)
            }
        };
        let check = |id: &'static str, label| {
            icon_button(id, ButtonKind::Blue, IconName::RotateCw, label, cx)
                .on_click(cx.listener(|this, _, _, cx| this.check_updates(cx)))
        };
        let row = info_row(key);
        if failed {
            row.child(
                div()
                    .id("overview-fetch-error")
                    .font_weight(FontWeight::BOLD)
                    .text_color(hub.error_text())
                    .child(t("common.fetch_error"))
                    .test_support(),
            )
            .child(check("overview-retry", "home.button.retry"))
        } else if let Some((text, note)) = latest {
            row.child(div().child(text))
                .children(note)
                .child(check("overview-check-updates", "home.button.check_updates"))
        } else {
            row.child(Skeleton::new().flex_1())
        }
    }

    fn log_view(&self) -> impl IntoElement {
        div()
            .id("overview-build-log")
            .w_full()
            .max_h(px(224.))
            .overflow_y_scroll()
            .track_scroll(&self.log_scroll)
            .p(px(12.))
            .rounded(px(6.))
            .bg(gpui_kit::hsla(0., 0., 0., 0.35))
            .font_family(fonts::mono())
            .text_size(px(11.5))
            .line_height(px(14.4))
            .children(self.build_log.iter().map(|line| div().w_full().child(line.clone())))
            .test_support()
    }

    fn instance_card(&self, card: Div, instance: &Instance, cx: &mut Context<Self>) -> Div {
        let running_here = self.running.as_ref().is_some_and(|r| r.instance.id == instance.id);
        let log = (running_here || self.build_failed) && !self.build_log.is_empty();
        let hint = if instance.channel == Some(BuildChannel::Experimental) {
            "home.hint.experimental"
        } else {
            "home.hint.first_start"
        };
        card.child(self.current_row(instance, cx).p_4())
            .child(self.latest_row(instance, cx).p_4())
            .children(log.then(|| div().p_4().child(self.log_view())))
            .child(divider(cx))
            .child(
                v_flex()
                    .p_4()
                    .child(div().font_weight(FontWeight::BOLD).child(t(hint)))
                    .child(
                        h_flex()
                            .gap_1()
                            .child(label(t("home.label.current_os")))
                            .child(self.os.as_str()),
                    ),
            )
    }
}

/// A line of the instance card, starting with its label.
fn info_row(label_key: &str) -> Div {
    h_flex()
        .w_full()
        .flex_wrap()
        .gap_4()
        .items_center()
        .child(label(t(label_key)))
}

fn label(text: SharedString) -> Div {
    div()
        .flex_none()
        .whitespace_nowrap()
        .font_weight(FontWeight::BOLD)
        .child(text)
}

impl Render for Overview {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let card = card(cx).w_full();
        let card = match InstanceStore::active_instance(cx) {
            None => card.child(self.first_run(cx)),
            Some(instance) => self.instance_card(card, &instance, cx),
        };
        v_flex()
            .id("page-overview")
            .w_full()
            .gap_4()
            .child(
                h_flex()
                    .w_full()
                    .justify_center()
                    .child(img("images/optk.webp").w(px(372.)).h(px(128.))),
            )
            .child(card)
            .test_support()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::{attach_game, await_in, base_dir, frame, wait_until};
    use gpui_kit as gpui;
    use gpui_kit::{AppContext as _, Entity, TestAppContext, test::TestWindowExt as _};

    fn exit(code: Option<i32>, signal: Option<i32>, secs: u64) -> GameExit {
        GameExit {
            code,
            signal,
            ran_for_secs: secs,
            stderr: String::new(),
        }
    }

    #[test]
    fn normal_quits_say_nothing() {
        assert!(game_exit_toast(&exit(Some(0), None, 1)).is_none());
        assert!(game_exit_toast(&exit(None, Some(15), 600)).is_none());
        assert!(game_exit_toast(&exit(Some(1), None, 1)).is_some());
        assert!(game_exit_toast(&exit(None, Some(11), 2)).is_some());
        assert!(game_exit_toast(&exit(Some(3), None, 600)).is_some());
    }

    #[test]
    fn install_errors_have_plain_texts() {
        let (text, raw) = install_error_text(&InstallError::BuildExit { code: 2 });
        assert_eq!(text, raw);
        assert!(text.contains('2'));
        let (text, raw) = install_error_text(&InstallError::Failed(Error::from("weird")));
        assert_eq!((text.as_str(), raw.as_str()), ("weird", "weird"));
    }

    fn open(cx: &mut TestAppContext) -> (gpui_kit::WindowHandle<gpui_kit::component::Root>, Entity<Overview>) {
        crate::test_support::open_window(cx, |window, cx| cx.new(|cx| Overview::new(window, cx)))
    }

    #[gpui::test]
    fn first_run_offers_the_install(cx: &mut TestAppContext) {
        let (handle, _overview) = open(cx);
        frame(cx, handle, |window, cx| {
            assert!(window.find("page-overview").visible());
            window.click("overview-first-install", cx);
        });
        cx.run_until_parked();
        frame(cx, handle, |window, _| {
            assert!(window.find("build-picker").visible());
        });
    }

    /// Attaches a game and waits until the overview has read its version.
    fn attach(cx: &mut TestAppContext, overview: &Entity<Overview>, version: &str) -> Instance {
        let dir = base_dir(cx).join("games").join("Game");
        let instance = attach_game(cx, &dir, Some(version));
        wait_until(cx, |cx| {
            overview.read_with(cx, |o, _| !o.version_loading && o.version_loaded_for.is_some())
        });
        instance
    }

    fn release(tag: &str) -> GitHubRelease {
        GitHubRelease {
            tag_name: tag.into(),
            prerelease: false,
            draft: false,
            assets: vec![],
        }
    }

    #[gpui::test]
    fn an_older_build_offers_the_update_and_the_skin_note(cx: &mut TestAppContext) {
        let (handle, overview) = open(cx);
        attach(cx, &overview, "0.6.0.83");
        overview.update(cx, |o, cx| o.set_latest(Some(release("0.7.0.0")), cx));
        cx.run_until_parked();
        frame(cx, handle, |window, _| {
            assert!(window.find("overview-launch").visible());
            assert!(window.find("overview-update").visible());
            assert!(window.find("overview-skin-note").visible());
        });

        // the same release: redownload, no note
        overview.update(cx, |o, cx| o.set_latest(Some(release("0.6.0.83")), cx));
        frame(cx, handle, |window, _| {
            assert!(window.find("overview-redownload").visible());
            assert!(window.try_find("overview-skin-note").is_none());
        });
    }

    #[gpui::test]
    fn a_failed_lookup_offers_a_retry(cx: &mut TestAppContext) {
        let (handle, overview) = open(cx);
        attach(cx, &overview, "0.6.0.83");
        overview.update(cx, |o, cx| o.set_latest(None, cx));
        frame(cx, handle, |window, _| {
            assert!(window.find("overview-fetch-error").visible());
            assert!(window.find("overview-retry").visible());
        });
    }

    #[gpui::test]
    fn a_failed_branch_check_offers_a_retry(cx: &mut TestAppContext) {
        let (handle, overview) = open(cx);
        let instance = attach(cx, &overview, "0.6.0.83");
        let store = cx.update(|cx| InstanceStore::global(cx));
        let update = store.update(cx, |store, cx| {
            let built = ExperimentalBuild::Indev {
                branch: "work".into(),
                label: "Work".into(),
                sha: Some("abcdef0123".into()),
                built_at: None,
            };
            store.update(
                &instance.id,
                |inst| {
                    inst.channel = Some(BuildChannel::Experimental);
                    inst.experimental = Some(built);
                },
                cx,
            )
        });
        await_in(cx, update).unwrap();
        overview.update(cx, |o, cx| o.indev_checked(Err("offline".into()), cx));
        frame(cx, handle, |window, cx| {
            assert!(window.find("overview-fetch-error").visible());
            window.click("overview-retry", cx);
        });
        overview.read_with(cx, |o, _| assert!(!o.indev_failed));

        overview.update(cx, |o, cx| o.indev_checked(Ok(Some("1234567890".into())), cx));
        frame(cx, handle, |window, _| {
            assert!(window.try_find("overview-fetch-error").is_none());
            assert!(window.find("overview-check-updates").visible());
            assert!(window.find("overview-update").visible());
        });
    }

    #[gpui::test]
    fn cancelling_waits_for_the_install(cx: &mut TestAppContext) {
        let (handle, overview) = open(cx);
        let instance = attach(cx, &overview, "0.6.0.83");
        overview.update(cx, |o, cx| o.set_running(instance, Some(40.), vec!["line".into()], cx));
        frame(cx, handle, |window, cx| {
            assert!(window.find("overview-build-log").visible());
            window.click("overview-cancel", cx);
        });
        overview.update(cx, |o, cx| {
            let running = o.running.as_ref().unwrap();
            assert!(running.cancelling && running.job.is_cancelled());
            // files are moving: too late to stop
            o.on_build_event(BuildEvent::Stage(BuildStage::Install), cx);
            assert!(!o.running.as_ref().unwrap().cancellable);
            o.end_install(cx);
        });
        frame(cx, handle, |window, _| {
            assert!(window.find("overview-launch").visible())
        });
    }

    #[gpui::test]
    fn a_picked_build_starts_once_the_instance_is_free(cx: &mut TestAppContext) {
        let (handle, overview) = open(cx);
        let instance = attach(cx, &overview, "0.6.0.83");
        // without files: refused before any request
        overview.update(cx, |o, cx| o.set_latest(Some(release("0.7.0.0")), cx));
        let other = cx.update(|cx| start_job(ActivityArea::Home, Some(&instance.id), false, cx));
        let store = cx.update(|cx| InstanceStore::global(cx));
        let pick = store.update(cx, |s, cx| s.set_pending(&instance.id, BuildOption::Stable, cx));
        await_in(cx, pick).unwrap();
        cx.run_until_parked();
        let pending = |cx: &mut TestAppContext| {
            store.read_with(cx, |s, _| s.get(&instance.id).unwrap().pending_install.is_some())
        };
        assert!(pending(cx) && overview.read_with(cx, |o, _| o.running.is_none()));

        cx.update(|cx| other.end(cx));
        crate::test_support::wait_for_toast(cx, handle);
        assert!(!pending(cx) && overview.read_with(cx, |o, _| o.running.is_none()));
        assert!(cx.update(|cx| ActivityState::global(cx).is_idle()));
        // the record stays that of the build in place
        let version = cx.update(|cx| InstanceStore::version_of(&instance.id, cx));
        assert_eq!(version.as_deref(), Some("0.6.0.83"));
    }

    #[gpui::test]
    fn an_install_is_refused_while_the_instance_is_busy(cx: &mut TestAppContext) {
        let (_, overview) = open(cx);
        let instance = attach(cx, &overview, "0.6.0.83");
        let other = cx.update(|cx| start_job(ActivityArea::Home, Some(&instance.id), false, cx));
        cx.update(|cx| {
            overview.update(cx, |o, cx| {
                o.install_stable(cx);
                assert!(o.running.is_none());
            });
        });
        cx.update(|cx| other.end(cx));
    }
}
