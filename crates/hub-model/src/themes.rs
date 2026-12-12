//! Themes offered in the Themes tab, as colour data.

/// Shades 50, 100, 200 ... 900, 950 of one colour, as 0xRRGGBB.
pub type Shades = [u32; 11];

/// Index into [`Shades`] for a shade number (50 → 0, 100 → 1, ... 950 → 10).
pub const fn shade(n: u16) -> usize {
    match n {
        50 => 0,
        950 => 10,
        n => (n / 100) as usize,
    }
}

/// A radial gradient blob of the page background.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GradientStop {
    /// Centre, 0..1 of the window width and height.
    pub x: f32,
    pub y: f32,
    /// 0xRRGGBBAA
    pub color: u32,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Background {
    /// 0xRRGGBB
    Solid(u32),
    Gradient {
        base: u32,
        stops: Vec<GradientStop>,
    },
}

/// Colours of one of the four coloured button kinds.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ButtonColors {
    /// 0xRRGGBB
    pub bg: u32,
    pub hover: u32,
    pub text: u32,
    /// Text in dark mode.
    pub text_dark: u32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Buttons {
    pub blue: ButtonColors,
    pub green: ButtonColors,
    pub gray: ButtonColors,
    pub red: ButtonColors,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ThemeDef {
    /// Stored in settings.json (`legacy`, `wintry`, `gleamingsky`, ...).
    pub id: &'static str,
    /// Shown in the Themes tab.
    pub name: &'static str,
    pub primary: Shades,
    pub secondary: Shades,
    pub tertiary: Shades,
    pub success: Shades,
    pub warning: Shades,
    pub error: Shades,
    pub surface: Shades,
    /// 0xRRGGBB, per mode.
    pub text_light: u32,
    pub text_dark: u32,
    /// Font family names; `system-ui` means the platform default.
    pub font_base: &'static str,
    pub font_heading: &'static str,
    pub heading_bold: bool,
    /// Headings in italic.
    pub heading_italic: bool,
    /// Bold weight on coloured buttons.
    pub button_bold: bool,
    /// px
    pub radius_base: f32,
    pub radius_container: f32,
    pub background_light: Background,
    pub background_dark: Background,
    pub buttons: Buttons,
}

/// The theme used when settings name none or an unknown one.
pub const DEFAULT_THEME: &str = "legacy";

/// Every theme, in Themes tab order.
pub fn themes() -> Vec<ThemeDef> {
    vec![
        ThemeDef {
            id: "gleamingsky",
            name: "Gleaming Sky",
            primary: [
                0xD9EEF4, 0xCCE8F1, 0xBFE3ED, 0x99D1E2, 0x4DAFCD, 0x008DB7, 0x007FA5, 0x006A89, 0x00556E, 0x00455A,
                0x003748,
            ],
            secondary: [
                0xF4D9EE, 0xF1CCE8, 0xEDBFE3, 0xE299D1, 0xCD4DAF, 0xB7008D, 0xA5007F, 0x89006A, 0x6E0055, 0x5A0045,
                0x480037,
            ],
            tertiary: [
                0xF3FED9, 0xEFFECC, 0xEBFEBF, 0xDFFD99, 0xC6FB4D, 0xAEF900, 0x9DE000, 0x83BB00, 0x689500, 0x557A00,
                0x446200,
            ],
            success: [
                0xF1FFF1, 0xECFFEC, 0xE8FFE7, 0xDAFFD9, 0xBEFFBC, 0xA2FF9F, 0x92E68F, 0x7ABF77, 0x61995F, 0x4F7D4E,
                0x3F643E,
            ],
            warning: [
                0xFFFCF0, 0xFFFBEB, 0xFFFAE6, 0xFFF6D7, 0xFFF0B9, 0xFFE99B, 0xE6D28C, 0xBFAF74, 0x998C5D, 0x7D724C,
                0x645B3D,
            ],
            error: [
                0xFFEFEF, 0xFFEAEA, 0xFFE5E5, 0xFFD5D5, 0xFFB5B5, 0xFF9595, 0xE68686, 0xBF7070, 0x995959, 0x7D4949,
                0x643A3A,
            ],
            surface: [
                0xD9E3E6, 0xCCD9DD, 0xBFD0D5, 0x99B3BB, 0x4D7B88, 0x004255, 0x003B4D, 0x003240, 0x002833, 0x00202A,
                0x001A22,
            ],
            text_light: 0x000000,
            text_dark: 0xFFFFFF,
            font_base: "system-ui",
            font_heading: "system-ui",
            heading_bold: true,
            heading_italic: false,
            button_bold: false,
            radius_base: 8.0,
            radius_container: 8.0,
            background_light: Background::Gradient {
                base: 0xFFFFFF,
                stops: vec![
                    GradientStop {
                        x: 0.50,
                        y: 0.19,
                        color: 0xADD1FFFF,
                    },
                    GradientStop {
                        x: 1.00,
                        y: 0.00,
                        color: 0xC7E2FFFF,
                    },
                    GradientStop {
                        x: 0.00,
                        y: 0.50,
                        color: 0xA3CEFFFF,
                    },
                    GradientStop {
                        x: 0.84,
                        y: 0.48,
                        color: 0xADD9FFFF,
                    },
                    GradientStop {
                        x: 0.06,
                        y: 0.93,
                        color: 0xC2E0FFFF,
                    },
                    GradientStop {
                        x: 0.81,
                        y: 0.97,
                        color: 0x8FC5FFFF,
                    },
                    GradientStop {
                        x: 0.00,
                        y: 0.00,
                        color: 0xA8C8FFFF,
                    },
                ],
            },
            background_dark: Background::Gradient {
                base: 0xFFFFFF,
                stops: vec![
                    GradientStop {
                        x: 0.50,
                        y: 0.19,
                        color: 0xADD1FFFF,
                    },
                    GradientStop {
                        x: 1.00,
                        y: 0.00,
                        color: 0xC7E2FFFF,
                    },
                    GradientStop {
                        x: 0.00,
                        y: 0.50,
                        color: 0xA3CEFFFF,
                    },
                    GradientStop {
                        x: 0.84,
                        y: 0.48,
                        color: 0xADD9FFFF,
                    },
                    GradientStop {
                        x: 0.06,
                        y: 0.93,
                        color: 0xC2E0FFFF,
                    },
                    GradientStop {
                        x: 0.81,
                        y: 0.97,
                        color: 0x8FC5FFFF,
                    },
                    GradientStop {
                        x: 0.00,
                        y: 0.00,
                        color: 0xA8C8FFFF,
                    },
                ],
            },
            buttons: Buttons {
                blue: ButtonColors {
                    bg: 0x2B7FFF,
                    hover: 0x155DFC,
                    text: 0x000000,
                    text_dark: 0x000000,
                },
                green: ButtonColors {
                    bg: 0x00C950,
                    hover: 0x00A63E,
                    text: 0x000000,
                    text_dark: 0x000000,
                },
                gray: ButtonColors {
                    bg: 0x372AAC,
                    hover: 0x312C85,
                    text: 0xE5E5E5,
                    text_dark: 0xE5E5E5,
                },
                red: ButtonColors {
                    bg: 0xFF6467,
                    hover: 0xFB2C36,
                    text: 0x000000,
                    text_dark: 0x000000,
                },
            },
        },
        ThemeDef {
            id: "dashy",
            name: "888",
            primary: [
                0xF7DFD9, 0xF4D4CC, 0xF2C9BF, 0xEAA999, 0xDA694D, 0xCA2800, 0xB62400, 0x981E00, 0x791800, 0x631400,
                0x4F1000,
            ],
            secondary: [
                0xF9E6E6, 0xF7DDDE, 0xF5D5D5, 0xEFBBBC, 0xE3888A, 0xD75558, 0xC24D4F, 0xA14042, 0x813335, 0x692A2B,
                0x542222,
            ],
            tertiary: [
                0xFFF6F6, 0xFFF4F4, 0xFFF1F1, 0xFFE8E8, 0xFFD7D7, 0xFFC6C6, 0xE6B2B2, 0xBF9595, 0x997777, 0x7D6161,
                0x644E4E,
            ],
            success: [
                0xD9EBFB, 0xCCE5F9, 0xBFDEF8, 0x99CBF3, 0x4DA3EA, 0x007CE1, 0x0070CB, 0x005DA9, 0x004A87, 0x003D6E,
                0x003158,
            ],
            warning: [
                0xFDECD9, 0xFCE6CC, 0xFCDFBF, 0xFACC99, 0xF6A64D, 0xF28000, 0xDA7300, 0xB66000, 0x914D00, 0x773F00,
                0x5F3200,
            ],
            error: [
                0xEFD9D9, 0xEACCCD, 0xE5BFC0, 0xD5999B, 0xB64D4F, 0x970004, 0x880004, 0x710003, 0x5B0002, 0x4A0002,
                0x3B0002,
            ],
            surface: [
                0xF7F7F7, 0xF4F4F4, 0xF2F2F2, 0xEAEAEA, 0xDADADA, 0xCACACA, 0x919191, 0x404040, 0x202020, 0x101010,
                0x0D0D0D,
            ],
            text_light: 0x000000,
            text_dark: 0xFFFFFF,
            font_base: "system-ui",
            font_heading: "system-ui",
            heading_bold: true,
            heading_italic: false,
            button_bold: false,
            radius_base: 8.0,
            radius_container: 8.0,
            background_light: Background::Gradient {
                base: 0xB9B9B9,
                stops: vec![
                    GradientStop {
                        x: 0.40,
                        y: 0.26,
                        color: 0xFF9999FF,
                    },
                    GradientStop {
                        x: 0.83,
                        y: 0.11,
                        color: 0xFFBDBDFF,
                    },
                    GradientStop {
                        x: 0.11,
                        y: 0.63,
                        color: 0xFF6B77FF,
                    },
                    GradientStop {
                        x: 0.71,
                        y: 0.56,
                        color: 0xFF9EBEFF,
                    },
                    GradientStop {
                        x: 0.00,
                        y: 1.00,
                        color: 0xFFB8B8FF,
                    },
                    GradientStop {
                        x: 0.80,
                        y: 1.00,
                        color: 0xFFB3B3FF,
                    },
                    GradientStop {
                        x: 0.00,
                        y: 0.00,
                        color: 0xFFFFFFFF,
                    },
                ],
            },
            background_dark: Background::Gradient {
                base: 0xB9B9B9,
                stops: vec![
                    GradientStop {
                        x: 0.40,
                        y: 0.26,
                        color: 0xFF9999FF,
                    },
                    GradientStop {
                        x: 0.83,
                        y: 0.11,
                        color: 0xFFBDBDFF,
                    },
                    GradientStop {
                        x: 0.11,
                        y: 0.63,
                        color: 0xFF6B77FF,
                    },
                    GradientStop {
                        x: 0.71,
                        y: 0.56,
                        color: 0xFF9EBEFF,
                    },
                    GradientStop {
                        x: 0.00,
                        y: 1.00,
                        color: 0xFFB8B8FF,
                    },
                    GradientStop {
                        x: 0.80,
                        y: 1.00,
                        color: 0xFFB3B3FF,
                    },
                    GradientStop {
                        x: 0.00,
                        y: 0.00,
                        color: 0xFFFFFFFF,
                    },
                ],
            },
            buttons: Buttons {
                blue: ButtonColors {
                    bg: 0x2B7FFF,
                    hover: 0x155DFC,
                    text: 0x000000,
                    text_dark: 0x000000,
                },
                green: ButtonColors {
                    bg: 0x3C6300,
                    hover: 0x35530E,
                    text: 0xE5E5E5,
                    text_dark: 0xE5E5E5,
                },
                gray: ButtonColors {
                    bg: 0x1C398E,
                    hover: 0x162456,
                    text: 0xE5E5E5,
                    text_dark: 0xE5E5E5,
                },
                red: ButtonColors {
                    bg: 0xC10007,
                    hover: 0x9F0712,
                    text: 0xE5E5E5,
                    text_dark: 0xE5E5E5,
                },
            },
        },
        ThemeDef {
            id: "deceiver",
            name: "Deceiver",
            primary: [
                0xF8EDED, 0xF6E7E8, 0xF4E1E2, 0xEDCFD0, 0xE0ACAD, 0xD2888A, 0xBD7A7C, 0x9E6668, 0x7E5253, 0x674344,
                0x523636,
            ],
            secondary: [
                0xFCEBEB, 0xFBE4E4, 0xFADDDE, 0xF7C9CA, 0xF0A0A2, 0xEA777A, 0xD36B6E, 0xB0595C, 0x8C4749, 0x733A3C,
                0x5C2E30,
            ],
            tertiary: [
                0xFCE5E5, 0xFBDCDD, 0xFAD3D4, 0xF7B9BA, 0xF28487, 0xEC4F53, 0xD4474B, 0xB13B3E, 0x8E2F32, 0x742729,
                0x5D1F21,
            ],
            success: [
                0xE1E8E2, 0xD7E0D8, 0xCDD9CE, 0xAEC2B1, 0x729477, 0x35663C, 0x305C36, 0x284D2D, 0x203D24, 0x1A321D,
                0x152817,
            ],
            warning: [
                0xF7EAE2, 0xF5E3D8, 0xF2DCCF, 0xEAC7B1, 0xDB9C77, 0xCB723D, 0xB76737, 0x98562E, 0x7A4425, 0x63381E,
                0x4F2D18,
            ],
            error: [
                0xEBE1E1, 0xE4D7D7, 0xDDCDCD, 0xC9AFAF, 0xA07373, 0x773737, 0x6B3232, 0x592929, 0x472121, 0x3A1B1B,
                0x2E1616,
            ],
            surface: [
                0xE8DADA, 0xE0CDCD, 0xD9C1C1, 0xC19B9C, 0x935051, 0x650507, 0x5B0506, 0x4C0405, 0x3D0304, 0x310203,
                0x270202,
            ],
            text_light: 0x000000,
            text_dark: 0xFFFFFF,
            font_base: "system-ui",
            font_heading: "system-ui",
            heading_bold: true,
            heading_italic: false,
            button_bold: false,
            radius_base: 2.0,
            radius_container: 2.0,
            background_light: Background::Gradient {
                base: 0x880000,
                stops: vec![
                    GradientStop {
                        x: 0.40,
                        y: 0.26,
                        color: 0xCC0000FF,
                    },
                    GradientStop {
                        x: 0.83,
                        y: 0.11,
                        color: 0xFF4747FF,
                    },
                    GradientStop {
                        x: 0.11,
                        y: 0.63,
                        color: 0xBE3742FF,
                    },
                    GradientStop {
                        x: 0.80,
                        y: 0.50,
                        color: 0x9E0035FF,
                    },
                    GradientStop {
                        x: 0.00,
                        y: 1.00,
                        color: 0xFF3333FF,
                    },
                    GradientStop {
                        x: 0.80,
                        y: 1.00,
                        color: 0xE60000FF,
                    },
                    GradientStop {
                        x: 0.00,
                        y: 0.00,
                        color: 0xAD0000FF,
                    },
                ],
            },
            background_dark: Background::Gradient {
                base: 0x880000,
                stops: vec![
                    GradientStop {
                        x: 0.40,
                        y: 0.26,
                        color: 0xCC0000FF,
                    },
                    GradientStop {
                        x: 0.83,
                        y: 0.11,
                        color: 0xFF4747FF,
                    },
                    GradientStop {
                        x: 0.11,
                        y: 0.63,
                        color: 0xBE3742FF,
                    },
                    GradientStop {
                        x: 0.80,
                        y: 0.50,
                        color: 0x9E0035FF,
                    },
                    GradientStop {
                        x: 0.00,
                        y: 1.00,
                        color: 0xFF3333FF,
                    },
                    GradientStop {
                        x: 0.80,
                        y: 1.00,
                        color: 0xE60000FF,
                    },
                    GradientStop {
                        x: 0.00,
                        y: 0.00,
                        color: 0xAD0000FF,
                    },
                ],
            },
            buttons: Buttons {
                blue: ButtonColors {
                    bg: 0xA1A1A1,
                    hover: 0x737373,
                    text: 0x000000,
                    text_dark: 0x000000,
                },
                green: ButtonColors {
                    bg: 0x016630,
                    hover: 0x0D542B,
                    text: 0xE5E5E5,
                    text_dark: 0xE5E5E5,
                },
                gray: ButtonColors {
                    bg: 0x404040,
                    hover: 0x262626,
                    text: 0xE5E5E5,
                    text_dark: 0xE5E5E5,
                },
                red: ButtonColors {
                    bg: 0x9F0712,
                    hover: 0x82181A,
                    text: 0xE5E5E5,
                    text_dark: 0xE5E5E5,
                },
            },
        },
        ThemeDef {
            id: "onyx",
            name: "Onyx",
            primary: [
                0xF2F2F2, 0xEDEDED, 0xE9E9E9, 0xDBDBDB, 0xC1C1C1, 0xA6A6A6, 0x959595, 0x7D7D7D, 0x646464, 0x515151,
                0x414141,
            ],
            secondary: [
                0xF8F8F8, 0xF5F5F5, 0xF3F3F3, 0xEBEBEB, 0xDCDCDC, 0xCDCDCD, 0xB9B9B9, 0x9A9A9A, 0x7B7B7B, 0x646464,
                0x505050,
            ],
            tertiary: [
                0xFFFFFF, 0xFFFFFF, 0xFFFFFF, 0xFFFFFF, 0xFFFFFF, 0xFFFFFF, 0xE6E6E6, 0xBFBFBF, 0x999999, 0x7D7D7D,
                0x646464,
            ],
            success: [
                0xE0F0D9, 0xD6EBCC, 0xCCE6C0, 0xADD69A, 0x70B84E, 0x339902, 0x2E8A02, 0x267302, 0x1F5C01, 0x194B01,
                0x143C01,
            ],
            warning: [
                0xF6E2D9, 0xF3D9CC, 0xF0CFBF, 0xE6B299, 0xD4794D, 0xC13F00, 0xAE3900, 0x912F00, 0x742600, 0x5F1F00,
                0x4C1900,
            ],
            error: [
                0xF3D9D9, 0xEFCCCC, 0xEBBFBF, 0xDF9999, 0xC64D4D, 0xAE0000, 0x9D0000, 0x830000, 0x680000, 0x550000,
                0x440000,
            ],
            surface: [
                0xE1E1E1, 0xD7D7D7, 0xCDCDCD, 0xAEAEAE, 0x727272, 0x353535, 0x303030, 0x282828, 0x202020, 0x1A1A1A,
                0x151515,
            ],
            text_light: 0x000000,
            text_dark: 0xFFFFFF,
            font_base: "system-ui",
            font_heading: "system-ui",
            heading_bold: true,
            heading_italic: false,
            button_bold: false,
            radius_base: 8.0,
            radius_container: 8.0,
            background_light: Background::Gradient {
                base: 0x000000,
                stops: vec![
                    GradientStop {
                        x: 0.10,
                        y: 0.00,
                        color: 0x080808FF,
                    },
                    GradientStop {
                        x: 0.91,
                        y: 0.12,
                        color: 0x080808FF,
                    },
                    GradientStop {
                        x: 0.00,
                        y: 0.50,
                        color: 0x0F0F0FFF,
                    },
                    GradientStop {
                        x: 0.91,
                        y: 0.76,
                        color: 0x0D0D0DFF,
                    },
                    GradientStop {
                        x: 0.16,
                        y: 0.89,
                        color: 0x171717FF,
                    },
                    GradientStop {
                        x: 0.51,
                        y: 0.74,
                        color: 0x0A0A0AFF,
                    },
                    GradientStop {
                        x: 0.52,
                        y: 0.03,
                        color: 0x1F1F1FFF,
                    },
                ],
            },
            background_dark: Background::Gradient {
                base: 0x000000,
                stops: vec![
                    GradientStop {
                        x: 0.10,
                        y: 0.00,
                        color: 0x080808FF,
                    },
                    GradientStop {
                        x: 0.91,
                        y: 0.12,
                        color: 0x080808FF,
                    },
                    GradientStop {
                        x: 0.00,
                        y: 0.50,
                        color: 0x0F0F0FFF,
                    },
                    GradientStop {
                        x: 0.91,
                        y: 0.76,
                        color: 0x0D0D0DFF,
                    },
                    GradientStop {
                        x: 0.16,
                        y: 0.89,
                        color: 0x171717FF,
                    },
                    GradientStop {
                        x: 0.51,
                        y: 0.74,
                        color: 0x0A0A0AFF,
                    },
                    GradientStop {
                        x: 0.52,
                        y: 0.03,
                        color: 0x1F1F1FFF,
                    },
                ],
            },
            buttons: Buttons {
                blue: ButtonColors {
                    bg: 0xF4F4F5,
                    hover: 0xE4E4E7,
                    text: 0x000000,
                    text_dark: 0x000000,
                },
                green: ButtonColors {
                    bg: 0x5EE9B5,
                    hover: 0x00D492,
                    text: 0x000000,
                    text_dark: 0x000000,
                },
                gray: ButtonColors {
                    bg: 0x3F3F46,
                    hover: 0x27272A,
                    text: 0xE5E5E5,
                    text_dark: 0xE5E5E5,
                },
                red: ButtonColors {
                    bg: 0xFF6467,
                    hover: 0xFB2C36,
                    text: 0x000000,
                    text_dark: 0x000000,
                },
            },
        },
        ThemeDef {
            id: "pearl",
            name: "Pearl",
            primary: [
                0xF0F0F0, 0xEBEBEB, 0xE6E6E6, 0xD7D7D7, 0xB8B8B8, 0x9A9A9A, 0x8B8B8B, 0x747474, 0x5C5C5C, 0x4B4B4B,
                0x3C3C3C,
            ],
            secondary: [
                0xE6E6E6, 0xDEDEDE, 0xD6D6D6, 0xBDBDBD, 0x8B8B8B, 0x595959, 0x505050, 0x434343, 0x353535, 0x2C2C2C,
                0x232323,
            ],
            tertiary: [
                0xDFDFDF, 0xD4D4D4, 0xC9C9C9, 0xA9A9A9, 0x686868, 0x272727, 0x232323, 0x1D1D1D, 0x171717, 0x131313,
                0x0F0F0F,
            ],
            success: [
                0xECFFEC, 0xE6FFE5, 0xE0FFDF, 0xCDFFCB, 0xA7FFA4, 0x81FF7D, 0x74E671, 0x61BF5E, 0x4D994B, 0x3F7D3D,
                0x326431,
            ],
            warning: [
                0xFFFBEB, 0xFFF9E4, 0xFFF8DE, 0xFFF3C9, 0xFFEAA1, 0xFFE179, 0xE6CB6D, 0xBFA95B, 0x998749, 0x7D6E3B,
                0x64582F,
            ],
            error: [
                0xFFE3E3, 0xFFD9D9, 0xFFD0D0, 0xFFB3B3, 0xFF7B7B, 0xFF4242, 0xE63B3B, 0xBF3232, 0x992828, 0x7D2020,
                0x641A1A,
            ],
            surface: [
                0xFBFBFB, 0xF9F9F9, 0xF8F8F8, 0xF3F3F3, 0xEAEAEA, 0xE1E1E1, 0xCBCBCB, 0x404040, 0x202020, 0x101010,
                0x0D0D0D,
            ],
            text_light: 0x000000,
            text_dark: 0xFFFFFF,
            font_base: "system-ui",
            font_heading: "system-ui",
            heading_bold: true,
            heading_italic: false,
            button_bold: false,
            radius_base: 8.0,
            radius_container: 8.0,
            background_light: Background::Gradient {
                base: 0x9B9B9B,
                stops: vec![
                    GradientStop {
                        x: 0.40,
                        y: 0.20,
                        color: 0xEBF0FFFF,
                    },
                    GradientStop {
                        x: 0.80,
                        y: 0.00,
                        color: 0xDBFAFFFF,
                    },
                    GradientStop {
                        x: 0.00,
                        y: 0.50,
                        color: 0xE5ECFFFF,
                    },
                    GradientStop {
                        x: 0.80,
                        y: 0.50,
                        color: 0xE5E8FFFF,
                    },
                    GradientStop {
                        x: 0.00,
                        y: 1.00,
                        color: 0xD6E7FFFF,
                    },
                    GradientStop {
                        x: 0.80,
                        y: 1.00,
                        color: 0xDBDBFFFF,
                    },
                    GradientStop {
                        x: 0.00,
                        y: 0.00,
                        color: 0xE5E7FFFF,
                    },
                ],
            },
            background_dark: Background::Gradient {
                base: 0x9B9B9B,
                stops: vec![
                    GradientStop {
                        x: 0.40,
                        y: 0.20,
                        color: 0xEBF0FFFF,
                    },
                    GradientStop {
                        x: 0.80,
                        y: 0.00,
                        color: 0xDBFAFFFF,
                    },
                    GradientStop {
                        x: 0.00,
                        y: 0.50,
                        color: 0xE5ECFFFF,
                    },
                    GradientStop {
                        x: 0.80,
                        y: 0.50,
                        color: 0xE5E8FFFF,
                    },
                    GradientStop {
                        x: 0.00,
                        y: 1.00,
                        color: 0xD6E7FFFF,
                    },
                    GradientStop {
                        x: 0.80,
                        y: 1.00,
                        color: 0xDBDBFFFF,
                    },
                    GradientStop {
                        x: 0.00,
                        y: 0.00,
                        color: 0xE5E7FFFF,
                    },
                ],
            },
            buttons: Buttons {
                blue: ButtonColors {
                    bg: 0x99A1AF,
                    hover: 0x6A7282,
                    text: 0x000000,
                    text_dark: 0x000000,
                },
                green: ButtonColors {
                    bg: 0x016630,
                    hover: 0x0D542B,
                    text: 0xE5E5E5,
                    text_dark: 0xE5E5E5,
                },
                gray: ButtonColors {
                    bg: 0x364153,
                    hover: 0x1E2939,
                    text: 0xE5E5E5,
                    text_dark: 0xE5E5E5,
                },
                red: ButtonColors {
                    bg: 0x9F0712,
                    hover: 0x82181A,
                    text: 0xE5E5E5,
                    text_dark: 0xE5E5E5,
                },
            },
        },
        ThemeDef {
            id: "optkkun",
            name: "OpenTaiko-Kun",
            primary: [
                0xFFEBEA, 0xFFE4E3, 0xFFDEDC, 0xFFCAC7, 0xFFA29C, 0xFF7A72, 0xE66E67, 0xBF5C56, 0x994944, 0x7D3C38,
                0x64302D,
            ],
            secondary: [
                0xFFF8F7, 0xFFF5F4, 0xFFF3F2, 0xFFEBEA, 0xFFDCDA, 0xFFCDCA, 0xE6B9B6, 0xBF9A98, 0x997B79, 0x7D6463,
                0x64504F,
            ],
            tertiary: [
                0xDBF0FA, 0xCFECF8, 0xC3E7F7, 0x9ED8F1, 0x56BBE7, 0x0D9EDD, 0x0C8EC7, 0x0A77A6, 0x085F85, 0x064D6C,
                0x053E56,
            ],
            success: [
                0xF1FFE8, 0xEDFFE0, 0xE8FFD9, 0xDBFFC2, 0xBFFF94, 0xA4FF66, 0x94E65C, 0x7BBF4D, 0x62993D, 0x507D32,
                0x406428,
            ],
            warning: [
                0xFFFCE5, 0xFFFBDC, 0xFFFAD4, 0xFFF7B9, 0xFFF085, 0xFFEA51, 0xE6D349, 0xBFB03D, 0x998C31, 0x7D7328,
                0x645C20,
            ],
            error: [
                0xFFE9E9, 0xFFE1E1, 0xFFDADA, 0xFFC3C3, 0xFF9797, 0xFF6A6A, 0xE65F5F, 0xBF5050, 0x994040, 0x7D3434,
                0x642A2A,
            ],
            surface: [
                0xDEE3ED, 0xD3D9E7, 0xC9D0E2, 0xA8B3D0, 0x667AAC, 0x254189, 0x213B7B, 0x1C3167, 0x162752, 0x122043,
                0x0E1A36,
            ],
            text_light: 0x000000,
            text_dark: 0xFFFFFF,
            font_base: "system-ui",
            font_heading: "system-ui",
            heading_bold: true,
            heading_italic: false,
            button_bold: false,
            radius_base: 8.0,
            radius_container: 8.0,
            background_light: Background::Gradient {
                base: 0x0A2052,
                stops: vec![
                    GradientStop {
                        x: 0.86,
                        y: 0.05,
                        color: 0x1E3876FF,
                    },
                    GradientStop {
                        x: 0.00,
                        y: 0.66,
                        color: 0x15388AFF,
                    },
                    GradientStop {
                        x: 0.08,
                        y: 0.40,
                        color: 0x1B45A7FF,
                    },
                    GradientStop {
                        x: 0.70,
                        y: 0.40,
                        color: 0x1C397DFF,
                    },
                    GradientStop {
                        x: 0.69,
                        y: 0.99,
                        color: 0x143480FF,
                    },
                    GradientStop {
                        x: 0.99,
                        y: 0.95,
                        color: 0x02236EFF,
                    },
                    GradientStop {
                        x: 0.07,
                        y: 0.10,
                        color: 0x132F72FF,
                    },
                ],
            },
            background_dark: Background::Gradient {
                base: 0x0A2052,
                stops: vec![
                    GradientStop {
                        x: 0.86,
                        y: 0.05,
                        color: 0x1E3876FF,
                    },
                    GradientStop {
                        x: 0.00,
                        y: 0.66,
                        color: 0x15388AFF,
                    },
                    GradientStop {
                        x: 0.08,
                        y: 0.40,
                        color: 0x1B45A7FF,
                    },
                    GradientStop {
                        x: 0.70,
                        y: 0.40,
                        color: 0x1C397DFF,
                    },
                    GradientStop {
                        x: 0.69,
                        y: 0.99,
                        color: 0x143480FF,
                    },
                    GradientStop {
                        x: 0.99,
                        y: 0.95,
                        color: 0x02236EFF,
                    },
                    GradientStop {
                        x: 0.07,
                        y: 0.10,
                        color: 0x132F72FF,
                    },
                ],
            },
            buttons: Buttons {
                blue: ButtonColors {
                    bg: 0x51A2FF,
                    hover: 0x2B7FFF,
                    text: 0x000000,
                    text_dark: 0x000000,
                },
                green: ButtonColors {
                    bg: 0x00D492,
                    hover: 0x00BC7D,
                    text: 0x000000,
                    text_dark: 0x000000,
                },
                gray: ButtonColors {
                    bg: 0x4A5565,
                    hover: 0x364153,
                    text: 0xE5E5E5,
                    text_dark: 0xE5E5E5,
                },
                red: ButtonColors {
                    bg: 0xC10007,
                    hover: 0x9F0712,
                    text: 0xE5E5E5,
                    text_dark: 0xE5E5E5,
                },
            },
        },
        ThemeDef {
            id: "legacy",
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
            radius_base: 8.0,
            radius_container: 8.0,
            background_light: Background::Gradient {
                base: 0xE4E6EE,
                stops: vec![
                    GradientStop {
                        x: 0.00,
                        y: 0.00,
                        color: 0x4F46E554,
                    },
                    GradientStop {
                        x: 0.98,
                        y: 0.01,
                        color: 0xD4197654,
                    },
                ],
            },
            background_dark: Background::Gradient {
                base: 0x242C46,
                stops: vec![
                    GradientStop {
                        x: 0.00,
                        y: 0.00,
                        color: 0x4F46E554,
                    },
                    GradientStop {
                        x: 0.98,
                        y: 0.01,
                        color: 0xD4197654,
                    },
                ],
            },
            buttons: Buttons {
                blue: ButtonColors {
                    bg: 0x4F46E5,
                    hover: 0x473FCE,
                    text: 0xE5E5E5,
                    text_dark: 0xE5E5E5,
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
                    text: 0xE5E5E5,
                    text_dark: 0xE5E5E5,
                },
                red: ButtonColors {
                    bg: 0xC10007,
                    hover: 0x9F0712,
                    text: 0xE5E5E5,
                    text_dark: 0xE5E5E5,
                },
            },
        },
        ThemeDef {
            id: "wintry",
            name: "Wintry",
            primary: [
                0xEFF6FF, 0xDBEAFE, 0xBFDBFE, 0x93C5FD, 0x60A5FA, 0x3B82F6, 0x2563EB, 0x1D4ED8, 0x1E40AF, 0x1E3A8A,
                0x182E6E,
            ],
            secondary: [
                0xF0F9FF, 0xE0F2FE, 0xBAE6FD, 0x7DD3FC, 0x38BDF8, 0x0EA5E9, 0x0284C7, 0x0369A1, 0x075985, 0x0C4A6E,
                0x0A3B58,
            ],
            tertiary: [
                0xEEF2FF, 0xE0E7FF, 0xC7D2FE, 0xA5B4FC, 0x818CF8, 0x6366F1, 0x4F46E5, 0x4338CA, 0x3730A3, 0x312E81,
                0x272567,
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
                0xF9FAFB, 0xF3F4F6, 0xE5E7EB, 0xD1D5DB, 0x9CA3AF, 0x6B7280, 0x4B5563, 0x374151, 0x1F2937, 0x111827,
                0x0E131F,
            ],
            text_light: 0x172554,
            text_dark: 0xFFFFFF,
            font_base: "system-ui",
            font_heading: "Inter",
            heading_bold: true,
            heading_italic: false,
            button_bold: false,
            radius_base: 6.0,
            radius_container: 6.0,
            background_light: Background::Gradient {
                base: 0xF9FAFB,
                stops: vec![
                    GradientStop {
                        x: 0.50,
                        y: 0.00,
                        color: 0x0EA5E980,
                    },
                    GradientStop {
                        x: 1.00,
                        y: 0.00,
                        color: 0x6366F166,
                    },
                ],
            },
            background_dark: Background::Gradient {
                base: 0x111827,
                stops: vec![
                    GradientStop {
                        x: 0.50,
                        y: 0.00,
                        color: 0x0EA5E92E,
                    },
                    GradientStop {
                        x: 1.00,
                        y: 0.00,
                        color: 0x6366F12E,
                    },
                ],
            },
            buttons: Buttons {
                blue: ButtonColors {
                    bg: 0x3B82F6,
                    hover: 0x2563EB,
                    text: 0x000000,
                    text_dark: 0x000000,
                },
                green: ButtonColors {
                    bg: 0x84CC16,
                    hover: 0x77B814,
                    text: 0x000000,
                    text_dark: 0x000000,
                },
                gray: ButtonColors {
                    bg: 0x104E64,
                    hover: 0x053345,
                    text: 0xE5E5E5,
                    text_dark: 0xE5E5E5,
                },
                red: ButtonColors {
                    bg: 0xE15E9F,
                    hover: 0xD41976,
                    text: 0x000000,
                    text_dark: 0x000000,
                },
            },
        },
        ThemeDef {
            id: "modern",
            name: "Modern",
            primary: [
                0xFCE4F0, 0xFBDAEB, 0xFAD1E6, 0xF7B6D6, 0xF27FB8, 0xEC4899, 0xD4418A, 0xB13673, 0x8E2B5C, 0x74234B,
                0x5D1C3C,
            ],
            secondary: [
                0xDAF4F9, 0xCDF0F6, 0xC1EDF4, 0x9BE2EE, 0x51CCE1, 0x06B6D4, 0x05A4BF, 0x05899F, 0x046D7F, 0x035968,
                0x024753,
            ],
            tertiary: [
                0xDCF4F2, 0xD0F1ED, 0xC4EDE9, 0xA1E3DB, 0x5BCDC1, 0x14B8A6, 0x12A695, 0x0F8A7D, 0x0C6E64, 0x0A5A51,
                0x084841,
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
                0xFDE3E3, 0xFCDADA, 0xFBD0D0, 0xF9B4B4, 0xF47C7C, 0xEF4444, 0xD73D3D, 0xB33333, 0x8F2929, 0x752121,
                0x5E1A1A,
            ],
            surface: [
                0xE8E8FD, 0xE0E0FC, 0xD8D9FC, 0xC1C2F9, 0x9294F5, 0x6366F1, 0x595CD9, 0x4A4DB5, 0x3B3D91, 0x313276,
                0x27285E,
            ],
            text_light: 0x313276,
            text_dark: 0xDCF4F2,
            font_base: "Quicksand",
            font_heading: "Quicksand",
            heading_bold: true,
            heading_italic: false,
            button_bold: true,
            radius_base: 24.0,
            radius_container: 24.0,
            background_light: Background::Gradient {
                base: 0xE8E8FD,
                stops: vec![
                    GradientStop {
                        x: 0.76,
                        y: 0.00,
                        color: 0x1FDDFF5C,
                    },
                    GradientStop {
                        x: 0.01,
                        y: 0.00,
                        color: 0xFF85AD42,
                    },
                    GradientStop {
                        x: 0.20,
                        y: 1.00,
                        color: 0x6966FF78,
                    },
                ],
            },
            background_dark: Background::Gradient {
                base: 0x313276,
                stops: vec![
                    GradientStop {
                        x: 0.76,
                        y: 0.00,
                        color: 0x1FDDFF33,
                    },
                    GradientStop {
                        x: 0.01,
                        y: 0.00,
                        color: 0xFF85AD26,
                    },
                    GradientStop {
                        x: 0.20,
                        y: 1.00,
                        color: 0x6966FF4D,
                    },
                ],
            },
            buttons: Buttons {
                blue: ButtonColors {
                    bg: 0x06B6D4,
                    hover: 0x05A4BF,
                    text: 0x000000,
                    text_dark: 0x000000,
                },
                green: ButtonColors {
                    bg: 0x84CC16,
                    hover: 0x77B814,
                    text: 0x000000,
                    text_dark: 0x000000,
                },
                gray: ButtonColors {
                    bg: 0x52525C,
                    hover: 0x3F3F46,
                    text: 0xE5E5E5,
                    text_dark: 0xE5E5E5,
                },
                red: ButtonColors {
                    bg: 0xEF4444,
                    hover: 0xD73D3D,
                    text: 0x000000,
                    text_dark: 0x000000,
                },
            },
        },
        ThemeDef {
            id: "rocket",
            name: "Rocket",
            primary: [
                0xDAF4F9, 0xCDF0F6, 0xC1EDF4, 0x9BE2EE, 0x51CCE1, 0x06B6D4, 0x05A4BF, 0x05899F, 0x046D7F, 0x035968,
                0x024753,
            ],
            secondary: [
                0xE2ECFE, 0xD8E6FD, 0xCEE0FD, 0xB1CDFB, 0x76A8F9, 0x3B82F6, 0x3575DD, 0x2C62B9, 0x234E94, 0x1D4079,
                0x173361,
            ],
            tertiary: [
                0xF2E6FE, 0xEEDDFD, 0xE9D5FD, 0xDCBBFC, 0xC288F9, 0xA855F7, 0x974DDE, 0x7E40B9, 0x653394, 0x522A79,
                0x422261,
            ],
            success: [
                0xE4F7DC, 0xDBF5D0, 0xD2F2C5, 0xB7EAA1, 0x82DB5B, 0x4CCB15, 0x44B713, 0x399810, 0x2E7A0D, 0x25630A,
                0x1E4F08,
            ],
            warning: [
                0xFDF6DF, 0xFDF3D4, 0xFCF0CA, 0xFBE6AA, 0xF7D46A, 0xF4C12A, 0xDCAE26, 0xB79120, 0x927419, 0x785F15,
                0x604C11,
            ],
            error: [
                0xF4DFE6, 0xF0D5DD, 0xEDCAD5, 0xE1ABBB, 0xCB6B88, 0xB52C55, 0xA3284D, 0x882140, 0x6D1A33, 0x59162A,
                0x471222,
            ],
            surface: [
                0xE8EAEE, 0xE0E3E8, 0xD8DCE2, 0xC1C7D1, 0x939EAE, 0x64748B, 0x5A687D, 0x4B5768, 0x3C4653, 0x313944,
                0x272E36,
            ],
            text_light: 0x035968,
            text_dark: 0xCDF0F6,
            font_base: "system-ui",
            font_heading: "Space Grotesk",
            heading_bold: true,
            heading_italic: false,
            button_bold: false,
            radius_base: 0.0,
            radius_container: 0.0,
            background_light: Background::Gradient {
                base: 0xE8EAEE,
                stops: vec![
                    GradientStop {
                        x: 0.00,
                        y: 0.00,
                        color: 0x3B82F654,
                    },
                    GradientStop {
                        x: 0.98,
                        y: 0.01,
                        color: 0xB52C5554,
                    },
                ],
            },
            background_dark: Background::Gradient {
                base: 0x313944,
                stops: vec![
                    GradientStop {
                        x: 0.00,
                        y: 0.00,
                        color: 0x3B82F654,
                    },
                    GradientStop {
                        x: 0.98,
                        y: 0.01,
                        color: 0xB52C5554,
                    },
                ],
            },
            buttons: Buttons {
                blue: ButtonColors {
                    bg: 0x06B6D4,
                    hover: 0x05A4BF,
                    text: 0x000000,
                    text_dark: 0x000000,
                },
                green: ButtonColors {
                    bg: 0x4CCB15,
                    hover: 0x44B713,
                    text: 0x000000,
                    text_dark: 0x000000,
                },
                gray: ButtonColors {
                    bg: 0x024A70,
                    hover: 0x052F4A,
                    text: 0xE5E5E5,
                    text_dark: 0xE5E5E5,
                },
                red: ButtonColors {
                    bg: 0xB52C55,
                    hover: 0xA3284D,
                    text: 0xE5E5E5,
                    text_dark: 0xE5E5E5,
                },
            },
        },
        ThemeDef {
            id: "seafoam",
            name: "Seafoam",
            primary: [
                0xEDF8F7, 0xE7F6F5, 0xE1F3F2, 0xCFECEA, 0xAADEDB, 0x86D0CB, 0x79BBB7, 0x659C98, 0x507D7A, 0x426663,
                0x35524F,
            ],
            secondary: [
                0xDEE0E6, 0xD3D6DD, 0xC8CCD5, 0xA6ADBB, 0x647088, 0x213355, 0x1E2E4D, 0x192640, 0x141F33, 0x10192A,
                0x0D1422,
            ],
            tertiary: [
                0xFFE2D9, 0xFFD8CC, 0xFFCFBF, 0xFFB199, 0xFF774D, 0xFF3D00, 0xE63700, 0xBF2E00, 0x992500, 0x7D1E00,
                0x641800,
            ],
            success: [
                0xDAFBF1, 0xCDFAEC, 0xC1F9E8, 0x9BF5DA, 0x51EDBE, 0x06E5A2, 0x05CE92, 0x05AC7A, 0x048961, 0x03704F,
                0x025A3F,
            ],
            warning: [
                0xFCFBE6, 0xFBFADD, 0xFAF9D5, 0xF7F5BC, 0xF0ED89, 0xEAE557, 0xD3CE4E, 0xB0AC41, 0x8C8934, 0x73702B,
                0x5C5A22,
            ],
            error: [
                0xF8E3E3, 0xF6DADA, 0xF4D1D1, 0xEDB5B5, 0xE07E7E, 0xD24646, 0xBD3F3F, 0x9E3535, 0x7E2A2A, 0x672222,
                0x521B1B,
            ],
            surface: [
                0xDEF8F9, 0xD3F6F6, 0xC9F4F4, 0xA8EDEE, 0x66DFE1, 0x25D1D4, 0x21BCBF, 0x1C9D9F, 0x167D7F, 0x126668,
                0x0E5253,
            ],
            text_light: 0x126668,
            text_dark: 0xD3D6DD,
            font_base: "Inter",
            font_heading: "Playfair Display",
            heading_bold: true,
            heading_italic: true,
            button_bold: false,
            radius_base: 16.0,
            radius_container: 16.0,
            background_light: Background::Gradient {
                base: 0xC1E0EB,
                stops: vec![
                    GradientStop {
                        x: 0.50,
                        y: 1.00,
                        color: 0xD0E4FDFF,
                    },
                    GradientStop {
                        x: 0.50,
                        y: 0.00,
                        color: 0xB2DBD9FF,
                    },
                ],
            },
            background_dark: Background::Gradient {
                base: 0x155B68,
                stops: vec![
                    GradientStop {
                        x: 0.50,
                        y: 1.00,
                        color: 0x213253FF,
                    },
                    GradientStop {
                        x: 0.50,
                        y: 0.00,
                        color: 0x08847CFF,
                    },
                ],
            },
            buttons: Buttons {
                blue: ButtonColors {
                    bg: 0x86D0CB,
                    hover: 0x79BBB7,
                    text: 0x000000,
                    text_dark: 0x000000,
                },
                green: ButtonColors {
                    bg: 0x06E5A2,
                    hover: 0x05CE92,
                    text: 0x000000,
                    text_dark: 0x000000,
                },
                gray: ButtonColors {
                    bg: 0x213355,
                    hover: 0x1E2E4D,
                    text: 0xE5E5E5,
                    text_dark: 0xE5E5E5,
                },
                red: ButtonColors {
                    bg: 0xE07E7E,
                    hover: 0xD24646,
                    text: 0x000000,
                    text_dark: 0x000000,
                },
            },
        },
        ThemeDef {
            id: "vintage",
            name: "Vintage",
            primary: [
                0xFCEDDD, 0xFBE7D1, 0xFAE1C6, 0xF7CFA3, 0xF0AA5F, 0xEA861A, 0xD37917, 0xB06514, 0x8C5010, 0x73420D,
                0x5C350A,
            ],
            secondary: [
                0xEFF8F2, 0xEAF5ED, 0xE5F3E9, 0xD5EBDB, 0xB6DDC0, 0x97CEA5, 0x88B995, 0x719B7C, 0x5B7C63, 0x4A6551,
                0x3B5141,
            ],
            tertiary: [
                0xDAF4F9, 0xCDF0F6, 0xC1EDF4, 0x9BE2EE, 0x51CCE1, 0x06B6D4, 0x05A4BF, 0x05899F, 0x046D7F, 0x035968,
                0x024753,
            ],
            success: [
                0xEDF7E7, 0xE6F5DF, 0xE0F2D7, 0xCEEABE, 0xA9DB8E, 0x84CB5D, 0x77B754, 0x639846, 0x4F7A38, 0x41632E,
                0x344F25,
            ],
            warning: [
                0xFDF3DE, 0xFCEED3, 0xFCEAC8, 0xFADEA7, 0xF6C565, 0xF2AC23, 0xDA9B20, 0xB6811A, 0x916715, 0x775411,
                0x5F430E,
            ],
            error: [
                0xF9ECEB, 0xF7E5E4, 0xF5DFDD, 0xEECBC9, 0xE2A5A1, 0xD57E78, 0xC0716C, 0xA05F5A, 0x804C48, 0x683E3B,
                0x53322F,
            ],
            surface: [
                0xE2E1E0, 0xD9D7D6, 0xCFCDCC, 0xB2AFAD, 0x79736F, 0x3F3731, 0x39322C, 0x2F2925, 0x26211D, 0x1F1B18,
                0x191613,
            ],
            text_light: 0x73420D,
            text_dark: 0xFBE7D1,
            font_base: "Inter",
            font_heading: "Abril Fatface",
            heading_bold: true,
            heading_italic: false,
            button_bold: false,
            radius_base: 4.0,
            radius_container: 4.0,
            background_light: Background::Gradient {
                base: 0xE2E1E0,
                stops: vec![
                    GradientStop {
                        x: 1.00,
                        y: 0.00,
                        color: 0x98CDA533,
                    },
                    GradientStop {
                        x: 0.85,
                        y: 1.00,
                        color: 0xE9831633,
                    },
                ],
            },
            background_dark: Background::Gradient {
                base: 0x1F1B18,
                stops: vec![
                    GradientStop {
                        x: 1.00,
                        y: 0.00,
                        color: 0x98CDA524,
                    },
                    GradientStop {
                        x: 0.85,
                        y: 1.00,
                        color: 0xE9831624,
                    },
                ],
            },
            buttons: Buttons {
                blue: ButtonColors {
                    bg: 0xEA861A,
                    hover: 0xD37917,
                    text: 0x000000,
                    text_dark: 0x000000,
                },
                green: ButtonColors {
                    bg: 0x84CB5D,
                    hover: 0x77B754,
                    text: 0x000000,
                    text_dark: 0x000000,
                },
                gray: ButtonColors {
                    bg: 0x7B3306,
                    hover: 0x461901,
                    text: 0xE5E5E5,
                    text_dark: 0xE5E5E5,
                },
                red: ButtonColors {
                    bg: 0xD57E78,
                    hover: 0xC0716C,
                    text: 0x000000,
                    text_dark: 0x000000,
                },
            },
        },
        ThemeDef {
            id: "sahara",
            name: "Sahara",
            primary: [
                0xFCF2E1, 0xFBEED7, 0xFAEACD, 0xF7DDAF, 0xF2C472, 0xECAA36, 0xD49931, 0xB18029, 0x8E6620, 0x74531A,
                0x5D4215,
            ],
            secondary: [
                0xE1F7F5, 0xD8F5F1, 0xCEF2EE, 0xB0EAE3, 0x75DBCF, 0x3ACBBA, 0x34B7A7, 0x2C988C, 0x237A70, 0x1C635B,
                0x164F49,
            ],
            tertiary: [
                0xF5FAED, 0xF1F9E7, 0xEEF7E1, 0xE4F2CF, 0xCFE9AA, 0xBBDF86, 0xA8C979, 0x8CA765, 0x708650, 0x5C6D42,
                0x4A5735,
            ],
            success: [
                0xEDF7DC, 0xE6F5D0, 0xE0F2C5, 0xCEEBA2, 0xA9DB5C, 0x84CC16, 0x77B814, 0x639911, 0x4F7A0D, 0x41640B,
                0x345009,
            ],
            warning: [
                0xFBF6E6, 0xFAF3DD, 0xF9F0D5, 0xF5E6BC, 0xEDD489, 0xE5C157, 0xCEAE4E, 0xAC9141, 0x897434, 0x705F2B,
                0x5A4C22,
            ],
            error: [
                0xFAE7F0, 0xF8DEEB, 0xF6D6E6, 0xF1BED7, 0xE68DBA, 0xDB5C9C, 0xC5538C, 0xA44575, 0x83375E, 0x6B2D4C,
                0x56243D,
            ],
            surface: [
                0xF9E4E8, 0xF8DCE0, 0xF6D3D9, 0xF0B8C1, 0xE58393, 0xDA4E65, 0xC4465B, 0xA43B4C, 0x832F3D, 0x6B2631,
                0x561E27,
            ],
            text_light: 0x1C635B,
            text_dark: 0xFBEED7,
            font_base: "Inter",
            font_heading: "Inter",
            heading_bold: true,
            heading_italic: false,
            button_bold: false,
            radius_base: 24.0,
            radius_container: 24.0,
            background_light: Background::Gradient {
                base: 0xF9E4E8,
                stops: vec![
                    GradientStop {
                        x: 1.00,
                        y: 0.36,
                        color: 0xEAA43426,
                    },
                    GradientStop {
                        x: 0.07,
                        y: 0.00,
                        color: 0xEAA43433,
                    },
                ],
            },
            background_dark: Background::Gradient {
                base: 0x6B2631,
                stops: vec![
                    GradientStop {
                        x: 1.00,
                        y: 0.36,
                        color: 0xEAA43426,
                    },
                    GradientStop {
                        x: 0.07,
                        y: 0.00,
                        color: 0xEAA43433,
                    },
                ],
            },
            buttons: Buttons {
                blue: ButtonColors {
                    bg: 0xECAA36,
                    hover: 0xD49931,
                    text: 0x000000,
                    text_dark: 0x000000,
                },
                green: ButtonColors {
                    bg: 0x84CC16,
                    hover: 0x77B814,
                    text: 0x000000,
                    text_dark: 0x000000,
                },
                gray: ButtonColors {
                    bg: 0x9F2D00,
                    hover: 0x7E2A0C,
                    text: 0xE5E5E5,
                    text_dark: 0xE5E5E5,
                },
                red: ButtonColors {
                    bg: 0xDB5C9C,
                    hover: 0xC5538C,
                    text: 0x000000,
                    text_dark: 0x000000,
                },
            },
        },
        ThemeDef {
            id: "hamlindigo",
            name: "Hamlindigo",
            primary: [
                0xF2F5FD, 0xEEF2FC, 0xE9EFFC, 0xDCE5F9, 0xC2D2F5, 0xA8BEF1, 0x97ABD9, 0x7E8FB5, 0x657291, 0x525D76,
                0x424A5E,
            ],
            secondary: [
                0xF1EEE6, 0xEDE8DE, 0xE8E3D6, 0xDBD2BD, 0xBFB08C, 0xA48E5B, 0x948052, 0x7B6B44, 0x625537, 0x50462D,
                0x403824,
            ],
            tertiary: [
                0xE7EFF1, 0xDFEAED, 0xD8E5E8, 0xC0D5DA, 0x90B6BF, 0x6197A3, 0x578893, 0x49717A, 0x3A5B62, 0x304A50,
                0x263B40,
            ],
            success: [
                0xE3EFEC, 0xDAEAE5, 0xD1E4DF, 0xB5D4CB, 0x7EB4A4, 0x47947D, 0x408571, 0x356F5E, 0x2B594B, 0x23493D,
                0x1C3A31,
            ],
            warning: [
                0xF9F2E2, 0xF8EED8, 0xF6EACF, 0xF0DDB2, 0xE5C378, 0xDAA93E, 0xC49838, 0xA47F2F, 0x836525, 0x6B531E,
                0x564218,
            ],
            error: [
                0xF1E7EA, 0xECDFE3, 0xE8D8DD, 0xDAC0C8, 0xBE909E, 0xA26175, 0x925769, 0x7A4958, 0x613A46, 0x4F3039,
                0x3F262E,
            ],
            surface: [
                0xE8EAF1, 0xE0E4ED, 0xD8DDE8, 0xC1C8DA, 0x929FBF, 0x6376A3, 0x596A93, 0x4A597A, 0x3B4762, 0x313A50,
                0x272E40,
            ],
            text_light: 0x000000,
            text_dark: 0xFFFFFF,
            font_base: "Inter",
            font_heading: "serif",
            heading_bold: true,
            heading_italic: false,
            button_bold: false,
            radius_base: 2.0,
            radius_container: 2.0,
            background_light: Background::Solid(0xE6E9F0),
            background_dark: Background::Solid(0x323B52),
            buttons: Buttons {
                blue: ButtonColors {
                    bg: 0xA8BEF1,
                    hover: 0x97ABD9,
                    text: 0x000000,
                    text_dark: 0x000000,
                },
                green: ButtonColors {
                    bg: 0x356F5E,
                    hover: 0x2B594B,
                    text: 0xE5E5E5,
                    text_dark: 0xE5E5E5,
                },
                gray: ButtonColors {
                    bg: 0x525252,
                    hover: 0x404040,
                    text: 0xE5E5E5,
                    text_dark: 0xE5E5E5,
                },
                red: ButtonColors {
                    bg: 0x7A4958,
                    hover: 0x613A46,
                    text: 0xE5E5E5,
                    text_dark: 0xE5E5E5,
                },
            },
        },
        ThemeDef {
            id: "nouveau",
            name: "Gold Nouveau",
            primary: [
                0xFAF8FC, 0xF2EEF7, 0xE5DCEF, 0xD1C0E2, 0xA281C5, 0x744AA1, 0x533573, 0x3C2754, 0x231631, 0x120B18,
                0x0E0913,
            ],
            secondary: [
                0xDAEAFB, 0xCDE3FA, 0xC1DCF9, 0x9BC7F5, 0x519CED, 0x0672E5, 0x0567CE, 0x0556AC, 0x044489, 0x033870,
                0x022D5A,
            ],
            tertiary: [
                0xECEBFA, 0xE5E4F8, 0xDFDDF7, 0xCCC9F1, 0xA5A1E7, 0x7F78DD, 0x726CC7, 0x5F5AA6, 0x4C4885, 0x3E3B6C,
                0x322F56,
            ],
            success: [
                0xEAF6ED, 0xE3F3E7, 0xDCF1E1, 0xC7E8CE, 0x9CD6AA, 0x72C585, 0x67B178, 0x569464, 0x447650, 0x386141,
                0x2D4E34,
            ],
            warning: [
                0xFBECDA, 0xFAE5CE, 0xF9DFC1, 0xF5CC9C, 0xEEA552, 0xE77F08, 0xD07207, 0xAD5F06, 0x8B4C05, 0x713E04,
                0x5A3203,
            ],
            error: [
                0xEEDBDE, 0xE9CFD3, 0xE3C3C8, 0xD29FA7, 0xB15764, 0x8F0F22, 0x810E1F, 0x6B0B1A, 0x560914, 0x460711,
                0x38060E,
            ],
            surface: [
                0xFAF8FC, 0xF2EEF7, 0xE5DCEF, 0xD1C0E2, 0xA281C5, 0x744AA1, 0x533573, 0x3C2754, 0x231631, 0x120B18,
                0x0E0913,
            ],
            text_light: 0x120B18,
            text_dark: 0xFAF8FC,
            font_base: "system-ui",
            font_heading: "Quicksand",
            heading_bold: true,
            heading_italic: false,
            button_bold: false,
            radius_base: 4.0,
            radius_container: 4.0,
            background_light: Background::Gradient {
                base: 0xFAF8FC,
                stops: vec![
                    GradientStop {
                        x: 0.00,
                        y: 1.00,
                        color: 0x0672E554,
                    },
                    GradientStop {
                        x: 0.98,
                        y: 1.00,
                        color: 0x8F0F2254,
                    },
                ],
            },
            background_dark: Background::Gradient {
                base: 0x120B18,
                stops: vec![
                    GradientStop {
                        x: 0.00,
                        y: 1.00,
                        color: 0x0672E554,
                    },
                    GradientStop {
                        x: 0.98,
                        y: 1.00,
                        color: 0x8F0F2254,
                    },
                ],
            },
            buttons: Buttons {
                blue: ButtonColors {
                    bg: 0x744AA1,
                    hover: 0x533573,
                    text: 0xE5E5E5,
                    text_dark: 0x000000,
                },
                green: ButtonColors {
                    bg: 0x519CED,
                    hover: 0x0672E5,
                    text: 0x000000,
                    text_dark: 0x000000,
                },
                gray: ButtonColors {
                    bg: 0x525252,
                    hover: 0x404040,
                    text: 0xE5E5E5,
                    text_dark: 0xE5E5E5,
                },
                red: ButtonColors {
                    bg: 0x8F0F22,
                    hover: 0x810E1F,
                    text: 0xE5E5E5,
                    text_dark: 0xE5E5E5,
                },
            },
        },
        ThemeDef {
            id: "crimson",
            name: "Crimson",
            primary: [
                0xF9DCE2, 0xF6D0D8, 0xF4C5CE, 0xEEA2B1, 0xE15C77, 0xD4163C, 0xBF1436, 0x9F112D, 0x7F0D24, 0x680B1D,
                0x530917,
            ],
            secondary: [
                0xE3EDF3, 0xDAE7EF, 0xD1E1EB, 0xB5CEDF, 0x7EAAC7, 0x4685AF, 0x3F789E, 0x356483, 0x2A5069, 0x224156,
                0x1B3445,
            ],
            tertiary: [
                0xF6F4F4, 0xF2F0F0, 0xEFEDEC, 0xE6E2E1, 0xD3CCCB, 0xC0B6B4, 0xADA4A2, 0x908987, 0x736D6C, 0x5E5958,
                0x4B4746,
            ],
            success: [
                0xF6FAEF, 0xF3F8EA, 0xF0F7E5, 0xE6F1D5, 0xD4E7B6, 0xC1DD97, 0xAEC788, 0x91A671, 0x74855B, 0x5F6C4A,
                0x4C563B,
            ],
            warning: [
                0xFBF6E7, 0xFAF3DF, 0xF8F0D7, 0xF4E7BF, 0xECD48E, 0xE4C25E, 0xCDAF55, 0xAB9247, 0x897438, 0x705F2E,
                0x5A4C25,
            ],
            error: [
                0xF8ECEC, 0xF6E5E6, 0xF4DFE0, 0xEDCCCD, 0xE0A5A7, 0xD27F81, 0xBD7274, 0x9E5F61, 0x7E4C4D, 0x673E3F,
                0x523232,
            ],
            surface: [
                0xDFE0E2, 0xD5D5D9, 0xCACBCF, 0xAAABB3, 0x6B6D79, 0x2B2E40, 0x27293A, 0x202330, 0x1A1C26, 0x15171F,
                0x111219,
            ],
            text_light: 0x15171F,
            text_dark: 0xDFE0E2,
            font_base: "Inter",
            font_heading: "system-ui",
            heading_bold: true,
            heading_italic: false,
            button_bold: false,
            radius_base: 24.0,
            radius_container: 24.0,
            background_light: Background::Solid(0xDFE0E2),
            background_dark: Background::Solid(0x15171F),
            buttons: Buttons {
                blue: ButtonColors {
                    bg: 0x7EAAC7,
                    hover: 0x4685AF,
                    text: 0x000000,
                    text_dark: 0x000000,
                },
                green: ButtonColors {
                    bg: 0x00BC7D,
                    hover: 0x009966,
                    text: 0x000000,
                    text_dark: 0x000000,
                },
                gray: ButtonColors {
                    bg: 0xC0B6B4,
                    hover: 0xADA4A2,
                    text: 0x000000,
                    text_dark: 0x000000,
                },
                red: ButtonColors {
                    bg: 0xD27F81,
                    hover: 0xBD7274,
                    text: 0x000000,
                    text_dark: 0x000000,
                },
            },
        },
    ]
}

/// The theme with this id, or the default one.
pub fn theme(id: &str) -> ThemeDef {
    let all = themes();
    all.iter()
        .find(|t| t.id == id)
        .or_else(|| all.iter().find(|t| t.id == DEFAULT_THEME))
        .cloned()
        .expect("default theme defined")
}

#[cfg(test)]
mod tests {
    use super::*;

    // ids and names as listed in the Themes tab
    const TAB: [(&str, &str); 16] = [
        ("gleamingsky", "Gleaming Sky"),
        ("dashy", "888"),
        ("deceiver", "Deceiver"),
        ("onyx", "Onyx"),
        ("pearl", "Pearl"),
        ("optkkun", "OpenTaiko-Kun"),
        ("legacy", "Legacy"),
        ("wintry", "Wintry"),
        ("modern", "Modern"),
        ("rocket", "Rocket"),
        ("seafoam", "Seafoam"),
        ("vintage", "Vintage"),
        ("sahara", "Sahara"),
        ("hamlindigo", "Hamlindigo"),
        ("nouveau", "Gold Nouveau"),
        ("crimson", "Crimson"),
    ];

    #[test]
    fn sixteen_themes_in_tab_order() {
        let all = themes();
        assert_eq!(all.len(), 16);
        for (t, (id, name)) in all.iter().zip(TAB) {
            assert_eq!((t.id, t.name), (id, name));
        }
    }

    #[test]
    fn ids_are_unique() {
        let all = themes();
        let mut ids: Vec<_> = all.iter().map(|t| t.id).collect();
        ids.sort_unstable();
        ids.dedup();
        assert_eq!(ids.len(), all.len());
    }

    #[test]
    fn default_theme_exists() {
        assert!(themes().iter().any(|t| t.id == DEFAULT_THEME));
        assert_eq!(theme(DEFAULT_THEME).id, DEFAULT_THEME);
    }

    #[test]
    fn unknown_id_falls_back() {
        assert_eq!(theme("nope").id, DEFAULT_THEME);
        assert_eq!(theme("").id, DEFAULT_THEME);
        assert_eq!(theme("onyx").id, "onyx");
    }

    #[test]
    fn shade_indexes() {
        assert_eq!(shade(50), 0);
        assert_eq!(shade(100), 1);
        assert_eq!(shade(500), 5);
        assert_eq!(shade(900), 9);
        assert_eq!(shade(950), 10);
    }

    #[test]
    fn known_colours() {
        let legacy = theme("legacy");
        assert_eq!(legacy.primary[shade(500)], 0x0FBA81);
        assert_eq!(legacy.surface[shade(900)], 0x242C46);
        // default button colours
        assert_eq!(legacy.buttons.gray.bg, 0x4A5565);
        assert_eq!(theme("onyx").buttons.blue.bg, 0xF4F4F5);
    }

    #[test]
    fn gradient_stops_in_range() {
        for t in themes() {
            for bg in [&t.background_light, &t.background_dark] {
                if let Background::Gradient { stops, .. } = bg {
                    assert!(!stops.is_empty(), "{}", t.id);
                    for s in stops {
                        assert!((0.0..=1.0).contains(&s.x) && (0.0..=1.0).contains(&s.y), "{}", t.id);
                    }
                }
            }
        }
    }

    #[test]
    fn hover_differs_from_base() {
        for t in themes() {
            let b = t.buttons;
            for c in [b.blue, b.green, b.gray, b.red] {
                assert_ne!(c.bg, c.hover, "{}", t.id);
            }
        }
    }
}
