//! Hall of Fame scores of one chart.

use gpui_kit::{
    App, FontWeight, Hsla, InteractiveElement as _, IntoElement as _, ParentElement as _, SharedString,
    StatefulInteractiveElement as _, Styled as _, Window,
    assets::IconName,
    component::{Icon, WindowExt as _, h_flex, scroll::ScrollableElement as _, v_flex},
    div,
    prelude::*,
    px,
};
use hub_core::services::hof::ChartScores;
use hub_model::{
    format::format_number,
    hof::difficulty_index,
    sanitize::safe_url,
    titles::localized_title,
    types::{Course, HoFScore, SoundtrackEntry},
};

use super::rows::{course_short, ld};
use crate::{
    i18n::{LocaleFonts as _, t, t_args},
    pages::links::open_external,
    theme::HubThemeExt as _,
};

/// Column widths; None takes the rest.
const COLUMNS: [(&str, Option<f32>); 10] = [
    ("hof.col.rank", Some(44.)),
    ("hof.col.player", None),
    ("hof.col.score", Some(84.)),
    ("hof.col.grade", Some(48.)),
    ("hof.col.status", Some(92.)),
    ("hof.col.good", Some(48.)),
    ("hof.col.ok", Some(40.)),
    ("hof.col.bad", Some(40.)),
    ("hof.col.list_points", Some(64.)),
    ("hof.col.video", Some(72.)),
];

/// Page of the chart on the OpenTaiko website.
pub fn website_url(unique_id: &str, course: Course) -> String {
    match difficulty_index(course) {
        Some(d) => format!("https://opentaiko.github.io/songinfo/{unique_id}?d={d}"),
        None => format!("https://opentaiko.github.io/songinfo/{unique_id}"),
    }
}

/// Grade letter colour; S and Ω stand in for the old shimmer.
fn grade_color(grade: &str, cx: &App) -> Option<Hsla> {
    Some(match grade {
        "E" => ld(0x6b7280, 0xffffff, cx),
        "D" => ld(0xb91c1c, 0xff4444, cx),
        "C" => ld(0xc2410c, 0xff9933, cx),
        "B" => ld(0xa16207, 0xffdd00, cx),
        "A" => ld(0x15803d, 0x44cc44, cx),
        "S" => ld(0x2f80ed, 0x56ccf2, cx),
        "Ω" => ld(0x3949ab, 0xb3bcff, cx),
        _ => return None,
    })
}

/// Status text and its colour; Perfect and Full Combo stand in for the old gradients.
fn status_of(status: &str, cx: &App) -> (SharedString, Option<Hsla>) {
    match status {
        "Perfect" => (t("hof.status.perfect"), Some(ld(0x8800ff, 0xc792ff, cx))),
        "Full Combo" => (t("hof.status.full_combo"), Some(ld(0xb8860b, 0xffd700, cx))),
        "Clear" => (t("hof.status.clear"), None),
        "" => ("—".into(), None),
        other => (other.to_string().into(), None),
    }
}

fn cell(width: Option<f32>) -> gpui_kit::Div {
    let cell = div().px_1().py(px(3.)).min_w_0();
    match width {
        Some(w) => cell.flex_none().w(px(w)),
        None => cell.flex_1(),
    }
}

fn score_row(ix: usize, score: &HoFScore, locale: &str, cx: &App) -> gpui_kit::AnyElement {
    let hub = cx.hub_theme();
    let grade = score.grade.to_uppercase();
    let (status, status_color) = status_of(&score.status, cx);
    let video = safe_url(score.video_link.as_deref());
    let values: [gpui_kit::AnyElement; 10] = [
        score.rank.to_string().into_any_element(),
        if score.player.is_empty() {
            "—".to_string()
        } else {
            score.player.clone()
        }
        .into_any_element(),
        format_number(score.score as f64, 0, locale).into_any_element(),
        div()
            .font_weight(FontWeight::BOLD)
            .when_some(grade_color(&grade, cx), |this, color| this.text_color(color))
            .child(grade.clone())
            .into_any_element(),
        div()
            .when_some(status_color, |this, color| {
                this.text_color(color).font_weight(FontWeight::BOLD)
            })
            .child(status)
            .into_any_element(),
        score.good_count.to_string().into_any_element(),
        score.ok_count.to_string().into_any_element(),
        score.bad_count.to_string().into_any_element(),
        format_number(score.list_points as f64, 0, locale).into_any_element(),
        match video {
            Some(url) => h_flex()
                .id(("hof-video", ix))
                .gap(px(3.))
                .items_center()
                .cursor_pointer()
                .text_color(hub.anchor())
                .child(t("hof.video_link"))
                .child(Icon::new(IconName::ExternalLink).size(px(11.)))
                .on_click(move |_, _, cx| open_external(&url, cx))
                .into_any_element(),
            None => "—".into_any_element(),
        },
    ];
    h_flex()
        .border_t_1()
        .border_color(hub.row_line())
        .children(
            values
                .into_iter()
                .zip(COLUMNS)
                .map(|(value, (_, width))| cell(width).truncate().child(value)),
        )
        .into_any_element()
}

/// Opens the scores of `song` on `course`.
pub fn open(
    window: &mut Window,
    cx: &mut App,
    song: &SoundtrackEntry,
    course: Course,
    rank: Option<u32>,
    chart: ChartScores,
) {
    let locale = hub_i18n::locale();
    let title = t_args(
        "hof.modal_title",
        &[
            ("title", localized_title(song, Some(locale)).into()),
            ("course", course_short(course).into()),
            ("rank", rank.map(|r| r.to_string()).unwrap_or_default().into()),
        ],
    );
    let url = website_url(&song.unique_id, course);
    window.open_dialog(cx, move |dialog, _, cx| {
        let hub = cx.hub_theme();
        let url = url.clone();
        let header = h_flex()
            .children(COLUMNS.map(|(key, width)| cell(width).font_weight(FontWeight::BOLD).truncate().child(t(key))));
        let body = if chart.scores.is_empty() {
            div().child(t("hof.no_scores")).into_any_element()
        } else {
            v_flex()
                .id("hof-table")
                .max_h(px(420.))
                .overflow_y_scrollbar()
                .text_size(px(13.))
                .child(header)
                .children(
                    chart
                        .scores
                        .iter()
                        .enumerate()
                        .map(|(ix, score)| score_row(ix, score, locale, cx)),
                )
                .into_any_element()
        };
        dialog.locale_fonts().title(title.clone()).w(px(800.)).child(
            v_flex()
                .id("hof-dialog")
                .gap_4()
                .child(
                    v_flex()
                        .gap_1()
                        .child(
                            h_flex()
                                .id("hof-website")
                                .self_start()
                                .gap_1()
                                .items_center()
                                .cursor_pointer()
                                .underline()
                                .text_color(hub.anchor())
                                .child(t("hof.website_link"))
                                .child(Icon::new(IconName::ExternalLink).size(px(12.)))
                                .on_click(move |_, _, cx| open_external(&url, cx)),
                        )
                        .child(
                            h_flex()
                                .gap_1()
                                .text_sm()
                                .opacity(0.7)
                                .child(format!("{}:", t("hof.max_list_points")))
                                .child(
                                    div()
                                        .font_weight(FontWeight::BOLD)
                                        .child(chart.max_list_points.to_string()),
                                ),
                        ),
                )
                .child(body),
        )
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn website_links_name_the_course() {
        assert_eq!(
            website_url("abc", Course::Oni),
            "https://opentaiko.github.io/songinfo/abc?d=3"
        );
        assert_eq!(
            website_url("abc", Course::Dan),
            "https://opentaiko.github.io/songinfo/abc"
        );
    }
}
