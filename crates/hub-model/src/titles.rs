//! Localized song titles from the soundtrack catalog.

use crate::types::SoundtrackEntry;

/// Catalog language code of a Hub locale: the primary subtag, uppercased, so both Chinese
/// variants share the catalog's "ZH".
pub fn catalog_language(locale: Option<&str>) -> String {
    locale.unwrap_or("").split('-').next().unwrap_or("").to_uppercase()
}

fn translated<'a>(map: &'a std::collections::BTreeMap<String, String>, locale: Option<&str>) -> Option<&'a str> {
    map.get(&catalog_language(locale))
        .map(String::as_str)
        .filter(|s| !s.is_empty())
}

/// Title in the user's language, falling back to the catalog's default title.
pub fn localized_title(entry: &SoundtrackEntry, locale: Option<&str>) -> String {
    translated(&entry.chart_titles, locale)
        .unwrap_or(&entry.chart_title)
        .to_string()
}

/// Subtitle in the user's language, falling back to the default subtitle, else empty.
pub fn localized_subtitle(entry: &SoundtrackEntry, locale: Option<&str>) -> String {
    translated(&entry.chart_subtitles, locale)
        .or(entry.chart_subtitle.as_deref().filter(|s| !s.is_empty()))
        .unwrap_or("")
        .to_string()
}

/// Every spelling of a song's name, lowercased, for searching in any language.
pub fn title_search_terms(entry: &SoundtrackEntry) -> Vec<String> {
    std::iter::once(entry.chart_title.as_str())
        .chain(entry.chart_subtitle.as_deref())
        .chain(entry.chart_titles.values().map(String::as_str))
        .chain(entry.chart_subtitles.values().map(String::as_str))
        .filter(|t| !t.is_empty())
        .map(str::to_lowercase)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn entry() -> SoundtrackEntry {
        serde_json::from_value(json!({
            "uniqueId": "id", "tjaFolderPath": "A", "tjaFilesPath": [], "tjaGenreFolder": "A", "tjaMD5": "",
            "chartSize": 1, "chartTitle": "Romaji", "chartSubtitle": "Sub",
            "chartTitles": { "JA": "日本語", "ZH": "" }, "chartSubtitles": { "JA": "サブ" },
            "chartDifficulties": {}, "chartMakers": {}, "chartAudioFilePath": ""
        }))
        .unwrap()
    }

    #[test]
    fn maps_a_locale_to_the_catalog_language() {
        assert_eq!(catalog_language(Some("zh-Hans")), "ZH");
        assert_eq!(catalog_language(Some("zh-Hant")), "ZH");
        assert_eq!(catalog_language(Some("ja")), "JA");
        assert_eq!(catalog_language(None), "");
    }

    #[test]
    fn falls_back_to_the_default_title() {
        let e = entry();
        assert_eq!(localized_title(&e, Some("ja")), "日本語");
        assert_eq!(localized_title(&e, Some("fr")), "Romaji");
        // an empty translation counts as missing
        assert_eq!(localized_title(&e, Some("zh-Hans")), "Romaji");
        assert_eq!(localized_title(&e, None), "Romaji");
    }

    #[test]
    fn falls_back_to_the_default_subtitle() {
        let e = entry();
        assert_eq!(localized_subtitle(&e, Some("ja")), "サブ");
        assert_eq!(localized_subtitle(&e, Some("de")), "Sub");
        let mut bare = entry();
        bare.chart_subtitle = None;
        assert_eq!(localized_subtitle(&bare, Some("de")), "");
    }

    #[test]
    fn searches_every_spelling_lowercased() {
        let terms = title_search_terms(&entry());
        for expected in ["romaji", "sub", "日本語", "サブ"] {
            assert!(terms.iter().any(|t| t == expected), "{expected}");
        }
        // empty translations are skipped
        assert!(!terms.iter().any(|t| t.is_empty()));
    }
}
