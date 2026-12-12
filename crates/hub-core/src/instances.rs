// Registry of managed OpenTaiko instances, kept in instances.json in the config folder.
// `channel == None` means no build has been installed into the folder yet.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use serde_json::{Map, Value};

pub use hub_model::types::{BuildChannel, BuildOption, ExperimentalBuild, Instance, InstanceRegistry};

use crate::guard::Guard;
use crate::paths::HubPaths;
use crate::Result;

fn new_instance(path: &Path, name: String, channel: Option<BuildChannel>) -> Instance {
    Instance {
        id: uuid::Uuid::new_v4().to_string(),
        name,
        path: path.to_string_lossy().into_owned(),
        channel,
        experimental: None,
        created_at: now_iso(),
        pending_install: None,
        extra: Map::new(),
    }
}

/// Paths compare as the old Hub compared them: slashes and a trailing separator ignored,
/// Windows paths without regard to case.
pub fn normalize_path(path: &str) -> String {
    let normalized = path.replace('/', "\\");
    let normalized = normalized.trim_end_matches('\\');
    let bytes = normalized.as_bytes();
    let windows = (bytes.len() >= 3 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' && bytes[2] == b'\\')
        || normalized.starts_with("\\\\");
    if windows {
        normalized.to_lowercase()
    } else {
        normalized.to_string()
    }
}

/// "OpenTaiko", then "OpenTaiko (2)", "OpenTaiko (3)"… for an instance created without a
/// name. The folder keeps its unique name; this is only what the user reads.
pub fn default_instance_name<S: AsRef<str>>(taken: &[S]) -> String {
    let names: std::collections::HashSet<String> = taken.iter().map(|n| n.as_ref().trim().to_lowercase()).collect();
    if !names.contains("opentaiko") {
        return "OpenTaiko".to_string();
    }
    let mut n = 2;
    while names.contains(&format!("opentaiko ({n})")) {
        n += 1;
    }
    format!("OpenTaiko ({n})")
}

/// The list and selection decided from what was stored plus what is on disk.
#[derive(Debug)]
pub struct Resolved {
    pub list: Vec<Instance>,
    pub active_id: Option<String>,
    pub adopted: bool,
}

/// Decides the instance list and the selected instance. All IO is passed in, so the
/// upgrade paths can be tested.
///
/// The registry lives in the shared config folder, so it can already exist (written by
/// another Hub build) while this install's own game folder has never been added. Adoption
/// therefore runs on every load, not only when the registry is missing.
pub fn resolve_instances(
    stored: Vec<Instance>,
    stored_active_id: Option<&str>,
    legacy_path: Option<&str>,
    path_exists: impl Fn(&str) -> bool,
    make_instance: impl FnOnce(&str) -> Instance,
) -> Resolved {
    let mut list = stored;
    let mut adopted: Option<String> = None;
    if let Some(legacy) = legacy_path {
        let known = list
            .iter()
            .any(|inst| normalize_path(&inst.path) == normalize_path(legacy));
        if !known && path_exists(legacy) {
            let instance = make_instance(legacy);
            adopted = Some(instance.id.clone());
            list.push(instance);
        }
    }
    // A freshly adopted folder is this install's own game, so it is selected. Otherwise
    // the stored selection, falling back to an instance that still exists on disk.
    let active = adopted
        .clone()
        .or_else(|| {
            list.iter()
                .find(|inst| Some(inst.id.as_str()) == stored_active_id)
                .map(|inst| inst.id.clone())
        })
        .or_else(|| {
            list.iter()
                .find(|inst| path_exists(&inst.path))
                .map(|inst| inst.id.clone())
        })
        .or_else(|| list.first().map(|inst| inst.id.clone()));
    Resolved {
        list,
        active_id: active,
        adopted: adopted.is_some(),
    }
}

/// The instance list and the selected instance. Every change is saved at once (blocking,
/// a small file); the app keeps one and changes it from one place at a time.
pub struct Instances {
    config_dir: PathBuf,
    list: Vec<Instance>,
    active_id: Option<String>,
    /// Version read from each instance's game (None: no build detected).
    versions: HashMap<String, Option<String>>,
}

impl Instances {
    /// Reads instances.json (or its copy when it cannot be read), adopts Hub 0.1's game
    /// folder, and saves when that changed anything. Blocking.
    pub fn load(paths: &HubPaths) -> Self {
        let file = paths.instances_file();
        let read = |path: &Path| -> Option<Value> { serde_json::from_slice(&std::fs::read(path).ok()?).ok() };
        let mut found = true;
        let data = read(&file).or_else(|| {
            // no registry yet, or one that cannot be read: the copy beats starting over
            found = false;
            let copy = read(&file.with_file_name(format!("{}.bak", crate::writes::INSTANCE_LIST)));
            if copy.is_some() {
                log::warn!("The instance list could not be read; using its previous copy");
            }
            copy
        });
        let stored: Vec<Instance> = data
            .as_ref()
            .and_then(|d| d.get("instances"))
            .and_then(Value::as_array)
            .map(|list| {
                list.iter()
                    .filter_map(|v| match serde_json::from_value::<Instance>(v.clone()) {
                        Ok(instance) => Some(instance),
                        Err(e) => {
                            log::warn!("Skipping an unreadable instance: {e}");
                            None
                        }
                    })
                    .collect()
            })
            .unwrap_or_default();
        let stored_active = data
            .as_ref()
            .and_then(|d| d.get("activeId"))
            .and_then(Value::as_str)
            .map(String::from);

        let legacy = paths.legacy_instance().map(|p| p.to_string_lossy().into_owned());
        let resolved = resolve_instances(
            stored,
            stored_active.as_deref(),
            legacy.as_deref(),
            |p| Path::new(p).exists(),
            |p| new_instance(Path::new(p), "OpenTaiko".into(), Some(BuildChannel::Stable)),
        );
        let changed = !found || resolved.adopted || resolved.active_id != stored_active;
        let instances = Self {
            config_dir: paths.config_dir.clone(),
            list: resolved.list,
            active_id: resolved.active_id,
            versions: HashMap::new(),
        };
        if changed {
            if let Err(e) = instances.persist() {
                log::error!("Could not save the instance list: {e}");
            }
        }
        instances
    }

    fn persist(&self) -> Result<()> {
        let registry = InstanceRegistry {
            version: 1,
            active_id: self.active_id.clone(),
            instances: self.list.clone(),
        };
        let text = serde_json::to_string_pretty(&registry).map_err(|e| e.to_string())?;
        crate::writes::write_settings_file(&self.config_dir, crate::writes::INSTANCE_LIST, &text)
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

    pub fn set_active(&mut self, id: &str) -> Result<()> {
        self.active_id = Some(id.to_string());
        self.persist()
    }

    /// Changes one instance and saves. Returns it as it is now.
    pub fn update(&mut self, id: &str, change: impl FnOnce(&mut Instance)) -> Result<Option<Instance>> {
        if let Some(instance) = self.list.iter_mut().find(|inst| inst.id == id) {
            change(instance);
        }
        self.persist()?;
        Ok(self.get(id).cloned())
    }

    /// Renames an instance; a blank name gives the default one.
    pub fn rename(&mut self, id: &str, name: &str) -> Result<Option<Instance>> {
        let others: Vec<String> = self
            .list
            .iter()
            .filter(|inst| inst.id != id)
            .map(|inst| inst.name.clone())
            .collect();
        let name = match name.trim() {
            "" => default_instance_name(&others),
            trimmed => trimmed.to_string(),
        };
        self.update(id, |inst| inst.name = name)
    }

    /// Adds the folder `Guard::create_instance_dir` just made (see `create_instance_folder`)
    /// and selects it.
    pub fn add_created(&mut self, path: &Path, name: Option<&str>) -> Result<Instance> {
        let name = match name.map(str::trim).filter(|n| !n.is_empty()) {
            Some(name) => name.to_string(),
            None => default_instance_name(&self.list.iter().map(|inst| inst.name.as_str()).collect::<Vec<_>>()),
        };
        self.push_selected(new_instance(path, name, None))
    }

    /// Adds a folder `Guard::attach_instance_dir` accepted and selects it. A folder already
    /// listed is selected instead.
    pub fn attach(&mut self, path: &Path, name: Option<&str>) -> Result<Instance> {
        let key = normalize_path(&path.to_string_lossy());
        if let Some(existing) = self.list.iter().find(|inst| normalize_path(&inst.path) == key).cloned() {
            self.active_id = Some(existing.id.clone());
            self.persist()?;
            return Ok(existing);
        }
        let name = match name.map(str::trim).filter(|n| !n.is_empty()) {
            Some(name) => name.to_string(),
            None => path
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default(),
        };
        self.push_selected(new_instance(path, name, None))
    }

    fn push_selected(&mut self, instance: Instance) -> Result<Instance> {
        self.active_id = Some(instance.id.clone());
        self.list.push(instance.clone());
        self.persist()?;
        Ok(instance)
    }

    /// Removes the instance from the registry only; no files are deleted.
    pub fn detach(&mut self, id: &str) -> Result<()> {
        self.list.retain(|inst| inst.id != id);
        self.versions.remove(id);
        if self.active_id.as_deref() == Some(id) {
            self.active_id = self.list.first().map(|inst| inst.id.clone());
        }
        self.persist()
    }

    /// The version last read from the instance's game, if it was read.
    pub fn version(&self, id: &str) -> Option<Option<&str>> {
        self.versions.get(id).map(|v| v.as_deref())
    }

    /// Records the version read for an instance (`binver::read_instance_version`). A build
    /// without recorded channel can only be a stable or manual install, and is marked so.
    pub fn record_version(&mut self, id: &str, version: Option<String>) -> Result<()> {
        let mark_stable = version.is_some() && self.get(id).is_some_and(|inst| inst.channel.is_none());
        self.versions.insert(id.to_string(), version);
        if mark_stable {
            self.update(id, |inst| inst.channel = Some(BuildChannel::Stable))?;
        }
        Ok(())
    }
}

/// Creates a new instance folder (`OpenTaiko-<uuid>`) in the Hub folder and registers it
/// with the guard. Then `Instances::add_created`.
pub async fn create_instance_folder(guard: &Guard) -> Result<PathBuf> {
    guard
        .create_instance_dir(&format!("OpenTaiko-{}", uuid::Uuid::new_v4()))
        .await
}

/// Points the instance's Config.ini at the shared library, creating the library first.
/// `include_local` keeps the instance's own Songs folder too (the 0.6.0 series keeps its
/// Favorite, Recent and Search boxes there; an unreadable version keeps it as well).
pub async fn link_global_songs(guard: &Guard, instance_dir: &Path, include_local: bool) -> Result<String> {
    let songs = guard
        .paths()
        .global_songs()
        .ok_or("The Hub folder could not be resolved")?;
    tokio::fs::create_dir_all(&songs)
        .await
        .map_err(|e| format!("Could not create {}: {e}", songs.display()))?;
    crate::configini::ensure_config_tjapath(guard, instance_dir, include_local).await
}

/// `include_local` for `link_global_songs`: only the 0.6.0 series keeps its boxes in the
/// instance's own Songs folder; an unreadable version keeps it too.
pub fn keeps_local_songs(version: Option<&str>) -> bool {
    version.is_none_or(|v| hub_model::versions::is_version_in_series(v, 0, 6, 0))
}

/// Now as `2026-01-31T12:34:56.000Z`, as the old Hub stamped instances.
pub fn now_iso() -> String {
    let now = std::time::SystemTime::now();
    let millis = now
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.subsec_millis());
    let (date, time) = crate::logging::utc_parts(now);
    format!("{date}T{time}.{millis:03}Z")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn instance(id: &str, path: &str) -> Instance {
        Instance {
            id: id.into(),
            name: id.into(),
            path: path.into(),
            channel: Some(BuildChannel::Stable),
            experimental: None,
            created_at: "2026-01-01T00:00:00Z".into(),
            pending_install: None,
            extra: Map::new(),
        }
    }

    fn resolve(stored: Vec<Instance>, active: Option<&str>, legacy: Option<&str>, on_disk: &[&str]) -> Resolved {
        resolve_instances(
            stored,
            active,
            legacy,
            |p| on_disk.contains(&p),
            |p| instance("adopted", p),
        )
    }

    #[test]
    fn adopts_the_legacy_game_folder_of_an_upgraded_install_and_selects_it() {
        let result = resolve(vec![], None, Some("C:\\Hub\\OpenTaiko"), &["C:\\Hub\\OpenTaiko"]);
        assert!(result.adopted);
        assert_eq!(
            result.list.iter().map(|i| i.path.as_str()).collect::<Vec<_>>(),
            ["C:\\Hub\\OpenTaiko"]
        );
        assert_eq!(result.active_id.as_deref(), Some("adopted"));
    }

    #[test]
    fn adopts_it_even_when_a_registry_from_another_hub_build_already_exists() {
        let other = instance("other", "D:\\Games\\OpenTaiko");
        let result = resolve(
            vec![other],
            Some("other"),
            Some("C:\\Hub\\OpenTaiko"),
            &["C:\\Hub\\OpenTaiko", "D:\\Games\\OpenTaiko"],
        );
        assert_eq!(
            result.list.iter().map(|i| i.id.as_str()).collect::<Vec<_>>(),
            ["other", "adopted"]
        );
        assert_eq!(result.active_id.as_deref(), Some("adopted"));
    }

    #[test]
    fn does_not_adopt_a_folder_already_registered_whatever_its_spelling_on_windows() {
        let known = instance("known", "c:/hub/opentaiko/");
        let result = resolve(
            vec![known],
            Some("known"),
            Some("C:\\Hub\\OpenTaiko"),
            &["C:\\Hub\\OpenTaiko"],
        );
        assert!(!result.adopted);
        assert_eq!(result.list.len(), 1);
    }

    #[test]
    fn keeps_the_stored_selection_or_falls_back_to_an_instance_that_still_exists() {
        let (a, b) = (instance("a", "/games/a"), instance("b", "/games/b"));
        assert_eq!(
            resolve(vec![a.clone(), b.clone()], Some("b"), None, &["/games/a", "/games/b"])
                .active_id
                .as_deref(),
            Some("b")
        );
        assert_eq!(
            resolve(vec![a.clone(), b.clone()], Some("gone"), None, &["/games/b"])
                .active_id
                .as_deref(),
            Some("b")
        );
        assert_eq!(
            resolve(vec![a, b], Some("gone"), None, &[]).active_id.as_deref(),
            Some("a")
        );
        assert_eq!(resolve(vec![], None, None, &[]).active_id, None);
    }

    #[test]
    fn only_the_060_series_keeps_its_own_songs_folder_linked() {
        assert!(keeps_local_songs(None));
        assert!(keeps_local_songs(Some("0.6.0.83")));
        assert!(!keeps_local_songs(Some("0.6.1.0")));
        assert!(!keeps_local_songs(Some("0.7.0.1")));
        assert!(now_iso().ends_with('Z'));
    }

    #[test]
    fn linux_paths_keep_their_case() {
        assert_eq!(normalize_path("/Games/A/"), "\\Games\\A");
        assert_eq!(normalize_path("C:/Games/A"), "c:\\games\\a");
        assert_eq!(normalize_path("\\\\Server\\Share"), "\\\\server\\share");
    }

    #[test]
    fn numbers_unnamed_instances_after_the_first() {
        assert_eq!(default_instance_name::<&str>(&[]), "OpenTaiko");
        assert_eq!(default_instance_name(&["OpenTaiko"]), "OpenTaiko (2)");
        assert_eq!(default_instance_name(&["opentaiko", "OpenTaiko (2)"]), "OpenTaiko (3)");
        assert_eq!(default_instance_name(&["My build"]), "OpenTaiko");
    }

    #[test]
    fn the_registry_keeps_the_shape_the_old_hub_wrote() {
        let tmp = tempfile::tempdir().unwrap();
        let paths = HubPaths::under(tmp.path());
        std::fs::create_dir_all(&paths.config_dir).unwrap();
        let json = r#"{
  "version": 1,
  "activeId": "b",
  "instances": [
    { "id": "a", "name": "A", "path": "/games/a", "channel": null, "experimental": null, "createdAt": "x" },
    { "id": "b", "name": "B", "path": "/games/b", "channel": "experimental",
      "experimental": { "kind": "indev", "branch": "main", "label": "Main", "sha": "abc" },
      "createdAt": "y", "pendingInstall": { "kind": "prerelease", "tag": "v1", "label": "V1" }, "future": 3 }
  ]
}"#;
        std::fs::write(paths.instances_file(), json).unwrap();
        let mut instances = Instances::load(&paths);
        // nothing changed, nothing written
        assert_eq!(std::fs::read_to_string(paths.instances_file()).unwrap(), json);
        assert_eq!(instances.active().map(|i| i.name.as_str()), Some("B"));
        let b = instances.get("b").unwrap();
        assert_eq!(
            b.experimental,
            Some(ExperimentalBuild::Indev {
                branch: "main".into(),
                label: "Main".into(),
                sha: Some("abc".into()),
                built_at: None
            })
        );
        assert_eq!(
            b.pending_install,
            Some(BuildOption::Prerelease {
                tag: "v1".into(),
                label: "V1".into()
            })
        );

        instances.set_active("a").unwrap();
        let saved: Value = serde_json::from_str(&std::fs::read_to_string(paths.instances_file()).unwrap()).unwrap();
        assert_eq!(saved["activeId"], "a");
        assert_eq!(saved["version"], 1);
        assert_eq!(saved["instances"][0]["channel"], Value::Null);
        assert!(saved["instances"][0].get("pendingInstall").is_none());
        assert_eq!(saved["instances"][1]["experimental"]["kind"], "indev");
        assert_eq!(saved["instances"][1]["future"], 3);
        // the previous list is kept beside it
        assert!(paths.config_dir.join("instances.json.bak").is_file());
    }

    #[test]
    fn an_unreadable_list_falls_back_on_its_copy_and_repairs_it() {
        let tmp = tempfile::tempdir().unwrap();
        let paths = HubPaths::under(tmp.path());
        std::fs::create_dir_all(&paths.config_dir).unwrap();
        std::fs::write(paths.instances_file(), "{ cut").unwrap();
        let copy = r#"{"version":1,"activeId":"a","instances":[{"id":"a","name":"A","path":"/games/a","channel":"stable","experimental":null,"createdAt":"x"}]}"#;
        std::fs::write(paths.config_dir.join("instances.json.bak"), copy).unwrap();
        let instances = Instances::load(&paths);
        assert_eq!(instances.list().len(), 1);
        let repaired: Value = serde_json::from_str(&std::fs::read_to_string(paths.instances_file()).unwrap()).unwrap();
        assert_eq!(repaired["instances"][0]["id"], "a");
    }

    #[test]
    fn instances_are_added_attached_renamed_and_detached() {
        let tmp = tempfile::tempdir().unwrap();
        let paths = HubPaths::under(tmp.path());
        let mut instances = Instances::load(&paths);
        assert!(instances.list().is_empty());
        let first = instances
            .add_created(&tmp.path().join("hub").join("OpenTaiko-1"), None)
            .unwrap();
        assert_eq!(first.name, "OpenTaiko");
        assert_eq!(first.channel, None);
        let second = instances
            .add_created(&tmp.path().join("hub").join("OpenTaiko-2"), Some("  "))
            .unwrap();
        assert_eq!(second.name, "OpenTaiko (2)");
        assert_eq!(instances.active_id(), Some(second.id.as_str()));

        let game = tmp.path().join("Games").join("My Game");
        let attached = instances.attach(&game, None).unwrap();
        assert_eq!(attached.name, "My Game");
        instances.set_active(&first.id).unwrap();
        // the same folder again only selects it
        let again = instances.attach(&game, Some("other")).unwrap();
        assert_eq!(again.id, attached.id);
        assert_eq!(instances.active_id(), Some(attached.id.as_str()));
        assert_eq!(instances.list().len(), 3);

        assert_eq!(
            instances.rename(&attached.id, " Renamed ").unwrap().unwrap().name,
            "Renamed"
        );
        instances.record_version(&attached.id, Some("0.6.0.1".into())).unwrap();
        assert_eq!(instances.get(&attached.id).unwrap().channel, Some(BuildChannel::Stable));
        assert_eq!(instances.version(&attached.id), Some(Some("0.6.0.1")));

        instances.detach(&attached.id).unwrap();
        assert_eq!(instances.active_id(), Some(first.id.as_str()));
        let reloaded = Instances::load(&paths);
        assert_eq!(
            reloaded.list().iter().map(|i| i.name.as_str()).collect::<Vec<_>>(),
            ["OpenTaiko", "OpenTaiko (2)"]
        );
        // folders are left alone
        assert!(!game.exists());
    }

    #[test]
    fn hub_01_game_folder_is_adopted() {
        let tmp = tempfile::tempdir().unwrap();
        let paths = HubPaths::under(tmp.path());
        std::fs::create_dir_all(paths.legacy_instance().unwrap()).unwrap();
        let instances = Instances::load(&paths);
        let adopted = instances.active().unwrap();
        assert_eq!(adopted.name, "OpenTaiko");
        assert_eq!(adopted.channel, Some(BuildChannel::Stable));
        assert!(paths.instances_file().is_file());
    }
}
