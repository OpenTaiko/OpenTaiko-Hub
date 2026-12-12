//! Side panel: one song or the selected folder.

use gpui_kit::{
    AnyElement, Context, FontWeight, InteractiveElement as _, IntoElement as _, ObjectFit, ParentElement as _,
    SharedString, StatefulInteractiveElement as _, Styled as _, StyledImage as _, TestSupportExt as _, Window,
    assets::IconName,
    component::{Disableable as _, Icon, h_flex, scroll::ScrollableElement as _, tooltip::Tooltip, v_flex},
    div, img,
    prelude::*,
    px,
};
use hub_model::{
    format::format_size,
    levels::format_level,
    library::{ALL_COURSES, EntryStatus, LibraryEntry, vault_slots},
    sanitize::safe_url,
    types::{ArtistLinks, Course},
};

use super::{
    SongsPage, art,
    rows::{course_key, ld, mark_color, mini_bar},
};
use crate::{
    components::{ButtonKind, card, h3, hub_button},
    i18n::{t, t_args},
    pages::links::open_external,
    theme::{HubThemeExt as _, Palette, rgb},
};

/// Width of the side panel (20rem).
pub const PANEL_W: f32 = 320.;

/// The artist links in display order; brand names stay untranslated.
const LINKS: [(&str, &str); 6] = [
    ("youtube", "YouTube"),
    ("soundcloud", "SoundCloud"),
    ("spotify", "Spotify"),
    ("bandcamp", "Bandcamp"),
    ("bilibili", "Bilibili"),
    ("other", ""),
];

fn link_of<'a>(artist: &'a ArtistLinks, key: &str) -> Option<&'a str> {
    match key {
        "youtube" => artist.youtube.as_deref(),
        "soundcloud" => artist.soundcloud.as_deref(),
        "spotify" => artist.spotify.as_deref(),
        "bandcamp" => artist.bandcamp.as_deref(),
        "bilibili" => artist.bilibili.as_deref(),
        _ => artist.other.as_deref(),
    }
}

/// Each course with the name it is shown under (a vault chart as the game shows it).
pub fn shown_courses(entry: &LibraryEntry) -> Vec<(Course, Course)> {
    if entry.vault {
        let [ex, exex] = vault_slots(&entry.levels);
        return ex
            .map(|c| (c.course, Course::Oni))
            .into_iter()
            .chain(exex.map(|c| (c.course, Course::Edit)))
            .collect();
    }
    ALL_COURSES
        .into_iter()
        .filter(|c| entry.levels.contains_key(c))
        .map(|c| (c, c))
        .collect()
}

impl SongsPage {
    pub(super) fn render_detail(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        if self.selected_folder_node().is_some() {
            return self.render_folder_detail(window, cx);
        }
        let panel = card(cx)
            .id("songs-detail")
            .flex_none()
            .w(px(PANEL_W))
            .max_h_full()
            .p(px(14.))
            .overflow_y_scrollbar();
        let Some(entry) = self.selected_entry().cloned() else {
            return panel.child(self.render_intro(cx)).into_any_element();
        };
        panel.child(self.render_song(&entry, cx)).into_any_element()
    }

    /// Nothing selected: what the dots mean.
    fn render_intro(&self, cx: &mut Context<Self>) -> AnyElement {
        let legend = [
            (true, EntryStatus::Installed, "songs.detail.help_installed"),
            (false, EntryStatus::Available, "songs.detail.help_available"),
            (true, EntryStatus::Outdated, "songs.detail.help_outdated"),
            (true, EntryStatus::Custom, "songs.detail.help_custom"),
        ];
        v_flex()
            .id("songs-intro")
            .child(h3(t("songs.detail.help_title"), cx))
            .child(v_flex().gap(px(6.)).children(legend.map(|(installed, status, key)| {
                h_flex()
                    .gap_2()
                    .items_center()
                    .text_size(px(12.8))
                    .child(
                        div()
                            .flex_none()
                            .size(px(9.))
                            .rounded_full()
                            .bg(mark_color(installed, status, cx)),
                    )
                    .child(t(key))
            })))
            .child(
                div()
                    .mt(px(10.))
                    .text_size(px(12.5))
                    .opacity(0.7)
                    .child(t("songs.detail.help_hint")),
            )
            .test_support()
            .into_any_element()
    }

    fn render_song(&mut self, entry: &LibraryEntry, cx: &mut Context<Self>) -> AnyElement {
        let hub = cx.hub_theme().clone();
        let locale = hub_i18n::locale();
        let is_dan = entry.levels.contains_key(&Course::Dan);
        let is_tower = entry.levels.contains_key(&Course::Tower);
        let disabled = self.rows_disabled();

        // disk first: an installed chart shows the art the game shows
        let remote_jacket = entry
            .catalog
            .as_ref()
            .and_then(|c| art::jacket_url(c.chart_jacket_file_path.as_deref()));
        if !is_dan
            && !is_tower
            && self.song_jacket.is_none()
            && let Some(url) = remote_jacket.clone()
        {
            self.request_art(url, cx);
        }
        let jacket = if is_dan || is_tower {
            None
        } else {
            self.song_jacket
                .clone()
                .or_else(|| remote_jacket.as_deref().and_then(|url| self.art.get(url)))
        };

        let mut head = h_flex().gap(px(11.)).items_start().min_w_0();
        if !is_dan && !is_tower {
            let custom = entry.status == EntryStatus::Custom;
            let rel = entry.rel_path.clone();
            head = head.child(
                div()
                    .id("songs-detail-jacket")
                    .group("jacket")
                    .relative()
                    .flex_none()
                    .size(px(80.))
                    .rounded(px(8.))
                    .overflow_hidden()
                    .flex()
                    .items_center()
                    .justify_center()
                    .bg(hub.shade(Palette::Surface, 500).opacity(0.22))
                    .map(|this| match jacket {
                        Some(image) => this.child(img(image).size_full().object_fit(ObjectFit::Cover)),
                        None => this.child(Icon::new(IconName::Music).size(px(22.))),
                    })
                    // own charts only: #PREIMAGE rewrites the .tja, which would strand a
                    // soundtrack chart on Update
                    .when(custom, |this| {
                        this.child(
                            div()
                                .id("songs-detail-set-jacket")
                                .absolute()
                                .right(px(3.))
                                .bottom(px(3.))
                                .size(px(24.))
                                .rounded(px(5.))
                                .flex()
                                .items_center()
                                .justify_center()
                                .cursor_pointer()
                                .bg(gpui_kit::black().opacity(0.55))
                                .text_color(rgb(0xffffff))
                                .invisible()
                                .group_hover("jacket", |s| s.visible())
                                .child(Icon::new(IconName::Camera).size(px(12.)))
                                .tooltip(|window, cx| Tooltip::new(t("songs.detail.set_jacket")).build(window, cx))
                                .on_click(cx.listener(move |this, _, _, cx| this.pick_song_preimage(rel.clone(), cx))),
                        )
                    }),
            );
        }
        let status = match entry.status {
            EntryStatus::Available => format!(
                "{} · {}",
                t("songs.status.not_downloaded"),
                format_size(entry.download_mb, locale)
            ),
            EntryStatus::Outdated => t("songs.status.outdated").to_string(),
            EntryStatus::Custom => t("songs.tree.custom").to_string(),
            EntryStatus::Installed => t("songs.status.up_to_date").to_string(),
        };
        head = head.child(
            v_flex()
                .flex_1()
                .min_w_0()
                .child(
                    div()
                        .text_size(px(16.))
                        .font_weight(FontWeight::BOLD)
                        .font_family(hub.font_heading())
                        .child(entry.label.clone()),
                )
                .when_some(entry.subtitle.clone(), |this, sub| {
                    this.child(div().mt(px(2.)).text_size(px(12.5)).opacity(0.7).child(sub))
                })
                .child(div().mt(px(6.)).text_size(px(12.)).opacity(0.8).child(status)),
        );

        let player = self.render_player();

        let progress = entry
            .catalog
            .as_ref()
            .and_then(|c| self.progress.get(&c.unique_id).copied());
        let mut actions = h_flex().gap(px(6.)).flex_wrap().items_center();
        if let Some(percent) = progress {
            actions = actions.child(div().flex_1().child(mini_bar(percent, 8., cx)));
        } else if let (Some(catalog), EntryStatus::Available | EntryStatus::Outdated) =
            (entry.catalog.clone(), entry.status)
        {
            let outdated = entry.status == EntryStatus::Outdated;
            actions = actions.child(
                hub_button("songs-detail-get", ButtonKind::Green, cx)
                    .icon(if outdated {
                        IconName::RefreshCw
                    } else {
                        IconName::Download
                    })
                    .label(if outdated {
                        t("songs.button.update")
                    } else {
                        t_args(
                            "songs.detail.get_size",
                            &[("size", format_size(entry.download_mb, locale).into())],
                        )
                    })
                    .disabled(disabled)
                    .on_click(cx.listener(move |this, _, _, cx| this.download_song(catalog.clone(), cx))),
            );
        }
        if entry.installed {
            let rel = entry.rel_path.clone();
            actions = actions.child(
                hub_button("songs-detail-folder", ButtonKind::Blue, cx)
                    .icon(IconName::FolderOpen)
                    .label(t("songs.detail.open_song_folder"))
                    .on_click(cx.listener(move |this, _, _, cx| this.open_genre_folder(&rel, cx))),
            );
        }
        if entry.status == EntryStatus::Custom {
            let key = entry.key.clone();
            actions = actions.child(
                hub_button("songs-detail-delete", ButtonKind::Red, cx)
                    .icon(IconName::Trash)
                    .label(t("songs.folder.delete"))
                    .disabled(disabled)
                    .on_click(cx.listener(move |this, _, window, cx| this.delete_song(&key, window, cx))),
            );
        }

        let line = hub.shade(Palette::Surface, 500).opacity(0.18);
        let crown = ld(0xa16207, 0xeab308, cx);
        let vault_text = ld(0x1f5050, 0x5fc8c8, cx);
        let courses: Vec<AnyElement> = shown_courses(entry)
            .into_iter()
            .enumerate()
            .map(|(ix, (course, shown))| {
                let rank = entry
                    .catalog
                    .as_ref()
                    .and_then(|c| self.hof.as_ref()?.rank(&c.unique_id, course));
                let maker = entry
                    .catalog
                    .as_ref()
                    .and_then(|c| c.chart_makers.get(course.name()).cloned())
                    .unwrap_or_default();
                let level = entry.levels.get(&course).copied().unwrap_or_default();
                h_flex()
                    .gap(px(6.))
                    .items_center()
                    .py(px(2.))
                    .border_b_1()
                    .border_color(line)
                    .text_size(px(12.5))
                    .child(
                        div()
                            .flex_none()
                            .w(px(72.))
                            .font_weight(FontWeight::BOLD)
                            .child(t(course_key(shown))),
                    )
                    .child(
                        div()
                            .flex_none()
                            .w(px(40.))
                            .text_right()
                            .when(entry.vault, |this| {
                                this.text_color(vault_text).font_weight(FontWeight::BOLD)
                            })
                            .child(format_level(level)),
                    )
                    .child(div().flex_1().min_w_0().truncate().opacity(0.7).child(maker))
                    .when_some(rank.zip(entry.catalog.clone()), |this, (rank, catalog)| {
                        this.child(
                            h_flex()
                                .id(("songs-detail-crown", ix))
                                .flex_none()
                                .gap_1()
                                .items_center()
                                .cursor_pointer()
                                .text_color(crown)
                                .text_size(px(12.))
                                .font_weight(FontWeight::BOLD)
                                .child(Icon::new(IconName::Crown).size(px(12.)))
                                .child(rank.to_string())
                                .tooltip(|window, cx| Tooltip::new(t("hof.crown")).build(window, cx))
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.open_hof(catalog.clone(), course, window, cx)
                                })),
                        )
                    })
                    .into_any_element()
            })
            .collect();

        let artists: Vec<AnyElement> = entry
            .catalog
            .as_ref()
            .and_then(|c| self.artists.get(&c.unique_id))
            .map(|song| {
                song.artists
                    .iter()
                    .enumerate()
                    .map(|(ix, artist)| {
                        let links = LINKS.iter().filter_map(|(key, label)| {
                            let url = safe_url(link_of(artist, key))?;
                            let label: SharedString = if label.is_empty() {
                                t("songs.detail.website")
                            } else {
                                (*label).into()
                            };
                            Some(
                                h_flex()
                                    .id(SharedString::from(format!("songs-artist-{ix}-{key}")))
                                    .gap(px(3.))
                                    .items_center()
                                    .cursor_pointer()
                                    .text_color(hub.anchor())
                                    .text_size(px(12.))
                                    .child(label)
                                    .child(Icon::new(IconName::ExternalLink).size(px(11.)))
                                    .on_click(move |_, _, cx| open_external(&url, cx)),
                            )
                        });
                        h_flex()
                            .gap_2()
                            .flex_wrap()
                            .items_center()
                            .text_size(px(12.8))
                            .child(div().font_weight(FontWeight::BOLD).child(artist.artist.clone()))
                            .child(h_flex().gap(px(7.)).flex_wrap().children(links))
                            .into_any_element()
                    })
                    .collect()
            })
            .unwrap_or_default();

        v_flex()
            .gap(px(12.))
            .child(head)
            .children(player)
            .child(actions)
            .when(!courses.is_empty(), |this| {
                this.child(v_flex().gap(px(3.)).children(courses))
            })
            .when(!artists.is_empty(), |this| {
                this.child(v_flex().gap(px(6.)).children(artists))
            })
            .child(
                div()
                    .id("songs-detail-path")
                    .text_size(px(11.2))
                    .opacity(0.55)
                    .child(entry.rel_path.clone())
                    .test_support(),
            )
            .into_any_element()
    }
}
