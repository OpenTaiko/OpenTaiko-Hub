//! Shared tokio runtime and the bridges back to the UI thread.

use std::{
    future::Future,
    sync::{Arc, OnceLock},
    time::{Duration, Instant},
};

use gpui_kit::{AsyncApp, AsyncWindowContext, Context, Task, WeakEntity, Window};
use tokio::{
    runtime::{Builder, Runtime},
    sync::mpsc,
    task::JoinHandle,
};

/// Least time between two redraws for progress reports.
const REPORT_PAUSE: Duration = Duration::from_millis(100);

fn runtime() -> &'static Runtime {
    static RUNTIME: OnceLock<Runtime> = OnceLock::new();
    RUNTIME.get_or_init(|| {
        Builder::new_multi_thread()
            .enable_all()
            .thread_name("hub-worker")
            .build()
            .expect("tokio runtime starts")
    })
}

#[cfg(test)]
pub fn block_on<F: Future>(future: F) -> F::Output {
    runtime().block_on(future)
}

/// A background future that panicked; the panic is in the log.
#[derive(Clone, Debug, thiserror::Error)]
#[error("background task failed: {0}")]
pub struct TaskPanicked(String);

impl From<TaskPanicked> for hub_core::Error {
    fn from(panic: TaskPanicked) -> Self {
        panic.to_string().into()
    }
}

async fn join<T>(handle: JoinHandle<T>) -> Result<T, TaskPanicked> {
    handle.await.map_err(|error| {
        let message = match error.try_into_panic() {
            Ok(panic) => panic
                .downcast_ref::<&str>()
                .map(|s| s.to_string())
                .or_else(|| panic.downcast_ref::<String>().cloned())
                .unwrap_or_else(|| "panic".to_string()),
            Err(error) => error.to_string(),
        };
        log::error!("background task failed: {message}");
        TaskPanicked(message)
    })
}

/// The result of a task, its panic as an error.
pub fn settled<T>(result: Result<hub_core::Result<T>, TaskPanicked>) -> hub_core::Result<T> {
    result.unwrap_or_else(|panic| Err(panic.into()))
}

/// Starts `future` on the runtime; the returned one waits for it.
// dropping the wait leaves the work running
pub fn run<T: Send + 'static>(
    future: impl Future<Output = hub_core::Result<T>> + Send + 'static,
) -> impl Future<Output = hub_core::Result<T>> + Send + 'static {
    let handle = runtime().spawn(future);
    async move { settled(join(handle).await) }
}

/// [`run`] for work that blocks its thread.
pub fn run_blocking<T: Send + 'static>(
    work: impl FnOnce() -> hub_core::Result<T> + Send + 'static,
) -> impl Future<Output = hub_core::Result<T>> + Send + 'static {
    let handle = runtime().spawn_blocking(work);
    async move { settled(join(handle).await) }
}

/// Runs `future` on the runtime, then `done` on the entity on the UI thread.
// done is skipped once the entity is gone; dropping the task only stops the wait
pub fn spawn_on<E, T, F>(
    cx: &mut Context<E>,
    future: F,
    done: impl FnOnce(&mut E, Result<T, TaskPanicked>, &mut Context<E>) + 'static,
) -> Task<()>
where
    E: 'static,
    T: Send + 'static,
    F: Future<Output = T> + Send + 'static,
{
    let handle = runtime().spawn(future);
    cx.spawn(async move |this, cx: &mut AsyncApp| {
        let output = join(handle).await;
        this.update(cx, |this, cx| done(this, output, cx)).ok();
    })
}

/// [`spawn_on`] with the window in `done`.
pub fn spawn_on_window<E, T, F>(
    window: &Window,
    cx: &mut Context<E>,
    future: F,
    done: impl FnOnce(&mut E, Result<T, TaskPanicked>, &mut Window, &mut Context<E>) + 'static,
) -> Task<()>
where
    E: 'static,
    T: Send + 'static,
    F: Future<Output = T> + Send + 'static,
{
    let handle = runtime().spawn(future);
    cx.spawn_in(window, async move |this, cx: &mut AsyncWindowContext| {
        let output = join(handle).await;
        this.update_in(cx, |this, window, cx| done(this, output, window, cx))
            .ok();
    })
}

/// Sending side of a progress channel.
pub type ProgressSender<P> = mpsc::UnboundedSender<P>;
/// Receiving side, drained with [`drain_progress`].
pub type ProgressReceiver<P> = mpsc::UnboundedReceiver<P>;

/// A channel for reports from the runtime to the UI thread.
pub fn progress_channel<P>() -> (ProgressSender<P>, ProgressReceiver<P>) {
    mpsc::unbounded_channel()
}

/// The next reports, [`REPORT_PAUSE`] after the ones before; None once every sender is gone.
async fn next_reports<P>(rx: &mut ProgressReceiver<P>, last: &mut Option<Instant>) -> Option<Vec<P>> {
    let mut batch = vec![rx.recv().await?];
    if let Some(pause) = last.and_then(|at| REPORT_PAUSE.checked_sub(at.elapsed())) {
        runtime()
            .spawn(async move { tokio::time::sleep(pause).await })
            .await
            .ok();
    }
    while let Ok(next) = rx.try_recv() {
        batch.push(next);
    }
    *last = Some(Instant::now());
    Some(batch)
}

/// Feeds reports to `on_item` on the UI thread in batches, then notifies the entity.
// ends once every sender is dropped or the entity is gone
pub fn drain_progress<E, P>(
    cx: &mut Context<E>,
    mut rx: ProgressReceiver<P>,
    mut on_item: impl FnMut(&mut E, P, &mut Context<E>) + 'static,
) -> Task<()>
where
    E: 'static,
    P: 'static,
{
    cx.spawn(async move |this, cx: &mut AsyncApp| {
        let mut last = None;
        while let Some(batch) = next_reports(&mut rx, &mut last).await {
            let alive = this.update(cx, |this, cx| {
                for item in batch {
                    on_item(this, item, cx);
                }
                cx.notify();
            });
            if alive.is_err() {
                break;
            }
        }
    })
}

/// Where background work sends its reports.
pub type ReportFn<P> = Arc<dyn Fn(P) + Send + Sync>;

enum Step<P, T> {
    Report(P),
    Done(Result<T, TaskPanicked>),
}

/// Runs `work` on the runtime and applies its reports in batches; all of them before the result.
// goes on when the entity is gone; later reports of detached work are dropped
pub async fn run_with_reports<E, P, T, F>(
    this: &WeakEntity<E>,
    cx: &mut AsyncApp,
    work: impl FnOnce(ReportFn<P>) -> F,
    mut on_report: impl FnMut(&mut E, P, &mut Context<E>),
) -> Result<T, TaskPanicked>
where
    E: 'static,
    P: Send + 'static,
    T: Send + 'static,
    F: Future<Output = T> + Send + 'static,
{
    let (tx, mut rx) = progress_channel();
    let reports = tx.clone();
    let handle = runtime().spawn(work(Arc::new(move |report| {
        reports.send(Step::Report(report)).ok();
    })));
    runtime().spawn(async move { tx.send(Step::Done(join(handle).await)).ok() });
    let mut last = None;
    while let Some(batch) = next_reports(&mut rx, &mut last).await {
        let mut done = None;
        let mut reports = Vec::new();
        for step in batch {
            match step {
                Step::Report(report) => reports.push(report),
                Step::Done(result) => {
                    done = Some(result);
                    break;
                }
            }
        }
        if !reports.is_empty() {
            this.update(cx, |this, cx| {
                for report in reports {
                    on_report(this, report, cx);
                }
                cx.notify();
            })
            .ok();
        }
        if let Some(result) = done {
            return result;
        }
    }
    unreachable!("the result is always sent")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::wait_until;
    use gpui_kit as gpui;
    use gpui_kit::{AppContext as _, TestAppContext};

    #[derive(Default)]
    struct Probe {
        result: Option<u32>,
        reports: Vec<u32>,
        failed: bool,
    }

    #[gpui::test]
    fn spawn_on_returns_to_the_entity(cx: &mut TestAppContext) {
        let probe = cx.new(|_| Probe::default());
        probe.update(cx, |_, cx| {
            let work = async {
                tokio::time::sleep(Duration::from_millis(5)).await;
                41 + 1
            };
            spawn_on(cx, work, |p: &mut Probe, out, _| p.result = out.ok()).detach();
        });
        wait_until(cx, |cx| probe.read_with(cx, |p, _| p.result == Some(42)));
    }

    #[gpui::test]
    fn reports_come_in_batches_before_the_result(cx: &mut TestAppContext) {
        let probe = cx.new(|_| Probe::default());
        let redraws = std::rc::Rc::new(std::cell::Cell::new(0));
        let count = redraws.clone();
        cx.update(|cx| cx.observe(&probe, move |_, _| count.set(count.get() + 1)).detach());
        let started = Instant::now();
        probe.update(cx, |_, cx| {
            cx.spawn(async move |this, cx| {
                let work = |report: ReportFn<u32>| async move {
                    for i in 1..=30u32 {
                        report(i);
                        tokio::time::sleep(Duration::from_millis(5)).await;
                    }
                    7u32
                };
                let out = run_with_reports(&this, cx, work, |p: &mut Probe, i, _| p.reports.push(i)).await;
                this.update(cx, |p, _| p.result = out.ok()).ok();
            })
            .detach();
        });
        wait_until(cx, |cx| probe.read_with(cx, |p, _| p.result.is_some()));
        let most = started.elapsed().as_millis() / REPORT_PAUSE.as_millis() + 1;
        probe.read_with(cx, |p, _| {
            assert_eq!(p.reports, (1..=30).collect::<Vec<_>>());
            assert_eq!(p.result, Some(7));
        });
        assert!(redraws.get() <= most, "{} redraws, at most {most}", redraws.get());
    }

    #[gpui::test]
    fn a_panic_ends_the_wait(cx: &mut TestAppContext) {
        let probe = cx.new(|_| Probe::default());
        probe.update(cx, |_, cx| {
            cx.spawn(async move |this, cx| {
                let work = |_: ReportFn<u32>| async move { panic!("on purpose") };
                let out: Result<(), _> = run_with_reports(&this, cx, work, |_: &mut Probe, _, _| {}).await;
                this.update(cx, |p, _| p.failed = out.is_err()).ok();
            })
            .detach();
        });
        wait_until(cx, |cx| probe.read_with(cx, |p, _| p.failed));
    }
}
