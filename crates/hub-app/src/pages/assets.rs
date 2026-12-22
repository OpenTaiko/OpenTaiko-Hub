//! Skins, characters and puchicharas of the selected instance.

use std::{collections::HashMap, future::Future, ops::Range};

use gpui_kit::{
    AnyElement, App, AsyncApp, Context, Div, FontWeight, InteractiveElement as _, IntoElement, ListSizingBehavior,
    ParentElement as _, Render, ScrollStrategy, SharedString, Stateful, StatefulInteractiveElement as _, Styled as _,
    Subscription, Task, TestSupportExt as _, UniformListScrollHandle, Window,
    assets::IconName,
    component::{Disableable as _, Icon, h_flex, scroll::ScrollableElement as _, v_flex},
    div, px, relative, uniform_list,
};
use hub_core::{
    Error, Instance,
    services::assets::{self as service, BulkEvent, BulkSummary, FailureNotice, InstallFailure, LocalAssets},
};
use hub_model::assets::{AssetCatalog, AssetInfo, AssetType, LocalAsset};

#[cfg(test)]
use crate::components::toast::ToastKind;
use crate::{
    activity::{ActivityArea, ActivityState, Job, start_job},
    components::{
        ButtonKind, Confirm, Toast,
        asset_status_cell::{asset_status_cell, part_id},
        card, confirm, fetch_error, hub_button, icon_button, progress_bar, show_toast, table_card, table_header,
        table_row, tip, version_chip,
    },
    errors::describe,
    i18n::{t, t_args},
    instances::InstanceStore,
    runtime::{self, ReportFn, TaskPanicked, run_with_reports},
    state::backend,
    theme::HubThemeExt as _,
};

/// Column widths as parts of the table: asset, version, resolution, author, size, status.
const COLUMNS: [f32; 6] = [0.24, 0.13, 0.13, 0.17, 0.12, 0.21];

/// Room for the installed version above its button.
const ROW_HEIGHT: f32 = 78.;

struct BulkRun {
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
    kind: AssetType,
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
    scroll: UniformListScrollHandle,
    _instances: Subscription,
    #[cfg(test)]
    shown: Vec<(ToastKind, SharedString)>,
}

/// `dl.error.failed_abort` and the explained error.
fn failed_text(error: &Error) -> SharedString {
    format!("{}<br>{}", t("dl.error.failed_abort"), describe(error)).into()
}

fn panic_toast(panic: TaskPanicked) -> Toast {
    let error = Error::from(panic);
    Toast::error(failed_text(&error)).details(error.to_string())
}

/// The translated plural name of a type (`assets.type.*`).
fn type_name(asset_type: AssetType) -> String {
    t(&format!("assets.type.{}", asset_type.catalog_key().to_lowercase())).to_string()
}

fn cell(column: usize) -> Div {
    div().flex_none().w(relative(COLUMNS[column])).min_w_0().px_2().py_2()
}

/// Text cut at the cell's end, whole in its tooltip.
fn cut_text(part: &str, folder: &str, text: &str) -> Stateful<Div> {
    let text = SharedString::from(text.to_string());
    div()
        .id(part_id(part, folder))
        .truncate()
        .child(text.clone())
        .tooltip(tip(text))
}

impl AssetsPage {
    pub fn new(kind: AssetType, _window: &mut Window, cx: &mut Context<Self>) -> Self {
        let mut page = Self::idle(kind, cx);
        // tests stay offline: they pass their catalog in
        if !cfg!(test) {
            page.load_catalog(cx);
        }
        page
    }

    /// The page before its catalog arrives; scans the selected instance.
    fn idle(kind: AssetType, cx: &mut Context<Self>) -> Self {
        let instances = cx.observe(&InstanceStore::global(cx), |this: &mut Self, _, cx| {
            this.sync_instance(cx);
            cx.notify();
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
            scroll: UniformListScrollHandle::new(),
            _instances: instances,
            #[cfg(test)]
            shown: Vec::new(),
        };
        page.sync_instance(cx);
        page
    }

    pub fn set_kind(&mut self, kind: AssetType, cx: &mut Context<Self>) {
        if self.kind != kind {
            self.kind = kind;
            self.scroll.scroll_to_item(0, ScrollStrategy::Top);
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

    #[cfg(test)]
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
                this.apply_catalog(runtime::settled(loaded), cx);
            },
        ));
        cx.notify();
    }

    fn apply_catalog(&mut self, loaded: hub_core::Result<AssetCatalog>, cx: &mut Context<Self>) {
        // an empty table would read as "everything is up to date"
        self.catalog_failed = loaded.is_err();
        self.catalog_loading = false;
        self.catalog = loaded
            .inspect_err(|error| log::error!("Failed to fetch the asset catalog: {error}"))
            .unwrap_or_default();
        cx.notify();
    }

    #[cfg(test)]
    pub(crate) fn set_catalog(&mut self, catalog: AssetCatalog, cx: &mut Context<Self>) {
        self.apply_catalog(Ok(catalog), cx);
    }

    /// Rescans when another instance is selected or its game version changes.
    fn sync_instance(&mut self, cx: &mut Context<Self>) {
        let Some(instance) = InstanceStore::active_instance(cx) else {
            return;
        };
        if service::is_blocked(&instance) {
            return;
        }
        let version = InstanceStore::version_of(&instance.id, cx);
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
                let active = InstanceStore::active_instance(cx).is_some_and(|active| active.id == id)
                    && InstanceStore::version_of(&id, cx) == version;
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

    fn show(&mut self, toast: Toast, cx: &mut Context<Self>) {
        #[cfg(test)]
        self.shown.push((toast.kind, toast.message.clone()));
        show_toast(cx, toast);
    }

    /// Said once before a run starts.
    fn can_write_into(&mut self, instance: &Instance, cx: &mut Context<Self>) -> bool {
        if service::is_blocked(instance) {
            self.show(Toast::warning(t("assets.experimental.blocked_text")), cx);
            return false;
        }
        // an install replaces the game's files, these included
        if ActivityState::global(cx).instance_in_use(&instance.id, false) {
            self.show(Toast::warning(t("assets.error.instance_busy")), cx);
            return false;
        }
        true
    }

    /// Runs `work` under `job`, then `done`; the job ends even when the page is gone.
    fn spawn_job<P, T, F>(
        cx: &mut Context<Self>,
        job: Job,
        work: impl FnOnce(ReportFn<P>) -> F + 'static,
        on_report: impl FnMut(&mut Self, P, &mut Context<Self>) + 'static,
        done: impl FnOnce(&mut Self, Result<T, TaskPanicked>, &mut Context<Self>) + 'static,
    ) where
        P: Send + 'static,
        T: Send + 'static,
        F: Future<Output = T> + Send + 'static,
    {
        cx.spawn(async move |this, cx: &mut AsyncApp| {
            let output = run_with_reports(&this, cx, work, on_report).await;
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
        let Some(instance) = InstanceStore::active_instance(cx) else {
            return;
        };
        if !self.can_write_into(&instance, cx) {
            return;
        }
        // files the new version no longer has would be left behind
        if !service::replaces_skin(asset_type, &info, self.local.find(asset_type, &info)) {
            self.install(asset_type, info, instance, false, cx);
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
            page.update(cx, |this, cx| this.install(asset_type, info, instance, true, cx))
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
        cx: &mut Context<Self>,
    ) {
        let job = start_job(ActivityArea::Home, Some(&instance.id), false, cx);
        let folder = info.folder.clone();
        self.progress.entry(asset_type).or_default().insert(folder.clone(), 0.0);
        cx.notify();
        let guard = backend(cx).guard.clone();
        let jobs = backend(cx).jobs.clone();
        let job_id = job.id().to_string();
        let dir = instance.dir();
        let key = folder.clone();
        Self::spawn_job(
            cx,
            job,
            move |report| async move {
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
                this.installed(asset_type, &folder, &instance.id, outcome, cx);
            },
        );
    }

    fn installed(
        &mut self,
        asset_type: AssetType,
        folder: &str,
        instance_id: &str,
        outcome: Result<Result<LocalAsset, InstallFailure>, TaskPanicked>,
        cx: &mut Context<Self>,
    ) {
        let here = self.scanned_id.as_deref() == Some(instance_id);
        match outcome {
            Ok(Ok(local)) => {
                self.show(Toast::success(t("assets.success.download_complete")), cx);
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
                self.show(Toast::error(message).details(failure.error.to_string()), cx);
            }
            Err(panic) => {
                self.show(panic_toast(panic), cx);
            }
        }
    }

    /// Bulk button: every entry missing or at another version; not for skins.
    fn bulk_download(&mut self, asset_type: AssetType, cx: &mut Context<Self>) {
        // skins are updated one at a time, each after a confirmation
        if asset_type == AssetType::Skins {
            return;
        }
        if self.scanning {
            let message = t_args("assets.error.scanning", &[("type", type_name(asset_type).into())]);
            self.show(Toast::warning(message), cx);
            return;
        }
        // a second click before the button is gone
        if self.catalog_loading || self.bulk.contains_key(&asset_type) {
            return;
        }
        // without the catalog nothing is known to be missing
        if self.catalog_failed {
            self.show(Toast::warning(t("common.fetch_error")), cx);
            return;
        }
        let todo = service::pending_assets(&self.catalog, &self.local, asset_type);
        if todo.is_empty() {
            let message = t_args(
                "assets.success.all_up_to_date",
                &[("type", type_name(asset_type).into())],
            );
            self.show(Toast::success(message), cx);
            return;
        }
        let Some(instance) = InstanceStore::active_instance(cx) else {
            return;
        };
        if !self.can_write_into(&instance, cx) {
            return;
        }
        let job = start_job(ActivityArea::Home, Some(&instance.id), false, cx);
        self.bulk.insert(
            asset_type,
            BulkRun {
                job: job.clone(),
                percent: 0.0,
                cancel_requested: false,
                current: None,
            },
        );
        cx.notify();
        let guard = backend(cx).guard.clone();
        let jobs = backend(cx).jobs.clone();
        let job_id = job.id().to_string();
        let dir = instance.dir();
        let instance_id = instance.id;
        Self::spawn_job(
            cx,
            job,
            move |report| async move {
                service::bulk_download(&guard, &jobs, &job_id, &dir, asset_type, &todo, report).await
            },
            move |this, event, _| this.bulk_event(asset_type, &instance_id, event),
            move |this, outcome, cx| this.bulk_done(asset_type, outcome, cx),
        );
    }

    fn bulk_event(&mut self, asset_type: AssetType, instance_id: &str, event: BulkEvent) {
        let Some(bulk) = self.bulk.get_mut(&asset_type) else {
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
            BulkEvent::Failed { folder } => {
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

    fn bulk_done(&mut self, asset_type: AssetType, outcome: Result<BulkSummary, TaskPanicked>, cx: &mut Context<Self>) {
        let Some(bulk) = self.bulk.remove(&asset_type) else {
            return;
        };
        if let (Some(folder), Some(rows)) = (&bulk.current, self.progress.get_mut(&asset_type)) {
            rows.remove(folder);
        }
        match outcome {
            Ok(summary) => {
                // one summary instead of a toast per asset
                let summary = BulkSummary {
                    cancelled: summary.cancelled || bulk.cancel_requested,
                    ..summary
                };
                let key = summary.notice_key();
                let message = t_args(
                    key,
                    &[
                        ("count", summary.done.into()),
                        ("total", summary.total.into()),
                        ("failed", summary.failed.into()),
                    ],
                );
                let toast = match key {
                    "bulk.cancelled" => Toast::warning(message),
                    "bulk.failed" => Toast::error(message),
                    _ => Toast::success(message),
                };
                self.show(toast, cx);
            }
            Err(panic) => {
                self.show(panic_toast(panic), cx);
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
            .child(fetch_error(
                "assets-retry",
                cx.listener(|this, _, _, cx| this.load_catalog(cx)),
                cx,
            ))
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
            let bar = progress_bar("assets-bulk-progress", Some(bulk.percent as f32), cx);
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
            icon_button(
                "assets-bulk",
                ButtonKind::Green,
                IconName::Download,
                "assets.button.bulk_download",
                cx,
            )
            .disabled(self.catalog_loading)
            .on_click(cx.listener(move |this, _, _, cx| this.bulk_download(asset_type, cx)))
            .into_any_element(),
        )
    }

    fn row(&self, ix: usize, game_version: Option<&str>, cx: &mut Context<Self>) -> AnyElement {
        let asset_type = self.kind;
        let info = &self.catalog.list(asset_type)[ix];
        let folder = info.folder.as_str();
        let status = service::row_status(
            asset_type,
            info,
            self.local.find(asset_type, info),
            self.scanning,
            game_version,
            self.latest_game.as_deref(),
        );
        let progress = self.progress.get(&asset_type).and_then(|rows| rows.get(folder));
        let on_click = cx.listener(move |this, _, window, cx| {
            if let Some(info) = this.catalog.list(asset_type).get(ix).cloned() {
                this.request_install(asset_type, info, window, cx);
            }
        });
        let size = hub_model::format::format_size(info.size, hub_i18n::locale());
        table_row(ix, cx)
            .id(part_id("row", folder))
            .h(px(ROW_HEIGHT))
            .items_center()
            .overflow_hidden()
            .child(cell(0).child(cut_text("name", folder, &info.name)))
            // a row, so the chip is as wide as its text
            .child(cell(1).flex().child(version_chip(
                part_id("version", folder),
                info.version.clone(),
                status.chip,
                cx,
            )))
            .child(cell(2).truncate().children(info.resolution.clone()))
            .child(cell(3).children(info.creator.as_ref().map(|name| cut_text("author", folder, name))))
            .child(cell(4).truncate().child(size))
            .child(cell(5).child(asset_status_cell(folder, &status, progress.copied(), on_click, cx)))
            .test_support()
            .into_any_element()
    }

    fn table(&self, cx: &mut Context<Self>) -> Stateful<Div> {
        let titles = ["asset", "version", "resolution", "author", "size", "status"];
        let header = table_header(cx).children(
            titles
                .iter()
                .enumerate()
                .map(|(column, title)| cell(column).truncate().child(t(&format!("assets.col.{title}")))),
        );
        let bulk = self.bulk_control(self.kind, cx).map(|control| {
            h_flex()
                .flex_none()
                .justify_end()
                .border_b_1()
                .border_color(cx.hub_theme().row_line())
                .child(cell(5).child(control))
        });
        let rows = uniform_list(
            "assets-rows",
            self.catalog.list(self.kind).len(),
            cx.processor(|this, range: Range<usize>, _, cx| {
                let version = InstanceStore::active_instance(cx).and_then(|i| InstanceStore::version_of(&i.id, cx));
                range.map(|ix| this.row(ix, version.as_deref(), cx)).collect::<Vec<_>>()
            }),
        )
        .with_sizing_behavior(ListSizingBehavior::Infer)
        .track_scroll(&self.scroll);
        table_card(cx)
            .id("assets-table")
            .min_h_0()
            .child(header)
            .children(bulk)
            .child(
                v_flex()
                    .relative()
                    .min_h_0()
                    .child(rows)
                    .vertical_scrollbar(&self.scroll),
            )
    }
}

impl Render for AssetsPage {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let page = v_flex().id("page-assets").w_full();
        if InstanceStore::active_instance(cx)
            .as_ref()
            .is_some_and(service::is_blocked)
        {
            return page.child(Self::blocked_card(cx)).test_support();
        }
        page.flex_1()
            .min_h_0()
            .children(self.catalog_failed.then(|| Self::fetch_error_bar(cx)))
            .child(self.table(cx))
            .test_support()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::{attach_game, await_in, frame, wait_until};
    use gpui_kit as gpui;
    use gpui_kit::{AppContext as _, Entity, TestAppContext, WindowHandle, component::Root, test::TestWindowExt as _};
    use hub_core::BuildChannel;

    fn entry(folder: &str, version: &str, files: &[&str]) -> AssetInfo {
        AssetInfo {
            name: format!("{folder} name"),
            folder: folder.into(),
            version: version.into(),
            resolution: Some("1080p".into()),
            creator: Some("someone".into()),
            size: 1.0,
            files_path: files.iter().map(|f| f.to_string()).collect(),
        }
    }

    /// B's file leaves its folder: refused before any request, so tests stay offline.
    fn fixture() -> hub_core::Result<AssetCatalog> {
        Ok(AssetCatalog {
            skins: vec![entry("Skin", "0.7.0.0", &[])],
            characters: vec![
                entry("A", "1", &["Characters\\A\\a.png"]),
                entry("B", "1", &["Characters\\..\\x.dll"]),
            ],
            ..Default::default()
        })
    }

    fn open(cx: &mut TestAppContext, kind: AssetType) -> (WindowHandle<Root>, Entity<AssetsPage>) {
        crate::test_support::open_window(cx, |window, cx| {
            cx.new(|cx| {
                let mut page = AssetsPage::new(kind, window, cx);
                page.apply_catalog(fixture(), cx);
                page
            })
        })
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

    /// An instance with a build and the game files above, scanned.
    fn with_instance(
        cx: &mut TestAppContext,
        kind: AssetType,
    ) -> (tempfile::TempDir, WindowHandle<Root>, Entity<AssetsPage>, Instance) {
        let game = game_files();
        let (handle, page) = open(cx, kind);
        let instance = attach_game(cx, game.path(), None);
        set_build(cx, &game, &instance.id, Some("0.6.0.0"));
        let id = instance.id.clone();
        wait_until(cx, |cx| scanned(cx, &page, &id));
        (game, handle, page, instance)
    }

    #[gpui::test]
    fn scans_once_a_build_is_installed(cx: &mut TestAppContext) {
        let game = game_files();
        let (_handle, page) = open(cx, AssetType::Characters);
        let instance = attach_game(cx, game.path(), None);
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
        let (handle, page) = open(cx, AssetType::Characters);
        frame(cx, handle, |window, _| {
            assert!(window.find("page-assets").visible());
            assert!(window.find("asset-row-A").visible());
            // no instance: nothing installed
            assert!(window.find("asset-download-A").visible());
            assert!(window.find("assets-bulk").visible());
            assert!(window.try_find("assets-fetch-error").is_none());
        });

        page.update(cx, |page, cx| page.set_kind(AssetType::Skins, cx));
        frame(cx, handle, |window, _| {
            assert!(window.find("asset-row-Skin").visible());
            assert!(window.try_find("asset-row-A").is_none());
            assert!(window.try_find("assets-bulk").is_none());
        });

        // a failed catalog says so, and a bulk run has nothing to go by
        page.update(cx, |page, cx| {
            page.set_kind(AssetType::Characters, cx);
            page.apply_catalog(Err(Error::from("offline")), cx);
        });
        frame(cx, handle, |window, cx| {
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

    /// The page in a column as high as the window, as in the shell.
    struct Column(Entity<AssetsPage>);

    impl Render for Column {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            v_flex().size_full().child(self.0.clone())
        }
    }

    #[gpui::test]
    fn only_the_rows_in_view_are_drawn(cx: &mut TestAppContext) {
        let (handle, column) = crate::test_support::open_window(cx, |window, cx| {
            let page = cx.new(|cx| AssetsPage::new(AssetType::Characters, window, cx));
            cx.new(|_| Column(page))
        });
        let page = column.read_with(cx, |column, _| column.0.clone());
        let characters = (0..300).map(|i| entry(&format!("C{i}"), "1", &[])).collect();
        page.update(cx, |page, cx| {
            let catalog = AssetCatalog {
                characters,
                ..Default::default()
            };
            page.set_catalog(catalog, cx);
        });
        let drawn = |window: &Window| {
            (0..300)
                .filter(|i| window.try_find(format!("asset-row-C{i}")).is_some())
                .count()
        };
        frame(cx, handle, |window, _| {
            assert!(window.find("asset-row-C0").visible());
            assert!(drawn(window) < 15);
        });
        page.update(cx, |page, _| page.scroll.scroll_to_item(299, ScrollStrategy::Top));
        frame(cx, handle, |window, cx| {
            window.render_frame(cx);
            assert!(window.find("asset-row-C299").visible());
            assert!(drawn(window) < 15);
        });
    }

    #[gpui::test]
    fn bulk_waits_for_the_catalog(cx: &mut TestAppContext) {
        let (handle, page) = open(cx, AssetType::Characters);
        page.update(cx, |page, cx| {
            page.catalog = AssetCatalog::default();
            page.catalog_loading = true;
            cx.notify();
        });
        frame(cx, handle, |window, cx| window.click("assets-bulk", cx));
        page.update(cx, |page, cx| page.bulk_download(AssetType::Characters, cx));
        // nothing is known to be up to date yet
        page.read_with(cx, |page, _| assert!(page.shown.is_empty()));
        page.update(cx, |page, cx| page.apply_catalog(fixture(), cx));
        page.read_with(cx, |page, _| assert!(!page.catalog_loading));
    }

    #[gpui::test]
    fn changes_during_a_scan_outlive_its_result(cx: &mut TestAppContext) {
        let (_game, _handle, page, _) = with_instance(cx, AssetType::Characters);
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
        let (_game, handle, page, _) = with_instance(cx, AssetType::Characters);
        frame(cx, handle, |window, cx| {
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
        let (_game, handle, page, _) = with_instance(cx, AssetType::Characters);
        frame(cx, handle, |window, cx| window.click("assets-bulk", cx));
        frame(cx, handle, |window, _| {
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
        frame(cx, handle, |window, _| {
            assert!(window.find("assets-bulk").visible());
        });
    }

    #[gpui::test]
    fn a_skin_update_asks_first(cx: &mut TestAppContext) {
        let (game, handle, page, _) = with_instance(cx, AssetType::Skins);
        frame(cx, handle, |window, cx| {
            assert!(window.try_find("assets-bulk").is_none());
            window.click("asset-update-Skin", cx);
        });
        frame(cx, handle, |window, cx| {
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
        let (_game, handle, _page, instance) = with_instance(cx, AssetType::Characters);
        let store = cx.update(|cx| InstanceStore::global(cx));
        let update = store.update(cx, |store, cx| {
            store.update(&instance.id, |i| i.channel = Some(BuildChannel::Experimental), cx)
        });
        await_in(cx, update).unwrap();
        frame(cx, handle, |window, _| {
            assert!(window.find("assets-blocked").visible());
            assert!(window.try_find("assets-table").is_none());
        });
    }
}
