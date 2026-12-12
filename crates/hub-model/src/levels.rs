//! Difficulty level display.

/// A half step is written as a "+" suffix: 8.5 gives "8+", 10.4 gives "10".
pub fn format_level(level: f64) -> String {
    let base = level.floor();
    if level - base >= 0.5 {
        format!("{base}+")
    } else {
        format!("{base}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn writes_a_half_step_as_plus() {
        assert_eq!(format_level(8.5), "8+");
        assert_eq!(format_level(10.7), "10+");
        assert_eq!(format_level(10.4), "10");
        assert_eq!(format_level(8.0), "8");
        assert_eq!(format_level(0.0), "0");
    }
}
