//! Hub themes mapped onto the component theme, plus the colours pages read.

use std::{cell::OnceCell, sync::Arc};

use gpui_kit::{
    Anchor, App, Global, Hsla, Pixels, RenderImage, SharedString,
    component::{Theme, ThemeColor, ThemeMode},
    px,
};
use hub_model::themes::{Background, DEFAULT_THEME, DarkColors, Shades, ThemeDef, shade};

use crate::{background, fonts};

/// Warning icon and text on fetch errors.
pub const RED_500: u32 = 0xFB2C36;

/// 0xRRGGBB as a colour.
pub fn rgb(color: u32) -> Hsla {
    gpui_kit::rgb(color).into()
}

/// 0xRRGGBBAA as a colour.
pub fn rgba(color: u32) -> Hsla {
    gpui_kit::rgba(color).into()
}

/// Black or white, whichever reads better on `color` (0xRRGGBB).
pub fn contrast(color: u32) -> u32 {
    if luminance(rgb(color)) > 0.179 {
        0x000000
    } else {
        0xFFFFFF
    }
}

/// WCAG relative luminance, 0 to 1.
pub(crate) fn luminance(color: Hsla) -> f32 {
    let color = gpui_kit::Rgba::from(color);
    let linear = |c: f32| {
        if c <= 0.04045 {
            c / 12.92
        } else {
            ((c + 0.055) / 1.055).powf(2.4)
        }
    };
    0.2126 * linear(color.r) + 0.7152 * linear(color.g) + 0.0722 * linear(color.b)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Palette {
    Primary,
    Secondary,
    Tertiary,
    Success,
    Warning,
    Error,
    Surface,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ButtonKind {
    Blue,
    Green,
    Gray,
    Red,
}

/// Resolved colours of one button kind in the current mode.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ButtonStyle {
    pub bg: Hsla,
    pub hover: Hsla,
    pub text: Hsla,
}

/// The current Hub theme and mode; a global.
#[derive(Clone, Debug)]
pub struct HubTheme {
    def: ThemeDef,
    dark: bool,
    /// in dark mode, when the theme has some
    dark_colors: Option<DarkColors>,
    font_base: SharedString,
    font_heading: SharedString,
    /// made when first drawn
    backdrop: OnceCell<Arc<RenderImage>>,
}

impl Global for HubTheme {}

impl HubTheme {
    pub fn new(def: ThemeDef, dark: bool) -> Self {
        Self {
            font_base: fonts::resolve_family(def.font_base),
            font_heading: fonts::resolve_family(def.font_heading),
            dark_colors: def.dark_colors().filter(|_| dark),
            def,
            dark,
            backdrop: OnceCell::new(),
        }
    }

    /// The current theme; set by [`apply`] at startup.
    pub fn global(cx: &App) -> &HubTheme {
        cx.global::<HubTheme>()
    }

    pub fn def(&self) -> &ThemeDef {
        &self.def
    }

    pub fn id(&self) -> &'static str {
        self.def.id
    }

    pub fn is_dark(&self) -> bool {
        self.dark
    }

    fn scale(&self, palette: Palette) -> &Shades {
        match palette {
            Palette::Primary => self.dark_colors.as_ref().map_or(&self.def.primary, |c| &c.primary),
            Palette::Secondary => &self.def.secondary,
            Palette::Tertiary => &self.def.tertiary,
            Palette::Success => &self.def.success,
            Palette::Warning => &self.def.warning,
            Palette::Error => &self.def.error,
            Palette::Surface => &self.def.surface,
        }
    }

    /// Shade 50..950 of a palette.
    pub fn shade(&self, palette: Palette, n: u16) -> Hsla {
        rgb(self.scale(palette)[shade(n)])
    }

    /// Shade `light` in light mode, `dark` in dark mode.
    pub fn pair(&self, palette: Palette, light: u16, dark: u16) -> Hsla {
        self.shade(palette, if self.dark { dark } else { light })
    }

    /// Black or white on a shade.
    pub fn contrast_on(&self, palette: Palette, n: u16) -> Hsla {
        rgb(contrast(self.scale(palette)[shade(n)]))
    }

    /// Body text.
    pub fn text(&self) -> Hsla {
        rgb(if self.dark {
            self.def.text_dark
        } else {
            self.def.text_light
        })
    }

    /// Secondary text.
    pub fn text_muted(&self) -> Hsla {
        self.text().opacity(0.7)
    }

    /// Cards, the rail and tab strips: surface 100 / 800.
    pub fn card_bg(&self) -> Hsla {
        self.pair(Palette::Surface, 100, 800)
    }

    /// The faint inset ring around cards.
    pub fn card_ring(&self) -> Hsla {
        if self.dark { rgba(0xFAFAFA0D) } else { rgba(0x1717170D) }
    }

    /// Inputs, selects and table headers: surface 200 / 700.
    pub fn input_bg(&self) -> Hsla {
        self.pair(Palette::Surface, 200, 700)
    }

    /// Input and select borders: surface 400 / 500.
    pub fn input_border(&self) -> Hsla {
        self.pair(Palette::Surface, 400, 500)
    }

    /// Dividers and loading placeholders: surface 300 / 600.
    pub fn divider(&self) -> Hsla {
        self.pair(Palette::Surface, 300, 600)
    }

    /// Table row borders and hover: surface 500 at 20%.
    pub fn row_line(&self) -> Hsla {
        self.shade(Palette::Surface, 500).opacity(0.2)
    }

    /// Zebra rows: surface 500 at 5%.
    pub fn row_stripe(&self) -> Hsla {
        self.shade(Palette::Surface, 500).opacity(0.05)
    }

    /// Links: primary 800 / 300.
    pub fn anchor(&self) -> Hsla {
        self.pair(Palette::Primary, 800, 300)
    }

    /// Active rail tiles and tabs: primary 500.
    pub fn active_bg(&self) -> Hsla {
        self.shade(Palette::Primary, 500)
    }

    /// Text on [`Self::active_bg`].
    pub fn active_text(&self) -> Hsla {
        self.contrast_on(Palette::Primary, 500)
    }

    /// Rail tile hover: primary 500 at 10%.
    pub fn hover_tint(&self) -> Hsla {
        self.shade(Palette::Primary, 500).opacity(0.1)
    }

    /// Tab hover: background and text.
    pub fn tonal_primary(&self) -> (Hsla, Hsla) {
        (
            self.pair(Palette::Primary, 50, 950),
            self.pair(Palette::Primary, 950, 50),
        )
    }

    /// Neutral chip: background and text.
    pub fn tonal(&self) -> (Hsla, Hsla) {
        let ink = self.pair(Palette::Surface, 950, 50);
        let wash = if self.dark {
            self.shade(Palette::Surface, 50)
        } else {
            self.shade(Palette::Surface, 950)
        };
        (wash.opacity(0.1), ink)
    }

    /// Progress track and meter.
    pub fn progress_colors(&self) -> (Hsla, Hsla) {
        (
            self.pair(Palette::Surface, 200, 700),
            self.pair(Palette::Surface, 900, 50),
        )
    }

    /// Error text: red 800 / 300.
    pub fn error_text(&self) -> Hsla {
        rgb(if self.dark { 0xFFA2A2 } else { 0x9F0712 })
    }

    /// Colours of a coloured button kind.
    pub fn button(&self, kind: ButtonKind) -> ButtonStyle {
        let colors = match (&self.dark_colors, kind) {
            (Some(dark), ButtonKind::Blue) => dark.blue,
            (None, ButtonKind::Blue) => self.def.buttons.blue,
            (_, ButtonKind::Green) => self.def.buttons.green,
            (_, ButtonKind::Gray) => self.def.buttons.gray,
            (_, ButtonKind::Red) => self.def.buttons.red,
        };
        ButtonStyle {
            bg: rgb(colors.bg),
            hover: rgb(colors.hover),
            text: rgb(if self.dark { colors.text_dark } else { colors.text }),
        }
    }

    /// Coloured buttons use bold text.
    pub fn button_bold(&self) -> bool {
        self.def.button_bold
    }

    /// Body font family.
    pub fn font_base(&self) -> SharedString {
        self.font_base.clone()
    }

    /// Heading font family.
    pub fn font_heading(&self) -> SharedString {
        self.font_heading.clone()
    }

    pub fn heading_bold(&self) -> bool {
        self.def.heading_bold
    }

    pub fn heading_italic(&self) -> bool {
        self.def.heading_italic
    }

    /// Radius of buttons and small parts.
    pub fn radius_base(&self) -> Pixels {
        px(self.def.radius_base)
    }

    /// Radius of cards, inputs and tables.
    pub fn radius_container(&self) -> Pixels {
        px(self.def.radius_container)
    }

    pub fn page_background(&self) -> &Background {
        if self.dark {
            &self.def.background_dark
        } else {
            &self.def.background_light
        }
    }

    /// The gradient of the page background as a picture.
    pub fn backdrop(&self) -> Arc<RenderImage> {
        self.backdrop
            .get_or_init(|| Arc::new(background::render(self.page_background())))
            .clone()
    }
}

/// Reads the Hub theme from any context.
pub trait HubThemeExt {
    fn hub_theme(&self) -> &HubTheme;
}

impl HubThemeExt for App {
    fn hub_theme(&self) -> &HubTheme {
        HubTheme::global(self)
    }
}

/// The theme with this id, else the default one.
pub fn theme_def(id: &str) -> ThemeDef {
    let mut all = hub_model::themes::themes();
    let find = |id: &str| all.iter().position(|t| t.id == id);
    let at = find(id)
        .or_else(|| find(DEFAULT_THEME))
        .expect("the default theme exists");
    all.swap_remove(at)
}

/// Applies a theme and mode to the components and redraws every window.
pub fn apply(def: ThemeDef, dark: bool, cx: &mut App) {
    let mode = if dark { ThemeMode::Dark } else { ThemeMode::Light };
    // loads the mode's stock colours under the fields mapped below
    if Theme::global(cx).mode != mode {
        Theme::change(mode, None, cx);
    }
    let hub = HubTheme::new(def, dark);
    Theme::update(cx, |theme| {
        theme.colors = map_colors(&hub, theme.colors);
        theme.radius = hub.radius_base();
        theme.radius_lg = hub.radius_container();
        theme.font_family = hub.font_base();
        theme.notification.placement = Anchor::BottomCenter;
    });
    if let Some(old) = cx.try_global::<HubTheme>().and_then(|old| old.backdrop.get().cloned()) {
        cx.drop_image(old, None);
    }
    cx.set_global(hub);
    cx.refresh_windows();
}

/// The component colours of a theme; fields not listed keep `base`.
// list only colours a component in use reads
fn map_colors(hub: &HubTheme, base: ThemeColor) -> ThemeColor {
    let s = |light, dark| hub.pair(Palette::Surface, light, dark);
    let p = |n| hub.shade(Palette::Primary, n);
    let text = hub.text();
    let surface500 = hub.shade(Palette::Surface, 500);
    let mut c = base;

    let card = s(100, 800);
    c.background = card;
    c.foreground = text;
    c.border = s(300, 600);
    c.input = hub.input_border();
    c.ring = p(500);
    c.selection = p(500).opacity(0.3);
    c.caret = text;
    c.overlay = hub.shade(Palette::Surface, 950).opacity(0.5);
    c.window_border = s(300, 600);

    c.primary = p(500);
    c.primary_hover = p(600);
    c.primary_active = p(700);
    c.primary_foreground = hub.contrast_on(Palette::Primary, 500);

    c.secondary = s(200, 700);
    c.secondary_hover = s(300, 600);
    c.secondary_active = s(400, 500);
    c.secondary_foreground = text;

    c.accent = hub.hover_tint();
    c.accent_foreground = text;
    c.muted = s(200, 700);
    c.muted_foreground = hub.text_muted();

    for (palette, bg, hover, active, fg) in [
        (
            Palette::Success,
            &mut c.success,
            &mut c.success_hover,
            &mut c.success_active,
            &mut c.success_foreground,
        ),
        (
            Palette::Warning,
            &mut c.warning,
            &mut c.warning_hover,
            &mut c.warning_active,
            &mut c.warning_foreground,
        ),
        (
            Palette::Error,
            &mut c.danger,
            &mut c.danger_hover,
            &mut c.danger_active,
            &mut c.danger_foreground,
        ),
        (
            Palette::Tertiary,
            &mut c.info,
            &mut c.info_hover,
            &mut c.info_active,
            &mut c.info_foreground,
        ),
    ] {
        *bg = hub.shade(palette, 500);
        *hover = hub.shade(palette, 600);
        *active = hub.shade(palette, 700);
        *fg = hub.contrast_on(palette, 500);
    }

    c.link = hub.anchor();
    c.link_hover = hub.pair(Palette::Primary, 700, 200);
    c.link_active = hub.pair(Palette::Primary, 900, 100);

    // default buttons
    c.button = s(200, 700);
    c.button_hover = s(300, 600);
    c.button_active = s(400, 500);
    c.button_foreground = text;
    c.button_primary = p(500);
    c.button_primary_hover = p(600);
    c.button_primary_active = p(700);
    c.button_primary_foreground = c.primary_foreground;
    // coloured buttons: blue info, green success, gray secondary, red danger
    for (kind, bg, hover, active, fg) in [
        (
            ButtonKind::Blue,
            &mut c.button_info,
            &mut c.button_info_hover,
            &mut c.button_info_active,
            &mut c.button_info_foreground,
        ),
        (
            ButtonKind::Green,
            &mut c.button_success,
            &mut c.button_success_hover,
            &mut c.button_success_active,
            &mut c.button_success_foreground,
        ),
        (
            ButtonKind::Gray,
            &mut c.button_secondary,
            &mut c.button_secondary_hover,
            &mut c.button_secondary_active,
            &mut c.button_secondary_foreground,
        ),
        (
            ButtonKind::Red,
            &mut c.button_danger,
            &mut c.button_danger_hover,
            &mut c.button_danger_active,
            &mut c.button_danger_foreground,
        ),
    ] {
        let style = hub.button(kind);
        *bg = style.bg;
        *hover = style.hover;
        *active = style.hover;
        *fg = style.text;
    }

    c.popover = card;
    c.popover_foreground = text;
    c.title_bar = card;
    c.title_bar_border = s(300, 600);

    // lists, and tables in markdown texts
    c.list = card;
    c.list_hover = hub.row_line();
    c.list_active = p(500).opacity(0.2);
    c.table = card;
    c.table_head = s(200, 700);
    c.table_head_foreground = text;
    c.table_hover = hub.row_line();

    // controls
    c.progress_bar = hub.progress_colors().1;
    c.skeleton = s(300, 600);
    c.slider_bar = p(500);
    c.scrollbar = surface500.opacity(0.18);
    c.scrollbar_thumb = surface500.opacity(0.75);
    c.scrollbar_thumb_hover = p(500).opacity(0.9);
    c
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The default theme's component colours.
    fn colors(dark: bool) -> ThemeColor {
        map_colors(&HubTheme::new(theme_def(DEFAULT_THEME), dark), ThemeColor::default())
    }

    #[test]
    fn surfaces_follow_the_mode() {
        let light = colors(false);
        let dark = colors(true);
        // cards and the rail: surface 100 / 800
        assert_eq!(light.background, rgb(0xDBDEE9));
        assert_eq!(dark.background, rgb(0x2C3656));
        assert_eq!(light.background, light.popover);
        // table headers: surface 200 / 700
        assert_eq!(light.table_head, rgb(0xD2D6E3));
        assert_eq!(dark.table_head, rgb(0x37446B));
        // active fill: primary 500 with black on it
        assert_eq!(light.primary, rgb(0x0FBA81));
        assert_eq!(light.primary_foreground, rgb(0x000000));
        // links: primary 800 / 300
        assert_eq!(light.link, rgb(0x09704D));
        assert_eq!(dark.link, rgb(0x9FE3CD));
        assert_eq!(light.foreground, rgb(0x000000));
        assert_eq!(dark.foreground, rgb(0xFFFFFF));
    }

    #[test]
    fn coloured_buttons_land_on_variant_tokens() {
        let c = colors(false);
        assert_eq!(c.button_info, rgb(0x4F46E5));
        assert_eq!(c.button_info_hover, rgb(0x473FCE));
        assert_eq!(c.button_success_foreground, rgb(0x000000));
        assert_eq!(c.button_secondary, rgb(0x4A5565));
        assert_eq!(c.button_danger, rgb(0xC10007));
        assert_eq!(c.button_danger_foreground, rgb(0xE5E5E5));
    }

    #[test]
    fn dark_button_text_is_used_in_dark_mode() {
        let mut def = theme_def(DEFAULT_THEME);
        def.buttons.blue.text_dark = 0x000000;
        let hub = HubTheme::new(def, true);
        assert_eq!(hub.button(ButtonKind::Blue).text, rgb(0x000000));
    }

    #[test]
    fn contrast_picks_black_on_light_shades() {
        assert_eq!(contrast(0x0FBA81), 0x000000);
        assert_eq!(contrast(0x4F46E5), 0xFFFFFF);
        assert_eq!(contrast(0xFFFFFF), 0x000000);
        assert_eq!(contrast(0x000000), 0xFFFFFF);
    }
}
