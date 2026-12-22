//! Turning circle for running work.

use std::time::Duration;

use gpui_kit::{
    AnyElement, App, Easing, Hsla, IntoElement as _, Pixels, Styled as _, TimedTransformation, Transformation,
    assets::IconName, prelude::*, svg,
};

/// Time of one turn.
const TURN: Duration = Duration::from_millis(800);

/// A spinner of `size`, still under reduced motion.
// turned while presenting: no view is drawn again
pub fn spinner(size: Pixels, color: Hsla, cx: &App) -> AnyElement {
    svg()
        .path(IconName::LoaderCircle.path())
        .flex_none()
        .size(size)
        .text_color(color)
        .when(!cx.reduce_motion(), |this| {
            this.with_timed_transformation(
                TimedTransformation::rotation(TURN, Transformation::default())
                    .with_easing(Easing::EaseInOut)
                    .with_max_fps(30.),
            )
        })
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::init_app;
    use gpui_kit as gpui;
    use gpui_kit::{Context, Render, TestAppContext, Window, component::spinner::Spinner, px, size, white};

    /// One of the two spinners in a window.
    struct Host {
        ours: bool,
    }

    impl Render for Host {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            if self.ours {
                spinner(px(14.), white(), cx)
            } else {
                Spinner::new().into_any_element()
            }
        }
    }

    #[gpui::test]
    fn turning_asks_for_no_redraw(cx: &mut TestAppContext) {
        init_app(cx);
        cx.update(|cx| cx.set_reduce_motion(false));
        let mut asked = |ours| {
            let handle = cx.open_window(size(px(50.), px(50.)), |_, _| Host { ours });
            cx.run_until_parked();
            cx.update_window(handle.into(), |_, window, cx| {
                window.refresh();
                window.draw(cx).clear(cx);
                window.simulate_next_frame(cx)
            })
            .unwrap()
        };
        assert_eq!(asked(true), 0);
        // the component spinner does ask, so the check works
        assert!(asked(false) > 0);
    }
}
