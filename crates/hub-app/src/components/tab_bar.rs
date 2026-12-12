//! Tab strip (`.tab-bar` in the old stylesheet).

use std::rc::Rc;

use gpui_kit::{
    App, Div, InteractiveElement as _, ParentElement as _, SharedString, StatefulInteractiveElement as _, Styled as _,
    TestSupportExt as _, Window,
    component::{Icon, h_flex, v_flex},
    prelude::FluentBuilder as _,
    px,
};

use crate::theme::HubThemeExt as _;

/// One tab; `value` is what the bar reports when it is picked.
#[derive(Clone)]
pub struct TabItem {
    pub value: usize,
    pub icon: Icon,
    pub label: SharedString,
}

impl TabItem {
    pub fn new(value: usize, icon: impl Into<Icon>, label: impl Into<SharedString>) -> Self {
        Self {
            value,
            icon: icon.into(),
            label: label.into(),
        }
    }
}

/// A tab bar; each tab has the element id `{id}-{value}`.
pub fn tab_bar(
    id: &str,
    items: Vec<TabItem>,
    selected: usize,
    on_select: impl Fn(usize, &mut Window, &mut App) + 'static,
    cx: &App,
) -> Div {
    let hub = cx.hub_theme();
    let (tonal_bg, tonal_text) = hub.tonal_primary();
    let (active_bg, active_text) = (hub.active_bg(), hub.active_text());
    let on_select = Rc::new(on_select);
    h_flex()
        .w_full()
        .justify_center()
        .bg(hub.card_bg())
        .children(items.into_iter().map(|item| {
            let active = item.value == selected;
            let value = item.value;
            let on_select = on_select.clone();
            v_flex()
                .id(SharedString::from(format!("{id}-{value}")))
                .items_center()
                .gap_1()
                .px_4()
                .py_2()
                .line_height(px(24.))
                .cursor_pointer()
                .map(|tab| {
                    if active {
                        tab.bg(active_bg).text_color(active_text)
                    } else {
                        tab.hover(move |s| s.bg(tonal_bg).text_color(tonal_text))
                    }
                })
                .child(item.icon.size(px(16.)))
                .child(item.label)
                .on_click(move |_, window, cx| on_select(value, window, cx))
                .test_support()
        }))
}
