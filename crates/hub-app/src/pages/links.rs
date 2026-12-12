//! Links tab: socials and websites.

use gpui_kit::{
    App, Context, ElementId, InteractiveElement as _, IntoElement, ParentElement as _, Render, SharedString,
    StatefulInteractiveElement as _, Styled as _, TestSupportExt as _, Window,
    assets::IconName,
    component::{Icon, h_flex, v_flex},
    div, img,
    prelude::*,
    px,
};

use crate::{
    components::{card, h1, h2},
    i18n::t,
    theme::HubThemeExt as _,
};

/// Picture between the two lists.
const MASCOT: &str = "images/optkkun.png";

// label key, address
const SOCIALS: [(&str, &str); 8] = [
    ("links.discord_en", "https://discord.gg/jvmadKWFe9"),
    ("links.discord_ja", "https://discord.gg/CJ4nTkpy7t"),
    ("links.youtube", "https://www.youtube.com/@OpenTaiko"),
    ("links.bluesky", "https://bsky.app/profile/opentaiko.bsky.social"),
    ("links.twitter", "https://x.com/OpenTaiko"),
    ("links.source_main", "https://github.com/0auBSQ/OpenTaiko"),
    ("links.source_hub", "https://github.com/OpenTaiko/OpenTaiko-Hub"),
    ("links.github_org", "https://github.com/OpenTaiko"),
];

const WEBSITES: [(&str, &str); 3] = [
    ("links.website", "https://opentaiko.github.io/"),
    ("links.blog", "https://opentaiko.blogspot.com/"),
    ("links.wiki", "https://opentaiko.wiki.gg/"),
];

/// Opens an https address in the browser off the UI thread; failures toast.
pub(crate) fn open_external(url: &str, cx: &mut App) {
    crate::browser::open_url(url, cx);
}

/// Underlined link text that opens `url` in the browser.
pub(crate) fn external_link(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    url: &'static str,
    with_icon: bool,
    cx: &App,
) -> impl IntoElement {
    h_flex()
        .id(id)
        .self_start()
        .items_center()
        .gap_1()
        .cursor_pointer()
        .text_color(cx.hub_theme().anchor())
        .underline()
        .child(label.into())
        .when(with_icon, |this| {
            this.child(Icon::new(IconName::ExternalLink).size(px(14.)))
        })
        .on_click(move |_, _, cx| open_external(url, cx))
        .test_support()
}

/// Links tab.
pub struct LinksPage {}

impl LinksPage {
    pub fn new(_window: &mut Window, _cx: &mut Context<Self>) -> Self {
        Self {}
    }
}

fn section(id: &'static str, title_key: &str, entries: &[(&'static str, &'static str)], cx: &App) -> impl IntoElement {
    v_flex()
        .flex_none()
        .ml_5()
        .child(h2(t(title_key), cx))
        .children(entries.iter().enumerate().map(|(index, (key, url))| {
            h_flex().mb_2().gap_1().child("◦").child(external_link(
                SharedString::from(format!("{id}-{index}")),
                t(key),
                url,
                true,
                cx,
            ))
        }))
}

impl Render for LinksPage {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        card(cx)
            .id("page-links")
            .w_full()
            .p_4()
            .child(h1(t("nav.links"), cx))
            .child(
                h_flex()
                    .w_full()
                    .items_center()
                    .child(section("link-social", "links.section.socials", &SOCIALS, cx))
                    .child(div().flex_none().mx_auto().child(img(MASCOT).w(px(350.)).h(px(288.))))
                    .child(section("link-website", "links.section.websites", &WEBSITES, cx)),
            )
            .test_support()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui_kit as gpui;
    use gpui_kit::{TestAppContext, test::TestWindowExt as _};

    #[test]
    fn every_address_opens_from_the_hub() {
        for (key, url) in SOCIALS.iter().chain(WEBSITES.iter()) {
            assert!(url.starts_with("https://"), "{url}");
            assert!(hub_i18n::has_key(key), "{key}");
        }
    }

    #[gpui::test]
    fn the_page_lists_every_link(cx: &mut TestAppContext) {
        let (handle, _) = crate::test_support::open_window(cx, |window, cx| cx.new(|cx| LinksPage::new(window, cx)));
        cx.update_window(handle.into(), |_, window, cx| {
            window.render_frame(cx);
            assert!(window.find("page-links").visible());
            for index in 0..SOCIALS.len() {
                assert!(window.find(format!("link-social-{index}")).visible());
            }
            for index in 0..WEBSITES.len() {
                assert!(window.find(format!("link-website-{index}")).visible());
            }
        })
        .unwrap();
    }
}
