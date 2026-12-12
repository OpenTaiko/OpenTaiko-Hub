//! Pictures from the soundtrack repository.

use std::{cell::Cell, collections::HashMap, sync::Arc};

use gpui_kit::{App, Image, ImageFormat};
use hub_model::repos::{SOUNDTRACK_REPO, encode_uri_component, raw_url};

/// Song jackets kept; genre art stays for the session.
const JACKETS_KEPT: usize = 32;

/// A picture asked for once.
#[derive(Clone)]
pub enum ArtState {
    Loading,
    Ready(Arc<Image>),
    Missing,
}

/// Remote pictures by URL; each ready one holds an asset claim.
#[derive(Default)]
pub struct ArtCache {
    pub(super) items: HashMap<String, ArtState>,
    // jacket url to last use
    used: HashMap<String, Cell<u64>>,
    clock: Cell<u64>,
}

impl ArtCache {
    /// The picture when it arrived.
    pub fn get(&self, url: &str) -> Option<Arc<Image>> {
        match self.items.get(url) {
            Some(ArtState::Ready(image)) => {
                self.touch(url);
                Some(image.clone())
            }
            _ => None,
        }
    }

    fn touch(&self, url: &str) {
        if let Some(used) = self.used.get(url) {
            self.clock.set(self.clock.get() + 1);
            used.set(self.clock.get());
        }
    }

    /// True when `url` was never asked for; marks it as loading.
    pub fn claim(&mut self, url: &str) -> bool {
        if self.items.contains_key(url) {
            return false;
        }
        self.items.insert(url.to_string(), ArtState::Loading);
        true
    }

    /// Keeps a fetched picture; a jacket (`keep` false) may push out the least used one.
    pub fn store(&mut self, url: String, bytes: Option<Vec<u8>>, keep: bool, cx: &mut App) {
        let state = bytes
            .and_then(|bytes| image_of(bytes).map(Arc::new))
            .map_or(ArtState::Missing, ArtState::Ready);
        if let ArtState::Ready(image) = &state {
            image.claim_asset(cx);
        }
        if let Some(ArtState::Ready(old)) = self.items.insert(url.clone(), state) {
            old.release_asset(cx);
        }
        if keep {
            return;
        }
        self.used.insert(url.clone(), Cell::default());
        self.touch(&url);
        while self.used.len() > JACKETS_KEPT {
            let Some(oldest) = self
                .used
                .iter()
                .min_by_key(|(_, used)| used.get())
                .map(|(url, _)| url.clone())
            else {
                break;
            };
            self.used.remove(&oldest);
            if let Some(ArtState::Ready(image)) = self.items.remove(&oldest) {
                image.release_asset(cx);
            }
        }
    }

    /// Drops every picture and its decoded copy.
    pub fn clear(&mut self, cx: &mut App) {
        self.used.clear();
        for (_, state) in self.items.drain() {
            if let ArtState::Ready(image) = state {
                image.release_asset(cx);
            }
        }
    }
}

/// Puts `image` in `slot`; the old one's decoded copy is freed unless still claimed.
pub fn replace_image(slot: &mut Option<Arc<Image>>, image: Option<Arc<Image>>, cx: &mut App) {
    if let Some(image) = &image {
        image.claim_asset(cx);
    }
    if let Some(old) = std::mem::replace(slot, image) {
        old.release_asset(cx);
    }
}

/// An image from its bytes, by their signature.
pub fn image_of(bytes: Vec<u8>) -> Option<Image> {
    let format = if bytes.starts_with(b"\x89PNG") {
        ImageFormat::Png
    } else if bytes.starts_with(&[0xFF, 0xD8]) {
        ImageFormat::Jpeg
    } else if bytes.len() > 12 && &bytes[..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        ImageFormat::Webp
    } else if bytes.starts_with(b"GIF8") {
        ImageFormat::Gif
    } else if bytes.starts_with(b"BM") {
        ImageFormat::Bmp
    } else {
        return None;
    };
    Some(Image::from_bytes(format, bytes))
}

fn repo_file(path: &str) -> String {
    let encoded: Vec<String> = path.split('/').map(encode_uri_component).collect();
    raw_url(&SOUNDTRACK_REPO, &encoded.join("/"))
}

/// Box art of a genre folder in the repository (`GenreArtUrl`).
pub fn genre_art_url(rel_path: &str) -> Option<String> {
    (!rel_path.is_empty()).then(|| repo_file(&format!("{rel_path}/default.png")))
}

/// A catalog song's jacket (`JacketUrl`).
pub fn jacket_url(jacket_path: Option<&str>) -> Option<String> {
    jacket_path
        .filter(|p| !p.is_empty())
        .map(|p| repo_file(&p.replace('\\', "/")))
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use gpui_kit as gpui;
    use gpui_kit::{AppContext as _, TestAppContext, Window};

    /// A real picture; `seed` makes its bytes, and so its asset, distinct.
    pub(in crate::pages::songs) fn picture(seed: u8) -> Vec<u8> {
        let mut bytes = include_bytes!("../../../assets/images/arrow.png").to_vec();
        bytes.push(seed);
        bytes
    }

    /// Decodes the picture into the asset cache, as drawing it does.
    fn draw(art: &ArtCache, url: &str, window: &mut Window, cx: &mut App) -> Arc<Image> {
        let image = art.get(url).unwrap();
        image.clone().get_render_image(window, cx);
        assert!(image.is_asset_cached(cx));
        image
    }

    #[gpui::test]
    fn the_least_used_jacket_goes_first(cx: &mut TestAppContext) {
        cx.update(|cx| {
            let mut art = ArtCache::default();
            for i in 0..JACKETS_KEPT {
                art.store(format!("j{i}"), Some(picture(i as u8)), false, cx);
            }
            assert!(art.get("j0").is_some());
            art.store("late".into(), None, false, cx);
            assert!(art.get("j0").is_some());
            assert!(art.get("j1").is_none());
            // gone, so asked for again
            assert!(art.claim("j1"));
        });
    }

    #[gpui::test]
    fn pushed_out_jackets_free_their_decoded_copy(cx: &mut TestAppContext) {
        let handle = crate::test_support::open_blank(cx);
        cx.update_window(handle.into(), |_, window, cx| {
            let mut art = ArtCache::default();
            art.store("genre".into(), Some(picture(0)), true, cx);
            let genre = draw(&art, "genre", window, cx);
            art.store("first".into(), Some(picture(1)), false, cx);
            let first = draw(&art, "first", window, cx);
            for i in 0..JACKETS_KEPT {
                art.store(format!("j{i}"), Some(picture(i as u8 + 2)), false, cx);
            }
            assert!(art.get("first").is_none());
            assert!(!first.is_asset_cached(cx));
            assert!(art.get("genre").is_some());
            assert!(genre.is_asset_cached(cx));
            art.clear(cx);
            assert!(!genre.is_asset_cached(cx));
        })
        .unwrap();
    }

    #[gpui::test]
    fn a_shown_picture_stays_until_its_last_holder_lets_go(cx: &mut TestAppContext) {
        let handle = crate::test_support::open_blank(cx);
        cx.update_window(handle.into(), |_, window, cx| {
            let (mut folder, mut song) = (None, None);
            replace_image(&mut folder, image_of(picture(7)).map(Arc::new), cx);
            replace_image(&mut song, image_of(picture(7)).map(Arc::new), cx);
            let shown = folder.clone().unwrap();
            shown.clone().get_render_image(window, cx);
            replace_image(&mut folder, None, cx);
            assert!(shown.is_asset_cached(cx));
            replace_image(&mut song, None, cx);
            assert!(!shown.is_asset_cached(cx));
        })
        .unwrap();
    }

    #[test]
    fn formats_come_from_the_bytes() {
        assert_eq!(image_of(b"\x89PNG....".to_vec()).unwrap().format, ImageFormat::Png);
        assert_eq!(image_of(vec![0xFF, 0xD8, 0xFF]).unwrap().format, ImageFormat::Jpeg);
        assert!(image_of(b"<html>".to_vec()).is_none());
    }

    #[test]
    fn urls_encode_each_part() {
        let url = genre_art_url("01 Pop/Sub #1").unwrap();
        assert!(url.ends_with("/01%20Pop/Sub%20%231/default.png"), "{url}");
        assert_eq!(genre_art_url(""), None);
        assert!(jacket_url(Some("a\\b c.png")).unwrap().ends_with("/a/b%20c.png"));
        assert_eq!(jacket_url(Some("")), None);
    }
}
