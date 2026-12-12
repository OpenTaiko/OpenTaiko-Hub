//! Long operations in progress (installs, bulk downloads).

use std::{
    cell::Cell,
    collections::HashSet,
    rc::Rc,
    sync::{
        LazyLock,
        atomic::{AtomicU64, Ordering},
    },
};

use gpui_kit::{App, Global};
use hub_core::{CancelToken, ClosePrompt, Jobs};

use crate::{i18n::t, state::Backend};

/// The rail tile that shows an operation as running.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ActivityArea {
    Home,
    Songs,
}

#[derive(Debug)]
struct Activity {
    id: String,
    area: ActivityArea,
    instance_id: Option<String>,
    exclusive: bool,
}

/// Operations running now; a global.
#[derive(Default)]
pub struct ActivityState {
    list: Vec<Activity>,
    /// registry used before a backend is installed (tests)
    fallback: Jobs,
}

impl Global for ActivityState {}

impl ActivityState {
    /// The current state; empty before [`init`].
    pub fn global(cx: &App) -> &ActivityState {
        static EMPTY: LazyLock<ActivityState> = LazyLock::new(ActivityState::default);
        cx.try_global::<ActivityState>().unwrap_or(&EMPTY)
    }

    /// Something runs in `area`.
    pub fn is_busy(&self, area: ActivityArea) -> bool {
        self.list.iter().any(|a| a.area == area)
    }

    /// Nothing runs.
    pub fn is_idle(&self) -> bool {
        self.list.is_empty()
    }

    /// Instances some operation writes into.
    pub fn busy_instance_ids(&self) -> HashSet<&str> {
        self.list.iter().filter_map(|a| a.instance_id.as_deref()).collect()
    }

    /// True when what runs in `instance_id` rules out a new (`exclusive`) operation there.
    pub fn instance_in_use(&self, instance_id: &str, exclusive: bool) -> bool {
        self.list
            .iter()
            .any(|a| a.instance_id.as_deref() == Some(instance_id) && (exclusive || a.exclusive))
    }
}

/// Registers the global; call once at startup.
pub fn init(cx: &mut App) {
    cx.set_global(ActivityState::default());
}

/// The job registry: the backend's, else a local one.
pub fn jobs(cx: &App) -> Jobs {
    match cx.try_global::<Backend>() {
        Some(backend) => backend.jobs.clone(),
        None => ActivityState::global(cx).fallback.clone(),
    }
}

/// Cancels every running operation.
pub fn cancel_all(cx: &App) {
    let jobs = jobs(cx);
    for activity in &ActivityState::global(cx).list {
        jobs.cancel(&activity.id);
    }
}

/// The close question in the current language.
pub fn close_prompt() -> ClosePrompt {
    ClosePrompt {
        title: t("jobs.close_title").into(),
        message: t("jobs.close_message").into(),
        close: t("jobs.close").into(),
        keep: t("jobs.keep").into(),
    }
}

/// One running operation; call [`Job::end`] when it is over, also on failure.
#[derive(Clone)]
pub struct Job {
    id: String,
    jobs: Jobs,
    ended: Rc<Cell<bool>>,
}

impl std::fmt::Debug for Job {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Job").field("id", &self.id).finish()
    }
}

/// Registers a new operation and redraws the rail; `exclusive` for installs.
pub fn start_job(area: ActivityArea, instance_id: Option<&str>, exclusive: bool, cx: &mut App) -> Job {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    let id = format!("job-{}", NEXT.fetch_add(1, Ordering::Relaxed));
    let jobs = jobs(cx);
    jobs.begin(&id, close_prompt());
    cx.default_global::<ActivityState>().list.push(Activity {
        id: id.clone(),
        area,
        instance_id: instance_id.map(str::to_string),
        exclusive,
    });
    cx.refresh_windows();
    Job {
        id,
        jobs,
        ended: Rc::new(Cell::new(false)),
    }
}

impl Job {
    /// Id for the `job` argument of hub-core calls.
    pub fn id(&self) -> &str {
        &self.id
    }

    /// Token for work that polls; cancelled by [`Job::cancel`].
    pub fn token(&self) -> CancelToken {
        self.jobs.token(Some(&self.id))
    }

    /// Asks the background work to stop.
    pub fn cancel(&self) {
        self.jobs.cancel(&self.id);
    }

    /// Removes the operation; later calls do nothing.
    pub fn end(&self, cx: &mut App) {
        if self.ended.replace(true) {
            return;
        }
        self.jobs.end(&self.id);
        let id = &self.id;
        cx.default_global::<ActivityState>().list.retain(|a| &a.id != id);
        cx.refresh_windows();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui_kit as gpui;
    use gpui_kit::TestAppContext;
    use hub_core::CloseRequest;

    #[gpui::test]
    fn jobs_mark_areas_and_instances(cx: &mut TestAppContext) {
        cx.update(|cx| {
            init(cx);
            let install = start_job(ActivityArea::Home, Some("a"), true, cx);
            let songs = start_job(ActivityArea::Songs, None, false, cx);
            assert_ne!(install.id(), songs.id());
            let state = ActivityState::global(cx);
            assert!(state.is_busy(ActivityArea::Home));
            assert!(state.is_busy(ActivityArea::Songs));
            assert!(state.instance_in_use("a", false));
            assert!(!state.instance_in_use("b", true));
            assert_eq!(state.busy_instance_ids(), HashSet::from(["a"]));

            install.end(cx);
            install.end(cx);
            let state = ActivityState::global(cx);
            assert!(!state.is_busy(ActivityArea::Home));
            assert!(!state.instance_in_use("a", true));

            let skins = start_job(ActivityArea::Home, Some("a"), false, cx);
            let state = ActivityState::global(cx);
            assert!(state.instance_in_use("a", true));
            assert!(!state.instance_in_use("a", false));

            cancel_all(cx);
            assert!(skins.token().is_cancelled());
            skins.end(cx);
            songs.end(cx);
            assert!(ActivityState::global(cx).is_idle());
        });
    }

    #[gpui::test]
    fn jobs_sit_on_the_core_registry(cx: &mut TestAppContext) {
        cx.update(|cx| {
            init(cx);
            let registry = jobs(cx);
            assert_eq!(registry.close_request(), CloseRequest::Close);
            let job = start_job(ActivityArea::Home, None, true, cx);
            assert!(matches!(registry.close_request(), CloseRequest::Ask(_)));
            registry.close_answered();
            job.cancel();
            assert!(registry.token(Some(job.id())).is_cancelled());
            job.end(cx);
            assert_eq!(registry.close_request(), CloseRequest::Close);
        });
    }
}
