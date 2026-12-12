//! Hall of Fame records.

use std::path::Path;
use std::sync::Mutex;

use hub_model::hof::{
    compute_max_list_points, course_of_difficulty, difficulty_index, rank_entries, rank_of, rank_scores, HoFRanks,
    ScoreRow, ENTRIES_SQL, HOF_DB_URL, SCORES_SQL,
};
use hub_model::types::{Course, HoFScore};
use rusqlite::types::Value as SqlValue;
use rusqlite::Connection;
use serde_json::Value;

use super::saves::{js_number, js_string, json_of, open_bytes, sql_error, text_or_empty};
use crate::download::fetch_cached;
use crate::{Error, Result};

/// The score database, open, with every chart's global rank.
pub struct HallOfFame {
    db: Mutex<Connection>,
    ranks: HoFRanks,
}

/// The ranked scores of one chart.
#[derive(Debug, Clone, PartialEq)]
pub struct ChartScores {
    pub max_list_points: i64,
    pub scores: Vec<HoFScore>,
}

// Number(v ?? 0)
fn whole(value: &Value) -> i64 {
    let n = js_number(value);
    if n.is_finite() {
        n.trunc() as i64
    } else {
        0
    }
}

// a difficulty no course has
const NO_COURSE: i64 = -1;

fn difficulty_of(value: &Value) -> i64 {
    let n = js_number(value);
    if n.fract() == 0.0 && course_of_difficulty(n as i64).is_some() {
        n as i64
    } else {
        NO_COURSE
    }
}

impl HallOfFame {
    /// Opens hof.db3 from its bytes and ranks every chart.
    pub fn from_bytes(bytes: &[u8]) -> Result<Self> {
        let conn = open_bytes(bytes, true)?;
        let rows = super::artists::query_values(&conn, ENTRIES_SQL)?;
        // a row whose id is not text still takes a rank number
        let ranks = rank_entries(rows.iter().map(|r| match &r[0] {
            Value::String(id) => (id.as_str(), difficulty_of(&r[1])),
            _ => ("", NO_COURSE),
        }));
        Ok(Self {
            db: Mutex::new(conn),
            ranks,
        })
    }

    /// uniqueId to course to global rank.
    pub fn ranks(&self) -> &HoFRanks {
        &self.ranks
    }

    /// Global rank of a chart, when it is ranked.
    pub fn rank(&self, unique_id: &str, course: Course) -> Option<u32> {
        rank_of(&self.ranks, unique_id, course)
    }

    /// Scores of one chart ranked as the website does; None when the chart is not ranked.
    pub fn chart_scores(&self, unique_id: &str, course: Course) -> Result<Option<ChartScores>> {
        let (Some(rank), Some(difficulty)) = (self.rank(unique_id, course), difficulty_index(course)) else {
            return Ok(None);
        };
        let db = self.db.lock().unwrap_or_else(|e| e.into_inner());
        let mut stmt = db.prepare(SCORES_SQL).map_err(sql_error)?;
        let mut query = stmt
            .query([SqlValue::Text(unique_id.into()), SqlValue::Integer(difficulty)])
            .map_err(sql_error)?;
        let mut rows = Vec::new();
        while let Some(row) = query.next().map_err(sql_error)? {
            let v: Vec<Value> = (0..9)
                .map(|i| row.get_ref(i).map(json_of))
                .collect::<rusqlite::Result<_>>()
                .map_err(sql_error)?;
            let link = |value: &Value| (!value.is_null()).then(|| js_string(value));
            rows.push(ScoreRow {
                player: text_or_empty(&v[0]),
                status: text_or_empty(&v[1]),
                score: whole(&v[2]),
                grade: text_or_empty(&v[3]),
                good_count: whole(&v[4]),
                ok_count: whole(&v[5]),
                bad_count: whole(&v[6]),
                video_link: link(&v[7]),
                image_link: link(&v[8]),
            });
        }
        let max_list_points = compute_max_list_points(i64::from(rank));
        Ok(Some(ChartScores {
            max_list_points,
            scores: rank_scores(rows, max_list_points),
        }))
    }
}

/// Downloads hof.db3 (cached) and ranks every chart.
pub async fn load_hall_of_fame(cache_dir: &Path) -> Result<HallOfFame> {
    let bytes = fetch_cached(cache_dir, HOF_DB_URL, false).await?;
    tokio::task::spawn_blocking(move || HallOfFame::from_bytes(&bytes))
        .await
        .map_err(|e| Error::from(e.to_string()))?
}

#[cfg(test)]
mod tests {
    use super::*;

    fn database() -> Vec<u8> {
        let mut conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(
            "CREATE TABLE entries (uniqueId TEXT, difficulty INTEGER, internalDifficultyIndex REAL);
             CREATE TABLE scores (entryId TEXT, difficulty INTEGER, player TEXT, status TEXT, score INTEGER, grade TEXT,
                 goodCount INTEGER, okCount INTEGER, badCount INTEGER, videoLink TEXT, imageLink TEXT);
             INSERT INTO entries VALUES ('a', 3, 10.5), ('b', 4, 12), (NULL, 3, 11), ('a', 9, 9), ('c', 0, 1);
             INSERT INTO scores VALUES
                 ('a', 3, 'clear', 'Clear', 900000, 'S', 500, 0, 0, NULL, NULL),
                 ('a', 3, 'perfect', 'Perfect', 800000, 'X', 500, 0, 0, 'https://v', NULL),
                 ('a', 4, 'other course', 'Perfect', 1, '', 1, 0, 0, NULL, NULL);",
        )
        .unwrap();
        super::super::saves::database_bytes(&mut conn).unwrap()
    }

    #[test]
    fn ranks_every_entry_by_internal_difficulty() {
        let hof = HallOfFame::from_bytes(&database()).unwrap();
        assert_eq!(hof.rank("b", Course::Edit), Some(1));
        assert_eq!(hof.rank("a", Course::Oni), Some(3));
        assert_eq!(hof.rank("c", Course::Easy), Some(5));
        assert_eq!(hof.ranks().len(), 3);
    }

    #[test]
    fn ranks_the_scores_of_one_chart() {
        let hof = HallOfFame::from_bytes(&database()).unwrap();
        let chart = hof.chart_scores("a", Course::Oni).unwrap().unwrap();
        assert_eq!(chart.max_list_points, compute_max_list_points(3));
        let players: Vec<_> = chart.scores.iter().map(|s| (s.player.as_str(), s.rank)).collect();
        assert_eq!(players, [("perfect", 1), ("clear", 2)]);
        assert_eq!(chart.scores[0].video_link.as_deref(), Some("https://v"));
        assert_eq!(hof.chart_scores("a", Course::Edit).unwrap(), None);
        assert_eq!(hof.chart_scores("a", Course::Tower).unwrap(), None);
    }

    #[test]
    fn a_damaged_database_fails_to_load() {
        assert!(HallOfFame::from_bytes(b"not a database").is_err());
    }
}
