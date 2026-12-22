//! Main view: navigation rail on the left, the selected page on the right.

use gpui_kit::{
    AnyElement, AnyView, App, AppContext as _, ClickEvent, Context, Div, Entity, InteractiveElement as _, IntoElement,
    ParentElement as _, Render, SharedString, Stateful, StatefulInteractiveElement as _, Styled as _, Subscription,
    TestSupportExt as _, Window,
    assets::IconName,
    component::{Icon, h_flex, scroll::ScrollableElement as _, v_flex},
    div,
    prelude::*,
    px, relative,
};

use crate::{
    activity::{ActivityArea, ActivityState},
    background::page_background,
    components::{
        hub_version::HubVersionCheck, instance_bar::InstanceBar, pressable, spinner, tip, title_bar::title_bar,
    },
    i18n::{LocaleFonts as _, t},
    instances::InstanceStore,
    pages::{
        home::{HomePage, HomeTab},
        information::InformationPage,
        links::LinksPage,
        secret::SecretPage,
        songs::SongsPage,
        themes::ThemesPage,
        tools::ToolsPage,
    },
    theme::HubThemeExt as _,
};

/// Source code link of the GitHub tile.
const REPOSITORY_URL: &str = "https://github.com/OpenTaiko/OpenTaiko-Hub";

/// Rail tiles.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tile {
    Home,
    Songs,
    Tools,
    Secrets,
    Information,
    Links,
    Themes,
}

const MAIN_TILES: [Tile; 4] = [Tile::Home, Tile::Songs, Tile::Tools, Tile::Secrets];
const TRAIL_TILES: [Tile; 3] = [Tile::Information, Tile::Links, Tile::Themes];

impl Tile {
    /// Element name (`nav-{name}`), icon, label and tooltip keys.
    fn look(self) -> (&'static str, IconName, &'static str, &'static str) {
        match self {
            Tile::Home => ("home", IconName::House, "nav.home", "nav.tooltip.home"),
            Tile::Songs => ("songs", IconName::Music, "nav.songlist", "nav.tooltip.songlist"),
            Tile::Tools => ("tools", IconName::Wrench, "nav.tools", "nav.tooltip.tools"),
            Tile::Secrets => (
                "secrets",
                IconName::CircleQuestionMark,
                "nav.secrets",
                "nav.tooltip.secrets",
            ),
            Tile::Information => (
                "information",
                IconName::FileText,
                "nav.information",
                "nav.tooltip.information",
            ),
            Tile::Links => ("links", IconName::Globe, "nav.links", "nav.tooltip.links"),
            Tile::Themes => ("themes", IconName::Settings, "nav.themes", "nav.tooltip.themes"),
        }
    }

    /// The busy area whose spinner the tile shows.
    fn area(self) -> Option<ActivityArea> {
        match self {
            Tile::Home => Some(ActivityArea::Home),
            Tile::Songs => Some(ActivityArea::Songs),
            _ => None,
        }
    }
}

pub struct Shell {
    tile: Tile,
    instance_bar: Entity<InstanceBar>,
    /// Created once the instance list is read, then kept for the whole run.
    home: Option<Entity<HomePage>>,
    /// The update check, under the overview; created with it.
    hub_version: Option<Entity<HubVersionCheck>>,
    /// Created the first time Songs shows, then kept so its downloads go on.
    songs: Option<Entity<SongsPage>>,
    /// The other pages, created when shown and dropped when left.
    transient: Option<(Tile, AnyView)>,
    _subscriptions: Vec<Subscription>,
}

impl Shell {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let store = InstanceStore::global(cx);
        let mut shell = Self {
            tile: Tile::Home,
            instance_bar: cx.new(|cx| InstanceBar::new(window, cx)),
            home: None,
            hub_version: None,
            songs: None,
            transient: None,
            _subscriptions: vec![
                cx.observe_in(&store, window, |this, _, window, cx| this.sync_ready(window, cx)),
                // decoration changes arrive as appearance changes
                cx.observe_window_appearance(window, |_, _, cx| cx.notify()),
            ],
        };
        shell.sync_ready(window, cx);
        shell
    }

    /// Creates Home (and Songs when shown) once the instance list is read.
    fn sync_ready(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.home.is_some() || !InstanceStore::global(cx).read(cx).ready() {
            return;
        }
        let home = cx.new(|cx| HomePage::new(window, cx));
        // sub-tab switches show or hide the update cards
        self._subscriptions.push(cx.observe(&home, |_, _, cx| cx.notify()));
        self.home = Some(home);
        self.hub_version = Some(cx.new(|cx| HubVersionCheck::new(window, cx)));
        self.open_songs(window, cx);
        cx.notify();
    }

    fn open_songs(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.tile == Tile::Songs && self.home.is_some() && self.songs.is_none() {
            self.songs = Some(cx.new(|cx| SongsPage::new(window, cx)));
        }
    }

    #[cfg(test)]
    pub fn home(&self) -> Option<&Entity<HomePage>> {
        self.home.as_ref()
    }

    #[cfg(test)]
    pub fn hub_version(&self) -> Option<&Entity<HubVersionCheck>> {
        self.hub_version.as_ref()
    }

    #[cfg(test)]
    pub fn songs(&self) -> Option<&Entity<SongsPage>> {
        self.songs.as_ref()
    }

    pub fn select(&mut self, tile: Tile, window: &mut Window, cx: &mut Context<Self>) {
        self.tile = tile;
        self.open_songs(window, cx);
        let keep = matches!(&self.transient, Some((shown, _)) if *shown == tile);
        if !keep {
            self.transient = match tile {
                Tile::Home | Tile::Songs => None,
                Tile::Tools => Some(cx.new(|cx| ToolsPage::new(window, cx)).into()),
                Tile::Secrets => Some(cx.new(|cx| SecretPage::new(window, cx)).into()),
                Tile::Information => Some(cx.new(|cx| InformationPage::new(window, cx)).into()),
                Tile::Links => Some(cx.new(|cx| LinksPage::new(window, cx)).into()),
                Tile::Themes => Some(cx.new(|cx| ThemesPage::new(window, cx)).into()),
            }
            .map(|view| (tile, view));
        }
        cx.notify();
    }

    fn rail_tile(&self, tile: Tile, cx: &mut Context<Self>) -> AnyElement {
        let hub = cx.hub_theme();
        let (name, icon, label, tooltip) = tile.look();
        let active = self.tile == tile;
        let busy = tile.area().is_some_and(|area| ActivityState::global(cx).is_busy(area));
        let (active_bg, active_text, hover) = (hub.active_bg(), hub.active_text(), hub.hover_tint());
        let color = if active { active_text } else { hub.text() };
        let select = cx.listener(move |this, _: &ClickEvent, window, cx| this.select(tile, window, cx));
        rail_button(format!("nav-{name}"), tooltip, select, cx)
            .gap_1()
            .py_1()
            .map(|this| {
                if active {
                    this.bg(active_bg).text_color(active_text)
                } else {
                    this.hover(move |s| s.bg(hover))
                }
            })
            .child(
                div()
                    .relative()
                    .child(Icon::new(icon).size(px(20.)))
                    .when(busy, |this| {
                        this.child(
                            div()
                                .id(SharedString::from(format!("nav-busy-{name}")))
                                .absolute()
                                .top(px(-6.))
                                .right(px(-14.))
                                .child(spinner(px(11.), color, cx))
                                .test_support(),
                        )
                    }),
            )
            .child(
                div()
                    .w_full()
                    .px_1()
                    .text_size(px(12.))
                    .line_height(px(16.))
                    .font_weight(gpui_kit::FontWeight::BOLD)
                    .text_center()
                    .child(t(label)),
            )
            .test_support()
            .into_any_element()
    }

    fn github_tile(&self, cx: &mut Context<Self>) -> AnyElement {
        let hover = cx.hub_theme().hover_tint();
        let open = |_: &ClickEvent, _: &mut Window, cx: &mut App| crate::browser::open_url(REPOSITORY_URL, cx);
        rail_button("nav-github", "nav.tooltip.github", open, cx)
            .hover(move |s| s.bg(hover))
            .child(Icon::new(IconName::Github).size(px(24.)))
            .test_support()
            .into_any_element()
    }

    fn rail(&self, cx: &mut Context<Self>) -> AnyElement {
        let bg = cx.hub_theme().card_bg();
        let mut main = Vec::new();
        for tile in MAIN_TILES {
            main.push(self.rail_tile(tile, cx));
        }
        let mut trail = Vec::new();
        for tile in TRAIL_TILES {
            trail.push(self.rail_tile(tile, cx));
        }
        v_flex()
            .id("rail")
            .flex_none()
            .w(px(80.))
            .h_full()
            .overflow_hidden()
            .gap_1()
            .bg(bg)
            .child(v_flex().flex_1().min_h_0().justify_center().gap_1().children(main))
            .child(
                v_flex()
                    .flex_shrink(1.)
                    .min_h_0()
                    .gap_1()
                    .children(trail)
                    .child(self.github_tile(cx)),
            )
            .into_any_element()
    }

    /// Pages that take the height left and scroll inside; the shell scrolls the others.
    fn fills_height(&self, cx: &App) -> bool {
        match self.tile {
            Tile::Songs | Tile::Information => true,
            Tile::Home => self
                .home
                .as_ref()
                .is_some_and(|home| home.read(cx).tab().fills_height()),
            _ => false,
        }
    }

    fn page(&self, cx: &App) -> Option<AnyElement> {
        match self.tile {
            Tile::Home => self.home.clone().map(|home| {
                v_flex()
                    .size_full()
                    .gap_4()
                    .child(self.instance_bar.clone())
                    .child(home.clone())
                    // update cards: overview only
                    .when(home.read(cx).tab() == HomeTab::Overview, |page| {
                        page.children(self.hub_version.clone())
                    })
                    .into_any_element()
            }),
            Tile::Songs => self
                .songs
                .clone()
                .map(|songs| div().size_full().child(songs).into_any_element()),
            _ => self.transient.as_ref().map(|(_, view)| view.clone().into_any_element()),
        }
    }
}

/// Box of a rail tile.
fn rail_button(
    id: impl Into<SharedString>,
    tooltip_key: &str,
    on_press: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    cx: &App,
) -> Stateful<Div> {
    let tile = v_flex()
        .id(id.into())
        .w_full()
        .h(px(80.))
        .min_h(px(56.))
        .flex_shrink(1.)
        .items_center()
        .justify_center()
        .tooltip(tip(t(tooltip_key)));
    pressable(tile, on_press, cx)
}

impl Render for Shell {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let hub = cx.hub_theme();
        let background = page_background(hub, window.scale_factor());
        let (font, text) = (hub.font_base(), hub.text());
        let rail = self.rail(cx);
        let main = div().id("main").flex_1().h_full().min_w_0().p_4();
        let main = if self.fills_height(cx) {
            main.overflow_hidden().children(self.page(cx)).into_any_element()
        } else {
            main.overflow_y_scrollbar().children(self.page(cx)).into_any_element()
        };
        let body = div()
            .id("shell-body")
            .relative()
            .flex_1()
            .min_h_0()
            .w_full()
            .child(background)
            .child(h_flex().absolute().top_0().left_0().size_full().child(rail).child(main));
        v_flex()
            .id("shell")
            .size_full()
            .font_family(font)
            .locale_fonts()
            .line_height(relative(1.5))
            .text_color(text)
            .children(title_bar(window))
            .child(body)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::{self, frame};
    use crate::{
        activity::{ActivityArea, start_job},
        pages::home::{HomeTab, HomeTabs},
    };
    use gpui_kit as gpui;
    use gpui_kit::{TestAppContext, WindowHandle, component::Root, test::TestWindowExt as _};

    fn open(cx: &mut TestAppContext) -> (WindowHandle<Root>, Entity<Shell>) {
        test_support::open_window(cx, |window, cx| cx.new(|cx| Shell::new(window, cx)))
    }

    #[gpui::test]
    fn switching_theme_and_mode_redraws_the_shell(cx: &mut TestAppContext) {
        let (handle, _) = open(cx);
        let mut def = crate::theme::theme_def("legacy");
        def.id = "test";
        def.radius_base = 0.;
        cx.update(|cx| crate::theme::apply(def.clone(), true, cx));
        frame(cx, handle, |window, _| {
            assert!(window.find("page-home").visible());
        });
        cx.update(|cx| {
            use gpui_kit::component::{ActiveTheme as _, Theme};
            let hub = cx.hub_theme();
            assert_eq!(hub.id(), "test");
            assert!(hub.is_dark());
            assert!(Theme::global(cx).is_dark());
            assert_eq!(cx.theme().background, hub.card_bg());
            assert_eq!(cx.theme().radius, px(0.));

            crate::theme::apply(def, false, cx);
            assert!(!Theme::global(cx).is_dark());
            assert_eq!(cx.theme().background, cx.hub_theme().card_bg());
        });
    }

    #[gpui::test]
    fn tiles_switch_pages(cx: &mut TestAppContext) {
        let (handle, shell) = open(cx);
        frame(cx, handle, |window, cx| {
            assert!(window.find("page-home").visible());
            assert!(window.find("instance-bar").visible());
            assert!(window.try_find("page-songs").is_none());

            window.click("nav-songs", cx);
            assert!(window.find("page-songs").visible());
            assert!(window.try_find("page-home").is_none());

            for (tile, page) in [
                ("nav-tools", "page-tools"),
                ("nav-secrets", "page-secret"),
                ("nav-information", "page-information"),
                ("nav-links", "page-links"),
                ("nav-themes", "page-themes"),
            ] {
                window.click(tile, cx);
                assert!(window.find(page).visible(), "{page}");
                assert!(window.try_find("page-songs").is_none());
            }

            window.click("nav-home", cx);
            assert!(window.find("page-home").visible());
        });

        shell.read_with(cx, |shell, _| {
            assert_eq!(shell.tile, Tile::Home);
            // songs stays alive, the transient page is gone
            assert!(shell.songs().is_some());
            assert!(shell.transient.is_none());
        });
    }

    #[gpui::test]
    fn home_sub_tabs_switch_and_keep_assets(cx: &mut TestAppContext) {
        let (handle, shell) = open(cx);
        let home = shell.read_with(cx, |shell, _| shell.home().unwrap().clone());
        // no instance: the overview only
        home.read_with(cx, |home, _| assert_eq!(home.available(), HomeTabs::NONE));
        attach_game(cx);
        wait_until_all_tabs(cx, &home);
        frame(cx, handle, |window, cx| {
            assert!(window.find("page-overview").visible());
            assert!(window.find("hub-version").visible());

            window.click("home-tab-1", cx);
            assert!(window.find("page-assets").visible());
            assert!(window.try_find("page-overview").is_none());
            // update cards: overview only
            assert!(window.try_find("hub-version").is_none());

            window.click("home-tab-4", cx);
            assert!(window.find("page-docs").visible());

            window.click("home-tab-5", cx);
            assert!(window.find("page-saves").visible());
            assert!(window.try_find("page-docs").is_none());
            assert!(window.try_find("hub-version").is_none());

            window.click("home-tab-0", cx);
            assert!(window.find("page-overview").visible());
            assert!(window.find("hub-version").visible());
        });

        home.read_with(cx, |home, _| {
            assert_eq!(home.tab(), HomeTab::Overview);
            assert!(home.assets().is_some());
        });
    }

    #[gpui::test]
    fn the_latest_release_reaches_the_asset_tabs(cx: &mut TestAppContext) {
        let (handle, shell) = open(cx);
        let home = shell.read_with(cx, |shell, _| shell.home().unwrap().clone());
        attach_game(cx);
        wait_until_all_tabs(cx, &home);
        let overview = home.read_with(cx, |home, _| home.overview().clone());
        let release = |tag: &str| hub_model::types::GitHubRelease {
            tag_name: tag.into(),
            prerelease: false,
            draft: false,
            assets: Vec::new(),
        };
        // read before the asset tabs open
        overview.update(cx, |o, cx| o.set_latest(Some(release("0.6.1.3")), cx));
        cx.update_window(handle.into(), |_, window, cx| window.click("home-tab-1", cx))
            .unwrap();
        let assets = home.read_with(cx, |home, _| home.assets().unwrap().clone());
        let latest = |cx: &mut TestAppContext| assets.read_with(cx, |a, _| a.latest_game_version().map(String::from));
        assert_eq!(latest(cx).as_deref(), Some("0.6.1.3"));
        // and kept up to date
        overview.update(cx, |o, cx| o.set_latest(Some(release("0.6.2.0")), cx));
        cx.run_until_parked();
        assert_eq!(latest(cx).as_deref(), Some("0.6.2.0"));
    }

    #[gpui::test]
    fn home_waits_for_the_instance_list(cx: &mut TestAppContext) {
        cx.update(|cx| {
            test_support::install_test_backend(cx);
            crate::app::init(cx);
        });
        let handle = cx.open_window(gpui_kit::size(px(1200.), px(700.)), |window, cx| {
            let shell = cx.new(|cx| Shell::new(window, cx));
            Root::new(shell, window, cx)
        });
        frame(cx, handle, |window, _| {
            assert!(window.try_find("page-home").is_none());
            assert!(window.try_find("instance-bar").is_none());
        });
        let store = cx.update(|cx| InstanceStore::global(cx));
        store.update(cx, |store, cx| {
            store.load_blocking();
            cx.notify();
        });
        cx.run_until_parked();
        frame(cx, handle, |window, _| {
            assert!(window.find("page-home").visible());
            assert!(window.find("instance-bar").visible());
            assert!(window.find("hub-version-number").visible());
        });
    }

    fn attach_game(cx: &mut TestAppContext) {
        let dir = test_support::base_dir(cx).join("Game");
        test_support::attach_game(cx, &dir, Some("0.6.1.2"));
    }

    fn wait_until_all_tabs(cx: &mut TestAppContext, home: &Entity<HomePage>) {
        test_support::wait_until(cx, |cx| home.read_with(cx, |home, _| home.available() == HomeTabs::ALL));
    }

    #[gpui::test]
    fn home_tabs_track_the_selected_instance(cx: &mut TestAppContext) {
        let (_, shell) = open(cx);
        let home = shell.read_with(cx, |shell, _| shell.home().unwrap().clone());
        attach_game(cx);
        wait_until_all_tabs(cx, &home);
    }

    #[test]
    fn sub_tabs_follow_the_selected_instance() {
        let mut instance: hub_core::Instance =
            serde_json::from_str(r#"{"id":"a","name":"A","path":"/a","channel":"stable","createdAt":""}"#).unwrap();
        assert_eq!(HomeTabs::for_instance(None, Some("0.6.1.0")), HomeTabs::NONE);
        assert_eq!(HomeTabs::for_instance(Some(&instance), None), HomeTabs::NONE);
        assert_eq!(
            HomeTabs::for_instance(Some(&instance), Some("0.6.0.83")),
            HomeTabs {
                assets: true,
                docs: false,
                saves: true
            }
        );
        assert_eq!(HomeTabs::for_instance(Some(&instance), Some("0.6.1.0")), HomeTabs::ALL);
        instance.channel = Some(hub_core::BuildChannel::Experimental);
        assert_eq!(
            HomeTabs::for_instance(Some(&instance), Some("0.6.1.0")),
            HomeTabs {
                assets: false,
                docs: true,
                saves: true
            }
        );
    }

    #[gpui::test]
    fn client_decorations_add_a_title_bar_above_the_rail(cx: &mut TestAppContext) {
        use gpui_kit::{Decorations, Tiling, size};
        let (handle, _) = open(cx);
        cx.simulate_window_resize(handle.into(), size(px(1130.), px(648.)));
        frame(cx, handle, |window, _| {
            // native frame
            assert!(window.try_find("title-bar").is_none());
        });

        cx.simulate_window_decorations_change(
            handle.into(),
            Decorations::Client {
                tiling: Tiling::default(),
            },
        );
        cx.run_until_parked();
        frame(cx, handle, |window, _| {
            let bar = window.find("title-bar").bounds();
            assert!(window.find("nav-home").visible());
            assert!(window.find("nav-tools").bounds().top() >= bar.bottom());
            // whole rail still fits the minimum height
            let github = window.find("nav-github").bounds();
            assert!(github.bottom() <= window.viewport_size().height, "{github:?}");
            assert!(window.find("page-home").visible());
        });

        cx.simulate_window_decorations_change(handle.into(), Decorations::Server);
        cx.run_until_parked();
        frame(cx, handle, |window, _| {
            assert!(window.try_find("title-bar").is_none());
        });
    }

    #[gpui::test]
    fn busy_areas_show_a_spinner(cx: &mut TestAppContext) {
        let (handle, _) = open(cx);
        let job = cx.update(|cx| start_job(ActivityArea::Songs, None, false, cx));
        frame(cx, handle, |window, _| {
            assert!(window.find("nav-busy-songs").visible());
            assert!(window.try_find("nav-busy-home").is_none());
        });
        cx.update(|cx| job.end(cx));
        frame(cx, handle, |window, _| {
            assert!(window.try_find("nav-busy-songs").is_none());
        });
    }
}
