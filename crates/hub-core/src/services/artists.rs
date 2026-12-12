//! Artist credits of the soundtrack.

use std::collections::HashMap;
use std::path::Path;

use hub_model::artists::{build_song_artists, ArtistRow, SongRow, ARTISTS_DB_URL, ARTISTS_SQL, SONGS_SQL};
use hub_model::types::SongArtists;
use rusqlite::Connection;
use serde_json::Value;

use super::saves::{js_string, js_truthy, json_of, open_bytes, sql_error, text_or_empty};
use crate::download::fetch_cached;
use crate::{Error, Result};

/// Rows of a query, each value as JSON.
pub(crate) fn query_values(conn: &Connection, sql: &str) -> Result<Vec<Vec<Value>>> {
    let mut stmt = conn.prepare(sql).map_err(sql_error)?;
    let width = stmt.column_count();
    let mut query = stmt.query([]).map_err(sql_error)?;
    let mut out = Vec::new();
    while let Some(row) = query.next().map_err(sql_error)? {
        out.push(
            (0..width)
                .map(|i| row.get_ref(i).map(json_of))
                .collect::<rusqlite::Result<_>>()
                .map_err(sql_error)?,
        );
    }
    Ok(out)
}

// null stays None, anything else as text
fn link(value: &Value) -> Option<String> {
    (!value.is_null()).then(|| js_string(value))
}

/// songUid to its artists and links, from the bytes of artists_info.db3.
pub fn song_artists_from_db(bytes: &[u8]) -> Result<HashMap<String, SongArtists>> {
    let conn = open_bytes(bytes, true)?;
    let artists: Vec<ArtistRow> = query_values(&conn, ARTISTS_SQL)?
        .iter()
        .map(|r| ArtistRow {
            entry_id: js_string(&r[0]),
            artist: text_or_empty(&r[1]),
            youtube: link(&r[2]),
            soundcloud: link(&r[3]),
            spotify: link(&r[4]),
            bandcamp: link(&r[5]),
            bilibili: link(&r[6]),
            other: link(&r[7]),
        })
        .collect();
    let songs: Vec<SongRow> = query_values(&conn, SONGS_SQL)?
        .iter()
        .map(|r| SongRow {
            song_uid: js_string(&r[0]),
            // a falsy column reads as no artists
            artists_json: js_truthy(&r[1]).then(|| js_string(&r[1])),
            link: link(&r[2]),
        })
        .collect();
    build_song_artists(&artists, &songs).map_err(|e| Error::from(e.to_string()))
}

/// Downloads the artists database (cached) and reads every song's credits.
pub async fn load_song_artists(cache_dir: &Path) -> Result<HashMap<String, SongArtists>> {
    let bytes = fetch_cached(cache_dir, ARTISTS_DB_URL, false).await?;
    tokio::task::spawn_blocking(move || song_artists_from_db(&bytes))
        .await
        .map_err(|e| Error::from(e.to_string()))?
}

#[cfg(test)]
mod tests {
    use super::*;

    fn database(sql: &str) -> Vec<u8> {
        let mut conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(sql).unwrap();
        super::super::saves::database_bytes(&mut conn).unwrap()
    }

    const SCHEMA: &str = "
        CREATE TABLE artists (entryId INTEGER, artist TEXT, youtube TEXT, soundcloud TEXT, spotify TEXT, bandcamp TEXT, bilibili TEXT, other TEXT);
        CREATE TABLE songs (songUid TEXT, artists TEXT, link TEXT);
    ";

    #[test]
    fn joins_songs_to_their_artists() {
        let bytes = database(&format!(
            "{SCHEMA}
            INSERT INTO artists VALUES (1, 'A', 'https://yt/a', NULL, NULL, NULL, NULL, NULL), (2, NULL, NULL, NULL, NULL, NULL, NULL, 42);
            INSERT INTO songs VALUES ('s1', '[2, 1, \"9\"]', 'https://song'), ('s2', NULL, NULL), ('s3', '', NULL);"
        ));
        let by_song = song_artists_from_db(&bytes).unwrap();
        assert_eq!(by_song.len(), 3);
        let s1 = &by_song["s1"];
        assert_eq!(
            s1.artists.iter().map(|a| a.artist.as_str()).collect::<Vec<_>>(),
            ["", "A"]
        );
        assert_eq!(s1.artists[0].other.as_deref(), Some("42"));
        assert_eq!(s1.artists[1].youtube.as_deref(), Some("https://yt/a"));
        assert_eq!(s1.link.as_deref(), Some("https://song"));
        assert!(by_song["s2"].artists.is_empty() && by_song["s3"].artists.is_empty());
    }

    #[test]
    fn a_damaged_database_or_artists_column_fails_the_load() {
        assert!(song_artists_from_db(b"not a database").is_err());
        assert!(
            song_artists_from_db(&database("CREATE TABLE songs (songUid TEXT, artists TEXT, link TEXT);")).is_err()
        );
        let bad = database(&format!("{SCHEMA} INSERT INTO songs VALUES ('s', 'oops', NULL);"));
        assert!(song_artists_from_db(&bad).is_err());
    }
}
