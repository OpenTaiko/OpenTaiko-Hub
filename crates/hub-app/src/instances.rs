//! Instance list for views.

use std::{collections::HashMap, path::PathBuf, sync::mpsc};

use futures::{
    FutureExt as _,
    channel::oneshot,
    future::{BoxFuture, Shared},
};
use gpui_kit::{App, AppContext as _, AsyncApp, Context, Entity, Global, WeakEntity};
use hub_core::{BuildOption, Error, Guard, HubPaths, Instance, Instances, Result, services::install::picked_channel};

use crate::{
    components::{Toast, show_toast},
    i18n::t_args,
    runtime,
    state::backend,
};

/// What the views show of the registry after a change.
struct Snapshot {
    /// order of the change on the worker
    seq: u64,
    list: Vec<Instance>,
    active_id: Option<String>,
}

type Op = Box<dyn FnOnce(&mut Option<Instances>, u64) + Send>;

/// One thread owns the registry, so its file writes land in order.
struct Worker {
    tx: mpsc::Sender<Op>,
}

impl Worker {
    fn start() -> Self {
        let (tx, rx) = mpsc::channel::<Op>();
        let spawned = std::thread::Builder::new().name("hub-instances".into()).spawn(move || {
            let mut slot = None;
            for (op, seq) in rx.into_iter().zip(1..) {
                op(&mut slot, seq);
            }
        });
        if let Err(error) = spawned {
            log::error!("Could not start the instance list thread: {error}");
        }
        Self { tx }
    }

    // the answer fails once the thread is gone
    fn send<T: Send + 'static>(
        &self,
        op: impl FnOnce(&mut Option<Instances>, u64) -> T + Send + 'static,
    ) -> oneshot::Receiver<T> {
        let (reply, answer) = oneshot::channel();
        self.tx
            .send(Box::new(move |slot, seq| {
                reply.send(op(slot, seq)).ok();
            }))
            .ok();
        answer
    }

    /// Runs `change`; the result comes with the registry as it is after.
    fn run<T: Send + 'static>(
        &self,
        change: impl FnOnce(&mut Instances) -> Result<T> + Send + 'static,
    ) -> oneshot::Receiver<(Result<T>, Option<Snapshot>)> {
        self.send(move |slot, seq| match slot {
            Some(instances) => {
                let result = change(instances);
                (result, Some(snapshot(instances, seq)))
            }
            None => (Err(Error::from("The instance list is not loaded")), None),
        })
    }

    fn load(&self, paths: HubPaths) -> oneshot::Receiver<Snapshot> {
        self.send(move |slot, seq| snapshot(slot.insert(Instances::load(&paths)), seq))
    }
}

/// The outcome of a change, once the list is saved; dropping it leaves the change running.
pub type Pending<T> = BoxFuture<'static, T>;

fn snapshot(instances: &Instances, seq: u64) -> Snapshot {
    Snapshot {
        seq,
        list: instances.list().to_vec(),
        active_id: instances.active_id().map(String::from),
    }
}

/// A shared read of one instance's version.
pub type VersionRead = Shared<Pending<Option<String>>>;

/// The managed instances, the selected one and their versions; a global entity.
// observe it for changes; mutations run off the UI thread and return a future
pub struct InstanceStore {
    worker: Worker,
    paths: HubPaths,
    guard: Guard,
    ready: bool,
    seq: u64,
    list: Vec<Instance>,
    active_id: Option<String>,
    /// id to version read from the game (None: no build detected)
    versions: HashMap<String, Option<String>>,
    version_reads: HashMap<String, VersionRead>,
}

struct GlobalStore(Entity<InstanceStore>);

impl Global for GlobalStore {}

/// Creates the store; the backend is installed before.
pub fn init(cx: &mut App) {
    let (paths, guard) = (backend(cx).paths.clone(), backend(cx).guard.clone());
    let store = cx.new(|_| InstanceStore {
        worker: Worker::start(),
        paths,
        guard,
        ready: false,
        seq: 0,
        list: Vec::new(),
        active_id: None,
        versions: HashMap::new(),
        version_reads: HashMap::new(),
    });
    cx.set_global(GlobalStore(store));
}

fn log_save<T>(saved: Result<T>) {
    if let Err(error) = saved {
        log::error!("Could not save the instance list: {error}");
    }
}

/// Logs a failed save of the list.
pub fn log_unsaved<T: 'static>(saved: Pending<Result<T>>, cx: &App) {
    cx.spawn(async move |_| log_save(saved.await)).detach();
}

/// The picked build becomes the instance's channel and pending install.
fn set_build(instance: &mut Instance, build: BuildOption) {
    instance.channel = Some(picked_channel(&build));
    instance.pending_install = Some(build);
}

impl InstanceStore {
    pub fn global(cx: &App) -> Entity<InstanceStore> {
        cx.global::<GlobalStore>().0.clone()
    }

    pub fn active_instance(cx: &App) -> Option<Instance> {
        cx.global::<GlobalStore>().0.read(cx).active().cloned()
    }

    /// The version read from an instance's game; None when unread or no build.
    pub fn version_of(id: &str, cx: &App) -> Option<String> {
        cx.global::<GlobalStore>().0.read(cx).version(id).map(String::from)
    }

    pub fn ready(&self) -> bool {
        self.ready
    }

    pub fn list(&self) -> &[Instance] {
        &self.list
    }

    pub fn get(&self, id: &str) -> Option<&Instance> {
        self.list.iter().find(|inst| inst.id == id)
    }

    pub fn active_id(&self) -> Option<&str> {
        self.active_id.as_deref()
    }

    pub fn active(&self) -> Option<&Instance> {
        self.active_id.as_deref().and_then(|id| self.get(id))
    }

    /// [`Self::version_of`] on the store itself.
    pub fn version(&self, id: &str) -> Option<&str> {
        self.versions.get(id).and_then(|v| v.as_deref())
    }

    /// `Some(None)`: read, no build detected.
    #[cfg(test)]
    pub fn version_read(&self, id: &str) -> Option<Option<&str>> {
        self.versions.get(id).map(|v| v.as_deref())
    }

    fn apply(&mut self, snap: Snapshot, cx: &mut Context<Self>) {
        // replies may come back out of order
        if snap.seq <= self.seq {
            return;
        }
        self.seq = snap.seq;
        self.list = snap.list;
        self.active_id = snap.active_id;
        self.versions
            .retain(|id, _| self.list.iter().any(|inst| &inst.id == id));
        cx.notify();
    }

    /// Runs `flow` to its end, also when the returned future is dropped.
    fn keep_running<T: Send + 'static>(
        cx: &mut Context<Self>,
        flow: impl AsyncFnOnce(WeakEntity<Self>, &mut AsyncApp) -> T + 'static,
    ) -> Pending<T> {
        let (reply, answer) = oneshot::channel();
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            reply.send(flow(this, cx).await).ok();
        })
        .detach();
        async move {
            match answer.await {
                Ok(out) => out,
                // the app is closing
                Err(_) => std::future::pending().await,
            }
        }
        .boxed()
    }

    /// Runs `change` on the worker and applies the result to the views.
    fn mutate<T: Send + 'static>(
        &mut self,
        change: impl FnOnce(&mut Instances) -> Result<T> + Send + 'static,
        cx: &mut Context<Self>,
    ) -> Pending<Result<T>> {
        let work = self.worker.run(change);
        Self::keep_running(cx, async move |this, cx| {
            let (result, snap) = work
                .await
                .unwrap_or_else(|_| (Err(Error::from("The instance list thread stopped")), None));
            if let Some(snap) = snap {
                this.update(cx, |this, cx| this.apply(snap, cx)).ok();
            }
            result
        })
    }

    /// Reads the registry, adopting Hub 0.1's game folder.
    pub fn load(&mut self, cx: &mut Context<Self>) -> Pending<()> {
        let work = self.worker.load(self.paths.clone());
        Self::keep_running(cx, async move |this, cx| {
            let snap = work.await;
            this.update(cx, |this, cx| {
                if let Ok(snap) = snap {
                    this.apply(snap, cx);
                }
                this.ready = true;
                cx.notify();
            })
            .ok();
        })
    }

    pub fn set_active(&mut self, id: &str, cx: &mut Context<Self>) -> Pending<Result<()>> {
        let id = id.to_string();
        self.mutate(move |instances| instances.set_active(&id), cx)
    }

    /// Changes one instance; resolves to it as it is now.
    pub fn update(
        &mut self,
        id: &str,
        change: impl FnOnce(&mut Instance) + Send + 'static,
        cx: &mut Context<Self>,
    ) -> Pending<Result<Option<Instance>>> {
        let id = id.to_string();
        self.mutate(move |instances| instances.update(&id, change), cx)
    }

    /// Records the build picked for an instance; the overview installs it.
    pub fn set_pending(
        &mut self,
        id: &str,
        build: BuildOption,
        cx: &mut Context<Self>,
    ) -> Pending<Result<Option<Instance>>> {
        self.update(id, move |inst| set_build(inst, build), cx)
    }

    /// Renames an instance; a blank name gives the default one.
    pub fn rename(&mut self, id: &str, name: String, cx: &mut Context<Self>) -> Pending<Result<Option<Instance>>> {
        let id = id.to_string();
        self.mutate(move |instances| instances.rename(&id, &name), cx)
    }

    /// Creates an instance folder in the Hub folder with `build` pending, and selects it.
    pub fn create(
        &mut self,
        name: Option<String>,
        build: BuildOption,
        cx: &mut Context<Self>,
    ) -> Pending<Result<Instance>> {
        let guard = self.guard.clone();
        let folder = runtime::run(async move { guard.create_instance_dir().await });
        Self::keep_running(cx, async move |this, cx| {
            let path = folder.await?;
            let add = move |instances: &mut Instances| {
                let made = instances.add_created(&path, name.as_deref())?;
                let pending = instances.update(&made.id, |inst| set_build(inst, build))?;
                Ok(pending.unwrap_or(made))
            };
            let added = this.update(cx, |this, cx| this.mutate(add, cx));
            added.map_err(|error| Error::from(error.to_string()))?.await
        })
    }

    /// Adds a folder the user picked and selects it; one already listed is selected.
    pub fn attach(&mut self, dir: PathBuf, name: Option<String>, cx: &mut Context<Self>) -> Pending<Result<Instance>> {
        let guard = self.guard.clone();
        self.mutate(
            move |instances| {
                let dir = guard.attach_instance_dir(&dir)?;
                instances.attach(&dir, name.as_deref())
            },
            cx,
        )
    }

    /// Removes the instance from the list only; no files are deleted.
    pub fn detach(&mut self, id: &str, cx: &mut Context<Self>) -> Pending<Result<()>> {
        let id = id.to_string();
        self.versions.remove(&id);
        self.mutate(move |instances| instances.detach(&id), cx)
    }

    /// Reads the instance's version from its game; reads that overlap share one.
    pub fn refresh_version(&mut self, id: &str, cx: &mut Context<Self>) -> VersionRead {
        if let Some(running) = self.version_reads.get(id) {
            return running.clone();
        }
        let Some(instance) = self.get(id) else {
            return async { None }.boxed().shared();
        };
        let (dir, guard) = (instance.dir(), self.guard.clone());
        let read = runtime::run(async move { Ok(hub_core::binver::read_instance_version(&guard, &dir).await) });
        let for_id = id.to_string();
        let read = Self::keep_running(cx, async move |this, cx| {
            let version = read.await.unwrap_or(None);
            let recorded = this.update(cx, |this, cx| {
                this.versions.insert(for_id.clone(), version.clone());
                cx.notify();
                let (id, record) = (for_id.clone(), version.clone());
                this.mutate(move |instances| instances.record_version(&id, record.as_deref()), cx)
            });
            if let Ok(recorded) = recorded {
                log_save(recorded.await);
            }
            this.update(cx, |this, _| this.version_reads.remove(&for_id)).ok();
            version
        })
        .shared();
        self.version_reads.insert(id.to_string(), read.clone());
        read
    }

    /// Points the instance's Config.ini at the shared song library.
    pub fn link_global_songs(&mut self, id: &str, cx: &mut Context<Self>) -> Pending<()> {
        let Some(instance) = self.get(id).cloned() else {
            return async {}.boxed();
        };
        let known = self.version(id).map(String::from);
        let read = known.is_none().then(|| self.refresh_version(id, cx));
        let guard = self.guard.clone();
        Self::keep_running(cx, async move |_, cx| {
            let version = match read {
                Some(read) => read.await,
                None => known,
            };
            // an unreadable version keeps the local folder
            let include_local = hub_core::instances::keeps_local_songs(version.as_deref());
            let dir = instance.dir();
            let linked =
                runtime::run(async move { hub_core::instances::link_global_songs(&guard, &dir, include_local).await });
            if let Err(error) = linked.await {
                log::error!("Failed to link the global Songs folder: {error}");
                cx.update(|cx| warn_unlinked(&instance.name, &error, cx));
            }
        })
    }

    /// Loads the list, then reads every version and links the shared songs.
    pub fn start(&mut self, cx: &mut Context<Self>) -> Pending<()> {
        let load = self.load(cx);
        Self::keep_running(cx, async move |this, cx| {
            load.await;
            this.update(cx, |this, cx| {
                let ids: Vec<String> = this.list.iter().map(|inst| inst.id.clone()).collect();
                for id in ids {
                    drop(this.refresh_version(&id, cx));
                    drop(this.link_global_songs(&id, cx));
                }
            })
            .ok();
        })
    }

    #[cfg(test)]
    pub fn load_blocking(&mut self) {
        if let Ok(snap) = futures::executor::block_on(self.worker.load(self.paths.clone())) {
            self.seq = snap.seq;
            self.list = snap.list;
            self.active_id = snap.active_id;
        }
        self.ready = true;
    }
}

/// Toasts the one song link failure the user can act on.
pub fn warn_unlinked(instance: &str, error: &Error, cx: &mut App) {
    if error.is_songs_path_unstorable() {
        let message = t_args("errors.songs_link_failed", &[("name", instance.into())]);
        show_toast(cx, Toast::error(message).details(error.to_string()));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::Backend;
    use crate::test_support::{await_in, wait_until};
    use gpui_kit as gpui;
    use gpui_kit::TestAppContext;

    fn setup(cx: &mut TestAppContext) -> (tempfile::TempDir, Entity<InstanceStore>) {
        let tmp = tempfile::tempdir().unwrap();
        let paths = HubPaths::under(tmp.path());
        cx.update(|cx| {
            crate::activity::init(cx);
            Backend::new(paths, None).install(cx);
            init(cx);
        });
        let store = cx.update(|cx| InstanceStore::global(cx));
        (tmp, store)
    }

    #[gpui::test]
    fn create_attach_rename_select_detach(cx: &mut TestAppContext) {
        let (tmp, store) = setup(cx);
        let load = store.update(cx, |s, cx| s.load(cx));
        await_in(cx, load);
        store.read_with(cx, |s, _| {
            assert!(s.ready());
            assert!(s.list().is_empty());
            assert_eq!(s.active_id(), None);
        });

        let create = store.update(cx, |s, cx| s.create(Some("  ".into()), BuildOption::Stable, cx));
        let created = await_in(cx, create).expect("created");
        assert_eq!(created.name, "OpenTaiko");
        assert!(created.dir().is_dir());
        assert_eq!(created.pending_install, Some(BuildOption::Stable));

        let game = tmp.path().join("games").join("Mine");
        std::fs::create_dir_all(&game).unwrap();
        std::fs::write(game.join("version.json"), r#"{"version":"0.6.0.5"}"#).unwrap();
        let attach = store.update(cx, |s, cx| s.attach(game.clone(), None, cx));
        let attached = await_in(cx, attach).expect("attached");
        assert_eq!(attached.name, "Mine");
        store.read_with(cx, |s, _| {
            assert_eq!(s.list().len(), 2);
            assert_eq!(s.active_id(), Some(attached.id.as_str()));
        });

        // the same folder again selects it
        let select = store.update(cx, |s, cx| s.set_active(&created.id, cx));
        await_in(cx, select).unwrap();
        let again = store.update(cx, |s, cx| s.attach(game.clone(), Some("x".into()), cx));
        assert_eq!(await_in(cx, again).unwrap().id, attached.id);
        store.read_with(cx, |s, _| assert_eq!(s.active_id(), Some(attached.id.as_str())));

        // overlapping reads share one; a found build marks the channel
        let (a, b) = store.update(cx, |s, cx| {
            (s.refresh_version(&attached.id, cx), s.refresh_version(&attached.id, cx))
        });
        assert_eq!(await_in(cx, a), Some("0.6.0.5".to_string()));
        assert_eq!(await_in(cx, b), Some("0.6.0.5".to_string()));
        wait_until(cx, |cx| {
            store.read_with(cx, |s, _| s.get(&attached.id).unwrap().channel.is_some())
        });
        store.read_with(cx, |s, _| {
            assert_eq!(s.version(&attached.id), Some("0.6.0.5"));
            assert_eq!(s.version_read(&created.id), None);
        });

        let rename = store.update(cx, |s, cx| s.rename(&created.id, "Renamed".into(), cx));
        await_in(cx, rename).unwrap();
        let detach = store.update(cx, |s, cx| s.detach(&attached.id, cx));
        await_in(cx, detach).unwrap();
        store.read_with(cx, |s, _| {
            assert_eq!(s.list().len(), 1);
            assert_eq!(s.list()[0].name, "Renamed");
            assert_eq!(s.active_id(), Some(created.id.as_str()));
            assert_eq!(s.version_read(&attached.id), None);
        });

        // written to the registry file
        let paths = HubPaths::under(tmp.path());
        let saved = std::fs::read_to_string(paths.instances_file()).unwrap();
        assert!(saved.contains("Renamed") && !saved.contains("\"Mine\""));
        assert!(game.exists());
    }

    #[gpui::test]
    fn start_links_the_shared_songs(cx: &mut TestAppContext) {
        let (tmp, store) = setup(cx);
        store.update(cx, |s, _| s.load_blocking());
        let game = tmp.path().join("Game");
        std::fs::create_dir_all(&game).unwrap();
        let attach = store.update(cx, |s, cx| s.attach(game.clone(), None, cx));
        let attached = await_in(cx, attach).unwrap();

        let link = store.update(cx, |s, cx| s.link_global_songs(&attached.id, cx));
        await_in(cx, link);
        let paths = HubPaths::under(tmp.path());
        assert!(paths.global_songs().unwrap().is_dir());
        let config = std::fs::read(game.join("Config.ini")).unwrap_or_default();
        assert!(!config.is_empty(), "Config.ini written");
        // no build: read as such
        store.read_with(cx, |s, _| assert_eq!(s.version_read(&attached.id), Some(None)));
    }
}
