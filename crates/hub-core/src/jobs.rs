// long operations: cancel tokens and close handling

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use tokio_util::sync::CancellationToken;

pub use crate::error::CANCELLED;

/// How long "Close anyway" waits for work that must not be cut off (see `InFlight`).
const CLOSE_WAIT: Duration = Duration::from_secs(60);

/// The close question, in the app's language. Given with every `Jobs::begin`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ClosePrompt {
    pub title: String,
    pub message: String,
    /// Label of the button that stops everything and closes.
    pub close: String,
    /// Label of the button that keeps the Hub open.
    pub keep: String,
}

struct Entry {
    token: CancelToken,
    /// False once the app ended the operation. The entry is kept, so a step or a cancel
    /// arriving late cannot bring the operation back and make every later close ask
    /// about it.
    active: bool,
}

impl Entry {
    fn active() -> Self {
        Self {
            token: CancelToken::default(),
            active: true,
        }
    }
}

/// Running operations, and the close guard. Cheap to clone; the app keeps one.
#[derive(Clone, Default)]
pub struct Jobs(Arc<State>);

#[derive(Default)]
struct State {
    entries: Mutex<HashMap<String, Entry>>,
    prompt: Mutex<Option<ClosePrompt>>,
    asking: AtomicBool,
    /// Set once the window is to close as soon as `in_flight` work is done.
    closing: AtomicBool,
    /// Work under way that is waited for rather than cut off (see `InFlight`).
    in_flight: AtomicUsize,
}

/// What the app does with a close request of its window.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CloseRequest {
    /// Nothing is running: close now.
    Close,
    /// Keep the window: a close is already under way, or the question is already shown.
    Hold,
    /// Keep the window and call `Jobs::close_when_settled`: files are still being moved.
    CloseWhenSettled,
    /// Keep the window and ask; on "close", call `Jobs::close_when_settled`. Either way
    /// call `Jobs::close_answered` once the question is gone.
    Ask(ClosePrompt),
}

impl State {
    fn entries(&self) -> MutexGuard<'_, HashMap<String, Entry>> {
        // Nothing panics while holding it, and a poisoned lock must not take down the
        // close handler, which runs on the main thread
        self.entries.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Cancels every running operation and marks it over. Returns how many were running.
    fn cancel_all(&self) -> usize {
        let mut cancelled = 0;
        for entry in self.entries().values_mut().filter(|e| e.active) {
            entry.token.cancel();
            entry.active = false;
            cancelled += 1;
        }
        cancelled
    }

    /// The token of operation `id`, registering it as running if this is the first word
    /// of it. An operation that has ended keeps its entry, and its token.
    fn token(&self, id: &str) -> CancelToken {
        self.entries()
            .entry(id.to_string())
            .or_insert_with(Entry::active)
            .token
            .clone()
    }

    fn begin(&self, id: &str) {
        self.entries().entry(id.to_string()).or_insert_with(Entry::active);
    }

    /// Cancels operation `id`, unless it has already ended: a late cancel must not touch
    /// a token an ended operation's commands may still hold.
    fn cancel(&self, id: &str) {
        let mut entries = self.entries();
        let entry = entries.entry(id.to_string()).or_insert_with(Entry::active);
        if entry.active {
            entry.token.cancel();
        }
    }

    fn end(&self, id: &str) {
        if let Some(entry) = self.entries().get_mut(id) {
            entry.active = false;
        }
    }

    fn under_way(&self) -> bool {
        self.in_flight.load(Ordering::SeqCst) > 0 || self.entries().values().any(|e| e.active)
    }

    fn refuse_while_closing(&self) -> Result<(), String> {
        if self.closing.load(Ordering::SeqCst) {
            Err(CANCELLED.to_string())
        } else {
            Ok(())
        }
    }

    /// Marks the window as closing. False when it already was.
    fn start_closing(&self) -> bool {
        !self.closing.swap(true, Ordering::SeqCst)
    }

    /// What a close request does now.
    fn on_close(&self) -> CloseDecision {
        if self.closing.load(Ordering::SeqCst) {
            return CloseDecision::Hold;
        }
        if self.entries().values().any(|e| e.active) {
            return CloseDecision::Ask;
        }
        if self.in_flight.load(Ordering::SeqCst) == 0 {
            CloseDecision::Close
        } else {
            CloseDecision::CloseWhenSettled
        }
    }
}

/// How a close request is answered.
#[derive(Debug, PartialEq)]
enum CloseDecision {
    /// Nothing is running.
    Close,
    /// Already closing: the window goes once the work under way is done. Letting this
    /// close through, as a second click on the button did, cut an install off midway.
    Hold,
    /// Nothing to ask about, but files are still being moved.
    CloseWhenSettled,
    /// An operation is running: the user is asked first.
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

/// Work that closing the window waits for instead of cutting off: a build process still
/// to be stopped, or files being moved, which a closing Hub would leave half old and half
/// new. Counted while the guard lives.
pub struct InFlight(Jobs);

impl Drop for InFlight {
    fn drop(&mut self) {
        self.0 .0.in_flight.fetch_sub(1, Ordering::SeqCst);
    }
}

impl Jobs {
    /// Registers an operation as running, so closing the window asks first with `prompt`.
    pub fn begin(&self, id: &str, prompt: ClosePrompt) {
        self.0.begin(id);
        *self.0.prompt.lock().unwrap_or_else(|e| e.into_inner()) = Some(prompt);
    }

    /// The token of `job`, registering it as running if this is the first word of it. No
    /// job: a token nobody can cancel.
    pub fn token(&self, job: Option<&str>) -> CancelToken {
        match job {
            Some(id) => self.0.token(id),
            None => CancelToken::default(),
        }
    }

    /// Cancels operation `id`, unless it has already ended.
    pub fn cancel(&self, id: &str) {
        self.0.cancel(id);
    }

    /// Marks operation `id` as over.
    pub fn end(&self, id: &str) {
        self.0.end(id);
    }

    /// Cancels every running operation and marks it over.
    pub fn reset(&self) {
        self.0.cancel_all();
    }

    /// Counts work in flight while the returned value lives.
    pub fn in_flight(&self) -> InFlight {
        self.0.in_flight.fetch_add(1, Ordering::SeqCst);
        InFlight(self.clone())
    }

    /// Fails with CANCELLED once the window is closing. Checked by work that has just been
    /// counted in flight and is about to place files: the close may have found nothing in
    /// flight a moment before. Covers work that belongs to no operation, which cancelling
    /// every operation does not reach.
    pub fn check_not_closing(&self) -> Result<(), String> {
        self.0.refuse_while_closing()
    }

    /// True while an operation runs or files are being moved: an exit now may leave
    /// something behind for the next start to sweep.
    pub fn work_under_way(&self) -> bool {
        self.0.under_way()
    }

    /// Answers a close request of the window (see `CloseRequest`).
    pub fn close_request(&self) -> CloseRequest {
        match self.0.on_close() {
            CloseDecision::Close => return CloseRequest::Close,
            CloseDecision::Hold => return CloseRequest::Hold,
            CloseDecision::CloseWhenSettled => return CloseRequest::CloseWhenSettled,
            CloseDecision::Ask => {}
        }
        // A second click on the close button while the question is open changes nothing
        if self.0.asking.swap(true, Ordering::SeqCst) {
            return CloseRequest::Hold;
        }
        let prompt = self.0.prompt.lock().unwrap_or_else(|e| e.into_inner()).clone();
        match prompt {
            Some(prompt) => CloseRequest::Ask(prompt),
            // A job whose first step arrived before its registration has no question yet.
            // Closing went through at once then, cutting off whatever it was moving.
            None => {
                self.0.asking.store(false, Ordering::SeqCst);
                CloseRequest::CloseWhenSettled
            }
        }
    }

    /// The close question was answered, either way.
    pub fn close_answered(&self) {
        self.0.asking.store(false, Ordering::SeqCst);
    }

    /// Cancels everything, then calls `close` once nothing must finish, or after a minute.
    // `waiting` first when there is work to wait for; no-op while a close is under way
    pub fn close_when_settled(&self, waiting: impl FnOnce() + Send + 'static, close: impl FnOnce() + Send + 'static) {
        if !self.0.start_closing() {
            return;
        }
        let jobs = self.clone();
        std::thread::spawn(move || {
            let state = &jobs.0;
            // A cancelled download removes its partial files after the window may be gone
            if state.cancel_all() > 0 {
                crate::guard::mark_cut_off();
            }
            if state.in_flight.load(Ordering::SeqCst) > 0 {
                waiting();
            }
            let until = Instant::now() + CLOSE_WAIT;
            while state.in_flight.load(Ordering::SeqCst) > 0 && Instant::now() < until {
                std::thread::sleep(Duration::from_millis(100));
            }
            if state.in_flight.load(Ordering::SeqCst) > 0 {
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

    #[test]
    fn a_wait_ends_when_cancelled_even_from_another_thread() {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_time()
            .build()
            .unwrap();
        let token = CancelToken::default();
        let other = token.clone();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(50));
            other.cancel();
        });
        let ended = runtime.block_on(async {
            tokio::time::timeout(Duration::from_secs(5), token.cancelled())
                .await
                .is_ok()
        });
        assert!(ended);
        // Already cancelled: returns at once
        runtime.block_on(token.cancelled());
    }

    #[test]
    fn an_ended_job_stays_ended() {
        let jobs = State::default();
        jobs.begin("a");
        let token = jobs.token("a");
        jobs.end("a");
        assert_eq!(jobs.on_close(), CloseDecision::Close);
        // A late command finds the ended entry instead of starting the job again, and a
        // late cancel leaves its token alone
        let late = jobs.token("a");
        jobs.cancel("a");
        assert_eq!(jobs.on_close(), CloseDecision::Close);
        assert!(!token.is_cancelled() && !late.is_cancelled());
    }

    #[test]
    fn a_command_arriving_before_its_job_registers_it() {
        let jobs = State::default();
        let token = jobs.token("a");
        assert_eq!(jobs.on_close(), CloseDecision::Ask);
        jobs.begin("a");
        jobs.cancel("a");
        assert!(token.is_cancelled());
    }

    #[test]
    fn cancelling_everything_stops_and_ends_each_job() {
        let jobs = State::default();
        jobs.begin("a");
        jobs.begin("b");
        let token = jobs.token("a");
        jobs.cancel_all();
        assert!(token.is_cancelled());
        assert_eq!(jobs.on_close(), CloseDecision::Close);
    }

    // "Close anyway" cancels every job, so a second click on the close button found
    // nothing running and closed the window while an install was still moving files
    // A shutdown, a logoff or Cmd+Q ends the Hub without the close prompt: what runs then
    // counts as cut off, and work that belongs to no job is stopped once closing
    #[test]
    fn work_at_exit_is_seen_and_new_work_refused_once_closing() {
        let jobs = State::default();
        assert!(!jobs.under_way());
        jobs.begin("songs");
        assert!(jobs.under_way());
        jobs.end("songs");
        jobs.in_flight.fetch_add(1, Ordering::SeqCst);
        assert!(jobs.under_way());
        jobs.in_flight.fetch_sub(1, Ordering::SeqCst);
        assert!(!jobs.under_way());

        assert!(jobs.refuse_while_closing().is_ok());
        jobs.start_closing();
        assert_eq!(jobs.refuse_while_closing(), Err(CANCELLED.to_string()));
    }

    #[test]
    fn a_close_under_way_holds_every_later_one() {
        let jobs = State::default();
        jobs.begin("install");
        assert_eq!(jobs.on_close(), CloseDecision::Ask);
        jobs.in_flight.fetch_add(1, Ordering::SeqCst);
        // What "Close anyway" does, through the same calls
        assert!(jobs.start_closing());
        assert_eq!(jobs.cancel_all(), 1);
        assert_eq!(jobs.on_close(), CloseDecision::Hold);
        // Closing starts once: a second close does not start another wait
        assert!(!jobs.start_closing());

        // Files still moving with no job left to ask about: closed once they are in place
        let jobs = State::default();
        jobs.in_flight.fetch_add(1, Ordering::SeqCst);
        assert_eq!(jobs.on_close(), CloseDecision::CloseWhenSettled);
        jobs.in_flight.fetch_sub(1, Ordering::SeqCst);
        assert_eq!(jobs.on_close(), CloseDecision::Close);
    }

    #[test]
    fn the_close_question_is_asked_once_with_the_last_prompt() {
        let jobs = Jobs::default();
        assert_eq!(jobs.close_request(), CloseRequest::Close);
        let prompt = ClosePrompt {
            title: "t".into(),
            message: "m".into(),
            close: "c".into(),
            keep: "k".into(),
        };
        jobs.begin("install", prompt.clone());
        assert_eq!(jobs.close_request(), CloseRequest::Ask(prompt.clone()));
        // a second click while the question is open
        assert_eq!(jobs.close_request(), CloseRequest::Hold);
        jobs.close_answered();
        assert_eq!(jobs.close_request(), CloseRequest::Ask(prompt));
        jobs.close_answered();

        // closing cancels, waits, then closes once
        let token = jobs.token(Some("install"));
        let (sent, closed) = std::sync::mpsc::channel();
        jobs.close_when_settled(|| {}, move || sent.send(()).unwrap());
        closed.recv_timeout(Duration::from_secs(5)).unwrap();
        assert!(token.is_cancelled());
        assert_eq!(jobs.close_request(), CloseRequest::Hold);
        assert_eq!(jobs.check_not_closing(), Err(CANCELLED.to_string()));
    }

    // a step that arrives before its job was registered has no question to ask
    #[test]
    fn a_job_without_a_prompt_closes_once_settled() {
        let jobs = Jobs::default();
        let _token = jobs.token(Some("early"));
        assert_eq!(jobs.close_request(), CloseRequest::CloseWhenSettled);
        assert!(jobs.token(None).check().is_ok());
    }
}
