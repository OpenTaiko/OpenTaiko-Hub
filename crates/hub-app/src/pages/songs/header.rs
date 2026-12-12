//! Library header and the banners above it.

use gpui_kit::{
    AnyElement, Context, FontWeight, InteractiveElement as _, IntoElement as _, ParentElement as _,
    StatefulInteractiveElement as _, Styled as _, TestSupportExt as _,
    assets::IconName,
    component::{Disableable as _, Icon, Sizable as _, h_flex, input::Input, spinner::Spinner, v_flex},
    div,
    prelude::*,
    px,
};
use hub_model::{format::format_size, library::Scope};

use super::{SongsPage, rows::ld};
use crate::{
    components::{ButtonKind, card, h2, h3, hub_button},
    i18n::{t, t_args},
    theme::{HubThemeExt as _, Palette, rgb},
};

const SCOPES: [(Scope, &str, &str); 3] = [
    (Scope::All, "songs.scope.all", "songs-scope-all"),
    (Scope::Installed, "songs.scope.installed", "songs-scope-installed"),
    (Scope::Updates, "songs.scope.updates", "songs-scope-updates"),
];

fn spinner() -> impl gpui_kit::IntoElement {
    Spinner::new().icon(IconName::LoaderCircle).with_size(px(14.))
}

impl SongsPage {
    /// Catalog failure, duplicate folders and songs to migrate.
    pub(super) fn render_banners(&mut self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let mut out = Vec::new();
        let banner = |cx: &Context<Self>| card(cx).p_3().flex().flex_row().flex_wrap().items_center().gap_3();
        if self.catalog_failed {
            out.push(
                banner(cx)
                    .id("songs-catalog-failed")
                    .child(Icon::new(IconName::TriangleAlert).text_color(rgb(0xef4444)))
                    .child(
                        div()
                            .flex_1()
                            .font_weight(FontWeight::BOLD)
                            .child(t("common.fetch_error")),
                    )
                    .child(
                        hub_button("songs-catalog-retry", ButtonKind::Blue, cx)
                            .icon(IconName::RefreshCw)
                            .label(t("common.retry"))
                            .on_click(cx.listener(|this, _, _, cx| this.load_catalog(false, cx))),
                    )
                    .into_any_element(),
            );
        }
        for (ix, candidate) in self.duplicate_candidates.iter().enumerate() {
            let id = candidate.instance.id.clone();
            let dismiss = id.clone();
            let names = candidate
                .folders
                .iter()
                .map(|f| f.rel_path.as_str())
                .collect::<Vec<_>>()
                .join(", ");
            out.push(
                banner(cx)
                    .id(("songs-duplicates", ix))
                    .child(Icon::new(IconName::Copy).text_color(rgb(0xeab308)))
                    .child(
                        v_flex()
                            .flex_1()
                            .child(t_args(
                                "songs.duplicates.banner",
                                &[
                                    ("count", (candidate.folders.len() as f64).into()),
                                    ("instance", candidate.instance.name.as_str().into()),
                                ],
                            ))
                            .child(div().text_sm().opacity(0.7).child(names)),
                    )
                    .child(
                        hub_button(("songs-duplicates-clean", ix), ButtonKind::Green, cx)
                            .icon(IconName::BrushCleaning)
                            .label(t("songs.duplicates.button"))
                            .disabled(self.duplicate_busy)
                            .on_click(cx.listener(move |this, _, _, cx| this.clean_duplicates(id.clone(), cx))),
                    )
                    .child(
                        hub_button(("songs-duplicates-later", ix), ButtonKind::Gray, cx)
                            .label(t("songs.migrate.later"))
                            .on_click(cx.listener(move |this, _, _, cx| this.dismiss_duplicates(&dismiss, cx))),
                    )
                    .into_any_element(),
            );
        }
        let migrate_disabled = self.scanning || self.bulk_busy || self.song_busy() || self.migration_open;
        for (ix, candidate) in self.migration_candidates.iter().enumerate() {
            let id = candidate.instance.id.clone();
            let dismiss = id.clone();
            out.push(
                banner(cx)
                    .id(("songs-migrate", ix))
                    .child(Icon::new(IconName::Package))
                    .child(div().flex_1().child(t_args(
                        "songs.migrate.banner",
                        &[
                            ("count", (candidate.count as f64).into()),
                            ("instance", candidate.instance.name.as_str().into()),
                        ],
                    )))
                    .child(
                        hub_button(("songs-migrate-open", ix), ButtonKind::Green, cx)
                            .icon(IconName::ArrowRightLeft)
                            .label(t("songs.migrate.button"))
                            .disabled(migrate_disabled)
                            .on_click(cx.listener(move |this, _, window, cx| this.open_migration(&id, window, cx))),
                    )
                    .child(
                        hub_button(("songs-migrate-later", ix), ButtonKind::Gray, cx)
                            .label(t("songs.migrate.later"))
                            .on_click(cx.listener(move |this, _, _, cx| this.dismiss_migration(&dismiss, cx))),
                    )
                    .into_any_element(),
            );
        }
        out
    }

    /// Title row and search.
    pub(super) fn render_header(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let hub = cx.hub_theme().clone();
        let locale = hub_i18n::locale();
        let installed = self.library.installed_count;
        let total = self.library.total_count;
        let outdated = self.library.outdated_count;
        let missing = total.saturating_sub(installed);
        let percent = if total == 0 {
            0
        } else {
            (installed as f64 / total as f64 * 100.).round() as u32
        };
        let busy = self.bulk_busy || self.song_busy();

        let path_chip = super::songs_base(cx).ok().map(|path| {
            let shown = path.display().to_string();
            h_flex()
                .id("songs-library-path")
                .max_w_full()
                .gap_1()
                .items_center()
                .px_2()
                .py(px(2.))
                .rounded_full()
                .border_1()
                .border_color(hub.shade(Palette::Surface, 500).opacity(0.35))
                .text_size(px(11.5))
                .cursor_pointer()
                .opacity(0.9)
                .hover(|s| s.opacity(1.))
                .child(Icon::new(IconName::FolderOpen).size(px(12.)))
                .child(div().min_w_0().truncate().child(shown))
                .on_click(cx.listener(|this, _, _, cx| this.open_songs_folder(cx)))
        });

        let mut tools = h_flex().flex_none().gap(px(6.)).flex_wrap().child(
            hub_button("songs-reload", ButtonKind::Blue, cx)
                .icon(IconName::RefreshCw)
                .label(t("common.reload"))
                .disabled(self.scanning)
                .on_click(cx.listener(|this, _, _, cx| this.crawl_songs(cx))),
        );
        if missing > 0 || outdated > 0 {
            tools = tools.child(
                hub_button("songs-get-all", ButtonKind::Green, cx)
                    .icon(IconName::Download)
                    .label(format!(
                        "{} {}",
                        t_args(
                            "songs.library.get_everything",
                            &[("count", ((missing + outdated) as f64).into())]
                        ),
                        format_size(self.library.pending_mb, locale)
                    ))
                    .disabled(busy || self.scanning)
                    .on_click(cx.listener(|this, _, _, cx| this.download_folder("", cx))),
            );
        }

        let status: AnyElement = if self.scanning {
            h_flex()
                .gap_2()
                .items_center()
                .child(spinner())
                .child(t_args(
                    "songs.scan.progress",
                    &[("count", (self.scan_found as f64).into())],
                ))
                .into_any_element()
        } else if let Some(bulk) = &self.bulk_status {
            let text = if bulk.finishing {
                t_args("bulk.finishing", &[("count", (bulk.done as f64).into())])
            } else {
                t_args(
                    "bulk.status",
                    &[
                        ("done", (bulk.done as f64).into()),
                        ("total", (bulk.total as f64).into()),
                        ("size", format_size(bulk.mb_left, locale).into()),
                    ],
                )
            };
            let cancelling = self.bulk_cancel_requested;
            let mut cancel = hub_button("songs-bulk-cancel", ButtonKind::Gray, cx)
                .label(if cancelling {
                    t("jobs.cancelling")
                } else {
                    t("common.cancel")
                })
                .disabled(cancelling)
                .ml_2()
                .on_click(cx.listener(|this, _, _, cx| this.cancel_bulk(cx)));
            cancel = if cancelling {
                cancel.loading(true)
            } else {
                cancel.icon(IconName::Close)
            };
            h_flex()
                .gap_2()
                .items_center()
                .flex_wrap()
                .child(spinner())
                .child(text)
                .child(cancel)
                .into_any_element()
        } else {
            h_flex()
                .gap_1()
                .items_center()
                .flex_wrap()
                .child(
                    div()
                        .font_weight(FontWeight::BOLD)
                        .mr(px(3.))
                        .child(format!("{percent}%")),
                )
                .child(t_args(
                    "songs.library.summary",
                    &[
                        ("installed", (installed as f64).into()),
                        ("total", (total as f64).into()),
                    ],
                ))
                .when(outdated > 0, |this| {
                    this.child(
                        div()
                            .font_weight(FontWeight::BOLD)
                            .text_color(ld(0xa1560a, 0xffc46b, cx))
                            .child(format!(
                                "· {}",
                                t_args("songs.library.updates_waiting", &[("count", (outdated as f64).into())])
                            )),
                    )
                })
                .into_any_element()
        };

        let primary_900 = hub.shade(Palette::Primary, 900);
        let mut scopes = h_flex()
            .flex_none()
            .gap(px(2.))
            .p(px(2.))
            .rounded(px(8.))
            .bg(hub.shade(Palette::Surface, 500).opacity(0.18));
        for (scope, key, id) in SCOPES {
            let selected = self.scope == scope;
            scopes = scopes.child(
                h_flex()
                    .id(id)
                    .items_center()
                    .gap(px(5.))
                    .px(px(11.))
                    .py(px(4.))
                    .rounded(px(6.))
                    .text_size(px(12.5))
                    .font_weight(FontWeight::BOLD)
                    .cursor_pointer()
                    .map(|this| {
                        if selected {
                            this.bg(primary_900).text_color(rgb(0xffffff))
                        } else {
                            this.opacity(0.7).hover(|s| s.opacity(1.))
                        }
                    })
                    .child(t(key))
                    .when(scope == Scope::Updates && outdated > 0, |this| {
                        this.child(
                            div()
                                .px(px(5.))
                                .rounded_full()
                                .text_size(px(10.5))
                                .bg(gpui_kit::white().opacity(0.22))
                                .child(outdated.to_string()),
                        )
                    })
                    .on_click(cx.listener(move |this, _, _, cx| this.set_scope(scope, cx)))
                    .test_support(),
            );
        }

        let search = div().flex_1().min_w(px(192.)).child(
            Input::new(&self.search_input).small().cleanable(true).prefix(
                Icon::new(IconName::Search)
                    .size(px(13.))
                    .text_color(hub.text().opacity(0.5)),
            ),
        );

        card(cx)
            .id("songs-header")
            .flex_none()
            .flex()
            .flex_col()
            .gap(px(10.))
            .px(px(14.))
            .py(px(12.))
            .child(
                h_flex()
                    .items_start()
                    .gap_4()
                    .flex_wrap()
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .child(h2(t("songs.library.title"), cx).mb(px(3.)))
                            .children(path_chip),
                    )
                    .child(tools),
            )
            .child(div().text_size(px(14.4)).child(status))
            .child(
                h_flex()
                    .items_center()
                    .gap(px(10.))
                    .flex_wrap()
                    .child(scopes)
                    .child(search),
            )
            .into_any_element()
    }

    /// The start card of an empty library, or the list of collections and songs.
    pub(super) fn render_collections(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let hub = cx.hub_theme().clone();
        let container = v_flex()
            .id("songs-collections")
            .flex_1()
            .h_full()
            .min_w_0()
            .p_2()
            .rounded(hub.radius_container())
            .bg(hub.pair(Palette::Surface, 100, 800));

        if self.library_empty() {
            let locale = hub_i18n::locale();
            let blocked = self.bulk_busy || self.song_busy() || self.scanning;
            return container
                .child(
                    card(cx)
                        .id("songs-start")
                        .p_5()
                        .flex()
                        .flex_col()
                        .gap(px(10.))
                        .items_start()
                        .child(h3(t("songs.start.title"), cx))
                        .child(div().child(t("songs.start.body")))
                        .child(
                            h_flex()
                                .gap_2()
                                .flex_wrap()
                                .child(
                                    hub_button("songs-start-get", ButtonKind::Green, cx)
                                        .icon(IconName::Download)
                                        .label(format!(
                                            "{} {}",
                                            t_args(
                                                "songs.library.get_everything",
                                                &[("count", (self.library.total_count as f64).into())]
                                            ),
                                            format_size(self.library.pending_mb, locale)
                                        ))
                                        .disabled(blocked)
                                        .on_click(cx.listener(|this, _, _, cx| this.download_folder("", cx))),
                                )
                                .child(
                                    hub_button("songs-start-open", ButtonKind::Blue, cx)
                                        .icon(IconName::FolderOpen)
                                        .label(t("songs.button.open_folder"))
                                        .on_click(cx.listener(|this, _, _, cx| this.open_songs_folder(cx))),
                                )
                                .child(
                                    hub_button("songs-start-new", ButtonKind::Blue, cx)
                                        .icon(IconName::FolderPlus)
                                        .label(t("songs.folder.new_folder"))
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.new_folder(String::new(), window, cx)
                                        })),
                                ),
                        )
                        .test_support(),
                )
                .into_any_element();
        }

        if self.view.is_none() {
            let message: AnyElement = if !self.search.trim().is_empty() {
                div().child(t("songs.tree.no_match")).into_any_element()
            } else if self.scope == Scope::Updates {
                h_flex()
                    .gap_2()
                    .items_center()
                    .child(Icon::new(IconName::Check))
                    .child(t("songs.tree.all_updated"))
                    .into_any_element()
            } else if self.scope == Scope::Installed {
                div().child(t("songs.tree.none_installed")).into_any_element()
            } else {
                div().child(t("songs.tree.nothing_here")).into_any_element()
            };
            return container
                .child(
                    div()
                        .id("songs-nomatch")
                        .opacity(0.7)
                        .px_2()
                        .py_4()
                        .child(message)
                        .test_support(),
                )
                .into_any_element();
        }

        let ctx = std::rc::Rc::new(super::rows::RowCtx {
            page: cx.entity().downgrade(),
            selected_key: self.selected_key.clone(),
            selected_folder: self.selected_folder.clone(),
            progress: self.progress.clone(),
            disabled: self.rows_disabled(),
            bulk_disabled: self.bulk_disabled(),
            art: self
                .art
                .items
                .iter()
                .filter_map(|(url, state)| match state {
                    super::art::ArtState::Ready(image) => Some((url.clone(), image.clone())),
                    _ => None,
                })
                .collect(),
            locale: hub_i18n::locale(),
        });
        let rows = self.rows.clone();
        container
            .child(
                gpui_kit::list(self.list.clone(), move |ix, _window, cx| match rows.get(ix) {
                    Some(row) => ctx.render(row, ix, cx),
                    None => div().into_any_element(),
                })
                .size_full(),
            )
            .into_any_element()
    }
}
