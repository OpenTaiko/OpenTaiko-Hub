//! Skins, characters and puchicharas of the selected instance.

use std::{collections::HashMap, future::Future, sync::Arc};

use gpui_kit::{
    AnyElement, AnyWindowHandle, App, AsyncApp, Context, Div, ElementId, FontWeight, InteractiveElement as _,
    IntoElement, ParentElement as _, Render, SharedString, Stateful, Styled as _, Subscription, Task,
    TestSupportExt as _, Window,
    assets::IconName,
    component::{Disableable as _, Icon, h_flex, v_flex},
    div, px, relative,
};
use hub_core::{
    Error, Instance,
    services::assets::{
        self as service, BulkEvent, BulkFn, BulkSummary, CatalogLoad, FailureNotice, InstallFailure, LocalAssets,
        PercentFn, VersionChip,
    },
};
use hub_model::assets::{AssetCatalog, AssetInfo, AssetType, LocalAsset};

use crate::{
    activity::{self, ActivityArea, ActivityState, Job},
    components::{
        ButtonKind, ChipState, Confirm, Toast, ToastKind, asset_status_cell::asset_status_cell, card, confirm,
        hub_button, progress_bar, push_toast, version_chip,
    },
    errors::describe,
    i18n::{t, t_args},
    instances::InstanceStore,
    runtime::{self, ProgressSender},
    state::backend,
    theme::{HubThemeExt as _, rgb},
};

/// Which assets the page lists.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AssetKind {
    Skins,
    Characters,
    Puchicharas,
}

impl AssetKind {
    /// Translation key of the tab label.
    pub fn label_key(self) -> &'static str {
        match self {
            AssetKind::Skins => "assets.tab.skins",
            AssetKind::Characters => "assets.tab.characters",
            AssetKind::Puchicharas => "assets.tab.puchicharas",
        }
    }

    /// The catalog type.
    pub fn asset_type(self) -> AssetType {
        match self {
            AssetKind::Skins => AssetType::Skins,
            AssetKind::Characters => AssetType::Characters,
            AssetKind::Puchicharas => AssetType::Puchicharas,
        }
    }
}

/// Column widths as parts of the table: asset, version, resolution, author, size, status.
const COLUMNS: [f32; 6] = [0.24, 0.13, 0.13, 0.17, 0.12, 0.21];

/// A bulk download in progress.
struct BulkRun {
    run: u64,
    job: Job,
    /// bar, 0 to 100
    percent: f64,
    cancel_requested: bool,
    /// folder being installed
    current: Option<String>,
}

/// An install or removal in the scanned instance.
#[derive(Clone)]
enum Landed {
    Installed(LocalAsset),
    /// folder name
    Removed(String),
}

/// One page for the three kinds; kept alive once opened so downloads go on.
pub struct AssetsPage {
    kind: AssetKind,
    latest_game: Option<String>,
    catalog: AssetCatalog,
    catalog_failed: bool,
    catalog_loading: bool,
    catalog_task: Option<Task<()>>,
    local: LocalAssets,
    scanning: bool,
    /// instance the installed versions belong to
    scanned_id: Option<String>,
    /// game version at that scan
    scanned_version: Option<String>,
    scan_task: Option<Task<()>>,
    /// changes during a scan, replayed over its result
    landed: Vec<(AssetType, Landed)>,
    /// install percent by type and folder
    progress: HashMap<AssetType, HashMap<String, f64>>,
    bulk: HashMap<AssetType, BulkRun>,
    next_run: u64,
    _instances: Option<Subscription>,
    #[cfg(test)]
    shown: Vec<(ToastKind, SharedString)>,
}

/// The selected instance.
fn active_instance(cx: &App) -> Option<Instance> {
    InstanceStore::try_global(cx).and_then(|store| store.read(cx).active().cloned())
}

/// The game version of an instance; None when unread or no build.
fn game_version(id: &str, cx: &App) -> Option<String> {
    InstanceStore::try_global(cx).and_then(|store| store.read(cx).version(id).map(String::from))
}

/// `dl.error.failed_abort` and the explained error.
fn failed_text(error: &Error) -> SharedString {
    format!("{}<br>{}", t("dl.error.failed_abort"), describe(error)).into()
}

/// The translated plural name of a type (`assets.type.*`).
fn type_name(asset_type: AssetType) -> String {
    t(&format!("assets.type.{}", asset_type.catalog_key().to_lowercase())).to_string()
}

fn chip_state_of(chip: VersionChip) -> ChipState {
    match chip {
        VersionChip::Fits => ChipState::Fits,
        VersionChip::UpdateGame => ChipState::UpdateGame,
        VersionChip::Incompatible => ChipState::Incompatible,
        VersionChip::Plain => ChipState::Neutral,
    }
}

fn row_id(part: &str, folder: &str) -> ElementId {
    SharedString::from(format!("asset-{part}-{folder}")).into()
}

fn cell(column: usize) -> Div {
    div().flex_none().w(relative(COLUMNS[column])).min_w_0().px_2().py_2()
}

impl AssetsPage {
    pub fn new(kind: AssetKind, _window: &mut Window, cx: &mut Context<Self>) -> Self {
        let mut page = Self::idle(kind, cx);
        // tests stay offline: they pass their catalog in
        if !cfg!(test) {
            page.load_catalog(cx);
        }
        page
    }

    /// The page before its catalog arrives; scans the selected instance.
    fn idle(kind: AssetKind, cx: &mut Context<Self>) -> Self {
        let instances = InstanceStore::try_global(cx).map(|store| {
            cx.observe(&store, |this: &mut Self, _, cx| {
                this.sync_instance(cx);
                cx.notify();
            })
        });
        let mut page = Self {
            kind,
            latest_game: None,
            catalog: AssetCatalog::default(),
            catalog_failed: false,
            catalog_loading: false,
            catalog_task: None,
            local: LocalAssets::default(),
            scanning: false,
            scanned_id: None,
            scanned_version: None,
            scan_task: None,
            landed: Vec::new(),
            progress: HashMap::new(),
            bulk: HashMap::new(),
            next_run: 0,
            _instances: instances,
            #[cfg(test)]
            shown: Vec::new(),
        };
        page.sync_instance(cx);
        page
    }

    pub fn kind(&self) -> AssetKind {
        self.kind
    }

    /// Shows another kind.
    pub fn set_kind(&mut self, kind: AssetKind, cx: &mut Context<Self>) {
        if self.kind != kind {
            self.kind = kind;
            cx.notify();
        }
    }

    /// The latest game release, when known: skins the instance lacks are marked while its
    /// game is behind them.
    pub fn set_latest_game_version(&mut self, version: Option<String>, cx: &mut Context<Self>) {
        if self.latest_game != version {
            self.latest_game = version;
            cx.notify();
        }
    }

    pub fn latest_game_version(&self) -> Option<&str> {
        self.latest_game.as_deref()
    }

    fn load_catalog(&mut self, cx: &mut Context<Self>) {
        self.catalog_failed = false;
        self.catalog_loading = true;
        let cache_dir = backend(cx).paths.cache_dir.clone();
        self.catalog_task = Some(runtime::spawn_on(
            cx,
            async move { service::load_catalog(&cache_dir).await },
            |this, loaded, cx| {
                let loaded = loaded.unwrap_or_else(|panic| CatalogLoad {
                    error: Some(Error::from(panic.to_string())),
                    ..CatalogLoad::default()
                });
                this.apply_catalog(loaded, cx);
            },
        ));
        cx.notify();
    }

    fn apply_catalog(&mut self, loaded: CatalogLoad, cx: &mut Context<Self>) {
        // an empty table would read as "everything is up to date"
        self.catalog_failed = loaded.failed();
        self.catalog_loading = false;
        self.catalog = loaded.catalog;
        cx.notify();
    }

    /// Rescans when another instance is selected or its game version changes.
    fn sync_instance(&mut self, cx: &mut Context<Self>) {
        let Some(instance) = active_instance(cx) else {
            return;
        };
        if service::is_blocked(&instance) {
            return;
        }
        let version = game_version(&instance.id, cx);
        if version.is_none() {
            // no build: nothing to list, scanned once one is installed
            self.scanned_id = None;
            self.scanned_version = None;
            self.local = LocalAssets::default();
            self.landed.clear();
            self.scanning = false;
            self.scan_task = None;
            return;
        }
        if self.scanned_id.as_deref() == Some(&instance.id) && self.scanned_version == version {
            return;
        }
        self.scanned_id = Some(instance.id.clone());
        self.scanned_version = version.clone();
        self.local = LocalAssets::default();
        self.scanning = true;
        self.landed.clear();
        let guard = backend(cx).guard.clone();
        let dir = instance.dir();
        let id = instance.id;
        // replaces the wait of a scan still running
        self.scan_task = Some(runtime::spawn_on(
            cx,
            async move { service::scan_all(&guard, &dir).await },
            move |this, found, cx| {
                let active =
                    active_instance(cx).is_some_and(|active| active.id == id) && game_version(&id, cx) == version;
                this.scanned(active, found.unwrap_or_default());
                cx.notify();
            },
        ));
    }

    /// Takes a scan's result; `active` when its instance is still selected at the same version.
    fn scanned(&mut self, active: bool, found: LocalAssets) {
        self.scanning = false;
        let landed = std::mem::take(&mut self.landed);
        if !active {
            // scanned again once selected
            self.scanned_id = None;
            self.scanned_version = None;
            return;
        }
        self.local = found;
        // the scan may have read the folders before these
        for (asset_type, change) in landed {
            self.apply(asset_type, change);
        }
    }

    fn apply(&mut self, asset_type: AssetType, change: Landed) {
        match change {
            Landed::Installed(local) => self.local.insert(asset_type, local),
            Landed::Removed(folder) => self.local.remove(asset_type, &folder),
        }
    }

    /// Records a change in the scanned instance, kept for the scan when one runs.
    fn land(&mut self, asset_type: AssetType, change: Landed) {
        if self.scanning {
            self.landed.push((asset_type, change.clone()));
        }
        self.apply(asset_type, change);
    }

    /// Shows a toast in `target` after the current update.
    fn show(
        &mut self,
        target: AnyWindowHandle,
        kind: ToastKind,
        message: SharedString,
        details: Option<String>,
        cx: &mut Context<Self>,
    ) {
        #[cfg(test)]
        self.shown.push((kind, message.clone()));
        let toast = match kind {
            ToastKind::Info => Toast::info(message),
            ToastKind::Success => Toast::success(message),
            ToastKind::Warning => Toast::warning(message),
            ToastKind::Error => Toast::error(message),
        };
        let toast = match details {
            Some(details) => toast.details(details),
            None => toast,
        };
        cx.defer(move |cx| {
            target.update(cx, |_, window, cx| push_toast(window, cx, toast)).ok();
        });
    }

    /// Said once before a run starts.
    fn can_write_into(&mut self, instance: &Instance, target: AnyWindowHandle, cx: &mut Context<Self>) -> bool {
        if service::is_blocked(instance) {
            self.show(
                target,
                ToastKind::Warning,
                t("assets.experimental.blocked_text"),
                None,
                cx,
            );
            return false;
        }
        // an install replaces the game's files, these included
        if ActivityState::global(cx).instance_in_use(&instance.id, false) {
            self.show(target, ToastKind::Warning, t("assets.error.instance_busy"), None, cx);
            return false;
        }
        true
    }

    /// Runs `work` under `job` with its reports fed to `on_report`, then `done`. The job
    /// ends even when the page is gone.
    fn spawn_job<P, T, F>(
        cx: &mut Context<Self>,
        job: Job,
        work: impl FnOnce(ProgressSender<P>) -> F,
        mut on_report: impl FnMut(&mut Self, P, &mut Context<Self>) + 'static,
        done: impl FnOnce(&mut Self, Result<T, String>, &mut Context<Self>) + 'static,
    ) where
        P: Send + 'static,
        T: Send + 'static,
        F: Future<Output = T> + Send + 'static,
    {
        let (tx, mut rx) = runtime::progress_channel();
        let handle = runtime::spawn_detached(work(tx));
        cx.spawn(async move |this, cx: &mut AsyncApp| {
            // every report comes before the outcome
            while let Some(first) = rx.recv().await {
                let mut batch = vec![first];
                while let Ok(next) = rx.try_recv() {
                    batch.push(next);
                }
                this.update(cx, |this, cx| {
                    for item in batch {
                        on_report(this, item, cx);
                    }
                    cx.notify();
                })
                .ok();
            }
            let output = handle.await.map_err(|error| {
                log::error!("background task failed: {error}");
                error.to_string()
            });
            cx.update(|cx| job.end(cx));
            this.update(cx, |this, cx| {
                done(this, output, cx);
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Row button: installs, after a confirmation when an older skin is replaced.
    fn request_install(&mut self, asset_type: AssetType, info: AssetInfo, window: &mut Window, cx: &mut Context<Self>) {
        let target = window.window_handle();
        let Some(instance) = active_instance(cx) else {
            return;
        };
        if !self.can_write_into(&instance, target, cx) {
            return;
        }
        // files the new version no longer has would be left behind
        if !service::replaces_skin(asset_type, &info, self.local.find(asset_type, &info)) {
            self.install(asset_type, info, instance, false, target, cx);
            return;
        }
        let name: hub_i18n::Arg = info.name.clone().into();
        let texts = Confirm {
            title: t_args("assets.update_skin.title", &[("name", name.clone())]),
            message: t_args("assets.update_skin.message", &[("name", name)]),
            confirm_label: t("asset_cell.button.update"),
            cancel_label: t("common.cancel"),
            danger: false,
        };
        let page = cx.entity().downgrade();
        confirm(window, cx, texts, move |_, cx| {
            let (info, instance) = (info.clone(), instance.clone());
            page.update(cx, |this, cx| {
                this.install(asset_type, info, instance, true, target, cx)
            })
            .ok();
        });
    }

    /// One asset under a job of its own.
    fn install(
        &mut self,
        asset_type: AssetType,
        info: AssetInfo,
        instance: Instance,
        replace: bool,
        target: AnyWindowHandle,
        cx: &mut Context<Self>,
    ) {
        let job = activity::start_job(ActivityArea::Home, Some(&instance.id), false, cx);
        let folder = info.folder.clone();
        self.progress.entry(asset_type).or_default().insert(folder.clone(), 0.0);
        cx.notify();
        let guard = backend(cx).guard.clone();
        let jobs = activity::jobs(cx);
        let job_id = job.id().to_string();
        let dir = instance.dir();
        let key = folder.clone();
        Self::spawn_job(
            cx,
            job,
            move |tx: ProgressSender<f64>| async move {
                let report: PercentFn = Arc::new(move |percent| {
                    tx.send(percent).ok();
                });
                service::install_asset(&guard, &jobs, Some(&job_id), &dir, asset_type, &info, replace, report).await
            },
            move |this, percent, _| {
                // late reports after the outcome are dropped
                if let Some(shown) = this.progress.get_mut(&asset_type).and_then(|rows| rows.get_mut(&key)) {
                    *shown = percent;
                }
            },
            move |this, outcome, cx| {
                if let Some(rows) = this.progress.get_mut(&asset_type) {
                    rows.remove(&folder);
                }
                this.installed(asset_type, &folder, &instance.id, outcome, target, cx);
            },
        );
    }

    fn installed(
        &mut self,
        asset_type: AssetType,
        folder: &str,
        instance_id: &str,
        outcome: Result<Result<LocalAsset, InstallFailure>, String>,
        target: AnyWindowHandle,
        cx: &mut Context<Self>,
    ) {
        let here = self.scanned_id.as_deref() == Some(instance_id);
        match outcome {
            Ok(Ok(local)) => {
                self.show(
                    target,
                    ToastKind::Success,
                    t("assets.success.download_complete"),
                    None,
                    cx,
                );
                if here {
                    self.land(asset_type, Landed::Installed(local));
                }
            }
            Ok(Err(failure)) => {
                // the old skin is gone: not downloaded
                if failure.old_removed && here {
                    self.land(asset_type, Landed::Removed(folder.to_string()));
                }
                if failure.is_cancelled() {
                    return;
                }
                let message = match failure.notice(asset_type) {
                    FailureNotice::ZipNotFound => t("assets.error.zip_not_found"),
                    FailureNotice::Refused => t("dl.error.failed_abort"),
                    FailureNotice::Failed => failed_text(&failure.error),
                };
                self.show(target, ToastKind::Error, message, Some(failure.error.to_string()), cx);
            }
            Err(panic) => {
                let message = failed_text(&Error::from(panic.clone()));
                self.show(target, ToastKind::Error, message, Some(panic), cx);
            }
        }
    }

    /// Bulk button: every entry missing or at another version; not for skins.
    fn bulk_download(&mut self, asset_type: AssetType, window: &mut Window, cx: &mut Context<Self>) {
        // skins are updated one at a time, each after a confirmation
        if asset_type == AssetType::Skins {
            return;
        }
        let target = window.window_handle();
        if self.scanning {
            let message = t_args("assets.error.scanning", &[("type", type_name(asset_type).into())]);
            self.show(target, ToastKind::Warning, message, None, cx);
            return;
        }
        if self.catalog_loading {
            return;
        }
        // without the catalog nothing is known to be missing
        if self.catalog_failed {
            self.show(target, ToastKind::Warning, t("common.fetch_error"), None, cx);
            return;
        }
        let todo = service::pending_assets(&self.catalog, &self.local, asset_type);
        if todo.is_empty() {
            let message = t_args(
                "assets.success.all_up_to_date",
                &[("type", type_name(asset_type).into())],
            );
            self.show(target, ToastKind::Success, message, None, cx);
            return;
        }
        let Some(instance) = active_instance(cx) else {
            return;
        };
        if !self.can_write_into(&instance, target, cx) {
            return;
        }
        let job = activity::start_job(ActivityArea::Home, Some(&instance.id), false, cx);
        self.next_run += 1;
        let run = self.next_run;
        self.bulk.insert(
            asset_type,
            BulkRun {
                run,
                job: job.clone(),
                percent: 0.0,
                cancel_requested: false,
                current: None,
            },
        );
        cx.notify();
        let guard = backend(cx).guard.clone();
        let jobs = activity::jobs(cx);
        let job_id = job.id().to_string();
        let dir = instance.dir();
        let instance_id = instance.id;
        Self::spawn_job(
            cx,
            job,
            move |tx: ProgressSender<BulkEvent>| async move {
                let report: BulkFn = Arc::new(move |event| {
                    tx.send(event).ok();
                });
                service::bulk_download(&guard, &jobs, &job_id, &dir, asset_type, &todo, report).await
            },
            move |this, event, _| this.bulk_event(asset_type, run, &instance_id, event),
            move |this, outcome, cx| this.bulk_done(asset_type, run, outcome, target, cx),
        );
    }

    fn bulk_event(&mut self, asset_type: AssetType, run: u64, instance_id: &str, event: BulkEvent) {
        let Some(bulk) = self.bulk.get_mut(&asset_type).filter(|b| b.run == run) else {
            return;
        };
        let rows = self.progress.entry(asset_type).or_default();
        match event {
            BulkEvent::Progress { folder, percent } => {
                rows.insert(folder.clone(), percent);
                bulk.current = Some(folder);
            }
            BulkEvent::Installed(local) => {
                rows.remove(&local.folder_name);
                bulk.current = None;
                if self.scanned_id.as_deref() == Some(instance_id) {
                    self.land(asset_type, Landed::Installed(local));
                }
            }
            BulkEvent::Failed { folder, .. } => {
                rows.remove(&folder);
                bulk.current = None;
            }
            BulkEvent::Count { finished, total } => {
                bulk.percent = if total == 0 {
                    0.0
                } else {
                    100.0 * finished as f64 / total as f64
                };
            }
        }
    }

    fn bulk_done(
        &mut self,
        asset_type: AssetType,
        run: u64,
        outcome: Result<hub_core::Result<BulkSummary>, String>,
        target: AnyWindowHandle,
        cx: &mut Context<Self>,
    ) {
        if !self.bulk.get(&asset_type).is_some_and(|b| b.run == run) {
            return;
        }
        let Some(bulk) = self.bulk.remove(&asset_type) else {
            return;
        };
        if let (Some(folder), Some(rows)) = (&bulk.current, self.progress.get_mut(&asset_type)) {
            rows.remove(folder);
        }
        match outcome {
            Ok(Ok(summary)) => {
                // one summary instead of a toast per asset
                let summary = BulkSummary {
                    cancelled: summary.cancelled || bulk.cancel_requested,
                    ..summary
                };
                let key = summary.notice_key();
                let kind = match key {
                    "bulk.cancelled" => ToastKind::Warning,
                    "bulk.failed" => ToastKind::Error,
                    _ => ToastKind::Success,
                };
                let message = t_args(
                    key,
                    &[
                        ("count", summary.done.into()),
                        ("total", summary.total.into()),
                        ("failed", summary.failed.into()),
                    ],
                );
                self.show(target, kind, message, None, cx);
            }
            Ok(Err(error)) => log::error!("Bulk download refused: {error}"),
            Err(panic) => {
                let message = failed_text(&Error::from(panic.clone()));
                self.show(target, ToastKind::Error, message, Some(panic), cx);
            }
        }
    }

    /// Asks the bulk run to stop; it says so until the run returns.
    fn cancel_bulk(&mut self, asset_type: AssetType, cx: &mut Context<Self>) {
        if let Some(bulk) = self.bulk.get_mut(&asset_type) {
            bulk.cancel_requested = true;
            bulk.job.cancel();
            cx.notify();
        }
    }

    fn blocked_card(cx: &App) -> AnyElement {
        card(cx)
            .id("assets-blocked")
            .w_full()
            .child(
                v_flex()
                    .p_6()
                    .gap_3()
                    .items_center()
                    .text_center()
                    .child(Icon::new(IconName::FlaskConical).size(px(24.)))
                    .child(
                        div()
                            .font_weight(FontWeight::BOLD)
                            .child(t("assets.experimental.blocked_title")),
                    )
                    .child(
                        div()
                            .text_color(cx.hub_theme().text_muted())
                            .child(t("assets.experimental.blocked_text")),
                    ),
            )
            .test_support()
            .into_any_element()
    }

    fn fetch_error_bar(cx: &mut Context<Self>) -> AnyElement {
        card(cx)
            .id("assets-fetch-error")
            .w_full()
            .p_3()
            .mb_2()
            .flex()
            .flex_row()
            .flex_wrap()
            .items_center()
            .gap_3()
            // tailwind red 500
            .child(Icon::new(IconName::TriangleAlert).text_color(rgb(0xFB2C36)))
            .child(
                div()
                    .flex_1()
                    .font_weight(FontWeight::BOLD)
                    .child(t("common.fetch_error")),
            )
            .child(
                hub_button("assets-retry", ButtonKind::Blue, cx)
                    .icon(IconName::RefreshCw)
                    .label(t("common.retry"))
                    .on_click(cx.listener(|this, _, _, cx| this.load_catalog(cx))),
            )
            .test_support()
            .into_any_element()
    }

    /// Bulk bar with its Cancel button, or the bulk button.
    fn bulk_control(&self, asset_type: AssetType, cx: &mut Context<Self>) -> Option<AnyElement> {
        if let Some(bulk) = self.bulk.get(&asset_type) {
            let requested = bulk.cancel_requested;
            let tip = if requested {
                t("jobs.cancelling")
            } else {
                t("common.cancel")
            };
            let bar = progress_bar("assets-bulk-progress", Some(bulk.percent as f32), 100., cx);
            return Some(
                h_flex()
                    .w_full()
                    .gap_2()
                    .items_center()
                    .child(div().flex_1().min_w_0().child(bar))
                    .child(
                        hub_button("assets-bulk-cancel", ButtonKind::Gray, cx)
                            .icon(IconName::Close)
                            .loading(requested)
                            .disabled(requested)
                            .tooltip(tip)
                            .on_click(cx.listener(move |this, _, _, cx| this.cancel_bulk(asset_type, cx))),
                    )
                    .into_any_element(),
            );
        }
        if asset_type == AssetType::Skins {
            return None;
        }
        Some(
            hub_button("assets-bulk", ButtonKind::Green, cx)
                .icon(IconName::Download)
                .label(t("assets.button.bulk_download"))
                .disabled(self.catalog_loading)
                .on_click(cx.listener(move |this, _, window, cx| this.bulk_download(asset_type, window, cx)))
                .into_any_element(),
        )
    }

    fn table(&self, asset_type: AssetType, game_version: Option<&str>, cx: &mut Context<Self>) -> Stateful<Div> {
        let line = cx.hub_theme().row_line();
        let row = || h_flex().w_full().items_center().border_b_1().border_color(line);
        let titles = ["asset", "version", "resolution", "author", "size", "status"];
        let head = row().font_weight(FontWeight::BOLD).children(
            titles
                .iter()
                .enumerate()
                .map(|(column, title)| cell(column).child(t(&format!("assets.col.{title}")))),
        );
        let tools = row()
            .children((0..5).map(cell))
            .child(cell(5).children(self.bulk_control(asset_type, cx)));

        let locale = hub_i18n::locale();
        let rows: Vec<AnyElement> = self
            .catalog
            .list(asset_type)
            .iter()
            .map(|info| {
                let folder = info.folder.as_str();
                let status = service::row_status(
                    asset_type,
                    info,
                    self.local.find(asset_type, info),
                    self.scanning,
                    game_version,
                    self.latest_game.as_deref(),
                );
                let progress = self
                    .progress
                    .get(&asset_type)
                    .and_then(|rows| rows.get(folder))
                    .copied();
                // entry looked up on click
                let on_click = {
                    let folder = SharedString::from(folder.to_string());
                    cx.listener(move |this, _, window, cx| {
                        let info = this
                            .catalog
                            .list(asset_type)
                            .iter()
                            .find(|i| i.folder == folder.as_ref())
                            .cloned();
                        if let Some(info) = info {
                            this.request_install(asset_type, info, window, cx);
                        }
                    })
                };
                row()
                    .id(row_id("row", folder))
                    .hover(move |style| style.bg(line))
                    .child(cell(0).child(info.name.clone()))
                    .child(cell(1).child(version_chip(
                        row_id("version", folder),
                        info.version.clone(),
                        chip_state_of(status.chip),
                        cx,
                    )))
                    .child(cell(2).child(info.resolution.clone().unwrap_or_default()))
                    .child(cell(3).child(info.creator.clone().unwrap_or_default()))
                    .child(cell(4).child(hub_model::format::format_size(info.size, locale)))
                    .child(cell(5).child(asset_status_cell(folder, &status, progress, on_click, cx)))
                    .test_support()
                    .into_any_element()
            })
            .collect();

        v_flex()
            .id("assets-table")
            .w_full()
            .text_sm()
            .child(head)
            .child(tools)
            .children(rows)
    }
}

impl Render for AssetsPage {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (blocked, game_version) = InstanceStore::try_global(cx)
            .and_then(|store| {
                let store = store.read(cx);
                let active = store.active()?;
                Some((service::is_blocked(active), store.version(&active.id).map(String::from)))
            })
            .unwrap_or_default();
        let asset_type = self.kind.asset_type();
        let page = v_flex().id("page-assets").w_full();
        if blocked {
            return page.child(Self::blocked_card(cx)).test_support();
        }
        let error_bar = self.catalog_failed.then(|| Self::fetch_error_bar(cx));
        page.children(error_bar)
            .child(self.table(asset_type, game_version.as_deref(), cx))
            .test_support()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::{await_in, wait_until};
    use gpui_kit as gpui;
    use gpui_kit::{AppContext as _, Entity, TestAppContext, WindowHandle, component::Root, test::TestWindowExt as _};
    use hub_core::BuildChannel;

    fn entry(folder: &str, version: &str, files: &[&str]) -> AssetInfo {
        AssetInfo {
            name: format!("{folder} name"),
            folder: folder.into(),
            folder_path: None,
            version: version.into(),
            resolution: Some("1080p".into()),
            creator: Some("someone".into()),
            preview_image: None,
            size: 1.0,
            files_path: files.iter().map(|f| f.to_string()).collect(),
        }
    }

    /// B's file leaves its folder: refused before any request, so tests stay offline.
    fn fixture() -> CatalogLoad {
        let catalog = AssetCatalog {
            skins: vec![entry("Skin", "0.7.0.0", &[])],
            characters: vec![
                entry("A", "1", &["Characters\\A\\a.png"]),
                entry("B", "1", &["Characters\\..\\x.dll"]),
            ],
            ..Default::default()
        };
        CatalogLoad {
            catalog,
            ..CatalogLoad::default()
        }
    }

    fn open(cx: &mut TestAppContext, kind: AssetKind) -> (WindowHandle<Root>, Entity<AssetsPage>) {
        crate::test_support::open_window(cx, |window, cx| {
            cx.new(|cx| {
                let mut page = AssetsPage::new(kind, window, cx);
                page.apply_catalog(fixture(), cx);
                page
            })
        })
    }

    fn render(cx: &mut TestAppContext, handle: WindowHandle<Root>, check: impl FnOnce(&mut Window, &mut App)) {
        cx.update_window(handle.into(), |_, window, cx| {
            window.render_frame(cx);
            check(window, cx);
        })
        .unwrap();
    }

    fn idle(cx: &mut TestAppContext) -> bool {
        cx.update(|cx| ActivityState::global(cx).is_idle())
    }

    fn last_shown(cx: &mut TestAppContext, page: &Entity<AssetsPage>) -> Option<(ToastKind, SharedString)> {
        page.read_with(cx, |page, _| page.shown.last().cloned())
    }

    /// Character A at the catalog's version and an older skin.
    fn game_files() -> tempfile::TempDir {
        let game = tempfile::tempdir().unwrap();
        let chara = game.path().join("Global").join("Characters").join("A");
        std::fs::create_dir_all(&chara).unwrap();
        std::fs::write(chara.join("CharaConfig.txt"), "CharaVersion=1").unwrap();
        let skin = game.path().join("System").join("Skin");
        std::fs::create_dir_all(&skin).unwrap();
        std::fs::write(skin.join("SkinConfig.ini"), "SkinVersion=0.6.0.0").unwrap();
        game
    }

    /// Writes or removes the game version, then has the store read it.
    fn set_build(cx: &mut TestAppContext, game: &tempfile::TempDir, id: &str, version: Option<&str>) {
        let file = game.path().join("version.json");
        match version {
            Some(version) => std::fs::write(&file, format!(r#"{{"version":"{version}"}}"#)).unwrap(),
            None => std::fs::remove_file(&file).unwrap(),
        }
        let store = cx.update(|cx| InstanceStore::global(cx));
        let read = store.update(cx, |store, cx| store.refresh_version(id, cx));
        assert_eq!(await_in(cx, read).as_deref(), version);
        cx.run_until_parked();
    }

    fn scanned(cx: &mut TestAppContext, page: &Entity<AssetsPage>, id: &str) -> bool {
        page.read_with(cx, |p, _| p.scanned_id.as_deref() == Some(id) && !p.scanning)
    }

    /// The game files above in an instance with no build, selected.
    fn attach_bare(cx: &mut TestAppContext, game: &tempfile::TempDir) -> Instance {
        let store = cx.update(|cx| InstanceStore::global(cx));
        let dir = game.path().to_path_buf();
        let attach = store.update(cx, |store, cx| store.attach(dir, None, cx));
        await_in(cx, attach).expect("attached")
    }

    /// An instance with a build and the game files above, scanned.
    fn with_instance(
        cx: &mut TestAppContext,
        kind: AssetKind,
    ) -> (tempfile::TempDir, WindowHandle<Root>, Entity<AssetsPage>, Instance) {
        let game = game_files();
        let (handle, page) = open(cx, kind);
        let instance = attach_bare(cx, &game);
        set_build(cx, &game, &instance.id, Some("0.6.0.0"));
        let id = instance.id.clone();
        wait_until(cx, |cx| scanned(cx, &page, &id));
        (game, handle, page, instance)
    }

    #[gpui::test]
    fn scans_once_a_build_is_installed(cx: &mut TestAppContext) {
        let game = game_files();
        let (_handle, page) = open(cx, AssetKind::Characters);
        let instance = attach_bare(cx, &game);
        let id = instance.id.clone();
        cx.run_until_parked();
        // no build: not scanned
        page.read_with(cx, |p, _| {
            assert!(p.scanned_id.is_none() && !p.scanning);
            assert!(p.local.of(AssetType::Characters).is_empty());
        });

        set_build(cx, &game, &id, Some("0.6.0.0"));
        wait_until(cx, |cx| scanned(cx, &page, &id));
        page.read_with(cx, |p, _| assert!(p.local.of(AssetType::Characters).contains_key("A")));

        // a new build replaces the bundled assets: scanned again
        std::fs::remove_dir_all(game.path().join("Global").join("Characters").join("A")).unwrap();
        set_build(cx, &game, &id, Some("0.7.0.0"));
        wait_until(cx, |cx| scanned(cx, &page, &id));
        page.read_with(cx, |p, _| {
            assert_eq!(p.scanned_version.as_deref(), Some("0.7.0.0"));
            assert!(p.local.of(AssetType::Characters).is_empty());
        });

        // build removed: cleared
        set_build(cx, &game, &id, None);
        page.read_with(cx, |p, _| {
            assert!(p.scanned_id.is_none() && p.scanned_version.is_none() && !p.scanning);
        });
    }

    #[gpui::test]
    fn lists_the_catalog_of_each_kind(cx: &mut TestAppContext) {
        let (handle, page) = open(cx, AssetKind::Characters);
        render(cx, handle, |window, _| {
            assert!(window.find("page-assets").visible());
            assert!(window.find("asset-row-A").visible());
            // no instance: nothing installed
            assert!(window.find("asset-download-A").visible());
            assert!(window.find("assets-bulk").visible());
            assert!(window.try_find("assets-fetch-error").is_none());
        });

        page.update(cx, |page, cx| page.set_kind(AssetKind::Skins, cx));
        render(cx, handle, |window, _| {
            assert!(window.find("asset-row-Skin").visible());
            assert!(window.try_find("asset-row-A").is_none());
            assert!(window.try_find("assets-bulk").is_none());
        });

        // a failed catalog says so, and a bulk run has nothing to go by
        page.update(cx, |page, cx| {
            page.set_kind(AssetKind::Characters, cx);
            let failed = CatalogLoad {
                error: Some(Error::from("offline")),
                ..CatalogLoad::default()
            };
            page.apply_catalog(failed, cx);
        });
        render(cx, handle, |window, cx| {
            assert!(window.find("assets-fetch-error").visible());
            assert!(window.find("assets-retry").visible());
            assert!(window.try_find("asset-row-A").is_none());
            window.click("assets-bulk", cx);
        });
        assert_eq!(
            last_shown(cx, &page),
            Some((ToastKind::Warning, t("common.fetch_error")))
        );
        assert!(idle(cx));
    }

    #[gpui::test]
    fn bulk_waits_for_the_catalog(cx: &mut TestAppContext) {
        let (handle, page) = open(cx, AssetKind::Characters);
        page.update(cx, |page, cx| {
            page.catalog = AssetCatalog::default();
            page.catalog_loading = true;
            cx.notify();
        });
        render(cx, handle, |window, cx| window.click("assets-bulk", cx));
        cx.update_window(handle.into(), |_, window, cx| {
            page.update(cx, |page, cx| page.bulk_download(AssetType::Characters, window, cx));
        })
        .unwrap();
        // nothing is known to be up to date yet
        page.read_with(cx, |page, _| assert!(page.shown.is_empty()));
        page.update(cx, |page, cx| page.apply_catalog(fixture(), cx));
        page.read_with(cx, |page, _| assert!(!page.catalog_loading));
    }

    #[gpui::test]
    fn changes_during_a_scan_outlive_its_result(cx: &mut TestAppContext) {
        let (_game, _handle, page, _) = with_instance(cx, AssetKind::Characters);
        page.update(cx, |page, _| {
            let a = page.local.of(AssetType::Characters)["A"].clone();
            let b = LocalAsset {
                folder_name: "B".into(),
                ..a.clone()
            };
            page.scanning = true;
            page.land(AssetType::Characters, Landed::Installed(b));
            page.land(AssetType::Characters, Landed::Removed("A".into()));
            // read before both changes
            let mut found = LocalAssets::default();
            found.insert(AssetType::Characters, a);
            page.scanned(true, found);
            let local = page.local.of(AssetType::Characters);
            assert!(local.contains_key("B") && !local.contains_key("A"));
            assert!(page.landed.is_empty());
        });
    }

    #[gpui::test]
    fn scans_then_reports_a_refused_install(cx: &mut TestAppContext) {
        let (_game, handle, page, _) = with_instance(cx, AssetKind::Characters);
        render(cx, handle, |window, cx| {
            assert!(window.find("asset-redownload-A").visible());
            assert!(window.find("asset-download-B").visible());
            window.click("asset-download-B", cx);
        });
        page.read_with(cx, |page, _| {
            assert!(page.progress[&AssetType::Characters].contains_key("B"));
        });
        wait_until(cx, |cx| idle(cx) && page.read_with(cx, |p, _| !p.shown.is_empty()));
        let (kind, message) = last_shown(cx, &page).unwrap();
        assert_eq!(kind, ToastKind::Error);
        assert!(message.starts_with(t("dl.error.failed_abort").as_ref()));
        page.read_with(cx, |page, _| {
            assert!(page.progress[&AssetType::Characters].is_empty());
            assert!(page.local.of(AssetType::Characters).get("B").is_none());
            assert!(page.local.of(AssetType::Characters).get("A").is_some());
        });
    }

    #[gpui::test]
    fn bulk_download_takes_what_is_missing(cx: &mut TestAppContext) {
        let (_game, handle, page, _) = with_instance(cx, AssetKind::Characters);
        render(cx, handle, |window, cx| window.click("assets-bulk", cx));
        render(cx, handle, |window, _| {
            assert!(window.find("assets-bulk-cancel").visible());
            assert!(window.try_find("assets-bulk").is_none());
        });
        wait_until(cx, |cx| idle(cx) && page.read_with(cx, |p, _| p.bulk.is_empty()));
        // only B was missing, and it is refused
        let failed = t_args(
            "bulk.failed",
            &[
                ("count", 0usize.into()),
                ("total", 1usize.into()),
                ("failed", 1usize.into()),
            ],
        );
        assert_eq!(last_shown(cx, &page), Some((ToastKind::Error, failed)));
        render(cx, handle, |window, _| {
            assert!(window.find("assets-bulk").visible());
        });
    }

    #[gpui::test]
    fn a_skin_update_asks_first(cx: &mut TestAppContext) {
        let (game, handle, page, _) = with_instance(cx, AssetKind::Skins);
        render(cx, handle, |window, cx| {
            assert!(window.try_find("assets-bulk").is_none());
            window.click("asset-update-Skin", cx);
        });
        render(cx, handle, |window, cx| {
            assert!(window.find("dialog").visible());
            window.click("dialog-cancel", cx);
        });
        cx.run_until_parked();
        assert!(idle(cx));
        page.read_with(cx, |page, _| {
            assert!(page.progress.get(&AssetType::Skins).is_none_or(|rows| rows.is_empty()));
            assert!(page.shown.is_empty());
        });
        assert!(game.path().join("System").join("Skin").join("SkinConfig.ini").exists());
    }

    #[gpui::test]
    fn experimental_instances_are_blocked(cx: &mut TestAppContext) {
        let (_game, handle, _page, instance) = with_instance(cx, AssetKind::Characters);
        let store = cx.update(|cx| InstanceStore::global(cx));
        let update = store.update(cx, |store, cx| {
            store.update(&instance.id, |i| i.channel = Some(BuildChannel::Experimental), cx)
        });
        await_in(cx, update).unwrap();
        render(cx, handle, |window, _| {
            assert!(window.find("assets-blocked").visible());
            assert!(window.try_find("assets-table").is_none());
        });
    }
}
