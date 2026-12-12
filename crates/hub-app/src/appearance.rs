//! Saved theme, mode and language (old `appearance.ts`, `settings.ts`).

use gpui_kit::App;
use hub_core::HubSettings;
use hub_model::themes::DEFAULT_THEME;

use crate::{i18n, theme};

/// Dark unless `light` is saved.
pub const DEFAULT_DARK: bool = true;

/// A saved theme id under its current name; none saved gives the default.
// two presets were renamed since Hub 0.2
pub fn normalize_theme_name(name: Option<&str>) -> &str {
    match name {
        Some("skeleton") => "legacy",
        Some("gold-nouveau") => "nouveau",
        Some(name) => name,
        None => DEFAULT_THEME,
    }
}

/// True for the dark mode.
pub fn is_dark(mode: Option<&str>) -> bool {
    match mode {
        Some("light") => false,
        Some(_) => true,
        None => DEFAULT_DARK,
    }
}

/// The saved locale when it is known, else the system's.
pub fn startup_locale(saved: Option<&str>) -> &str {
    match saved {
        Some(code) if hub_i18n::locales().iter().any(|l| l.code == code) => code,
        _ => hub_i18n::system_locale(),
    }
}

/// Applies saved preferences: theme, mode, then locale.
pub fn apply_saved(settings: &HubSettings, cx: &mut App) {
    let theme = normalize_theme_name(settings.theme.as_deref());
    theme::apply(theme::theme_def(theme), is_dark(settings.mode.as_deref()), cx);
    let locale = startup_locale(settings.locale.as_deref()).to_string();
    i18n::set_locale(&locale, cx);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn old_names_and_defaults() {
        assert_eq!(normalize_theme_name(Some("skeleton")), "legacy");
        assert_eq!(normalize_theme_name(Some("gold-nouveau")), "nouveau");
        assert_eq!(normalize_theme_name(Some("sakura")), "sakura");
        assert_eq!(normalize_theme_name(None), DEFAULT_THEME);
        assert!(is_dark(None));
        assert!(is_dark(Some("dark")));
        assert!(!is_dark(Some("light")));
        assert_eq!(startup_locale(Some("ja")), "ja");
        assert_eq!(startup_locale(Some("xx")), hub_i18n::system_locale());
    }
}
