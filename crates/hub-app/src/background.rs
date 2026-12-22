//! Page background: the theme's gradient, drawn small and stretched over the page.

use std::f32::consts::SQRT_2;

use gpui_kit::{
    Div, ObjectFit, RenderImage, Styled as _, StyledImage as _, checkerboard, div, img, prelude::*, relative,
};
use hub_model::themes::{Background, GradientStop};
use image::{Frame, RgbaImage};

use crate::theme::{HubTheme, rgb, rgba};

/// Texels over the page; one more on each side is cut off, so its edges blend with their own colour.
const COLS: u32 = 256;
const ROWS: u32 = 160;

/// The background layer, as large as its parent; `scale` is the window's scale factor.
pub fn page_background(hub: &HubTheme, scale: f32) -> Div {
    let layer = div().absolute().top_0().left_0().size_full().overflow_hidden();
    match hub.page_background() {
        Background::Solid(color) => layer.bg(rgb(*color)),
        Background::Checker { base, color } => layer
            .bg(rgb(*base))
            // sized in device pixels
            .child(div().size_full().bg(checkerboard(rgba(*color), 4. * scale))),
        Background::Gradient { .. } | Background::Linear { .. } => {
            let (cols, rows) = (COLS as f32, ROWS as f32);
            layer.child(
                img(hub.backdrop())
                    .absolute()
                    .left(relative(-1. / cols))
                    .top(relative(-1. / rows))
                    .w(relative((cols + 2.) / cols))
                    .h(relative((rows + 2.) / rows))
                    .object_fit(ObjectFit::Fill),
            )
        }
    }
}

/// `background` as a picture for [`page_background`].
pub fn render(background: &Background) -> RenderImage {
    let mut image = RgbaImage::new(COLS + 2, ROWS + 2);
    for (col, row, pixel) in image.enumerate_pixels_mut() {
        let [r, g, b] = color_at(
            background,
            (col as f32 - 0.5) / COLS as f32,
            (row as f32 - 0.5) / ROWS as f32,
        );
        let noise = dither(col, row);
        let level = |value: f32| (value + noise) as u8;
        // gpui reads bgra
        pixel.0 = [level(b), level(g), level(r), 255];
    }
    RenderImage::new(vec![Frame::new(image)])
}

/// 0 to 1, spread evenly: added before the fraction is cut, it hides bands.
fn dither(col: u32, row: u32) -> f32 {
    // last steps of murmur3
    let mut hash = col << 16 | row;
    hash = (hash ^ hash >> 16).wrapping_mul(0x85EB_CA6B);
    hash = (hash ^ hash >> 13).wrapping_mul(0xC2B2_AE35);
    (hash >> 16) as f32 / 65536.
}

fn channels(color: u32) -> [f32; 3] {
    [16, 8, 0].map(|shift| ((color >> shift) & 0xFF) as f32)
}

/// Red, green and blue (0 to 255) at a place of the page, 0 to 1 each way.
fn color_at(background: &Background, x: f32, y: f32) -> [f32; 3] {
    match background {
        Background::Solid(color) | Background::Checker { base: color, .. } => channels(*color),
        Background::Linear { top, bottom } => mix(channels(*top), channels(*bottom), y.clamp(0., 1.)),
        Background::Gradient { base, stops } => stops.iter().rev().fold(channels(*base), |under, stop| {
            mix(under, channels(stop.color >> 8), opacity(stop, x, y))
        }),
    }
}

fn mix(from: [f32; 3], to: [f32; 3], part: f32) -> [f32; 3] {
    std::array::from_fn(|i| from[i] + (to[i] - from[i]) * part)
}

/// Opacity of a css `radial-gradient(at x y, color 0px, transparent fade)`.
// an ellipse through the farthest corner, in the page's proportions
fn opacity(stop: &GradientStop, x: f32, y: f32) -> f32 {
    let across = (x - stop.x) / (SQRT_2 * stop.x.max(1. - stop.x));
    let down = (y - stop.y) / (SQRT_2 * stop.y.max(1. - stop.y));
    let alpha = (stop.color & 0xFF) as f32 / 255.;
    alpha * (1. - (across * across + down * down).sqrt() / stop.fade).max(0.)
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui_kit as gpui;
    use gpui_kit::TestAppContext;
    use hub_model::themes::themes;

    /// The colour the css gives a `w` by `h` page, from the css definitions in pixels.
    fn css(background: &Background, x: f64, y: f64, w: f64, h: f64) -> [f64; 3] {
        let bytes = |color: u32| color.to_be_bytes().map(f64::from);
        match background {
            Background::Linear { top, bottom } => {
                let ([_, r0, g0, b0], [_, r1, g1, b1]) = (bytes(*top), bytes(*bottom));
                let t = y / h;
                [r0 * (1. - t) + r1 * t, g0 * (1. - t) + g1 * t, b0 * (1. - t) + b1 * t]
            }
            Background::Gradient { base, stops } => {
                let [_, mut r, mut g, mut b] = bytes(*base);
                for stop in stops.iter().rev() {
                    let (cx, cy) = (f64::from(stop.x) * w, f64::from(stop.y) * h);
                    // same proportions as to the farthest sides, through the farthest corner
                    let (side_x, side_y) = (cx.max(w - cx), cy.max(h - cy));
                    let ratio = side_x / side_y;
                    let radius_x = (side_x.powi(2) + (side_y * ratio).powi(2)).sqrt();
                    let radius_y = radius_x / ratio;
                    let at = (((x - cx) / radius_x).powi(2) + ((y - cy) / radius_y).powi(2)).sqrt();
                    let [sr, sg, sb, sa] = bytes(stop.color);
                    let a = sa / 255. * (1. - (at / f64::from(stop.fade)).min(1.));
                    (r, g, b) = (r * (1. - a) + sr * a, g * (1. - a) + sg * a, b * (1. - a) + sb * a);
                }
                [r, g, b]
            }
            _ => unreachable!("no picture"),
        }
    }

    /// The stretched picture at a place of the page, as a linear sampler reads it.
    fn drawn(image: &RenderImage, x: f64, y: f64) -> [f64; 3] {
        let bytes = image.as_bytes(0).unwrap();
        let (u, v) = (x * f64::from(COLS) + 0.5, y * f64::from(ROWS) + 0.5);
        let (col, row) = (u.floor() as usize, v.floor() as usize);
        let (fu, fv) = (u.fract(), v.fract());
        // bgra
        [2, 1, 0].map(|channel| {
            let texel = |c: usize, r: usize| f64::from(bytes[(r * (COLS as usize + 2) + c) * 4 + channel]);
            (texel(col, row) * (1. - fu) + texel(col + 1, row) * fu) * (1. - fv)
                + (texel(col, row + 1) * (1. - fu) + texel(col + 1, row + 1) * fu) * fv
        })
    }

    fn pictures() -> impl Iterator<Item = (String, Background)> {
        themes()
            .into_iter()
            .flat_map(|t| {
                [
                    (format!("{} light", t.id), t.background_light),
                    (format!("{} dark", t.id), t.background_dark),
                ]
            })
            .filter(|(_, b)| !matches!(b, Background::Solid(_) | Background::Checker { .. }))
    }

    #[test]
    fn every_gradient_follows_the_css() {
        let mut largest = 0f64;
        for (name, background) in pictures() {
            let image = render(&background);
            for (w, h) in [(1200., 700.), (3840., 2160.)] {
                for i in 0..=40 {
                    for j in 0..=40 {
                        let (x, y) = (f64::from(i) / 40., f64::from(j) / 40.);
                        let (want, got) = (css(&background, x * w, y * h, w, h), drawn(&image, x, y));
                        for (want, got) in want.into_iter().zip(got) {
                            let error = (want - got).abs();
                            assert!(error < 2., "{name} at {x} {y}: {want} {got}");
                            largest = largest.max(error);
                        }
                    }
                }
            }
        }
        println!("largest error: {largest:.2} levels");
    }

    // without dither a slow gradient keeps one level over a wide band
    #[test]
    fn dither_keeps_the_levels_in_between() {
        for (name, background) in pictures() {
            let bytes = render(&background);
            let bytes = bytes.as_bytes(0).unwrap();
            const SIDE: u32 = 16;
            for (col, row) in (0..COLS / SIDE).flat_map(|c| (0..ROWS / SIDE).map(move |r| (c * SIDE, r * SIDE))) {
                let (mut want, mut got) = (0., 0.);
                for (c, r) in (0..SIDE).flat_map(|c| (0..SIDE).map(move |r| (col + c, row + r))) {
                    let place = |texel: u32, count: u32| (texel as f32 - 0.5) / count as f32;
                    want += color_at(&background, place(c, COLS), place(r, ROWS))[1];
                    got += f32::from(bytes[((r * (COLS + 2) + c) * 4 + 1) as usize]);
                }
                let error = (want - got).abs() / (SIDE * SIDE) as f32;
                assert!(error < 0.2, "{name} at {col} {row}: off by {error}");
            }
        }
    }

    #[gpui::test]
    fn the_picture_is_made_once_per_theme_and_mode(cx: &mut TestAppContext) {
        let handle = crate::test_support::open_blank(cx);
        let id = |cx: &mut TestAppContext| cx.update(|cx| HubTheme::global(cx).backdrop().id);
        let first = id(cx);
        assert_eq!(id(cx), first);
        // a copy of the theme shares it
        assert_eq!(cx.update(|cx| HubTheme::global(cx).clone().backdrop().id), first);
        cx.update_window(handle.into(), |_, _, cx| {
            crate::theme::apply(crate::theme::theme_def("onyx"), true, cx);
        })
        .unwrap();
        assert_ne!(id(cx), first);
    }
}
