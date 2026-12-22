//! Long operations in progress (installs, bulk downloads).

use std::sync::atomic::{AtomicU64, Ordering};

use gpui_kit::{App, Global};
use hub_core::Jobs;

use crate::state::backend;

/// The rail tile that shows an operation as running.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ActivityArea {
    Home,
    Songs,
}

struct Activity {
    id: String,
    area: ActivityArea,
    instance_id: Option<String>,
    exclusive: bool,
}

/// Operations running now; a global.
#[derive(Default)]
pub struct ActivityState(Vec<Activity>);

impl Global for ActivityState {}

impl ActivityState {
    pub fn global(cx: &App) -> &ActivityState {
        cx.global::<ActivityState>()
    }

    /// Something runs in `area`.
    pub fn is_busy(&self, area: ActivityArea) -> bool {
        self.0.iter().any(|a| a.area == area)
    }

    #[cfg(test)]
    pub fn is_idle(&self) -> bool {
        self.0.is_empty()
    }

    /// True when what runs in `instance_id` rules out a new (`exclusive`) operation there.
    pub fn instance_in_use(&self, instance_id: &str, exclusive: bool) -> bool {
        self.0
            .iter()
            .any(|a| a.instance_id.as_deref() == Some(instance_id) && (exclusive || a.exclusive))
    }
}

/// Registers the global; call once at startup.
pub fn init(cx: &mut App) {
    cx.set_global(ActivityState::default());
}

/// One running operation; call [`Job::end`] when it is over, also on failure.
#[derive(Clone)]
pub struct Job {
    id: String,
    jobs: Jobs,
}

/// Registers a new operation and redraws the rail; `exclusive` for installs.
pub fn start_job(area: ActivityArea, instance_id: Option<&str>, exclusive: bool, cx: &mut App) -> Job {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    let id = format!("job-{}", NEXT.fetch_add(1, Ordering::Relaxed));
    let jobs = backend(cx).jobs.clone();
    jobs.begin(&id);
    cx.global_mut::<ActivityState>().0.push(Activity {
        id: id.clone(),
        area,
        instance_id: instance_id.map(str::to_string),
        exclusive,
    });
    cx.refresh_windows();
    Job { id, jobs }
}

impl Job {
    /// Id for the `job` argument of hub-core calls.
    pub fn id(&self) -> &str {
        &self.id
    }

    #[cfg(test)]
    pub fn is_cancelled(&self) -> bool {
        self.jobs.token(Some(&self.id)).is_cancelled()
    }

    pub fn cancel(&self) {
        self.jobs.cancel(&self.id);
    }

    /// Removes the operation; later calls do nothing.
    pub fn end(&self, cx: &mut App) {
        self.jobs.end(&self.id);
        cx.global_mut::<ActivityState>().0.retain(|a| a.id != self.id);
        cx.refresh_windows();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::init_app;
    use gpui_kit as gpui;
    use gpui_kit::TestAppContext;
    use hub_core::CloseRequest;

    #[gpui::test]
    fn jobs_mark_areas_and_instances(cx: &mut TestAppContext) {
        init_app(cx);
        cx.update(|cx| {
            let install = start_job(ActivityArea::Home, Some("a"), true, cx);
            let songs = start_job(ActivityArea::Songs, None, false, cx);
            assert_ne!(install.id(), songs.id());
            let state = ActivityState::global(cx);
            assert!(state.is_busy(ActivityArea::Home));
            assert!(state.is_busy(ActivityArea::Songs));
            assert!(state.instance_in_use("a", false));
            assert!(!state.instance_in_use("b", true));

            install.end(cx);
            install.end(cx);
            let state = ActivityState::global(cx);
            assert!(!state.is_busy(ActivityArea::Home));
            assert!(!state.instance_in_use("a", true));

            let skins = start_job(ActivityArea::Home, Some("a"), false, cx);
            let state = ActivityState::global(cx);
            assert!(state.instance_in_use("a", true));
            assert!(!state.instance_in_use("a", false));

            skins.end(cx);
            songs.end(cx);
            assert!(ActivityState::global(cx).is_idle());
        });
    }

    #[gpui::test]
    fn jobs_sit_on_the_core_registry(cx: &mut TestAppContext) {
        init_app(cx);
        cx.update(|cx| {
            let registry = backend(cx).jobs.clone();
            assert_eq!(registry.close_request(), CloseRequest::Close);
            let job = start_job(ActivityArea::Home, None, true, cx);
            assert_eq!(registry.close_request(), CloseRequest::Ask);
            registry.close_answered();
            job.cancel();
            assert!(job.is_cancelled());
            job.end(cx);
            assert_eq!(registry.close_request(), CloseRequest::Close);
        });
    }
}
