// SPDX-License-Identifier: GPL-3.0-or-later

//! Compact number formatting for the popup.

const GIB: f64 = (1u64 << 30) as f64;

/// Replaces the decimal point of a formatted number with `sep`.
fn with_separator(number: String, sep: &str) -> String {
    number.replacen('.', sep, 1)
}

/// Bytes as GiB with one decimal, without unit: `12.8`. `sep` is the
/// localized decimal separator.
pub fn gib(bytes: u64, sep: &str) -> String {
    with_separator(format!("{:.1}", bytes as f64 / GIB), sep)
}

/// Remaining time in its shortest form: `45 min`, `2 h 15`, `3 j 4 h`.
/// `day_unit` is the localized abbreviation of "day". Negative values count
/// as zero.
pub fn reset_short(secs: i64, day_unit: &str) -> String {
    let secs = secs.max(0);
    if secs < 3600 {
        format!("{} min", secs / 60)
    } else if secs < 86_400 {
        format!("{} h {:02}", secs / 3600, (secs % 3600) / 60)
    } else {
        let days = secs / 86_400;
        let hours = (secs % 86_400) / 3600;
        if hours == 0 {
            format!("{days} {day_unit}")
        } else {
            format!("{days} {day_unit} {hours} h")
        }
    }
}

/// Format an estimated exhaustion range in hours, or whole days for longer ranges.
pub fn forecast_range((low, high): (u32, u32), day_unit: &str) -> String {
    let (low, high, unit) = if high > 24 {
        ((low / 24).max(1), high.div_ceil(24), day_unit)
    } else {
        (low, high, "h")
    };
    if low == high {
        format!("{low} {unit}")
    } else {
        format!("{low}–{high} {unit}")
    }
}

/// Length of a quota window that has no name of its own: `3 h`, `2 j`,
/// `90 min`. `day_unit` is the localized abbreviation of "day". `None` when
/// the length is unknown.
pub fn window_length(window_minutes: Option<u32>, day_unit: &str) -> Option<String> {
    match window_minutes? {
        0 => None,
        m if m % 1440 == 0 => Some(format!("{} {day_unit}", m / 1440)),
        m if m % 60 == 0 => Some(format!("{} h", m / 60)),
        m => Some(format!("{m} min")),
    }
}

/// Token count with a metric suffix: `950`, `12.3k`, `6.0M`. `sep` is the
/// localized decimal separator.
pub fn tokens(count: u64, sep: &str) -> String {
    if count < 1_000 {
        count.to_string()
    } else if count < 1_000_000 {
        with_separator(format!("{:.1}k", count as f64 / 1e3), sep)
    } else {
        with_separator(format!("{:.1}M", count as f64 / 1e6), sep)
    }
}

/// `used` as a percentage of `total`, between 0 and 100. 0 when `total` is 0.
pub fn percent(used: u64, total: u64) -> u8 {
    if total == 0 {
        return 0;
    }
    (used as f64 * 100.0 / total as f64).round().min(100.0) as u8
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn window_length_in_days_hours_or_minutes() {
        assert_eq!(window_length(Some(1440), "j").as_deref(), Some("1 j"));
        assert_eq!(window_length(Some(2880), "d").as_deref(), Some("2 d"));
        assert_eq!(window_length(Some(180), "j").as_deref(), Some("3 h"));
        assert_eq!(window_length(Some(90), "j").as_deref(), Some("90 min"));
        assert_eq!(window_length(Some(0), "j"), None);
        assert_eq!(window_length(None, "j"), None);
    }

    #[test]
    fn sizes() {
        assert_eq!(gib(0, "."), "0.0");
        assert_eq!(gib(1 << 30, "."), "1.0");
        assert_eq!(gib(3 << 29, "."), "1.5");
        assert_eq!(gib(3 << 29, ","), "1,5");
    }

    #[test]
    fn exhaustion_estimates_use_whole_days_for_long_ranges() {
        assert_eq!(forecast_range((21, 40), "j"), "1–2 j");
        assert_eq!(forecast_range((21, 40), "d"), "1–2 d");
        assert_eq!(forecast_range((0, 25), "j"), "1–2 j");
        assert_eq!(forecast_range((48, 48), "d"), "2 d");
        assert_eq!(forecast_range((24, 24), "d"), "24 h");
        assert_eq!(forecast_range((13, 24), "j"), "13–24 h");
    }

    #[test]
    fn short_resets() {
        assert_eq!(reset_short(-5, "d"), "0 min");
        assert_eq!(reset_short(0, "d"), "0 min");
        assert_eq!(reset_short(59, "d"), "0 min");
        assert_eq!(reset_short(45 * 60, "d"), "45 min");
        assert_eq!(reset_short(2 * 3600 + 15 * 60, "j"), "2 h 15");
        assert_eq!(reset_short(86_399, "d"), "23 h 59");
        assert_eq!(reset_short(3 * 86_400 + 4 * 3600 + 59, "j"), "3 j 4 h");
        assert_eq!(reset_short(9 * 86_400, "j"), "9 j");
        assert_eq!(reset_short(9 * 86_400 + 3599, "d"), "9 d");
    }

    #[test]
    fn token_counts() {
        assert_eq!(tokens(950, ","), "950");
        assert_eq!(tokens(950, "."), "950");
        assert_eq!(tokens(12_340, "."), "12.3k");
        assert_eq!(tokens(12_340, ","), "12,3k");
        assert_eq!(tokens(6_016_506, "."), "6.0M");
        assert_eq!(tokens(6_016_506, ","), "6,0M");
    }

    #[test]
    fn percents() {
        assert_eq!(percent(1, 0), 0);
        assert_eq!(percent(1, 4), 25);
        assert_eq!(percent(9, 4), 100);
    }
}
