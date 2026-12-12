//! Settings tab: theme, mode and language.

use gpui_kit::{
    App, AppContext as _, Context, Div, FontWeight, Hsla, InteractiveElement as _, IntoElement, ParentElement as _,
    Render, SharedString, StatefulInteractiveElement as _, Styled as _, Subscription, TestSupportExt as _, Window,
    assets::IconName,
    component::{
        Icon, IndexPath, h_flex,
        searchable_list::SearchableListItem,
        select::{Select, SelectEvent, SelectState},
        tooltip::Tooltip,
        v_flex,
    },
    div,
    prelude::*,
    px,
};
use std::sync::{Arc, OnceLock, mpsc};

use hub_core::{HubSettings, Settings};
use hub_model::themes::ThemeDef;

use crate::{
    components::{ButtonKind, card, divider, h1, h2},
    i18n::{self, t, t_args},
    pages::links::external_link,
    state::backend,
    theme::{self, HubThemeExt as _, Palette},
};

/// Themes made for the Hub; the rest are the Skeleton presets.
const HUB_THEMES: [&str; 6] = ["gleamingsky", "dashy", "deceiver", "onyx", "pearl", "optkkun"];

const CREDITS_URL: &str = "https://github.com/OpenTaiko/OpenTaiko-Hub/blob/main/README.md";
const ROW_HEIGHT: f32 = 24.;
const VISIBLE_ROWS: f32 = 11.;

/// A language of the picker.
#[derive(Clone)]
struct Language {
    code: &'static str,
    title: SharedString,
}

impl SearchableListItem for Language {
    type Value = &'static str;

    fn title(&self) -> SharedString {
        self.title.clone()
    }

    fn value(&self) -> &Self::Value {
        &self.code
    }
}

/// `lang.*` label of a locale, else its native name.
fn language_title(code: &str, native: &str) -> SharedString {
    let key = format!("lang.{}", code.replace('-', "_"));
    if hub_i18n::has_key(&key) {
        t(&key)
    } else {
        native.to_string().into()
    }
}

/// Settings tab.
pub struct ThemesPage {
    language: gpui_kit::Entity<SelectState<Vec<Language>>>,
    _subscription: Subscription,
}

impl ThemesPage {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let items: Vec<Language> = hub_i18n::locales()
            .iter()
            .map(|info| Language {
                code: info.code,
                title: language_title(info.code, info.native_name),
            })
            .collect();
        let current = hub_i18n::locale();
        let selected = items.iter().position(|item| item.code == current).map(IndexPath::new);
        let language = cx.new(|cx| SelectState::new(items, selected, window, cx));
        let subscription = cx.subscribe(&language, |this, _, event: &SelectEvent<Vec<Language>>, cx| {
            if let SelectEvent::Confirm(Some(code)) = event {
                this.choose_language(code, cx);
            }
        });
        Self {
            language,
            _subscription: subscription,
        }
    }

    /// Applies and saves a theme; the one in use is left alone.
    pub fn choose_theme(&mut self, id: &str, cx: &mut Context<Self>) {
        if cx.hub_theme().id() == id {
            return;
        }
        let dark = cx.hub_theme().is_dark();
        let def = theme::theme_def(id);
        let id = def.id.to_string();
        theme::apply(def, dark, cx);
        save(
            HubSettings {
                theme: Some(id),
                ..Default::default()
            },
            cx,
        );
        cx.notify();
    }

    /// Applies and saves dark or light mode.
    pub fn choose_mode(&mut self, dark: bool, cx: &mut Context<Self>) {
        let def: ThemeDef = cx.hub_theme().def().clone();
        theme::apply(def, dark, cx);
        save(
            HubSettings {
                mode: Some(if dark { "dark" } else { "light" }.into()),
                ..Default::default()
            },
            cx,
        );
        cx.notify();
    }

    /// Applies and saves a language.
    pub fn choose_language(&mut self, code: &str, cx: &mut Context<Self>) {
        if !i18n::set_locale(code, cx) {
            return;
        }
        save(
            HubSettings {
                locale: Some(code.to_string()),
                ..Default::default()
            },
            cx,
        );
        cx.notify();
    }

    fn theme_row(&self, def: &ThemeDef, selected: bool, cx: &mut Context<Self>) -> impl IntoElement {
        let hub = cx.hub_theme();
        let (active_bg, active_text, hover) = (hub.active_bg(), hub.active_text(), hub.hover_tint());
        let id = def.id;
        div()
            .id(SharedString::from(format!("theme-{id}")))
            .flex()
            .items_center()
            .justify_center()
            .flex_none()
            .w_full()
            .h(px(ROW_HEIGHT))
            .px_2()
            .rounded(px(4.))
            .cursor_pointer()
            .map(|row| {
                if selected {
                    row.bg(active_bg).text_color(active_text)
                } else {
                    row.hover(move |style| style.bg(hover))
                }
            })
            .child(SharedString::from(def.name))
            .on_click(cx.listener(move |this, _, _, cx| this.choose_theme(id, cx)))
            .test_support()
    }

    fn group_label(text: SharedString) -> Div {
        div()
            .flex_none()
            .h(px(ROW_HEIGHT))
            .flex()
            .items_center()
            .px_2()
            .font_weight(FontWeight::BOLD)
            .italic()
            .child(text)
    }

    fn theme_list(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let hub = cx.hub_theme();
        let current = hub.id();
        let (bg, border, radius) = (hub.input_bg(), hub.input_border(), hub.radius_container());
        let all = hub_model::themes::themes();
        let (hub_themes, presets): (Vec<_>, Vec<_>) = all.iter().partition(|def| HUB_THEMES.contains(&def.id));
        let mut rows = Vec::new();
        rows.push(Self::group_label(t("themes.optgroup.optk")).into_any_element());
        for def in hub_themes {
            rows.push(self.theme_row(def, def.id == current, cx).into_any_element());
        }
        rows.push(Self::group_label(t("themes.optgroup.skeleton")).into_any_element());
        for def in presets {
            rows.push(self.theme_row(def, def.id == current, cx).into_any_element());
        }
        v_flex()
            .id("theme-list")
            .flex_none()
            .w(px(265.))
            .h(px(ROW_HEIGHT * VISIBLE_ROWS + 16.))
            .p_2()
            .bg(bg)
            .border_1()
            .border_color(border)
            .rounded(radius)
            .overflow_y_scroll()
            .children(rows)
            .test_support()
    }

    fn preview(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let hub = cx.hub_theme();
        let radius = hub.radius_base();
        let accent =
            |palette: Palette, key: &str| badge(t(key), hub.shade(palette, 500), hub.contrast_on(palette, 500), radius);
        let button = |kind: ButtonKind, key: &str| {
            let style = hub.button(kind);
            badge(t(key), style.bg, style.text, radius)
        };
        let accents = [
            accent(Palette::Primary, "themes.preview.accent_primary"),
            accent(Palette::Secondary, "themes.preview.accent_secondary"),
            accent(Palette::Tertiary, "themes.preview.accent_tertiary"),
        ];
        let buttons = [
            button(ButtonKind::Blue, "themes.preview.btn_action"),
            button(ButtonKind::Green, "themes.preview.btn_download"),
            button(ButtonKind::Gray, "themes.preview.btn_repeat"),
            button(ButtonKind::Red, "themes.preview.btn_error"),
        ];
        let notices = [
            accent(Palette::Success, "themes.preview.notif_success"),
            accent(Palette::Warning, "themes.preview.notif_warning"),
            accent(Palette::Error, "themes.preview.notif_error"),
        ];
        card(cx)
            .id("theme-preview")
            .flex_1()
            .min_w_0()
            .p_4()
            .child(h1(t("themes.preview.title"), cx))
            .child(div().m_4().child(divider(cx)))
            .child(h2(t("themes.preview.color"), cx))
            .child(
                v_flex()
                    .gap_2()
                    .child(preview_row(t("themes.preview.accents"), accents, cx))
                    .child(preview_row(t("themes.preview.buttons"), buttons, cx))
                    .child(preview_row(t("themes.preview.notifs"), notices, cx)),
            )
            .child(div().m_4().child(divider(cx)))
            .child(h2(t("themes.credits.title"), cx))
            .child(t("themes.credits.text"))
            .child(external_link("theme-credits", CREDITS_URL, CREDITS_URL, false, cx))
            .test_support()
    }

    fn mode_control(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let hub = cx.hub_theme();
        let dark = hub.is_dark();
        let (track, thumb, radius) = (hub.input_bg(), hub.pair(Palette::Surface, 50, 950), hub.radius_base());
        let item = |id: &'static str, is_dark: bool, icon: IconName, key: &str| {
            let label = t(key);
            div()
                .id(id)
                .flex()
                .items_center()
                .justify_center()
                .w(px(40.))
                .h(px(32.))
                .rounded(radius)
                .cursor_pointer()
                .when(dark == is_dark, |this| this.bg(thumb))
                .child(Icon::new(icon).size(px(16.)))
                .tooltip(move |window, cx| Tooltip::new(label.clone()).build(window, cx))
                .on_click(cx.listener(move |this, _, _, cx| this.choose_mode(is_dark, cx)))
                .test_support()
        };
        h_flex()
            .id("mode-control")
            .flex_none()
            .p_1()
            .gap_1()
            .bg(track)
            .rounded(radius)
            .child(item("mode-dark", true, IconName::Moon, "themes.mode.dark"))
            .child(item("mode-light", false, IconName::Sun, "themes.mode.light"))
    }
}

fn badge(text: SharedString, bg: Hsla, fg: Hsla, radius: gpui_kit::Pixels) -> Div {
    div()
        .p_2()
        .rounded(radius)
        .bg(bg)
        .text_color(fg)
        .text_size(px(12.))
        .line_height(px(16.))
        .font_weight(FontWeight::SEMIBOLD)
        .child(text)
}

fn preview_row<const N: usize>(label: SharedString, badges: [Div; N], cx: &App) -> impl IntoElement {
    h_flex().child(
        card(cx)
            .flex()
            .items_center()
            .gap_1()
            .p_2()
            .text_size(px(12.))
            .line_height(px(16.))
            .font_weight(FontWeight::SEMIBOLD)
            .child(label)
            .children(badges),
    )
}

type SaveJob = (Arc<Settings>, HubSettings);

/// Settings writer thread; saves in call order.
fn writer() -> &'static mpsc::Sender<SaveJob> {
    static WRITER: OnceLock<mpsc::Sender<SaveJob>> = OnceLock::new();
    WRITER.get_or_init(|| {
        let (tx, rx) = mpsc::channel::<SaveJob>();
        let spawned = std::thread::Builder::new().name("hub-settings".into()).spawn(move || {
            // failures are logged by the settings store
            for (settings, change) in rx {
                settings.save(&change).ok();
            }
        });
        if let Err(e) = spawned {
            log::error!("Could not start the settings writer: {e}");
        }
        tx
    })
}

/// Writes the settings file off the UI thread.
fn save(change: HubSettings, cx: &mut Context<ThemesPage>) {
    let settings = backend(cx).settings.clone();
    if let Err(mpsc::SendError((settings, change))) = writer().send((settings, change)) {
        // no writer thread
        settings.save(&change).ok();
    }
}

impl Render for ThemesPage {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let hub = cx.hub_theme();
        let dark = hub.is_dark();
        let mode_key = if dark { "themes.mode.dark" } else { "themes.mode.light" };
        let current_mode = t_args("themes.mode.current", &[("mode", t(mode_key).to_string().into())]);
        card(cx)
            .id("page-themes")
            .w_full()
            .child(
                v_flex()
                    .p_4()
                    .gap_4()
                    .child(h1(t("nav.themes"), cx))
                    .child(h2(t("themes.title"), cx))
                    .child(
                        h_flex()
                            .w_full()
                            .gap_2()
                            .items_start()
                            .child(self.theme_list(cx))
                            .child(self.preview(cx)),
                    )
                    .child(
                        h_flex()
                            .items_center()
                            .gap_2()
                            .child(self.mode_control(cx))
                            .child(div().px_2().child(current_mode)),
                    )
                    .child(divider(cx))
                    .child(h2(t("lang.label"), cx))
                    .child(
                        div()
                            .w(px(200.))
                            .child(Select::new(&self.language).id("language-select").w(px(200.))),
                    ),
            )
            .test_support()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::Backend;
    use crate::test_support::wait_until;
    use gpui_kit as gpui;
    use gpui_kit::{TestAppContext, test::TestWindowExt as _};

    fn temp_dir(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("hub-app-themes-{}-{name}", std::process::id()));
        std::fs::remove_dir_all(&dir).ok();
        dir
    }

    fn open(
        cx: &mut TestAppContext,
        dir: &std::path::Path,
    ) -> (
        gpui_kit::WindowHandle<gpui_kit::component::Root>,
        gpui_kit::Entity<ThemesPage>,
    ) {
        let paths = hub_core::HubPaths::under(dir);
        let (handle, page) = crate::test_support::open_window(cx, |window, cx| {
            Backend::new(paths, None, Default::default()).install(cx);
            cx.new(|cx| ThemesPage::new(window, cx))
        });
        (handle, page)
    }

    #[test]
    fn every_theme_is_in_one_group() {
        let all = hub_model::themes::themes();
        assert!(HUB_THEMES.iter().all(|id| all.iter().any(|def| def.id == *id)));
        assert_eq!(all.len(), 16);
    }

    #[test]
    fn language_labels_match_the_old_picker() {
        assert_eq!(language_title("zh-Hans", "x"), "中文 (简体)");
        assert_eq!(language_title("en", "x"), "English");
        assert_eq!(language_title("xx", "Native"), "Native");
    }

    #[gpui::test]
    fn picking_a_theme_and_a_mode_applies_and_saves_them(cx: &mut TestAppContext) {
        let dir = temp_dir("pick");
        let (handle, _) = open(cx, &dir);
        cx.update_window(handle.into(), |_, window, cx| {
            window.render_frame(cx);
            assert!(window.find("page-themes").visible());
            assert!(window.find("theme-list").visible());
            // quick changes: the last one wins
            for id in ["theme-pearl", "mode-light", "mode-dark", "theme-onyx", "mode-light"] {
                window.click(id, cx);
            }
            window.render_frame(cx);
        })
        .unwrap();
        cx.update(|cx| {
            assert_eq!(cx.hub_theme().id(), "onyx");
            assert!(!cx.hub_theme().is_dark());
        });
        let config = hub_core::HubPaths::under(&dir).config_dir;
        wait_until(cx, |_| {
            let saved = hub_core::Settings::load(&config).get();
            saved.theme.as_deref() == Some("onyx") && saved.mode.as_deref() == Some("light")
        });
        let settings = cx.update(|cx| backend(cx).settings.clone());
        assert_eq!(settings.get().theme.as_deref(), Some("onyx"));
        std::fs::remove_dir_all(&dir).ok();
    }

    #[gpui::test]
    fn picking_the_theme_in_use_saves_nothing(cx: &mut TestAppContext) {
        let dir = temp_dir("same");
        let (handle, _) = open(cx, &dir);
        cx.update_window(handle.into(), |_, window, cx| {
            window.render_frame(cx);
            window.click("theme-legacy", cx);
        })
        .unwrap();
        cx.run_until_parked();
        let settings = cx.update(|cx| backend(cx).settings.clone());
        assert_eq!(settings.get().theme, None);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[gpui::test]
    fn choosing_a_language_switches_and_saves_it(cx: &mut TestAppContext) {
        // the locale is process-wide
        crate::test_support::switch_locale_alone();
        let dir = temp_dir("lang");
        let (_, page) = open(cx, &dir);
        page.update(cx, |page, cx| page.choose_language("fr", cx));
        assert_eq!(hub_i18n::locale(), "fr");
        page.update(cx, |page, cx| page.choose_language("xx", cx));
        assert_eq!(hub_i18n::locale(), "fr");
        let settings = cx.update(|cx| backend(cx).settings.clone());
        wait_until(cx, |_| settings.get().locale.as_deref() == Some("fr"));
        cx.update(|cx| i18n::set_locale("en", cx));
        std::fs::remove_dir_all(&dir).ok();
    }
}
