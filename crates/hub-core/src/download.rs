// downloads to disk, and cached reads of the catalogs and the GitHub API

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime};

use hub_model::repos::REPOSITORIES;
use serde::{Deserialize, Serialize};
use sha1::{Digest, Sha1};
use tokio::io::AsyncWriteExt;

pub use hub_model::install::InstallEntry;

use crate::guard::{is_hex, path_key, Guard};
use crate::http::client;
use crate::jobs::{CancelToken, Jobs, CANCELLED};
use crate::library::blocking;
use crate::scan::git_hasher;
use crate::writes::write_atomic;
use crate::{Error, Result};

/// Hosts a download may start from.
const DOWNLOAD_HOSTS: [&str; 4] = [
    "github.com",
    "codeload.github.com",
    "raw.githubusercontent.com",
    "opentaiko.github.io",
];

/// Hosts `fetch_cached` and http.rs read from.
pub(crate) const READ_HOSTS: [&str; 3] = ["api.github.com", "raw.githubusercontent.com", "opentaiko.github.io"];

/// Where GitHub sends the download of a release asset.
const ASSET_HOSTS: [&str; 2] = ["objects.githubusercontent.com", "release-assets.githubusercontent.com"];

/// Hosts that serve every GitHub account: a download from them must come from REPOSITORIES,
/// as it is installed into games the Hub runs.
const GITHUB_HOSTS: [&str; 3] = ["github.com", "codeload.github.com", "raw.githubusercontent.com"];

const PROGRESS_INTERVAL: Duration = Duration::from_millis(100);

pub(crate) const DEFAULT_ATTEMPTS: u32 = 5;
const BASE_DELAY: Duration = Duration::from_secs(1);
const MAX_DELAY: Duration = Duration::from_secs(30);
/// A server asking for a longer pause than this is not waited for.
const MAX_RETRY_AFTER: Duration = Duration::from_secs(120);

/// Files of one `install_files` call downloaded side by side.
const FILE_CONCURRENCY: usize = 4;

/// Transfers at once, all calls together: GitHub refuses too many connections.
const MAX_TRANSFERS: usize = 8;

/// Added to the name of a file being downloaded; leftovers are removed by guard.rs.
pub(crate) const PART_SUFFIX: &str = ".hubpart";
/// A file being replaced, set aside until the replacement is in place.
pub(crate) const OLD_SUFFIX: &str = ".hubold";

fn transfer_slots() -> &'static tokio::sync::Semaphore {
    static SLOTS: OnceLock<tokio::sync::Semaphore> = OnceLock::new();
    SLOTS.get_or_init(|| tokio::sync::Semaphore::new(MAX_TRANSFERS))
}

/// Progress of a transfer.
#[derive(Clone, Copy, Debug)]
pub struct ProgressPayload {
    /// Bytes received so far; goes back when a retry discards a partial transfer.
    pub received: u64,
    /// Size the server announced (0 when unknown, and for `install_files`).
    pub total: u64,
    /// Bytes per second since the transfer started.
    pub per_second: u64,
}

/// Where a transfer reports its progress, at most every 100 ms.
pub type ProgressFn = Arc<dyn Fn(ProgressPayload) + Send + Sync>;

pub(crate) fn host_allowed(url: &reqwest::Url, hosts: &[&str]) -> bool {
    url.scheme() == "https" && url.host_str().is_some_and(|h| hosts.contains(&h))
}

fn is_listed(owner: &str, repo: &str) -> bool {
    REPOSITORIES
        .iter()
        .any(|listed| listed.owner.eq_ignore_ascii_case(owner) && listed.name.eq_ignore_ascii_case(repo))
}

fn segments(url: &reqwest::Url) -> Vec<&str> {
    url.path_segments().map(|parts| parts.collect()).unwrap_or_default()
}

/// Commits seen as the head of a branch of one of REPOSITORIES, as
/// "owner/repository/commit" in lower case (see `remember_branch_head`).
fn branch_heads() -> &'static Mutex<HashSet<String>> {
    static HEADS: OnceLock<Mutex<HashSet<String>>> = OnceLock::new();
    HEADS.get_or_init(Default::default)
}

fn head_key(owner: &str, repo: &str, commit: &str) -> String {
    format!("{}/{}/{}", owner, repo, commit).to_ascii_lowercase()
}

/// Records the head commit from the API's answer for
/// `/repos/<owner>/<repository>/branches/<branch>`.
fn remember_branch_head(url: &reqwest::Url, body: &[u8]) {
    let parts = segments(url);
    if url.host_str() != Some("api.github.com")
        || url.query().is_some()
        || parts.len() < 5
        || parts[0] != "repos"
        || parts[3] != "branches"
        || !is_listed(parts[1], parts[2])
    {
        return;
    }
    let commit = serde_json::from_slice::<serde_json::Value>(body)
        .ok()
        .and_then(|json| json.pointer("/commit/sha")?.as_str().map(String::from));
    if let Some(commit) = commit.filter(|c| c.len() == 40 && is_hex(c)) {
        branch_heads()
            .lock()
            .unwrap()
            .insert(head_key(parts[1], parts[2], &commit));
    }
}

/// The branch the Hub reads files from by name.
const BRANCHES: [&str; 1] = ["main"];

/// Whether a git reference, `rest` being the path from it on, is the branch the Hub reads
/// from or a commit recorded by `remember_branch_head`.
// GitHub serves fork commits and pull requests under the repository's own name
fn reference_allowed(owner: &str, repo: &str, rest: &[&str]) -> bool {
    let Some(first) = rest.first() else { return false };
    BRANCHES.contains(first)
        || (first.len() == 40
            && is_hex(first)
            && branch_heads().lock().unwrap().contains(&head_key(owner, repo, first)))
}

/// Anything served from GITHUB_HOSTS must be published by one of REPOSITORIES.
fn source_allowed(url: &reqwest::Url) -> bool {
    let Some(host) = url.host_str().filter(|h| GITHUB_HOSTS.contains(h)) else {
        return true;
    };
    let parts = segments(url);
    if parts.len() < 3 || !is_listed(parts[0], parts[1]) {
        return false;
    }
    match host {
        // Release assets only: releases belong to the repository itself, unlike its archives
        "github.com" => matches!(
            parts[2..],
            ["releases", "download", _, _, ..] | ["releases", "latest", "download", _, ..]
        ),
        "raw.githubusercontent.com" => parts.len() >= 4 && reference_allowed(parts[0], parts[1], &parts[2..]),
        "codeload.github.com" => {
            parts.len() >= 4 && parts[2] == "zip" && reference_allowed(parts[0], parts[1], &parts[3..])
        }
        _ => false,
    }
}

/// Where a request may be sent on to: anywhere a download or a read may start, under the
/// same rules, or where GitHub serves release assets from.
pub(crate) fn redirect_allowed(url: &reqwest::Url) -> bool {
    [&DOWNLOAD_HOSTS[..], &READ_HOSTS[..], &ASSET_HOSTS[..]]
        .iter()
        .any(|hosts| host_allowed(url, hosts))
        && source_allowed(url)
}

pub(crate) fn parse_url(url: &str, hosts: &[&str]) -> Result<reqwest::Url, String> {
    let parsed = reqwest::Url::parse(url).map_err(|e| format!("Invalid URL {url}: {e}"))?;
    if host_allowed(&parsed, hosts) {
        Ok(parsed)
    } else {
        Err(format!("Refusing to download from {url}"))
    }
}

fn parse_download_url(url: &str) -> Result<reqwest::Url, String> {
    let parsed = parse_url(url, &DOWNLOAD_HOSTS)?;
    if source_allowed(&parsed) {
        Ok(parsed)
    } else {
        Err(format!("Refusing to download from {url}: not published by OpenTaiko"))
    }
}

// ---------------------------------------------------------------------------------------
// Retries
// ---------------------------------------------------------------------------------------

/// Why one attempt failed, and whether trying again can help.
#[derive(Debug)]
enum Failure {
    /// A dropped connection, a server error, a timeout or rate limiting.
    Retry {
        after: Option<Duration>,
        status: Option<u16>,
        message: String,
    },
    /// Anything another attempt would repeat, such as a missing file or a full disk.
    Fatal { status: Option<u16>, message: String },
}

fn is_retryable_status(status: u16) -> bool {
    status == 408 || status == 429 || (500..600).contains(&status)
}

/// How long a server asks to be left alone: a number of seconds, or a date.
fn retry_after(headers: &reqwest::header::HeaderMap) -> Option<Duration> {
    let value = headers.get(reqwest::header::RETRY_AFTER)?.to_str().ok()?.trim();
    if let Ok(secs) = value.parse::<u64>() {
        return Some(Duration::from_secs(secs));
    }
    let until = jiff::fmt::rfc2822::DateTimeParser::new().parse_timestamp(value).ok()?;
    let wait = until.as_second() - jiff::Timestamp::now().as_second();
    Some(Duration::from_secs(u64::try_from(wait).unwrap_or(0)))
}

/// When each host may next be asked, after one asked to be left alone for a while.
fn host_pauses() -> &'static Mutex<std::collections::HashMap<String, Instant>> {
    static PAUSES: OnceLock<Mutex<std::collections::HashMap<String, Instant>>> = OnceLock::new();
    PAUSES.get_or_init(Default::default)
}

/// Holds back every transfer to the host.
fn pause_host(url: &reqwest::Url, pause: Duration) {
    let Some(host) = url.host_str() else { return };
    let until = Instant::now() + pause.min(MAX_RETRY_AFTER);
    let mut pauses = host_pauses().lock().unwrap_or_else(|e| e.into_inner());
    let entry = pauses.entry(host.to_string()).or_insert(until);
    *entry = (*entry).max(until);
}

/// How long the host still asks to be left alone, if it does.
fn host_pause_left(url: &reqwest::Url) -> Option<Duration> {
    let until = url.host_str().and_then(|host| {
        host_pauses()
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(host)
            .copied()
    })?;
    Some(until.saturating_duration_since(Instant::now())).filter(|wait| !wait.is_zero())
}

/// A transfer slot, taken once the host no longer asks for a pause.
// checked again with the slot held: the wait for it can be long
async fn take_slot(url: &reqwest::Url, cancel: &CancelToken) -> Result<tokio::sync::SemaphorePermit<'static>, Failure> {
    loop {
        if let Some(wait) = host_pause_left(url) {
            unless_cancelled(tokio::time::sleep(wait), cancel).await?;
        }
        let slot = unless_cancelled(transfer_slots().acquire(), cancel)
            .await?
            .map_err(|e| Failure::Fatal {
                status: None,
                message: e.to_string(),
            })?;
        if host_pause_left(url).is_none() {
            return Ok(slot);
        }
    }
}

fn status_failure(url: &str, response: &reqwest::Response) -> Failure {
    let status = response.status().as_u16();
    let message = format!("Download of {url} failed: HTTP {status}");
    if is_retryable_status(status) {
        Failure::Retry {
            after: retry_after(response.headers()),
            status: Some(status),
            message,
        }
    } else {
        Failure::Fatal {
            status: Some(status),
            message,
        }
    }
}

/// Exponential, capped, with up to a quarter added at random so parallel downloads that
/// failed together do not all retry in the same instant.
fn backoff(attempt: u32, retry_after: Option<Duration>) -> Duration {
    let exponential = BASE_DELAY.saturating_mul(1u32 << (attempt - 1).min(16)).min(MAX_DELAY);
    let jitter_permille = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .map(|d| d.subsec_nanos() % 250)
        .unwrap_or(0);
    let jittered = exponential + exponential * jitter_permille / 1000;
    match retry_after {
        Some(asked) => jittered.max(asked.min(MAX_RETRY_AFTER)),
        None => jittered,
    }
}

fn with_suffix(dest: &Path, suffix: &str) -> PathBuf {
    let mut name = dest.file_name().map(|n| n.to_os_string()).unwrap_or_default();
    name.push(suffix);
    dest.with_file_name(name)
}

fn part_path(dest: &Path) -> PathBuf {
    with_suffix(dest, PART_SUFFIX)
}

/// Waits for `work`, or fails with CANCELLED the moment the operation is cancelled.
async fn unless_cancelled<T>(work: impl std::future::Future<Output = T>, cancel: &CancelToken) -> Result<T, Failure> {
    tokio::select! {
        done = work => Ok(done),
        () = cancel.cancelled() => Err(cancelled()),
    }
}

/// One attempt: streams `url` into `part`. `on_total` gets the announced size (0 when
/// the server sends none), `on_bytes` every chunk. With `hash` and an announced size, returns
/// the file's git blob hash, worked out as it arrives.
async fn fetch_once(
    url: &reqwest::Url,
    part: &Path,
    cancel: &CancelToken,
    hash: bool,
    on_total: &mut (dyn FnMut(u64) + Send),
    on_bytes: &mut (dyn FnMut(i64) + Send),
) -> Result<Option<String>, Failure> {
    let label = url.as_str();
    let request = client()
        .map_err(|message| Failure::Fatal { status: None, message })?
        .get(url.clone())
        .send();
    let mut response = unless_cancelled(request, cancel).await?.map_err(|e| Failure::Retry {
        after: None,
        status: None,
        message: format!("Download of {label} failed: {e}"),
    })?;
    if response.status().is_redirection() {
        let to = response
            .headers()
            .get(reqwest::header::LOCATION)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("?");
        return Err(Failure::Fatal {
            status: None,
            message: format!("Download of {label} was sent to {to}, which is refused"),
        });
    }
    if !response.status().is_success() {
        return Err(status_failure(label, &response));
    }
    let announced = response.content_length();
    on_total(announced.unwrap_or(0));
    let mut hasher = announced.filter(|_| hash).map(git_hasher);

    let io_error = |e: std::io::Error| Failure::Fatal {
        status: None,
        message: format!("Could not write {}: {e}", part.display()),
    };
    let mut file = tokio::io::BufWriter::new(tokio::fs::File::create(part).await.map_err(io_error)?);
    let mut received: u64 = 0;
    while let Some(chunk) = unless_cancelled(response.chunk(), cancel)
        .await?
        .map_err(|e| Failure::Retry {
            after: None,
            status: None,
            message: format!("Download of {label} failed: {e}"),
        })?
    {
        file.write_all(&chunk).await.map_err(io_error)?;
        if let Some(hasher) = hasher.as_mut() {
            hasher.update(&chunk);
        }
        received += chunk.len() as u64;
        on_bytes(chunk.len() as i64);
    }
    file.flush().await.map_err(io_error)?;
    // hyper fails a short body before this; the hash above must be a whole file's
    if announced.is_some_and(|len| len != received) {
        return Err(Failure::Retry {
            after: None,
            status: None,
            message: format!("Download of {label} was cut short"),
        });
    }
    Ok(hasher.map(|hasher| hex::encode(hasher.finalize())))
}

/// Downloads `url` to `part_path(dest)`, retrying what can be retried. The partial file is
/// removed on failure; on success it is left for the caller to move into place.
async fn fetch_to_part(
    url: &reqwest::Url,
    dest: &Path,
    git_sha: Option<&str>,
    attempts: u32,
    cancel: &CancelToken,
    on_total: &mut (dyn FnMut(u64) + Send),
    on_bytes: &mut (dyn FnMut(i64) + Send),
) -> Result<PathBuf, Failure> {
    let part = part_path(dest);
    let mut attempt = 1;
    loop {
        if cancel.is_cancelled() {
            return Err(cancelled());
        }
        let mut counted: i64 = 0;
        let mut count = |n: i64| {
            counted += n;
            on_bytes(n);
        };
        let fetched = async {
            // Held for this attempt only, not through the pause before a retry
            let _slot = take_slot(url, cancel).await?;
            let hashed = fetch_once(url, &part, cancel, git_sha.is_some(), on_total, &mut count).await?;
            verify(&part, git_sha, hashed.as_deref(), url).await
        }
        .await;
        match fetched {
            Ok(()) => return Ok(part),
            Err(failure) => {
                // Bytes of a discarded attempt no longer count
                if counted != 0 {
                    on_bytes(-counted);
                }
                let _ = tokio::fs::remove_file(&part).await;
                match failure {
                    Failure::Retry { after, message, .. } if attempt < attempts => {
                        if let Some(after) = after {
                            pause_host(url, after);
                        }
                        let delay = backoff(attempt, after);
                        log::warn!(
                            "{message} (attempt {attempt}/{attempts}), retrying in {} ms",
                            delay.as_millis()
                        );
                        if !sleep_unless_cancelled(delay, cancel).await {
                            return Err(cancelled());
                        }
                        attempt += 1;
                    }
                    other => return Err(other),
                }
            }
        }
    }
}

/// Checks the file against its git blob hash, when that is known, before it replaces anything.
// `hashed`: worked out during the download; otherwise the file is read back
async fn verify(part: &Path, git_sha: Option<&str>, hashed: Option<&str>, url: &reqwest::Url) -> Result<(), Failure> {
    let Some(sha) = git_sha else { return Ok(()) };
    let matches = match hashed {
        Some(hashed) => hashed.eq_ignore_ascii_case(sha),
        None => has_git_sha(part, sha).await.map_err(|e| Failure::Fatal {
            status: None,
            message: format!("Could not read {}: {e}", part.display()),
        })?,
    };
    if matches {
        Ok(())
    } else {
        Err(Failure::Retry {
            after: None,
            status: None,
            message: format!("Download of {url} does not match the expected file"),
        })
    }
}

fn cancelled() -> Failure {
    Failure::Fatal {
        status: None,
        message: CANCELLED.to_string(),
    }
}

/// Waits `delay`, returning early (and false) once the operation is cancelled.
async fn sleep_unless_cancelled(delay: Duration, cancel: &CancelToken) -> bool {
    unless_cancelled(tokio::time::sleep(delay), cancel).await.is_ok()
}

/// Moves each downloaded `(part, destination)` into place, all of them or none. Old files are
/// set aside until every new one is in place. Partial files are removed either way.
fn commit(files: &[(PathBuf, PathBuf)]) -> Result<(), String> {
    // The startup sweep waits for this, and this for it (see commit_lock)
    let _commits = commit_lock();
    let mut placed: Vec<(&Path, Option<PathBuf>)> = Vec::new();
    let mut failure = None;
    // these keep their .hubold copy
    let mut not_restored = Vec::new();
    let mut restore = |undone: std::io::Result<()>, dest: &Path| {
        if let Err(e) = undone {
            log::error!("Could not put {} back after a failed update: {e}", dest.display());
            not_restored.push(dest.display().to_string());
        }
    };
    for (part, dest) in files {
        let old = dest.exists().then(|| with_suffix(dest, OLD_SUFFIX));
        if let Some(old) = &old {
            if let Err(e) = std::fs::rename(dest, old) {
                failure = Some(format!("Could not replace {}: {e}", dest.display()));
                break;
            }
            // dated now: the startup sweep (guard.rs) goes by the date
            mark_set_aside(old);
        }
        if let Err(e) = std::fs::rename(part, dest) {
            if let Some(old) = &old {
                restore(std::fs::rename(old, dest), dest);
            }
            failure = Some(format!("Could not write {}: {e}", dest.display()));
            break;
        }
        placed.push((dest, old));
    }
    let Some(failure) = failure else {
        for old in placed.into_iter().filter_map(|(_, old)| old) {
            let _ = std::fs::remove_file(old);
        }
        return Ok(());
    };
    for (dest, old) in placed.into_iter().rev() {
        let undone = match old {
            Some(old) => std::fs::rename(old, dest),
            None => std::fs::remove_file(dest),
        };
        restore(undone, dest);
    }
    for (part, _) in files {
        let _ = std::fs::remove_file(part);
    }
    if not_restored.is_empty() {
        Err(failure)
    } else {
        // the next start puts them back
        crate::guard::mark_cut_off();
        Err(format!(
            "{failure}. Could not put back as they were: {}",
            not_restored.join(", ")
        ))
    }
}

/// Held while a commit moves files into place, and by the startup sweep while it looks at a
/// folder's files.
pub(crate) fn commit_lock() -> std::sync::MutexGuard<'static, ()> {
    static COMMITS: Mutex<()> = Mutex::new(());
    COMMITS.lock().unwrap_or_else(|e| e.into_inner())
}

pub(crate) fn touch(path: &Path) -> std::io::Result<()> {
    std::fs::File::options()
        .write(true)
        .open(path)?
        .set_modified(SystemTime::now())
}

fn mark_set_aside(path: &Path) {
    if let Err(e) = touch(path) {
        log::warn!("Could not date {}: {e}", path.display());
    }
}

/// True when `path` was last changed at least `age` ago.
pub(crate) fn older_than(path: &Path, age: Duration) -> bool {
    std::fs::metadata(path)
        .and_then(|meta| meta.modified())
        .ok()
        .and_then(|modified| modified.elapsed().ok())
        .is_some_and(|elapsed| elapsed >= age)
}

/// A cached answer nothing asked for in this long is removed.
const CACHE_UNUSED: Duration = Duration::from_secs(180 * 24 * 60 * 60);

/// Removes cached answers no longer asked for, and temporary files a crash left.
// an answer in use is dated each time it is served (see `read_cached`)
pub fn prune_cache(dir: &Path) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    for entry in entries.flatten() {
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().into_owned();
        let stale = if name.ends_with(".tmp") {
            older_than(&path, Duration::from_secs(24 * 60 * 60))
        } else {
            name.ends_with(".entry") && older_than(&path, CACHE_UNUSED)
        };
        if stale {
            if let Err(e) = std::fs::remove_file(&path) {
                log::warn!("Could not remove {}: {}", path.display(), e);
            }
        }
    }
}

/// The error of a failed transfer, with its HTTP status when the server gave one.
fn failure_error(failure: Failure) -> Error {
    let (Failure::Retry { status, message, .. } | Failure::Fatal { status, message }) = failure;
    match status {
        Some(status) => Error::Http { status, message },
        None => Error::from(message),
    }
}

/// Sends progress at most every PROGRESS_INTERVAL. Shared by concurrent transfers.
struct Progress {
    channel: ProgressFn,
    total: u64,
    started: Instant,
    last_sent: Instant,
    received: i64,
}

impl Progress {
    fn new(channel: ProgressFn) -> Self {
        Self {
            channel,
            total: 0,
            started: Instant::now(),
            last_sent: Instant::now(),
            received: 0,
        }
    }

    fn add(&mut self, n: i64) {
        self.received += n;
        if self.last_sent.elapsed() >= PROGRESS_INTERVAL {
            self.flush();
        }
    }

    fn flush(&mut self) {
        let secs = self.started.elapsed().as_secs_f64();
        let received = self.received.max(0) as u64;
        (self.channel)(ProgressPayload {
            received,
            total: self.total,
            per_second: if secs > 0.0 { (received as f64 / secs) as u64 } else { 0 },
        });
        self.last_sent = Instant::now();
    }
}

// ---------------------------------------------------------------------------------------
// Operations
// ---------------------------------------------------------------------------------------

/// Downloads one file to `path`, a path the Hub manages. Dropped connections, server errors
/// and rate limiting are retried, anything else fails at once. `job`: see jobs.rs.
pub async fn download_file(
    guard: &Guard,
    jobs: &Jobs,
    job: Option<&str>,
    url: &str,
    path: &Path,
    attempts: u32,
    on_progress: ProgressFn,
) -> Result<()> {
    let parsed = parse_download_url(url)?;
    let cancel = jobs.token(job);
    let dest = guard.checked(path)?;
    let _claim = claim(&[&dest])?;
    let progress = Mutex::new(Progress::new(on_progress));
    let mut set_total = |total: u64| progress.lock().unwrap().total = total;
    let mut add = |n: i64| progress.lock().unwrap().add(n);
    let part = fetch_to_part(&parsed, &dest, None, attempts, &cancel, &mut set_total, &mut add)
        .await
        .map_err(failure_error)?;
    let _moving = jobs.in_flight();
    // once counted in flight: a close may have found nothing in flight a moment before
    if let Err(e) = cancel.check().and_then(|()| jobs.check_not_closing()) {
        let _ = tokio::fs::remove_file(&part).await;
        return Err(e.into());
    }
    blocking(move || commit(&[(part, dest)])).await?;
    progress.lock().unwrap().flush();
    Ok(())
}

/// A file's git blob hash, read 64 KiB at a time.
fn git_blob_sha1_of_file(path: &Path) -> std::io::Result<String> {
    use std::io::Read;
    let mut file = std::fs::File::open(path)?;
    let mut hasher = git_hasher(file.metadata()?.len());
    let mut buffer = vec![0u8; 64 * 1024];
    loop {
        let read = file.read(&mut buffer)?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
    }
    Ok(hex::encode(hasher.finalize()))
}

/// True when `path` holds the file whose git blob hash is `sha`.
async fn has_git_sha(path: &Path, sha: &str) -> std::io::Result<bool> {
    let (path, sha) = (path.to_path_buf(), sha.to_string());
    tokio::task::spawn_blocking(move || git_blob_sha1_of_file(&path).map(|hash| hash.eq_ignore_ascii_case(&sha)))
        .await
        .map_err(std::io::Error::other)?
}

async fn is_unchanged(dest: &Path, git_sha: Option<&str>, size: Option<u64>) -> bool {
    let Some(sha) = git_sha else { return false };
    if let Some(size) = size {
        if !tokio::fs::metadata(dest).await.is_ok_and(|meta| meta.len() == size) {
            return false;
        }
    }
    has_git_sha(dest, sha).await.unwrap_or(false)
}

/// Destinations being downloaded to, across every call.
fn destinations_in_flight() -> &'static Mutex<HashSet<Vec<String>>> {
    static DESTINATIONS: OnceLock<Mutex<HashSet<Vec<String>>>> = OnceLock::new();
    DESTINATIONS.get_or_init(Default::default)
}

/// Destinations a call downloads to, released when it ends: two downloads into one file would
/// share its partial file.
struct Claim(Vec<Vec<String>>);

impl Drop for Claim {
    fn drop(&mut self) {
        let mut in_flight = destinations_in_flight().lock().unwrap_or_else(|e| e.into_inner());
        for key in &self.0 {
            in_flight.remove(key);
        }
    }
}

fn claim(dests: &[&Path]) -> Result<Claim, String> {
    let keys: Vec<Vec<String>> = dests.iter().map(|dest| path_key(dest)).collect();
    let mut in_flight = destinations_in_flight().lock().unwrap_or_else(|e| e.into_inner());
    if let Some(taken) = keys.iter().position(|key| in_flight.contains(key)) {
        return Err(format!("{} is already being downloaded", dests[taken].display()));
    }
    in_flight.extend(keys.iter().cloned());
    Ok(Claim(keys))
}

/// Downloads a set of files into `dest_root`, FILE_CONCURRENCY at a time. Returns how many
/// were placed; identical files are kept, and optional ones may be missing upstream.
///
/// Nothing is replaced until every file has arrived beside its destination (see `commit`).
pub async fn install_files(
    guard: &Guard,
    jobs: &Jobs,
    job: Option<&str>,
    dest_root: &Path,
    entries: Vec<InstallEntry>,
    on_progress: ProgressFn,
) -> Result<usize> {
    let root = guard.checked(dest_root)?;
    let cancel = jobs.token(job);
    tokio::fs::create_dir_all(&root)
        .await
        .map_err(|e| format!("Could not create {}: {e}", root.display()))?;

    // everything is validated before the first request; a file listed twice is fetched once
    let mut files: Vec<(InstallEntry, reqwest::Url, PathBuf)> = Vec::with_capacity(entries.len());
    let mut keys: HashSet<Vec<String>> = HashSet::new();
    for entry in entries {
        let url = parse_download_url(&entry.url)?;
        let dest = crate::library::resolve_entry_inside(&root, &entry.rel_path)?;
        if keys.insert(path_key(&dest)) {
            files.push((entry, url, dest));
        }
    }
    let _claim = claim(&files.iter().map(|(_, _, dest)| dest.as_path()).collect::<Vec<_>>())?;

    let progress = Arc::new(Mutex::new(Progress::new(on_progress)));
    let permits = Arc::new(tokio::sync::Semaphore::new(FILE_CONCURRENCY));
    let mut tasks = tokio::task::JoinSet::new();
    for (entry, url, dest) in &files {
        let (url, dest, git_sha, size, optional) = (
            url.clone(),
            dest.clone(),
            entry.git_sha.clone(),
            entry.size,
            entry.optional,
        );
        let progress = progress.clone();
        let permits = permits.clone();
        let cancel = cancel.clone();
        tasks.spawn(async move {
            let _permit = permits.acquire_owned().await.map_err(|e| Error::from(e.to_string()))?;
            cancel.check()?;
            if is_unchanged(&dest, git_sha.as_deref(), size).await {
                return Ok(None);
            }
            if let Some(parent) = dest.parent() {
                tokio::fs::create_dir_all(parent)
                    .await
                    .map_err(|e| Error::from(format!("Could not create {}: {e}", parent.display())))?;
            }
            // callers measure against the size the catalog gives
            let mut ignore_total = |_: u64| {};
            let mut add = |n: i64| progress.lock().unwrap().add(n);
            match fetch_to_part(
                &url,
                &dest,
                git_sha.as_deref(),
                DEFAULT_ATTEMPTS,
                &cancel,
                &mut ignore_total,
                &mut add,
            )
            .await
            {
                Ok(part) => Ok(Some((part, dest))),
                Err(Failure::Fatal { status: Some(404), .. }) if optional => Ok(None),
                Err(failure) => Err(failure_error(failure)),
            }
        });
    }

    let mut arrived = Vec::new();
    let mut error: Option<Error> = None;
    while let Some(joined) = tasks.join_next().await {
        match joined.map_err(|e| Error::from(e.to_string())).and_then(|r| r) {
            Ok(file) => arrived.extend(file),
            Err(e) => {
                if error.is_none() {
                    error = Some(e);
                    tasks.abort_all();
                }
            }
        }
    }

    if let Some(e) = error {
        // Aborted transfers cannot clean up after themselves
        for (_, _, dest) in &files {
            let _ = tokio::fs::remove_file(part_path(dest)).await;
        }
        return Err(e);
    }

    let _moving = jobs.in_flight();
    // as in download_file
    if let Err(e) = cancel.check().and_then(|()| jobs.check_not_closing()) {
        for (part, _) in &arrived {
            let _ = tokio::fs::remove_file(part).await;
        }
        return Err(e.into());
    }
    let placed = arrived.len();
    blocking(move || commit(&arrived)).await?;
    progress.lock().unwrap().flush();
    Ok(placed)
}

#[derive(Serialize, Deserialize, Default)]
struct CacheMeta {
    etag: Option<String>,
    last_modified: Option<String>,
    /// The URL the copy is of, for an entry kept under another key (see `cache_key`).
    #[serde(default)]
    url: Option<String>,
}

/// What a cached copy is kept under: a tree read at a commit never changes, and only the
/// newest is kept per repository.
fn cache_key(url: &reqwest::Url) -> Option<String> {
    let parts = segments(url);
    match parts.as_slice() {
        ["repos", owner, repo, "git", "trees", commit]
            if url.host_str() == Some("api.github.com") && commit.len() == 40 && is_hex(commit) =>
        {
            Some(format!("tree:{owner}/{repo}").to_ascii_lowercase())
        }
        _ => None,
    }
}

/// The file a cached answer is kept in, details and body together so they always match.
fn cache_entry(dir: &Path, key: &str) -> PathBuf {
    dir.join(format!("{}.entry", hex::encode(Sha1::digest(key.as_bytes()))))
}

fn encode_entry(meta: &CacheMeta, body: &[u8]) -> Vec<u8> {
    let meta = serde_json::to_vec(meta).unwrap_or_default();
    let mut entry = Vec::with_capacity(4 + meta.len() + body.len());
    entry.extend_from_slice(&u32::try_from(meta.len()).unwrap_or(0).to_le_bytes());
    entry.extend_from_slice(&meta);
    entry.extend_from_slice(body);
    entry
}

fn decode_entry(entry: &[u8]) -> Option<(CacheMeta, Vec<u8>)> {
    let length = usize::try_from(u32::from_le_bytes(entry.get(..4)?.try_into().ok()?)).ok()?;
    let meta = serde_json::from_slice(entry.get(4..4 + length)?).ok()?;
    Some((meta, entry[4 + length..].to_vec()))
}

/// Fetches a catalog, a database or a GitHub API answer, keeping a copy on disk that a "not
/// modified" answer is served from. Offline or refused, the copy is served too, unless
/// `current` asks for GitHub's answer of now. `cache_dir` is `HubPaths::cache_dir`.
// a conditional request still counts against GitHub's hourly limit: a tree read at a commit
// is served from its copy without asking
pub async fn fetch_cached(cache_dir: &Path, url: &str, current: bool) -> Result<Vec<u8>> {
    let parsed = parse_url(url, &READ_HOSTS)?;
    let (body, from_before) = read_cached(cache_dir, url, parsed.clone(), current).await?;
    if !from_before {
        remember_branch_head(&parsed, &body);
    }
    Ok(body)
}

/// The body, and whether it is the copy kept from before rather than GitHub's answer now.
async fn read_cached(cache_dir: &Path, url: &str, parsed: reqwest::Url, current: bool) -> Result<(Vec<u8>, bool)> {
    let dir = cache_dir.join("http");
    let immutable = cache_key(&parsed);
    let entry_path = cache_entry(&dir, immutable.as_deref().unwrap_or(url));

    let cached = tokio::fs::read(&entry_path)
        .await
        .ok()
        .and_then(|entry| decode_entry(&entry))
        .filter(|(meta, _)| immutable.is_none() || meta.url.as_deref() == Some(url));
    if immutable.is_some() {
        if let Some((_, body)) = cached {
            let _ = touch(&entry_path);
            return Ok((body, false));
        }
    }
    let (cached_meta, cached_body) = cached.unzip();

    let mut request = client()?.get(parsed);
    if let Some(meta) = &cached_meta {
        if let Some(etag) = &meta.etag {
            request = request.header(reqwest::header::IF_NONE_MATCH, etag);
        }
        if let Some(modified) = &meta.last_modified {
            request = request.header(reqwest::header::IF_MODIFIED_SINCE, modified);
        }
    }

    let fresh = async {
        let response = request
            .send()
            .await
            .map_err(|e| (None, format!("Request to {url} failed: {e}")))?;
        let status = response.status();
        if status == reqwest::StatusCode::NOT_MODIFIED && cached_meta.is_some() {
            return Ok(None);
        }
        if !status.is_success() {
            return Err((Some(status.as_u16()), format!("HTTP error status: {}", status.as_u16())));
        }
        let header = |name: reqwest::header::HeaderName| {
            response
                .headers()
                .get(name)
                .and_then(|v| v.to_str().ok())
                .map(String::from)
        };
        let meta = CacheMeta {
            etag: header(reqwest::header::ETAG),
            last_modified: header(reqwest::header::LAST_MODIFIED),
            url: Some(url.to_string()),
        };
        let body = response
            .bytes()
            .await
            .map_err(|e| (None, format!("Request to {url} failed: {e}")))?;
        Ok(Some((meta, body.to_vec())))
    }
    .await;

    let (meta, body) = match fresh {
        Ok(Some(fresh)) => fresh,
        Ok(None) => {
            // Still in use: kept by `prune_cache`
            let _ = touch(&entry_path);
            return cached_body
                .map(|body| (body, false))
                .ok_or_else(|| format!("No cached copy of {url}").into());
        }
        Err((status, message)) => {
            let fall_back = !current && status.is_none_or(|s| s == 403 || is_retryable_status(s));
            if let Some(body) = cached_body.filter(|_| fall_back) {
                log::warn!("{message}; using the cached copy");
                return Ok((body, true));
            }
            return Err(match status {
                Some(status) => Error::Http { status, message },
                None => Error::from(message),
            });
        }
    };

    // best effort: a failure only costs the next request
    if meta.etag.is_some() || meta.last_modified.is_some() || immutable.is_some() {
        let entry = encode_entry(&meta, &body);
        if let Err(e) = blocking(move || write_atomic(&entry_path, &entry)).await {
            log::warn!("Could not cache {url}: {e}");
        }
    }
    Ok((body, false))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_listed_https_hosts_are_accepted() {
        let ok = |u: &str| host_allowed(&reqwest::Url::parse(u).unwrap(), &DOWNLOAD_HOSTS);
        assert!(ok("https://github.com/OpenTaiko/OpenTaiko/releases/download/v1/a.zip"));
        assert!(ok(
            "https://raw.githubusercontent.com/OpenTaiko/OpenTaiko-Soundtrack/main/x.tja"
        ));
        assert!(ok("https://codeload.github.com/OpenTaiko/OpenTaiko/zip/abc"));
        assert!(!ok("http://github.com/a.zip"));
        assert!(!ok("https://github.com.evil.example/a.zip"));
        assert!(!ok("https://example.com/a.zip"));
        assert!(!ok("file:///C:/Windows/notepad.exe"));
        // The API is read through fetch_cached, never downloaded to disk
        assert!(!ok("https://api.github.com/repos/x/y"));
        assert!(host_allowed(
            &reqwest::Url::parse("https://api.github.com/repos/x/y").unwrap(),
            &READ_HOSTS
        ));
    }

    #[test]
    fn only_listed_repositories_are_known() {
        assert!(is_listed("0AuBSQ", "OpenTaiko") && is_listed("opentaiko", "OPENTAIKO-SKINS"));
        assert!(!is_listed("OpenTaiko", "OpenTaiko") && !is_listed("0AuBSQ", "OpenTaiko-Hub"));
    }

    #[test]
    fn downloads_come_only_from_opentaiko_repositories() {
        let ok = |u: &str| parse_download_url(u).is_ok();
        assert!(ok(
            "https://github.com/OpenTaiko/OpenTaiko-Skins/releases/download/system-assets/a.zip"
        ));
        assert!(ok("https://codeload.github.com/0AuBSQ/OpenTaiko/zip/main"));
        assert!(ok(
            "https://raw.githubusercontent.com/opentaiko/OpenTaiko-Soundtrack/main/x.tja"
        ));
        assert!(ok("https://opentaiko.github.io/hof.db3"));
        assert!(!ok(
            "https://raw.githubusercontent.com/someone/payload/main/OpenTaiko.exe"
        ));
        assert!(!ok("https://github.com/someone/OpenTaiko/releases/download/v1/a.zip"));
        assert!(!ok("https://codeload.github.com/OpenTaikoFork/OpenTaiko/zip/main"));
        // Signed asset links name no account, so they are only followed as redirects
        assert!(!ok(
            "https://objects.githubusercontent.com/github-production-release-asset/1"
        ));
    }

    #[test]
    fn a_fork_commit_under_an_opentaiko_name_is_refused() {
        let ok = |u: &str| parse_download_url(u).is_ok();
        let commit = "0b6a51e1d2c3b4a5968778695a4b3c2d1e0f1a2b";
        let raw = format!("https://raw.githubusercontent.com/OpenTaiko/OpenTaiko-Soundtrack/{commit}/README.md");
        let zip = format!("https://codeload.github.com/0AuBSQ/OpenTaiko/zip/{commit}");
        assert!(!ok(&raw));
        assert!(!ok(&zip));
        assert!(!ok(
            "https://raw.githubusercontent.com/OpenTaiko/OpenTaiko-Soundtrack/0b6a51e/README.md"
        ));
        // every spelling of a pull request, which GitHub serves
        for reference in [
            "refs/pull/22/head",
            "pull/22/head",
            "pull/22/merge",
            "refs%2Fpull%2F22%2Fhead",
            "PULL/22/head",
        ] {
            assert!(
                !ok(&format!(
                    "https://raw.githubusercontent.com/OpenTaiko/OpenTaiko-Soundtrack/{reference}/README.md"
                )),
                "{reference}"
            );
            assert!(
                !ok(&format!("https://codeload.github.com/0AuBSQ/OpenTaiko/zip/{reference}")),
                "{reference}"
            );
        }
        // any other name
        for reference in [
            "refs/heads/main",
            "refs/tags/v1",
            "v0.6.0",
            "feature",
            "HEAD",
            "Main",
            "main%2F..%2Fpull",
        ] {
            assert!(
                !ok(&format!(
                    "https://raw.githubusercontent.com/OpenTaiko/OpenTaiko-Soundtrack/{reference}/x.tja"
                )),
                "{reference}"
            );
        }
        assert!(!ok("https://github.com/OpenTaiko/OpenTaiko/archive/main.zip"));
        assert!(!ok("https://github.com/OpenTaiko/OpenTaiko/raw/main/a.exe"));

        // Once the API named it the head of one of the repository's branches, it is the
        // repository's own, and only that repository's
        let branch = reqwest::Url::parse("https://api.github.com/repos/0AuBSQ/OpenTaiko/branches/main").unwrap();
        remember_branch_head(
            &branch,
            format!(r#"{{"name":"main","commit":{{"sha":"{commit}"}}}}"#).as_bytes(),
        );
        assert!(ok(&zip));
        assert!(!ok(&raw));

        // Only a branch's answer counts: the commits endpoint resolves fork commits too
        let other = "1111111111111111111111111111111111111111";
        let commits = reqwest::Url::parse(&format!(
            "https://api.github.com/repos/OpenTaiko/OpenTaiko/commits/{other}"
        ))
        .unwrap();
        remember_branch_head(&commits, format!(r#"{{"commit":{{"sha":"{other}"}}}}"#).as_bytes());
        assert!(!ok(&format!(
            "https://codeload.github.com/OpenTaiko/OpenTaiko/zip/{other}"
        )));
    }

    #[test]
    fn a_file_set_aside_is_dated_when_it_was_set_aside() {
        let tmp = tempfile::tempdir().unwrap();
        let old = tmp.path().join("song.ogg.hubold");
        std::fs::write(&old, "old").unwrap();
        let year_ago = SystemTime::now() - Duration::from_secs(365 * 24 * 60 * 60);
        std::fs::File::options()
            .write(true)
            .open(&old)
            .unwrap()
            .set_modified(year_ago)
            .unwrap();
        mark_set_aside(&old);
        let age = SystemTime::now()
            .duration_since(std::fs::metadata(&old).unwrap().modified().unwrap())
            .unwrap_or_default();
        assert!(age < Duration::from_secs(60), "{age:?}");
        assert_eq!(std::fs::read_to_string(&old).unwrap(), "old");
    }

    #[test]
    fn a_failed_status_keeps_its_number() {
        let error = failure_error(Failure::Fatal {
            status: Some(404),
            message: "Download of x failed: HTTP 404".into(),
        });
        assert_eq!(error.cause_key(), Some("errors.not_found"));
        // out of retries
        let error = failure_error(Failure::Retry {
            after: None,
            status: Some(429),
            message: "Download of x failed: HTTP 429".into(),
        });
        assert_eq!(error.cause_key(), Some("errors.rate_limited"));
        assert!(failure_error(cancelled()).is_cancelled());
    }

    #[tokio::test]
    async fn a_download_from_or_to_elsewhere_is_refused() {
        let (guard, _hub) = crate::guard::test_guard();
        let inside = guard.paths().tmp_dir().unwrap().join("1a2b3c4d").join("f.bin");
        let outside = tempfile::tempdir().unwrap();
        let listed = "https://github.com/OpenTaiko/OpenTaiko-Hub/releases/download/v1/f.bin";
        for (url, dest) in [
            ("https://example.com/f.bin", inside),
            (listed, outside.path().join("f.bin")),
        ] {
            let progress: ProgressFn = Arc::new(|_| panic!("nothing is asked"));
            let refused = download_file(&guard, &Jobs::default(), None, url, &dest, 1, progress).await;
            assert!(refused.is_err(), "{url}");
        }
    }

    #[test]
    fn redirects_stay_with_github_and_the_same_accounts() {
        let ok = |u: &str| redirect_allowed(&reqwest::Url::parse(u).unwrap());
        assert!(ok(
            "https://release-assets.githubusercontent.com/github-production-release-asset/1"
        ));
        assert!(ok(
            "https://objects.githubusercontent.com/github-production-release-asset/1"
        ));
        assert!(ok("https://api.github.com/repositories/1/releases/latest"));
        assert!(ok(
            "https://github.com/OpenTaiko/OpenTaiko-Hub/releases/latest/download/a.zip"
        ));
        assert!(!ok(
            "https://github.com/someone/OpenTaiko/releases/latest/download/a.zip"
        ));
        assert!(!ok("https://example.com/a.zip"));
        assert!(!ok("http://objects.githubusercontent.com/a"));
    }

    #[test]
    fn only_transient_statuses_are_retried() {
        for status in [408, 429, 500, 502, 503, 504] {
            assert!(is_retryable_status(status), "{status}");
        }
        for status in [400, 401, 403, 404, 410] {
            assert!(!is_retryable_status(status), "{status}");
        }
    }

    #[test]
    fn the_delay_grows_is_capped_and_honours_retry_after() {
        let first = backoff(1, None);
        assert!(first >= BASE_DELAY && first <= BASE_DELAY * 5 / 4);
        let third = backoff(3, None);
        assert!(third >= BASE_DELAY * 4 && third <= BASE_DELAY * 5);
        assert!(backoff(20, None) <= MAX_DELAY * 5 / 4);
        assert!(backoff(1, Some(Duration::from_secs(60))) >= Duration::from_secs(60));
        assert!(backoff(1, Some(Duration::from_secs(3600))) <= MAX_RETRY_AFTER + MAX_DELAY);
    }

    #[test]
    fn a_partial_file_sits_next_to_its_destination() {
        let dest = Path::new("/songs/Pop/Song/song.ogg");
        assert_eq!(part_path(dest), Path::new("/songs/Pop/Song/song.ogg.hubpart"));
    }

    #[test]
    fn retry_after_is_read_as_seconds_or_as_a_date() {
        let read = |value: &str| {
            let mut headers = reqwest::header::HeaderMap::new();
            headers.insert(reqwest::header::RETRY_AFTER, value.parse().unwrap());
            retry_after(&headers)
        };
        assert_eq!(read("120"), Some(Duration::from_secs(120)));
        // a date already past means no wait
        assert_eq!(read("Sun, 06 Nov 1994 08:49:37 GMT"), Some(Duration::ZERO));
        let in_an_hour = jiff::Timestamp::now().as_second() + 3600;
        let date = jiff::Timestamp::from_second(in_an_hour)
            .unwrap()
            .strftime("%a, %d %b %Y %H:%M:%S GMT")
            .to_string();
        let wait = read(&date).unwrap().as_secs();
        assert!((3590..=3600).contains(&wait), "{date}: {wait}");
        assert_eq!(read("Sunday, 06-Nov-94 08:49:37 GMT"), None);
        assert_eq!(read("soon"), None);
    }

    #[tokio::test]
    async fn a_paused_host_holds_back_every_transfer_to_it() {
        let url = reqwest::Url::parse("https://paused.example/a").unwrap();
        let other = reqwest::Url::parse("https://other.example/a").unwrap();
        pause_host(&url, Duration::from_millis(300));
        assert!(host_pause_left(&other).is_none());
        assert!(host_pause_left(&url).is_some());
        let started = Instant::now();
        drop(take_slot(&url, &CancelToken::default()).await.unwrap());
        assert!(started.elapsed() >= Duration::from_millis(250));
        assert!(host_pause_left(&url).is_none());
    }

    /// A server on this machine standing in for GitHub: answers every request with
    /// `status` and `body`, and counts the requests.
    async fn serve(status: u16, body: &'static [u8]) -> (reqwest::Url, Arc<std::sync::atomic::AtomicUsize>) {
        serve_announcing(status, body, body.len()).await
    }

    /// `serve`, announcing `announced` bytes whatever the body holds.
    async fn serve_announcing(
        status: u16,
        body: &'static [u8],
        announced: usize,
    ) -> (reqwest::Url, Arc<std::sync::atomic::AtomicUsize>) {
        use std::sync::atomic::{AtomicUsize, Ordering};
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = reqwest::Url::parse(&format!("http://{}/file", listener.local_addr().unwrap())).unwrap();
        let requests = Arc::new(AtomicUsize::new(0));
        let counted = requests.clone();
        tokio::spawn(async move {
            while let Ok((mut socket, _)) = listener.accept().await {
                counted.fetch_add(1, Ordering::SeqCst);
                tokio::spawn(async move {
                    let mut request = Vec::new();
                    let mut buffer = [0u8; 1024];
                    while !request.windows(4).any(|w| w == b"\r\n\r\n") {
                        match socket.read(&mut buffer).await {
                            Ok(0) | Err(_) => return,
                            Ok(n) => request.extend_from_slice(&buffer[..n]),
                        }
                    }
                    let head =
                        format!("HTTP/1.1 {status} Test\r\nContent-Length: {announced}\r\nConnection: close\r\n\r\n");
                    let _ = socket.write_all(head.as_bytes()).await;
                    let _ = socket.write_all(body).await;
                    let _ = socket.shutdown().await;
                });
            }
        });
        (url, requests)
    }

    /// `fetch_to_part` without progress.
    async fn fetch(url: &reqwest::Url, dest: &Path, sha: Option<&str>, attempts: u32) -> Result<PathBuf, Failure> {
        let (mut total, mut bytes) = (|_: u64| {}, |_: i64| {});
        fetch_to_part(
            url,
            dest,
            sha,
            attempts,
            &CancelToken::default(),
            &mut total,
            &mut bytes,
        )
        .await
    }

    fn count(requests: &std::sync::atomic::AtomicUsize) -> usize {
        requests.load(std::sync::atomic::Ordering::SeqCst)
    }

    #[tokio::test]
    async fn a_download_matching_its_hash_is_kept_for_the_commit() {
        let tmp = tempfile::tempdir().unwrap();
        let dest = tmp.path().join("song.ogg");
        let body: &'static [u8] = b"the audio of a song";
        let (url, requests) = serve(200, body).await;
        let sha = crate::scan::git_blob_sha1(body);
        let part = fetch(&url, &dest, Some(&sha), 3).await.unwrap();
        assert_eq!(std::fs::read(&part).unwrap(), body);
        assert_eq!(count(&requests), 1);
        assert!(!dest.exists(), "nothing is placed before the commit");
    }

    // checked directly: a file that was not hashed is read back, and matches too
    #[tokio::test]
    async fn a_file_is_hashed_as_it_arrives() {
        let tmp = tempfile::tempdir().unwrap();
        let part = tmp.path().join("song.ogg.hubpart");
        // `git hash-object` of this content
        let body: &'static [u8] = b"hello\n";
        let (url, _) = serve(200, body).await;
        let (mut total, mut bytes) = (|_: u64| {}, |_: i64| {});
        let hashed = fetch_once(&url, &part, &CancelToken::default(), true, &mut total, &mut bytes).await;
        assert_eq!(
            hashed.ok().flatten().as_deref(),
            Some("ce013625030ba8dba906f756967f9e9ca394464a")
        );
        assert_eq!(std::fs::read(&part).unwrap(), body);
    }

    #[tokio::test]
    async fn a_download_cut_short_is_tried_again_then_dropped() {
        let tmp = tempfile::tempdir().unwrap();
        let dest = tmp.path().join("song.ogg");
        let body: &'static [u8] = b"half a song";
        let (url, requests) = serve_announcing(200, body, body.len() + 100).await;
        let failure = fetch(&url, &dest, None, 2).await;
        assert!(matches!(failure, Err(Failure::Retry { .. })));
        assert_eq!(count(&requests), 2);
        assert!(!part_path(&dest).exists());
    }

    #[tokio::test]
    async fn a_download_not_matching_its_hash_is_tried_again_then_dropped() {
        let tmp = tempfile::tempdir().unwrap();
        let dest = tmp.path().join("song.ogg");
        let (url, requests) = serve(200, b"another file").await;
        let sha = crate::scan::git_blob_sha1(b"the expected file");
        let failure = fetch(&url, &dest, Some(&sha), 2).await.unwrap_err();
        let message = failure_error(failure).to_string();
        assert!(message.contains("does not match"), "{message}");
        assert_eq!(count(&requests), 2);
        assert!(!part_path(&dest).exists());
    }

    #[tokio::test]
    async fn a_missing_file_is_not_asked_for_again() {
        let tmp = tempfile::tempdir().unwrap();
        let (url, requests) = serve(404, b"Not Found").await;
        let failure = fetch(&url, &tmp.path().join("box.def"), None, 5).await;
        assert!(matches!(failure, Err(Failure::Fatal { status: Some(404), .. })));
        assert_eq!(count(&requests), 1);
    }

    #[test]
    fn a_cached_answer_is_kept_whole_in_one_file() {
        let meta = CacheMeta {
            etag: Some("\"abc\"".into()),
            last_modified: None,
            url: Some("https://x/y".into()),
        };
        let entry = encode_entry(&meta, b"{\"tree\":[]}");
        let (read, body) = decode_entry(&entry).unwrap();
        assert_eq!(
            (read.etag.as_deref(), read.url.as_deref()),
            (Some("\"abc\""), Some("https://x/y"))
        );
        assert_eq!(body, b"{\"tree\":[]}");
        // Cut short, or not one at all: no copy rather than a wrong one
        assert!(decode_entry(&entry[..6]).is_none());
        assert!(decode_entry(b"{}").is_none());
    }

    #[test]
    fn a_tree_at_a_commit_is_kept_once_per_repository() {
        let key = |u: &str| cache_key(&reqwest::Url::parse(u).unwrap());
        let commit = "0123456789abcdef0123456789abcdef01234567";
        let other = "89abcdef0123456789abcdef0123456789abcdef";
        let tree = key(&format!(
            "https://api.github.com/repos/OpenTaiko/OpenTaiko-Soundtrack/git/trees/{commit}?recursive=1"
        ));
        assert_eq!(tree.as_deref(), Some("tree:opentaiko/opentaiko-soundtrack"));
        // Another commit of the same repository replaces it
        assert_eq!(
            key(&format!(
                "https://api.github.com/repos/OpenTaiko/OpenTaiko-Soundtrack/git/trees/{other}?recursive=1"
            )),
            tree
        );
        // A branch's tree changes, and is asked for again like any other answer
        assert_eq!(
            key("https://api.github.com/repos/OpenTaiko/OpenTaiko-Soundtrack/git/trees/main?recursive=1"),
            None
        );
        assert_eq!(
            key("https://api.github.com/repos/OpenTaiko/OpenTaiko-Soundtrack/branches/main"),
            None
        );
    }

    #[test]
    fn one_destination_is_downloaded_to_once_at_a_time() {
        let tmp = tempfile::tempdir().unwrap();
        let song = tmp.path().join("song.ogg");
        let first = claim(&[&song]).unwrap();
        assert!(claim(&[&tmp.path().join("other.ogg"), &song]).is_err());
        drop(first);
        assert!(claim(&[&song]).is_ok());
    }

    #[test]
    fn a_file_is_hashed_as_git_hashes_it() {
        let tmp = tempfile::tempdir().unwrap();
        let file = tmp.path().join("song.ogg");
        // Larger than one read, so the hash spans several
        let bytes: Vec<u8> = (0..200_000u32).map(|i| (i % 251) as u8).collect();
        std::fs::write(&file, &bytes).unwrap();
        assert_eq!(
            git_blob_sha1_of_file(&file).unwrap(),
            crate::scan::git_blob_sha1(&bytes)
        );
        // git hash-object of "hello\n"
        std::fs::write(&file, "hello\n").unwrap();
        assert_eq!(
            git_blob_sha1_of_file(&file).unwrap(),
            "ce013625030ba8dba906f756967f9e9ca394464a"
        );
    }

    #[test]
    fn a_commit_replaces_every_file_and_leaves_nothing_behind() {
        let tmp = tempfile::tempdir().unwrap();
        let (a, b) = (tmp.path().join("a.tja"), tmp.path().join("b.ogg"));
        std::fs::write(&a, "old a").unwrap();
        std::fs::write(part_path(&a), "new a").unwrap();
        std::fs::write(part_path(&b), "new b").unwrap();
        commit(&[(part_path(&a), a.clone()), (part_path(&b), b.clone())]).unwrap();
        assert_eq!(std::fs::read_to_string(&a).unwrap(), "new a");
        assert_eq!(std::fs::read_to_string(&b).unwrap(), "new b");
        assert_eq!(std::fs::read_dir(tmp.path()).unwrap().count(), 2);
    }

    #[test]
    fn a_commit_that_fails_midway_puts_everything_back() {
        let tmp = tempfile::tempdir().unwrap();
        let (a, b, c) = (
            tmp.path().join("a.tja"),
            tmp.path().join("b.ogg"),
            tmp.path().join("c.png"),
        );
        std::fs::write(&a, "old a").unwrap();
        std::fs::write(&b, "old b").unwrap();
        std::fs::write(part_path(&a), "new a").unwrap();
        // b's download is missing, so moving it in fails after a was replaced
        std::fs::write(part_path(&c), "new c").unwrap();
        let files = [
            (part_path(&a), a.clone()),
            (part_path(&b), b.clone()),
            (part_path(&c), c.clone()),
        ];
        assert!(commit(&files).is_err());
        assert_eq!(std::fs::read_to_string(&a).unwrap(), "old a");
        assert_eq!(std::fs::read_to_string(&b).unwrap(), "old b");
        assert!(!c.exists());
        // No partial or set-aside file is left
        let mut names: Vec<_> = std::fs::read_dir(tmp.path())
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        names.sort();
        assert_eq!(names, ["a.tja", "b.ogg"]);
    }

    #[test]
    fn each_url_has_its_own_cache_entry() {
        let dir = Path::new("/cache");
        let a = cache_entry(dir, "https://raw.githubusercontent.com/a.json");
        let b = cache_entry(dir, "https://raw.githubusercontent.com/b.json");
        assert_ne!(a, b);
        assert_eq!(a.parent(), Some(dir));
    }
}
