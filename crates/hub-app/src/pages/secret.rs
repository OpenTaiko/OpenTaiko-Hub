//! Secrets tab: a code box that looks for a file on the Hub's secret site.

use std::{future::Future, pin::Pin, rc::Rc, sync::Arc, time::Duration};

use gpui_kit::{
    AppContext as _, Context, Entity, FontWeight, InteractiveElement as _, IntoElement, ParentElement as _, Render,
    StatefulInteractiveElement as _, Styled as _, Subscription, Task, TestSupportExt as _, Window,
    component::{
        input::{Input, InputEvent, InputState},
        v_flex,
    },
    div, px,
};

use crate::{browser::open_url_logged, runtime, theme::rgb};

const SITE: &str = "https://opentaiko.neocities.org/";
/// How long the box stays coloured after a try.
const FLASH: Duration = Duration::from_secs(2);

/// None: the site could not be asked.
type Exists = Arc<dyn Fn(String) -> Pin<Box<dyn Future<Output = Option<bool>> + Send>> + Send + Sync>;
type Opener = Rc<dyn Fn(&str)>;

/// Box colour after a try.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Flash {
    None,
    Found,
    Missing,
}

/// URL-safe base64 without padding, as the site names its files.
fn base64_url(bytes: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let n = u32::from(chunk[0]) << 16
            | u32::from(*chunk.get(1).unwrap_or(&0)) << 8
            | u32::from(*chunk.get(2).unwrap_or(&0));
        for i in 0..=chunk.len() {
            out.push(ALPHABET[((n >> (18 - 6 * i)) & 63) as usize] as char);
        }
    }
    out
}

/// File name of a code: its Latin-1 bytes in URL-safe base64.
/// None for an empty code or one with characters beyond Latin-1.
pub fn secret_key(code: &str) -> Option<String> {
    if code.is_empty() {
        return None;
    }
    let bytes: Option<Vec<u8>> = code.chars().map(|c| u8::try_from(u32::from(c)).ok()).collect();
    bytes.map(|bytes| base64_url(&bytes))
}

/// Address of the file for a key.
pub fn secret_url(key: &str) -> String {
    format!("{SITE}{key}.zip")
}

/// Asks the site whether the file exists; None when it could not be asked.
async fn site_has(url: String) -> Option<bool> {
    hub_core::http::exists(&url)
        .await
        .map_err(|e| log::warn!("Could not check the secret: {e}"))
        .ok()
}

/// Secrets tab.
pub struct SecretPage {
    input: Entity<InputState>,
    flash: Flash,
    exists: Exists,
    open: Opener,
    check: Option<Task<()>>,
    reset: Option<Task<()>>,
    _subscription: Subscription,
}

impl SecretPage {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        Self::with_hooks(
            window,
            cx,
            Arc::new(|url| Box::pin(site_has(url))),
            Rc::new(|url: &str| open_url_logged(url)),
        )
    }

    fn with_hooks(window: &mut Window, cx: &mut Context<Self>, exists: Exists, open: Opener) -> Self {
        let input = cx.new(|cx| InputState::new(window, cx));
        let subscription = cx.subscribe(&input, |this, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::PressEnter { .. }) {
                this.submit(cx);
            }
        });
        Self {
            input,
            flash: Flash::None,
            exists,
            open,
            check: None,
            reset: None,
            _subscription: subscription,
        }
    }

    pub fn flash(&self) -> Flash {
        self.flash
    }

    /// Looks for the typed code; opens the file when the site has it.
    pub fn submit(&mut self, cx: &mut Context<Self>) {
        let code = self.input.read(cx).value();
        let Some(key) = secret_key(&code) else {
            return;
        };
        let url = secret_url(&key);
        let ask = (self.exists)(url.clone());
        self.check = Some(runtime::spawn_on(cx, ask, move |this, result, cx| {
            // no answer: the box stays as it is
            let Some(found) = result.ok().flatten() else {
                return;
            };
            this.flash = if found { Flash::Found } else { Flash::Missing };
            if found {
                (this.open)(&url);
            }
            this.reset = Some(cx.spawn(async move |this, cx| {
                cx.background_executor().timer(FLASH).await;
                this.update(cx, |this, cx| {
                    this.flash = Flash::None;
                    cx.notify();
                })
                .ok();
            }));
            cx.notify();
        }));
    }
}

impl Render for SecretPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let background = match self.flash {
            Flash::None => rgb(0xFFFFFF),
            Flash::Found => rgb(0x96FF96),
            Flash::Missing => rgb(0xFF9696),
        };
        let height = (window.viewport_size().height - px(56.)).max(px(120.));
        let field = div()
            .id("secret-field")
            .w(px(180.))
            .px_1()
            .py(px(2.))
            .bg(background)
            .border_1()
            .border_color(rgb(0x888888))
            .rounded(px(2.))
            .text_color(rgb(0x000000))
            .child(Input::new(&self.input).appearance(false).text_color(rgb(0x000000)))
            .test_support();
        let button = div()
            .id("secret-button")
            .m(px(5.))
            .p(px(5.))
            .rounded(px(4.))
            .bg(rgb(0xFFFFFF))
            .text_color(rgb(0x000000))
            .text_size(px(21.333))
            .font_weight(FontWeight::NORMAL)
            .cursor_pointer()
            .child("???")
            .on_click(cx.listener(|this, _, _, cx| this.submit(cx)))
            .test_support();
        div()
            .id("page-secret")
            .flex()
            .items_center()
            .justify_center()
            .w_full()
            .h(height)
            .mt(px(4.))
            .pl(px(13.))
            .pr(px(20.))
            .bg(rgb(0x000000))
            .border(px(3.))
            .border_color(rgb(0x1F1F1F))
            .rounded(px(2.))
            .child(v_flex().items_center().child(field).child(button))
            .test_support()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui_kit as gpui;
    use gpui_kit::{TestAppContext, WindowHandle, component::Root, test::TestWindowExt as _};
    use std::cell::RefCell;

    type Opened = Rc<RefCell<Vec<String>>>;

    fn open(cx: &mut TestAppContext, found: Option<bool>) -> (WindowHandle<Root>, Entity<SecretPage>, Opened) {
        let opened = Opened::default();
        let sink = opened.clone();
        let (handle, page) = crate::test_support::open_window(cx, move |window, cx| {
            cx.new(|cx| {
                SecretPage::with_hooks(
                    window,
                    cx,
                    Arc::new(move |_| Box::pin(async move { found })),
                    Rc::new(move |url| sink.borrow_mut().push(url.to_string())),
                )
            })
        });
        (handle, page, opened)
    }

    fn type_code(cx: &mut TestAppContext, handle: WindowHandle<Root>, page: &Entity<SecretPage>, code: &str) {
        let input = page.read_with(cx, |page, _| page.input.clone());
        cx.update_window(handle.into(), |_, window, cx| {
            input.update(cx, |state, cx| state.set_value(code.to_string(), window, cx));
        })
        .unwrap();
    }

    fn wait_for_flash(cx: &mut TestAppContext, page: &Entity<SecretPage>) {
        cx.executor().allow_parking();
        for _ in 0..400 {
            cx.run_until_parked();
            if page.read_with(cx, |page, _| page.flash() != Flash::None) {
                return;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        panic!("the check did not finish");
    }

    #[test]
    fn codes_become_url_safe_file_names() {
        assert_eq!(secret_key("a").as_deref(), Some("YQ"));
        assert_eq!(secret_key("ab").as_deref(), Some("YWI"));
        assert_eq!(secret_key("abc").as_deref(), Some("YWJj"));
        assert_eq!(secret_key("hello").as_deref(), Some("aGVsbG8"));
        // 0xFB 0xFF encode as "+/8=" in the standard alphabet
        assert_eq!(secret_key("\u{fb}\u{ff}").as_deref(), Some("-_8"));
        assert_eq!(secret_key(""), None);
        assert_eq!(secret_key("é"), Some("6Q".into()));
        assert_eq!(secret_key("日本"), None);
        assert_eq!(secret_url("YQ"), "https://opentaiko.neocities.org/YQ.zip");
    }

    #[gpui::test]
    fn a_found_code_opens_its_file_and_turns_the_box_green(cx: &mut TestAppContext) {
        let (handle, page, opened) = open(cx, Some(true));
        cx.update_window(handle.into(), |_, window, cx| {
            window.render_frame(cx);
            assert!(window.find("page-secret").visible());
            assert!(window.find("secret-field").visible());
        })
        .unwrap();
        type_code(cx, handle, &page, "hello");
        cx.update_window(handle.into(), |_, window, cx| window.click("secret-button", cx))
            .unwrap();
        wait_for_flash(cx, &page);
        assert_eq!(page.read_with(cx, |page, _| page.flash()), Flash::Found);
        assert_eq!(
            opened.borrow().as_slice(),
            ["https://opentaiko.neocities.org/aGVsbG8.zip"]
        );
        cx.executor().advance_clock(FLASH + Duration::from_millis(1));
        cx.run_until_parked();
        assert_eq!(page.read_with(cx, |page, _| page.flash()), Flash::None);
    }

    #[gpui::test]
    fn a_missing_code_turns_the_box_red_and_opens_nothing(cx: &mut TestAppContext) {
        let (handle, page, opened) = open(cx, Some(false));
        type_code(cx, handle, &page, "nothing");
        page.update(cx, |page, cx| page.submit(cx));
        wait_for_flash(cx, &page);
        assert_eq!(page.read_with(cx, |page, _| page.flash()), Flash::Missing);
        assert!(opened.borrow().is_empty());
    }

    #[gpui::test]
    fn an_unreachable_site_leaves_the_box_white(cx: &mut TestAppContext) {
        let (handle, page, opened) = open(cx, None);
        type_code(cx, handle, &page, "offline");
        page.update(cx, |page, cx| page.submit(cx));
        let check = page.update(cx, |page, _| page.check.take()).unwrap();
        crate::test_support::await_in(cx, check);
        cx.run_until_parked();
        assert_eq!(page.read_with(cx, |page, _| page.flash()), Flash::None);
        assert!(page.read_with(cx, |page, _| page.reset.is_none()));
        assert!(opened.borrow().is_empty());
    }

    #[gpui::test]
    fn an_empty_box_does_nothing(cx: &mut TestAppContext) {
        let (_, page, opened) = open(cx, Some(true));
        page.update(cx, |page, cx| page.submit(cx));
        cx.run_until_parked();
        assert_eq!(page.read_with(cx, |page, _| page.flash()), Flash::None);
        assert!(opened.borrow().is_empty());
    }
}
