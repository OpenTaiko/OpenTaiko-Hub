//! Dialog choosing the build to install.

use std::{cell::RefCell, rc::Rc};

use gpui_kit::{
    App, AppContext as _, Context, Entity, InteractiveElement as _, IntoElement, ParentElement as _, Render,
    SharedString, StatefulInteractiveElement as _, Styled as _, Task, TestSupportExt as _, Window,
    assets::IconName,
    component::{Disableable as _, Icon, WindowExt as _, h_flex, radio::Radio, skeleton::Skeleton, v_flex},
    div,
    prelude::FluentBuilder as _,
    px,
};
use hub_core::{BuildOption, services::install};

use crate::{
    components::{
        badge::{BadgeTone, badge},
        button::{ButtonKind, hub_button},
    },
    i18n::{LocaleFonts as _, t},
    runtime,
    state::backend,
    theme::{HubThemeExt as _, Palette, rgb},
};

/// `text-red-500` of the old stylesheet.
const RED_500: u32 = 0xFB2C36;

/// What a pick does; the dialog stays open until the returned task ends.
pub type OnPick = Rc<dyn Fn(BuildOption, &mut Window, &mut App) -> Task<()>>;

type OnClosed = Rc<RefCell<Option<Box<dyn FnOnce(&mut Window, &mut App)>>>>;

/// The radio choice: the stable release or an index into the experimental options.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Choice {
    Stable,
    Experimental(usize),
}

/// Body of the build picker dialog.
pub struct BuildPicker {
    loading: bool,
    latest_tag: Option<String>,
    /// the release list could not be read; nothing can be installed until it is
    fetch_failed: bool,
    /// experimental options only
    options: Vec<BuildOption>,
    selected: Choice,
    /// the pick is being acted on; the dialog cannot close meanwhile
    picking: bool,
    on_pick: OnPick,
    on_closed: OnClosed,
    load_task: Option<Task<()>>,
    pick_task: Option<Task<()>>,
}

/// Opens the build picker. `on_closed` runs once the dialog is gone, whichever way.
pub fn open_build_picker(
    window: &mut Window,
    cx: &mut App,
    on_pick: impl Fn(BuildOption, &mut Window, &mut App) -> Task<()> + 'static,
    on_closed: impl FnOnce(&mut Window, &mut App) + 'static,
) -> Entity<BuildPicker> {
    let on_closed: OnClosed = Rc::new(RefCell::new(Some(Box::new(on_closed))));
    let picker = cx.new(|cx| {
        let mut picker = BuildPicker {
            loading: true,
            latest_tag: None,
            fetch_failed: false,
            options: Vec::new(),
            selected: Choice::Stable,
            picking: false,
            on_pick: Rc::new(on_pick),
            on_closed: on_closed.clone(),
            load_task: None,
            pick_task: None,
        };
        // no network in tests
        if !cfg!(test) {
            picker.load(cx);
        }
        picker
    });
    let body = picker.clone();
    window.open_dialog(cx, move |dialog, _, cx| {
        let busy = body.read(cx).picking;
        let closed = on_closed.clone();
        dialog
            .locale_fonts()
            .title(t("instances.picker.title"))
            .w(px(480.))
            .close_button(!busy)
            .keyboard(!busy)
            .overlay_closable(!busy)
            .on_close(move |_, window, cx| fire(&closed, window, cx))
            .child(body.clone())
    });
    picker
}

fn fire(on_closed: &OnClosed, window: &mut Window, cx: &mut App) {
    let run = on_closed.borrow_mut().take();
    if let Some(run) = run {
        run(window, cx);
    }
}

impl BuildPicker {
    pub fn is_loading(&self) -> bool {
        self.loading
    }

    pub fn is_picking(&self) -> bool {
        self.picking
    }

    pub fn selected(&self) -> Choice {
        self.selected
    }

    /// The build the current choice stands for.
    pub fn chosen(&self) -> Option<BuildOption> {
        match self.selected {
            Choice::Stable => Some(BuildOption::Stable),
            Choice::Experimental(index) => self.options.get(index).cloned(),
        }
    }

    /// Reads the latest release and the experimental options (`LoadOptions`).
    pub fn load(&mut self, cx: &mut Context<Self>) {
        self.loading = true;
        self.latest_tag = None;
        self.fetch_failed = false;
        self.options.clear();
        self.selected = Choice::Stable;
        cx.notify();
        let cache = backend(cx).paths.cache_dir.clone();
        self.load_task = Some(runtime::spawn_on(
            cx,
            async move {
                let latest = install::fetch_latest_release(&cache).await;
                let tag = match &latest {
                    Ok(release) => Some(release.tag_name.clone()),
                    Err(error) => {
                        log::error!("Failed to fetch the latest release: {error}");
                        None
                    }
                };
                let options = install::fetch_experimental_options(&cache, tag.as_deref()).await;
                (tag, options)
            },
            |this, out, cx| {
                let (tag, options) = out.unwrap_or_default();
                this.loaded(tag, options);
                cx.notify();
            },
        ));
    }

    /// Shows the fetched options; no tag means the release list could not be read.
    pub fn loaded(&mut self, latest_tag: Option<String>, options: Vec<BuildOption>) {
        self.fetch_failed = latest_tag.is_none();
        self.latest_tag = latest_tag;
        self.options = options
            .into_iter()
            .filter(|option| !matches!(option, BuildOption::Stable))
            .collect();
        self.selected = Choice::Stable;
        self.loading = false;
    }

    pub fn select(&mut self, choice: Choice, cx: &mut Context<Self>) {
        if self.picking {
            return;
        }
        self.selected = choice;
        cx.notify();
    }

    /// Acts on the choice, then closes (`Confirm`).
    pub fn confirm(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.picking || self.loading || self.fetch_failed {
            return;
        }
        let Some(build) = self.chosen() else {
            return;
        };
        self.picking = true;
        cx.notify();
        let work = (self.on_pick)(build, window, cx);
        self.pick_task = Some(cx.spawn_in(window, async move |this, cx| {
            work.await;
            this.update_in(cx, |this, window, cx| {
                this.picking = false;
                this.close(window, cx);
            })
            .ok();
        }));
    }

    /// Closes the dialog unless a pick is being acted on.
    pub fn cancel(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.picking {
            self.close(window, cx);
        }
    }

    fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        window.close_dialog(cx);
        fire(&self.on_closed, window, cx);
        cx.notify();
    }

    fn option_row(
        &self,
        id: SharedString,
        choice: Choice,
        head: impl IntoElement,
        description: SharedString,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let hub = cx.hub_theme();
        let primary = hub.shade(Palette::Primary, 500);
        let selected = self.selected == choice;
        h_flex()
            .id(id.clone())
            .w_full()
            .items_center()
            .gap(px(11.))
            .px(px(13.))
            .py(px(10.))
            .rounded(px(6.))
            .border_1()
            .border_color(if selected { primary } else { rgb(0x808080).opacity(0.3) })
            .when(selected, |row| row.bg(primary.opacity(0.1)))
            .cursor_pointer()
            .on_click(cx.listener(move |this, _, _, cx| this.select(choice, cx)))
            .child(
                Radio::new(SharedString::from(format!("{id}-radio")))
                    .checked(selected)
                    .on_click(cx.listener(move |this, _, _, cx| this.select(choice, cx))),
            )
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .gap(px(3.))
                    .child(h_flex().items_center().gap(px(10.)).child(head))
                    .child(div().text_xs().text_color(hub.text_muted()).child(description)),
            )
            .test_support()
    }

    fn options_view(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let mut rows = v_flex().w_full().gap_4();
        let stable_head = h_flex()
            .items_center()
            .gap(px(10.))
            .child(badge(t("instances.channel.stable"), BadgeTone::Primary, cx))
            .child(self.latest_tag.clone().unwrap_or_else(|| "—".into()));
        rows = rows.child(self.option_row(
            "build-picker-stable".into(),
            Choice::Stable,
            stable_head,
            t("instances.picker.stable_desc"),
            cx,
        ));
        if self.options.is_empty() {
            let hub = cx.hub_theme();
            return rows.child(
                h_flex()
                    .id("build-picker-none")
                    .w_full()
                    .items_center()
                    .gap(px(11.))
                    .px(px(13.))
                    .py(px(10.))
                    .rounded(px(6.))
                    .border_1()
                    .border_color(rgb(0x808080).opacity(0.3))
                    .opacity(0.5)
                    .cursor_not_allowed()
                    .child(Radio::new("build-picker-none-radio").disabled(true))
                    .child(badge(t("instances.channel.experimental"), BadgeTone::Tonal, cx))
                    .child(
                        div()
                            .flex_1()
                            .text_color(hub.text())
                            .child(t("home.experimental.unavailable")),
                    )
                    .test_support(),
            );
        }
        for (index, option) in self.options.iter().enumerate() {
            let (label, description) = match option {
                BuildOption::Indev { label, .. } => (label.clone(), t("instances.picker.indev_desc")),
                BuildOption::Prerelease { label, .. } => (label.clone(), t("instances.picker.prerelease_desc")),
                BuildOption::Stable => continue,
            };
            let head = h_flex()
                .items_center()
                .gap(px(10.))
                .child(badge(t("instances.channel.experimental"), BadgeTone::Warning, cx))
                .child(label);
            rows = rows.child(self.option_row(
                format!("build-picker-option-{index}").into(),
                Choice::Experimental(index),
                head,
                description,
                cx,
            ));
        }
        rows
    }
}

impl Render for BuildPicker {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let body = if self.loading {
            Skeleton::new().w_full().h_16().into_any_element()
        } else if self.fetch_failed {
            h_flex()
                .w_full()
                .flex_wrap()
                .items_center()
                .gap_3()
                .child(Icon::new(IconName::TriangleAlert).text_color(rgb(RED_500)))
                .child(
                    div()
                        .flex_1()
                        .font_weight(gpui_kit::FontWeight::BOLD)
                        .child(t("common.fetch_error")),
                )
                .child(
                    hub_button("build-picker-retry", ButtonKind::Blue, cx)
                        .icon(IconName::RotateCw)
                        .label(t("common.retry"))
                        .on_click(cx.listener(|this, _, _, cx| this.load(cx))),
                )
                .into_any_element()
        } else {
            self.options_view(cx).into_any_element()
        };
        let busy = self.picking;
        v_flex()
            .id("build-picker")
            .w_full()
            .gap_4()
            .child(body)
            .child(
                h_flex()
                    .w_full()
                    .justify_end()
                    .gap_3()
                    .child(
                        hub_button("build-picker-cancel", ButtonKind::Gray, cx)
                            .label(t("common.cancel"))
                            .disabled(busy)
                            .on_click(cx.listener(|this, _, window, cx| this.cancel(window, cx))),
                    )
                    .child(
                        hub_button("build-picker-install", ButtonKind::Green, cx)
                            .icon(IconName::Download)
                            .label(t("instances.picker.install"))
                            .disabled(self.loading || self.fetch_failed || busy)
                            .on_click(cx.listener(|this, _, window, cx| this.confirm(window, cx))),
                    ),
            )
            .test_support()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui_kit as gpui;
    use gpui_kit::{TestAppContext, test::TestWindowExt as _};
    use std::cell::Cell;

    /// Window, picker, the picks made and the close count.
    type Opened = (
        gpui_kit::WindowHandle<gpui_kit::component::Root>,
        Entity<BuildPicker>,
        Rc<RefCell<Vec<BuildOption>>>,
        Rc<Cell<u32>>,
    );

    fn open(cx: &mut TestAppContext) -> Opened {
        let handle = crate::test_support::open_blank(cx);
        let picked = Rc::new(RefCell::new(Vec::new()));
        let closed = Rc::new(Cell::new(0));
        let (sink, count) = (picked.clone(), closed.clone());
        let picker = cx
            .update_window(handle.into(), |_, window, cx| {
                open_build_picker(
                    window,
                    cx,
                    move |build, _, _| {
                        sink.borrow_mut().push(build);
                        Task::ready(())
                    },
                    move |_, _| count.set(count.get() + 1),
                )
            })
            .unwrap();
        (handle, picker, picked, closed)
    }

    #[gpui::test]
    fn picks_an_experimental_build_and_closes(cx: &mut TestAppContext) {
        let (handle, picker, picked, closed) = open(cx);
        picker.update(cx, |p, cx| {
            p.loaded(
                Some("0.6.0.83".into()),
                vec![BuildOption::Indev {
                    branch: "dev".into(),
                    label: "InDev".into(),
                }],
            );
            cx.notify();
        });
        cx.update_window(handle.into(), |_, window, cx| {
            window.render_frame(cx);
            assert!(window.find("build-picker-stable").visible());
            window.click("build-picker-option-0", cx);
        })
        .unwrap();
        cx.run_until_parked();
        assert_eq!(picker.read_with(cx, |p, _| p.selected()), Choice::Experimental(0));
        cx.update_window(handle.into(), |_, window, cx| {
            window.render_frame(cx);
            window.click("build-picker-install", cx);
        })
        .unwrap();
        cx.run_until_parked();
        assert_eq!(
            *picked.borrow(),
            vec![BuildOption::Indev {
                branch: "dev".into(),
                label: "InDev".into()
            }]
        );
        assert_eq!(closed.get(), 1);
        assert!(!picker.read_with(cx, |p, _| p.is_picking()));
    }

    #[gpui::test]
    fn a_failed_lookup_offers_nothing_to_install(cx: &mut TestAppContext) {
        let (handle, picker, picked, closed) = open(cx);
        picker.update(cx, |p, cx| {
            p.loaded(None, vec![]);
            cx.notify();
        });
        cx.update_window(handle.into(), |_, window, cx| {
            window.render_frame(cx);
            assert!(window.find("build-picker-retry").visible());
            window.click("build-picker-install", cx);
        })
        .unwrap();
        cx.run_until_parked();
        assert!(picked.borrow().is_empty());
        cx.update_window(handle.into(), |_, window, cx| {
            window.render_frame(cx);
            window.click("build-picker-cancel", cx);
        })
        .unwrap();
        cx.run_until_parked();
        assert_eq!(closed.get(), 1);
    }
}
