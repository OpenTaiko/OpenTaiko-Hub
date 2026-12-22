//! Panel of the selected folder.

use gpui_kit::{
    AnyElement, App, ClickEvent, Context, FontWeight, InteractiveElement as _, IntoElement as _, ObjectFit,
    ParentElement as _, Styled as _, StyledImage as _, TestSupportExt as _, Window,
    assets::IconName,
    component::{Disableable as _, Icon, h_flex, scroll::ScrollableElement as _, v_flex},
    div, img,
    prelude::*,
    px,
};
use hub_model::{format::format_size, library::LibraryFolder};

use super::{SongsPage, box_def_editor::BoxDefProps, detail::PANEL_W, rows::get_button};
use crate::{
    components::{ButtonKind, card, hub_button, icon_button},
    i18n::{t, t_args},
    theme::{HubThemeExt as _, Palette},
};

/// Click handler that passes the folder's path to `run`.
fn on_folder(
    node: &LibraryFolder,
    run: fn(&mut SongsPage, String, &mut Window, &mut Context<SongsPage>),
    cx: &Context<SongsPage>,
) -> impl Fn(&ClickEvent, &mut Window, &mut App) + 'static {
    let rel = node.rel_path.clone();
    cx.listener(move |this, _, window, cx| run(this, rel.clone(), window, cx))
}

impl SongsPage {
    pub(super) fn render_folder_detail(
        &self,
        node: &LibraryFolder,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let form = BoxDefProps {
            text: self.box_text.clone(),
            file_exists: self.box_file_exists,
            saving: self.saving_box,
            // kept in sync by the Hub
            read_only: node.official,
        };
        self.box_editor
            .update(cx, |editor, cx| editor.set_props(form, window, cx));
        let hub = cx.hub_theme();
        let surface = hub.shade(Palette::Surface, 500);
        let primary = hub.shade(Palette::Primary, 500);
        let text = hub.text();
        // no deletes or downloads
        let busy = self.bulk_disabled();

        let mut counts = t_args(
            "songs.tree.installed_of",
            &[
                ("installed", node.installed_count.into()),
                ("total", node.total_count.into()),
            ],
        )
        .to_string();
        if node.pending_mb > 0. {
            counts.push_str(&format!(" · {}", format_size(node.pending_mb, hub_i18n::locale())));
        }
        let head = v_flex()
            .child(
                div()
                    .text_size(px(16.))
                    .font_weight(FontWeight::BOLD)
                    .font_family(hub.font_heading())
                    .child(node.label.clone()),
            )
            .child(
                div()
                    .mt(px(2.))
                    .text_size(px(11.5))
                    .opacity(0.6)
                    .child(node.name.clone()),
            )
            .child(div().mt(px(5.)).text_size(px(12.5)).opacity(0.85).child(counts));

        let mut body = v_flex().gap(px(11.));
        if !node.on_disk {
            body = body.child(
                div()
                    .id("folder-notice")
                    .text_size(px(13.5))
                    .px(px(11.))
                    .py(px(10.))
                    .rounded(px(6.))
                    .bg(surface.opacity(0.15))
                    .child(if self.scanning {
                        t("songs.folder.loading")
                    } else {
                        t("songs.folder.not_downloaded")
                    })
                    .test_support(),
            );
            let missing = node.total_count.saturating_sub(node.installed_count);
            if missing > 0 {
                body = body.child(
                    h_flex().child(
                        get_button(
                            "folder-get",
                            t_args("songs.tree.get_n", &[("count", missing.into())]),
                            node.pending_mb,
                            cx,
                        )
                        .disabled(busy)
                        .on_click(on_folder(
                            node,
                            |this, rel, _, cx| this.download_folder(&rel, cx),
                            cx,
                        )),
                    ),
                );
            }
        } else {
            let actions = h_flex()
                .flex_wrap()
                .gap(px(6.))
                .child(
                    icon_button(
                        "folder-open",
                        ButtonKind::Blue,
                        IconName::FolderOpen,
                        "songs.detail.open_song_folder",
                        cx,
                    )
                    .on_click(on_folder(
                        node,
                        |this, rel, _, cx| this.open_genre_folder(&rel, cx),
                        cx,
                    )),
                )
                .when(node.can_add_folder, |row| {
                    row.child(
                        icon_button(
                            "folder-new",
                            ButtonKind::Blue,
                            IconName::FolderPlus,
                            "songs.folder.new_subfolder",
                            cx,
                        )
                        .on_click(on_folder(node, Self::new_folder, cx)),
                    )
                })
                .when(!node.official, |row| {
                    row.child(
                        icon_button(
                            "folder-delete",
                            ButtonKind::Red,
                            IconName::Trash,
                            "songs.folder.delete",
                            cx,
                        )
                        .disabled(busy)
                        .on_click(on_folder(
                            node,
                            |this, rel, window, cx| this.delete_folder(&rel, window, cx),
                            cx,
                        )),
                    )
                });
            body = body.child(actions);

            if !node.official {
                let thumb = div()
                    .id("folder-jacket")
                    .flex_none()
                    .size(px(64.))
                    .rounded(px(6.))
                    .overflow_hidden()
                    .flex()
                    .items_center()
                    .justify_center()
                    .bg(surface.opacity(0.2))
                    .map(|thumb| match &self.folder_jacket {
                        Some(image) => thumb.child(
                            img(image.clone())
                                .size_full()
                                .object_fit(ObjectFit::Cover)
                                .with_fallback(|| div().into_any_element()),
                        ),
                        None => thumb.child(Icon::new(IconName::Image).size(px(20.)).text_color(text.opacity(0.6))),
                    })
                    .test_support();
                body = body.child(
                    h_flex().gap(px(10.)).items_start().child(thumb).child(
                        v_flex()
                            .gap(px(4.))
                            .items_start()
                            .min_w_0()
                            .child(
                                div()
                                    .text_size(px(13.))
                                    .font_weight(FontWeight::BOLD)
                                    .child(t("songs.box.jacket")),
                            )
                            .child(div().text_size(px(12.)).opacity(0.7).child(t("songs.box.jacket_hint")))
                            .child(
                                icon_button(
                                    "folder-jacket-pick",
                                    ButtonKind::Blue,
                                    IconName::Upload,
                                    "songs.box.jacket_pick",
                                    cx,
                                )
                                .on_click(on_folder(node, Self::pick_jacket, cx)),
                            ),
                    ),
                );
            }

            if node.can_add_charts {
                let zone = v_flex()
                    .id("folder-drop")
                    .items_center()
                    .gap(px(6.))
                    .px(px(11.))
                    .py(px(14.))
                    .border_2()
                    .border_dashed()
                    .rounded(px(8.))
                    .text_size(px(12.5))
                    .text_center()
                    .map(|zone| {
                        if self.drop_active {
                            zone.border_color(primary).bg(primary.opacity(0.12))
                        } else {
                            zone.border_color(surface.opacity(0.45))
                        }
                    })
                    .when(self.importing, |zone| zone.opacity(0.7))
                    .child(
                        Icon::new(IconName::FileArchive)
                            .size(px(21.))
                            .text_color(text.opacity(0.55)),
                    )
                    .child(div().child(if self.importing {
                        t("songs.folder.importing")
                    } else {
                        t("songs.folder.drop_hint")
                    }))
                    .child(
                        hub_button("folder-browse", ButtonKind::Blue, cx)
                            .label(t("songs.folder.browse_zip"))
                            .disabled(self.importing)
                            .on_click(on_folder(node, Self::pick_archives, cx)),
                    )
                    .test_support();
                body = body.child(zone);
            }

            body = body.child(self.box_editor.clone());
        }

        card(cx)
            .id("folder-detail")
            .flex_none()
            .w(px(PANEL_W))
            .h_full()
            .overflow_hidden()
            .child(
                v_flex()
                    .gap(px(11.))
                    .p(px(14.))
                    .overflow_y_scrollbar()
                    .child(head)
                    .child(body)
                    .child(
                        div()
                            .mt_auto()
                            .text_size(px(11.))
                            .opacity(0.55)
                            .child(node.rel_path.clone()),
                    ),
            )
            .test_support()
            .into_any_element()
    }
}
