//! Translations for views.

use gpui_kit::{App, FontFallbacks, SharedString, Styled};

pub use hub_i18n::Arg;

/// The message for `key` in the current locale.
pub fn t(key: &str) -> SharedString {
    hub_i18n::t(key).into()
}

/// The message for `key` with its placeholders filled.
pub fn t_args(key: &str, args: &[(&str, Arg)]) -> SharedString {
    hub_i18n::t_args(key, args).into()
}

/// Switches the locale and redraws every window; false for an unknown code.
pub fn set_locale(code: &str, cx: &mut App) -> bool {
    if !hub_i18n::set_locale(code) {
        return false;
    }
    gpui_kit::component::set_locale(component_locale(code));
    cx.refresh_windows();
    true
}

// cjk families per locale; the theme fonts are latin only
#[cfg(target_os = "windows")]
fn cjk_families(code: &str) -> &'static [&'static str] {
    match code {
        "ja" => &["Yu Gothic UI", "Meiryo UI", "Meiryo"],
        "ko" => &["Malgun Gothic"],
        "zh-Hans" => &["Microsoft YaHei UI", "Microsoft YaHei"],
        "zh-Hant" => &["Microsoft JhengHei UI", "Microsoft JhengHei"],
        _ => &[],
    }
}

#[cfg(target_os = "macos")]
fn cjk_families(code: &str) -> &'static [&'static str] {
    match code {
        "ja" => &["Hiragino Sans"],
        "ko" => &["Apple SD Gothic Neo"],
        "zh-Hans" => &["PingFang SC"],
        "zh-Hant" => &["PingFang TC"],
        _ => &[],
    }
}

#[cfg(not(any(target_os = "windows", target_os = "macos")))]
fn cjk_families(code: &str) -> &'static [&'static str] {
    match code {
        "ja" => &["Noto Sans CJK JP", "Noto Sans JP"],
        "ko" => &["Noto Sans CJK KR", "Noto Sans KR"],
        "zh-Hans" => &["Noto Sans CJK SC", "Noto Sans SC"],
        "zh-Hant" => &["Noto Sans CJK TC", "Noto Sans TC"],
        _ => &[],
    }
}

/// Fallback fonts for the current locale's glyph forms; None outside CJK.
pub fn font_fallbacks() -> Option<FontFallbacks> {
    let families = cjk_families(hub_i18n::locale());
    (!families.is_empty()).then(|| FontFallbacks::from_fonts(families.iter().map(|f| f.to_string()).collect()))
}

/// Locale fallback fonts on an element and its children.
pub trait LocaleFonts: Styled + Sized {
    fn locale_fonts(mut self) -> Self {
        if let Some(fallbacks) = font_fallbacks() {
            self.text_style().font_fallbacks = Some(fallbacks);
        }
        self
    }
}

impl<T: Styled> LocaleFonts for T {}

/// The locale code of the component library's own strings.
fn component_locale(code: &str) -> &str {
    match code {
        "zh-Hans" => "zh-CN",
        "zh-Hant" => "zh-TW",
        other => other,
    }
}

/// Message text without its markup: `<br>` becomes a line break, other tags go.
pub fn plain_text(html: &str) -> String {
    let mut out = String::with_capacity(html.len());
    let mut rest = html;
    while let Some(start) = rest.find('<') {
        out.push_str(&rest[..start]);
        let Some(len) = rest[start..].find('>') else {
            out.push_str(&rest[start..]);
            rest = "";
            break;
        };
        let tag = rest[start + 1..start + len].trim().to_ascii_lowercase();
        if tag == "br" || tag == "br/" || tag.starts_with("br ") {
            out.push('\n');
        }
        rest = &rest[start + len + 1..];
    }
    out.push_str(rest);
    out.replace("&amp;", "&")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&nbsp;", "\u{a0}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn markup_becomes_plain_text() {
        assert_eq!(plain_text("a<br>b<br />c"), "a\nb\nc");
        assert_eq!(plain_text("<b>bold</b> &amp; more"), "bold & more");
        assert_eq!(plain_text("1 < 2"), "1 < 2");
        assert_eq!(plain_text("x <unclosed"), "x <unclosed");
    }

    use std::{collections::BTreeSet, path::Path};

    /// Dotted keys of locales/en.json.
    fn english_keys() -> BTreeSet<String> {
        fn walk(value: &serde_json::Value, prefix: &str, out: &mut BTreeSet<String>) {
            match value {
                serde_json::Value::Object(map) => {
                    for (key, value) in map {
                        let path = if prefix.is_empty() {
                            key.clone()
                        } else {
                            format!("{prefix}.{key}")
                        };
                        walk(value, &path, out);
                    }
                }
                _ => {
                    out.insert(prefix.to_string());
                }
            }
        }
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../locales/en.json");
        let json: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
        let mut keys = BTreeSet::new();
        walk(&json, "", &mut keys);
        keys
    }

    /// String literals shaped like a key (`a.b`, lowercase) in the .rs files under `dir`.
    fn key_literals(dir: &Path, out: &mut BTreeSet<String>) {
        for entry in std::fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                key_literals(&path, out);
                continue;
            }
            if path.extension().is_none_or(|ext| ext != "rs") {
                continue;
            }
            let text = std::fs::read_to_string(&path).unwrap();
            for literal in text.split('"').skip(1).step_by(2) {
                let shaped = literal.contains('.')
                    && literal.starts_with(|c: char| c.is_ascii_lowercase())
                    && literal.split('.').all(|part| {
                        !part.is_empty()
                            && part
                                .chars()
                                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
                    });
                if shaped {
                    out.insert(literal.to_string());
                }
            }
        }
    }

    // file names and versions
    const NOT_KEYS: [&str; 14] = [
        "bak", "db3", "def", "html", "jpg", "json", "lock", "ogg", "png", "sock", "tja", "wav", "webp", "zip",
    ];

    fn may_be_key(literal: &str) -> bool {
        let last = literal.rsplit('.').next().unwrap_or_default();
        !NOT_KEYS.contains(&last) && !literal.starts_with('v')
    }

    #[test]
    fn every_key_in_the_code_exists() {
        let keys = english_keys();
        let crates = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
        let mut used = BTreeSet::new();
        key_literals(&crates.join("hub-app").join("src"), &mut used);
        let app: Vec<_> = used
            .iter()
            .filter(|lit| may_be_key(lit) && !keys.contains(*lit))
            .collect();
        assert!(app.is_empty(), "not in en.json: {app:?}");

        // keys handed out by hub-core and hub-model: literals under a namespace of en.json
        let namespaces: BTreeSet<&str> = keys.iter().filter_map(|k| k.split('.').next()).collect();
        let mut lower = BTreeSet::new();
        key_literals(&crates.join("hub-core").join("src"), &mut lower);
        key_literals(&crates.join("hub-model").join("src"), &mut lower);
        let missing: Vec<_> = lower
            .iter()
            .filter(|lit| lit.split('.').next().is_some_and(|ns| namespaces.contains(ns)))
            .filter(|lit| may_be_key(lit) && !keys.contains(*lit))
            .collect();
        assert!(missing.is_empty(), "not in en.json: {missing:?}");

        // keys built with format!
        for key in ["asset", "version", "resolution", "author", "size", "status"] {
            assert!(keys.contains(&format!("assets.col.{key}")), "{key}");
        }
        for asset_type in hub_model::assets::AssetType::ALL {
            let key = format!("assets.type.{}", asset_type.catalog_key().to_lowercase());
            assert!(keys.contains(&key), "{key}");
        }
        for locale in hub_i18n::locales() {
            let key = format!("lang.{}", locale.code.replace('-', "_"));
            assert!(keys.contains(&key), "{key}");
        }
    }

    #[test]
    fn cjk_locales_get_their_own_fonts() {
        for code in ["ja", "ko", "zh-Hans", "zh-Hant"] {
            assert!(!cjk_families(code).is_empty(), "{code}");
        }
        assert_ne!(cjk_families("zh-Hans"), cjk_families("zh-Hant"));
        assert!(cjk_families("en").is_empty());
        assert!(cjk_families("fr").is_empty());
    }

    #[test]
    fn chinese_locales_map_to_component_codes() {
        assert_eq!(component_locale("zh-Hans"), "zh-CN");
        assert_eq!(component_locale("zh-Hant"), "zh-TW");
        assert_eq!(component_locale("fr"), "fr");
    }
}
