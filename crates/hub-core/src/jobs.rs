// long operations: cancel tokens and close handling

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use tokio_util::sync::CancellationToken;

pub use crate::error::CANCELLED;

/// How long "Close anyway" waits for work that must not be cut off (see `InFlight`).
const CLOSE_WAIT: Duration = Duration::from_secs(60);

struct Entry {
    token: CancelToken,
    /// False once ended. Kept: a step still running gets the same token.
    active: bool,
}

/// Running operations, and the close guard. Cheap to clone; the app keeps one.
#[derive(Clone, Default)]
pub struct Jobs(Arc<State>);

#[derive(Default)]
struct State {
    entries: Mutex<HashMap<String, Entry>>,
    /// The close question is shown.
    asking: AtomicBool,
    /// The window closes as soon as `in_flight` work is done.
    closing: AtomicBool,
    /// Work waited for instead of cut off (see `InFlight`).
    in_flight: AtomicUsize,
}

/// What the app does with a close request of its window.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CloseRequest {
    /// Nothing is running: close now.
    Close,
    /// Keep the window: a close is already under way, or the question is already shown.
    Hold,
    /// Keep the window and call `Jobs::close_when_settled`: files are still being moved.
    CloseWhenSettled,
    /// Keep the window and ask; on "close", call `Jobs::close_when_settled`. Either way
    /// call `Jobs::close_answered` once the question is gone.
    Ask,
}

/// A flag a step polls, or waits on. Steps run without a job id get one nobody can set.
#[derive(Clone, Default)]
pub struct CancelToken(CancellationToken);

impl CancelToken {
    pub fn is_cancelled(&self) -> bool {
        self.0.is_cancelled()
    }

    fn cancel(&self) {
        self.0.cancel();
    }

    /// Completes once cancelled, so a wait (a server that stopped answering, a delay
    /// before a retry) can end the moment the user cancels.
    pub async fn cancelled(&self) {
        self.0.cancelled().await
    }

    /// `Err(CANCELLED)` once cancelled, for use with `?`.
    pub fn check(&self) -> Result<(), String> {
        if self.is_cancelled() {
            Err(CANCELLED.to_string())
        } else {
            Ok(())
        }
    }
}

/// Work that closing the window waits for: a build process to be stopped, files being
/// moved. Counted while it lives.
pub struct InFlight(Jobs);

impl Drop for InFlight {
    fn drop(&mut self) {
        self.0 .0.in_flight.fetch_sub(1, Ordering::SeqCst);
    }
}

impl Jobs {
    // a poisoned lock must not take down the close handler
    fn entries(&self) -> MutexGuard<'_, HashMap<String, Entry>> {
        self.0.entries.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn any_active(&self) -> bool {
        self.entries().values().any(|e| e.active)
    }

    fn moving(&self) -> bool {
        self.0.in_flight.load(Ordering::SeqCst) > 0
    }

    /// Registers operation `id` as running, so closing the window asks first.
    pub fn begin(&self, id: &str) {
        self.token(Some(id));
    }

    /// The token of `job`, registering it as running when it is new. No job: a token nobody
    /// can cancel.
    pub fn token(&self, job: Option<&str>) -> CancelToken {
        let Some(id) = job else {
            return CancelToken::default();
        };
        let mut entries = self.entries();
        let entry = entries.entry(id.to_string()).or_insert_with(|| Entry {
            token: CancelToken::default(),
            active: true,
        });
        entry.token.clone()
    }

    /// Cancels operation `id`, unless it has already ended.
    pub fn cancel(&self, id: &str) {
        if let Some(entry) = self.entries().get(id).filter(|e| e.active) {
            entry.token.cancel();
        }
    }

    /// Marks operation `id` as over.
    pub fn end(&self, id: &str) {
        if let Some(entry) = self.entries().get_mut(id) {
            entry.active = false;
        }
    }

    /// Cancels every running operation and marks it over. Returns how many were running.
    pub fn cancel_all(&self) -> usize {
        let mut cancelled = 0;
        for entry in self.entries().values_mut().filter(|e| e.active) {
            entry.token.cancel();
            entry.active = false;
            cancelled += 1;
        }
        cancelled
    }

    /// Counts work in flight while the returned value lives.
    pub fn in_flight(&self) -> InFlight {
        self.0.in_flight.fetch_add(1, Ordering::SeqCst);
        InFlight(self.clone())
    }

    /// Fails with CANCELLED once the window is closing.
    // checked after counting in flight, before placing files: the close may have found
    // nothing in flight a moment before
    pub fn check_not_closing(&self) -> Result<(), String> {
        if self.0.closing.load(Ordering::SeqCst) {
            Err(CANCELLED.to_string())
        } else {
            Ok(())
        }
    }

    /// True while an operation runs or files are being moved: an exit now may leave
    /// something for the next start to sweep.
    pub fn work_under_way(&self) -> bool {
        self.moving() || self.any_active()
    }

    /// Answers a close request of the window (see `CloseRequest`).
    pub fn close_request(&self) -> CloseRequest {
        if self.0.closing.load(Ordering::SeqCst) {
            CloseRequest::Hold
        } else if self.any_active() {
            if self.0.asking.swap(true, Ordering::SeqCst) {
                CloseRequest::Hold
            } else {
                CloseRequest::Ask
            }
        } else if self.moving() {
            CloseRequest::CloseWhenSettled
        } else {
            CloseRequest::Close
        }
    }

    /// The close question was answered, either way.
    pub fn close_answered(&self) {
        self.0.asking.store(false, Ordering::SeqCst);
    }

    /// Cancels everything, then calls `close` once nothing must finish, or after a minute.
    // `waiting` first when there is work to wait for; no-op while a close is under way
    pub fn close_when_settled(&self, waiting: impl FnOnce() + Send + 'static, close: impl FnOnce() + Send + 'static) {
        if self.0.closing.swap(true, Ordering::SeqCst) {
            return;
        }
        let jobs = self.clone();
        std::thread::spawn(move || {
            // partial files may outlive the window
            if jobs.cancel_all() > 0 {
                crate::guard::mark_cut_off();
            }
            if jobs.moving() {
                waiting();
            }
            let until = Instant::now() + CLOSE_WAIT;
            while jobs.moving() && Instant::now() < until {
                std::thread::sleep(Duration::from_millis(100));
            }
            if jobs.moving() {
                crate::guard::mark_cut_off();
            }
            close();
        });
    }

    /// The window could not be closed after all: later closes must not be held.
    pub fn close_failed(&self) {
        self.0.closing.store(false, Ordering::SeqCst);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_token_without_a_job_is_never_cancelled() {
        let token = CancelToken::default();
        assert!(!token.is_cancelled());
        assert!(token.check().is_ok());
    }

    #[test]
    fn a_set_flag_reads_as_cancelled() {
        let token = CancelToken::default();
        token.cancel();
        assert_eq!(token.check(), Err(CANCELLED.to_string()));
    }

    #[tokio::test]
    async fn a_wait_ends_when_cancelled_even_from_another_thread() {
        let token = CancelToken::default();
        let other = token.clone();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(50));
            other.cancel();
        });
        let ended = tokio::time::timeout(Duration::from_secs(5), token.cancelled()).await;
        assert!(ended.is_ok());
        // already cancelled: returns at once
        token.cancelled().await;
    }

    #[test]
    fn an_ended_job_stays_ended() {
        let jobs = Jobs::default();
        jobs.begin("a");
        let token = jobs.token(Some("a"));
        jobs.end("a");
        assert_eq!(jobs.close_request(), CloseRequest::Close);
        // a late step does not start the job again, a late cancel leaves its token alone
        let late = jobs.token(Some("a"));
        jobs.cancel("a");
        assert_eq!(jobs.close_request(), CloseRequest::Close);
        assert!(!token.is_cancelled() && !late.is_cancelled());
    }

    #[test]
    fn a_step_after_a_cancelled_job_is_cancelled_too() {
        let jobs = Jobs::default();
        jobs.begin("a");
        jobs.cancel("a");
        jobs.end("a");
        assert!(jobs.token(Some("a")).is_cancelled());
        assert!(jobs.token(None).check().is_ok());
    }

    #[test]
    fn cancelling_everything_stops_and_ends_each_job() {
        let jobs = Jobs::default();
        jobs.begin("a");
        jobs.begin("b");
        let token = jobs.token(Some("a"));
        assert_eq!(jobs.cancel_all(), 2);
        assert!(token.is_cancelled());
        assert_eq!(jobs.close_request(), CloseRequest::Close);
    }

    // a shutdown or logoff ends the Hub without the close question
    #[test]
    fn work_at_exit_is_seen() {
        let jobs = Jobs::default();
        assert!(!jobs.work_under_way());
        jobs.begin("songs");
        assert!(jobs.work_under_way());
        jobs.end("songs");
        let moving = jobs.in_flight();
        assert!(jobs.work_under_way());
        drop(moving);
        assert!(!jobs.work_under_way());
    }

    #[test]
    fn files_moving_without_a_job_are_waited_for() {
        let jobs = Jobs::default();
        let moving = jobs.in_flight();
        assert_eq!(jobs.close_request(), CloseRequest::CloseWhenSettled);
        drop(moving);
        assert_eq!(jobs.close_request(), CloseRequest::Close);
    }

    #[test]
    fn the_close_question_is_asked_once_then_every_close_is_held() {
        let jobs = Jobs::default();
        jobs.begin("install");
        assert_eq!(jobs.close_request(), CloseRequest::Ask);
        // a second click while the question is open
        assert_eq!(jobs.close_request(), CloseRequest::Hold);
        jobs.close_answered();
        assert_eq!(jobs.close_request(), CloseRequest::Ask);
        jobs.close_answered();

        // closing cancels, waits for the files being moved, then closes once
        let token = jobs.token(Some("install"));
        let moving = jobs.in_flight();
        let (sent, closed) = std::sync::mpsc::channel();
        assert!(jobs.check_not_closing().is_ok());
        jobs.close_when_settled(|| {}, move || sent.send(()).unwrap());
        assert_eq!(jobs.close_request(), CloseRequest::Hold);
        assert_eq!(jobs.check_not_closing(), Err(CANCELLED.to_string()));
        jobs.close_when_settled(|| {}, || panic!("closed twice"));
        assert!(closed.recv_timeout(Duration::from_millis(300)).is_err());
        drop(moving);
        closed.recv_timeout(Duration::from_secs(5)).unwrap();
        assert!(token.is_cancelled());
        assert_eq!(jobs.close_request(), CloseRequest::Hold);
    }
}
