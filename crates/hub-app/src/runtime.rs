//! Shared tokio runtime and the bridges back to the UI thread.

use std::{future::Future, sync::OnceLock};

use gpui_kit::{AsyncApp, AsyncWindowContext, Context, Task, Window};
use tokio::{
    runtime::{Builder, Handle, Runtime},
    sync::mpsc,
    task::JoinHandle,
};

static RUNTIME: OnceLock<Runtime> = OnceLock::new();

/// The app-wide multi-thread runtime, started on first use.
pub fn runtime() -> &'static Runtime {
    RUNTIME.get_or_init(|| {
        Builder::new_multi_thread()
            .enable_all()
            .thread_name("hub-worker")
            .build()
            .expect("tokio runtime starts")
    })
}

/// Handle to the shared runtime.
pub fn handle() -> Handle {
    runtime().handle().clone()
}

/// Runs a future to completion on the UI thread; startup only.
pub fn block_on<F: Future>(future: F) -> F::Output {
    runtime().block_on(future)
}

/// Starts a future on the runtime with nobody waiting for it.
pub fn spawn_detached<F>(future: F) -> JoinHandle<F::Output>
where
    F: Future + Send + 'static,
    F::Output: Send + 'static,
{
    runtime().spawn(future)
}

/// A background future that panicked; the panic is in the log.
#[derive(Clone, Debug, thiserror::Error)]
#[error("background task failed: {0}")]
pub struct TaskPanicked(pub String);

/// Waits for a tokio task from the UI thread.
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

/// [`spawn_on`] with the window in `done`, for toasts and dialogs.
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

/// Sending side of a progress channel; clone it into the background work.
pub type ProgressSender<P> = mpsc::UnboundedSender<P>;
/// Receiving side, drained with [`drain_progress`].
pub type ProgressReceiver<P> = mpsc::UnboundedReceiver<P>;

/// A channel for progress reports from the runtime to the UI thread.
pub fn progress_channel<P>() -> (ProgressSender<P>, ProgressReceiver<P>) {
    mpsc::unbounded_channel()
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
        while let Some(first) = rx.recv().await {
            let mut batch = vec![first];
            while let Ok(next) = rx.try_recv() {
                batch.push(next);
            }
            let alive = this
                .update(cx, |this, cx| {
                    for item in batch {
                        on_item(this, item, cx);
                    }
                    cx.notify();
                })
                .is_ok();
            if !alive {
                break;
            }
        }
    })
}

/// Runs `work` with a progress sender; `on_progress` per report, then `done`.
// done waits for every sender: the work must not leave a clone in a detached task
pub fn spawn_with_progress<E, P, T, F>(
    cx: &mut Context<E>,
    work: impl FnOnce(ProgressSender<P>) -> F,
    mut on_progress: impl FnMut(&mut E, P, &mut Context<E>) + 'static,
    done: impl FnOnce(&mut E, Result<T, TaskPanicked>, &mut Context<E>) + 'static,
) -> Task<()>
where
    E: 'static,
    P: Send + 'static,
    T: Send + 'static,
    F: Future<Output = T> + Send + 'static,
{
    let (tx, mut rx) = progress_channel();
    let handle = runtime().spawn(work(tx));
    cx.spawn(async move |this, cx: &mut AsyncApp| {
        while let Some(first) = rx.recv().await {
            let mut batch = vec![first];
            while let Ok(next) = rx.try_recv() {
                batch.push(next);
            }
            let alive = this
                .update(cx, |this, cx| {
                    for item in batch {
                        on_progress(this, item, cx);
                    }
                    cx.notify();
                })
                .is_ok();
            if !alive {
                return;
            }
        }
        let output = join(handle).await;
        this.update(cx, |this, cx| done(this, output, cx)).ok();
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::wait_until;
    use gpui_kit as gpui;
    use gpui_kit::{AppContext as _, TestAppContext};
    use std::time::Duration;

    #[test]
    fn block_on_runs_on_the_runtime() {
        let value = block_on(async {
            tokio::time::sleep(Duration::from_millis(1)).await;
            Handle::try_current().is_ok()
        });
        assert!(value);
    }

    #[derive(Default)]
    struct Probe {
        result: Option<u32>,
        progress: Vec<u32>,
        done: bool,
        task: Option<Task<()>>,
    }

    #[gpui::test]
    fn spawn_on_returns_to_the_entity(cx: &mut TestAppContext) {
        let probe = cx.new(|_| Probe::default());
        probe.update(cx, |probe, cx| {
            let task = spawn_on(
                cx,
                async {
                    tokio::time::sleep(Duration::from_millis(5)).await;
                    41 + 1
                },
                |p: &mut Probe, out, _| p.result = out.ok(),
            );
            probe.task = Some(task);
        });
        wait_until(cx, |cx| probe.read_with(cx, |p, _| p.result.is_some()));
        assert_eq!(probe.read_with(cx, |p, _| p.result), Some(42));
    }

    #[gpui::test]
    fn progress_reaches_the_ui_before_done(cx: &mut TestAppContext) {
        let probe = cx.new(|_| Probe::default());
        probe.update(cx, |probe, cx| {
            let task = spawn_with_progress(
                cx,
                |tx| async move {
                    for i in 1..=3u32 {
                        tx.send(i).ok();
                        tokio::time::sleep(Duration::from_millis(1)).await;
                    }
                    7u32
                },
                |p: &mut Probe, item, _| p.progress.push(item),
                |p: &mut Probe, out, _| {
                    p.result = out.ok();
                    p.done = true;
                },
            );
            probe.task = Some(task);
        });
        wait_until(cx, |cx| probe.read_with(cx, |p, _| p.done));
        probe.read_with(cx, |p, _| {
            assert_eq!(p.progress, vec![1, 2, 3]);
            assert_eq!(p.result, Some(7));
        });
    }
}
