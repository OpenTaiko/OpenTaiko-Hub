//! Instance list for views (old `stores/instances.ts`).

use std::{collections::HashMap, path::PathBuf, sync::mpsc};

use futures::{
    FutureExt as _,
    channel::oneshot,
    future::{BoxFuture, Shared},
};
use gpui_kit::{App, AppContext as _, AsyncApp, Context, Entity, Global, WeakEntity};
use hub_core::{Error, Guard, HubPaths, Instance, Instances, Result};

use crate::{
    components::{Toast, push_toast_later},
    i18n::t_args,
    runtime,
    state::Backend,
};

/// What the views show of the registry after a change.
#[derive(Clone, Debug)]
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
            let mut seq = 0;
            for op in rx {
                seq += 1;
                op(&mut slot, seq);
            }
        });
        if let Err(error) = spawned {
            log::error!("Could not start the instance list thread: {error}");
        }
        Self { tx }
    }

    /// Runs `change` on the registry; the result comes with the registry as it is after.
    fn run<T: Send + 'static>(
        &self,
        change: impl FnOnce(&mut Instances) -> Result<T> + Send + 'static,
    ) -> Pending<(Result<T>, Option<Snapshot>)> {
        let (reply, answer) = oneshot::channel();
        let op: Op = Box::new(move |slot, seq| {
            let out = match slot {
                Some(instances) => {
                    let result = change(instances);
                    (result, Some(snapshot(instances, seq)))
                }
                None => (Err(Error::from("The instance list is not loaded")), None),
            };
            reply.send(out).ok();
        });
        let sent = self.tx.send(op).is_ok();
        async move {
            if !sent {
                return (Err(Error::from("The instance list thread stopped")), None);
            }
            answer
                .await
                .unwrap_or_else(|_| (Err(Error::from("The instance list thread stopped")), None))
        }
        .boxed()
    }

    fn load(&self, paths: HubPaths) -> Pending<Option<Snapshot>> {
        let (reply, answer) = oneshot::channel();
        let op: Op = Box::new(move |slot, seq| {
            let instances = Instances::load(&paths);
            let snap = snapshot(&instances, seq);
            *slot = Some(instances);
            reply.send(snap).ok();
        });
        let sent = self.tx.send(op).is_ok();
        async move {
            if !sent {
                return None;
            }
            answer.await.ok()
        }
        .boxed()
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
pub type VersionRead = Shared<BoxFuture<'static, Option<String>>>;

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
    /// id → version read from the game (None: no build detected)
    versions: HashMap<String, Option<String>>,
    version_reads: HashMap<String, VersionRead>,
}

struct GlobalStore(Entity<InstanceStore>);

impl Global for GlobalStore {}

/// Creates the store over the installed backend; does nothing without one.
pub fn init(cx: &mut App) {
    let Some(backend) = cx.try_global::<Backend>() else {
        return;
    };
    let (paths, guard) = (backend.paths.clone(), backend.guard.clone());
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

impl InstanceStore {
    /// The store; panics before [`init`].
    pub fn global(cx: &App) -> Entity<InstanceStore> {
        cx.global::<GlobalStore>().0.clone()
    }

    /// The store, when one was created.
    pub fn try_global(cx: &App) -> Option<Entity<InstanceStore>> {
        cx.try_global::<GlobalStore>().map(|g| g.0.clone())
    }

    /// The list has been read (`instancesReady`).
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

    /// The version read from the instance's game; None when unread or no build.
    pub fn version(&self, id: &str) -> Option<&str> {
        self.versions.get(id).and_then(|v| v.as_deref())
    }

    /// The version once read (`Some(None)`: no build detected); None before the first read.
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
        self.versions.retain(|id, _| snap_has(&self.list, id));
        cx.notify();
    }

    /// Runs `change` on the worker and applies the result to the views.
    fn mutate<T: Send + 'static>(
        &mut self,
        change: impl FnOnce(&mut Instances) -> Result<T> + Send + 'static,
        cx: &mut Context<Self>,
    ) -> Pending<Result<T>> {
        let work = self.worker.run(change);
        let (reply, answer) = oneshot::channel();
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let (result, snap) = work.await;
            if let Some(snap) = snap {
                this.update(cx, |this, cx| this.apply(snap, cx)).ok();
            }
            reply.send(result).ok();
        })
        .detach();
        async move { answer.await.unwrap_or_else(|_| Err(Error::from("The app is closing"))) }.boxed()
    }

    /// Reads the registry, adopting Hub 0.1's game folder (`loadInstances`).
    pub fn load(&mut self, cx: &mut Context<Self>) -> Pending<()> {
        let work = self.worker.load(self.paths.clone());
        let (reply, answer) = oneshot::channel::<()>();
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let snap = work.await;
            this.update(cx, |this, cx| {
                if let Some(snap) = snap {
                    this.apply(snap, cx);
                }
                this.ready = true;
                cx.notify();
            })
            .ok();
            reply.send(()).ok();
        })
        .detach();
        async move {
            answer.await.ok();
        }
        .boxed()
    }

    /// Selects an instance.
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

    /// Renames an instance; a blank name gives the default one.
    pub fn rename(&mut self, id: &str, name: String, cx: &mut Context<Self>) -> Pending<Result<Option<Instance>>> {
        let id = id.to_string();
        self.mutate(move |instances| instances.rename(&id, &name), cx)
    }

    /// Creates a new instance folder in the Hub folder and selects it (`createInstance`).
    pub fn create(&mut self, name: Option<String>, cx: &mut Context<Self>) -> Pending<Result<Instance>> {
        let guard = self.guard.clone();
        let (reply, answer) = oneshot::channel();
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let made =
                runtime::spawn_detached(async move { hub_core::instances::create_instance_folder(&guard).await })
                    .await
                    .unwrap_or_else(|e| Err(Error::from(format!("Task failed: {e}"))));
            let result = match made {
                Ok(path) => {
                    let added = this.update(cx, |this, cx| {
                        this.mutate(move |instances| instances.add_created(&path, name.as_deref()), cx)
                    });
                    match added {
                        Ok(added) => added.await,
                        Err(_) => Err(Error::from("The app is closing")),
                    }
                }
                Err(error) => Err(error),
            };
            reply.send(result).ok();
        })
        .detach();
        async move { answer.await.unwrap_or_else(|_| Err(Error::from("The app is closing"))) }.boxed()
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

    /// Reads the instance's version from its game (`refreshInstanceVersion`); reads that
    /// overlap share one.
    pub fn refresh_version(&mut self, id: &str, cx: &mut Context<Self>) -> VersionRead {
        if let Some(running) = self.version_reads.get(id) {
            return running.clone();
        }
        let Some(instance) = self.get(id) else {
            return async { None }.boxed().shared();
        };
        let dir = instance.dir();
        let guard = self.guard.clone();
        let id = id.to_string();
        let (reply, answer) = oneshot::channel();
        cx.spawn({
            let id = id.clone();
            async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
                let version =
                    runtime::spawn_detached(async move { hub_core::binver::read_instance_version(&guard, &dir).await })
                        .await
                        .unwrap_or(None);
                let recorded = this.update(cx, |this, cx| {
                    this.versions.insert(id.clone(), version.clone());
                    cx.notify();
                    let record = version.clone();
                    let id = id.clone();
                    this.mutate(move |instances| instances.record_version(&id, record), cx)
                });
                if let Ok(recorded) = recorded
                    && let Err(error) = recorded.await
                {
                    log::error!("Could not save the instance list: {error}");
                }
                this.update(cx, |this, _| this.version_reads.remove(&id)).ok();
                reply.send(version).ok();
            }
        })
        .detach();
        let read: VersionRead = async move { answer.await.ok().flatten() }.boxed().shared();
        self.version_reads.insert(id, read.clone());
        read
    }

    /// Points the instance's Config.ini at the shared song library (`linkGlobalSongs`).
    pub fn link_global_songs(&mut self, id: &str, cx: &mut Context<Self>) -> Pending<()> {
        let (reply, answer) = oneshot::channel::<()>();
        let Some(instance) = self.get(id).cloned() else {
            reply.send(()).ok();
            return async move {
                answer.await.ok();
            }
            .boxed();
        };
        let known = self.version(id).map(String::from);
        let read = known.is_none().then(|| self.refresh_version(id, cx));
        let guard = self.guard.clone();
        cx.spawn(async move |_, cx: &mut AsyncApp| {
            let version = match read {
                Some(read) => read.await,
                None => known,
            };
            // an unreadable version keeps the local folder
            let include_local = hub_core::instances::keeps_local_songs(version.as_deref());
            let dir = instance.dir();
            let linked = runtime::spawn_detached(async move {
                hub_core::instances::link_global_songs(&guard, &dir, include_local).await
            })
            .await
            .unwrap_or_else(|e| Err(Error::from(format!("Task failed: {e}"))));
            if let Err(error) = linked {
                log::error!("Failed to link the global Songs folder: {error}");
                // the one cause the user can act on
                if error.is_songs_path_unstorable() {
                    let message = t_args("errors.songs_link_failed", &[("name", instance.name.clone().into())]);
                    cx.update(|cx| push_toast_later(cx, Toast::error(message).details(error.to_string())));
                }
            }
            reply.send(()).ok();
        })
        .detach();
        async move {
            answer.await.ok();
        }
        .boxed()
    }

    /// Loads the list, then reads every version and links the shared songs.
    pub fn start(&mut self, cx: &mut Context<Self>) -> Pending<()> {
        let load = self.load(cx);
        let (reply, answer) = oneshot::channel::<()>();
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            load.await;
            this.update(cx, |this, cx| {
                let ids: Vec<String> = this.list.iter().map(|inst| inst.id.clone()).collect();
                for id in ids {
                    drop(this.refresh_version(&id, cx));
                    drop(this.link_global_songs(&id, cx));
                }
            })
            .ok();
            reply.send(()).ok();
        })
        .detach();
        async move {
            answer.await.ok();
        }
        .boxed()
    }

    /// Loads the list and waits for it; tests only.
    #[cfg(test)]
    pub fn load_blocking(&mut self) {
        let snap = futures::executor::block_on(self.worker.load(self.paths.clone()));
        if let Some(snap) = snap {
            self.seq = snap.seq;
            self.list = snap.list;
            self.active_id = snap.active_id;
        }
        self.ready = true;
    }
}

fn snap_has(list: &[Instance], id: &str) -> bool {
    list.iter().any(|inst| inst.id == id)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::{await_in, wait_until};
    use gpui_kit as gpui;
    use gpui_kit::TestAppContext;

    fn setup(cx: &mut TestAppContext) -> (tempfile::TempDir, Entity<InstanceStore>) {
        let tmp = tempfile::tempdir().unwrap();
        let paths = HubPaths::under(tmp.path());
        cx.update(|cx| {
            crate::activity::init(cx);
            Backend::new(paths, None, Default::default()).install(cx);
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

        let create = store.update(cx, |s, cx| s.create(Some("  ".into()), cx));
        let created = await_in(cx, create).expect("created");
        assert_eq!(created.name, "OpenTaiko");
        assert!(created.dir().is_dir());
        assert!(created.channel.is_none());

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
