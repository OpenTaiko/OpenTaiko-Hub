//! Hub themes mapped onto the component theme, plus the colours pages read.

use std::f32::consts::SQRT_2;

use gpui_kit::{
    Anchor, App, BoxShadow, Div, Global, Hsla, Pixels, SharedString, Size, Styled as _,
    component::{Theme, ThemeColor, ThemeMode},
    div, point,
    prelude::*,
    px,
};
use hub_model::themes::{Background, ButtonColors, Buttons, DEFAULT_THEME, GradientStop, Shades, ThemeDef, shade};

use crate::fonts;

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
    let channel = |shift: u32| {
        let c = ((color >> shift) & 0xFF) as f32 / 255.;
        if c <= 0.04045 {
            c / 12.92
        } else {
            ((c + 0.055) / 1.055).powf(2.4)
        }
    };
    let luminance = 0.2126 * channel(16) + 0.7152 * channel(8) + 0.0722 * channel(0);
    if luminance > 0.179 { 0x000000 } else { 0xFFFFFF }
}

/// A colour scale of the theme.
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

/// The four coloured button kinds (`button-blue` ... in the old stylesheet).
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
    font_base: SharedString,
    font_heading: SharedString,
}

impl Global for HubTheme {}

impl HubTheme {
    pub fn new(def: ThemeDef, dark: bool) -> Self {
        Self {
            font_base: fonts::resolve_family(def.font_base),
            font_heading: fonts::resolve_family(def.font_heading),
            def,
            dark,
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
            Palette::Primary => &self.def.primary,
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

    /// Shade `light` in light mode, `dark` in dark mode (`bg-surface-100-800`).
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

    /// Secondary text (`opacity-70`).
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

    /// Dividers (`hr`) and loading placeholders: surface 300 / 600.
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

    /// Tab hover (`preset-tonal-primary`): background and text.
    pub fn tonal_primary(&self) -> (Hsla, Hsla) {
        (
            self.pair(Palette::Primary, 50, 950),
            self.pair(Palette::Primary, 950, 50),
        )
    }

    /// Neutral chip (`preset-tonal`): background and text.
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

    /// Error text (`fetch-error`): red 800 / 300.
    pub fn error_text(&self) -> Hsla {
        rgb(if self.dark { 0xFFA2A2 } else { 0x9F0712 })
    }

    /// Colours of a coloured button kind.
    pub fn button(&self, kind: ButtonKind) -> ButtonStyle {
        let colors = button_colors(&self.def.buttons, kind);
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

    /// The page background of the current mode.
    pub fn page_background(&self) -> &Background {
        if self.dark {
            &self.def.background_dark
        } else {
            &self.def.background_light
        }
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

fn button_colors(buttons: &Buttons, kind: ButtonKind) -> ButtonColors {
    match kind {
        ButtonKind::Blue => buttons.blue,
        ButtonKind::Green => buttons.green,
        ButtonKind::Gray => buttons.gray,
        ButtonKind::Red => buttons.red,
    }
}

/// The theme with this id, else the default one, else a built-in one.
pub fn theme_def(id: &str) -> ThemeDef {
    let all = hub_model::themes::themes();
    all.iter()
        .find(|t| t.id == id)
        .or_else(|| all.iter().find(|t| t.id == DEFAULT_THEME))
        .or(all.first())
        .cloned()
        .unwrap_or_else(fallback_def)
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
        theme.colors = map_colors(&hub.def, dark, theme.colors);
        theme.radius = hub.radius_base();
        theme.radius_lg = hub.radius_container();
        theme.font_family = hub.font_base();
        theme.notification.placement = Anchor::BottomCenter;
    });
    cx.set_global(hub);
    cx.refresh_windows();
}

/// The component colours for a theme and mode; fields not listed keep `base`.
pub fn map_colors(def: &ThemeDef, dark: bool, base: ThemeColor) -> ThemeColor {
    let hub = HubTheme::new(def.clone(), dark);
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
    c.button_warning = c.warning;
    c.button_warning_hover = c.warning_hover;
    c.button_warning_active = c.warning_active;
    c.button_warning_foreground = c.warning_foreground;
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

    // surfaces
    for field in [
        &mut c.popover,
        &mut c.sidebar,
        &mut c.group_box,
        &mut c.accordion,
        &mut c.list,
        &mut c.table,
        &mut c.tab_bar,
        &mut c.title_bar,
        &mut c.status_bar,
    ] {
        *field = card;
    }
    for field in [
        &mut c.popover_foreground,
        &mut c.sidebar_foreground,
        &mut c.group_box_foreground,
        &mut c.sidebar_accent_foreground,
        &mut c.table_head_foreground,
        &mut c.table_foot_foreground,
        &mut c.description_list_label_foreground,
        &mut c.tab_foreground,
    ] {
        *field = text;
    }
    c.sidebar_border = s(300, 600);
    c.sidebar_accent = hub.hover_tint();
    c.sidebar_primary = p(500);
    c.sidebar_primary_foreground = c.primary_foreground;
    c.title_bar_border = s(300, 600);
    c.status_bar_border = s(300, 600);
    c.description_list_label = s(200, 700);

    // lists and tables
    c.list_head = s(200, 700);
    c.list_even = surface500.opacity(0.05);
    c.list_hover = surface500.opacity(0.2);
    c.list_active = p(500).opacity(0.2);
    c.list_active_border = p(500);
    c.list_highlight_foreground = hub.pair(Palette::Primary, 700, 300);
    c.table_head = s(200, 700);
    c.table_foot = s(200, 700);
    c.table_even = surface500.opacity(0.05);
    c.table_hover = surface500.opacity(0.2);
    c.table_row_border = surface500.opacity(0.2);
    c.table_active = p(500).opacity(0.2);
    c.table_active_border = p(500);

    // tabs
    c.tab = card;
    c.tab_active = p(500);
    c.tab_active_foreground = c.primary_foreground;
    c.tab_bar_segmented = s(200, 700);

    // controls
    c.progress_bar = hub.progress_colors().1;
    c.skeleton = s(300, 600);
    c.switch = s(300, 600);
    c.slider_bar = p(500);
    c.drag_border = p(500);
    c.drop_target = p(500).opacity(0.25);
    c.scrollbar = surface500.opacity(0.18);
    c.scrollbar_thumb = surface500.opacity(0.75);
    c.scrollbar_thumb_hover = p(500).opacity(0.9);

    // charts
    c.chart_1 = p(500);
    c.chart_2 = hub.shade(Palette::Secondary, 500);
    c.chart_3 = hub.shade(Palette::Tertiary, 500);
    c.chart_4 = hub.shade(Palette::Success, 500);
    c.chart_5 = hub.shade(Palette::Warning, 500);
    c.chart_bullish = hub.shade(Palette::Success, 500);
    c.chart_bearish = hub.shade(Palette::Error, 500);
    c.chart_grid = s(300, 600);
    c
}

/// The page background: a solid fill or soft blobs over a base colour.
// css radial blobs (clear at half way to the farthest corner) as blurred ellipses
pub fn page_background(hub: &HubTheme, size: Size<Pixels>) -> Div {
    let layer = div().absolute().top_0().left_0().size_full().overflow_hidden();
    match hub.page_background() {
        Background::Solid(color) => layer.bg(rgb(*color)),
        Background::Gradient { base, stops } => layer
            .bg(rgb(*base))
            // first stop on top, as in CSS
            .children(stops.iter().rev().map(|stop| blob(stop, size))),
    }
}

/// Position, size and blur of one blob: (left, top, width, height, blur) in px.
pub fn blob_geometry(stop: &GradientStop, width: f32, height: f32) -> [f32; 5] {
    let reach_x = 0.5 * SQRT_2 * stop.x.max(1. - stop.x) * width;
    let reach_y = 0.5 * SQRT_2 * stop.y.max(1. - stop.y) * height;
    let (w, h) = (reach_x, reach_y);
    [
        stop.x * width - w / 2.,
        stop.y * height - h / 2.,
        w,
        h,
        (reach_x + reach_y) / 4.,
    ]
}

fn blob(stop: &GradientStop, size: Size<Pixels>) -> Div {
    let [left, top, w, h, blur] = blob_geometry(stop, f32::from(size.width), f32::from(size.height));
    div()
        .absolute()
        .left(px(left))
        .top(px(top))
        .w(px(w))
        .h(px(h))
        .rounded_full()
        .shadow(vec![BoxShadow {
            color: rgba(stop.color),
            offset: point(px(0.), px(0.)),
            blur_radius: px(blur),
            spread_radius: px(0.),
            inset: false,
        }])
}

/// The Skeleton "legacy" preset, used while no theme data is available.
pub fn fallback_def() -> ThemeDef {
    let gray_text = 0xE5E5E5;
    ThemeDef {
        id: DEFAULT_THEME,
        name: "Legacy",
        primary: [
            0xDBF5EC, 0xCFF1E6, 0xC3EEE0, 0x9FE3CD, 0x57CFA7, 0x0FBA81, 0x0EA774, 0x0B8C61, 0x09704D, 0x075B3F,
            0x064932,
        ],
        secondary: [
            0xE5E3FB, 0xDCDAFA, 0xD3D1F9, 0xB9B5F5, 0x847EED, 0x4F46E5, 0x473FCE, 0x3B35AC, 0x2F2A89, 0x272270,
            0x1F1B5A,
        ],
        tertiary: [
            0xDBF2FC, 0xCFEDFB, 0xC3E9FA, 0x9FDBF6, 0x56C0F0, 0x0EA5E9, 0x0D95D2, 0x0B7CAF, 0x08638C, 0x075172,
            0x06415B,
        ],
        success: [
            0xEDF7DC, 0xE6F5D0, 0xE0F2C5, 0xCEEBA2, 0xA9DB5C, 0x84CC16, 0x77B814, 0x639911, 0x4F7A0D, 0x41640B,
            0x345009,
        ],
        warning: [
            0xFCF4DA, 0xFBF0CE, 0xFAECC1, 0xF7E19C, 0xF0CA52, 0xEAB308, 0xD3A107, 0xB08606, 0x8C6B05, 0x735804,
            0x5C4603,
        ],
        error: [
            0xF9DDEA, 0xF6D1E4, 0xF4C6DD, 0xEEA3C8, 0xE15E9F, 0xD41976, 0xBF176A, 0x9F1359, 0x7F0F47, 0x680C3A,
            0x530A2E,
        ],
        surface: [
            0xE4E6EE, 0xDBDEE9, 0xD2D6E3, 0xB6BDD2, 0x808CB1, 0x495A8F, 0x425181, 0x37446B, 0x2C3656, 0x242C46,
            0x1D2338,
        ],
        text_light: 0x000000,
        text_dark: 0xFFFFFF,
        font_base: "system-ui",
        font_heading: "system-ui",
        heading_bold: true,
        heading_italic: false,
        button_bold: false,
        radius_base: 8.,
        radius_container: 8.,
        background_light: Background::Solid(0xE4E6EE),
        background_dark: Background::Solid(0x242C46),
        buttons: Buttons {
            blue: ButtonColors {
                bg: 0x4F46E5,
                hover: 0x473FCE,
                text: gray_text,
                text_dark: gray_text,
            },
            green: ButtonColors {
                bg: 0x0FBA81,
                hover: 0x0EA774,
                text: 0x000000,
                text_dark: 0x000000,
            },
            gray: ButtonColors {
                bg: 0x4A5565,
                hover: 0x364153,
                text: gray_text,
                text_dark: gray_text,
            },
            red: ButtonColors {
                bg: 0xC10007,
                hover: 0x9F0712,
                text: gray_text,
                text_dark: gray_text,
            },
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn gradient_def() -> ThemeDef {
        let mut def = fallback_def();
        def.font_base = "'Quicksand', sans-serif";
        def.font_heading = "'Abril Fatface', cursive";
        def.background_light = Background::Gradient {
            base: 0xFFFFFF,
            stops: vec![GradientStop {
                x: 0.5,
                y: 0.19,
                color: 0xADD1FFFF,
            }],
        };
        def
    }

    #[test]
    fn surfaces_follow_the_skeleton_v2_pairs() {
        let def = fallback_def();
        let light = map_colors(&def, false, ThemeColor::default());
        let dark = map_colors(&def, true, ThemeColor::default());
        // cards and the rail: surface 100 / 800
        assert_eq!(light.sidebar, rgb(0xDBDEE9));
        assert_eq!(dark.sidebar, rgb(0x2C3656));
        assert_eq!(light.background, light.popover);
        // table headers: surface 200 / 700
        assert_eq!(light.table_head, rgb(0xD2D6E3));
        assert_eq!(dark.table_head, rgb(0x37446B));
        // active fill: primary 500 with black on it
        assert_eq!(light.tab_active, rgb(0x0FBA81));
        assert_eq!(light.tab_active_foreground, rgb(0x000000));
        // links: primary 800 / 300
        assert_eq!(light.link, rgb(0x09704D));
        assert_eq!(dark.link, rgb(0x9FE3CD));
        assert_eq!(light.foreground, rgb(0x000000));
        assert_eq!(dark.foreground, rgb(0xFFFFFF));
    }

    #[test]
    fn coloured_buttons_land_on_variant_tokens() {
        let def = fallback_def();
        let c = map_colors(&def, false, ThemeColor::default());
        assert_eq!(c.button_info, rgb(0x4F46E5));
        assert_eq!(c.button_info_hover, rgb(0x473FCE));
        assert_eq!(c.button_success_foreground, rgb(0x000000));
        assert_eq!(c.button_secondary, rgb(0x4A5565));
        assert_eq!(c.button_danger, rgb(0xC10007));
        assert_eq!(c.button_danger_foreground, rgb(0xE5E5E5));
    }

    #[test]
    fn dark_button_text_is_used_in_dark_mode() {
        let mut def = fallback_def();
        def.buttons.blue.text_dark = 0x000000;
        let hub = HubTheme::new(def, true);
        assert_eq!(hub.button(ButtonKind::Blue).text, rgb(0x000000));
    }

    #[test]
    fn fonts_resolve_from_the_theme() {
        let hub = HubTheme::new(gradient_def(), false);
        assert_eq!(hub.font_base(), "Quicksand");
        assert_eq!(hub.font_heading(), "Abril Fatface");
    }

    #[test]
    fn contrast_picks_black_on_light_shades() {
        assert_eq!(contrast(0x0FBA81), 0x000000);
        assert_eq!(contrast(0x4F46E5), 0xFFFFFF);
        assert_eq!(contrast(0xFFFFFF), 0x000000);
        assert_eq!(contrast(0x000000), 0xFFFFFF);
    }

    #[test]
    fn blobs_reach_half_way_to_the_farthest_corner() {
        let stop = GradientStop {
            x: 0.0,
            y: 0.0,
            color: 0xFFFFFFFF,
        };
        let [left, top, w, h, blur] = blob_geometry(&stop, 1000., 500.);
        let reach_x = 0.5 * SQRT_2 * 1000.;
        assert!((w - reach_x).abs() < 0.01);
        assert!((left + w / 2.).abs() < 0.01);
        assert!((top + h / 2.).abs() < 0.01);
        assert!(blur > 0.);
    }

    #[test]
    fn theme_def_never_panics() {
        assert!(!theme_def("no-such-theme").id.is_empty());
        assert_eq!(theme_def(DEFAULT_THEME).id, DEFAULT_THEME);
    }
}
