//! Fonts the themes name, embedded and registered with the text system.

use std::borrow::Cow;

use gpui_kit::{App, SharedString};

// family and file; variable fonts (wght axis), OFL, licences beside them
const EMBEDDED: [(&str, &[u8]); 4] = [
    (
        "Quicksand",
        include_bytes!("../assets/fonts/quicksand/Quicksand-VariableFont_wght.ttf"),
    ),
    (
        "Space Grotesk",
        include_bytes!("../assets/fonts/space-grotesk/SpaceGrotesk-VariableFont_wght.ttf"),
    ),
    (
        "Abril Fatface",
        include_bytes!("../assets/fonts/abril-fatface/AbrilFatface-Regular.ttf"),
    ),
    (
        "Playfair Display",
        include_bytes!("../assets/fonts/playfair-display/PlayfairDisplay-VariableFont_wght.ttf"),
    ),
];

/// GPUI's name for the platform UI font.
pub const SYSTEM_UI: &str = ".SystemUIFont";

// real family names: the text system knows no generic ones ("serif", "monospace")
#[cfg(target_os = "windows")]
const PLATFORM: (&str, &str) = ("Times New Roman", "Consolas");
#[cfg(target_os = "macos")]
const PLATFORM: (&str, &str) = ("Times New Roman", "Menlo");
#[cfg(not(any(target_os = "windows", target_os = "macos")))]
const PLATFORM: (&str, &str) = ("DejaVu Serif", "DejaVu Sans Mono");

/// Fixed-width family for paths, hashes and logs.
pub fn mono() -> SharedString {
    SharedString::new_static(PLATFORM.1)
}

/// Registers the embedded fonts; call once at startup.
pub fn register(cx: &App) {
    let fonts = EMBEDDED.iter().map(|(_, bytes)| Cow::Borrowed(*bytes)).collect();
    if let Err(error) = cx.text_system().add_fonts(fonts) {
        log::error!("could not register the embedded fonts: {error:#}");
    }
}

/// The family to draw a theme's font with; names not embedded (Inter) give the system one.
pub fn resolve_family(name: &str) -> SharedString {
    let family = match EMBEDDED.iter().find(|(family, _)| *family == name) {
        Some((family, _)) => family,
        None if name == "serif" => PLATFORM.0,
        None => SYSTEM_UI,
    };
    SharedString::new_static(family)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn theme_fonts_resolve() {
        assert_eq!(resolve_family("Quicksand"), "Quicksand");
        assert_eq!(resolve_family("Space Grotesk"), "Space Grotesk");
        assert_eq!(resolve_family("system-ui"), SYSTEM_UI);
        assert_eq!(resolve_family("Inter"), SYSTEM_UI);
        assert_eq!(resolve_family("serif"), PLATFORM.0);
    }

    #[test]
    fn embedded_fonts_are_truetype() {
        for (family, bytes) in EMBEDDED {
            assert_eq!(&bytes[..4], &[0, 1, 0, 0], "{family}");
        }
    }
}
