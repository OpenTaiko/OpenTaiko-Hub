//! Hub update check.

use std::cmp::Ordering;

use gpui_kit::{
    AnyElement, Context, FontWeight, InteractiveElement as _, IntoElement, ParentElement as _, Render, SharedString,
    Styled as _, Task, TestSupportExt as _, Window, assets::IconName, component::h_flex, div,
};
use hub_model::{
    repos::{HUB_REPO, api_url, page_url},
    validate::valid_release,
    versions::compare_versions,
};

use crate::{
    components::{ButtonKind, Toast, card, hub_button, icon_button, push_toast},
    i18n::{t, t_args},
    runtime,
    state::backend,
};

pub const CURRENT_VERSION: &str = hub_core::paths::VERSION;

/// True when `latest` is a newer version than `current`; compared as versions.
pub fn is_outdated(latest: &str, current: &str) -> bool {
    compare_versions(latest, current) == Some(Ordering::Greater)
}

/// A release tag without its leading `v`.
pub fn tag_version(tag: &str) -> &str {
    tag.strip_prefix(['v', 'V']).unwrap_or(tag)
}

/// The latest Hub release's version (`tag_name` without `v`).
async fn fetch_latest_hub_version(cache_dir: std::path::PathBuf) -> hub_core::Result<String> {
    let url = format!("{}/releases/latest", api_url(&HUB_REPO));
    let bytes = hub_core::download::fetch_cached(&cache_dir, &url, false).await?;
    let raw: serde_json::Value = serde_json::from_slice(&bytes)
        .map_err(|e| hub_core::Error::from(format!("Unexpected answer from {url}: {e}")))?;
    let release = valid_release(&raw)?;
    Ok(tag_version(&release.tag_name).to_string())
}

/// The update check, shown under the Home overview.
pub struct HubVersionCheck {
    latest: Option<String>,
    failed: bool,
    task: Option<Task<()>>,
}

impl HubVersionCheck {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let mut check = Self {
            latest: None,
            failed: false,
            task: None,
        };
        check.fetch(window, cx);
        check
    }

    pub fn outdated(&self) -> bool {
        self.latest
            .as_deref()
            .is_some_and(|latest| is_outdated(latest, CURRENT_VERSION))
    }

    /// Reads the latest release again.
    pub fn fetch(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.failed = false;
        cx.notify();
        if cfg!(test) {
            return;
        }
        let cache = backend(cx).paths.cache_dir.clone();
        self.task = Some(runtime::spawn_on_window(
            window,
            cx,
            fetch_latest_hub_version(cache),
            |this, out, window, cx| this.set_latest(runtime::settled(out), window, cx),
        ));
    }

    /// Applies a fetch result; warns once when the Hub is outdated.
    pub fn set_latest(&mut self, result: hub_core::Result<String>, window: &mut Window, cx: &mut Context<Self>) {
        match result {
            Ok(version) => {
                self.latest = Some(version);
                if self.outdated() {
                    push_toast(window, cx, Toast::warning(t("hub.warn.outdated_toast")));
                }
            }
            // no toast: offline, Home reports the same failed connection
            Err(error) => {
                log::error!("Hub update check failed: {error}");
                self.failed = true;
            }
        }
        cx.notify();
    }

    fn status(&self, cx: &mut Context<Self>) -> AnyElement {
        let row = h_flex().items_center().gap_4();
        if self.failed {
            return row
                .child(t("hub.status.fetch_failed"))
                .child(
                    icon_button(
                        "hub-version-retry",
                        ButtonKind::Blue,
                        IconName::RotateCw,
                        "common.retry",
                        cx,
                    )
                    .on_click(cx.listener(|this, _, window, cx| this.fetch(window, cx))),
                )
                .into_any_element();
        }
        match self.latest.clone() {
            None => row.child(t("hub.status.checking")).into_any_element(),
            Some(latest) if self.outdated() => row
                .child(div().font_weight(FontWeight::BOLD).child(t("hub.status.outdated")))
                .child(
                    hub_button("hub-version-update", ButtonKind::Green, cx)
                        .icon(IconName::Download)
                        .label(t_args("hub.button.update", &[("version", latest.into())]))
                        .on_click(|_, _, cx| crate::browser::open_url(page_url(&HUB_REPO, "releases/latest"), cx)),
                )
                .into_any_element(),
            Some(_) => row
                .child(div().font_weight(FontWeight::BOLD).child(t("hub.status.up_to_date")))
                .into_any_element(),
        }
    }
}

impl Render for HubVersionCheck {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let status = self.status(cx);
        // a proper name and the version
        let name: SharedString = format!("OpenTaiko Hub (v{CURRENT_VERSION})").into();
        // at the bottom of the window, or under a longer page
        h_flex()
            .id("hub-version")
            .flex_none()
            .w_full()
            .flex_wrap()
            .justify_between()
            .gap_4()
            .child(
                card(cx)
                    .id("hub-version-number")
                    .p_4()
                    .font_weight(FontWeight::BOLD)
                    .child(name)
                    .test_support(),
            )
            .child(card(cx).id("hub-version-status").p_4().child(status).test_support())
            .test_support()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui_kit as gpui;
    use gpui_kit::{AppContext as _, TestAppContext, test::TestWindowExt as _};

    #[test]
    fn versions_compare_as_numbers() {
        assert!(is_outdated("0.4.1", "0.4.0"));
        assert!(is_outdated("0.10.0", "0.9.9"));
        assert!(!is_outdated("0.4.0", "0.4.0"));
        // a newer local build is not outdated
        assert!(!is_outdated("0.3.5", "0.4.0"));
        assert!(!is_outdated("garbage", "0.4.0"));
        assert_eq!(tag_version("v0.4.0"), "0.4.0");
        assert_eq!(tag_version("0.4.0"), "0.4.0");
    }

    #[gpui::test]
    fn an_outdated_hub_offers_the_update(cx: &mut TestAppContext) {
        let (handle, check) =
            crate::test_support::open_window(cx, |window, cx| cx.new(|cx| HubVersionCheck::new(window, cx)));
        cx.update_window(handle.into(), |_, window, cx| {
            check.update(cx, |check, cx| check.set_latest(Ok("999.0.0".into()), window, cx));
            window.render_frame(cx);
            assert!(window.find("hub-version-update").visible());
            assert!(window.find("hub-version-number").visible());
            // the outdated warning
            assert!(window.find("notification").visible());
            check.update(cx, |check, cx| {
                check.set_latest(Err(hub_core::Error::from("offline")), window, cx)
            });
            window.render_frame(cx);
            assert!(window.find("hub-version-retry").visible());
        })
        .unwrap();
    }
}
