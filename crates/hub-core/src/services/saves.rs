//! Save databases of the instances.

use std::cmp::Ordering;
use std::path::{Path, PathBuf};
use std::time::Duration;

use rusqlite::types::{Value as SqlValue, ValueRef};
use rusqlite::{params_from_iter, Connection, MAIN_DB};
use serde::Serialize;
use serde_json::{Map, Value};

use crate::game::RunningGames;
use crate::guard::Guard;
use crate::jobs::Jobs;
use crate::{Error, Result};

pub const SAVES_DB: &str = "Saves.db3";
/// Version a database without `opentaiko_version` is taken to be.
pub const DEFAULT_DB_VERSION: &str = "v0.6.0.0";
/// Playable slots, numbered 0 to 4.
pub const SLOT_COUNT: i64 = 5;
pub const PORTABLE_FORMAT: &str = "optk-save";

/// Longest wait for reading Saves.db3 before a load gives up.
const LOAD_TIMEOUT: Duration = Duration::from_secs(30);
const TIMED_OUT: &str = "Reading Saves.db3 took too long";

// saves columns carried by an export (SaveId is auto, CurrentSlot is instance-local)
const SAVE_COLS: [&str; 18] = [
    "PlayerName",
    "PlayerNameplateTitle",
    "PlayerDanTitle",
    "PlayerDanGold",
    "PlayerDanType",
    "PlayerNameplateType",
    "PlayerPuchichara",
    "PlayerCharacter",
    "PlayerCharacterName",
    "CurrentMedals",
    "TotalEarnedMedals",
    "TotalPlaycount",
    "AIBattleModePlaycount",
    "AIBattleModeWins",
    "PlayerNameplateRarityInt",
    "PlayerNameplateId",
    "SelectedHitsounds",
    "SaveUID",
];

// counters merged with MAX
const COUNTER_COLS: [&str; 5] = [
    "CurrentMedals",
    "TotalEarnedMedals",
    "TotalPlaycount",
    "AIBattleModePlaycount",
    "AIBattleModeWins",
];

const BEST_PLAY_COLS: [&str; 26] = [
    "ChartUniqueId",
    "ChartGenre",
    "Charter",
    "Artist",
    "PlayMods",
    "ChartDifficulty",
    "ChartLevel",
    "ClearStatus",
    "ScoreRank",
    "HighScore",
    "TowerBestFloor",
    "DanExam1",
    "DanExam2",
    "DanExam3",
    "DanExam4",
    "DanExam5",
    "DanExam6",
    "DanExam7",
    "PlayCount",
    "HighScoreGoodCount",
    "HighScoreOkCount",
    "HighScoreBadCount",
    "HighScoreMaxCombo",
    "HighScoreRollCount",
    "HighScoreADLibCount",
    "HighScoreBoomCount",
];

// best_play fields taken from the record with the higher HighScore
const HIGHSCORE_FIELDS: [&str; 16] = [
    "HighScore",
    "ScoreRank",
    "HighScoreGoodCount",
    "HighScoreOkCount",
    "HighScoreBadCount",
    "HighScoreMaxCombo",
    "HighScoreRollCount",
    "HighScoreADLibCount",
    "HighScoreBoomCount",
    "DanExam1",
    "DanExam2",
    "DanExam3",
    "DanExam4",
    "DanExam5",
    "DanExam6",
    "DanExam7",
];

const SAVE_TABLES: [&str; 8] = [
    "best_plays",
    "active_triggers",
    "dan_titles",
    "nameplate_titles",
    "unlocked_characters",
    "unlocked_puchicharas",
    "unlocked_songs",
    "global_counters",
];

/// A row as column name to value.
pub type SaveRow = Map<String, Value>;

// -- database helpers (also used by artists and hof)

pub(crate) fn sql_error(e: rusqlite::Error) -> Error {
    Error::from(e.to_string())
}

/// An in-memory database holding a copy of `bytes`.
pub(crate) fn open_bytes(bytes: &[u8], read_only: bool) -> Result<Connection> {
    let mut conn = Connection::open_in_memory().map_err(sql_error)?;
    if !bytes.is_empty() {
        conn.deserialize_read_exact(MAIN_DB, bytes, bytes.len(), read_only)
            .map_err(sql_error)?;
    }
    Ok(conn)
}

/// The database as file bytes.
pub(crate) fn database_bytes(conn: &mut Connection) -> Result<Vec<u8>> {
    Ok(conn.serialize(MAIN_DB).map_err(sql_error)?.to_vec())
}

/// A column value as JSON; blobs, which no save table uses, read as null.
pub(crate) fn json_of(value: ValueRef<'_>) -> Value {
    match value {
        ValueRef::Null | ValueRef::Blob(_) => Value::Null,
        ValueRef::Integer(i) => i.into(),
        ValueRef::Real(f) => serde_json::Number::from_f64(f).map_or(Value::Null, Value::Number),
        ValueRef::Text(t) => Value::String(String::from_utf8_lossy(t).into_owned()),
    }
}

/// `String(value ?? '')`: null reads as empty.
pub(crate) fn text_or_empty(value: &Value) -> String {
    if value.is_null() {
        String::new()
    } else {
        js_string(value)
    }
}

/// `String(value)` as the old frontend wrote it.
pub(crate) fn js_string(value: &Value) -> String {
    match value {
        Value::String(s) => s.clone(),
        Value::Number(n) => match (n.as_i64(), n.as_f64()) {
            (Some(i), _) => i.to_string(),
            (None, Some(f)) if f.fract() == 0.0 && f.abs() < 1e21 => format!("{f:.0}"),
            _ => n.to_string(),
        },
        Value::Bool(b) => b.to_string(),
        Value::Null => "null".into(),
        other => other.to_string(),
    }
}

/// `Number(value)`; NaN when it is not a number.
pub(crate) fn js_number(value: &Value) -> f64 {
    match value {
        Value::Null => 0.0,
        Value::Bool(b) => f64::from(u8::from(*b)),
        Value::Number(n) => n.as_f64().unwrap_or(f64::NAN),
        Value::String(s) => {
            let s = s.trim();
            if s.is_empty() {
                0.0
            } else {
                s.parse().unwrap_or(f64::NAN)
            }
        }
        _ => f64::NAN,
    }
}

/// JavaScript truthiness.
pub(crate) fn js_truthy(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_f64().is_some_and(|f| f != 0.0 && !f.is_nan()),
        Value::String(s) => !s.is_empty(),
        _ => true,
    }
}

/// `value ?? fallback`: null and absent alike.
fn or<'a>(row: &'a SaveRow, key: &str, fallback: &'a Value) -> &'a Value {
    row.get(key).filter(|v| !v.is_null()).unwrap_or(fallback)
}

// Math.max: NaN wins
fn js_max(a: f64, b: f64) -> f64 {
    if a.is_nan() || b.is_nan() {
        f64::NAN
    } else {
        a.max(b)
    }
}

fn number_value(f: f64) -> Value {
    if f.fract() == 0.0 && f.abs() < 9.0e15 {
        Value::from(f as i64)
    } else {
        serde_json::Number::from_f64(f).map_or(Value::Null, Value::Number)
    }
}

/// A JSON value bound as a statement parameter.
fn bind(value: &Value) -> Result<SqlValue> {
    Ok(match value {
        Value::Null => SqlValue::Null,
        Value::Bool(b) => SqlValue::Integer(i64::from(*b)),
        Value::Number(n) => match n.as_i64() {
            Some(i) => SqlValue::Integer(i),
            None => {
                let f = n.as_f64().unwrap_or(f64::NAN);
                if f.fract() == 0.0 && f.abs() < 9.0e15 {
                    SqlValue::Integer(f as i64)
                } else {
                    SqlValue::Real(f)
                }
            }
        },
        Value::String(s) => SqlValue::Text(s.clone()),
        other => return Err(format!("Cannot store {other} in the save database").into()),
    })
}

/// A field that must be present (null is fine).
fn bind_field(row: &SaveRow, key: &str) -> Result<SqlValue> {
    match row.get(key) {
        Some(value) => bind(value),
        None => Err(format!("The save is missing {key}").into()),
    }
}

fn rows(conn: &Connection, sql: &str, params: &[SqlValue]) -> Result<Vec<SaveRow>> {
    let mut stmt = conn.prepare(sql).map_err(sql_error)?;
    let names: Vec<String> = stmt.column_names().map(String::from).collect();
    let mut query = stmt.query(params_from_iter(params)).map_err(sql_error)?;
    let mut out = Vec::new();
    while let Some(row) = query.next().map_err(sql_error)? {
        let mut map = SaveRow::new();
        for (i, name) in names.iter().enumerate() {
            map.insert(name.clone(), json_of(row.get_ref(i).map_err(sql_error)?));
        }
        out.push(map);
    }
    Ok(out)
}

fn one(conn: &Connection, sql: &str, params: &[SqlValue]) -> Result<Option<SaveRow>> {
    Ok(rows(conn, sql, params)?.into_iter().next())
}

fn run(conn: &Connection, sql: &str, params: &[SqlValue]) -> Result<()> {
    conn.execute(sql, params_from_iter(params)).map_err(sql_error)?;
    Ok(())
}

fn table_exists(conn: &Connection, name: &str) -> Result<bool> {
    Ok(one(
        conn,
        "SELECT 1 FROM sqlite_master WHERE type='table' AND name=?",
        &[SqlValue::Text(name.into())],
    )?
    .is_some())
}

fn columns(conn: &Connection, table: &str) -> Result<Vec<String>> {
    Ok(rows(conn, &format!("PRAGMA table_info({table})"), &[])?
        .iter()
        .map(|r| r.get("name").map(js_string).unwrap_or_default())
        .collect())
}

fn slot_of(value: Option<&Value>) -> Option<i64> {
    value.filter(|v| !v.is_null()).map(|v| js_number(v) as i64)
}

fn present_cols<'a>(wanted: &[&'a str], have: &[String]) -> Vec<&'a str> {
    wanted.iter().copied().filter(|c| have.iter().any(|h| h == c)).collect()
}

fn values(rows: Vec<SaveRow>, col: &str) -> Vec<Value> {
    rows.into_iter()
        .map(|mut r| r.remove(col).unwrap_or(Value::Null))
        .collect()
}

fn id(save_id: i64) -> SqlValue {
    SqlValue::Integer(save_id)
}

fn not_found(save_id: i64) -> Error {
    format!("Save {save_id} not found").into()
}

// -- queries and edits on an open database

/// One save of the list.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SaveSummary {
    pub save_id: i64,
    pub name: String,
    /// 0-4 for the playable slots, None for reserve saves.
    pub slot: Option<i64>,
    pub save_uid: String,
}

/// The portable document written by export and read by import.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PortableSave {
    pub format: String,
    pub format_version: u64,
    /// None when the document has none.
    pub db_version: Option<String>,
    pub save: SaveRow,
    pub best_plays: Vec<SaveRow>,
    pub active_triggers: Vec<Value>,
    pub global_counters: Vec<SaveRow>,
    pub dan_titles: Vec<SaveRow>,
    pub nameplate_titles: Vec<Value>,
    pub unlocked_characters: Vec<Value>,
    pub unlocked_puchicharas: Vec<Value>,
    pub unlocked_songs: Vec<Value>,
}

impl PortableSave {
    /// Reads an import file; None when it is not a portable save.
    pub fn parse(text: &str) -> Option<Self> {
        let Value::Object(mut doc) = serde_json::from_str::<Value>(text).ok()? else {
            return None;
        };
        if doc.get("format").and_then(Value::as_str) != Some(PORTABLE_FORMAT) {
            return None;
        }
        let save = match doc.remove("save") {
            Some(Value::Object(save)) => save,
            _ => return None,
        };
        let mut list = |key: &str| -> Option<Vec<Value>> {
            match doc.remove(key) {
                None | Some(Value::Null) => Some(Vec::new()),
                Some(Value::Array(items)) => Some(items),
                Some(_) => None,
            }
        };
        let objects = |items: Vec<Value>| -> Option<Vec<SaveRow>> {
            items
                .into_iter()
                .map(|item| match item {
                    Value::Object(row) => Some(row),
                    _ => None,
                })
                .collect()
        };
        let best_plays = objects(list("bestPlays")?)?;
        let active_triggers = list("activeTriggers")?;
        let global_counters = objects(list("globalCounters")?)?;
        let dan_titles = objects(list("danTitles")?)?;
        let nameplate_titles = list("nameplateTitles")?;
        let unlocked_characters = list("unlockedCharacters")?;
        let unlocked_puchicharas = list("unlockedPuchicharas")?;
        let unlocked_songs = list("unlockedSongs")?;
        let db_version = doc.get("dbVersion").filter(|v| !v.is_null()).map(js_string);
        let format_version = doc.get("formatVersion").and_then(Value::as_u64).unwrap_or(1);
        Some(Self {
            format: PORTABLE_FORMAT.into(),
            format_version,
            db_version,
            save,
            best_plays,
            active_triggers,
            global_counters,
            dan_titles,
            nameplate_titles,
            unlocked_characters,
            unlocked_puchicharas,
            unlocked_songs,
        })
    }

    /// The document as written to an export file.
    pub fn to_json(&self) -> String {
        serde_json::to_string(self).unwrap_or_default()
    }

    /// Player name of the saved row, "?" when it has none (for the confirm question).
    pub fn player_name(&self) -> String {
        self.save
            .get("PlayerName")
            .filter(|v| !v.is_null())
            .map_or_else(|| "?".into(), js_string)
    }
}

/// The database version, `DEFAULT_DB_VERSION` when it records none.
pub fn read_db_version(conn: &Connection) -> String {
    match one(conn, "SELECT SupportedVersion FROM opentaiko_version", &[]) {
        Ok(Some(row)) => match row.get("SupportedVersion") {
            Some(v) if js_truthy(v) => js_string(v),
            _ => DEFAULT_DB_VERSION.into(),
        },
        _ => DEFAULT_DB_VERSION.into(),
    }
}

/// Every save, playable slots first, then reserves.
pub fn list_saves(conn: &Connection) -> Result<Vec<SaveSummary>> {
    let has_uid = columns(conn, "saves")?.iter().any(|c| c == "SaveUID");
    let uid = if has_uid { "SaveUID" } else { "'' AS SaveUID" };
    let sql = format!(
        "SELECT SaveId, PlayerName, CurrentSlot, {uid} FROM saves ORDER BY (CurrentSlot IS NULL), CurrentSlot, SaveId"
    );
    Ok(rows(conn, &sql, &[])?
        .iter()
        .map(|r| SaveSummary {
            save_id: js_number(or(r, "SaveId", &Value::Null)) as i64,
            name: js_string(or(r, "PlayerName", &Value::String(String::new()))),
            slot: slot_of(r.get("CurrentSlot")),
            save_uid: js_string(or(r, "SaveUID", &Value::String(String::new()))),
        })
        .collect())
}

/// One save and everything attached to it, as a portable document.
pub fn export_save(conn: &Connection, save_id: i64) -> Result<PortableSave> {
    let save_cols = columns(conn, "saves")?;
    let present = present_cols(&SAVE_COLS, &save_cols);
    let save = one(
        conn,
        &format!("SELECT {} FROM saves WHERE SaveId=?", present.join(",")),
        &[id(save_id)],
    )?
    .ok_or_else(|| not_found(save_id))?;

    let bp_cols = present_cols(&BEST_PLAY_COLS, &columns(conn, "best_plays")?);
    let best_plays = rows(
        conn,
        &format!("SELECT {} FROM best_plays WHERE SaveId=?", bp_cols.join(",")),
        &[id(save_id)],
    )?;
    let active_triggers = values(
        rows(
            conn,
            "SELECT Trigger FROM active_triggers WHERE SaveId=?",
            &[id(save_id)],
        )?,
        "Trigger",
    );
    let global_counters = if table_exists(conn, "global_counters")? {
        rows(
            conn,
            "SELECT CounterName, CounterValue FROM global_counters WHERE SaveId=?",
            &[id(save_id)],
        )?
    } else {
        Vec::new()
    };
    let dan_titles = rows(
        conn,
        "SELECT DanTitleText, DanClearStatus, DanIsGold FROM dan_titles WHERE SaveId=?",
        &[id(save_id)],
    )?;
    let assets = |table: &str, col: &str| -> Result<Vec<Value>> {
        Ok(values(
            rows(
                conn,
                &format!("SELECT {col} FROM {table} WHERE SaveId=?"),
                &[id(save_id)],
            )?,
            col,
        ))
    };
    Ok(PortableSave {
        format: PORTABLE_FORMAT.into(),
        format_version: 1,
        db_version: Some(read_db_version(conn)),
        save,
        best_plays,
        active_triggers,
        global_counters,
        dan_titles,
        nameplate_titles: assets("nameplate_titles", "NameplateId")?,
        unlocked_characters: assets("unlocked_characters", "Asset")?,
        unlocked_puchicharas: assets("unlocked_puchicharas", "Asset")?,
        unlocked_songs: assets("unlocked_songs", "Asset")?,
    })
}

fn merge_save_row(conn: &Connection, target: i64, save: &SaveRow) -> Result<()> {
    let save_cols = columns(conn, "saves")?;
    let mut sets = Vec::new();
    let mut params = Vec::new();
    for col in SAVE_COLS {
        // identity key: the target keeps its own
        if col == "SaveUID" || !save_cols.iter().any(|c| c == col) {
            continue;
        }
        let Some(value) = save.get(col) else { continue };
        if COUNTER_COLS.contains(&col) {
            sets.push(format!("{col} = MAX({col}, ?)"));
        } else {
            sets.push(format!("{col} = ?"));
        }
        params.push(bind(value)?);
    }
    if !sets.is_empty() {
        params.push(id(target));
        run(
            conn,
            &format!("UPDATE saves SET {} WHERE SaveId=?", sets.join(", ")),
            &params,
        )?;
    }
    Ok(())
}

fn merge_best_plays(conn: &Connection, target: i64, plays: &[SaveRow]) -> Result<()> {
    let bp_cols = present_cols(&BEST_PLAY_COLS, &columns(conn, "best_plays")?);
    for play in plays {
        let existing = one(
            conn,
            "SELECT * FROM best_plays WHERE ChartUniqueId=? AND ChartDifficulty=? AND PlayMods=? AND SaveId=?",
            &[
                bind_field(play, "ChartUniqueId")?,
                bind(or(play, "ChartDifficulty", &Value::from(3)))?,
                bind(or(play, "PlayMods", &Value::from(0)))?,
                id(target),
            ],
        )?;
        let Some(existing) = existing else {
            let cols: Vec<&str> = bp_cols.iter().copied().filter(|c| play.contains_key(*c)).collect();
            let mut params = cols.iter().map(|c| bind(&play[*c])).collect::<Result<Vec<_>>>()?;
            params.push(id(target));
            let marks = vec!["?"; cols.len()].join(",");
            run(
                conn,
                &format!(
                    "INSERT INTO best_plays ({}, SaveId) VALUES ({marks}, ?)",
                    cols.join(",")
                ),
                &params,
            )?;
            continue;
        };
        // merged without regressing any achievement
        let mut merged: Vec<(&str, Value)> = Vec::new();
        let number = |row: &SaveRow, key: &str, fallback: i64| js_number(or(row, key, &Value::from(fallback)));
        let imported_wins = number(play, "HighScore", 0) > number(&existing, "HighScore", 0);
        for field in HIGHSCORE_FIELDS {
            if !bp_cols.contains(&field) {
                continue;
            }
            // a field the export lacks (older database) keeps the local value
            let value = if imported_wins {
                play.get(field).or(existing.get(field))
            } else {
                existing.get(field)
            };
            merged.push((field, value.cloned().unwrap_or(Value::Null)));
        }
        if bp_cols.contains(&"ClearStatus") {
            merged.push((
                "ClearStatus",
                number_value(js_max(
                    number(&existing, "ClearStatus", -1),
                    number(play, "ClearStatus", -1),
                )),
            ));
        }
        if bp_cols.contains(&"TowerBestFloor") {
            merged.push((
                "TowerBestFloor",
                number_value(js_max(
                    number(&existing, "TowerBestFloor", 0),
                    number(play, "TowerBestFloor", 0),
                )),
            ));
        }
        // highest rather than a sum: importing twice must not inflate it
        if bp_cols.contains(&"PlayCount") {
            merged.push((
                "PlayCount",
                number_value(js_max(number(&existing, "PlayCount", 0), number(play, "PlayCount", 0))),
            ));
        }
        if !merged.is_empty() {
            let sets: Vec<String> = merged.iter().map(|(c, _)| format!("{c}=?")).collect();
            let mut params = merged.iter().map(|(_, v)| bind(v)).collect::<Result<Vec<_>>>()?;
            params.push(bind(existing.get("PlayId").unwrap_or(&Value::Null))?);
            run(
                conn,
                &format!("UPDATE best_plays SET {} WHERE PlayId=?", sets.join(", ")),
                &params,
            )?;
        }
    }
    Ok(())
}

fn union_insert(conn: &Connection, table: &str, col: &str, items: &[Value], save_id: i64) -> Result<()> {
    for item in items {
        let value = bind(item)?;
        let exists = one(
            conn,
            &format!("SELECT 1 FROM {table} WHERE {col}=? AND SaveId=?"),
            &[value.clone(), id(save_id)],
        )?;
        if exists.is_none() {
            run(
                conn,
                &format!("INSERT INTO {table} ({col}, SaveId) VALUES (?, ?)"),
                &[value, id(save_id)],
            )?;
        }
    }
    Ok(())
}

fn apply_dan_titles(conn: &Connection, save_id: i64, titles: &[SaveRow]) -> Result<()> {
    // DanTitleText is unique across saves: upsert as the game's RegisterDanTitle does
    for title in titles {
        run(
            conn,
            "INSERT INTO dan_titles (DanTitleText, DanClearStatus, DanIsGold, SaveId) VALUES (?, ?, ?, ?)
             ON CONFLICT(DanTitleText) DO UPDATE SET
               DanClearStatus = MAX(DanClearStatus, excluded.DanClearStatus),
               DanIsGold = MAX(DanIsGold, excluded.DanIsGold)",
            &[
                bind_field(title, "DanTitleText")?,
                bind(or(title, "DanClearStatus", &Value::from(0)))?,
                bind(or(title, "DanIsGold", &Value::from(0)))?,
                id(save_id),
            ],
        )?;
    }
    Ok(())
}

fn merge_global_counters(conn: &Connection, save_id: i64, counters: &[SaveRow]) -> Result<()> {
    if !table_exists(conn, "global_counters")? {
        return Ok(());
    }
    for counter in counters {
        let name = bind_field(counter, "CounterName")?;
        let value = bind_field(counter, "CounterValue")?;
        let existing = one(
            conn,
            "SELECT EntryId, CounterValue FROM global_counters WHERE CounterName=? AND SaveId=?",
            &[name.clone(), id(save_id)],
        )?;
        match existing {
            Some(row) => run(
                conn,
                "UPDATE global_counters SET CounterValue = MAX(CounterValue, ?) WHERE EntryId=?",
                &[value, bind(row.get("EntryId").unwrap_or(&Value::Null))?],
            )?,
            None => run(
                conn,
                "INSERT INTO global_counters (CounterName, CounterValue, SaveId) VALUES (?, ?, ?)",
                &[name, value, id(save_id)],
            )?,
        }
    }
    Ok(())
}

/// A save made by `create_save`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CreatedSave {
    pub save_id: i64,
    pub name: String,
}

/// Adds an empty reserve save (no slot).
pub fn create_save(conn: &Connection, player_name: &str, new_uid: &str) -> Result<CreatedSave> {
    let save_cols = columns(conn, "saves")?;
    let mut cols = vec!["PlayerName"];
    let mut params = vec![SqlValue::Text(player_name.into())];
    if save_cols.iter().any(|c| c == "SaveUID") {
        cols.push("SaveUID");
        params.push(SqlValue::Text(new_uid.into()));
    }
    // a new save is always a reserve save
    cols.push("CurrentSlot");
    params.push(SqlValue::Null);
    let marks = vec!["?"; cols.len()].join(",");
    run(
        conn,
        &format!("INSERT INTO saves ({}) VALUES ({marks})", cols.join(",")),
        &params,
    )?;
    Ok(CreatedSave {
        save_id: conn.last_insert_rowid(),
        name: player_name.into(),
    })
}

/// What `delete_save` did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeletedSave {
    /// False for a save bound to a slot, which is never deleted.
    pub deleted: bool,
    pub name: String,
}

/// Deletes a reserve save and everything attached to it; slotted saves are refused.
pub fn delete_save(conn: &Connection, save_id: i64) -> Result<DeletedSave> {
    let row = one(
        conn,
        "SELECT SaveId, PlayerName, CurrentSlot FROM saves WHERE SaveId=?",
        &[id(save_id)],
    )?
    .ok_or_else(|| not_found(save_id))?;
    let name = js_string(or(&row, "PlayerName", &Value::String(String::new())));
    if row.get("CurrentSlot").is_some_and(|v| !v.is_null()) {
        return Ok(DeletedSave { deleted: false, name });
    }
    for table in SAVE_TABLES {
        if table_exists(conn, table)? {
            run(conn, &format!("DELETE FROM {table} WHERE SaveId=?"), &[id(save_id)])?;
        }
    }
    run(conn, "DELETE FROM saves WHERE SaveId=?", &[id(save_id)])?;
    Ok(DeletedSave { deleted: true, name })
}

/// What `rebind_slot` did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RebindResult {
    pub changed: bool,
    pub swapped: bool,
    pub name: String,
    pub swapped_with: Option<String>,
    pub swapped_with_id: Option<i64>,
}

/// Moves a save to a slot, swapping with its holder; None (reserve) is refused.
pub fn rebind_slot(conn: &Connection, save_id: i64, target_slot: Option<i64>) -> Result<RebindResult> {
    let row = one(
        conn,
        "SELECT SaveId, PlayerName, CurrentSlot FROM saves WHERE SaveId=?",
        &[id(save_id)],
    )?
    .ok_or_else(|| not_found(save_id))?;
    let name = js_string(or(&row, "PlayerName", &Value::String(String::new())));
    let from = slot_of(row.get("CurrentSlot"));
    let unchanged = RebindResult {
        changed: false,
        swapped: false,
        name: name.clone(),
        swapped_with: None,
        swapped_with_id: None,
    };
    let Some(to) = target_slot.filter(|to| from != Some(*to)) else {
        return Ok(unchanged);
    };

    let occupant = one(
        conn,
        "SELECT SaveId, PlayerName FROM saves WHERE CurrentSlot=?",
        &[SqlValue::Integer(to)],
    )?;
    let slot = |s: Option<i64>| s.map_or(SqlValue::Null, SqlValue::Integer);
    // CurrentSlot is unique (NULLs excepted): the moving save is parked first
    run(conn, "UPDATE saves SET CurrentSlot=NULL WHERE SaveId=?", &[id(save_id)])?;
    let occupant = occupant.map(|o| {
        (
            js_number(or(&o, "SaveId", &Value::Null)) as i64,
            js_string(or(&o, "PlayerName", &Value::String(String::new()))),
        )
    });
    if let Some((occupant_id, _)) = &occupant {
        run(
            conn,
            "UPDATE saves SET CurrentSlot=? WHERE SaveId=?",
            &[slot(from), id(*occupant_id)],
        )?;
    }
    run(
        conn,
        "UPDATE saves SET CurrentSlot=? WHERE SaveId=?",
        &[SqlValue::Integer(to), id(save_id)],
    )?;
    Ok(RebindResult {
        changed: true,
        swapped: occupant.is_some(),
        name,
        swapped_with_id: occupant.as_ref().map(|(i, _)| *i),
        swapped_with: occupant.map(|(_, n)| n),
    })
}

/// A save merged in by `import_save_into`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImportedSave {
    /// The imported player name, or the target's when the document has none.
    pub name: String,
    pub slot: Option<i64>,
    pub target_name: String,
}

/// Merges a portable save into one save without regressing it; idempotent.
// the target keeps its slot and SaveUID; `fallback_uid` only fills an empty one
pub fn import_save_into(
    conn: &Connection,
    portable: &PortableSave,
    target_save_id: i64,
    fallback_uid: &str,
) -> Result<ImportedSave> {
    let save_cols = columns(conn, "saves")?;
    let target = one(
        conn,
        "SELECT SaveId, PlayerName, CurrentSlot FROM saves WHERE SaveId=?",
        &[id(target_save_id)],
    )?
    .ok_or_else(|| not_found(target_save_id))?;

    merge_save_row(conn, target_save_id, &portable.save)?;
    if save_cols.iter().any(|c| c == "SaveUID") {
        let current = one(conn, "SELECT SaveUID FROM saves WHERE SaveId=?", &[id(target_save_id)])?;
        let uid = current
            .as_ref()
            .map(|r| js_string(or(r, "SaveUID", &Value::String(String::new()))))
            .unwrap_or_default();
        if uid.trim().is_empty() {
            run(
                conn,
                "UPDATE saves SET SaveUID=? WHERE SaveId=?",
                &[SqlValue::Text(fallback_uid.into()), id(target_save_id)],
            )?;
        }
    }
    merge_best_plays(conn, target_save_id, &portable.best_plays)?;
    union_insert(
        conn,
        "active_triggers",
        "Trigger",
        &portable.active_triggers,
        target_save_id,
    )?;
    merge_global_counters(conn, target_save_id, &portable.global_counters)?;
    apply_dan_titles(conn, target_save_id, &portable.dan_titles)?;
    union_insert(
        conn,
        "nameplate_titles",
        "NameplateId",
        &portable.nameplate_titles,
        target_save_id,
    )?;
    union_insert(
        conn,
        "unlocked_characters",
        "Asset",
        &portable.unlocked_characters,
        target_save_id,
    )?;
    union_insert(
        conn,
        "unlocked_puchicharas",
        "Asset",
        &portable.unlocked_puchicharas,
        target_save_id,
    )?;
    union_insert(
        conn,
        "unlocked_songs",
        "Asset",
        &portable.unlocked_songs,
        target_save_id,
    )?;

    let target_name = js_string(or(&target, "PlayerName", &Value::String(String::new())));
    Ok(ImportedSave {
        name: portable
            .save
            .get("PlayerName")
            .filter(|v| !v.is_null())
            .map_or_else(|| target_name.clone(), js_string),
        slot: slot_of(target.get("CurrentSlot")),
        target_name,
    })
}

fn strip_v(version: &str) -> &str {
    version.strip_prefix(['v', 'V']).unwrap_or(version)
}

/// True when an `imported` save is newer than the `current` database.
// the game migrates older saves forward but cannot read newer ones
pub fn is_newer_save(imported: Option<&str>, current: &str) -> bool {
    let imported = imported.unwrap_or(current);
    hub_model::versions::compare_versions(strip_v(imported), strip_v(current)) == Some(Ordering::Greater)
}

// -- instance flows

/// Name of the copy of Saves.db3 taken before a change, in local time.
pub fn backup_name() -> String {
    let now = jiff::ZonedDateTime::now();
    format!("Saves-{}-{:03}.db3", now.strftime("%Y%m%d-%H%M%S"), now.millisecond())
}

/// File name offered when exporting a save.
pub fn export_file_name(player_name: &str) -> String {
    format!("OpenTaiko-{player_name}.{}", crate::guard::EXPORT_SAVE_EXTENSION)
        .chars()
        .map(|c| {
            if matches!(c, '\\' | '/' | ':' | '*' | '?' | '"' | '<' | '>' | '|') {
                '_'
            } else {
                c
            }
        })
        .collect()
}

/// True when `error` is a load that gave up waiting for the disk.
pub fn is_timed_out(error: &Error) -> bool {
    matches!(error, Error::Message(m) if m == TIMED_OUT)
}

/// The save list of an instance.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SavesView {
    pub version: String,
    pub saves: Vec<SaveSummary>,
}

/// How an edit of Saves.db3 went.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SaveEdit<T> {
    /// The game the Hub started there runs; nothing was read or written.
    GameRunning,
    /// The instance has no Saves.db3.
    NoDatabase,
    Done(T),
}

// one edit of a save database at a time
fn edit_lock() -> &'static tokio::sync::Mutex<()> {
    static LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
    &LOCK
}

/// The instance's Saves.db3, None when it has none.
async fn read_db(guard: &Guard, instance_dir: &Path) -> Result<Option<(PathBuf, Vec<u8>)>> {
    let dir = {
        let (guard, dir) = (guard.clone(), instance_dir.to_path_buf());
        tokio::task::spawn_blocking(move || guard.instance_dir(dir))
            .await
            .map_err(|e| e.to_string())??
    };
    let path = dir.join(SAVES_DB);
    if !tokio::fs::try_exists(&path).await.unwrap_or(false) {
        return Ok(None);
    }
    let bytes = tokio::fs::read(&path)
        .await
        .map_err(|e| format!("Could not read {}: {e}", path.display()))?;
    Ok(Some((dir, bytes)))
}

async fn on_db<T: Send + 'static>(
    bytes: Vec<u8>,
    read_only: bool,
    work: impl FnOnce(&mut Connection) -> Result<T> + Send + 'static,
) -> Result<T> {
    tokio::task::spawn_blocking(move || {
        let mut conn = open_bytes(&bytes, read_only)?;
        work(&mut conn)
    })
    .await
    .map_err(|e| Error::from(e.to_string()))?
}

/// Reads the version and saves of an instance's Saves.db3; None when it has none.
pub async fn load_saves(guard: &Guard, instance_dir: &Path) -> Result<Option<SavesView>> {
    let read = tokio::time::timeout(LOAD_TIMEOUT, read_db(guard, instance_dir))
        .await
        .map_err(|_| {
            log::warn!(
                "Saves: reading {SAVES_DB} took longer than {} s",
                LOAD_TIMEOUT.as_secs()
            );
            Error::from(TIMED_OUT)
        })??;
    let Some((_, bytes)) = read else {
        return Ok(None);
    };
    on_db(bytes, true, |conn| {
        Ok(Some(SavesView {
            version: read_db_version(conn),
            saves: list_saves(conn)?,
        }))
    })
    .await
}

// runs `action` on a copy of Saves.db3, writes it back with a backup when asked
async fn edit<T: Send + 'static>(
    guard: &Guard,
    games: &RunningGames,
    jobs: &Jobs,
    instance_dir: &Path,
    action: impl FnOnce(&Connection) -> Result<(T, bool)> + Send + 'static,
) -> Result<SaveEdit<T>> {
    let _turn = edit_lock().lock().await;
    if games.is_running(instance_dir) {
        return Ok(SaveEdit::GameRunning);
    }
    let Some((dir, bytes)) = read_db(guard, instance_dir).await? else {
        return Ok(SaveEdit::NoDatabase);
    };
    let (result, written) = on_db(bytes, false, |conn| {
        let (result, write) = action(conn)?;
        Ok((result, if write { Some(database_bytes(conn)?) } else { None }))
    })
    .await?;
    if let Some(bytes) = written {
        let _moving = jobs.in_flight();
        jobs.check_not_closing()?;
        crate::writes::write_saves(guard, games, &dir, &backup_name(), bytes).await?;
    }
    Ok(SaveEdit::Done(result))
}

/// Adds an empty reserve save named `player_name`.
pub async fn create_save_in(
    guard: &Guard,
    games: &RunningGames,
    jobs: &Jobs,
    instance_dir: &Path,
    player_name: &str,
) -> Result<SaveEdit<CreatedSave>> {
    let name = player_name.to_string();
    edit(guard, games, jobs, instance_dir, move |conn| {
        Ok((create_save(conn, &name, &uuid::Uuid::new_v4().to_string())?, true))
    })
    .await
}

/// Deletes a reserve save; a slotted one is left as it is and nothing is written.
pub async fn delete_save_in(
    guard: &Guard,
    games: &RunningGames,
    jobs: &Jobs,
    instance_dir: &Path,
    save_id: i64,
) -> Result<SaveEdit<DeletedSave>> {
    edit(guard, games, jobs, instance_dir, move |conn| {
        let result = delete_save(conn, save_id)?;
        let write = result.deleted;
        Ok((result, write))
    })
    .await
}

/// Moves a save to slot `target_slot` (0-4), swapping with the save there.
pub async fn rebind_save_in(
    guard: &Guard,
    games: &RunningGames,
    jobs: &Jobs,
    instance_dir: &Path,
    save_id: i64,
    target_slot: i64,
) -> Result<SaveEdit<RebindResult>> {
    edit(guard, games, jobs, instance_dir, move |conn| {
        let result = rebind_slot(conn, save_id, Some(target_slot))?;
        let write = result.changed;
        Ok((result, write))
    })
    .await
}

/// How an import went.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ImportResult {
    Imported(ImportedSave),
    /// The document comes from a newer game than the database; nothing was written.
    Newer {
        imported: String,
        current: String,
    },
}

/// Merges `portable` into save `target_save_id`, unless it is newer than the database.
pub async fn import_save_in(
    guard: &Guard,
    games: &RunningGames,
    jobs: &Jobs,
    instance_dir: &Path,
    portable: &PortableSave,
    target_save_id: i64,
) -> Result<SaveEdit<ImportResult>> {
    let portable = portable.clone();
    edit(guard, games, jobs, instance_dir, move |conn| {
        let current = read_db_version(conn);
        if is_newer_save(portable.db_version.as_deref(), &current) {
            let imported = portable.db_version.clone().unwrap_or_else(|| "?".into());
            return Ok((ImportResult::Newer { imported, current }, false));
        }
        let uid = uuid::Uuid::new_v4().to_string();
        Ok((
            ImportResult::Imported(import_save_into(conn, &portable, target_save_id, &uid)?),
            true,
        ))
    })
    .await
}

/// One save as export JSON for `writes::export_save`; None without Saves.db3.
pub async fn export_save_json(guard: &Guard, instance_dir: &Path, save_id: i64) -> Result<Option<String>> {
    let Some((_, bytes)) = read_db(guard, instance_dir).await? else {
        return Ok(None);
    };
    on_db(bytes, true, move |conn| Ok(Some(export_save(conn, save_id)?.to_json()))).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const SCHEMA: &str = "
        CREATE TABLE saves (SaveId INTEGER PRIMARY KEY AUTOINCREMENT, PlayerName TEXT, CurrentMedals INTEGER DEFAULT 0,
            TotalPlaycount INTEGER DEFAULT 0, PlayerCharacter INTEGER DEFAULT 0, CurrentSlot INTEGER UNIQUE, SaveUID TEXT);
        CREATE TABLE best_plays (PlayId INTEGER PRIMARY KEY AUTOINCREMENT, ChartUniqueId TEXT, ChartDifficulty INTEGER,
            PlayMods INTEGER, ClearStatus INTEGER, ScoreRank INTEGER, HighScore INTEGER, TowerBestFloor INTEGER,
            PlayCount INTEGER, HighScoreGoodCount INTEGER, SaveId INTEGER);
        CREATE TABLE active_triggers (Trigger TEXT, SaveId INTEGER);
        CREATE TABLE global_counters (EntryId INTEGER PRIMARY KEY AUTOINCREMENT, CounterName TEXT, CounterValue REAL, SaveId INTEGER);
        CREATE TABLE dan_titles (DanTitleText TEXT UNIQUE, DanClearStatus INTEGER, DanIsGold INTEGER, SaveId INTEGER);
        CREATE TABLE nameplate_titles (NameplateId INTEGER, SaveId INTEGER);
        CREATE TABLE unlocked_characters (Asset TEXT, SaveId INTEGER);
        CREATE TABLE unlocked_puchicharas (Asset TEXT, SaveId INTEGER);
        CREATE TABLE unlocked_songs (Asset TEXT, SaveId INTEGER);
        CREATE TABLE opentaiko_version (SupportedVersion TEXT);
        INSERT INTO opentaiko_version VALUES ('v0.6.1.0');
        INSERT INTO saves (SaveId, PlayerName, CurrentMedals, TotalPlaycount, CurrentSlot, SaveUID) VALUES
            (1, 'Alice', 100, 10, 0, 'uid-a'), (2, 'Bob', 5, 1, 1, 'uid-b'), (3, 'Reserve', 0, 0, NULL, '');
        INSERT INTO best_plays (ChartUniqueId, ChartDifficulty, PlayMods, ClearStatus, ScoreRank, HighScore, TowerBestFloor, PlayCount, HighScoreGoodCount, SaveId)
            VALUES ('song1', 3, 0, 1, 4, 900000, 0, 3, 400, 1);
        INSERT INTO active_triggers VALUES ('t1', 1);
        INSERT INTO global_counters (CounterName, CounterValue, SaveId) VALUES ('coins', 7, 1);
        INSERT INTO dan_titles VALUES ('Dan 1', 1, 0, 1);
        INSERT INTO unlocked_characters VALUES ('chara-a', 1);
    ";

    fn fixture() -> Connection {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(SCHEMA).unwrap();
        conn
    }

    fn fixture_bytes() -> Vec<u8> {
        database_bytes(&mut fixture()).unwrap()
    }

    fn count(conn: &Connection, sql: &str) -> i64 {
        conn.query_row(sql, [], |r| r.get(0)).unwrap()
    }

    #[test]
    fn lists_slotted_saves_first_then_reserves() {
        let conn = fixture();
        let saves = list_saves(&conn).unwrap();
        let summary: Vec<_> = saves.iter().map(|s| (s.save_id, s.name.as_str(), s.slot)).collect();
        assert_eq!(
            summary,
            [(1, "Alice", Some(0)), (2, "Bob", Some(1)), (3, "Reserve", None)]
        );
        assert_eq!(saves[0].save_uid, "uid-a");
        assert_eq!(read_db_version(&conn), "v0.6.1.0");
    }

    #[test]
    fn a_database_without_uids_or_version_still_lists() {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(
            "CREATE TABLE saves (SaveId INTEGER PRIMARY KEY, PlayerName TEXT, CurrentSlot INTEGER);
            INSERT INTO saves VALUES (1, NULL, 0);",
        )
        .unwrap();
        let saves = list_saves(&conn).unwrap();
        assert_eq!(
            saves[0],
            SaveSummary {
                save_id: 1,
                name: String::new(),
                slot: Some(0),
                save_uid: String::new()
            }
        );
        assert_eq!(read_db_version(&conn), DEFAULT_DB_VERSION);
    }

    #[test]
    fn exports_a_save_with_what_is_attached_to_it() {
        let conn = fixture();
        let doc = export_save(&conn, 1).unwrap();
        assert_eq!(doc.db_version.as_deref(), Some("v0.6.1.0"));
        assert_eq!(doc.save["PlayerName"], json!("Alice"));
        assert!(!doc.save.contains_key("CurrentSlot"));
        assert_eq!(doc.best_plays.len(), 1);
        assert_eq!(doc.best_plays[0]["HighScore"], json!(900000));
        assert_eq!(doc.active_triggers, [json!("t1")]);
        assert_eq!(doc.global_counters[0]["CounterValue"], json!(7.0));
        assert_eq!(doc.unlocked_characters, [json!("chara-a")]);
        assert!(export_save(&conn, 99).is_err());
        let text = doc.to_json();
        assert_eq!(PortableSave::parse(&text).unwrap(), doc);
    }

    #[test]
    fn refuses_files_that_are_not_portable_saves() {
        for text in [
            "not json",
            "null",
            "[]",
            r#"{"format":"x","save":{}}"#,
            r#"{"format":"optk-save"}"#,
            r#"{"format":"optk-save","save":0}"#,
            r#"{"format":"optk-save","save":{},"bestPlays":"abc"}"#,
            r#"{"format":"optk-save","save":{},"bestPlays":[1]}"#,
        ] {
            assert!(PortableSave::parse(text).is_none(), "{text}");
        }
        let doc = PortableSave::parse(r#"{"format":"optk-save","save":{"PlayerName":"P"},"bestPlays":null}"#).unwrap();
        assert!(doc.best_plays.is_empty() && doc.db_version.is_none());
        assert_eq!(doc.player_name(), "P");
    }

    #[test]
    fn an_import_merges_without_regressing_and_twice_changes_nothing() {
        let conn = fixture();
        let mut doc = export_save(&conn, 1).unwrap();
        doc.save.insert("PlayerName".into(), json!("Imported"));
        doc.save.insert("CurrentMedals".into(), json!(50));
        doc.save.insert("TotalPlaycount".into(), json!(20));
        doc.best_plays[0].insert("HighScore".into(), json!(950000));
        doc.best_plays[0].insert("ScoreRank".into(), json!(5));
        doc.best_plays[0].insert("ClearStatus".into(), json!(0));
        doc.best_plays[0].insert("PlayCount".into(), json!(2));
        // an older export: no HighScoreGoodCount
        doc.best_plays[0].remove("HighScoreGoodCount");
        doc.best_plays.push(
            serde_json::from_value(
                json!({ "ChartUniqueId": "song2", "ChartDifficulty": 3, "PlayMods": 0, "HighScore": 1 }),
            )
            .unwrap(),
        );
        doc.active_triggers.push(json!("t2"));
        doc.global_counters[0].insert("CounterValue".into(), json!(3));
        doc.dan_titles
            .push(serde_json::from_value(json!({ "DanTitleText": "Dan 2", "DanClearStatus": 2 })).unwrap());

        for target_name in ["Bob", "Imported"] {
            let result = import_save_into(&conn, &doc, 2, "fallback").unwrap();
            assert_eq!(
                result,
                ImportedSave {
                    name: "Imported".into(),
                    slot: Some(1),
                    target_name: target_name.into()
                }
            );
        }
        let row: (String, i64, i64, String, Option<i64>) = conn
            .query_row(
                "SELECT PlayerName, CurrentMedals, TotalPlaycount, SaveUID, CurrentSlot FROM saves WHERE SaveId=2",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
            )
            .unwrap();
        assert_eq!(row, ("Imported".into(), 50, 20, "uid-b".into(), Some(1)));
        assert_eq!(count(&conn, "SELECT COUNT(*) FROM best_plays WHERE SaveId=2"), 2);
        assert_eq!(count(&conn, "SELECT COUNT(*) FROM active_triggers WHERE SaveId=2"), 2);
        assert_eq!(count(&conn, "SELECT COUNT(*) FROM global_counters WHERE SaveId=2"), 1);
        // the dan title of save 1 is upserted, not duplicated
        assert_eq!(count(&conn, "SELECT COUNT(*) FROM dan_titles"), 2);

        // merging into an existing record keeps the best of both
        let mut again = doc.clone();
        again.best_plays[0].insert("HighScore".into(), json!(800000));
        again.best_plays[0].insert("ClearStatus".into(), json!(3));
        again.best_plays[0].insert("PlayCount".into(), json!(9));
        import_save_into(&conn, &again, 1, "fallback").unwrap();
        let play: (i64, i64, i64, i64, i64) = conn
            .query_row(
                "SELECT HighScore, ScoreRank, ClearStatus, PlayCount, HighScoreGoodCount FROM best_plays WHERE SaveId=1 AND ChartUniqueId='song1'",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
            )
            .unwrap();
        assert_eq!(play, (900000, 4, 3, 9, 400));

        import_save_into(&conn, &doc, 1, "fallback").unwrap();
        let play: (i64, i64, i64) = conn
            .query_row("SELECT HighScore, ScoreRank, HighScoreGoodCount FROM best_plays WHERE SaveId=1 AND ChartUniqueId='song1'", [], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?))
            })
            .unwrap();
        // the imported score wins; the field it lacks keeps the local value
        assert_eq!(play, (950000, 5, 400));
    }

    #[test]
    fn a_target_without_a_uid_gets_the_fallback() {
        let conn = fixture();
        let doc = export_save(&conn, 1).unwrap();
        import_save_into(&conn, &doc, 3, "fresh").unwrap();
        assert_eq!(
            conn.query_row("SELECT SaveUID FROM saves WHERE SaveId=3", [], |r| r
                .get::<_, String>(0))
                .unwrap(),
            "fresh"
        );
        assert!(import_save_into(&conn, &doc, 42, "x").is_err());
    }

    #[test]
    fn creates_reserve_saves_and_deletes_only_reserves() {
        let conn = fixture();
        let created = create_save(&conn, "New", "uid-new").unwrap();
        assert_eq!(created.name, "New");
        let row: (Option<i64>, String) = conn
            .query_row(
                "SELECT CurrentSlot, SaveUID FROM saves WHERE SaveId=?",
                [created.save_id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert_eq!(row, (None, "uid-new".into()));

        assert_eq!(
            delete_save(&conn, 1).unwrap(),
            DeletedSave {
                deleted: false,
                name: "Alice".into()
            }
        );
        conn.execute("INSERT INTO best_plays (ChartUniqueId, SaveId) VALUES ('x', 3)", [])
            .unwrap();
        assert!(delete_save(&conn, 3).unwrap().deleted);
        assert_eq!(count(&conn, "SELECT COUNT(*) FROM saves WHERE SaveId=3"), 0);
        assert_eq!(count(&conn, "SELECT COUNT(*) FROM best_plays WHERE SaveId=3"), 0);
        assert!(delete_save(&conn, 3).is_err());
    }

    #[test]
    fn rebinding_swaps_with_the_occupant_and_never_empties_a_slot() {
        let conn = fixture();
        let slots = |conn: &Connection| -> Vec<Option<i64>> {
            let mut stmt = conn.prepare("SELECT CurrentSlot FROM saves ORDER BY SaveId").unwrap();
            stmt.query_map([], |r| r.get(0)).unwrap().map(|r| r.unwrap()).collect()
        };
        let swap = rebind_slot(&conn, 1, Some(1)).unwrap();
        assert!(swap.changed && swap.swapped);
        assert_eq!(
            (swap.swapped_with.as_deref(), swap.swapped_with_id),
            (Some("Bob"), Some(2))
        );
        assert_eq!(slots(&conn), [Some(1), Some(0), None]);

        // a reserve save entering a slot sends the occupant to reserve
        rebind_slot(&conn, 3, Some(0)).unwrap();
        assert_eq!(slots(&conn), [Some(1), None, Some(0)]);

        let free = rebind_slot(&conn, 2, Some(4)).unwrap();
        assert!(free.changed && !free.swapped);
        assert!(!rebind_slot(&conn, 2, Some(4)).unwrap().changed);
        assert!(!rebind_slot(&conn, 2, None).unwrap().changed);
        assert_eq!(slots(&conn), [Some(1), Some(4), Some(0)]);
    }

    #[test]
    fn only_a_newer_save_is_refused() {
        assert!(is_newer_save(Some("v0.6.2.0"), "v0.6.1.0"));
        assert!(!is_newer_save(Some("0.6.1.0"), "v0.6.1.0"));
        assert!(!is_newer_save(Some("v0.5.0.0"), "v0.6.1.0"));
        assert!(!is_newer_save(None, "v0.6.1.0"));
        assert!(!is_newer_save(Some("garbage"), "v0.6.1.0"));
    }

    #[test]
    fn names_backups_and_exports_safely() {
        assert!(crate::writes::is_backup_name(&backup_name()));
        assert_eq!(export_file_name("a/b:c?"), "OpenTaiko-a_b_c_.optksave");
    }

    #[test]
    fn reads_values_as_the_old_frontend_did() {
        assert_eq!(js_string(&json!(3.0)), "3");
        assert_eq!(js_string(&json!(1.5)), "1.5");
        assert_eq!(js_number(&json!(" 12 ")), 12.0);
        assert!(js_number(&json!("x")).is_nan());
        assert!(!js_truthy(&json!("")) && !js_truthy(&json!(0)) && js_truthy(&json!("0")));
    }

    fn instance() -> (Guard, tempfile::TempDir, PathBuf) {
        let (guard, tmp) = crate::guard::test_guard();
        let dir = guard.paths().legacy_instance().unwrap();
        std::fs::create_dir_all(&dir).unwrap();
        (guard, tmp, dir)
    }

    #[test]
    fn edits_write_a_new_database_and_keep_a_backup() {
        let (guard, _tmp, dir) = instance();
        let (games, jobs) = (RunningGames::default(), Jobs::default());
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        runtime.block_on(async {
            assert_eq!(load_saves(&guard, &dir).await.unwrap(), None);
            assert_eq!(
                create_save_in(&guard, &games, &jobs, &dir, "x").await.unwrap(),
                SaveEdit::NoDatabase
            );
            assert_eq!(export_save_json(&guard, &dir, 1).await.unwrap(), None);

            std::fs::write(dir.join(SAVES_DB), fixture_bytes()).unwrap();
            let view = load_saves(&guard, &dir).await.unwrap().unwrap();
            assert_eq!((view.version.as_str(), view.saves.len()), ("v0.6.1.0", 3));

            let SaveEdit::Done(created) = create_save_in(&guard, &games, &jobs, &dir, "New").await.unwrap() else {
                panic!()
            };
            assert_eq!(load_saves(&guard, &dir).await.unwrap().unwrap().saves.len(), 4);
            let backups = std::fs::read_dir(dir.join("SavesBackup")).unwrap().count();
            assert_eq!(backups, 1);

            // a slotted save is not deleted and nothing is written
            let SaveEdit::Done(kept) = delete_save_in(&guard, &games, &jobs, &dir, 1).await.unwrap() else {
                panic!()
            };
            assert!(!kept.deleted);
            assert_eq!(std::fs::read_dir(dir.join("SavesBackup")).unwrap().count(), 1);

            let SaveEdit::Done(gone) = delete_save_in(&guard, &games, &jobs, &dir, created.save_id)
                .await
                .unwrap()
            else {
                panic!()
            };
            assert!(gone.deleted);

            let json = export_save_json(&guard, &dir, 1).await.unwrap().unwrap();
            let mut doc = PortableSave::parse(&json).unwrap();
            doc.db_version = Some("v9.0.0.0".into());
            let newer = import_save_in(&guard, &games, &jobs, &dir, &doc, 2).await.unwrap();
            assert_eq!(
                newer,
                SaveEdit::Done(ImportResult::Newer {
                    imported: "v9.0.0.0".into(),
                    current: "v0.6.1.0".into()
                })
            );
            doc.db_version = None;
            let SaveEdit::Done(ImportResult::Imported(done)) =
                import_save_in(&guard, &games, &jobs, &dir, &doc, 2).await.unwrap()
            else {
                panic!()
            };
            assert_eq!(done.name, "Alice");

            let SaveEdit::Done(moved) = rebind_save_in(&guard, &games, &jobs, &dir, 2, 3).await.unwrap() else {
                panic!()
            };
            assert!(moved.changed && !moved.swapped);
            let view = load_saves(&guard, &dir).await.unwrap().unwrap();
            assert_eq!(view.saves.iter().find(|s| s.save_id == 2).unwrap().slot, Some(3));
        });
    }

    #[test]
    fn a_folder_that_is_no_instance_is_refused() {
        let (guard, tmp) = crate::guard::test_guard();
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        assert!(runtime.block_on(load_saves(&guard, tmp.path())).is_err());
    }
}
