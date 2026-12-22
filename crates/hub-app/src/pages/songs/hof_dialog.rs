//! Hall of Fame scores of one chart.

use gpui_kit::{
    AnyElement, App, Div, FontWeight, HighlightStyle, Hsla, InteractiveElement as _, IntoElement as _,
    ParentElement as _, SharedString, Styled as _, StyledText, Window,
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
    browser::open_url,
    components::{dialog::hub_dialog, external_link, pressable, table_card, table_header, table_row},
    i18n::{t, t_args},
    theme::{HubThemeExt as _, rgb},
};

/// Column widths, for the longest title of the ten languages; None takes the rest.
const COLUMNS: [(&str, Option<f32>); 10] = [
    ("hof.col.rank", Some(80.)),
    ("hof.col.player", None),
    ("hof.col.score", Some(112.)),
    ("hof.col.grade", Some(80.)),
    ("hof.col.status", Some(108.)),
    ("hof.col.good", Some(80.)),
    ("hof.col.ok", Some(52.)),
    ("hof.col.bad", Some(72.)),
    ("hof.col.list_points", Some(120.)),
    ("hof.col.video", Some(100.)),
];

const RAINBOW: [u32; 6] = [0xff0000, 0xff8800, 0xffff00, 0x00cc00, 0x0088ff, 0x8800ff];
const GOLD: [u32; 5] = [0xb8860b, 0xffd700, 0xfffacd, 0xffd700, 0xb8860b];

/// Page of the chart on the OpenTaiko website.
pub fn website_url(unique_id: &str, course: Course) -> String {
    match difficulty_index(course) {
        Some(d) => format!("https://opentaiko.github.io/songinfo/{unique_id}?d={d}"),
        None => format!("https://opentaiko.github.io/songinfo/{unique_id}"),
    }
}

/// Grade letter colour.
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

/// Text coloured letter by letter: glyphs take no gradient.
fn letters(text: SharedString, colors: &[u32]) -> AnyElement {
    let count = text.chars().count();
    let runs: Vec<_> = text
        .char_indices()
        .enumerate()
        .map(|(i, (at, c))| {
            let color = rgb(colors[i * colors.len() / count]);
            (at..at + c.len_utf8(), HighlightStyle::color(color))
        })
        .collect();
    div()
        .font_weight(FontWeight::BOLD)
        .child(StyledText::new(text).with_highlights(runs))
        .into_any_element()
}

fn status_text(status: &str) -> AnyElement {
    match status {
        "Perfect" => letters(t("hof.status.perfect"), &RAINBOW),
        "Full Combo" => letters(t("hof.status.full_combo"), &GOLD),
        "Clear" => t("hof.status.clear").into_any_element(),
        "" => "—".into_any_element(),
        other => other.to_string().into_any_element(),
    }
}

fn cell(width: Option<f32>) -> Div {
    let cell = div().px_2().py(px(3.)).min_w_0().truncate();
    match width {
        Some(w) => cell.flex_none().w(px(w)),
        None => cell.flex_1(),
    }
}

fn score_row(ix: usize, score: &HoFScore, locale: &str, cx: &App) -> AnyElement {
    let hub = cx.hub_theme();
    let grade = score.grade.to_uppercase();
    let video = safe_url(score.video_link.as_deref());
    let values: [AnyElement; 10] = [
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
        status_text(&score.status),
        score.good_count.to_string().into_any_element(),
        score.ok_count.to_string().into_any_element(),
        score.bad_count.to_string().into_any_element(),
        format_number(score.list_points as f64, 0, locale).into_any_element(),
        match video {
            Some(url) => {
                let link = h_flex()
                    .id(("hof-video", ix))
                    .gap(px(3.))
                    .items_center()
                    .text_color(hub.anchor())
                    .child(t("hof.video_link"))
                    .child(Icon::new(IconName::ExternalLink).size(px(11.)));
                pressable(link, move |_, _, cx| open_url(&*url, cx), cx).into_any_element()
            }
            None => "—".into_any_element(),
        },
    ];
    table_row(ix, cx)
        .children(
            values
                .into_iter()
                .zip(COLUMNS)
                .map(|(value, (_, width))| cell(width).child(value)),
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
        let url = url.clone();
        let body = if chart.scores.is_empty() {
            div().child(t("hof.no_scores")).into_any_element()
        } else {
            let rows = chart.scores.iter().enumerate();
            table_card(cx)
                .id("hof-table")
                .child(table_header(cx).children(COLUMNS.map(|(key, width)| cell(width).child(t(key)))))
                .child(
                    v_flex()
                        .max_h(px(400.))
                        .overflow_y_scrollbar()
                        .children(rows.map(|(ix, score)| score_row(ix, score, locale, cx))),
                )
                .into_any_element()
        };
        hub_dialog(dialog, title.clone(), 1000., cx).child(
            v_flex()
                .id("hof-dialog")
                .gap_4()
                .child(
                    v_flex()
                        .gap_1()
                        .child(external_link(
                            "hof-website",
                            t("hof.website_link"),
                            url.clone(),
                            true,
                            cx,
                        ))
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
