//! Skins, characters and puchicharas: catalog, installed versions, installs, bulk download.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::Arc;

use hub_model::assets::{
    has_this_version, is_safe_asset_folder, AssetCatalog, AssetInfo, AssetType, LocalAsset, ASSETS_INFO_FILE,
};
use hub_model::paths::is_plain_rel_path;
use hub_model::repos::{raw_url, SKINS_REPO};
use hub_model::validate::valid_asset_catalog_slice;
use hub_model::versions::{skin_fit, SkinFit};

use crate::download::{self, ProgressFn};
use crate::{BuildChannel, Error, Guard, Instance, Jobs, Result};

pub use super::PercentFn;

/// Version shown for an instance whose game version is unknown.
const UNKNOWN_GAME_VERSION: &str = "0.0.0.0";

// catalog
// ---------------------------------------------------------------------------------------

/// Where the asset catalog is published.
pub fn catalog_url() -> String {
    raw_url(&SKINS_REPO, ASSETS_INFO_FILE)
}

/// The catalog, or the reason it could not be loaded.
#[derive(Debug, Clone, Default)]
pub struct CatalogLoad {
    /// Empty when loading failed.
    pub catalog: AssetCatalog,
    /// Entries dropped for missing or mistyped fields.
    pub ignored: usize,
    pub error: Option<Error>,
}

impl CatalogLoad {
    /// True when the table must say so: an empty catalog reads as "all up to date".
    pub fn failed(&self) -> bool {
        self.error.is_some()
    }
}

/// Reads the catalog file; an entry the Hub cannot use is dropped.
pub fn parse_catalog(bytes: &[u8]) -> Result<(AssetCatalog, usize)> {
    valid_asset_catalog_slice(bytes).map_err(|e| Error::Message(e.to_string()))
}

/// Fetches the catalog (cached, with the copy kept offline). `cache_dir` is `HubPaths::cache_dir`.
pub async fn load_catalog(cache_dir: &Path) -> CatalogLoad {
    let loaded = match download::fetch_cached(cache_dir, &catalog_url(), false).await {
        Ok(bytes) => parse_catalog(&bytes),
        Err(error) => Err(error),
    };
    match loaded {
        Ok((catalog, ignored)) => {
            if ignored > 0 {
                log::warn!("Ignored {ignored} malformed entries of the asset catalog");
            }
            CatalogLoad {
                catalog,
                ignored,
                error: None,
            }
        }
        Err(error) => {
            log::error!("Failed to fetch the asset catalog: {error}");
            CatalogLoad {
                catalog: AssetCatalog::default(),
                ignored: 0,
                error: Some(error),
            }
        }
    }
}

// installed versions
// ---------------------------------------------------------------------------------------

/// Installed assets of one instance, by type and folder name ("/" separated).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LocalAssets {
    skins: HashMap<String, LocalAsset>,
    characters: HashMap<String, LocalAsset>,
    puchicharas: HashMap<String, LocalAsset>,
}

impl LocalAssets {
    pub fn of(&self, asset_type: AssetType) -> &HashMap<String, LocalAsset> {
        match asset_type {
            AssetType::Skins => &self.skins,
            AssetType::Characters => &self.characters,
            AssetType::Puchicharas => &self.puchicharas,
        }
    }

    pub fn of_mut(&mut self, asset_type: AssetType) -> &mut HashMap<String, LocalAsset> {
        match asset_type {
            AssetType::Skins => &mut self.skins,
            AssetType::Characters => &mut self.characters,
            AssetType::Puchicharas => &mut self.puchicharas,
        }
    }

    /// The installed asset of a catalog entry.
    pub fn find(&self, asset_type: AssetType, info: &AssetInfo) -> Option<&LocalAsset> {
        self.of(asset_type).get(&info.folder)
    }

    /// Records an install.
    pub fn insert(&mut self, asset_type: AssetType, asset: LocalAsset) {
        self.of_mut(asset_type).insert(asset.folder_name.clone(), asset);
    }

    /// Forgets an asset, after its folder was removed.
    pub fn remove(&mut self, asset_type: AssetType, folder: &str) {
        self.of_mut(asset_type).remove(folder);
    }
}

/// File that marks an asset folder.
fn marker_file(asset_type: AssetType) -> &'static str {
    match asset_type {
        AssetType::Skins => "SkinConfig.ini",
        AssetType::Characters => "CharaConfig.txt",
        AssetType::Puchicharas => "PuchiConfig.txt",
    }
}

/// Folder of a type inside an instance.
pub fn base_path(instance_dir: &Path, asset_type: AssetType) -> PathBuf {
    asset_type
        .base_dir()
        .split('/')
        .fold(instance_dir.to_path_buf(), |path, part| path.join(part))
}

/// Installed assets of one type. A folder that cannot be read is logged and reads as empty.
pub async fn scan_type(guard: &Guard, instance_dir: &Path, asset_type: AssetType) -> HashMap<String, LocalAsset> {
    let base = base_path(instance_dir, asset_type);
    match crate::assetscan::scan_asset_versions(guard, &base, marker_file(asset_type)).await {
        Ok(found) => found
            .into_iter()
            .map(|f| {
                (
                    f.rel_path.clone(),
                    LocalAsset {
                        folder_name: f.rel_path,
                        version: f.version,
                    },
                )
            })
            .collect(),
        Err(error) => {
            log::error!("Error scanning {}: {error}", asset_type.catalog_key());
            HashMap::new()
        }
    }
}

/// Installed assets of every type.
pub async fn scan_all(guard: &Guard, instance_dir: &Path) -> LocalAssets {
    let (skins, characters, puchicharas) = tokio::join!(
        scan_type(guard, instance_dir, AssetType::Skins),
        scan_type(guard, instance_dir, AssetType::Characters),
        scan_type(guard, instance_dir, AssetType::Puchicharas),
    );
    LocalAssets {
        skins,
        characters,
        puchicharas,
    }
}

// status of a row
// ---------------------------------------------------------------------------------------

/// What the status cell says.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AssetState {
    /// `asset_cell.scanning`.
    Scanning,
    /// `asset_cell.not_downloaded`.
    NotDownloaded,
    /// Installed, another version than the catalog's.
    Outdated,
    /// Installed at the catalog's version.
    Current,
}

/// Button of the status cell.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RowButton {
    /// `asset_cell.button.download`, green.
    Download,
    /// `asset_cell.button.update`, green.
    Update,
    /// `asset_cell.button.redownload`, gray.
    Redownload,
}

/// Chip of the version column.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VersionChip {
    /// Green.
    Fits,
    /// Yellow, tooltip `version_chip.update_game`.
    UpdateGame,
    /// Red, tooltip `version_chip.incompatible`.
    Incompatible,
    /// Neutral, no tooltip.
    Plain,
}

impl VersionChip {
    /// Translation key of the tooltip.
    pub fn tooltip_key(self) -> Option<&'static str> {
        match self {
            VersionChip::UpdateGame => Some("version_chip.update_game"),
            VersionChip::Incompatible => Some("version_chip.incompatible"),
            VersionChip::Fits | VersionChip::Plain => None,
        }
    }
}

/// Everything a table row shows besides the catalog's own fields.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RowStatus {
    pub state: AssetState,
    /// Installed version, shown above the button.
    pub local_version: Option<String>,
    /// None while scanning.
    pub button: Option<RowButton>,
    pub chip: VersionChip,
}

/// State, button and version chip of one catalog entry. `game_version` is the instance's
/// (unknown reads as 0.0.0.0), `latest_game` the latest release when known.
pub fn row_status(
    asset_type: AssetType,
    info: &AssetInfo,
    local: Option<&LocalAsset>,
    scanning: bool,
    game_version: Option<&str>,
    latest_game: Option<&str>,
) -> RowStatus {
    let current = has_this_version(info, local);
    let (state, button) = match (scanning, local) {
        (true, _) => (AssetState::Scanning, None),
        (false, None) => (AssetState::NotDownloaded, Some(RowButton::Download)),
        (false, Some(_)) if current => (AssetState::Current, Some(RowButton::Redownload)),
        (false, Some(_)) => (AssetState::Outdated, Some(RowButton::Update)),
    };
    // unknown while scanning, nothing is flagged meanwhile
    let fit = skin_fit(
        Some(&info.version),
        Some(game_version.unwrap_or(UNKNOWN_GAME_VERSION)),
        latest_game,
        scanning || current,
    );
    // characters and puchicharas do not follow the game's versions the way skins do
    let chip = match (fit, asset_type == AssetType::Skins) {
        (SkinFit::Fits, _) => VersionChip::Fits,
        (SkinFit::UpdateGame, true) => VersionChip::UpdateGame,
        (SkinFit::Incompatible, true) => VersionChip::Incompatible,
        (_, false) => VersionChip::Plain,
    };
    RowStatus {
        state,
        local_version: local.map(|l| l.version.clone()),
        button,
        chip,
    }
}

/// Entries a bulk download fetches: not installed, or installed at another version.
pub fn pending_assets(catalog: &AssetCatalog, local: &LocalAssets, asset_type: AssetType) -> Vec<AssetInfo> {
    catalog
        .list(asset_type)
        .iter()
        .filter(|info| !has_this_version(info, local.find(asset_type, info)))
        .cloned()
        .collect()
}

/// True when installing replaces an older skin: the UI asks first (`assets.update_skin.title`
/// and `.message` with the skin's name, buttons `asset_cell.button.update` and `common.cancel`).
pub fn replaces_skin(asset_type: AssetType, info: &AssetInfo, local: Option<&LocalAsset>) -> bool {
    asset_type == AssetType::Skins && local.is_some_and(|l| l.version != info.version)
}

/// Assets cannot be written into an experimental build (`assets.experimental.blocked_*`).
/// An install running in the instance (`assets.error.instance_busy`) is for the app to check.
pub fn is_blocked(instance: &Instance) -> bool {
    instance.channel == Some(BuildChannel::Experimental)
}

// install
// ---------------------------------------------------------------------------------------

/// A failed install.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstallFailure {
    pub error: Error,
    /// The old skin folder is gone: show the skin as not downloaded.
    pub old_removed: bool,
    /// Catalog paths failed the safety check.
    pub refused_paths: bool,
}

/// Which message a failure gets.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FailureNotice {
    /// `assets.error.zip_not_found`.
    ZipNotFound,
    /// `dl.error.failed_abort` alone.
    Refused,
    /// `dl.error.failed_abort`, then the described error.
    Failed,
}

impl InstallFailure {
    pub fn is_cancelled(&self) -> bool {
        self.error.is_cancelled()
    }

    /// A skin package missing on the server has advice of its own.
    pub fn notice(&self, asset_type: AssetType) -> FailureNotice {
        if self.refused_paths {
            FailureNotice::Refused
        } else if asset_type == AssetType::Skins && self.error.cause_key() == Some("errors.not_found") {
            FailureNotice::ZipNotFound
        } else {
            FailureNotice::Failed
        }
    }
}

impl std::fmt::Display for InstallFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.error.fmt(f)
    }
}

/// Download progress of `size_mb` megabytes as a percent; the size comes from the catalog
/// because the release server does not always send it.
fn byte_percent(on_progress: PercentFn, size_mb: f64) -> ProgressFn {
    let received = Arc::new(AtomicI64::new(0));
    let expected = size_mb * 1024.0 * 1024.0;
    Arc::new(move |payload| {
        // negative when a retry discards a partial transfer
        let sum = received.fetch_add(payload.progress, Ordering::SeqCst) + payload.progress;
        on_progress(percent_of(sum, expected));
    })
}

fn percent_of(done: i64, expected: f64) -> f64 {
    if expected <= 0.0 {
        return 0.0;
    }
    (100.0 * done as f64 / expected).clamp(0.0, 100.0)
}

/// Removes an asset's folder before a newer version is installed. False when it was not there.
/// Refuses a name that reaches the type's own folder or leaves it.
pub async fn remove_asset_folder(
    guard: &Guard,
    jobs: &Jobs,
    instance_dir: &Path,
    asset_type: AssetType,
    folder: &str,
) -> Result<bool> {
    let base = base_path(instance_dir, asset_type);
    let refuse = || Error::Message(format!("Refusing to delete {}/{}", asset_type.base_dir(), folder));
    if !is_plain_rel_path(folder) || !is_safe_asset_folder(folder) {
        return Err(refuse());
    }
    let target = base.join(folder);
    guard.checked(&target)?;
    // a link inside the instance leads wherever it points
    if !crate::guard::resolve_existing(&target).starts_with(crate::guard::resolve_existing(&base)) {
        return Err(refuse());
    }
    if std::fs::symlink_metadata(&target).is_err() {
        return Ok(false);
    }
    // cut off by a closing window, the instance would lose half a skin
    let _moving = jobs.in_flight();
    let path = target.clone();
    tokio::task::spawn_blocking(move || std::fs::remove_dir_all(&path))
        .await
        .map_err(|e| format!("Task failed: {e}"))?
        .map_err(|e| format!("Could not remove {}: {e}", target.display()))?;
    Ok(true)
}

/// The skin package: downloaded, extracted and merged into `dest` through a folder of the Hub's.
async fn install_skin_package(
    guard: &Guard,
    jobs: &Jobs,
    job: Option<&str>,
    info: &AssetInfo,
    dest: &Path,
    on_progress: &PercentFn,
) -> Result<()> {
    let tmp = guard
        .paths()
        .require_root()?
        .join("tmp")
        .join(uuid::Uuid::new_v4().to_string());
    tokio::fs::create_dir_all(&tmp)
        .await
        .map_err(|e| format!("Could not create {}: {e}", tmp.display()))?;
    let result = async {
        let zip = tmp.join("package.zip");
        download::download_file(
            guard,
            jobs,
            job,
            &info.skin_zip_url(),
            &zip,
            None,
            byte_percent(on_progress.clone(), info.size),
        )
        .await?;
        // extraction starts over from 0
        on_progress(0.0);
        let extract = on_progress.clone();
        crate::game::unzip_and_get_first_folder(guard, jobs, job, &zip, move |percent| extract(percent)).await?;
        tokio::fs::remove_file(&zip)
            .await
            .map_err(|e| format!("Could not remove {}: {e}", zip.display()))?;
        // the package holds its files at its root: the whole folder is the skin
        crate::fsops::merge_move_dir(guard, jobs, &tmp, dest).await
    }
    .await;
    let _ = tokio::fs::remove_dir_all(&tmp).await;
    result
}

#[allow(clippy::too_many_arguments)]
async fn install_inner(
    guard: &Guard,
    jobs: &Jobs,
    job: Option<&str>,
    instance_dir: &Path,
    asset_type: AssetType,
    info: &AssetInfo,
    replace: bool,
    on_progress: &PercentFn,
    old_removed: &mut bool,
) -> Result<LocalAsset> {
    let instance = guard.instance_dir(instance_dir)?;
    on_progress(0.0);

    // files the new version no longer has would stay and still be read by the game
    if replace && remove_asset_folder(guard, jobs, &instance, asset_type, &info.folder).await? {
        *old_removed = true;
    }
    let folder = base_path(&instance, asset_type).join(&info.folder);
    tokio::fs::create_dir_all(&folder)
        .await
        .map_err(|e| format!("Could not create {}: {e}", folder.display()))?;

    if asset_type == AssetType::Skins {
        install_skin_package(guard, jobs, job, info, &folder, on_progress).await?;
    } else {
        // separate files, downloaded straight into place a few at a time
        download::install_files(
            guard,
            jobs,
            job,
            &base_path(&instance, asset_type),
            info.character_install_entries(),
            None,
            byte_percent(on_progress.clone(), info.size),
        )
        .await?;
    }
    Ok(LocalAsset {
        folder_name: info.folder.clone(),
        version: info.version.clone(),
    })
}

/// Installs one catalog entry into the instance and returns what is now installed. `replace`
/// removes the old skin folder first (see `replaces_skin`, confirmed by the user). On failure
/// nothing is recorded: a half-installed asset must not show as up to date. `job` is begun
/// and ended by the caller.
#[allow(clippy::too_many_arguments)]
pub async fn install_asset(
    guard: &Guard,
    jobs: &Jobs,
    job: Option<&str>,
    instance_dir: &Path,
    asset_type: AssetType,
    info: &AssetInfo,
    replace: bool,
    on_progress: PercentFn,
) -> std::result::Result<LocalAsset, InstallFailure> {
    // catalog paths decide where files are written
    if !info.has_plain_paths(asset_type) {
        log::error!(
            "Refusing catalog paths of {}: {:?}",
            info.folder,
            info.catalog_paths(asset_type)
        );
        return Err(InstallFailure {
            error: Error::Message(format!("Refusing the catalog paths of {}", info.folder)),
            old_removed: false,
            refused_paths: true,
        });
    }
    let mut old_removed = false;
    match install_inner(
        guard,
        jobs,
        job,
        instance_dir,
        asset_type,
        info,
        replace,
        &on_progress,
        &mut old_removed,
    )
    .await
    {
        Ok(local) => Ok(local),
        Err(error) => {
            if !error.is_cancelled() {
                log::error!("Installing {} failed: {error}", info.folder);
            }
            Err(InstallFailure {
                error,
                old_removed,
                refused_paths: false,
            })
        }
    }
}

// bulk download
// ---------------------------------------------------------------------------------------

/// What a bulk download reports as it goes.
#[derive(Debug, Clone)]
pub enum BulkEvent {
    /// Percent of the asset being installed.
    Progress { folder: String, percent: f64 },
    /// An asset arrived: record it.
    Installed(LocalAsset),
    /// An asset failed; the run goes on with the next one.
    Failed { folder: String, error: Error },
    /// `finished` of `total` assets are over (installed or failed): bar at 100 * finished / total.
    Count { finished: usize, total: usize },
}

pub type BulkFn = Arc<dyn Fn(BulkEvent) + Send + Sync>;

/// Outcome of a bulk download.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct BulkSummary {
    pub done: usize,
    pub failed: usize,
    pub total: usize,
    pub cancelled: bool,
}

impl BulkSummary {
    /// Translation key of the closing message, with values count (done), total and failed:
    /// `bulk.cancelled` (warning), `bulk.failed` (error) or `bulk.done` (success).
    pub fn notice_key(&self) -> &'static str {
        if self.cancelled {
            "bulk.cancelled"
        } else if self.failed > 0 {
            "bulk.failed"
        } else {
            "bulk.done"
        }
    }
}

/// Installs `todo` (see `pending_assets`) one after the other. Characters and puchicharas
/// only: skins are updated one at a time, each after a confirmation. Cancel by cancelling
/// `job`, a fresh id for each run, begun and ended by the caller.
pub async fn bulk_download(
    guard: &Guard,
    jobs: &Jobs,
    job: &str,
    instance_dir: &Path,
    asset_type: AssetType,
    todo: &[AssetInfo],
    on_event: BulkFn,
) -> Result<BulkSummary> {
    if asset_type == AssetType::Skins {
        return Err(Error::Message("Skins are not downloaded in bulk".into()));
    }
    let token = jobs.token(Some(job));
    let total = todo.len();
    let mut summary = BulkSummary {
        total,
        ..Default::default()
    };
    for (index, info) in todo.iter().enumerate() {
        if token.is_cancelled() {
            summary.cancelled = true;
            break;
        }
        let progress: PercentFn = {
            let (on_event, folder) = (on_event.clone(), info.folder.clone());
            Arc::new(move |percent| {
                on_event(BulkEvent::Progress {
                    folder: folder.clone(),
                    percent,
                })
            })
        };
        match install_asset(guard, jobs, Some(job), instance_dir, asset_type, info, false, progress).await {
            Ok(local) => {
                summary.done += 1;
                on_event(BulkEvent::Installed(local));
            }
            Err(failure) if failure.is_cancelled() => {
                summary.cancelled = true;
                break;
            }
            Err(failure) => {
                summary.failed += 1;
                on_event(BulkEvent::Failed {
                    folder: info.folder.clone(),
                    error: failure.error,
                });
            }
        }
        on_event(BulkEvent::Count {
            finished: index + 1,
            total,
        });
    }
    Ok(summary)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::guard::test_guard;
    use crate::jobs::ClosePrompt;
    use serde_json::json;
    use std::sync::Mutex;

    fn info(folder: &str, version: &str) -> AssetInfo {
        AssetInfo {
            name: folder.into(),
            folder: folder.into(),
            folder_path: None,
            version: version.into(),
            resolution: None,
            creator: None,
            preview_image: None,
            size: 2.0,
            files_path: vec![
                format!("Characters\\{folder}\\a.png"),
                format!("Characters\\{folder}\\sub\\b.png"),
            ],
        }
    }

    fn local(folder: &str, version: &str) -> LocalAsset {
        LocalAsset {
            folder_name: folder.into(),
            version: version.into(),
        }
    }

    fn instance(tmp: &tempfile::TempDir) -> PathBuf {
        let dir = tmp.path().join("hub").join("OpenTaiko");
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn quiet() -> PercentFn {
        Arc::new(|_| {})
    }

    #[test]
    fn reads_the_catalog_and_counts_dropped_entries() {
        let catalog = json!({
            "Skins": [
                { "skinName": "S", "skinFolder": "S", "skinVersion": "0.7.0.0", "skinSize": 3, "skinFilesPath": [] },
                { "skinName": "broken" }
            ],
            "Characters": [
                { "charaName": "C", "charaFolder": "C", "charaVersion": "1", "charaSize": 1, "charaFilesPath": ["Characters\\C\\a.png"] }
            ]
        });
        let (parsed, ignored) = parse_catalog(catalog.to_string().as_bytes()).unwrap();
        assert_eq!(
            (
                parsed.skins.len(),
                parsed.characters.len(),
                parsed.puchicharas.len(),
                ignored
            ),
            (1, 1, 0, 1)
        );
        assert!(parse_catalog(b"[]").is_err());
        assert!(parse_catalog(b"<html>").is_err());
        assert_eq!(
            catalog_url(),
            "https://raw.githubusercontent.com/OpenTaiko/OpenTaiko-Skins/main/assets_info.json"
        );
    }

    #[test]
    fn failed_load_is_flagged() {
        assert!(!CatalogLoad::default().failed());
        assert!(CatalogLoad {
            error: Some(Error::Message("x".into())),
            ..Default::default()
        }
        .failed());
    }

    #[test]
    fn status_of_a_row_follows_the_installed_version() {
        let skin = info("S", "0.7.0.0");
        let row =
            |l: Option<&LocalAsset>, scanning| row_status(AssetType::Skins, &skin, l, scanning, Some("0.7.0.0"), None);

        let missing = row(None, false);
        assert_eq!(
            (missing.state, missing.button, missing.local_version),
            (AssetState::NotDownloaded, Some(RowButton::Download), None)
        );

        let old = local("S", "0.6.0.0");
        let outdated = row(Some(&old), false);
        assert_eq!(
            (outdated.state, outdated.button),
            (AssetState::Outdated, Some(RowButton::Update))
        );
        assert_eq!(outdated.local_version.as_deref(), Some("0.6.0.0"));

        let same = local("S", "0.7.0.0");
        let current = row(Some(&same), false);
        assert_eq!(
            (current.state, current.button),
            (AssetState::Current, Some(RowButton::Redownload))
        );

        let scanning = row(None, true);
        assert_eq!((scanning.state, scanning.button), (AssetState::Scanning, None));
    }

    #[test]
    fn skin_chip_follows_the_game_version() {
        let skin = |v: &str| info("S", v);
        let chip = |v: &str, game, latest, l: Option<&LocalAsset>, scanning| {
            row_status(AssetType::Skins, &skin(v), l, scanning, game, latest).chip
        };
        // same first three numbers before 0.7.0.0
        assert_eq!(chip("0.6.0.5", Some("0.6.0.83"), None, None, false), VersionChip::Fits);
        assert_eq!(
            chip("0.6.1.0", Some("0.6.0.83"), None, None, false),
            VersionChip::Incompatible
        );
        // unknown game version reads as 0.0.0.0
        assert_eq!(chip("0.6.0.5", None, None, None, false), VersionChip::Incompatible);
        // from 0.7.0.0 a version the instance lacks is flagged while the game is behind
        assert_eq!(
            chip("0.7.2.0", Some("0.7.0.2"), Some("0.7.3.0"), None, false),
            VersionChip::UpdateGame
        );
        let have = local("S", "0.7.2.0");
        assert_eq!(
            chip("0.7.2.0", Some("0.7.0.2"), Some("0.7.3.0"), Some(&have), false),
            VersionChip::Fits
        );
        // nothing is flagged while scanning
        assert_eq!(
            chip("0.7.2.0", Some("0.7.0.2"), Some("0.7.3.0"), None, true),
            VersionChip::Fits
        );
        assert_eq!(VersionChip::UpdateGame.tooltip_key(), Some("version_chip.update_game"));
        assert_eq!(
            VersionChip::Incompatible.tooltip_key(),
            Some("version_chip.incompatible")
        );
        assert_eq!(VersionChip::Fits.tooltip_key(), None);
    }

    #[test]
    fn character_chip_is_never_a_warning() {
        let chara = info("C", "0.6.0.0");
        let chip = row_status(
            AssetType::Characters,
            &chara,
            None,
            false,
            Some("0.7.0.2"),
            Some("0.7.3.0"),
        )
        .chip;
        assert_eq!(chip, VersionChip::Plain);
        let chara = info("C", "0.7.0.0");
        let chip = row_status(
            AssetType::Puchicharas,
            &chara,
            None,
            false,
            Some("0.7.0.2"),
            Some("0.7.0.2"),
        )
        .chip;
        assert_eq!(chip, VersionChip::Fits);
        let chip = row_status(
            AssetType::Characters,
            &chara,
            None,
            false,
            Some("0.7.0.2"),
            Some("0.7.3.0"),
        )
        .chip;
        assert_eq!(chip, VersionChip::Plain);
    }

    #[test]
    fn only_a_changed_skin_asks_before_replacing() {
        let skin = info("S", "2");
        assert!(replaces_skin(AssetType::Skins, &skin, Some(&local("S", "1"))));
        assert!(!replaces_skin(AssetType::Skins, &skin, Some(&local("S", "2"))));
        assert!(!replaces_skin(AssetType::Skins, &skin, None));
        assert!(!replaces_skin(AssetType::Characters, &skin, Some(&local("S", "1"))));
    }

    #[test]
    fn bulk_takes_what_is_missing_or_another_version() {
        let catalog = AssetCatalog {
            characters: vec![info("A", "2"), info("B", "1"), info("C", "1")],
            ..Default::default()
        };
        let mut found = LocalAssets::default();
        found.insert(AssetType::Characters, local("A", "1"));
        found.insert(AssetType::Characters, local("B", "1"));
        // another type's folder of the same name does not count
        found.insert(AssetType::Puchicharas, local("C", "1"));
        let names: Vec<_> = pending_assets(&catalog, &found, AssetType::Characters)
            .into_iter()
            .map(|i| i.folder)
            .collect();
        assert_eq!(names, ["A", "C"]);
        found.remove(AssetType::Characters, "A");
        assert!(found.of(AssetType::Characters).get("A").is_none());
    }

    #[test]
    fn builds_the_files_of_a_character() {
        let entries = info("Miku", "1").character_install_entries();
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0].rel_path, "Miku/a.png");
        assert_eq!(entries[1].rel_path, "Miku/sub/b.png");
        assert_eq!(
            entries[0].url,
            "https://raw.githubusercontent.com/OpenTaiko/OpenTaiko-Skins/main/Global/Characters/Miku/a.png"
        );
        assert!(!entries[0].optional && entries[0].git_sha.is_none() && entries[0].size.is_none());
    }

    #[test]
    fn download_percent_follows_the_catalog_size() {
        let seen = Arc::new(Mutex::new(Vec::new()));
        let sink = seen.clone();
        let report = byte_percent(Arc::new(move |p| sink.lock().unwrap().push(p)), 1.0);
        let payload = |progress| download::ProgressPayload {
            progress,
            progress_total: 0,
            total: 0,
            transfer_speed: 0,
        };
        report(payload(524_288));
        report(payload(524_288));
        report(payload(-524_288));
        report(payload(2_000_000));
        assert_eq!(*seen.lock().unwrap(), [50.0, 100.0, 50.0, 100.0]);
        assert_eq!(percent_of(5, 0.0), 0.0);
    }

    #[test]
    fn marks_the_experimental_channel() {
        let mut instance: Instance = serde_json::from_value(json!({ "id": "i", "path": "p" })).unwrap();
        assert!(!is_blocked(&instance));
        instance.channel = Some(BuildChannel::Experimental);
        assert!(is_blocked(&instance));
        instance.channel = Some(BuildChannel::Stable);
        assert!(!is_blocked(&instance));
    }

    #[test]
    fn names_the_message_of_a_failure() {
        let missing = InstallFailure {
            error: Error::Http {
                status: 404,
                message: "HTTP 404".into(),
            },
            old_removed: true,
            refused_paths: false,
        };
        assert_eq!(missing.notice(AssetType::Skins), FailureNotice::ZipNotFound);
        assert_eq!(missing.notice(AssetType::Characters), FailureNotice::Failed);
        let other = InstallFailure {
            error: Error::Message("boom".into()),
            old_removed: false,
            refused_paths: false,
        };
        assert_eq!(other.notice(AssetType::Skins), FailureNotice::Failed);
        let refused = InstallFailure {
            error: Error::Message("Refusing the catalog paths of x".into()),
            old_removed: false,
            refused_paths: true,
        };
        assert_eq!(refused.notice(AssetType::Skins), FailureNotice::Refused);
        assert_eq!(refused.notice(AssetType::Characters), FailureNotice::Refused);
        assert!(InstallFailure {
            error: Error::Cancelled,
            old_removed: false,
            refused_paths: false,
        }
        .is_cancelled());
    }

    #[test]
    fn summary_picks_the_closing_message() {
        let mut summary = BulkSummary {
            done: 2,
            failed: 0,
            total: 2,
            cancelled: false,
        };
        assert_eq!(summary.notice_key(), "bulk.done");
        summary.failed = 1;
        assert_eq!(summary.notice_key(), "bulk.failed");
        summary.cancelled = true;
        assert_eq!(summary.notice_key(), "bulk.cancelled");
    }

    #[tokio::test]
    async fn scans_the_installed_versions_of_each_type() {
        let (guard, tmp) = test_guard();
        let dir = instance(&tmp);
        let skin = dir.join("System").join("Group").join("Skin");
        std::fs::create_dir_all(&skin).unwrap();
        std::fs::write(skin.join("SkinConfig.ini"), "SkinVersion=0.7.0.0").unwrap();
        let chara = dir.join("Global").join("Characters").join("Miku");
        std::fs::create_dir_all(&chara).unwrap();
        std::fs::write(chara.join("CharaConfig.txt"), "CharaVersion=1.2").unwrap();
        // a file of another type's marker is not an asset of this one
        std::fs::write(chara.join("PuchiConfig.txt"), "x").unwrap();

        let found = scan_all(&guard, &dir).await;
        assert_eq!(
            found.of(AssetType::Skins).get("Group/Skin"),
            Some(&local("Group/Skin", "0.7.0.0"))
        );
        assert_eq!(found.of(AssetType::Characters).get("Miku"), Some(&local("Miku", "1.2")));
        assert!(found.of(AssetType::Puchicharas).is_empty());
        // no folder yet: nothing installed
        let none = scan_type(
            &guard,
            &tmp.path().join("hub").join("OpenTaiko").join("nope"),
            AssetType::Skins,
        )
        .await;
        assert!(none.is_empty());
    }

    #[tokio::test]
    async fn removes_only_the_assets_own_folder() {
        let (guard, tmp) = test_guard();
        let dir = instance(&tmp);
        let jobs = Jobs::default();
        let system = dir.join("System");
        std::fs::create_dir_all(system.join("Old").join("Graphics")).unwrap();
        std::fs::write(system.join("Old").join("Graphics").join("a.png"), "x").unwrap();
        std::fs::create_dir_all(system.join("Other")).unwrap();
        std::fs::write(system.join("Other").join("SkinConfig.ini"), "x").unwrap();

        assert!(remove_asset_folder(&guard, &jobs, &dir, AssetType::Skins, "Old")
            .await
            .unwrap());
        assert!(!system.join("Old").exists());
        assert!(system.join("Other").join("SkinConfig.ini").exists());
        // already gone
        assert!(!remove_asset_folder(&guard, &jobs, &dir, AssetType::Skins, "Old")
            .await
            .unwrap());
    }

    #[tokio::test]
    async fn refuses_to_remove_what_is_not_one_asset_folder() {
        let (guard, tmp) = test_guard();
        let dir = instance(&tmp);
        let jobs = Jobs::default();
        let system = dir.join("System");
        std::fs::create_dir_all(system.join("Skin")).unwrap();
        std::fs::write(dir.join("OpenTaiko.exe"), "x").unwrap();

        for folder in [
            "",
            ".",
            "..",
            "../OpenTaiko.exe",
            "A//B",
            "A/./B",
            "Skin/..",
            "/Skin",
            "C:\\x",
        ] {
            let error = remove_asset_folder(&guard, &jobs, &dir, AssetType::Skins, folder)
                .await
                .unwrap_err();
            assert!(
                error.to_string().starts_with("Refusing to delete"),
                "{folder:?}: {error}"
            );
        }
        assert!(system.join("Skin").exists());
        assert!(dir.join("OpenTaiko.exe").exists());
    }

    #[tokio::test]
    async fn an_install_with_bad_catalog_paths_changes_nothing() {
        let (guard, tmp) = test_guard();
        let dir = instance(&tmp);
        let jobs = Jobs::default();
        let skin = dir.join("System").join("Skin");
        std::fs::create_dir_all(&skin).unwrap();
        std::fs::write(skin.join("SkinConfig.ini"), "SkinVersion=1").unwrap();

        // a skin folder reaching above its own: refused before anything is removed
        for bad in ["..", "../Skin", "\\abs", "C:\\x"] {
            let failure = install_asset(
                &guard,
                &jobs,
                None,
                &dir,
                AssetType::Skins,
                &info(bad, "2"),
                true,
                quiet(),
            )
            .await
            .unwrap_err();
            assert!(!failure.old_removed && !failure.is_cancelled(), "{bad:?}");
            assert_eq!(failure.notice(AssetType::Skins), FailureNotice::Refused, "{bad:?}");
        }
        // "." passes the catalog check but would remove System itself
        let failure = install_asset(
            &guard,
            &jobs,
            None,
            &dir,
            AssetType::Skins,
            &info(".", "2"),
            true,
            quiet(),
        )
        .await
        .unwrap_err();
        assert!(!failure.old_removed && !failure.refused_paths);
        assert!(failure.error.to_string().starts_with("Refusing to delete"));
        assert!(skin.join("SkinConfig.ini").exists());

        // a character file leaving the instance
        let mut chara = info("Miku", "2");
        chara.files_path.push("Characters\\..\\..\\x.dll".into());
        let failure = install_asset(&guard, &jobs, None, &dir, AssetType::Characters, &chara, false, quiet())
            .await
            .unwrap_err();
        assert!(failure.error.to_string().starts_with("Refusing the catalog paths"));
        assert_eq!(failure.notice(AssetType::Characters), FailureNotice::Refused);
        assert!(!dir.join("Global").join("Characters").join("Miku").exists());
    }

    #[tokio::test]
    async fn an_install_needs_a_registered_instance() {
        let (guard, tmp) = test_guard();
        let jobs = Jobs::default();
        let elsewhere = tmp.path().join("elsewhere");
        std::fs::create_dir_all(&elsewhere).unwrap();
        let failure = install_asset(
            &guard,
            &jobs,
            None,
            &elsewhere,
            AssetType::Characters,
            &info("Miku", "1"),
            false,
            quiet(),
        )
        .await
        .unwrap_err();
        assert!(!failure.is_cancelled());
        assert!(!elsewhere.join("Global").exists());
    }

    #[tokio::test]
    async fn bulk_download_is_for_characters_and_puchicharas() {
        let (guard, tmp) = test_guard();
        let dir = instance(&tmp);
        let jobs = Jobs::default();
        let on_event: BulkFn = Arc::new(|_| {});
        assert!(
            bulk_download(&guard, &jobs, "job", &dir, AssetType::Skins, &[], on_event)
                .await
                .is_err()
        );
    }

    #[tokio::test]
    async fn a_cancelled_bulk_run_installs_nothing() {
        let (guard, tmp) = test_guard();
        let dir = instance(&tmp);
        let jobs = Jobs::default();
        let prompt = ClosePrompt {
            title: "t".into(),
            message: "m".into(),
            close: "c".into(),
            keep: "k".into(),
        };
        jobs.begin("bulk", prompt);
        jobs.cancel("bulk");
        let events = Arc::new(Mutex::new(0));
        let counted = events.clone();
        let on_event: BulkFn = Arc::new(move |_| *counted.lock().unwrap() += 1);
        let todo = [info("A", "1"), info("B", "1")];
        let summary = bulk_download(&guard, &jobs, "bulk", &dir, AssetType::Characters, &todo, on_event)
            .await
            .unwrap();
        assert_eq!(
            summary,
            BulkSummary {
                done: 0,
                failed: 0,
                total: 2,
                cancelled: true
            }
        );
        assert_eq!(*events.lock().unwrap(), 0);
        assert!(!dir.join("Global").exists());
    }

    #[tokio::test]
    async fn a_failing_asset_does_not_stop_the_run() {
        let (guard, tmp) = test_guard();
        let dir = instance(&tmp);
        let jobs = Jobs::default();
        let events = Arc::new(Mutex::new(Vec::new()));
        let sink = events.clone();
        let on_event: BulkFn = Arc::new(move |e| sink.lock().unwrap().push(e));
        // refused before any request: no network in tests
        let mut bad = info("A", "1");
        bad.files_path = vec!["Characters\\..\\x.dll".into()];
        let mut worse = info("B", "1");
        worse.folder = "..".into();
        let summary = bulk_download(
            &guard,
            &jobs,
            "run",
            &dir,
            AssetType::Characters,
            &[bad, worse],
            on_event,
        )
        .await
        .unwrap();
        assert_eq!(
            summary,
            BulkSummary {
                done: 0,
                failed: 2,
                total: 2,
                cancelled: false
            }
        );
        assert_eq!(summary.notice_key(), "bulk.failed");
        let events = events.lock().unwrap();
        assert!(matches!(
            events.last(),
            Some(BulkEvent::Count { finished: 2, total: 2 })
        ));
        assert_eq!(
            events.iter().filter(|e| matches!(e, BulkEvent::Failed { .. })).count(),
            2
        );
    }
}
