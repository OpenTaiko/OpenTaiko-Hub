//! Translations from locales/*.json.

mod message;
mod plural;

use std::collections::HashMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::OnceLock;

/// A value put into a message.
#[derive(Clone, Debug)]
pub enum Arg {
    Str(String),
    Num(f64),
}

impl From<&str> for Arg {
    fn from(s: &str) -> Self {
        Arg::Str(s.to_string())
    }
}

impl From<String> for Arg {
    fn from(s: String) -> Self {
        Arg::Str(s)
    }
}

impl From<&String> for Arg {
    fn from(s: &String) -> Self {
        Arg::Str(s.clone())
    }
}

impl From<i64> for Arg {
    fn from(n: i64) -> Self {
        Arg::Num(n as f64)
    }
}

impl From<i32> for Arg {
    fn from(n: i32) -> Self {
        Arg::Num(n as f64)
    }
}

impl From<u32> for Arg {
    fn from(n: u32) -> Self {
        Arg::Num(n as f64)
    }
}

impl From<usize> for Arg {
    fn from(n: usize) -> Self {
        Arg::Num(n as f64)
    }
}

impl From<u64> for Arg {
    fn from(n: u64) -> Self {
        Arg::Num(n as f64)
    }
}

impl From<f64> for Arg {
    fn from(n: f64) -> Self {
        Arg::Num(n)
    }
}

/// A locale the Hub ships.
#[derive(Clone, Copy, Debug)]
pub struct LocaleInfo {
    /// `en`, `ja`, `zh-Hans`, ...
    pub code: &'static str,
    /// Name in its own language, for a language picker.
    pub native_name: &'static str,
}

struct Locale {
    info: LocaleInfo,
    messages: HashMap<String, String>,
}

// register order of the old frontend, `en` first
const SOURCES: [(LocaleInfo, &str); 10] = [
    (
        LocaleInfo {
            code: "en",
            native_name: "English",
        },
        include_str!("../../../locales/en.json"),
    ),
    (
        LocaleInfo {
            code: "ja",
            native_name: "日本語",
        },
        include_str!("../../../locales/ja.json"),
    ),
    (
        LocaleInfo {
            code: "zh-Hans",
            native_name: "简体中文",
        },
        include_str!("../../../locales/zh-Hans.json"),
    ),
    (
        LocaleInfo {
            code: "zh-Hant",
            native_name: "繁體中文",
        },
        include_str!("../../../locales/zh-Hant.json"),
    ),
    (
        LocaleInfo {
            code: "fr",
            native_name: "Français",
        },
        include_str!("../../../locales/fr.json"),
    ),
    (
        LocaleInfo {
            code: "es",
            native_name: "Español",
        },
        include_str!("../../../locales/es.json"),
    ),
    (
        LocaleInfo {
            code: "de",
            native_name: "Deutsch",
        },
        include_str!("../../../locales/de.json"),
    ),
    (
        LocaleInfo {
            code: "nl",
            native_name: "Nederlands",
        },
        include_str!("../../../locales/nl.json"),
    ),
    (
        LocaleInfo {
            code: "ko",
            native_name: "한국어",
        },
        include_str!("../../../locales/ko.json"),
    ),
    (
        LocaleInfo {
            code: "ru",
            native_name: "Русский",
        },
        include_str!("../../../locales/ru.json"),
    ),
];

static LOADED: OnceLock<Vec<Locale>> = OnceLock::new();
static INFOS: OnceLock<Vec<LocaleInfo>> = OnceLock::new();
static CURRENT: AtomicUsize = AtomicUsize::new(0);

fn flatten(value: &serde_json::Value, prefix: &str, out: &mut HashMap<String, String>) {
    match value {
        serde_json::Value::String(s) => {
            out.insert(prefix.to_string(), s.clone());
        }
        serde_json::Value::Object(map) => {
            for (k, v) in map {
                let key = if prefix.is_empty() {
                    k.clone()
                } else {
                    format!("{prefix}.{k}")
                };
                flatten(v, &key, out);
            }
        }
        _ => {}
    }
}

fn loaded() -> &'static [Locale] {
    LOADED.get_or_init(|| {
        SOURCES
            .iter()
            .map(|(info, text)| {
                let value: serde_json::Value =
                    serde_json::from_str(text).unwrap_or_else(|e| panic!("locale {}: {e}", info.code));
                let mut messages = HashMap::new();
                flatten(&value, "", &mut messages);
                Locale { info: *info, messages }
            })
            .collect()
    })
}

fn index_of(code: &str) -> Option<usize> {
    SOURCES.iter().position(|(info, _)| info.code == code)
}

/// Every shipped locale, `en` first.
pub fn locales() -> &'static [LocaleInfo] {
    INFOS.get_or_init(|| SOURCES.iter().map(|(info, _)| *info).collect())
}

/// The locale for a language tag such as `zh-TW` or `fr_CA`, `en` when none matches.
pub fn resolve_locale(tag: &str) -> &'static str {
    let tag = tag.split(['.', '@']).next().unwrap_or("").replace('_', "-");
    let mut parts = tag.split('-');
    let lang = parts.next().unwrap_or("").to_ascii_lowercase();
    let second = parts.next().unwrap_or("");
    let is = |s: &str, options: &[&str]| options.iter().any(|o| s.eq_ignore_ascii_case(o));

    match lang.as_str() {
        "zh" => {
            if second.is_empty() || is(second, &["Hans", "CN", "SG", "MY"]) {
                "zh-Hans"
            } else if is(second, &["Hant", "TW", "HK", "MO"]) {
                "zh-Hant"
            } else {
                "en"
            }
        }
        "ja" => "ja",
        "fr" => "fr",
        "es" => "es",
        "de" => "de",
        "nl" => "nl",
        "ko" => "ko",
        "ru" => "ru",
        _ => "en",
    }
}

/// The locale for the system language, `en` when none matches.
pub fn system_locale() -> &'static str {
    resolve_locale(&sys_locale::get_locale().unwrap_or_default())
}

/// The system language tag as the OS gives it (`zh-CN`); `en-US` when unknown.
pub fn system_language_tag() -> String {
    sys_locale::get_locale().unwrap_or_else(|| "en-US".to_string())
}

/// Switches the current locale; false for an unknown code.
pub fn set_locale(code: &str) -> bool {
    match index_of(code) {
        Some(i) => {
            CURRENT.store(i, Ordering::Relaxed);
            true
        }
        None => false,
    }
}

/// The current locale code.
pub fn locale() -> &'static str {
    SOURCES[CURRENT.load(Ordering::Relaxed)].0.code
}

fn lookup(key: &str) -> Option<(&'static str, &'static str)> {
    let all = loaded();
    let cur = &all[CURRENT.load(Ordering::Relaxed)];
    if let Some(m) = cur.messages.get(key) {
        return Some((cur.info.code, m));
    }
    let en = &all[0];
    en.messages.get(key).map(|m| (en.info.code, m.as_str()))
}

/// True when `key` has a message in the current locale or in `en`.
pub fn has_key(key: &str) -> bool {
    lookup(key).is_some()
}

fn format(key: &str, args: &[(&str, Arg)]) -> String {
    let Some((code, text)) = lookup(key) else {
        return key.to_string();
    };
    // nothing to unescape or fill
    if !text.contains(['{', '}', '\'']) {
        return text.to_string();
    }
    match message::parse(text) {
        Ok(nodes) => message::render(&nodes, code, args),
        Err(_) => text.to_string(),
    }
}

/// The message for `key` (dotted, as in the JSON), falling back to `en`, then to the key.
pub fn t(key: &str) -> String {
    format(key, &[])
}

/// The message for `key` with `{name}` and ICU `plural` placeholders filled.
pub fn t_args(key: &str, args: &[(&str, Arg)]) -> String {
    format(key, args)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::{BTreeMap, BTreeSet};
    use std::sync::Mutex;

    // tests that switch the global locale run one at a time
    static LOCK: Mutex<()> = Mutex::new(());

    fn guard() -> std::sync::MutexGuard<'static, ()> {
        LOCK.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn messages(code: &str) -> &'static HashMap<String, String> {
        &loaded()[index_of(code).unwrap()].messages
    }

    #[test]
    fn ships_ten_locales_en_first() {
        let codes: Vec<_> = locales().iter().map(|l| l.code).collect();
        assert_eq!(
            codes,
            ["en", "ja", "zh-Hans", "zh-Hant", "fr", "es", "de", "nl", "ko", "ru"]
        );
    }

    #[test]
    fn locale_files_match_shipped_list() {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../locales");
        let mut files: Vec<String> = std::fs::read_dir(dir)
            .unwrap()
            .filter_map(|e| e.ok())
            .filter_map(|e| e.file_name().into_string().ok())
            .filter_map(|n| n.strip_suffix(".json").map(str::to_string))
            .collect();
        files.sort();
        let mut want: Vec<String> = locales().iter().map(|l| l.code.to_string()).collect();
        want.sort();
        assert_eq!(files, want);
    }

    #[test]
    fn same_keys_in_every_locale() {
        let en: BTreeSet<_> = messages("en").keys().cloned().collect();
        assert!(!en.is_empty());
        for l in locales() {
            let keys: BTreeSet<_> = messages(l.code).keys().cloned().collect();
            let missing: Vec<_> = en.difference(&keys).collect();
            let extra: Vec<_> = keys.difference(&en).collect();
            assert!(
                missing.is_empty() && extra.is_empty(),
                "{}: missing {missing:?}, extra {extra:?}",
                l.code
            );
        }
    }

    #[test]
    fn same_arguments_in_every_locale() {
        let names = |text: &str| {
            let mut set = BTreeSet::new();
            message::arg_names(&message::parse(text).unwrap(), &mut set);
            set
        };
        let en: BTreeMap<_, _> = messages("en").iter().map(|(k, v)| (k.clone(), names(v))).collect();
        for l in locales() {
            for (key, text) in messages(l.code) {
                assert_eq!(names(text), en[key], "{} {key}", l.code);
            }
        }
    }

    // every message formats without a leftover placeholder
    #[test]
    fn every_message_formats_cleanly() {
        for l in locales() {
            let mut broken = Vec::new();
            for (key, text) in messages(l.code) {
                let nodes = match message::parse(text) {
                    Ok(n) => n,
                    Err(e) => {
                        broken.push(format!("{key}: {e}"));
                        continue;
                    }
                };
                let mut samples = Vec::new();
                message::sample_args(&nodes, &mut samples);
                let args: Vec<(&str, Arg)> = samples.iter().map(|(n, v)| (n.as_str(), v.clone())).collect();
                let out = message::render(&nodes, l.code, &args);
                if out.contains(['{', '}']) {
                    broken.push(format!("{key}: {out}"));
                }
            }
            assert!(broken.is_empty(), "{}: {broken:#?}", l.code);
        }
    }

    #[test]
    fn plural_branches_fit_the_language() {
        // categories a locale's messages use must exist for its rules
        let allowed = |code: &str| -> &'static [&'static str] {
            match code {
                "ru" => &["one", "few", "many", "other"],
                "ja" | "ko" | "zh-Hans" | "zh-Hant" => &["one", "other"],
                _ => &["one", "other"],
            }
        };
        for l in locales() {
            for (key, text) in messages(l.code) {
                let mut rest = text.as_str();
                while let Some(i) = rest.find("plural,") {
                    rest = &rest[i + 7..];
                    for sel in ["few {", "many {", "zero {", "two {"] {
                        let word = sel.trim_end_matches(" {");
                        if rest.contains(sel) {
                            assert!(allowed(l.code).contains(&word), "{} {key} uses {word}", l.code);
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn html_message_is_kept_as_text() {
        let with_br: Vec<_> = messages("en")
            .iter()
            .filter(|(_, v)| v.contains('<'))
            .map(|(k, _)| k.as_str())
            .collect();
        assert_eq!(with_br, ["hub.warn.outdated_toast"]);
        let _g = guard();
        set_locale("en");
        assert!(t("hub.warn.outdated_toast").contains("<br>"));
    }

    #[test]
    fn system_locale_mapping() {
        let cases = [
            ("zh", "zh-Hans"),
            ("zh-CN", "zh-Hans"),
            ("zh-SG", "zh-Hans"),
            ("zh-MY", "zh-Hans"),
            ("zh-Hans", "zh-Hans"),
            ("zh-Hans-CN", "zh-Hans"),
            ("zh-TW", "zh-Hant"),
            ("zh-HK", "zh-Hant"),
            ("zh-MO", "zh-Hant"),
            ("zh-Hant", "zh-Hant"),
            ("zh-Hant-TW", "zh-Hant"),
            ("zh-Hant-CN", "zh-Hant"),
            ("zh-XX", "en"),
            ("ja-JP", "ja"),
            ("fr", "fr"),
            ("fr-CA", "fr"),
            ("fr_FR.UTF-8", "fr"),
            ("es-MX", "es"),
            ("de-AT", "de"),
            ("nl-BE", "nl"),
            ("ko-KR", "ko"),
            ("ru-RU", "ru"),
            ("EN-us", "en"),
            ("pt-BR", "en"),
            ("", "en"),
        ];
        for (tag, want) in cases {
            assert_eq!(resolve_locale(tag), want, "{tag}");
        }
        assert!(index_of(system_locale()).is_some());
    }

    #[test]
    fn switching_and_fallback() {
        let _g = guard();
        assert!(!set_locale("xx"));
        assert!(set_locale("fr"));
        assert_eq!(locale(), "fr");
        let key = "songs.folder.imported";
        let fr = t_args(key, &[("count", 2_i64.into())]);
        assert_ne!(fr, key);
        assert!(set_locale("en"));
        assert_eq!(locale(), "en");
        assert_eq!(t("no.such.key"), "no.such.key");
        assert_eq!(t_args("no.such.key", &[("a", 1_i64.into())]), "no.such.key");
        assert!(!has_key("no.such.key"));
        assert!(has_key("hub.warn.outdated_toast"));
    }

    #[test]
    fn formats_real_messages() {
        let _g = guard();
        set_locale("en");
        let c = |n: i64| t_args("songs.folder.imported", &[("count", n.into())]);
        assert_eq!(c(1), "Added 1 song");
        assert_eq!(c(3), "Added 3 songs");
        set_locale("ru");
        let c = |n: i64| t_args("songs.folder.imported", &[("count", n.into())]);
        assert_eq!(c(1), "Добавлена 1 песня");
        assert_eq!(c(3), "Добавлено 3 песни");
        assert_eq!(c(5), "Добавлено 5 песен");
        set_locale("en");
    }
}
