//! Version parsing and compatibility rules for the <main>.<major>.<minor>.<revision> scheme.

use std::cmp::Ordering;

/// Four numeric parts; a three-part version has revision 0.
pub type ParsedVersion = [u64; 4];

/// From this version on, skins and the latest game always work together.
pub const SKIN_API_STABLE: &str = "0.7.0.0";

/// Parses "a.b.c" or "a.b.c.d" (surrounding whitespace allowed).
pub fn parse_version(version: &str) -> Option<ParsedVersion> {
    let mut out = [0u64; 4];
    let mut count = 0;
    for part in version.trim().split('.') {
        if count == 4 || part.is_empty() || !part.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        out[count] = part.parse().ok()?;
        count += 1;
    }
    (count >= 3).then_some(out)
}

/// Part by part, numerically; None when either side is not a version.
pub fn compare_versions(a: &str, b: &str) -> Option<Ordering> {
    Some(parse_version(a)?.cmp(&parse_version(b)?))
}

/// False for an unknown version.
pub fn is_version_at_least(version: Option<&str>, target: &str) -> bool {
    version
        .and_then(|v| compare_versions(v, target))
        .is_some_and(|c| c != Ordering::Less)
}

/// False for an unknown version.
pub fn is_version_below(version: Option<&str>, target: &str) -> bool {
    version
        .and_then(|v| compare_versions(v, target))
        .is_some_and(|c| c == Ordering::Less)
}

/// Same first three numbers, whatever the revision.
pub fn is_version_in_series(version: &str, main: u64, major: u64, minor: u64) -> bool {
    parse_version(version).is_some_and(|p| p[0] == main && p[1] == major && p[2] == minor)
}

fn full_version_prefix(v: &str) -> Option<&str> {
    // exactly four digit parts, no surrounding text
    let mut dots = 0;
    for part in v.split('.') {
        if part.is_empty() || !part.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        dots += 1;
    }
    if dots != 4 {
        return None;
    }
    let end = v.match_indices('.').nth(2)?.0;
    Some(&v[..end])
}

/// Skins made for one version fit the other: both four-part, same first three numbers.
pub fn is_skin_compatible(a: Option<&str>, b: Option<&str>) -> bool {
    match (a.and_then(full_version_prefix), b.and_then(full_version_prefix)) {
        (Some(pa), Some(pb)) => pa == pb,
        _ => false,
    }
}

/// True when a game update from `from` to `to` leaves the installed skins behind.
pub fn game_update_needs_skins(from: Option<&str>, to: Option<&str>) -> bool {
    !(is_version_at_least(from, SKIN_API_STABLE) && is_version_at_least(to, SKIN_API_STABLE))
        && !is_skin_compatible(to, from)
}

/// How a skin version fits an instance's game.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SkinFit {
    Fits,
    UpdateGame,
    Incompatible,
}

impl SkinFit {
    /// Name used by the old frontend ("fits", "update_game", "incompatible").
    pub fn as_str(self) -> &'static str {
        match self {
            SkinFit::Fits => "fits",
            SkinFit::UpdateGame => "update_game",
            SkinFit::Incompatible => "incompatible",
        }
    }
}

/// Before 0.7.0.0 the first three numbers must match; from then on a skin version the
/// instance lacks is flagged while the game is behind the latest release.
pub fn skin_fit(skin: Option<&str>, game: Option<&str>, latest_game: Option<&str>, has_this_version: bool) -> SkinFit {
    if is_version_at_least(skin, SKIN_API_STABLE) && is_version_at_least(game, SKIN_API_STABLE) {
        let behind = latest_game.is_some_and(|l| !l.is_empty()) && is_version_below(game, latest_game.unwrap_or(""));
        return if !has_this_version && behind {
            SkinFit::UpdateGame
        } else {
            SkinFit::Fits
        };
    }
    if is_skin_compatible(game, skin) {
        SkinFit::Fits
    } else {
        SkinFit::Incompatible
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_three_and_four_part_versions() {
        assert_eq!(parse_version("0.6.0"), Some([0, 6, 0, 0]));
        assert_eq!(parse_version(" 0.6.0.107 "), Some([0, 6, 0, 107]));
        assert_eq!(parse_version("v0.6.0"), None);
        assert_eq!(parse_version("0.6"), None);
        assert_eq!(parse_version("0.6.0.1.2"), None);
        assert_eq!(parse_version("0..1"), None);
        assert_eq!(parse_version(""), None);
    }

    #[test]
    fn compares_part_by_part_numerically() {
        assert_eq!(compare_versions("0.6.0.10", "0.6.0.9"), Some(Ordering::Greater));
        assert_eq!(compare_versions("0.6.0", "0.6.0.0"), Some(Ordering::Equal));
        assert_eq!(compare_versions("0.5.9", "0.6.0"), Some(Ordering::Less));
        assert_eq!(compare_versions("nope", "0.6.0"), None);
    }

    #[test]
    fn answers_unknown_versions_with_false() {
        assert!(is_version_at_least(Some("0.6.1"), "0.6.1"));
        assert!(!is_version_at_least(None, "0.6.1"));
        assert!(is_version_below(Some("0.6.0.107"), "0.6.1"));
        assert!(!is_version_below(None, "0.6.1"));
    }

    #[test]
    fn matches_a_release_series_whatever_the_revision() {
        assert!(is_version_in_series("0.6.0.107", 0, 6, 0));
        assert!(!is_version_in_series("0.7.0", 0, 6, 0));
    }

    #[test]
    fn skins_fit_when_only_the_patch_number_differs() {
        assert!(is_skin_compatible(Some("0.6.0.1"), Some("0.6.0.83")));
        assert!(!is_skin_compatible(Some("0.6.0.83"), Some("0.6.1.0")));
        assert!(!is_skin_compatible(Some("0.6.0"), Some("0.6.0.1")));
        assert!(!is_skin_compatible(Some("v0.6.0.1"), Some("0.6.0.1")));
        assert!(!is_skin_compatible(None, Some("0.6.0.1")));
        assert!(!is_skin_compatible(Some("Unknown"), Some("Unknown")));
    }

    #[test]
    fn skins_from_0_7_0_0_fit_the_latest_game() {
        let fit = |s, g, l, h| skin_fit(s, g, l, h);
        // skin, game, latest game, the instance already has this skin version
        assert_eq!(
            fit(Some("0.7.2.0"), Some("0.7.0.2"), Some("0.7.0.2"), false),
            SkinFit::Fits
        );
        assert_eq!(
            fit(Some("0.7.2.0"), Some("0.7.0.2"), Some("0.7.3.0"), true),
            SkinFit::Fits
        );
        assert_eq!(
            fit(Some("0.7.2.0"), Some("0.7.0.2"), Some("0.7.3.0"), false),
            SkinFit::UpdateGame
        );
        assert_eq!(
            fit(Some("0.7.0.0"), Some("0.8.0.0"), Some("0.8.0.0"), false),
            SkinFit::Fits
        );
        // latest release unknown (offline): nothing to warn about
        assert_eq!(fit(Some("0.7.2.0"), Some("0.7.0.2"), None, false), SkinFit::Fits);
        // before 0.7.0.0 on either side, the first three numbers must match
        assert_eq!(
            fit(Some("0.7.0.1"), Some("0.6.1.4"), Some("0.7.0.2"), false),
            SkinFit::Incompatible
        );
        assert_eq!(
            fit(Some("0.6.1.3"), Some("0.6.1.0"), Some("0.7.0.2"), false),
            SkinFit::Fits
        );
        assert_eq!(
            fit(Some("0.6.0.9"), Some("0.7.0.2"), Some("0.7.0.2"), true),
            SkinFit::Incompatible
        );
        assert_eq!(
            fit(Some("0.7.0.0"), None, Some("0.7.0.2"), false),
            SkinFit::Incompatible
        );
    }

    #[test]
    fn asks_for_new_skins_on_a_game_update_only_before_0_7_0_0() {
        assert!(!game_update_needs_skins(Some("0.7.0.2"), Some("0.7.1.0")));
        assert!(!game_update_needs_skins(Some("0.7.0.0"), Some("0.8.0.0")));
        assert!(game_update_needs_skins(Some("0.6.1.4"), Some("0.7.0.2")));
        assert!(game_update_needs_skins(Some("0.6.0.83"), Some("0.6.1.0")));
        assert!(!game_update_needs_skins(Some("0.6.1.2"), Some("0.6.1.4")));
        assert!(game_update_needs_skins(None, Some("0.7.0.2")));
    }
}
