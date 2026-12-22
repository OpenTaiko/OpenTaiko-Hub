//! Tools tab: charting tools, lyric editor and submission forms.

use gpui_kit::{
    AnyElement, App, Context, Div, FontWeight, Hsla, InteractiveElement as _, IntoElement, ObjectFit,
    ParentElement as _, Render, SharedString, Stateful, StatefulInteractiveElement as _, Styled as _, StyledImage as _,
    TestSupportExt as _, Window,
    assets::IconName,
    component::{Icon, h_flex, v_flex},
    div, img, px,
};
use hub_model::types::HubOs;

use crate::{
    browser::open_url,
    components::{TabItem, card, h1, h2, pressable, tab_bar, tip},
    i18n::t,
    theme::{HubThemeExt as _, rgb, rgba},
};

const TUTORIAL_URL: &str = "https://www.youtube.com/watch?v=U0i-z-tpxY8";

/// A tool card; its texts are `tools.card.{key}.*`.
#[derive(Clone, Copy, Debug)]
struct Tool {
    key: &'static str,
    url: &'static str,
    image: &'static str,
    has_title: bool,
    windows_only: bool,
}

const fn tool(key: &'static str, image: &'static str, url: &'static str) -> Tool {
    Tool {
        key,
        url,
        image,
        has_title: true,
        windows_only: false,
    }
}

/// A PeepoDrumKit version: named by its subtitle.
const fn peepo(key: &'static str, image: &'static str, windows_only: bool, url: &'static str) -> Tool {
    Tool {
        has_title: false,
        windows_only,
        ..tool(key, image, url)
    }
}

const PEEPO: [Tool; 4] = [
    peepo(
        "peepo_origin",
        "images/peepoSamyuu.webp",
        true,
        "https://drive.google.com/uc?export=download&id=1TQuvKo1tBZrXZIMlUMJ3-1vU1jfsxI2H",
    ),
    peepo(
        "peepo_optk",
        "images/peepo.webp",
        true,
        "https://github.com/0auBSQ/PeepoDrumKit/releases/latest",
    ),
    peepo(
        "peepo_preview",
        "images/peepoPreview.webp",
        true,
        "https://github.com/IepIweidieng/PeepoDrumKit/releases/latest",
    ),
    peepo(
        "peepo_sdl3",
        "images/peepoSDL3.webp",
        false,
        "https://github.com/IepIweidieng/PeepoDrumKit-sdl3/releases/latest",
    ),
];

const ADDITIONAL: [Tool; 2] = [
    tool(
        "tja_tools",
        "images/tjatools.webp",
        "https://whmhammer.github.io/tja-tools/",
    ),
    Tool {
        windows_only: true,
        ..tool("arrow_vortex", "images/arrow.webp", "https://arrowvortex.ddrnl.com/")
    },
];

const LYRICS: [Tool; 1] = [tool(
    "subtitle_edit",
    "images/subedit.webp",
    "https://github.com/SubtitleEdit/subtitleedit",
)];

const SUBMIT: [Tool; 2] = [
    tool(
        "submission",
        "images/songsubmission.webp",
        "https://forms.gle/WXNUwjJyLdJoeRSM6",
    ),
    tool(
        "suggestion",
        "images/songsuggestion.webp",
        "https://forms.gle/1HbDtS7FtJDNfhUb7",
    ),
];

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

    pub fn select(&mut self, tab: ToolsTab, cx: &mut Context<Self>) {
        self.tab = tab;
        cx.notify();
    }

    fn content(&self, cx: &App) -> Div {
        let cards = |tools: &[Tool]| {
            grid(
                tools
                    .iter()
                    .filter(|tool| self.os == HubOs::Win || !tool.windows_only)
                    .map(|tool| tool_card(tool, cx))
                    .collect(),
            )
        };
        let title = |heading: Div| div().my_3().child(heading);
        match self.tab {
            ToolsTab::Charting => v_flex()
                .child(title(h1(t("tools.charting.primary"), cx)))
                .child(grid(vec![tutorial_card(cx)]))
                .child(title(h2(t("tools.charting.peepo_dl"), cx)))
                .child(cards(&PEEPO))
                .child(title(h1(t("tools.charting.additional"), cx)))
                .child(cards(&ADDITIONAL)),
            ToolsTab::Lyrics => v_flex()
                .child(title(h1(t("tools.lyrics.dl"), cx)))
                .child(cards(&LYRICS)),
            ToolsTab::Submit => v_flex()
                .child(title(h1(t("tools.submit.soundtrack"), cx)))
                .child(cards(&SUBMIT)),
        }
    }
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
fn card_text(cx: &App) -> Hsla {
    if cx.hub_theme().is_dark() {
        rgb(0xFFFFFF)
    } else {
        rgb(0x000000)
    }
}

/// A card that opens `url`: `top`, then its texts.
fn link_card(
    id: SharedString,
    url: &'static str,
    top: Div,
    [title, subtitle, text]: [Option<SharedString>; 3],
    cx: &App,
) -> Stateful<Div> {
    let body = v_flex()
        .gap_4()
        .p_4()
        .text_color(card_text(cx))
        .children(title.map(|title| h2(title, cx)))
        .children(subtitle.map(|text| div().font_weight(FontWeight::BOLD).child(text)))
        .children(text);
    let card = card(cx).id(id).w_full().overflow_hidden().child(top).child(body);
    pressable(card, move |_, _, cx| open_url(url, cx), cx)
}

fn tool_card(tool: &Tool, cx: &App) -> AnyElement {
    let text = |part: &str| t(&format!("tools.card.{}.{part}", tool.key));
    // out of the flow: in it, the picture's own shape sets the height
    let picture = img(tool.image)
        .absolute()
        .top_0()
        .left_0()
        .size_full()
        .object_fit(ObjectFit::Contain);
    let screenshot = div()
        .relative()
        .w_full()
        .aspect_ratio(21. / 9.)
        .bg(rgba(0x00000080))
        .child(picture);
    link_card(
        format!("tool-{}", tool.key).into(),
        tool.url,
        screenshot,
        [
            tool.has_title.then(|| text("title")),
            Some(text("subtitle")),
            Some(text("text")),
        ],
        cx,
    )
    .test_support()
    .into_any_element()
}

/// The tutorial video: opens in the browser, nothing is fetched.
fn tutorial_card(cx: &App) -> AnyElement {
    let hover = cx.hub_theme().hover_tint();
    let play = div()
        .flex()
        .items_center()
        .justify_center()
        .w(px(68.))
        .h(px(48.))
        .rounded(px(12.))
        .bg(rgb(0xFF0000))
        .text_color(rgb(0xFFFFFF))
        .child(Icon::new(IconName::Play).size(px(24.)));
    let screen = div()
        .flex()
        .items_center()
        .justify_center()
        .w_full()
        .aspect_ratio(16. / 9.)
        .bg(rgb(0x000000))
        .child(play);
    let texts = [
        Some(t("tools.charting.tutorial.title")),
        Some(t("tools.charting.tutorial.subtitle")),
        None,
    ];
    link_card("tool-tutorial".into(), TUTORIAL_URL, screen, texts, cx)
        .hover(move |style| style.bg(hover))
        .tooltip(tip(t("player.play")))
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
    use crate::test_support::frame;
    use gpui_kit as gpui;
    use gpui_kit::{AppContext as _, TestAppContext, test::TestWindowExt as _};

    #[test]
    fn cards_have_texts_images_and_https_links() {
        for tool in PEEPO.iter().chain(&ADDITIONAL).chain(&LYRICS).chain(&SUBMIT) {
            assert!(tool.url.starts_with("https://"), "{}", tool.key);
            let has = |part: &str| hub_i18n::has_key(&format!("tools.card.{}.{part}", tool.key));
            assert_eq!(has("title"), tool.has_title, "{}", tool.key);
            assert!(has("subtitle") && has("text"), "{}", tool.key);
            let loaded = gpui_kit::AssetSource::load(&crate::assets::AppAssets, tool.image);
            assert!(loaded.unwrap().is_some(), "{}", tool.image);
        }
    }

    #[gpui::test]
    fn tabs_switch_the_cards(cx: &mut TestAppContext) {
        let (handle, page) = crate::test_support::open_window(cx, |_, cx| cx.new(|_| ToolsPage::for_os(HubOs::Linux)));
        frame(cx, handle, |window, cx| {
            assert!(window.find("page-tools").visible());
            assert!(window.find("tool-tutorial").visible());
            assert!(window.find("tool-peepo_sdl3").visible());
            assert!(window.try_find("tool-peepo_origin").is_none());
            assert!(window.try_find("tool-arrow_vortex").is_none());

            window.click("tools-tab-1", cx);
            assert!(window.find("tool-subtitle_edit").visible());
            assert!(window.try_find("tool-tutorial").is_none());

            window.click("tools-tab-2", cx);
            assert!(window.find("tool-submission").visible());
            assert!(window.find("tool-suggestion").visible());
        });
        page.read_with(cx, |page, _| assert_eq!(page.tab, ToolsTab::Submit));
    }
}
