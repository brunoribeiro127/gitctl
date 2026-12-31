//! Durations as the user writes and reads them, such as `5m`.

use std::time::Duration;

/// Parses a duration such as `30s`, `5m` or `1h`. A bare number is seconds.
///
/// # Errors
///
/// Returns a message for the user if `value` is not a duration above zero.
pub fn parse_duration(value: &str) -> Result<Duration, String> {
    let (number, unit) = match value.find(|c: char| !c.is_ascii_digit()) {
        Some(at) => value.split_at(at),
        None => (value, "s"),
    };
    let scale = match unit {
        "s" => 1,
        "m" => 60,
        "h" => 60 * 60,
        _ => return Err(format!("unknown unit `{unit}`, use s, m or h")),
    };
    let number: u64 = number
        .parse()
        .map_err(|_| format!("`{value}` is not a duration such as 30s, 5m or 1h"))?;
    match number.checked_mul(scale) {
        Some(0) => Err("the duration must be more than zero".to_owned()),
        Some(seconds) => Ok(Duration::from_secs(seconds)),
        None => Err(format!("`{value}` is too long")),
    }
}

/// `duration` in the largest unit that it is a whole number of: `1h`, `5m` or `90s`.
#[must_use]
pub fn format_duration(duration: Duration) -> String {
    match duration.as_secs() {
        0 => "0s".to_owned(),
        seconds if seconds % (60 * 60) == 0 => format!("{}h", seconds / (60 * 60)),
        seconds if seconds % 60 == 0 => format!("{}m", seconds / 60),
        seconds => format!("{seconds}s"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn durations_parse_with_units() {
        assert_eq!(parse_duration("30s"), Ok(Duration::from_secs(30)));
        assert_eq!(parse_duration("5m"), Ok(Duration::from_secs(300)));
        assert_eq!(parse_duration("1h"), Ok(Duration::from_secs(3600)));
        assert_eq!(parse_duration("90"), Ok(Duration::from_secs(90)));
    }

    #[test]
    fn bad_durations_are_rejected() {
        for value in ["", "m", "0s", "5d", "1.5m", "-1s", "18446744073709551615h"] {
            assert!(parse_duration(value).is_err(), "{value} should be rejected");
        }
    }

    #[test]
    fn durations_are_shown_in_the_largest_whole_unit() {
        assert_eq!(format_duration(Duration::from_secs(3600)), "1h");
        assert_eq!(format_duration(Duration::from_mins(90)), "90m");
        assert_eq!(format_duration(Duration::from_secs(300)), "5m");
        assert_eq!(format_duration(Duration::from_secs(90)), "90s");
        assert_eq!(format_duration(Duration::from_millis(200)), "0s");
    }
}
