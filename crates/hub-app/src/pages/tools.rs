//! Tools tab: charting tools, lyric editor and submission forms.

use gpui_kit::{
    AnyElement, Context, Div, FontWeight, InteractiveElement as _, IntoElement, ObjectFit, ParentElement as _, Render,
    SharedString, StatefulInteractiveElement as _, Styled as _, StyledImage as _, TestSupportExt as _, Window,
    assets::IconName,
    component::{Icon, h_flex, tooltip::Tooltip, v_flex},
    div, img, px,
};
use hub_model::types::HubOs;

use crate::{
    components::{TabItem, card, h1, h2, tab_bar},
    i18n::t,
    pages::links::open_external,
    theme::{HubThemeExt as _, rgb, rgba},
};

const TUTORIAL_URL: &str = "https://www.youtube.com/watch?v=U0i-z-tpxY8";

/// A tool card; `title` is left out for the three Peepo variants.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Tool {
    pub id: &'static str,
    pub url: &'static str,
    pub image: &'static str,
    pub title: Option<&'static str>,
    pub subtitle: &'static str,
    pub text: &'static str,
}

const PEEPO_ORIGIN: Tool = Tool {
    id: "peepo-origin",
    url: "https://drive.google.com/uc?export=download&id=1TQuvKo1tBZrXZIMlUMJ3-1vU1jfsxI2H",
    image: "images/peepoSamyuu.png",
    title: None,
    subtitle: "tools.card.peepo_origin.subtitle",
    text: "tools.card.peepo_origin.text",
};

const PEEPO_OPTK: Tool = Tool {
    id: "peepo-optk",
    url: "https://github.com/0auBSQ/PeepoDrumKit/releases/latest",
    image: "images/peepo.png",
    title: None,
    subtitle: "tools.card.peepo_optk.subtitle",
    text: "tools.card.peepo_optk.text",
};

const PEEPO_PREVIEW: Tool = Tool {
    id: "peepo-preview",
    url: "https://github.com/IepIweidieng/PeepoDrumKit/releases/latest",
    image: "images/peepoPreview.png",
    title: None,
    subtitle: "tools.card.peepo_preview.subtitle",
    text: "tools.card.peepo_preview.text",
};

const PEEPO_SDL3: Tool = Tool {
    id: "peepo-sdl3",
    url: "https://github.com/IepIweidieng/PeepoDrumKit-sdl3/releases/latest",
    image: "images/peepoSDL3.png",
    title: None,
    subtitle: "tools.card.peepo_sdl3.subtitle",
    text: "tools.card.peepo_sdl3.text",
};

const TJA_TOOLS: Tool = Tool {
    id: "tja-tools",
    url: "https://whmhammer.github.io/tja-tools/",
    image: "images/tjatools.png",
    title: Some("tools.card.tja_tools.title"),
    subtitle: "tools.card.tja_tools.subtitle",
    text: "tools.card.tja_tools.text",
};

const ARROW_VORTEX: Tool = Tool {
    id: "arrow-vortex",
    url: "https://arrowvortex.ddrnl.com/",
    image: "images/arrow.png",
    title: Some("tools.card.arrow_vortex.title"),
    subtitle: "tools.card.arrow_vortex.subtitle",
    text: "tools.card.arrow_vortex.text",
};

const SUBTITLE_EDIT: Tool = Tool {
    id: "subtitle-edit",
    url: "https://github.com/SubtitleEdit/subtitleedit",
    image: "images/subedit.png",
    title: Some("tools.card.subtitle_edit.title"),
    subtitle: "tools.card.subtitle_edit.subtitle",
    text: "tools.card.subtitle_edit.text",
};

const SUBMISSION: Tool = Tool {
    id: "submission",
    url: "https://forms.gle/WXNUwjJyLdJoeRSM6",
    image: "images/songsubmission.png",
    title: Some("tools.card.submission.title"),
    subtitle: "tools.card.submission.subtitle",
    text: "tools.card.submission.text",
};

const SUGGESTION: Tool = Tool {
    id: "suggestion",
    url: "https://forms.gle/1HbDtS7FtJDNfhUb7",
    image: "images/songsuggestion.png",
    title: Some("tools.card.suggestion.title"),
    subtitle: "tools.card.suggestion.subtitle",
    text: "tools.card.suggestion.text",
};

/// PeepoDrumKit downloads; the Windows builds only on Windows.
pub fn peepo_tools(os: HubOs) -> Vec<Tool> {
    if os == HubOs::Win {
        vec![PEEPO_ORIGIN, PEEPO_OPTK, PEEPO_PREVIEW, PEEPO_SDL3]
    } else {
        vec![PEEPO_SDL3]
    }
}

/// Other charting tools; Arrow Vortex is Windows only.
pub fn additional_tools(os: HubOs) -> Vec<Tool> {
    if os == HubOs::Win {
        vec![TJA_TOOLS, ARROW_VORTEX]
    } else {
        vec![TJA_TOOLS]
    }
}

/// Tabs of the page; the value is the tab's position.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ToolsTab {
    Charting,
    Lyrics,
    Submit,
}

impl ToolsTab {
    pub const ALL: [ToolsTab; 3] = [ToolsTab::Charting, ToolsTab::Lyrics, ToolsTab::Submit];

    fn label_key(self) -> &'static str {
        match self {
            ToolsTab::Charting => "tools.tab.charting",
            ToolsTab::Lyrics => "tools.tab.lyrics",
            ToolsTab::Submit => "tools.tab.submit",
        }
    }

    fn icon(self) -> IconName {
        match self {
            ToolsTab::Charting => IconName::FileMusic,
            ToolsTab::Lyrics => IconName::Music,
            ToolsTab::Submit => IconName::MailOpen,
        }
    }
}

/// Tools tab.
pub struct ToolsPage {
    tab: ToolsTab,
    os: HubOs,
}

impl ToolsPage {
    pub fn new(_window: &mut Window, _cx: &mut Context<Self>) -> Self {
        Self::for_os(HubOs::current())
    }

    fn for_os(os: HubOs) -> Self {
        Self {
            tab: ToolsTab::Charting,
            os,
        }
    }

    pub fn tab(&self) -> ToolsTab {
        self.tab
    }

    /// Shows a tab.
    pub fn select(&mut self, tab: ToolsTab, cx: &mut Context<Self>) {
        self.tab = tab;
        cx.notify();
    }

    fn content(&self, cx: &mut Context<Self>) -> Div {
        let os = self.os;
        match self.tab {
            ToolsTab::Charting => v_flex()
                .child(section_title(h1(t("tools.charting.primary"), cx)))
                .child(grid(vec![tutorial_card(cx)]))
                .child(section_title(h2(t("tools.charting.peepo_dl"), cx)))
                .child(grid(peepo_tools(os).iter().map(|tool| tool_card(tool, cx)).collect()))
                .child(section_title(h1(t("tools.charting.additional"), cx)))
                .child(grid(
                    additional_tools(os).iter().map(|tool| tool_card(tool, cx)).collect(),
                )),
            ToolsTab::Lyrics => v_flex()
                .child(section_title(h1(t("tools.lyrics.dl"), cx)))
                .child(grid(vec![tool_card(&SUBTITLE_EDIT, cx)])),
            ToolsTab::Submit => v_flex()
                .child(section_title(h1(t("tools.submit.soundtrack"), cx)))
                .child(grid(vec![tool_card(&SUBMISSION, cx), tool_card(&SUGGESTION, cx)])),
        }
    }
}

fn section_title(heading: Div) -> Div {
    div().my_3().child(heading)
}

/// Two columns of equal width; a last card alone keeps half the width.
fn grid(cards: Vec<AnyElement>) -> Div {
    let mut rows = Vec::new();
    let mut cards = cards.into_iter();
    while let Some(first) = cards.next() {
        let second = cards.next();
        rows.push(
            h_flex()
                .w_full()
                .gap_4()
                .items_start()
                .child(div().flex_1().min_w_0().child(first))
                .child(div().flex_1().min_w_0().children(second)),
        );
    }
    v_flex().w_full().gap_4().children(rows)
}

/// Text colour on the cards: black in light mode, white in dark mode.
fn card_text(cx: &gpui_kit::App) -> gpui_kit::Hsla {
    if cx.hub_theme().is_dark() {
        rgb(0xFFFFFF)
    } else {
        rgb(0x000000)
    }
}

fn card_body(title: Option<SharedString>, subtitle: SharedString, text: SharedString, cx: &gpui_kit::App) -> Div {
    v_flex()
        .gap_4()
        .p_4()
        .text_color(card_text(cx))
        .children(title.map(|title| h2(title, cx)))
        .child(div().font_weight(FontWeight::BOLD).child(subtitle))
        .child(text)
}

fn tool_card(tool: &Tool, cx: &mut Context<ToolsPage>) -> AnyElement {
    let url = tool.url;
    let screenshot = div()
        .w_full()
        .aspect_ratio(21. / 9.)
        .bg(rgba(0x00000080))
        .child(img(tool.image).size_full().object_fit(ObjectFit::Contain));
    card(cx)
        .id(SharedString::from(format!("tool-{}", tool.id)))
        .w_full()
        .overflow_hidden()
        .cursor_pointer()
        .child(screenshot)
        .child(card_body(tool.title.map(t), t(tool.subtitle), t(tool.text), cx))
        .on_click(move |_, _, cx| open_external(url, cx))
        .test_support()
        .into_any_element()
}

/// The tutorial video: opens in the browser, nothing is fetched.
fn tutorial_card(cx: &mut Context<ToolsPage>) -> AnyElement {
    let hover = cx.hub_theme().hover_tint();
    let play = t("player.play");
    let screen = div()
        .flex()
        .items_center()
        .justify_center()
        .w_full()
        .aspect_ratio(16. / 9.)
        .bg(rgb(0x000000))
        .child(
            div()
                .flex()
                .items_center()
                .justify_center()
                .w(px(68.))
                .h(px(48.))
                .rounded(px(12.))
                .bg(rgb(0xFF0000))
                .text_color(rgb(0xFFFFFF))
                .child(Icon::new(IconName::Play).size(px(24.))),
        );
    card(cx)
        .id("tool-tutorial")
        .w_full()
        .overflow_hidden()
        .cursor_pointer()
        .hover(move |style| style.bg(hover))
        .tooltip(move |window, cx| Tooltip::new(play.clone()).build(window, cx))
        .child(screen)
        .child(
            v_flex()
                .gap_4()
                .p_4()
                .text_color(card_text(cx))
                .child(h2(t("tools.charting.tutorial.title"), cx))
                .child(
                    div()
                        .font_weight(FontWeight::BOLD)
                        .child(t("tools.charting.tutorial.subtitle")),
                ),
        )
        .on_click(|_, _, cx| open_external(TUTORIAL_URL, cx))
        .test_support()
        .into_any_element()
}

impl Render for ToolsPage {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let items = ToolsTab::ALL
            .iter()
            .enumerate()
            .map(|(index, tab)| TabItem::new(index, tab.icon(), t(tab.label_key())))
            .collect();
        let entity = cx.entity();
        let bar = tab_bar(
            "tools-tab",
            items,
            self.tab as usize,
            move |index, _, cx| {
                if let Some(tab) = ToolsTab::ALL.get(index) {
                    let tab = *tab;
                    entity.update(cx, |this, cx| this.select(tab, cx));
                }
            },
            cx,
        );
        v_flex()
            .id("page-tools")
            .w_full()
            .gap_4()
            .child(bar)
            .child(card(cx).w_full().p_4().child(self.content(cx)))
            .test_support()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui_kit as gpui;
    use gpui_kit::{AppContext as _, TestAppContext, test::TestWindowExt as _};

    #[test]
    fn windows_only_tools_are_left_out_elsewhere() {
        let ids = |tools: Vec<Tool>| tools.iter().map(|t| t.id).collect::<Vec<_>>();
        assert_eq!(
            ids(peepo_tools(HubOs::Win)),
            ["peepo-origin", "peepo-optk", "peepo-preview", "peepo-sdl3"]
        );
        assert_eq!(ids(peepo_tools(HubOs::Linux)), ["peepo-sdl3"]);
        assert_eq!(ids(peepo_tools(HubOs::Mac)), ["peepo-sdl3"]);
        assert_eq!(ids(additional_tools(HubOs::Win)), ["tja-tools", "arrow-vortex"]);
        assert_eq!(ids(additional_tools(HubOs::Linux)), ["tja-tools"]);
    }

    #[test]
    fn cards_have_texts_images_and_https_links() {
        let all = [
            PEEPO_ORIGIN,
            PEEPO_OPTK,
            PEEPO_PREVIEW,
            PEEPO_SDL3,
            TJA_TOOLS,
            ARROW_VORTEX,
            SUBTITLE_EDIT,
            SUBMISSION,
            SUGGESTION,
        ];
        for tool in all {
            assert!(tool.url.starts_with("https://"), "{}", tool.id);
            assert!(hub_i18n::has_key(tool.subtitle), "{}", tool.subtitle);
            assert!(hub_i18n::has_key(tool.text), "{}", tool.text);
            assert!(tool.title.is_none_or(hub_i18n::has_key), "{}", tool.id);
            let loaded = gpui_kit::AssetSource::load(&crate::assets::AppAssets, tool.image);
            assert!(loaded.unwrap().is_some(), "{}", tool.image);
        }
        assert!(TUTORIAL_URL.starts_with("https://"));
    }

    #[gpui::test]
    fn tabs_switch_the_cards(cx: &mut TestAppContext) {
        let (handle, page) = crate::test_support::open_window(cx, |_, cx| cx.new(|_| ToolsPage::for_os(HubOs::Linux)));
        cx.update_window(handle.into(), |_, window, cx| {
            window.render_frame(cx);
            assert!(window.find("page-tools").visible());
            assert!(window.find("tool-tutorial").visible());
            assert!(window.find("tool-peepo-sdl3").visible());
            assert!(window.try_find("tool-peepo-origin").is_none());
            assert!(window.try_find("tool-arrow-vortex").is_none());

            window.click("tools-tab-1", cx);
            assert!(window.find("tool-subtitle-edit").visible());
            assert!(window.try_find("tool-tutorial").is_none());

            window.click("tools-tab-2", cx);
            assert!(window.find("tool-submission").visible());
            assert!(window.find("tool-suggestion").visible());
        })
        .unwrap();
        page.read_with(cx, |page, _| assert_eq!(page.tab(), ToolsTab::Submit));
    }
}
