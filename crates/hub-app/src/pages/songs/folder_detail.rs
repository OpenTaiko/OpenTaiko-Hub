//! Collection panel.

use std::sync::Arc;

use gpui_kit::{
    AppContext as _, Context, Entity, EventEmitter, FontWeight, Image, InteractiveElement as _, IntoElement, ObjectFit,
    ParentElement as _, Render, StatefulInteractiveElement as _, Styled as _, StyledImage as _, Subscription,
    TestSupportExt as _, Window,
    assets::IconName,
    component::{Disableable as _, Icon, h_flex, v_flex},
    div, img,
    prelude::*,
    px,
};
use hub_model::{format::format_size, library::LibraryFolder};

use super::box_def_editor::{BoxDefEditor, BoxDefEditorEvent, BoxDefProps};
use crate::{
    components::{ButtonKind, card, hub_button},
    i18n::{t, t_args},
    theme::{HubThemeExt as _, Palette},
};

/// What the panel shows of a library folder.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct FolderNode {
    pub label: String,
    pub raw_name: String,
    pub rel_path: String,
    pub installed_count: usize,
    pub total_count: usize,
    pub pending_mb: f64,
    pub on_disk: bool,
    /// soundtrack collection: kept in sync by the Hub, not edited by hand
    pub official: bool,
    pub can_add_folder: bool,
    pub can_add_charts: bool,
}

impl From<&LibraryFolder> for FolderNode {
    fn from(folder: &LibraryFolder) -> Self {
        Self {
            label: folder.label.clone(),
            raw_name: folder.raw_name.clone(),
            rel_path: folder.rel_path.clone(),
            installed_count: folder.installed_count,
            total_count: folder.total_count,
            pending_mb: folder.pending_mb,
            on_disk: folder.on_disk,
            official: folder.official,
            can_add_folder: folder.can_add_folder,
            can_add_charts: folder.can_add_charts,
        }
    }
}

impl FolderNode {
    /// Songs the soundtrack has here that are not on disk.
    pub fn missing(&self) -> usize {
        self.total_count.saturating_sub(self.installed_count)
    }
}

/// What the page tells the panel.
#[derive(Clone, Default)]
pub struct FolderProps {
    pub node: FolderNode,
    /// raw box.def text; None while it loads
    pub box_text: Option<String>,
    pub box_file_exists: bool,
    pub saving: bool,
    /// a download or scan runs: no downloads or deletes
    pub busy: bool,
    /// an archive is dragged over the window
    pub drop_active: bool,
    pub importing: bool,
    /// the scan runs, so an empty folder proves nothing yet
    pub scanning: bool,
    pub jacket: Option<Arc<Image>>,
}

impl PartialEq for FolderProps {
    fn eq(&self, other: &Self) -> bool {
        let same_jacket = match (&self.jacket, &other.jacket) {
            (Some(a), Some(b)) => Arc::ptr_eq(a, b),
            (None, None) => true,
            _ => false,
        };
        same_jacket
            && self.node == other.node
            && self.box_text == other.box_text
            && self.box_file_exists == other.box_file_exists
            && self.saving == other.saving
            && self.busy == other.busy
            && self.drop_active == other.drop_active
            && self.importing == other.importing
            && self.scanning == other.scanning
    }
}

/// What the panel asks of the page; folders by path relative to the shared Songs folder.
#[derive(Clone, Debug, PartialEq)]
pub enum FolderDetailEvent {
    /// write this box.def text into the folder
    SaveBox(String),
    OpenFolder(String),
    /// download what the folder still misses
    GetFolder(String),
    /// ask for the name of a new folder in this one
    NewFolder(String),
    /// confirm, then delete the folder
    Delete(String),
    /// pick chart archives to add here
    PickArchives(String),
    /// pick the folder's image
    PickJacket(String),
}

/// The folder panel.
pub struct FolderDetail {
    props: FolderProps,
    editor: Entity<BoxDefEditor>,
    _subscription: Subscription,
}

impl EventEmitter<FolderDetailEvent> for FolderDetail {}

impl FolderDetail {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let editor = cx.new(|cx| BoxDefEditor::new(window, cx));
        let subscription = cx.subscribe(&editor, |_, _, event: &BoxDefEditorEvent, cx| {
            let BoxDefEditorEvent::Save(text) = event;
            cx.emit(FolderDetailEvent::SaveBox(text.clone()));
        });
        Self {
            props: FolderProps::default(),
            editor,
            _subscription: subscription,
        }
    }

    /// New props; cheap when nothing changed.
    pub fn set_props(&mut self, props: FolderProps, window: &mut Window, cx: &mut Context<Self>) {
        if props == self.props {
            return;
        }
        let editor = BoxDefProps {
            text: props.box_text.clone(),
            file_exists: props.box_file_exists,
            saving: props.saving,
            read_only: props.node.official,
        };
        self.editor.update(cx, |e, cx| e.set_props(editor, window, cx));
        self.props = props;
        cx.notify();
    }

    pub fn props(&self) -> &FolderProps {
        &self.props
    }

    /// The box.def form, for its own state.
    pub fn editor(&self) -> &Entity<BoxDefEditor> {
        &self.editor
    }

    /// Folder settings a new selection would throw away.
    pub fn is_unsaved(&self, cx: &gpui_kit::App) -> bool {
        self.props.node.on_disk && self.editor.read(cx).is_unsaved()
    }

    /// Drops the unsaved folder settings.
    pub fn discard(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.editor.update(cx, |e, cx| e.discard(window, cx));
    }

    fn emit_for(
        &self,
        make: fn(String) -> FolderDetailEvent,
        cx: &mut Context<Self>,
    ) -> impl Fn(&gpui_kit::ClickEvent, &mut Window, &mut gpui_kit::App) + 'static {
        let rel = self.props.node.rel_path.clone();
        cx.listener(move |_, _, _, cx| cx.emit(make(rel.clone())))
    }
}

impl Render for FolderDetail {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let hub = cx.hub_theme();
        let surface = hub.shade(Palette::Surface, 500);
        let primary = hub.shade(Palette::Primary, 500);
        let text = hub.text();
        let heading_font = hub.font_heading();
        let locale = hub_i18n::locale();
        let props = &self.props;
        let node = &props.node;

        let mut counts = t_args(
            "songs.tree.installed_of",
            &[
                ("installed", node.installed_count.into()),
                ("total", node.total_count.into()),
            ],
        )
        .to_string();
        if node.pending_mb > 0. {
            counts.push_str(&format!(" · {}", format_size(node.pending_mb, locale)));
        }
        let head = v_flex()
            .child(
                div()
                    .text_size(px(16.))
                    .font_weight(FontWeight::BOLD)
                    .font_family(heading_font)
                    .child(node.label.clone()),
            )
            .child(
                div()
                    .mt(px(2.))
                    .text_size(px(11.5))
                    .opacity(0.6)
                    .child(node.raw_name.clone()),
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
                    .child(if props.scanning {
                        t("songs.folder.loading")
                    } else {
                        t("songs.folder.not_downloaded")
                    })
                    .test_support(),
            );
            let missing = node.missing();
            if missing > 0 {
                body = body.child(
                    h_flex().child(
                        hub_button("folder-get", ButtonKind::Green, cx)
                            .icon(IconName::Download)
                            .label(format!(
                                "{} {}",
                                t_args("songs.tree.get_n", &[("count", missing.into())]),
                                format_size(node.pending_mb, locale)
                            ))
                            .disabled(props.busy)
                            .on_click(self.emit_for(FolderDetailEvent::GetFolder, cx)),
                    ),
                );
            }
        } else {
            let actions = h_flex()
                .flex_wrap()
                .gap(px(6.))
                .child(
                    hub_button("folder-open", ButtonKind::Blue, cx)
                        .icon(IconName::FolderOpen)
                        .label(t("songs.detail.open_song_folder"))
                        .on_click(self.emit_for(FolderDetailEvent::OpenFolder, cx)),
                )
                .when(node.can_add_folder, |row| {
                    row.child(
                        hub_button("folder-new", ButtonKind::Blue, cx)
                            .icon(IconName::FolderPlus)
                            .label(t("songs.folder.new_subfolder"))
                            .on_click(self.emit_for(FolderDetailEvent::NewFolder, cx)),
                    )
                })
                .when(!node.official, |row| {
                    row.child(
                        hub_button("folder-delete", ButtonKind::Red, cx)
                            .icon(IconName::Trash)
                            .label(t("songs.folder.delete"))
                            .disabled(props.busy)
                            .on_click(self.emit_for(FolderDetailEvent::Delete, cx)),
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
                    .map(|thumb| match &props.jacket {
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
                                hub_button("folder-jacket-pick", ButtonKind::Blue, cx)
                                    .icon(IconName::Upload)
                                    .label(t("songs.box.jacket_pick"))
                                    .on_click(self.emit_for(FolderDetailEvent::PickJacket, cx)),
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
                        if props.drop_active {
                            zone.border_color(primary).bg(primary.opacity(0.12))
                        } else {
                            zone.border_color(surface.opacity(0.45))
                        }
                    })
                    .when(props.importing, |zone| zone.opacity(0.7))
                    .child(
                        Icon::new(IconName::FileArchive)
                            .size(px(21.))
                            .text_color(text.opacity(0.55)),
                    )
                    .child(div().child(if props.importing {
                        t("songs.folder.importing")
                    } else {
                        t("songs.folder.drop_hint")
                    }))
                    .child(
                        hub_button("folder-browse", ButtonKind::Blue, cx)
                            .label(t("songs.folder.browse_zip"))
                            .disabled(props.importing)
                            .on_click(self.emit_for(FolderDetailEvent::PickArchives, cx)),
                    )
                    .test_support();
                body = body.child(zone);
            }

            body = body.child(self.editor.clone());
        }

        card(cx)
            .id("folder-detail")
            .size_full()
            .overflow_y_scroll()
            .child(
                v_flex()
                    .min_h_full()
                    .gap(px(11.))
                    .p(px(14.))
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
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui_kit as gpui;
    use gpui_kit::{TestAppContext, WindowHandle, component::Root, test::TestWindowExt as _};
    use std::{cell::RefCell, rc::Rc};

    fn node(on_disk: bool, official: bool) -> FolderNode {
        FolderNode {
            label: "My charts".into(),
            raw_name: "My charts".into(),
            rel_path: "My charts".into(),
            installed_count: 2,
            total_count: 5,
            pending_mb: 12.,
            on_disk,
            official,
            can_add_folder: true,
            can_add_charts: true,
        }
    }

    type Events = Rc<RefCell<Vec<FolderDetailEvent>>>;

    fn open(cx: &mut TestAppContext, props: FolderProps) -> (WindowHandle<Root>, Entity<FolderDetail>, Events) {
        let (handle, detail) =
            crate::test_support::open_window(cx, |window, cx| cx.new(|cx| FolderDetail::new(window, cx)));
        let events = Events::default();
        let sink = events.clone();
        cx.update(|cx| {
            cx.subscribe(&detail, move |_, event: &FolderDetailEvent, _| {
                sink.borrow_mut().push(event.clone());
            })
            .detach();
        });
        cx.update_window(handle.into(), |_, window, cx| {
            detail.update(cx, |d, cx| d.set_props(props, window, cx));
            window.render_frame(cx);
        })
        .unwrap();
        (handle, detail, events)
    }

    #[gpui::test]
    fn a_folder_not_on_disk_offers_its_download(cx: &mut TestAppContext) {
        let props = FolderProps {
            node: node(false, true),
            ..Default::default()
        };
        let (handle, _, events) = open(cx, props);
        cx.update_window(handle.into(), |_, window, cx| {
            assert!(window.find("folder-notice").visible());
            assert!(window.try_find("box-editor").is_none());
            assert!(window.try_find("folder-delete").is_none());
            window.click("folder-get", cx);
        })
        .unwrap();
        cx.run_until_parked();
        assert_eq!(
            events.borrow().as_slice(),
            [FolderDetailEvent::GetFolder("My charts".into())]
        );
    }

    #[gpui::test]
    fn an_own_folder_shows_its_actions_and_form(cx: &mut TestAppContext) {
        let props = FolderProps {
            node: node(true, false),
            box_text: Some("#TITLE:My charts\n".into()),
            box_file_exists: true,
            ..Default::default()
        };
        let (handle, detail, events) = open(cx, props);
        cx.update_window(handle.into(), |_, window, cx| {
            for id in [
                "folder-open",
                "folder-new",
                "folder-delete",
                "folder-jacket",
                "folder-drop",
                "box-editor",
            ] {
                assert!(window.find(id).visible(), "{id}");
            }
            window.click("folder-delete", cx);
            window.click("folder-browse", cx);
        })
        .unwrap();
        cx.run_until_parked();
        assert_eq!(
            events.borrow().as_slice(),
            [
                FolderDetailEvent::Delete("My charts".into()),
                FolderDetailEvent::PickArchives("My charts".into())
            ]
        );

        // an edit is unsaved until the page writes it back
        let editor = detail.read_with(cx, |d, _| d.editor().clone());
        editor.update(cx, |e, cx| e.set("#GENRE", "Pop", cx));
        assert!(detail.read_with(cx, |d, cx| d.is_unsaved(cx)));
        cx.update_window(handle.into(), |_, window, cx| {
            detail.update(cx, |d, cx| d.discard(window, cx));
        })
        .unwrap();
        assert!(!detail.read_with(cx, |d, cx| d.is_unsaved(cx)));
    }

    #[gpui::test]
    fn an_official_folder_is_read_only(cx: &mut TestAppContext) {
        let props = FolderProps {
            node: node(true, true),
            box_text: Some("#TITLE:Pop\n".into()),
            box_file_exists: true,
            ..Default::default()
        };
        let (handle, detail, _) = open(cx, props);
        cx.update_window(handle.into(), |_, window, _| {
            assert!(window.try_find("folder-delete").is_none());
            assert!(window.try_find("folder-jacket").is_none());
            assert!(window.try_find("box-save").is_none());
        })
        .unwrap();
        let editor = detail.read_with(cx, |d, _| d.editor().clone());
        editor.update(cx, |e, cx| e.set("#GENRE", "Rock", cx));
        assert!(!detail.read_with(cx, |d, cx| d.is_unsaved(cx)));
    }
}
