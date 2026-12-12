//! Information tab: changelogs, troubleshooting and credits.

use gpui_kit::{
    Context, FontWeight, InteractiveElement as _, IntoElement, ParentElement as _, Render, SharedString,
    StatefulInteractiveElement as _, Styled as _, Task, TestSupportExt as _, Window,
    assets::IconName,
    component::{Icon, h_flex, text::TextView, v_flex},
    div,
    prelude::*,
    px,
};
use hub_model::repos::{GAME_REPO, HUB_REPO, page_url, raw_url};

use crate::{
    components::{ButtonKind, TabItem, card, divider, h1, h2, hub_button, instance_bar::open_folder, tab_bar},
    i18n::{t, t_args},
    pages::links::{external_link, open_external},
    runtime,
    state::backend,
    theme::HubThemeExt as _,
};

const DISCORD_URL: &str = "https://discord.gg/5xfpGuwASU";

/// Tabs; the number is the tab's value in the bar.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Section {
    GameChangelog = 0,
    HubChangelog = 1,
    Troubleshooting = 3,
    Credits = 4,
}

impl Section {
    pub const ALL: [Section; 4] = [
        Section::GameChangelog,
        Section::HubChangelog,
        Section::Troubleshooting,
        Section::Credits,
    ];

    fn from_value(value: usize) -> Option<Section> {
        Self::ALL.into_iter().find(|s| *s as usize == value)
    }

    fn label_key(self) -> &'static str {
        match self {
            Section::GameChangelog => "info.tab.changelog_game",
            Section::HubChangelog => "info.tab.changelog_hub",
            Section::Troubleshooting => "info.tab.troubleshooting",
            Section::Credits => "info.tab.credits",
        }
    }
}

/// A text fetched from GitHub.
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

/// State of one fetched text.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Remote {
    Loading,
    Ready(SharedString),
    Failed(Failure),
}

/// Information tab.
pub struct InformationPage {
    section: Section,
    legend_open: bool,
    docs: [Remote; 3],
    tasks: Vec<Task<()>>,
}

impl InformationPage {
    /// Starts fetching the three texts.
    pub fn new(_window: &mut Window, cx: &mut Context<Self>) -> Self {
        let mut page = Self::without_fetch();
        for doc in Doc::ALL {
            let url = doc.url();
            let task = runtime::spawn_on(
                cx,
                async move { hub_core::http::get_text(&url).await },
                move |this, result, cx| {
                    let result = match result {
                        Ok(result) => result,
                        Err(panic) => Err(hub_core::Error::Message(panic.to_string())),
                    };
                    this.set_doc(doc, result, cx);
                },
            );
            page.tasks.push(task);
        }
        page
    }

    fn without_fetch() -> Self {
        Self {
            section: Section::GameChangelog,
            legend_open: false,
            docs: [Remote::Loading, Remote::Loading, Remote::Loading],
            tasks: Vec::new(),
        }
    }

    pub fn section(&self) -> Section {
        self.section
    }

    pub fn doc(&self, doc: Doc) -> &Remote {
        &self.docs[doc as usize]
    }

    /// Shows the tab.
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

    fn content(&self) -> gpui_kit::Div {
        v_flex().w_full().p_4()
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
        card(cx)
            .id("info-legend")
            .w_full()
            .child(
                h_flex()
                    .id("info-legend-toggle")
                    .w_full()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .p_4()
                    .cursor_pointer()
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
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.legend_open = !this.legend_open;
                        cx.notify();
                    }))
                    .test_support(),
            )
            .children(body)
            .test_support()
    }

    fn remote(&self, doc: Doc, cx: &mut Context<Self>) -> impl IntoElement {
        let hub = cx.hub_theme();
        let (error_color, bar, radius) = (hub.error_text(), hub.divider(), hub.radius_base());
        let body = match self.doc(doc) {
            Remote::Loading => v_flex()
                .id("info-loading")
                .gap_2()
                .children((0..3).map(|_| div().w_full().h(px(20.)).rounded(radius).bg(bar)))
                .test_support()
                .into_any_element(),
            Remote::Ready(text) => div()
                .id(doc.element_id())
                .w_full()
                .child(
                    TextView::markdown(doc.element_id(), text.clone())
                        .on_link_click(|url, _, _, cx| open_external(url.as_ref(), cx))
                        .selectable(true),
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
        };
        self.content().child(body)
    }

    fn troubleshooting(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let log_dir = backend(cx).log_dir.clone();
        self.content()
            .id("info-troubleshooting")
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
                issues_url(),
                false,
                cx,
            ))
            .child(t("info.troubleshoot.note"))
            .when_some(log_dir, |this, dir| {
                this.child(div().mt_3().child(t("info.troubleshoot.logs_hint"))).child(
                    div().mt_2().child(
                        hub_button("info-open-logs", ButtonKind::Blue, cx)
                            .icon(IconName::FolderOpen)
                            .label(t("info.troubleshoot.open_logs"))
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
            .child(t("info.versioning.wip"))
            .test_support()
    }
}

/// Issues page of the game repository.
fn issues_url() -> &'static str {
    static URL: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    URL.get_or_init(|| page_url(&GAME_REPO, "issues"))
}

impl Render for InformationPage {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let items = Section::ALL
            .into_iter()
            .map(|section| TabItem::new(section as usize, IconName::FileText, t(section.label_key())))
            .collect();
        let entity = cx.entity();
        let bar = tab_bar(
            "info-tab",
            items,
            self.section as usize,
            move |value, _, cx| {
                if let Some(section) = Section::from_value(value) {
                    entity.update(cx, |this, cx| this.select(section, cx));
                }
            },
            cx,
        );
        let doc = match self.section {
            Section::GameChangelog => Some(Doc::GameChangelog),
            Section::HubChangelog => Some(Doc::HubChangelog),
            Section::Credits => Some(Doc::Credits),
            Section::Troubleshooting => None,
        };
        let changelog = matches!(self.section, Section::GameChangelog | Section::HubChangelog);
        let page = v_flex().id("page-information").w_full().gap_4().child(bar);
        let page = match (self.section, doc) {
            (Section::Troubleshooting, _) => page.child(card(cx).w_full().child(self.troubleshooting(cx))),
            (_, Some(doc)) if changelog => page.child(
                card(cx).w_full().child(
                    v_flex()
                        .w_full()
                        .p_4()
                        .child(self.legend(cx))
                        .child(div().my_3().child(divider(cx)))
                        .child(self.remote(doc, cx)),
                ),
            ),
            (_, Some(doc)) => page.child(card(cx).w_full().child(self.remote(doc, cx))),
            (_, None) => page,
        };
        page.test_support()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::Backend;
    use gpui_kit as gpui;
    use gpui_kit::{Entity, TestAppContext, WindowHandle, component::Root, test::TestWindowExt as _};

    fn open(cx: &mut TestAppContext) -> (WindowHandle<Root>, Entity<InformationPage>) {
        crate::test_support::open_window(cx, |_, cx| {
            let dir = std::env::temp_dir().join(format!("hub-app-info-{}", std::process::id()));
            Backend::new(hub_core::HubPaths::under(&dir), None, Default::default()).install(cx);
            cx.new(|_| InformationPage::without_fetch())
        })
    }

    #[test]
    fn texts_come_from_the_hub_and_game_repositories() {
        assert_eq!(
            Doc::GameChangelog.url(),
            "https://raw.githubusercontent.com/0AuBSQ/OpenTaiko/main/CHANGELOG.md"
        );
        assert!(Doc::HubChangelog.url().contains("OpenTaiko-Hub"));
        assert!(Doc::Credits.url().ends_with("/CREDITS.md"));
        assert!(issues_url().ends_with("/issues"));
    }

    #[test]
    fn the_bar_skips_the_removed_documentation_value() {
        let values: Vec<usize> = Section::ALL.iter().map(|s| *s as usize).collect();
        assert_eq!(values, vec![0, 1, 3, 4]);
        assert_eq!(Section::from_value(2), None);
    }

    #[gpui::test]
    fn tabs_switch_the_content(cx: &mut TestAppContext) {
        let (handle, page) = open(cx);
        cx.update_window(handle.into(), |_, window, cx| {
            window.render_frame(cx);
            assert!(window.find("page-information").visible());
            assert!(window.find("info-legend").visible());
            assert!(window.try_find("info-legend-body").is_none());
            window.click("info-legend-toggle", cx);
            window.render_frame(cx);
            assert!(window.find("info-legend-body").visible());

            window.click("info-tab-3", cx);
            assert!(window.find("info-troubleshooting").visible());
            assert!(window.try_find("info-legend").is_none());

            window.click("info-tab-4", cx);
            assert!(window.try_find("info-troubleshooting").is_none());
            assert!(window.find("info-loading").visible());
        })
        .unwrap();
        page.read_with(cx, |page, _| assert_eq!(page.section(), Section::Credits));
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
        cx.update_window(handle.into(), |_, window, cx| {
            window.render_frame(cx);
            assert!(window.find("info-credits").visible());
            window.click("info-tab-0", cx);
            window.render_frame(cx);
            assert!(window.find("info-error").visible());
        })
        .unwrap();
        page.update(cx, |page, cx| {
            page.set_doc(Doc::HubChangelog, Err("offline".into()), cx);
            assert_eq!(
                page.doc(Doc::HubChangelog),
                &Remote::Failed(Failure::Other("offline".into()))
            );
        });
    }
}
