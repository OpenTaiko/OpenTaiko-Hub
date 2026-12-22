//! Information tab: changelogs, troubleshooting and credits.

use gpui_kit::{
    AnyElement, Context, FontWeight, InteractiveElement as _, IntoElement, ParentElement as _, Render, SharedString,
    StatefulInteractiveElement as _, Styled as _, Task, TestSupportExt as _, Window,
    assets::IconName,
    component::{Icon, h_flex, scroll::ScrollableElement as _, text::TextView, v_flex},
    div,
    prelude::*,
    px,
};
use hub_model::repos::{GAME_REPO, HUB_REPO, page_url, raw_url};

use crate::{
    browser::{open_folder, open_url},
    components::{ButtonKind, TabItem, card, divider, external_link, h1, h2, icon_button, pressable, tab_bar},
    i18n::{t, t_args},
    runtime,
    state::backend,
    theme::HubThemeExt as _,
};

const DISCORD_URL: &str = "https://discord.gg/5xfpGuwASU";

/// Tabs, in bar order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Section {
    GameChangelog,
    HubChangelog,
    Troubleshooting,
    Credits,
}

impl Section {
    const ALL: [Section; 4] = [
        Section::GameChangelog,
        Section::HubChangelog,
        Section::Troubleshooting,
        Section::Credits,
    ];

    fn label_key(self) -> &'static str {
        match self {
            Section::GameChangelog => "info.tab.changelog_game",
            Section::HubChangelog => "info.tab.changelog_hub",
            Section::Troubleshooting => "info.tab.troubleshooting",
            Section::Credits => "info.tab.credits",
        }
    }

    fn doc(self) -> Option<Doc> {
        match self {
            Section::GameChangelog => Some(Doc::GameChangelog),
            Section::HubChangelog => Some(Doc::HubChangelog),
            Section::Troubleshooting => None,
            Section::Credits => Some(Doc::Credits),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Doc {
    GameChangelog,
    HubChangelog,
    Credits,
}

impl Doc {
    const ALL: [Doc; 3] = [Doc::GameChangelog, Doc::HubChangelog, Doc::Credits];

    fn url(self) -> String {
        match self {
            Doc::GameChangelog => raw_url(&GAME_REPO, "CHANGELOG.md"),
            Doc::HubChangelog => raw_url(&HUB_REPO, "CHANGELOG.md"),
            Doc::Credits => raw_url(&HUB_REPO, "CREDITS.md"),
        }
    }

    fn status_error_key(self) -> &'static str {
        match self {
            Doc::Credits => "info.error.credits",
            _ => "info.error.changelog",
        }
    }

    fn element_id(self) -> &'static str {
        match self {
            Doc::GameChangelog => "info-game-changelog",
            Doc::HubChangelog => "info-hub-changelog",
            Doc::Credits => "info-credits",
        }
    }
}

/// Why a text did not load.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Failure {
    /// The server answered with an error status.
    Status,
    /// The request itself failed; the error text.
    Other(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Remote {
    Loading,
    Ready(SharedString),
    Failed(Failure),
}

pub struct InformationPage {
    section: Section,
    legend_open: bool,
    docs: [Remote; 3],
    tasks: Vec<Task<()>>,
}

impl InformationPage {
    /// Starts fetching the three texts.
    pub fn new(_window: &mut Window, cx: &mut Context<Self>) -> Self {
        let mut page = Self {
            section: Section::GameChangelog,
            legend_open: false,
            docs: [Remote::Loading, Remote::Loading, Remote::Loading],
            tasks: Vec::new(),
        };
        // no network in tests
        if cfg!(test) {
            return page;
        }
        for doc in Doc::ALL {
            let (url, cache) = (doc.url(), backend(cx).paths.cache_dir.clone());
            let task = runtime::spawn_on(
                cx,
                async move {
                    let bytes = hub_core::download::fetch_cached(&cache, &url, false).await?;
                    Ok(String::from_utf8_lossy(&bytes).into_owned())
                },
                move |this, result, cx| {
                    this.set_doc(doc, runtime::settled(result), cx);
                },
            );
            page.tasks.push(task);
        }
        page
    }

    pub fn doc(&self, doc: Doc) -> &Remote {
        &self.docs[doc as usize]
    }

    pub fn select(&mut self, section: Section, cx: &mut Context<Self>) {
        self.section = section;
        cx.notify();
    }

    /// Records what a fetch returned.
    pub fn set_doc(&mut self, doc: Doc, result: Result<String, hub_core::Error>, cx: &mut Context<Self>) {
        self.docs[doc as usize] = match result {
            Ok(text) => Remote::Ready(text.into()),
            Err(hub_core::Error::Http { .. }) => Remote::Failed(Failure::Status),
            Err(error) => Remote::Failed(Failure::Other(error.to_string())),
        };
        cx.notify();
    }

    fn legend(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let hub_tab = self.section == Section::HubChangelog;
        let open = self.legend_open;
        let entry = |tag: &'static str, key: &'static str| {
            v_flex().child(h2(tag, cx).font_weight(FontWeight::BOLD)).child(t(key))
        };
        let body = open.then(|| {
            v_flex()
                .id("info-legend-body")
                // leaves room for the text in a small window
                .max_h(px(180.))
                .overflow_y_scroll()
                .px_4()
                .pb_4()
                .child(entry("[Feat]", "info.legend.feat"))
                .child(entry("[Enhance(ment)]", "info.legend.enhancement"))
                .child(
                    v_flex()
                        .child(h2("[Fix/BugFix]", cx).font_weight(FontWeight::BOLD))
                        .child(t("info.legend.fix"))
                        .child(
                            div()
                                .text_size(px(12.))
                                .line_height(px(16.))
                                .font_weight(FontWeight::BOLD)
                                .child(t("info.legend.fix_note")),
                        ),
                )
                .child(entry("[Chore]", "info.legend.chore"))
                .child(entry("[i18n]", "info.legend.i18n"))
                .when(hub_tab, |this| this.child(entry("[Theme]", "info.legend.theme")))
                .test_support()
        });
        let toggle = cx.listener(|this, _, _, cx| {
            this.legend_open = !this.legend_open;
            cx.notify();
        });
        card(cx)
            .id("info-legend")
            .flex_none()
            .w_full()
            .child(
                pressable(h_flex().id("info-legend-toggle"), toggle, cx)
                    .w_full()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .p_4()
                    .child(
                        div()
                            .text_size(px(18.))
                            .line_height(px(28.))
                            .font_weight(FontWeight::BOLD)
                            .child(t("info.legend.title")),
                    )
                    .child(Icon::new(if open {
                        IconName::ChevronUp
                    } else {
                        IconName::ChevronDown
                    }))
                    .test_support(),
            )
            .children(body)
            .test_support()
    }

    /// A fetched text, scrolling in the height left.
    fn remote(&self, doc: Doc, cx: &mut Context<Self>) -> AnyElement {
        let hub = cx.hub_theme();
        let (error_color, bar, radius) = (hub.error_text(), hub.divider(), hub.radius_base());
        match self.doc(doc) {
            Remote::Loading => v_flex()
                .id("info-loading")
                .gap_2()
                .children((0..3).map(|_| div().w_full().h(px(20.)).rounded(radius).bg(bar)))
                .test_support()
                .into_any_element(),
            Remote::Ready(text) => div()
                .id(doc.element_id())
                .w_full()
                .flex_1()
                .min_h_0()
                .child(
                    TextView::markdown(doc.element_id(), text.clone())
                        .on_link_click(|url, _, _, cx| open_url(url.as_ref(), cx))
                        .selectable(true)
                        // draws the visible part only
                        .scrollable(true),
                )
                .test_support()
                .into_any_element(),
            Remote::Failed(failure) => {
                let message = match failure {
                    Failure::Status => t(doc.status_error_key()),
                    Failure::Other(error) => t_args("info.error.generic", &[("error", error.clone().into())]),
                };
                div()
                    .id("info-error")
                    .text_color(error_color)
                    .child(message)
                    .test_support()
                    .into_any_element()
            }
        }
    }

    fn troubleshooting(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let log_dir = backend(cx).log_dir.clone();
        let text = v_flex()
            .min_h_0()
            .p_4()
            .overflow_y_scrollbar()
            .child(h1(t("info.troubleshoot.title"), cx))
            .child(t("info.troubleshoot.intro"))
            .child(external_link(
                "info-discord",
                t("info.troubleshoot.discord"),
                DISCORD_URL,
                false,
                cx,
            ))
            .child(external_link(
                "info-issues",
                t("info.troubleshoot.github"),
                page_url(&GAME_REPO, "issues"),
                false,
                cx,
            ))
            .child(t("info.troubleshoot.note"))
            .when_some(log_dir, |this, dir| {
                this.child(div().mt_3().child(t("info.troubleshoot.logs_hint"))).child(
                    div().mt_2().child(
                        icon_button(
                            "info-open-logs",
                            ButtonKind::Blue,
                            IconName::FolderOpen,
                            "info.troubleshoot.open_logs",
                            cx,
                        )
                        .on_click(move |_, _, cx| open_folder(dir.clone(), cx)),
                    ),
                )
            })
            .child(div().m_4().child(divider(cx)))
            .child(h1(t("info.versioning.title"), cx))
            .child(t("info.versioning.compat"))
            .child(t("info.versioning.optional"))
            .child(t("info.versioning.revision"))
            .child(t("info.versioning.example"))
            .child(t("info.versioning.stable"))
            .child(t("info.versioning.wip"));
        card(cx)
            .id("info-troubleshooting")
            .flex()
            .flex_col()
            .w_full()
            .min_h_0()
            .child(text)
            .test_support()
    }
}

impl Render for InformationPage {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let items = Section::ALL
            .into_iter()
            .enumerate()
            .map(|(ix, section)| TabItem::new(ix, IconName::FileText, t(section.label_key())))
            .collect();
        let entity = cx.entity();
        let bar = tab_bar(
            "info-tab",
            items,
            self.section as usize,
            move |ix, _, cx| entity.update(cx, |this, cx| this.select(Section::ALL[ix], cx)),
            cx,
        );
        let page = v_flex().id("page-information").size_full().gap_4().child(bar);
        let Some(doc) = self.section.doc() else {
            return page.child(self.troubleshooting(cx)).test_support();
        };
        let mut body = card(cx).flex().flex_col().w_full().flex_1().min_h_0().p_4();
        if doc != Doc::Credits {
            body = body.child(self.legend(cx)).child(div().my_3().child(divider(cx)));
        }
        page.child(body.child(self.remote(doc, cx))).test_support()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::frame;
    use gpui_kit as gpui;
    use gpui_kit::{Entity, TestAppContext, WindowHandle, component::Root, test::TestWindowExt as _};

    fn open(cx: &mut TestAppContext) -> (WindowHandle<Root>, Entity<InformationPage>) {
        crate::test_support::open_window(cx, |window, cx| cx.new(|cx| InformationPage::new(window, cx)))
    }

    #[test]
    fn texts_come_from_the_hub_and_game_repositories() {
        assert_eq!(
            Doc::GameChangelog.url(),
            "https://raw.githubusercontent.com/0AuBSQ/OpenTaiko/main/CHANGELOG.md"
        );
        assert!(Doc::HubChangelog.url().contains("OpenTaiko-Hub"));
        assert!(Doc::Credits.url().ends_with("/CREDITS.md"));
    }

    #[gpui::test]
    fn tabs_switch_the_content(cx: &mut TestAppContext) {
        let (handle, page) = open(cx);
        frame(cx, handle, |window, cx| {
            assert!(window.find("page-information").visible());
            assert!(window.find("info-legend").visible());
            assert!(window.try_find("info-legend-body").is_none());
            window.click("info-legend-toggle", cx);
            window.render_frame(cx);
            assert!(window.find("info-legend-body").visible());

            window.click("info-tab-2", cx);
            assert!(window.find("info-troubleshooting").visible());
            assert!(window.try_find("info-legend").is_none());

            window.click("info-tab-3", cx);
            assert!(window.try_find("info-troubleshooting").is_none());
            assert!(window.find("info-loading").visible());
        });
        page.read_with(cx, |page, _| assert_eq!(page.section, Section::Credits));
    }

    #[gpui::test]
    fn failed_and_loaded_texts_show_their_state(cx: &mut TestAppContext) {
        let (handle, page) = open(cx);
        page.update(cx, |page, cx| {
            page.set_doc(
                Doc::GameChangelog,
                Err(hub_core::Error::Http {
                    status: 404,
                    message: "HTTP error status: 404".into(),
                }),
                cx,
            );
            page.set_doc(Doc::Credits, Ok("# Thanks\n\nto everyone".into()), cx);
            assert_eq!(page.doc(Doc::GameChangelog), &Remote::Failed(Failure::Status));
            page.select(Section::Credits, cx);
        });
        frame(cx, handle, |window, cx| {
            assert!(window.find("info-credits").visible());
            window.click("info-tab-0", cx);
            window.render_frame(cx);
            assert!(window.find("info-error").visible());
        });
        // a long text scrolls in the height left
        page.update(cx, |page, cx| {
            page.set_doc(Doc::GameChangelog, Ok("- a line\n".repeat(500)), cx)
        });
        frame(cx, handle, |window, _| {
            let text = window.find("info-game-changelog").bounds();
            assert!(text.size.height > px(300.) && text.bottom() < window.viewport_size().height);
        });
        page.update(cx, |page, cx| {
            page.set_doc(Doc::HubChangelog, Err("offline".into()), cx);
            assert_eq!(
                page.doc(Doc::HubChangelog),
                &Remote::Failed(Failure::Other("offline".into()))
            );
        });
    }
}
