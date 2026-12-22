//! Entry of a select.

use gpui_kit::{SharedString, component::select::SelectItem};

#[derive(Clone, Debug, PartialEq)]
pub struct Choice<V> {
    pub value: V,
    pub title: SharedString,
}

impl<V: Clone + PartialEq> SelectItem for Choice<V> {
    type Value = V;

    fn title(&self) -> SharedString {
        self.title.clone()
    }

    fn value(&self) -> &V {
        &self.value
    }
}
