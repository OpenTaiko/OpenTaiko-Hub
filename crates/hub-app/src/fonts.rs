//! Fonts the themes name, embedded and registered with the text system.

use std::borrow::Cow;

use gpui_kit::{App, SharedString};

// variable fonts (wght axis), OFL; licences beside them
const FONTS: [&[u8]; 4] = [
    include_bytes!("../assets/fonts/quicksand/Quicksand-VariableFont_wght.ttf"),
    include_bytes!("../assets/fonts/space-grotesk/SpaceGrotesk-VariableFont_wght.ttf"),
    include_bytes!("../assets/fonts/abril-fatface/AbrilFatface-Regular.ttf"),
    include_bytes!("../assets/fonts/playfair-display/PlayfairDisplay-VariableFont_wght.ttf"),
];

/// Family names of the embedded fonts.
pub const EMBEDDED_FAMILIES: [&str; 4] = ["Quicksand", "Space Grotesk", "Abril Fatface", "Playfair Display"];

/// GPUI's name for the platform UI font.
pub const SYSTEM_UI: &str = ".SystemUIFont";

#[cfg(any(target_os = "linux", target_os = "freebsd"))]
const SYSTEM_SERIF: &str = "DejaVu Serif";
#[cfg(not(any(target_os = "linux", target_os = "freebsd")))]
const SYSTEM_SERIF: &str = "Times New Roman";

/// Registers the embedded fonts; call once at startup.
pub fn register(cx: &App) {
    let fonts = FONTS.iter().map(|bytes| Cow::Borrowed(*bytes)).collect();
    if let Err(error) = cx.text_system().add_fonts(fonts) {
        log::error!("could not register the embedded fonts: {error:#}");
    }
}

/// The family to draw a theme's font with, from a name or a CSS font stack.
// unknown names (Inter) fall through to the system UI font
pub fn resolve_family(stack: &str) -> SharedString {
    for entry in stack.split(',') {
        let name = entry.trim().trim_matches(|c| c == '\'' || c == '"').trim();
        if let Some(family) = EMBEDDED_FAMILIES
            .iter()
            .find(|family| family.eq_ignore_ascii_case(name))
        {
            return SharedString::new_static(family);
        }
        match name.to_ascii_lowercase().as_str() {
            "serif" | "ui-serif" => return SharedString::new_static(SYSTEM_SERIF),
            "system-ui" | "ui-sans-serif" | "sans-serif" | "-apple-system" | "blinkmacsystemfont" => {
                return SharedString::new_static(SYSTEM_UI);
            }
            _ => {}
        }
    }
    SharedString::new_static(SYSTEM_UI)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stacks_resolve_to_embedded_or_system_fonts() {
        assert_eq!(resolve_family("Quicksand"), "Quicksand");
        assert_eq!(resolve_family("'Space Grotesk', sans-serif"), "Space Grotesk");
        assert_eq!(resolve_family("system-ui"), SYSTEM_UI);
        assert_eq!(resolve_family("Inter, ui-sans-serif, system-ui"), SYSTEM_UI);
        assert_eq!(resolve_family("Inter"), SYSTEM_UI);
        assert_eq!(resolve_family("serif"), SYSTEM_SERIF);
        assert_eq!(resolve_family("'Abril Fatface', cursive"), "Abril Fatface");
        assert_eq!(resolve_family(""), SYSTEM_UI);
    }

    #[test]
    fn embedded_fonts_are_truetype() {
        for bytes in FONTS {
            assert_eq!(&bytes[..4], &[0, 1, 0, 0]);
        }
    }
}
