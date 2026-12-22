//! Library header and the banners above it.

use gpui_kit::{
    AnyElement, Context, FontWeight, InteractiveElement as _, IntoElement as _, ParentElement as _, Styled as _,
    TestSupportExt as _,
    assets::IconName,
    component::{Disableable as _, Icon, Sizable as _, button::Button, h_flex, input::Input, v_flex},
    div,
    prelude::*,
    px,
};
use hub_model::{format::format_size, library::Scope};

use super::{
    SongsPage,
    rows::{get_button, ld},
};
use crate::{
    components::{ButtonKind, cancel_button, card, fetch_error, h2, h3, hub_button, icon_button, pressable, spinner},
    i18n::{t, t_args},
    theme::{HubThemeExt as _, Palette, rgb},
};

const SCOPES: [(Scope, &str, &str); 3] = [
    (Scope::All, "songs.scope.all", "songs-scope-all"),
    (Scope::Installed, "songs.scope.installed", "songs-scope-installed"),
    (Scope::Updates, "songs.scope.updates", "songs-scope-updates"),
];

impl SongsPage {
    /// Catalog failure, duplicate folders and songs to migrate.
    pub(super) fn render_banners(&mut self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let mut out = Vec::new();
        let banner = |cx: &Context<Self>| card(cx).p_3().flex().flex_row().flex_wrap().items_center().gap_3();
        if self.catalog_failed {
            out.push(
                card(cx)
                    .id("songs-catalog-failed")
                    .p_3()
                    .child(fetch_error(
                        "songs-catalog-retry",
                        cx.listener(|this, _, _, cx| this.load_catalog(false, cx)),
                        cx,
                    ))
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
                                    ("count", candidate.folders.len().into()),
                                    ("instance", candidate.instance.name.as_str().into()),
                                ],
                            ))
                            .child(div().text_sm().opacity(0.7).child(names)),
                    )
                    .child(
                        icon_button(
                            ("songs-duplicates-clean", ix),
                            ButtonKind::Green,
                            IconName::BrushCleaning,
                            "songs.duplicates.button",
                            cx,
                        )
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
        let migrate_disabled = self.bulk_disabled() || self.migration_open;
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
                            ("count", candidate.count.into()),
                            ("instance", candidate.instance.name.as_str().into()),
                        ],
                    )))
                    .child(
                        icon_button(
                            ("songs-migrate-open", ix),
                            ButtonKind::Green,
                            IconName::ArrowRightLeft,
                            "songs.migrate.button",
                            cx,
                        )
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
        let installed = self.library.installed_count;
        let total = self.library.total_count;
        let outdated = self.library.outdated_count;
        let percent = if total == 0 {
            0
        } else {
            (installed as f64 / total as f64 * 100.).round() as u32
        };

        let path_chip = super::songs_base(cx).ok().map(|path| {
            let chip = h_flex()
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
                .opacity(0.9)
                .hover(|s| s.opacity(1.))
                .focus(|s| s.opacity(1.))
                .child(Icon::new(IconName::FolderOpen).size(px(12.)))
                .child(div().min_w_0().truncate().child(path.display().to_string()));
            pressable(chip, cx.listener(|this, _, _, cx| this.open_songs_folder(cx)), cx)
        });

        let mut tools = h_flex().flex_none().gap(px(6.)).flex_wrap().child(
            icon_button(
                "songs-reload",
                ButtonKind::Blue,
                IconName::RefreshCw,
                "common.reload",
                cx,
            )
            .disabled(self.scanning)
            .on_click(cx.listener(|this, _, _, cx| this.crawl_songs(cx))),
        );
        if total.saturating_sub(installed) + outdated > 0 {
            tools = tools.child(self.get_all_button("songs-get-all", cx));
        }

        let status: AnyElement = if self.scanning {
            h_flex()
                .gap_2()
                .items_center()
                .child(spinner(px(14.), hub.text(), cx))
                .child(t_args("songs.scan.progress", &[("count", self.scan_found.into())]))
                .into_any_element()
        } else if let Some(bulk) = &self.bulk {
            let text = if bulk.finishing {
                t_args("bulk.finishing", &[("count", bulk.done.into())])
            } else {
                t_args(
                    "bulk.status",
                    &[
                        ("done", bulk.done.into()),
                        ("total", bulk.total.into()),
                        ("size", format_size(bulk.mb_left, hub_i18n::locale()).into()),
                    ],
                )
            };
            let cancel = cancel_button("songs-bulk-cancel", bulk.cancelling, cx)
                .ml_2()
                .on_click(cx.listener(|this, _, _, cx| this.cancel_bulk(cx)));
            h_flex()
                .gap_2()
                .items_center()
                .flex_wrap()
                .child(spinner(px(14.), hub.text(), cx))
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
                    &[("installed", installed.into()), ("total", total.into())],
                ))
                .when(outdated > 0, |this| {
                    this.child(
                        div()
                            .font_weight(FontWeight::BOLD)
                            .text_color(ld(0xa1560a, 0xffc46b, cx))
                            .child(format!(
                                "· {}",
                                t_args("songs.library.updates_waiting", &[("count", outdated.into())])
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
            let filter = h_flex()
                .id(id)
                .items_center()
                .gap(px(5.))
                .px(px(11.))
                .py(px(4.))
                .rounded(px(6.))
                .text_size(px(12.5))
                .font_weight(FontWeight::BOLD)
                .map(|this| {
                    if selected {
                        this.bg(primary_900).text_color(rgb(0xffffff))
                    } else {
                        this.opacity(0.7).hover(|s| s.opacity(1.)).focus(|s| s.opacity(1.))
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
                });
            let pick = cx.listener(move |this, _, _, cx| this.set_scope(scope, cx));
            scopes = scopes.child(pressable(filter, pick, cx).test_support());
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

    /// Downloads everything missing or outdated.
    fn get_all_button(&self, id: &'static str, cx: &mut Context<Self>) -> Button {
        let library = &self.library;
        let count = library.total_count.saturating_sub(library.installed_count) + library.outdated_count;
        let label = t_args("songs.library.get_everything", &[("count", count.into())]);
        get_button(id, label, library.pending_mb, cx)
            .disabled(self.bulk_disabled())
            .on_click(cx.listener(|this, _, _, cx| this.download_folder("", cx)))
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
                                .child(self.get_all_button("songs-start-get", cx))
                                .child(
                                    icon_button(
                                        "songs-start-open",
                                        ButtonKind::Blue,
                                        IconName::FolderOpen,
                                        "songs.button.open_folder",
                                        cx,
                                    )
                                    .on_click(cx.listener(|this, _, _, cx| this.open_songs_folder(cx))),
                                )
                                .child(
                                    icon_button(
                                        "songs-start-new",
                                        ButtonKind::Blue,
                                        IconName::FolderPlus,
                                        "songs.folder.new_folder",
                                        cx,
                                    )
                                    .on_click(
                                        cx.listener(|this, _, window, cx| this.new_folder(String::new(), window, cx)),
                                    ),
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

        container
            .on_key_down(cx.listener(Self::on_list_key))
            .child(
                gpui_kit::list(
                    self.list.clone(),
                    cx.processor(|this, ix, window, cx| this.render_row(ix, window, cx)),
                )
                .size_full(),
            )
            .into_any_element()
    }
}
