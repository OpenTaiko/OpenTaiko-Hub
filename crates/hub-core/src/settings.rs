// preferences in settings.json

use std::path::{Path, PathBuf};
use std::sync::Mutex;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::Result;

const SETTINGS_FILE: &str = "settings.json";

/// The preferences. A field left out is not set.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct HubSettings {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub theme: Option<String>,
    /// `dark` or `light`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mode: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub locale: Option<String>,
}

impl HubSettings {
    fn any_set(&self) -> bool {
        self.theme.is_some() || self.mode.is_some() || self.locale.is_some()
    }

    /// `change` over `self`: its set fields win.
    fn merged(&self, change: &HubSettings) -> HubSettings {
        HubSettings {
            theme: change.theme.clone().or_else(|| self.theme.clone()),
            mode: change.mode.clone().or_else(|| self.mode.clone()),
            locale: change.locale.clone().or_else(|| self.locale.clone()),
        }
    }
}

fn read_json(path: &Path) -> Option<Value> {
    serde_json::from_slice(&std::fs::read(path).ok()?).ok()
}

/// A string field; anything else reads as not set.
fn string_at(json: Option<&Value>, key: &str) -> Option<String> {
    json?.get(key)?.as_str().map(String::from)
}

/// The three files of Hub 0.2 and earlier, as one value.
pub fn from_legacy_files(theme: Option<&Value>, mode: Option<&Value>, language: Option<&Value>) -> HubSettings {
    HubSettings {
        theme: string_at(theme, "theme"),
        mode: string_at(mode, "thememode"),
        locale: string_at(language, "locale"),
    }
}

/// The preferences, loaded once; saves never overlap.
pub struct Settings {
    dir: PathBuf,
    current: Mutex<HubSettings>,
}

impl Settings {
    /// Reads settings.json in `config_dir`, or the legacy files when it does not exist
    /// (moving them over once). Blocking.
    pub fn load(config_dir: &Path) -> Self {
        let stored = read_json(&config_dir.join(SETTINGS_FILE));
        let current = match &stored {
            Some(json) => HubSettings {
                theme: string_at(Some(json), "theme"),
                mode: string_at(Some(json), "mode"),
                locale: string_at(Some(json), "locale"),
            },
            // legacy files: read once, left in place
            None => from_legacy_files(
                read_json(&config_dir.join("theme.json")).as_ref(),
                read_json(&config_dir.join("thememode.json")).as_ref(),
                read_json(&config_dir.join("language.json")).as_ref(),
            ),
        };
        let settings = Self {
            dir: config_dir.to_path_buf(),
            current: Mutex::new(current.clone()),
        };
        // moved over once, so the old files are not read at every start
        if stored.is_none() && current.any_set() {
            if let Err(e) = settings.write(&current) {
                log::warn!("Could not save the settings: {e}");
            }
        }
        settings
    }

    /// The preferences as they are now.
    pub fn get(&self) -> HubSettings {
        self.current.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    /// Applies the set fields of `change` and saves. Blocking.
    pub fn save(&self, change: &HubSettings) -> Result<()> {
        // held through the write: callers order their saves
        let mut current = self.current.lock().unwrap_or_else(|e| e.into_inner());
        *current = current.merged(change);
        let result = self.write(&current);
        if let Err(e) = &result {
            log::error!("Could not save the settings: {e}");
        }
        result
    }

    fn write(&self, settings: &HubSettings) -> Result<()> {
        let text = serde_json::to_string(settings).map_err(|e| e.to_string())?;
        crate::writes::write_settings_file(&self.dir, SETTINGS_FILE, &text)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_legacy_files_are_read_once_and_moved_over() {
        let tmp = tempfile::tempdir().unwrap();
        std::fs::write(tmp.path().join("theme.json"), r#"{"theme":"sakura"}"#).unwrap();
        std::fs::write(tmp.path().join("thememode.json"), r#"{"thememode":"dark"}"#).unwrap();
        std::fs::write(tmp.path().join("language.json"), r#"{"locale":5}"#).unwrap();
        let settings = Settings::load(tmp.path());
        let expected = HubSettings {
            theme: Some("sakura".into()),
            mode: Some("dark".into()),
            locale: None,
        };
        assert_eq!(settings.get(), expected);
        assert_eq!(
            std::fs::read_to_string(tmp.path().join(SETTINGS_FILE)).unwrap(),
            r#"{"theme":"sakura","mode":"dark"}"#
        );
        // left as they are
        assert!(tmp.path().join("theme.json").exists());
        // settings.json wins from now on
        std::fs::write(tmp.path().join("theme.json"), r#"{"theme":"other"}"#).unwrap();
        assert_eq!(Settings::load(tmp.path()).get(), expected);
    }

    #[test]
    fn a_fresh_install_writes_nothing_until_a_change() {
        let tmp = tempfile::tempdir().unwrap();
        let settings = Settings::load(&tmp.path().join("config"));
        assert_eq!(settings.get(), HubSettings::default());
        assert!(!tmp.path().join("config").join(SETTINGS_FILE).exists());
        settings
            .save(&HubSettings {
                locale: Some("ja".into()),
                ..Default::default()
            })
            .unwrap();
        settings
            .save(&HubSettings {
                mode: Some("light".into()),
                ..Default::default()
            })
            .unwrap();
        let reloaded = Settings::load(&tmp.path().join("config")).get();
        assert_eq!(
            reloaded,
            HubSettings {
                theme: None,
                mode: Some("light".into()),
                locale: Some("ja".into())
            }
        );
    }

    #[test]
    fn a_damaged_file_reads_as_no_preferences() {
        let tmp = tempfile::tempdir().unwrap();
        std::fs::write(tmp.path().join(SETTINGS_FILE), "{ cut").unwrap();
        std::fs::write(tmp.path().join("theme.json"), r#"{"theme":"sakura"}"#).unwrap();
        // unreadable counts as missing, as the old Hub read it
        assert_eq!(Settings::load(tmp.path()).get().theme.as_deref(), Some("sakura"));
    }
}
