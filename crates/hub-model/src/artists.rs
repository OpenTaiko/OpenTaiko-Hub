//! Song credits: building the artist links of each song from the artists database rows.

use std::collections::HashMap;

use serde_json::Value;
use thiserror::Error;

use crate::types::{ArtistLinks, SongArtists};

pub const ARTISTS_DB_URL: &str = "https://opentaiko.github.io/artists_info.db3";

pub const ARTISTS_SQL: &str =
    "SELECT entryId, artist, youtube, soundcloud, spotify, bandcamp, bilibili, other FROM artists";
pub const SONGS_SQL: &str = "SELECT songUid, artists, link FROM songs";

/// A row of the artists table; `entry_id` is the id as text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArtistRow {
    pub entry_id: String,
    pub artist: String,
    pub youtube: Option<String>,
    pub soundcloud: Option<String>,
    pub spotify: Option<String>,
    pub bandcamp: Option<String>,
    pub bilibili: Option<String>,
    pub other: Option<String>,
}

/// A row of the songs table; `artists_json` is a JSON list of artist ids.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SongRow {
    pub song_uid: String,
    pub artists_json: Option<String>,
    pub link: Option<String>,
}

#[derive(Debug, Error)]
pub enum ArtistsError {
    #[error("The artists of song {song} are not a JSON list of ids")]
    BadArtists { song: String },
}

// an id as the text the artists table uses: 3 and 3.0 both read "3"
fn id_text(id: &Value) -> String {
    match id {
        Value::String(s) => s.clone(),
        Value::Number(n) => match n.as_f64() {
            Some(f) if f.fract() == 0.0 && f.abs() < 1e15 => format!("{}", f as i64),
            _ => n.to_string(),
        },
        other => other.to_string(),
    }
}

/// songUid to its artists and their links. An id with no artist row is skipped; a song
/// whose artists column is not a JSON list fails the whole load.
pub fn build_song_artists(
    artists: &[ArtistRow],
    songs: &[SongRow],
) -> Result<HashMap<String, SongArtists>, ArtistsError> {
    let by_id: HashMap<&str, ArtistLinks> = artists
        .iter()
        .map(|a| {
            (
                a.entry_id.as_str(),
                ArtistLinks {
                    artist: a.artist.clone(),
                    youtube: a.youtube.clone(),
                    soundcloud: a.soundcloud.clone(),
                    spotify: a.spotify.clone(),
                    bandcamp: a.bandcamp.clone(),
                    bilibili: a.bilibili.clone(),
                    other: a.other.clone(),
                },
            )
        })
        .collect();

    let mut by_song = HashMap::new();
    for song in songs {
        let json = song.artists_json.as_deref().filter(|j| !j.is_empty()).unwrap_or("[]");
        let bad = || ArtistsError::BadArtists {
            song: song.song_uid.clone(),
        };
        let ids = match serde_json::from_str::<Value>(json).map_err(|_| bad())? {
            Value::Array(ids) => ids,
            _ => return Err(bad()),
        };
        let artists = ids
            .iter()
            .filter_map(|id| by_id.get(id_text(id).as_str()).cloned())
            .collect();
        by_song.insert(
            song.song_uid.clone(),
            SongArtists {
                artists,
                link: song.link.clone(),
            },
        );
    }
    Ok(by_song)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn artist(id: &str, name: &str) -> ArtistRow {
        ArtistRow {
            entry_id: id.into(),
            artist: name.into(),
            youtube: Some("https://youtube.com/x".into()),
            soundcloud: None,
            spotify: None,
            bandcamp: None,
            bilibili: None,
            other: None,
        }
    }

    fn song(uid: &str, artists: Option<&str>, link: Option<&str>) -> SongRow {
        SongRow {
            song_uid: uid.into(),
            artists_json: artists.map(Into::into),
            link: link.map(Into::into),
        }
    }

    #[test]
    fn joins_a_song_to_its_artists_by_id() {
        let artists = [artist("1", "A"), artist("2", "B")];
        let songs = [
            song("s1", Some("[2, \"1\", 1.0]"), Some("https://song")),
            song("s2", Some("[9]"), None),
            song("s3", None, None),
            song("s4", Some(""), None),
        ];
        let by_song = build_song_artists(&artists, &songs).unwrap();
        let names = |uid: &str| {
            by_song[uid]
                .artists
                .iter()
                .map(|a| a.artist.clone())
                .collect::<Vec<_>>()
        };
        assert_eq!(names("s1"), ["B", "A", "A"]);
        assert_eq!(by_song["s1"].link.as_deref(), Some("https://song"));
        assert_eq!(
            by_song["s1"].artists[0].youtube.as_deref(),
            Some("https://youtube.com/x")
        );
        // an unknown id is skipped; no artists is an empty list
        assert!(names("s2").is_empty());
        assert!(names("s3").is_empty() && names("s4").is_empty());
        assert_eq!(by_song.len(), 4);
    }

    #[test]
    fn a_column_that_is_not_a_json_list_fails_the_load() {
        assert!(build_song_artists(&[], &[song("s", Some("not json"), None)]).is_err());
        assert!(build_song_artists(&[], &[song("s", Some("{\"a\":1}"), None)]).is_err());
    }
}
