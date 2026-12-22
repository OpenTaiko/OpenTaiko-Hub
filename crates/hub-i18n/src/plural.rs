//! CLDR cardinal plural rules of the shipped locales.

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
// fr and es: "many" (millions) is left out, no message has that branch
pub fn category(locale: &str, n: f64) -> Category {
    let n = n.abs();
    let is_int = n.fract() == 0.0;
    match language(locale) {
        "en" | "de" | "nl" | "es" if n == 1.0 => Category::One,
        "fr" if n < 2.0 => Category::One,
        "ru" if is_int => {
            let (m10, m100) = (n % 10.0, n % 100.0);
            if m10 == 1.0 && m100 != 11.0 {
                Category::One
            } else if (2.0..=4.0).contains(&m10) && !(12.0..=14.0).contains(&m100) {
                Category::Few
            } else {
                Category::Many
            }
        }
        // ja, zh, ko: no plural forms
        _ => Category::Other,
    }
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
    }

    #[test]
    fn spanish() {
        assert_eq!(category("es", 0.0), Category::Other);
        assert_eq!(category("es", 1.0), Category::One);
        assert_eq!(category("es", 2.0), Category::Other);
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
}
