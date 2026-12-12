//! Numbers, sizes and dates written the way the Hub's language writes them.
//!
//! Separators and unit names come from a small table per language, matching what the web
//! formatter gave ("850 Mo" in French). An unknown locale is written as English.

const NBSP: &str = "\u{a0}";
const NARROW_NBSP: &str = "\u{202f}";

struct Symbols {
    decimal: &'static str,
    group: &'static str,
    /// Numbers of fewer digits than this are not grouped (4 for Spanish: "1234", "10.000").
    min_group_digits: usize,
    /// Between number and unit.
    unit_gap: &'static str,
    kilobyte: &'static str,
    megabyte: &'static str,
    gigabyte: &'static str,
}

const fn symbols(
    decimal: &'static str,
    group: &'static str,
    min_group_digits: usize,
    unit_gap: &'static str,
    units: [&'static str; 3],
) -> Symbols {
    Symbols {
        decimal,
        group,
        min_group_digits,
        unit_gap,
        kilobyte: units[0],
        megabyte: units[1],
        gigabyte: units[2],
    }
}

fn language(locale: &str) -> String {
    locale.split(['-', '_']).next().unwrap_or("").to_lowercase()
}

fn symbols_of(locale: &str) -> Symbols {
    match language(locale).as_str() {
        "fr" => symbols(",", NARROW_NBSP, 4, NBSP, ["ko", "Mo", "Go"]),
        "de" => symbols(",", ".", 4, NBSP, ["kB", "MB", "GB"]),
        "es" => symbols(",", ".", 5, NBSP, ["kB", "MB", "GB"]),
        "nl" => symbols(",", ".", 4, NBSP, ["kB", "MB", "GB"]),
        "ru" => symbols(",", NBSP, 4, NBSP, ["КБ", "МБ", "ГБ"]),
        "ja" | "zh" => symbols(".", ",", 4, "", ["kB", "MB", "GB"]),
        "ko" => symbols(".", ",", 4, "", ["KB", "MB", "GB"]),
        _ => symbols(".", ",", 4, " ", ["kB", "MB", "GB"]),
    }
}

/// Rounds half away from zero to `digits` places and writes it with the locale's separators.
fn number(value: f64, digits: usize, s: &Symbols) -> String {
    let scale = 10f64.powi(digits as i32);
    let rounded = (value.abs() * scale).round() / scale;
    let fixed = format!("{rounded:.digits$}");
    let (int, frac) = fixed.split_once('.').unwrap_or((fixed.as_str(), ""));

    let mut grouped = String::new();
    if int.len() >= s.min_group_digits {
        for (i, c) in int.chars().enumerate() {
            if i > 0 && (int.len() - i) % 3 == 0 {
                grouped.push_str(s.group);
            }
            grouped.push(c);
        }
    } else {
        grouped.push_str(int);
    }
    let sign = if value < 0.0 && rounded != 0.0 { "-" } else { "" };
    if frac.is_empty() {
        format!("{sign}{grouped}")
    } else {
        format!("{sign}{grouped}{}{frac}", s.decimal)
    }
}

/// A number with up to `fraction_digits` fixed decimals.
pub fn format_number(value: f64, fraction_digits: usize, locale: &str) -> String {
    number(value, fraction_digits, &symbols_of(locale))
}

fn with_unit(value: f64, unit: fn(&Symbols) -> &'static str, digits: usize, s: &Symbols) -> String {
    format!("{}{}{}", number(value, digits, s), s.unit_gap, unit(s))
}

/// A size given in megabytes: "850 MB", "1.2 GB".
pub fn format_size(mb: f64, locale: &str) -> String {
    let s = symbols_of(locale);
    if mb >= 1024.0 {
        with_unit(mb / 1024.0, |s| s.gigabyte, 1, &s)
    } else {
        with_unit(mb.round().max(1.0), |s| s.megabyte, 0, &s)
    }
}

/// A size given in bytes, down to KB.
pub fn format_bytes(bytes: f64, locale: &str) -> String {
    let s = symbols_of(locale);
    const KB: f64 = 1024.0;
    if bytes >= KB * KB * KB {
        with_unit(bytes / (KB * KB * KB), |s| s.gigabyte, 2, &s)
    } else if bytes >= KB * KB {
        with_unit(bytes / (KB * KB), |s| s.megabyte, 1, &s)
    } else {
        with_unit((bytes / KB).round(), |s| s.kilobyte, 0, &s)
    }
}

/// Calendar date and clock time, in the zone the caller chose.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DateTime {
    pub year: i32,
    pub month: u32,
    pub day: u32,
    pub hour: u32,
    pub minute: u32,
    pub second: u32,
}

impl DateTime {
    /// From Unix seconds, shifted by `utc_offset_secs` (the local zone's offset, 0 for UTC).
    pub fn from_unix(secs: i64, utc_offset_secs: i32) -> DateTime {
        let t = secs + i64::from(utc_offset_secs);
        let days = t.div_euclid(86_400);
        let rem = t.rem_euclid(86_400);
        // civil date from a day count (Hinnant's algorithm)
        let z = days + 719_468;
        let era = z.div_euclid(146_097);
        let doe = z.rem_euclid(146_097);
        let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
        let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
        let mp = (5 * doy + 2) / 153;
        let day = (doy - (153 * mp + 2) / 5 + 1) as u32;
        let month = (if mp < 10 { mp + 3 } else { mp - 9 }) as u32;
        let year = (yoe + era * 400 + i64::from(month <= 2)) as i32;
        DateTime {
            year,
            month,
            day,
            hour: (rem / 3_600) as u32,
            minute: (rem % 3_600 / 60) as u32,
            second: (rem % 60) as u32,
        }
    }
}

/// Date and time the way the locale writes them numerically ("12/31/2026, 3:04:05 PM" in English).
pub fn format_date_time(dt: DateTime, locale: &str) -> String {
    let DateTime {
        year,
        month,
        day,
        hour,
        minute,
        second,
    } = dt;
    let (h12, meridiem) = (
        if hour % 12 == 0 { 12 } else { hour % 12 },
        if hour < 12 { "AM" } else { "PM" },
    );
    match language(locale).as_str() {
        "fr" => format!("{day:02}/{month:02}/{year} {hour:02}:{minute:02}:{second:02}"),
        "de" => format!("{day}.{month}.{year}, {hour:02}:{minute:02}:{second:02}"),
        "es" => format!("{day}/{month}/{year}, {hour}:{minute:02}:{second:02}"),
        "nl" => format!("{day}-{month}-{year} {hour:02}:{minute:02}:{second:02}"),
        "ru" => format!("{day:02}.{month:02}.{year}, {hour:02}:{minute:02}:{second:02}"),
        "ja" => format!("{year}/{month}/{day} {hour}:{minute:02}:{second:02}"),
        "zh" => format!("{year}/{month}/{day} {hour:02}:{minute:02}:{second:02}"),
        "ko" => {
            let (h, m) = (h12, if hour < 12 { "오전" } else { "오후" });
            format!("{year}. {month}. {day}. {m} {h}:{minute:02}:{second:02}")
        }
        _ => format!("{month}/{day}/{year}, {h12}:{minute:02}:{second:02} {meridiem}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn writes_sizes_in_megabytes_and_gigabytes() {
        assert_eq!(format_size(850.0, "en"), "850 MB");
        assert_eq!(format_size(1228.8, "en"), "1.2 GB");
        assert_eq!(format_size(1024.0, "en"), "1.0 GB");
        // a size under 1 MB reads as 1 MB, never 0
        assert_eq!(format_size(0.2, "en"), "1 MB");
        assert_eq!(format_size(0.0, "en"), "1 MB");
        assert_eq!(format_size(2.5, "en"), "3 MB");
    }

    #[test]
    fn writes_units_and_separators_of_the_language() {
        assert_eq!(format_size(850.0, "fr"), "850\u{a0}Mo");
        assert_eq!(format_size(1228.8, "fr-FR"), "1,2\u{a0}Go");
        assert_eq!(format_size(1228.8, "de"), "1,2\u{a0}GB");
        assert_eq!(format_size(850.0, "ja"), "850MB");
        assert_eq!(format_size(850.0, "ru"), "850\u{a0}МБ");
        // unknown locale reads as English
        assert_eq!(format_size(850.0, "xx"), "850 MB");
    }

    #[test]
    fn writes_byte_sizes_down_to_kilobytes() {
        assert_eq!(format_bytes(512.0, "en"), "1 kB");
        assert_eq!(format_bytes(300.0 * 1024.0, "en"), "300 kB");
        assert_eq!(format_bytes(5.5 * 1024.0 * 1024.0, "en"), "5.5 MB");
        assert_eq!(format_bytes(1.234 * 1024.0 * 1024.0 * 1024.0, "en"), "1.23 GB");
        assert_eq!(format_bytes(300.0 * 1024.0, "fr"), "300\u{a0}ko");
        assert_eq!(format_bytes(0.0, "en"), "0 kB");
    }

    #[test]
    fn groups_digits_by_locale() {
        assert_eq!(format_number(1234567.891, 2, "en"), "1,234,567.89");
        assert_eq!(format_number(1234567.891, 2, "de"), "1.234.567,89");
        assert_eq!(format_number(1234567.0, 0, "fr"), "1\u{202f}234\u{202f}567");
        assert_eq!(format_number(999.0, 0, "en"), "999");
        assert_eq!(format_number(-1234.5, 1, "en"), "-1,234.5");
        // Spanish leaves four digits ungrouped
        assert_eq!(format_number(1234.0, 0, "es"), "1234");
        assert_eq!(format_number(12345.0, 0, "es"), "12.345");
        // rounds half away from zero
        assert_eq!(format_number(2.5, 0, "en"), "3");
        assert_eq!(format_number(0.04, 1, "en"), "0.0");
        assert_eq!(format_number(-0.04, 1, "en"), "0.0");
    }

    #[test]
    fn converts_unix_time_to_a_calendar_date() {
        let dt = DateTime::from_unix(0, 0);
        assert_eq!(
            (dt.year, dt.month, dt.day, dt.hour, dt.minute, dt.second),
            (1970, 1, 1, 0, 0, 0)
        );
        // 2026-12-12 15:04:05 UTC
        let dt = DateTime::from_unix(1_797_087_845, 0);
        assert_eq!(
            (dt.year, dt.month, dt.day, dt.hour, dt.minute, dt.second),
            (2026, 12, 12, 15, 4, 5)
        );
        // leap day, shifted one hour
        let dt = DateTime::from_unix(1_709_164_800, 3_600);
        assert_eq!((dt.year, dt.month, dt.day, dt.hour), (2024, 2, 29, 1));
        let dt = DateTime::from_unix(-1, 0);
        assert_eq!(
            (dt.year, dt.month, dt.day, dt.hour, dt.minute, dt.second),
            (1969, 12, 31, 23, 59, 59)
        );
    }

    #[test]
    fn writes_date_and_time_in_the_order_of_the_language() {
        let dt = DateTime {
            year: 2026,
            month: 3,
            day: 7,
            hour: 15,
            minute: 4,
            second: 5,
        };
        assert_eq!(format_date_time(dt, "en"), "3/7/2026, 3:04:05 PM");
        assert_eq!(format_date_time(dt, "fr"), "07/03/2026 15:04:05");
        assert_eq!(format_date_time(dt, "de"), "7.3.2026, 15:04:05");
        assert_eq!(format_date_time(dt, "ja"), "2026/3/7 15:04:05");
        let midnight = DateTime { hour: 0, ..dt };
        assert_eq!(format_date_time(midnight, "en"), "3/7/2026, 12:04:05 AM");
    }
}
