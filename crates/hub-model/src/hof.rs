//! Hall of Fame: ranking of charts and list-point rules of the website.

use std::collections::{BTreeMap, HashMap};

use crate::types::{Course, HoFScore};

pub const HOF_DB_URL: &str = "https://opentaiko.github.io/hof.db3";

/// Rows ordered by internalDifficultyIndex, highest first: [`rank_entries`] numbers them.
pub const ENTRIES_SQL: &str =
    "SELECT uniqueId, difficulty, internalDifficultyIndex FROM entries ORDER BY internalDifficultyIndex DESC";

/// Scores of one chart; bind entryId and difficulty ([`difficulty_index`]).
pub const SCORES_SQL: &str = "SELECT player, status, score, grade, goodCount, okCount, badCount, videoLink, imageLink \
     FROM scores WHERE entryId = ? AND difficulty = ?";

/// Course of a difficulty index used by the database and the website.
pub fn course_of_difficulty(index: i64) -> Option<Course> {
    match index {
        0 => Some(Course::Easy),
        1 => Some(Course::Normal),
        2 => Some(Course::Hard),
        3 => Some(Course::Oni),
        4 => Some(Course::Edit),
        _ => None,
    }
}

/// Difficulty index of a course; Tower and Dan have none.
pub fn difficulty_index(course: Course) -> Option<i64> {
    match course {
        Course::Easy => Some(0),
        Course::Normal => Some(1),
        Course::Hard => Some(2),
        Course::Oni => Some(3),
        Course::Edit => Some(4),
        Course::Tower | Course::Dan => None,
    }
}

/// uniqueId to course to global rank.
pub type HoFRanks = HashMap<String, BTreeMap<Course, u32>>;

/// Ranks every chart: rows are (uniqueId, difficulty) already ordered by
/// internalDifficultyIndex descending, and the global rank counts every row.
pub fn rank_entries<S: AsRef<str>>(rows: impl IntoIterator<Item = (S, i64)>) -> HoFRanks {
    let mut ranks = HoFRanks::new();
    for (i, (unique_id, difficulty)) in rows.into_iter().enumerate() {
        if let Some(course) = course_of_difficulty(difficulty) {
            ranks
                .entry(unique_id.as_ref().to_string())
                .or_default()
                .insert(course, i as u32 + 1);
        }
    }
    ranks
}

/// Global rank of a chart, when it is ranked.
pub fn rank_of(ranks: &HoFRanks, unique_id: &str, course: Course) -> Option<u32> {
    ranks.get(unique_id)?.get(&course).copied()
}

/// Maximum list points at a global rank. The decay is 0.95 per rank up to rank 20, 0.96 up
/// to rank 50, then 0.98; the tiers chain from one another.
pub fn compute_max_list_points(rank: i64) -> i64 {
    let r = rank.max(1);
    let steps95 = r.min(20) - 1;
    let steps96 = (r - 20).clamp(0, 30);
    let steps98 = (r - 50).max(0);
    (1000.0 * 0.95f64.powi(steps95 as i32) * 0.96f64.powi(steps96 as i32) * 0.98f64.powi(steps98 as i32)).trunc() as i64
}

/// What the list-point ratio depends on.
#[derive(Debug, Clone, Copy)]
pub struct PlayCounts<'a> {
    pub status: &'a str,
    pub good: i64,
    pub ok: i64,
    pub bad: i64,
}

/// Share of the maximum list points a play earns.
pub fn score_to_list_points_ratio(play: PlayCounts) -> f64 {
    let total = (play.good + play.ok + play.bad) as f64;
    if total == 0.0 {
        return 0.0;
    }
    let accuracy = (play.good as f64 + play.ok as f64 * 0.5) / total;
    let bad_ratio = play.bad as f64 / total;
    let ratio = accuracy.powi(6) * (1.0 - bad_ratio).powi(18);
    match play.status {
        "Perfect" => ratio,
        "Full Combo" => ratio * 0.9,
        "Clear" => ratio * 0.7,
        _ => 0.0,
    }
}

/// A score row as read from the database.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScoreRow {
    pub player: String,
    pub status: String,
    pub score: i64,
    pub grade: String,
    pub good_count: i64,
    pub ok_count: i64,
    pub bad_count: i64,
    pub video_link: Option<String>,
    pub image_link: Option<String>,
}

/// Ranks scores by list points, then score, as the website does.
pub fn rank_scores(rows: Vec<ScoreRow>, max_list_points: i64) -> Vec<HoFScore> {
    let mut scored: Vec<HoFScore> = rows
        .into_iter()
        .map(|row| {
            let ratio = score_to_list_points_ratio(PlayCounts {
                status: &row.status,
                good: row.good_count,
                ok: row.ok_count,
                bad: row.bad_count,
            });
            HoFScore {
                list_points: (max_list_points as f64 * ratio + 0.5).floor() as i64,
                player: row.player,
                status: row.status,
                score: row.score,
                grade: row.grade,
                good_count: row.good_count,
                ok_count: row.ok_count,
                bad_count: row.bad_count,
                video_link: row.video_link,
                image_link: row.image_link,
                rank: 0,
            }
        })
        .collect();
    scored.sort_by(|a, b| b.list_points.cmp(&a.list_points).then(b.score.cmp(&a.score)));
    for (i, s) in scored.iter_mut().enumerate() {
        s.rank = i as u32 + 1;
    }
    scored
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn max_list_points_decay_by_tier_each_continuing_from_the_last() {
        assert_eq!(compute_max_list_points(1), 1000);
        assert_eq!(compute_max_list_points(2), 950);
        // 0.95 up to rank 20
        assert_eq!(compute_max_list_points(20), 377);
        // then 0.96 up to rank 50
        assert_eq!(compute_max_list_points(21), 362);
        assert_eq!(compute_max_list_points(50), 110);
        // then 0.98
        assert_eq!(compute_max_list_points(51), 108);
    }

    #[test]
    fn ranks_below_1_count_as_rank_1() {
        assert_eq!(compute_max_list_points(0), 1000);
        assert_eq!(compute_max_list_points(-5), 1000);
    }

    fn ratio(status: &str, good: i64, ok: i64, bad: i64) -> f64 {
        score_to_list_points_ratio(PlayCounts { status, good, ok, bad })
    }

    #[test]
    fn a_perfect_play_gets_the_full_points() {
        assert_eq!(ratio("Perfect", 500, 0, 0), 1.0);
    }

    #[test]
    fn scales_down_a_full_combo_and_a_clear() {
        assert!((ratio("Full Combo", 500, 0, 0) - 0.9).abs() < 1e-9);
        assert!((ratio("Clear", 500, 0, 0) - 0.7).abs() < 1e-9);
    }

    #[test]
    fn gives_nothing_for_a_failed_play_or_an_empty_one() {
        assert_eq!(ratio("Failed", 500, 0, 0), 0.0);
        assert_eq!(ratio("Perfect", 0, 0, 0), 0.0);
    }

    #[test]
    fn a_bad_costs_more_than_an_ok() {
        assert!(ratio("Clear", 499, 0, 1) < ratio("Clear", 499, 1, 0));
    }

    fn row(player: &str, status: &str, score: i64, good: i64, ok: i64) -> ScoreRow {
        ScoreRow {
            player: player.into(),
            status: status.into(),
            score,
            grade: String::new(),
            good_count: good,
            ok_count: ok,
            bad_count: 0,
            video_link: None,
            image_link: None,
        }
    }

    #[test]
    fn orders_by_list_points_then_by_score_and_numbers_the_ranks() {
        let ranked = rank_scores(
            vec![
                row("clear", "Clear", 900_000, 500, 0),
                row("perfect", "Perfect", 800_000, 500, 0),
                row("perfect-high", "Perfect", 990_000, 500, 0),
            ],
            1000,
        );
        let players: Vec<_> = ranked.iter().map(|s| s.player.as_str()).collect();
        assert_eq!(players, ["perfect-high", "perfect", "clear"]);
        assert_eq!(ranked.iter().map(|s| s.rank).collect::<Vec<_>>(), [1, 2, 3]);
        assert_eq!(ranked[0].list_points, 1000);
        assert_eq!(ranked[2].list_points, 700);
    }

    #[test]
    fn ranks_every_row_globally_and_skips_unknown_difficulties() {
        let ranks = rank_entries([("a", 3), ("a", 4), ("b", 3), ("c", 9), ("d", 0)]);
        assert_eq!(rank_of(&ranks, "a", Course::Oni), Some(1));
        assert_eq!(rank_of(&ranks, "a", Course::Edit), Some(2));
        assert_eq!(rank_of(&ranks, "b", Course::Oni), Some(3));
        // a row with an unknown difficulty still takes a rank number
        assert!(!ranks.contains_key("c"));
        assert_eq!(rank_of(&ranks, "d", Course::Easy), Some(5));
        assert_eq!(rank_of(&ranks, "a", Course::Easy), None);
        assert_eq!(rank_of(&ranks, "zzz", Course::Oni), None);
    }

    #[test]
    fn maps_courses_and_difficulty_indexes_both_ways() {
        for course in Course::MAIN {
            assert_eq!(course_of_difficulty(difficulty_index(course).unwrap()), Some(course));
        }
        assert_eq!(difficulty_index(Course::Dan), None);
        assert_eq!(course_of_difficulty(5), None);
    }
}
