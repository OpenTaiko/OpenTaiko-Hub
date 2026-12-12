//! CLDR cardinal plural rules and number formatting for the shipped locales.

/// Plural category.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Category {
    One,
    Few,
    Many,
    Other,
}

impl Category {
    /// Selector word used in a message.
    pub fn name(self) -> &'static str {
        match self {
            Category::One => "one",
            Category::Few => "few",
            Category::Many => "many",
            Category::Other => "other",
        }
    }
}

fn language(locale: &str) -> &str {
    locale.split(['-', '_']).next().unwrap_or(locale)
}

/// Plural category of `n` in `locale`.
pub fn category(locale: &str, n: f64) -> Category {
    if !n.is_finite() {
        return Category::Other;
    }
    let n = n.abs();
    let is_int = n.fract() == 0.0;
    // integer part
    let i = n.trunc();
    match language(locale) {
        "en" | "de" | "nl" => {
            if is_int && i == 1.0 {
                Category::One
            } else {
                Category::Other
            }
        }
        "fr" => {
            if i == 0.0 || i == 1.0 {
                Category::One
            } else if is_int && n % 1_000_000.0 == 0.0 {
                Category::Many
            } else {
                Category::Other
            }
        }
        "es" => {
            if n == 1.0 {
                Category::One
            } else if is_int && n != 0.0 && n % 1_000_000.0 == 0.0 {
                Category::Many
            } else {
                Category::Other
            }
        }
        "ru" => {
            if !is_int {
                return Category::Other;
            }
            let m10 = i % 10.0;
            let m100 = i % 100.0;
            if m10 == 1.0 && m100 != 11.0 {
                Category::One
            } else if (2.0..=4.0).contains(&m10) && !(12.0..=14.0).contains(&m100) {
                Category::Few
            } else {
                Category::Many
            }
        }
        // ja, zh, ko
        _ => Category::Other,
    }
}

/// `n` as plain text, no grouping (JS `String(n)`).
pub fn plain_number(n: f64) -> String {
    if n.is_finite() && n.fract() == 0.0 && n.abs() < 1e15 {
        format!("{}", n as i64)
    } else {
        format!("{n}")
    }
}

// (group separator, decimal separator, min digits before grouping starts)
fn separators(locale: &str) -> (&'static str, &'static str, usize) {
    match language(locale) {
        "fr" => ("\u{202f}", ",", 4),
        "es" => (".", ",", 5),
        "de" | "nl" => (".", ",", 4),
        "ru" => ("\u{a0}", ",", 4),
        _ => (",", ".", 4),
    }
}

/// `n` as the locale writes it: grouped digits, up to three decimals.
pub fn format_number(locale: &str, n: f64) -> String {
    if !n.is_finite() {
        return if n.is_nan() {
            "NaN".into()
        } else if n > 0.0 {
            "∞".into()
        } else {
            "-∞".into()
        };
    }
    let (group, decimal, min_group) = separators(locale);
    let rounded = format!("{:.3}", n.abs());
    let (int_part, frac_part) = rounded.split_once('.').unwrap_or((&rounded, ""));
    let frac_part = frac_part.trim_end_matches('0');

    let digits: Vec<char> = int_part.chars().collect();
    let mut out = String::new();
    if digits.len() >= min_group {
        for (idx, c) in digits.iter().enumerate() {
            if idx > 0 && (digits.len() - idx).is_multiple_of(3) {
                out.push_str(group);
            }
            out.push(*c);
        }
    } else {
        out.extend(digits);
    }
    if !frac_part.is_empty() {
        out.push_str(decimal);
        out.push_str(frac_part);
    }
    if n < 0.0 && out.chars().any(|c| c != '0' && c.is_ascii_digit()) {
        out.insert(0, '-');
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn english_like() {
        for l in ["en", "de", "nl"] {
            assert_eq!(category(l, 0.0), Category::Other);
            assert_eq!(category(l, 1.0), Category::One);
            assert_eq!(category(l, 2.0), Category::Other);
            assert_eq!(category(l, 1.5), Category::Other);
        }
    }

    #[test]
    fn french_zero_and_one() {
        assert_eq!(category("fr", 0.0), Category::One);
        assert_eq!(category("fr", 1.0), Category::One);
        assert_eq!(category("fr", 1.5), Category::One);
        assert_eq!(category("fr", 2.0), Category::Other);
        assert_eq!(category("fr", 1_000_000.0), Category::Many);
    }

    #[test]
    fn spanish() {
        assert_eq!(category("es", 0.0), Category::Other);
        assert_eq!(category("es", 1.0), Category::One);
        assert_eq!(category("es", 2.0), Category::Other);
        assert_eq!(category("es", 1_000_000.0), Category::Many);
    }

    #[test]
    fn russian() {
        let cases = [
            (0.0, Category::Many),
            (1.0, Category::One),
            (2.0, Category::Few),
            (4.0, Category::Few),
            (5.0, Category::Many),
            (11.0, Category::Many),
            (12.0, Category::Many),
            (14.0, Category::Many),
            (21.0, Category::One),
            (22.0, Category::Few),
            (25.0, Category::Many),
            (101.0, Category::One),
            (111.0, Category::Many),
            (112.0, Category::Many),
            (1.5, Category::Other),
        ];
        for (n, want) in cases {
            assert_eq!(category("ru", n), want, "ru {n}");
        }
    }

    #[test]
    fn cjk_other_only() {
        for l in ["ja", "ko", "zh-Hans", "zh-Hant"] {
            for n in [0.0, 1.0, 2.0, 11.0] {
                assert_eq!(category(l, n), Category::Other);
            }
        }
    }

    #[test]
    fn numbers() {
        assert_eq!(format_number("en", 1234.0), "1,234");
        assert_eq!(format_number("en", 12.0), "12");
        assert_eq!(format_number("en", 1234567.5), "1,234,567.5");
        assert_eq!(format_number("de", 1234.0), "1.234");
        assert_eq!(format_number("es", 1234.0), "1234");
        assert_eq!(format_number("es", 12345.0), "12.345");
        assert_eq!(format_number("fr", 1234.0), "1\u{202f}234");
        assert_eq!(format_number("ru", 1234.0), "1\u{a0}234");
        assert_eq!(format_number("fr", 0.25), "0,25");
        assert_eq!(format_number("en", -3.0), "-3");
        assert_eq!(plain_number(3.0), "3");
        assert_eq!(plain_number(2.5), "2.5");
    }
}
