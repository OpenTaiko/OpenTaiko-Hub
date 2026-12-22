//! Underlined web link.

use gpui_kit::{
    AnyElement, App, ElementId, InteractiveElement as _, IntoElement as _, ParentElement as _, SharedString,
    Styled as _, TestSupportExt as _,
    assets::IconName,
    component::{Icon, h_flex},
    prelude::FluentBuilder as _,
    px,
};

use crate::{browser::open_url, components::pressable, theme::HubThemeExt as _};

/// Link text that opens `url` in the browser; `icon` marks it as leaving the Hub.
pub fn external_link(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    url: impl Into<SharedString>,
    icon: bool,
    cx: &App,
) -> AnyElement {
    let url = url.into();
    let link = h_flex()
        .id(id)
        .self_start()
        .items_center()
        .gap_1()
        .text_color(cx.hub_theme().anchor())
        .underline()
        .child(label.into())
        .when(icon, |this| this.child(Icon::new(IconName::ExternalLink).size(px(14.))));
    pressable(link, move |_, _, cx| open_url(url.as_ref(), cx), cx)
        .test_support()
        .into_any_element()
}
