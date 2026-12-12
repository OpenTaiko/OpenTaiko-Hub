//! Home tab: sub-tab bar and the sub-pages.

use gpui_kit::{
    AnyElement, App, AppContext as _, Context, Entity, InteractiveElement as _, IntoElement, ParentElement as _,
    Render, Styled as _, Subscription, TestSupportExt as _, Window, assets::IconName, component::v_flex,
};
use hub_core::{BuildChannel, Instance};
use hub_model::versions::is_version_at_least;

use crate::{
    components::{TabItem, tab_bar},
    i18n::t,
    instances::InstanceStore,
    pages::{
        assets::{AssetKind, AssetsPage},
        docs::DocsPage,
        saves::SavesPage,
    },
};

pub mod overview;

use overview::Overview;

/// Sub-tabs of Home, in bar order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HomeTab {
    Overview,
    Skins,
    Characters,
    Puchicharas,
    Docs,
    Saves,
}

impl HomeTab {
    pub const ALL: [HomeTab; 6] = [
        HomeTab::Overview,
        HomeTab::Skins,
        HomeTab::Characters,
        HomeTab::Puchicharas,
        HomeTab::Docs,
        HomeTab::Saves,
    ];

    /// Position in the bar; the tab element id is `home-tab-{index}`.
    pub fn index(self) -> usize {
        self as usize
    }

    pub fn from_index(index: usize) -> Option<HomeTab> {
        Self::ALL.get(index).copied()
    }

    /// The asset kind of the three asset tabs.
    pub fn asset_kind(self) -> Option<AssetKind> {
        match self {
            HomeTab::Skins => Some(AssetKind::Skins),
            HomeTab::Characters => Some(AssetKind::Characters),
            HomeTab::Puchicharas => Some(AssetKind::Puchicharas),
            _ => None,
        }
    }
}

/// Which optional sub-tabs the selected instance offers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HomeTabs {
    /// Skins, characters, puchicharas: a stable build is installed.
    pub assets: bool,
    /// Docs: the build is 0.6.1 or later.
    pub docs: bool,
    /// Saves: any build is installed.
    pub saves: bool,
}

impl HomeTabs {
    pub const ALL: HomeTabs = HomeTabs {
        assets: true,
        docs: true,
        saves: true,
    };

    pub fn offers(self, tab: HomeTab) -> bool {
        match tab {
            HomeTab::Overview => true,
            HomeTab::Skins | HomeTab::Characters | HomeTab::Puchicharas => self.assets,
            HomeTab::Docs => self.docs,
            HomeTab::Saves => self.saves,
        }
    }
}

impl HomeTabs {
    pub const NONE: HomeTabs = HomeTabs {
        assets: false,
        docs: false,
        saves: false,
    };

    /// What the selected instance offers, from its channel and detected version.
    pub fn for_instance(instance: Option<&Instance>, version: Option<&str>) -> HomeTabs {
        let Some(instance) = instance else {
            return HomeTabs::NONE;
        };
        HomeTabs {
            assets: instance.channel != Some(BuildChannel::Experimental) && version.is_some(),
            docs: is_version_at_least(version, "0.6.1"),
            // any installed build has saves
            saves: version.is_some(),
        }
    }

    /// For the selected instance of the store; all tabs without a store.
    pub fn from_store(cx: &App) -> HomeTabs {
        match InstanceStore::try_global(cx) {
            Some(store) => {
                let store = store.read(cx);
                let active = store.active();
                HomeTabs::for_instance(active, active.and_then(|inst| store.version(&inst.id)))
            }
            None => HomeTabs::ALL,
        }
    }
}

pub struct HomePage {
    tab: HomeTab,
    available: HomeTabs,
    overview: Entity<Overview>,
    /// Created the first time an asset tab opens, then kept.
    assets: Option<Entity<AssetsPage>>,
    /// Created when shown, dropped when left.
    docs: Option<Entity<DocsPage>>,
    saves: Option<Entity<SavesPage>>,
    /// keeps `available` in step with the selected instance
    _instances: Option<Subscription>,
    /// passes the latest release on to the asset tabs
    _overview: Subscription,
}

impl HomePage {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let instances = InstanceStore::try_global(cx).map(|store| {
            cx.observe_in(&store, window, |this, _, window, cx| {
                let available = HomeTabs::from_store(cx);
                if available != this.available {
                    this.set_available(available, window, cx);
                }
            })
        });
        let overview = cx.new(|cx| Overview::new(window, cx));
        let latest = cx.observe(&overview, |this: &mut Self, _, cx| this.pass_latest_version(cx));
        Self {
            tab: HomeTab::Overview,
            available: HomeTabs::from_store(cx),
            overview,
            assets: None,
            docs: None,
            saves: None,
            _instances: instances,
            _overview: latest,
        }
    }

    /// The latest game release as the overview read it, for the skin chips.
    fn pass_latest_version(&mut self, cx: &mut Context<Self>) {
        let latest = self.overview.read(cx).latest_version().map(String::from);
        if let Some(assets) = &self.assets {
            assets.update(cx, |page, cx| page.set_latest_game_version(latest, cx));
        }
    }

    /// The sub-tabs offered now.
    pub fn available(&self) -> HomeTabs {
        self.available
    }

    pub fn tab(&self) -> HomeTab {
        self.tab
    }

    pub fn overview(&self) -> &Entity<Overview> {
        &self.overview
    }

    pub fn assets(&self) -> Option<&Entity<AssetsPage>> {
        self.assets.as_ref()
    }

    /// Shows a sub-tab; one the instance does not offer shows the overview.
    pub fn select(&mut self, tab: HomeTab, window: &mut Window, cx: &mut Context<Self>) {
        let tab = if self.available.offers(tab) {
            tab
        } else {
            HomeTab::Overview
        };
        self.tab = tab;
        if let Some(kind) = tab.asset_kind() {
            match &self.assets {
                Some(assets) => assets.update(cx, |page, cx| page.set_kind(kind, cx)),
                None => {
                    self.assets = Some(cx.new(|cx| AssetsPage::new(kind, window, cx)));
                    self.pass_latest_version(cx);
                }
            }
        }
        self.docs = match (tab, self.docs.take()) {
            (HomeTab::Docs, Some(docs)) => Some(docs),
            (HomeTab::Docs, None) => Some(cx.new(|cx| DocsPage::new(window, cx))),
            _ => None,
        };
        self.saves = match (tab, self.saves.take()) {
            (HomeTab::Saves, Some(saves)) => Some(saves),
            (HomeTab::Saves, None) => Some(cx.new(|cx| SavesPage::new(window, cx))),
            _ => None,
        };
        cx.notify();
    }

    /// Sets the sub-tabs the instance offers, leaving one that went away.
    // the asset page stays: running installs still report through it
    pub fn set_available(&mut self, available: HomeTabs, window: &mut Window, cx: &mut Context<Self>) {
        self.available = available;
        let tab = self.tab;
        self.select(tab, window, cx);
    }

    fn tab_items(&self) -> Vec<TabItem> {
        let mut items = vec![TabItem::new(
            HomeTab::Overview.index(),
            IconName::House,
            t("home.tab.overview"),
        )];
        if self.available.assets {
            items.push(TabItem::new(
                HomeTab::Skins.index(),
                IconName::Palette,
                t("assets.tab.skins"),
            ));
            items.push(TabItem::new(
                HomeTab::Characters.index(),
                IconName::User,
                t("assets.tab.characters"),
            ));
            items.push(TabItem::new(
                HomeTab::Puchicharas.index(),
                IconName::Contrast,
                t("assets.tab.puchicharas"),
            ));
        }
        if self.available.docs {
            items.push(TabItem::new(HomeTab::Docs.index(), IconName::Book, t("docs.title")));
        }
        if self.available.saves {
            items.push(TabItem::new(HomeTab::Saves.index(), IconName::Save, t("saves.tab")));
        }
        items
    }

    fn content(&self) -> AnyElement {
        match self.tab {
            HomeTab::Overview => self.overview.clone().into_any_element(),
            HomeTab::Skins | HomeTab::Characters | HomeTab::Puchicharas => self
                .assets
                .clone()
                .map(IntoElement::into_any_element)
                .unwrap_or_else(|| self.overview.clone().into_any_element()),
            HomeTab::Docs => self
                .docs
                .clone()
                .map(IntoElement::into_any_element)
                .unwrap_or_else(|| self.overview.clone().into_any_element()),
            HomeTab::Saves => self
                .saves
                .clone()
                .map(IntoElement::into_any_element)
                .unwrap_or_else(|| self.overview.clone().into_any_element()),
        }
    }
}

impl Render for HomePage {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let this = cx.entity().downgrade();
        let bar = tab_bar(
            "home-tab",
            self.tab_items(),
            self.tab.index(),
            move |index, window, cx| {
                if let Some(tab) = HomeTab::from_index(index) {
                    this.update(cx, |home, cx| home.select(tab, window, cx)).ok();
                }
            },
            cx,
        );
        v_flex()
            .id("page-home")
            .w_full()
            .flex_1()
            .min_h_0()
            .gap_4()
            .child(bar)
            // docs take the height left; other sub-pages size to content
            .child(v_flex().w_full().flex_1().min_h_0().child(self.content()))
            .test_support()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui_kit as gpui;
    use gpui_kit::TestAppContext;

    #[gpui::test]
    fn asset_page_outlives_its_tabs(cx: &mut TestAppContext) {
        let (handle, home) = crate::test_support::open_window(cx, |window, cx| cx.new(|cx| HomePage::new(window, cx)));
        cx.update_window(handle.into(), |_, window, cx| {
            home.update(cx, |home, cx| {
                home.set_available(HomeTabs::ALL, window, cx);
                home.select(HomeTab::Characters, window, cx);
                assert!(home.assets().is_some());
                home.set_available(HomeTabs::NONE, window, cx);
                assert_eq!(home.tab(), HomeTab::Overview);
                assert!(home.assets().is_some());
            });
        })
        .unwrap();
    }
}
