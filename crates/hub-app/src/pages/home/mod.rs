//! Home tab: sub-tab bar and the sub-pages.

use gpui_kit::{
    AnyView, App, AppContext as _, Context, Entity, InteractiveElement as _, IntoElement, ParentElement as _, Render,
    Styled as _, Subscription, TestSupportExt as _, Window, assets::IconName, component::v_flex,
};
use hub_core::{BuildChannel, Instance};
use hub_model::{assets::AssetType, versions::is_version_at_least};

use crate::{
    components::{TabItem, tab_bar},
    i18n::t,
    instances::InstanceStore,
    pages::{assets::AssetsPage, docs::DocsPage, saves::SavesPage},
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

/// The bar; a tab's position is its element id, `home-tab-{position}`.
const TABS: [(HomeTab, IconName, &str); 6] = [
    (HomeTab::Overview, IconName::House, "home.tab.overview"),
    (HomeTab::Skins, IconName::Palette, "assets.tab.skins"),
    (HomeTab::Characters, IconName::User, "assets.tab.characters"),
    (HomeTab::Puchicharas, IconName::Contrast, "assets.tab.puchicharas"),
    (HomeTab::Docs, IconName::Book, "docs.title"),
    (HomeTab::Saves, IconName::Save, "saves.tab"),
];

impl HomeTab {
    /// Scrolls inside; the shell scrolls the others.
    pub fn fills_height(self) -> bool {
        self.asset_type().is_some()
    }

    fn asset_type(self) -> Option<AssetType> {
        match self {
            HomeTab::Skins => Some(AssetType::Skins),
            HomeTab::Characters => Some(AssetType::Characters),
            HomeTab::Puchicharas => Some(AssetType::Puchicharas),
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
    #[cfg(test)]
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

    /// For the selected instance.
    pub fn from_store(cx: &App) -> HomeTabs {
        let store = InstanceStore::global(cx);
        let store = store.read(cx);
        let active = store.active();
        HomeTabs::for_instance(active, active.and_then(|inst| store.version(&inst.id)))
    }
}

pub struct HomePage {
    tab: HomeTab,
    available: HomeTabs,
    overview: Entity<Overview>,
    /// Created the first time an asset tab opens, then kept.
    assets: Option<Entity<AssetsPage>>,
    /// Docs or Saves, created when shown and dropped when left.
    transient: Option<(HomeTab, AnyView)>,
    /// keeps `available` in step with the selected instance
    _instances: Subscription,
    /// passes the latest release on to the asset tabs
    _overview: Subscription,
}

impl HomePage {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let instances = cx.observe_in(&InstanceStore::global(cx), window, |this, _, window, cx| {
            let available = HomeTabs::from_store(cx);
            if available != this.available {
                this.set_available(available, window, cx);
            }
        });
        let overview = cx.new(|cx| Overview::new(window, cx));
        let latest = cx.observe(&overview, |this: &mut Self, _, cx| this.pass_latest_version(cx));
        Self {
            tab: HomeTab::Overview,
            available: HomeTabs::from_store(cx),
            overview,
            assets: None,
            transient: None,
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

    #[cfg(test)]
    pub fn available(&self) -> HomeTabs {
        self.available
    }

    pub fn tab(&self) -> HomeTab {
        self.tab
    }

    #[cfg(test)]
    pub fn overview(&self) -> &Entity<Overview> {
        &self.overview
    }

    #[cfg(test)]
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
        if let Some(kind) = tab.asset_type() {
            match &self.assets {
                Some(assets) => assets.update(cx, |page, cx| page.set_kind(kind, cx)),
                None => {
                    self.assets = Some(cx.new(|cx| AssetsPage::new(kind, window, cx)));
                    self.pass_latest_version(cx);
                }
            }
        }
        if !matches!(&self.transient, Some((shown, _)) if *shown == tab) {
            self.transient = match tab {
                HomeTab::Docs => Some(cx.new(|cx| DocsPage::new(window, cx)).into()),
                HomeTab::Saves => Some(cx.new(|cx| SavesPage::new(window, cx)).into()),
                _ => None,
            }
            .map(|view| (tab, view));
        }
        cx.notify();
    }

    /// Sets the sub-tabs the instance offers, leaving one that went away.
    // the asset page stays: running installs still report through it
    pub fn set_available(&mut self, available: HomeTabs, window: &mut Window, cx: &mut Context<Self>) {
        self.available = available;
        let tab = self.tab;
        self.select(tab, window, cx);
    }

    fn content(&self) -> Option<AnyView> {
        match self.tab {
            HomeTab::Overview => Some(self.overview.clone().into()),
            HomeTab::Docs | HomeTab::Saves => self.transient.as_ref().map(|(_, view)| view.clone()),
            _ => self.assets.clone().map(AnyView::from),
        }
    }
}

impl Render for HomePage {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let this = cx.entity().downgrade();
        let items = TABS
            .into_iter()
            .enumerate()
            .filter(|(_, (tab, ..))| self.available.offers(*tab))
            .map(|(index, (_, icon, label))| TabItem::new(index, icon, t(label)))
            .collect();
        let bar = tab_bar(
            "home-tab",
            items,
            self.tab as usize,
            move |index, window, cx| {
                this.update(cx, |home, cx| home.select(TABS[index].0, window, cx)).ok();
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
            // the asset table takes the height left; other sub-pages size to content
            .child(v_flex().w_full().flex_1().min_h_0().children(self.content()))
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
