//! Home overview: install, update and launch.

use std::{collections::VecDeque, future::Future, panic::AssertUnwindSafe, sync::Arc, time::Duration};

use futures::FutureExt as _;
use gpui_kit::{
    AnyElement, App, AsyncWindowContext, Context, Entity, FontWeight, InteractiveElement as _, IntoElement,
    ParentElement as _, Render, ScrollHandle, SharedString, StatefulInteractiveElement as _, Styled as _, Subscription,
    Task, TestSupportExt as _, WeakEntity, Window,
    assets::IconName,
    component::{Disableable as _, Icon, h_flex, skeleton::Skeleton, spinner::Spinner, v_flex},
    div, img,
    prelude::FluentBuilder as _,
    px,
};
use hub_core::{
    BuildChannel, BuildOption, Error, ExperimentalBuild, GameExit, Instance,
    services::{
        indev::{self, BUILD_LOG_LINES, BuildError, BuildEvent, BuildStage, DOTNET_DOWNLOAD_URL},
        install::{self, InstallError, InstallEvent, InstallStage, InstalledBuild, picked_channel},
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
    components::{
        button::{ButtonKind, hub_button},
        card::{card, divider},
        dialog::{Confirm, confirm},
        open_build_picker,
        progress::progress_bar,
        toast::{Toast, ToastAction, push_toast, push_toast_later, toast_error, toast_success, toast_warning},
    },
    errors,
    i18n::{t, t_args},
    instances::InstanceStore,
    runtime::{self, ProgressSender},
    state::backend,
    theme::{HubThemeExt as _, rgb},
};

/// Time the launch button stays busy while the game shows its window.
const LAUNCH_SETTLE: Duration = Duration::from_secs(3);

/// A game that ran this long played a session (seconds).
const SESSION_SECS: u64 = 5;

/// `text-red-500` of the old stylesheet.
const RED_500: u32 = 0xFB2C36;

/// The install running now, Hub-wide.
struct Running {
    instance: Instance,
    job: Job,
}

/// Which release an install reads.
#[derive(Clone, Debug)]
enum Release {
    Stable,
    Prerelease { tag: String, label: String },
}

/// A report of background work, then its result.
enum Step<E, R> {
    Event(E),
    Done(R),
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
    // install or build
    running: Option<Running>,
    /// false once the files move into the instance
    cancellable: bool,
    cancelling: bool,
    /// percent; None draws an indeterminate bar
    progress: Option<f32>,
    transferred: u64,
    transfer_rate: u64,
    build_stage: Option<BuildStage>,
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
    _subscriptions: Vec<Subscription>,
}

fn store(cx: &App) -> Option<Entity<InstanceStore>> {
    InstanceStore::try_global(cx)
}

/// The selected instance.
fn current(cx: &App) -> Option<Instance> {
    store(cx)?.read(cx).active().cloned()
}

fn version_of(id: &str, cx: &App) -> Option<String> {
    store(cx)?.read(cx).version(id).map(String::from)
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

fn task_failed() -> Error {
    Error::from("background task failed")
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

/// Runs `future` on the runtime; None when it panicked.
async fn on_runtime<T: Send + 'static>(future: impl Future<Output = T> + Send + 'static) -> Option<T> {
    match runtime::spawn_detached(future).await {
        Ok(out) => Some(out),
        Err(error) => {
            log::error!("background task failed: {error}");
            None
        }
    }
}

/// Runs `work` on the runtime and applies its reports in order; its result, None on a panic.
async fn run_with_events<E, R, F>(
    this: &WeakEntity<Overview>,
    cx: &mut AsyncWindowContext,
    work: impl FnOnce(Arc<dyn Fn(E) + Send + Sync>) -> F,
    on_event: fn(&mut Overview, E, &mut Context<Overview>),
) -> Option<R>
where
    E: Send + 'static,
    R: Send + 'static,
    F: Future<Output = R> + Send + 'static,
{
    let (tx, mut rx) = runtime::progress_channel::<Step<E, R>>();
    let events_tx = tx.clone();
    let future = work(Arc::new(move |event| {
        events_tx.send(Step::Event(event)).ok();
    }));
    runtime::spawn_detached(async move {
        match AssertUnwindSafe(future).catch_unwind().await {
            Ok(result) => {
                tx.send(Step::Done(result)).ok();
            }
            Err(_) => log::error!("background task panicked"),
        }
    });
    while let Some(first) = rx.recv().await {
        let mut batch = vec![first];
        while let Ok(next) = rx.try_recv() {
            batch.push(next);
        }
        let mut done = None;
        this.update(cx, |this, cx| {
            for step in batch {
                match step {
                    Step::Event(event) if done.is_none() => on_event(this, event, cx),
                    Step::Event(_) => {}
                    Step::Done(result) => done = Some(result),
                }
            }
            cx.notify();
        })
        .ok()?;
        if done.is_some() {
            return done;
        }
    }
    None
}

/// Reads the latest release again (`TryFetchingLatestVersion`).
async fn fetch_latest(this: &WeakEntity<Overview>, cx: &mut AsyncWindowContext) -> Option<GitHubRelease> {
    let cache = this
        .update(cx, |this, cx| {
            this.latest_failed = false;
            this.latest_loading = true;
            cx.notify();
            backend(cx).paths.cache_dir.clone()
        })
        .ok()?;
    let result = on_runtime(async move { install::fetch_latest_release(&cache).await })
        .await
        .unwrap_or_else(|| Err(task_failed()));
    this.update_in(cx, |this, window, cx| this.latest_fetched(result, window, cx))
        .ok()
        .flatten()
}

/// The latest release, read first when unknown.
async fn ensure_latest(this: &WeakEntity<Overview>, cx: &mut AsyncWindowContext) -> Option<GitHubRelease> {
    if let Some(latest) = this.read_with(cx, |this, _| this.latest.clone()).ok()? {
        return Some(latest);
    }
    fetch_latest(this, cx).await
}

/// Records an install in the instance list and reads its version.
async fn record_install(
    cx: &mut AsyncWindowContext,
    instance: &Instance,
    installed: &InstalledBuild,
) -> Result<(), Error> {
    let Some(store) = cx.update(|_, cx| store(cx)).ok().flatten() else {
        return Ok(());
    };
    let applied = installed.clone();
    let update = store.update(cx, |store, cx| {
        store.update(&instance.id, move |inst| applied.apply(inst), cx)
    });
    update.await?;
    // the one link failure the user can act on
    if let Some(error) = &installed.link_error
        && error.is_songs_path_unstorable()
    {
        let message = t_args("errors.songs_link_failed", &[("name", instance.name.clone().into())]);
        cx.update(|window, cx| push_toast(window, cx, Toast::error(message).details(error.to_string())))
            .ok();
    }
    let read = store.update(cx, |store, cx| store.refresh_version(&instance.id, cx));
    read.await;
    Ok(())
}

impl Overview {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let mut subscriptions = Vec::new();
        if let Some(store) = store(cx) {
            subscriptions.push(cx.observe_in(&store, window, |this, _, window, cx| this.instance_changed(window, cx)));
        }
        subscriptions.push(
            cx.observe_global_in::<ActivityState>(window, |this, window, cx| this.start_pending_if_due(window, cx)),
        );
        let (exits, exit_rx) = runtime::progress_channel::<GameExit>();
        let exit_drain = runtime::drain_progress(cx, exit_rx, |_, exit, cx| {
            if let Some(toast) = game_exit_toast(&exit) {
                push_toast_later(cx, toast);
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
            running: None,
            cancellable: false,
            cancelling: false,
            progress: Some(0.),
            transferred: 0,
            transfer_rate: 0,
            build_stage: None,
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
            this.try_fetch_latest(window, cx);
        }
        this.instance_changed(window, cx);
        this
    }

    /// Tag of the latest stable release, once read.
    pub fn latest_version(&self) -> Option<&str> {
        self.latest.as_ref().map(|r| r.tag_name.as_str())
    }

    /// An install or build runs.
    pub fn is_installing(&self) -> bool {
        self.running.is_some()
    }

    pub fn build_log(&self) -> &VecDeque<String> {
        &self.build_log
    }

    /// Shows a fetched latest release; a failure is reported.
    fn latest_fetched(
        &mut self,
        result: Result<GitHubRelease, Error>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<GitHubRelease> {
        match result {
            Ok(release) => self.latest = Some(release),
            Err(error) => {
                self.latest_failed = true;
                push_toast(window, cx, errors::error_toast("home.error.fetch_release", &error));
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

    pub fn try_fetch_latest(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.latest_task = Some(cx.spawn_in(window, async move |this, cx| {
            fetch_latest(&this, cx).await;
        }));
    }

    fn instance_changed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(instance) = current(cx)
            && self.version_loaded_for.as_deref() != Some(instance.id.as_str())
        {
            self.version_loaded_for = Some(instance.id.clone());
            self.load_instance_state(cx);
        }
        self.start_pending_if_due(window, cx);
        cx.notify();
    }

    /// Rereads the selected instance's version and, for a branch build, the branch head.
    pub fn load_instance_state(&mut self, cx: &mut Context<Self>) {
        let (Some(instance), Some(store)) = (current(cx), store(cx)) else {
            return;
        };
        // a finished build's output belongs to the instance it ran in
        if self.running.is_none() {
            self.reset_build_output();
        }
        self.version_loading = true;
        self.indev_latest_sha = None;
        let read = store.update(cx, |store, cx| store.refresh_version(&instance.id, cx));
        self.state_task = Some(cx.spawn(async move |this, cx| {
            read.await;
            this.update(cx, |this, cx| {
                this.version_loading = false;
                if current(cx).as_ref().and_then(indev_of).is_some() {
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
        let Some(instance) = current(cx) else {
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
        let cache = backend(cx).paths.cache_dir.clone();
        let id = instance.id.clone();
        self.indev_task = Some(runtime::spawn_on(
            cx,
            async move { indev::fetch_branch_head_sha(&cache, &branch).await },
            move |this, out, cx| {
                match out {
                    // a stale answer for another instance is dropped
                    Ok(Ok(sha)) if current(cx).is_some_and(|i| i.id == id) => {
                        this.indev_latest_sha = sha;
                    }
                    Ok(Ok(_)) => {}
                    Ok(Err(error)) => log::error!("Failed to check the experimental branch: {error}"),
                    Err(_) => {}
                }
                cx.notify();
            },
        ));
    }

    fn reset_build_output(&mut self) {
        self.build_log.clear();
        self.build_failed = false;
    }

    /// Starts the build chosen for the selected instance, once nothing else writes there.
    fn start_pending_if_due(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(instance) = current(cx) else {
            return;
        };
        if instance.pending_install.is_none()
            || self.running.is_some()
            || ActivityState::global(cx)
                .busy_instance_ids()
                .contains(instance.id.as_str())
            || self.pending_started_for.as_deref() == Some(instance.id.as_str())
        {
            return;
        }
        self.pending_started_for = Some(instance.id.clone());
        self.start_pending(instance, window, cx);
    }

    fn start_pending(&mut self, instance: Instance, window: &mut Window, cx: &mut Context<Self>) {
        let Some(store) = store(cx) else {
            return;
        };
        let clear = store.update(cx, |store, cx| {
            store.update(&instance.id, |inst| inst.pending_install = None, cx)
        });
        self.pending_task = Some(cx.spawn_in(window, async move |this, cx| {
            if let Err(error) = clear.await {
                log::error!("Could not start the chosen install: {error}");
                return;
            }
            let Some(build) = instance.pending_install.clone() else {
                return;
            };
            // the instance is passed on: the selection may change meanwhile
            this.update_in(cx, |this, window, cx| match build {
                BuildOption::Stable => this.install_release(Release::Stable, Some(instance), window, cx),
                BuildOption::Indev { branch, label } => {
                    this.install_indev(Some(branch), Some(label), Some(instance), window, cx)
                }
                BuildOption::Prerelease { tag, label } => {
                    this.install_release(Release::Prerelease { tag, label }, Some(instance), window, cx)
                }
            })
            .ok();
        }));
    }

    /// Opens the build picker: for the selected instance, or a new one on first run.
    pub fn open_picker(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let this = cx.entity().downgrade();
        open_build_picker(
            window,
            cx,
            move |build, window, cx| match current(cx) {
                Some(instance) => Self::build_picked(this.clone(), instance, build, window, cx),
                None => Self::first_install(build, window, cx),
            },
            |_, _| {},
        );
    }

    /// The picked build becomes the instance's pending install (`OnBuildPicked`).
    fn build_picked(
        this: WeakEntity<Self>,
        instance: Instance,
        build: BuildOption,
        window: &mut Window,
        cx: &mut App,
    ) -> Task<()> {
        this.update(cx, |this, _| this.pending_started_for = None).ok();
        let Some(store) = store(cx) else {
            return Task::ready(());
        };
        let channel = picked_channel(&build);
        let update = store.update(cx, |store, cx| {
            store.update(
                &instance.id,
                move |inst| {
                    inst.channel = Some(channel);
                    inst.pending_install = Some(build);
                },
                cx,
            )
        });
        window.spawn(cx, async move |_: &mut AsyncWindowContext| {
            if let Err(error) = update.await {
                log::error!("Could not record the chosen build: {error}");
            }
        })
    }

    /// First run: a new instance with the picked build pending (`OnFirstInstall`).
    fn first_install(build: BuildOption, window: &mut Window, cx: &mut App) -> Task<()> {
        let Some(store) = store(cx) else {
            return Task::ready(());
        };
        let create = store.update(cx, |store, cx| store.create(None, cx));
        window.spawn(cx, async move |cx: &mut AsyncWindowContext| {
            let made = match create.await {
                Ok(instance) => {
                    let channel = picked_channel(&build);
                    let update = store.update(cx, |store, cx| {
                        store.update(
                            &instance.id,
                            move |inst| {
                                inst.channel = Some(channel);
                                inst.pending_install = Some(build);
                            },
                            cx,
                        )
                    });
                    update.await.map(|_| ())
                }
                Err(error) => Err(error),
            };
            if let Err(error) = made {
                cx.update(|window, cx| {
                    push_toast(window, cx, errors::error_toast("instances.error.create_failed", &error))
                })
                .ok();
            }
        })
    }

    /// Claims the Hub-wide install slot for `instance` (`BeginInstall`).
    fn begin_install(&mut self, instance: &Instance, window: &mut Window, cx: &mut Context<Self>) -> Option<Job> {
        if self.running.is_some() {
            toast_warning(window, cx, t("home.error.already_downloading"));
            return None;
        }
        if ActivityState::global(cx).instance_in_use(&instance.id, true) {
            toast_warning(window, cx, t("home.error.instance_busy"));
            return None;
        }
        let job = start_job(ActivityArea::Home, Some(&instance.id), true, cx);
        self.running = Some(Running {
            instance: instance.clone(),
            job: job.clone(),
        });
        self.cancellable = true;
        self.cancelling = false;
        self.progress = None;
        self.reset_build_output();
        cx.notify();
        Some(job)
    }

    fn end_install(&mut self, cx: &mut Context<Self>) {
        if let Some(running) = self.running.take() {
            running.job.end(cx);
        }
        self.cancellable = false;
        cx.notify();
    }

    /// Asks the running install to stop; the button says so until it does.
    pub fn cancel_install(&mut self, cx: &mut Context<Self>) {
        if !self.cancellable || self.cancelling {
            return;
        }
        self.cancelling = true;
        if let Some(running) = &self.running {
            running.job.cancel();
        }
        cx.notify();
    }

    fn report_install_error(&self, key: &str, error: &InstallError, window: &mut Window, cx: &mut Context<Self>) {
        if error.is_cancelled() {
            toast_warning(window, cx, t("jobs.install_cancelled"));
            return;
        }
        // nothing failed: the release has no build for this system
        if let InstallError::NoBuildForSystem { system } = error {
            toast_error(
                window,
                cx,
                t_args("errors.no_build_for_system", &[("system", system.into())]),
            );
            return;
        }
        let (text, raw) = install_error_text(error);
        let mut toast = Toast::error(t_args(key, &[("error", text.into())])).details(raw);
        // a build writes its whole output to the log
        if key == "home.error.build_failed" {
            toast = toast.action(ToastAction::open_log_folder());
        }
        push_toast(window, cx, toast);
    }

    fn on_install_event(&mut self, event: InstallEvent, cx: &mut Context<Self>) {
        match event {
            InstallEvent::Progress(percent) => self.progress = percent.map(|p| p as f32),
            InstallEvent::Stage(InstallStage::Download) => {}
            InstallEvent::Stage(InstallStage::Extract) => {
                push_toast_later(cx, Toast::success(t("home.success.unzipping")));
            }
            InstallEvent::Stage(InstallStage::Install) => {
                push_toast_later(cx, Toast::success(t("home.success.installing")));
                self.cancellable = false;
            }
        }
    }

    fn on_build_event(&mut self, event: BuildEvent, _cx: &mut Context<Self>) {
        match event {
            BuildEvent::Stage(stage) => {
                self.build_stage = Some(stage);
                // the files move into the instance: stopping now leaves it half old, half new
                if stage == BuildStage::Install {
                    self.cancellable = false;
                }
            }
            BuildEvent::Progress(percent) => self.progress = percent.map(|p| p as f32),
            BuildEvent::Transfer { bytes, per_second } => {
                self.transferred = bytes;
                self.transfer_rate = per_second;
            }
            BuildEvent::Output(lines) => {
                self.build_log.extend(lines);
                let excess = self.build_log.len().saturating_sub(BUILD_LOG_LINES);
                self.build_log.drain(..excess);
                self.log_scroll.scroll_to_bottom();
            }
        }
    }

    /// Installs a stable release or a prerelease (`InstallRelease`).
    fn install_release(
        &mut self,
        release: Release,
        target: Option<Instance>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(instance) = target.or_else(|| current(cx)) else {
            return;
        };
        let Some(job) = self.begin_install(&instance, window, cx) else {
            return;
        };
        let (guard, jobs) = {
            let backend = backend(cx);
            (backend.guard.clone(), backend.jobs.clone())
        };
        let job_id = job.id().to_string();
        let dir = instance.dir();
        self.install_task = Some(cx.spawn_in(window, async move |this, cx| {
            let outcome = match release {
                Release::Stable => match ensure_latest(&this, cx).await {
                    // the lookup already said why
                    None => None,
                    Some(latest) => Some(
                        run_with_events(
                            &this,
                            cx,
                            move |events| async move {
                                install::install_stable(&guard, &jobs, &job_id, &dir, &latest, &events).await
                            },
                            Self::on_install_event,
                        )
                        .await
                        .unwrap_or_else(|| Err(InstallError::Failed(task_failed()))),
                    ),
                },
                Release::Prerelease { tag, label } => Some(
                    run_with_events(
                        &this,
                        cx,
                        move |events| async move {
                            install::install_prerelease(&guard, &jobs, &job_id, &dir, &tag, &label, &events).await
                        },
                        Self::on_install_event,
                    )
                    .await
                    .unwrap_or_else(|| Err(InstallError::Failed(task_failed()))),
                ),
            };
            let outcome = match outcome {
                Some(Ok(installed)) => Some(
                    record_install(cx, &instance, &installed)
                        .await
                        .map_err(InstallError::Failed),
                ),
                Some(Err(error)) => Some(Err(error)),
                None => None,
            };
            this.update_in(cx, |this, window, cx| {
                match outcome {
                    Some(Ok(())) => toast_success(window, cx, t("home.success.installed")),
                    Some(Err(error)) => this.report_install_error("home.error.download_failed", &error, window, cx),
                    None => {}
                }
                this.end_install(cx);
            })
            .ok();
        }));
    }

    /// Builds a branch from source into the instance (`DownloadIndev`).
    fn install_indev(
        &mut self,
        branch: Option<String>,
        label: Option<String>,
        target: Option<Instance>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(instance) = target.or_else(|| current(cx)) else {
            return;
        };
        let Some(job) = self.begin_install(&instance, window, cx) else {
            return;
        };
        let (guard, jobs) = {
            let backend = backend(cx);
            (backend.guard.clone(), backend.jobs.clone())
        };
        let job_id = job.id().to_string();
        let dir = instance.dir();
        self.install_task = Some(cx.spawn_in(window, async move |this, cx| {
            let built = run_with_events(
                &this,
                cx,
                move |events| async move {
                    indev::install_indev(
                        &guard,
                        &jobs,
                        &job_id,
                        &dir,
                        branch.as_deref(),
                        label.as_deref(),
                        &events,
                    )
                    .await
                },
                Self::on_build_event,
            )
            .await
            .unwrap_or_else(|| {
                Err(BuildError {
                    stage: BuildStage::CheckSdk,
                    error: InstallError::Failed(task_failed()),
                })
            });
            let outcome = match built {
                Ok(installed) => {
                    let sha = match &installed.experimental {
                        Some(ExperimentalBuild::Indev { sha, .. }) => sha.clone(),
                        _ => None,
                    };
                    record_install(cx, &instance, &installed)
                        .await
                        .map(|()| sha)
                        .map_err(|error| BuildError {
                            stage: BuildStage::Install,
                            error: InstallError::Failed(error),
                        })
                }
                Err(error) => Err(error),
            };
            this.update_in(cx, |this, window, cx| {
                match outcome {
                    Ok(sha) => {
                        // branch head of the built instance only
                        if current(cx).is_some_and(|selected| selected.id == instance.id) {
                            this.indev_latest_sha = sha;
                        }
                        toast_success(window, cx, t("home.success.installed"));
                    }
                    Err(BuildError {
                        error: InstallError::MissingDotnetSdk,
                        ..
                    }) => push_toast(
                        window,
                        cx,
                        Toast::error(t("home.experimental.requires_dotnet"))
                            .action(ToastAction::new(t("jobs.dotnet_page"), |_, cx| {
                                crate::browser::open_url(DOTNET_DOWNLOAD_URL, cx)
                            })),
                    ),
                    Err(BuildError { stage, error }) => {
                        // the output stays on screen; the log has it too
                        if !this.build_log.is_empty() && !error.is_cancelled() {
                            this.build_failed = true;
                        }
                        // an install failing after a good build is no build failure
                        let key = if stage == BuildStage::Build {
                            "home.error.build_failed"
                        } else {
                            "home.error.download_failed"
                        };
                        this.report_install_error(key, &error, window, cx);
                    }
                }
                this.end_install(cx);
                this.build_stage = None;
            })
            .ok();
        }));
    }

    /// Update to the latest release, asking first when the skins would need one too.
    pub fn update_stable(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let version = current(cx).and_then(|i| version_of(&i.id, cx));
        if game_update_needs_skins(version.as_deref(), self.latest_version()) {
            let this = cx.entity().downgrade();
            confirm(
                window,
                cx,
                Confirm {
                    title: t("home.button.update"),
                    message: t("home.warn.skin_update_confirm"),
                    confirm_label: t("home.button.update"),
                    cancel_label: t("common.cancel"),
                    danger: false,
                },
                move |window, cx| {
                    this.update(cx, |this, cx| this.install_release(Release::Stable, None, window, cx))
                        .ok();
                },
            );
            return;
        }
        self.install_release(Release::Stable, None, window, cx);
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
        let version = current(cx).and_then(|i| version_of(&i.id, cx));
        if version.as_deref() != Some(tag.as_str()) {
            toast_warning(
                window,
                cx,
                t_args(
                    "home.warn.newer_release",
                    &[
                        ("version", tag.into()),
                        ("button", t("home.button.update").to_string().into()),
                    ],
                ),
            );
            return;
        }
        let this = cx.entity().downgrade();
        confirm(
            window,
            cx,
            Confirm {
                title: t("home.button.redownload"),
                message: t_args("home.warn.redownload_confirm", &[("version", tag.into())]),
                confirm_label: t("home.button.redownload"),
                cancel_label: t("common.cancel"),
                danger: false,
            },
            move |window, cx| {
                this.update(cx, |this, cx| this.install_release(Release::Stable, None, window, cx))
                    .ok();
            },
        );
    }

    fn rebuild_indev(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(instance) = current(cx) else {
            return;
        };
        let (branch, label) = match indev_of(&instance) {
            Some((branch, label, _)) => (Some(branch.to_string()), Some(label.to_string())),
            None => (None, None),
        };
        self.install_indev(branch, label, None, window, cx);
    }

    /// Starts the selected instance's game; ignores clicks until it is under way.
    pub fn launch(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(instance) = current(cx) else {
            return;
        };
        if self.launching {
            return;
        }
        self.launching = true;
        cx.notify();
        let (guard, games) = {
            let backend = backend(cx);
            (backend.guard.clone(), backend.games.clone())
        };
        let exits = self.exits.clone();
        let dir = instance.dir();
        self.launch_task = Some(runtime::spawn_on_window(
            window,
            cx,
            async move {
                hub_core::game::launch_game(&guard, &games, &dir, move |exit| {
                    exits.send(exit).ok();
                })
                .await
            },
            |this, out, window, cx| {
                match out.unwrap_or_else(|_| Err(task_failed())) {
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
                        push_toast(window, cx, errors::error_toast("home.error.launch", &error));
                    }
                }
                cx.notify();
            },
        ));
    }

    fn launch_button(&self, cx: &mut Context<Self>) -> AnyElement {
        hub_button("overview-launch", ButtonKind::Blue, cx)
            .icon(IconName::Rocket)
            .loading(self.launching)
            .disabled(self.launching)
            .label(t("home.button.launch"))
            .on_click(cx.listener(|this, _, window, cx| this.launch(window, cx)))
            .into_any_element()
    }

    fn first_run(&self, cx: &mut Context<Self>) -> AnyElement {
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
                hub_button("overview-first-install", ButtonKind::Green, cx)
                    .icon(IconName::Download)
                    .label(t("home.first_run_install"))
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
            .into_any_element()
    }

    fn progress_view(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let muted = cx.hub_theme().text_muted();
        let locale = hub_i18n::locale();
        let stage = self.build_stage.map(|stage| {
            let mut line = h_flex()
                .gap_1()
                .mb_1()
                .text_sm()
                .child(Icon::new(IconName::FlaskConical).size(px(14.)))
                .child(t(stage_key(stage)));
            if stage == BuildStage::Download && self.transferred > 0 {
                let mut amount = format!("· {}", format_bytes(self.transferred as f64, locale));
                if self.transfer_rate > 0 {
                    amount.push_str(&format!(
                        "\u{a0}·\u{a0}{}/s",
                        format_bytes(self.transfer_rate as f64, locale)
                    ));
                }
                line = line.child(div().text_color(muted).child(amount));
            }
            line
        });
        let mut parts = vec![
            v_flex()
                .w_full()
                .mt(px(9.))
                .children(stage)
                .child(progress_bar("overview-progress", self.progress, 100., cx))
                .into_any_element(),
        ];
        if self.cancellable {
            let label = if self.cancelling {
                t("jobs.cancelling")
            } else {
                t("common.cancel")
            };
            parts.push(
                hub_button("overview-cancel", ButtonKind::Gray, cx)
                    .icon(IconName::Close)
                    .loading(self.cancelling)
                    .disabled(self.cancelling)
                    .label(label)
                    .on_click(cx.listener(|this, _, _, cx| this.cancel_install(cx)))
                    .into_any_element(),
            );
        }
        parts
    }

    /// Version, then the actions for the installed build.
    fn version_view(&self, instance: &Instance, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let muted = cx.hub_theme().text_muted();
        let version = version_of(&instance.id, cx);
        let mut parts = Vec::new();
        match &version {
            Some(version) => {
                let suffix = if instance.channel == Some(BuildChannel::Experimental) {
                    let label = experimental_label(instance)
                        .map(SharedString::from)
                        .unwrap_or_else(|| t("instances.channel.experimental"));
                    let sha = indev_of(instance)
                        .and_then(|(_, _, sha)| sha)
                        .map(|sha| format!("\u{a0}@{}", short_sha(sha)))
                        .unwrap_or_default();
                    format!("({label}{sha})")
                } else {
                    format!("({})", self.os.as_str())
                };
                parts.push(div().child(format!("{version} {suffix}")).into_any_element());
            }
            None => parts.push(div().child(t("home.label.no_version_found")).into_any_element()),
        }
        parts.push(
            hub_button("overview-reload", ButtonKind::Blue, cx)
                .icon(IconName::RotateCw)
                .label(t("home.button.reload"))
                .on_click(cx.listener(|this, _, _, cx| this.load_instance_state(cx)))
                .into_any_element(),
        );
        let latest = self.latest_version();
        if version.is_none() {
            // empty instance: pick a build
            parts.push(
                hub_button("overview-install", ButtonKind::Green, cx)
                    .icon(IconName::Download)
                    .label(t("home.button.install"))
                    .on_click(cx.listener(|this, _, window, cx| this.open_picker(window, cx)))
                    .into_any_element(),
            );
        } else if let Some((_, _, built)) = indev_of(instance) {
            parts.push(self.launch_button(cx));
            let update_available = self.indev_latest_sha.as_deref().is_some_and(|head| Some(head) != built);
            let button = if update_available {
                hub_button("overview-update", ButtonKind::Green, cx)
                    .icon(IconName::RotateCw)
                    .label(t("home.button.update"))
            } else {
                hub_button("overview-rebuild", ButtonKind::Gray, cx)
                    .icon(IconName::Hammer)
                    .label(t("home.button.rebuild"))
            };
            parts.push(
                button
                    .on_click(cx.listener(|this, _, window, cx| this.rebuild_indev(window, cx)))
                    .into_any_element(),
            );
        } else if is_prerelease(instance) {
            parts.push(self.launch_button(cx));
            parts.push(
                hub_button("overview-change-build", ButtonKind::Gray, cx)
                    .icon(IconName::GitBranch)
                    .label(t("home.button.change_build"))
                    .on_click(cx.listener(|this, _, window, cx| this.open_picker(window, cx)))
                    .into_any_element(),
            );
        } else if latest.is_some() && latest != version.as_deref() {
            parts.push(self.launch_button(cx));
            parts.push(
                hub_button("overview-update", ButtonKind::Green, cx)
                    .icon(IconName::RotateCw)
                    .label(t("home.button.update"))
                    .on_click(cx.listener(|this, _, window, cx| this.update_stable(window, cx)))
                    .into_any_element(),
            );
            if game_update_needs_skins(version.as_deref(), latest) {
                parts.push(
                    div()
                        .id("overview-skin-note")
                        .text_color(rgb(RED_500))
                        .child(t("home.warn.skin_update"))
                        .test_support()
                        .into_any_element(),
                );
            }
        } else {
            parts.push(self.launch_button(cx));
            parts.push(
                hub_button("overview-redownload", ButtonKind::Gray, cx)
                    .icon(IconName::Download)
                    .label(t("home.button.redownload"))
                    .on_click(cx.listener(|this, _, window, cx| this.redownload_stable(window, cx)))
                    .into_any_element(),
            );
        }
        if let Some(running) = &self.running {
            // the install runs for another instance; say where its progress is
            parts.push(
                h_flex()
                    .gap_1()
                    .text_sm()
                    .text_color(muted)
                    .child(Spinner::new())
                    .child(t_args(
                        "jobs.installing_into",
                        &[("name", running.instance.name.clone().into())],
                    ))
                    .into_any_element(),
            );
        }
        parts
    }

    fn current_row(&self, instance: &Instance, cx: &mut Context<Self>) -> AnyElement {
        let mut parts = vec![label(t("home.label.current_version"))];
        if self.version_loading {
            parts.push(Skeleton::new().flex_1().into_any_element());
        } else if self.running.as_ref().is_some_and(|r| r.instance.id == instance.id) {
            parts.extend(self.progress_view(cx));
        } else {
            parts.extend(self.version_view(instance, cx));
        }
        h_flex()
            .w_full()
            .flex_wrap()
            .gap_4()
            .items_center()
            .children(parts)
            .into_any_element()
    }

    fn latest_row(&self, instance: &Instance, cx: &mut Context<Self>) -> AnyElement {
        let (muted, dark, error_color) = {
            let hub = cx.hub_theme();
            (hub.text_muted(), hub.is_dark(), hub.error_text())
        };
        let mut parts = Vec::new();
        if let Some((_, label_text, built)) = indev_of(instance) {
            parts.push(label(t("home.label.latest_experimental")));
            match &self.indev_latest_sha {
                None => parts.push(Skeleton::new().flex_1().into_any_element()),
                Some(sha) => {
                    parts.push(
                        div()
                            .child(format!("{label_text} @{}", short_sha(sha)))
                            .into_any_element(),
                    );
                    let note = if Some(sha.as_str()) != built {
                        let color = if dark { rgb(0xEAB308) } else { rgb(0xA16207) };
                        div().text_color(color).child(t("home.experimental.update_available"))
                    } else {
                        div().text_color(muted).child(t("home.experimental.up_to_date"))
                    };
                    parts.push(note.into_any_element());
                    parts.push(
                        hub_button("overview-check-updates", ButtonKind::Blue, cx)
                            .icon(IconName::RotateCw)
                            .label(t("home.button.check_updates"))
                            .on_click(cx.listener(|this, _, _, cx| this.check_indev_update(cx)))
                            .into_any_element(),
                    );
                }
            }
        } else {
            parts.push(label(t("home.label.latest_version")));
            if self.latest_failed {
                parts.push(
                    div()
                        .id("overview-fetch-error")
                        .font_weight(FontWeight::BOLD)
                        .text_color(error_color)
                        .child(t("common.fetch_error"))
                        .test_support()
                        .into_any_element(),
                );
                parts.push(
                    hub_button("overview-retry", ButtonKind::Blue, cx)
                        .icon(IconName::RotateCw)
                        .label(t("home.button.retry"))
                        .on_click(cx.listener(|this, _, window, cx| this.try_fetch_latest(window, cx)))
                        .into_any_element(),
                );
            } else if self.latest_loading {
                parts.push(Skeleton::new().flex_1().into_any_element());
            } else {
                parts.push(
                    div()
                        .children(self.latest_version().map(String::from))
                        .into_any_element(),
                );
                parts.push(
                    hub_button("overview-check-updates", ButtonKind::Blue, cx)
                        .icon(IconName::RotateCw)
                        .label(t("home.button.check_updates"))
                        .on_click(cx.listener(|this, _, window, cx| this.try_fetch_latest(window, cx)))
                        .into_any_element(),
                );
            }
        }
        h_flex()
            .w_full()
            .flex_wrap()
            .gap_4()
            .items_center()
            .children(parts)
            .into_any_element()
    }

    fn log_view(&self) -> AnyElement {
        div()
            .id("overview-build-log")
            .w_full()
            .max_h(px(224.))
            .overflow_y_scroll()
            .track_scroll(&self.log_scroll)
            .p(px(12.))
            .rounded(px(6.))
            .bg(gpui_kit::hsla(0., 0., 0., 0.35))
            .font_family("monospace")
            .text_size(px(11.5))
            .line_height(px(14.4))
            .children(self.build_log.iter().map(|line| div().w_full().child(line.clone())))
            .test_support()
            .into_any_element()
    }

    fn instance_card(&self, instance: &Instance, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let mut parts = vec![
            div().p_4().child(self.current_row(instance, cx)).into_any_element(),
            div().p_4().child(self.latest_row(instance, cx)).into_any_element(),
        ];
        let running_here = self.running.as_ref().is_some_and(|r| r.instance.id == instance.id);
        if (running_here || self.build_failed) && !self.build_log.is_empty() {
            parts.push(div().p_4().child(self.log_view()).into_any_element());
        }
        parts.push(divider(cx).into_any_element());
        let hint = if instance.channel == Some(BuildChannel::Experimental) {
            t("home.hint.experimental")
        } else {
            t("home.hint.first_start")
        };
        parts.push(
            v_flex()
                .p_4()
                .child(div().font_weight(FontWeight::BOLD).child(hint))
                .child(
                    h_flex()
                        .gap_1()
                        .child(label(t("home.label.current_os")))
                        .child(self.os.as_str()),
                )
                .into_any_element(),
        );
        parts
    }
}

fn label(text: SharedString) -> AnyElement {
    div()
        .flex_none()
        .whitespace_nowrap()
        .font_weight(FontWeight::BOLD)
        .child(text)
        .into_any_element()
}

impl Render for Overview {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let body = match current(cx) {
            None => vec![self.first_run(cx)],
            Some(instance) => self.instance_card(&instance, cx),
        };
        v_flex()
            .id("page-overview")
            .w_full()
            .gap_4()
            // room above the Hub update card
            .pb_24()
            .child(
                h_flex()
                    .w_full()
                    .justify_center()
                    .child(img("images/optk.png").w(px(372.)).h(px(128.))),
            )
            .child(card(cx).w_full().children(body))
            .test_support()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui_kit as gpui;
    use gpui_kit::{AppContext as _, TestAppContext, test::TestWindowExt as _};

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
        cx.update_window(handle.into(), |_, window, cx| {
            window.render_frame(cx);
            assert!(window.find("page-overview").visible());
            window.click("overview-first-install", cx);
        })
        .unwrap();
        cx.run_until_parked();
        cx.update_window(handle.into(), |_, window, cx| {
            window.render_frame(cx);
            assert!(window.find("build-picker").visible());
        })
        .unwrap();
    }

    /// Attaches an instance folder holding version.json and selects it.
    fn attach_game(cx: &mut TestAppContext, version: &str) -> Instance {
        let config = cx.update(|cx| backend(cx).paths.config_dir.clone());
        let base = config.parent().and_then(|p| p.parent()).unwrap().to_path_buf();
        let game = base.join("games").join("Game");
        std::fs::create_dir_all(&game).unwrap();
        std::fs::write(game.join("version.json"), format!(r#"{{"version":"{version}"}}"#)).unwrap();
        let store = cx.update(|cx| InstanceStore::global(cx));
        let attach = store.update(cx, |s, cx| s.attach(game.clone(), None, cx));
        let instance = wait_for(cx, attach).expect("attached");
        let read = store.update(cx, |s, cx| s.refresh_version(&instance.id, cx));
        wait_for(cx, read);
        instance
    }

    fn wait_for<T: 'static>(cx: &mut TestAppContext, future: impl Future<Output = T> + 'static) -> T {
        let slot = std::rc::Rc::new(std::cell::RefCell::new(None));
        let out = slot.clone();
        cx.update(|cx| {
            cx.spawn(async move |_| {
                *out.borrow_mut() = Some(future.await);
            })
            .detach()
        });
        cx.executor().allow_parking();
        for _ in 0..1000 {
            cx.run_until_parked();
            if slot.borrow().is_some() {
                break;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        slot.borrow_mut().take().expect("background work finished")
    }

    /// Waits until the overview has read the selected instance's version.
    fn settle(cx: &mut TestAppContext, overview: &Entity<Overview>) {
        cx.executor().allow_parking();
        for _ in 0..1000 {
            cx.run_until_parked();
            if overview.read_with(cx, |o, _| !o.version_loading && o.version_loaded_for.is_some()) {
                return;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        panic!("the version was not read");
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
        attach_game(cx, "0.6.0.83");
        settle(cx, &overview);
        overview.update(cx, |o, cx| o.set_latest(Some(release("0.7.0.0")), cx));
        cx.run_until_parked();
        cx.update_window(handle.into(), |_, window, cx| {
            window.render_frame(cx);
            assert!(window.find("overview-launch").visible());
            assert!(window.find("overview-update").visible());
            assert!(window.find("overview-skin-note").visible());
        })
        .unwrap();

        // the same release: redownload, no note
        overview.update(cx, |o, cx| o.set_latest(Some(release("0.6.0.83")), cx));
        cx.update_window(handle.into(), |_, window, cx| {
            window.render_frame(cx);
            assert!(window.find("overview-redownload").visible());
            assert!(window.try_find("overview-skin-note").is_none());
        })
        .unwrap();
    }

    #[gpui::test]
    fn a_failed_lookup_offers_a_retry(cx: &mut TestAppContext) {
        let (handle, overview) = open(cx);
        attach_game(cx, "0.6.0.83");
        settle(cx, &overview);
        overview.update(cx, |o, cx| o.set_latest(None, cx));
        cx.update_window(handle.into(), |_, window, cx| {
            window.render_frame(cx);
            assert!(window.find("overview-fetch-error").visible());
            assert!(window.find("overview-retry").visible());
        })
        .unwrap();
    }

    #[gpui::test]
    fn an_install_is_refused_while_the_instance_is_busy(cx: &mut TestAppContext) {
        let (handle, overview) = open(cx);
        let instance = attach_game(cx, "0.6.0.83");
        let other = cx.update(|cx| start_job(ActivityArea::Home, Some(&instance.id), false, cx));
        cx.update_window(handle.into(), |_, window, cx| {
            overview.update(cx, |o, cx| {
                o.install_release(Release::Stable, None, window, cx);
                assert!(!o.is_installing());
            });
        })
        .unwrap();
        cx.update(|cx| other.end(cx));
    }
}
