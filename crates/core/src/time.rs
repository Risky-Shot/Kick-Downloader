//! Checked microsecond time parsing and formatting.
//!
//! User input uses `HH:MM:SS[.ffffff]`. Hours may exceed 23. Fractional digits
//! are microseconds; more than six fractional digits are rejected. All
//! arithmetic is checked so overflowing values become errors.

use crate::error::{AppError, Result};

pub const US_PER_SECOND: u64 = 1_000_000;
pub const US_PER_MINUTE: u64 = 60 * US_PER_SECOND;
pub const US_PER_HOUR: u64 = 60 * US_PER_MINUTE;

fn parse_component(part: &str, max: Option<u64>, name: &str, input: &str) -> Result<u64> {
    if part.is_empty() || !part.bytes().all(|b| b.is_ascii_digit()) {
        return Err(AppError::invalid_time(format!(
            "invalid {name} in time '{input}'"
        )));
    }
    let value = part
        .parse::<u64>()
        .map_err(|_| AppError::invalid_time(format!("{name} overflow in time '{input}'")))?;
    if let Some(max) = max {
        if value >= max {
            return Err(AppError::invalid_time(format!(
                "{name} out of range in time '{input}'"
            )));
        }
    }
    Ok(value)
}

/// Parse `HH:MM:SS[.ffffff]` into checked microseconds.
pub fn parse_time_us(input: &str) -> Result<u64> {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return Err(AppError::invalid_time("empty time value".to_string()));
    }
    if trimmed.starts_with('-') || trimmed.starts_with('+') {
        return Err(AppError::invalid_time(format!(
            "signed time is not allowed: '{input}'"
        )));
    }
    let mut parts = trimmed.split(':');
    let hours = parts
        .next()
        .ok_or_else(|| AppError::invalid_time(format!("missing hours in '{input}'")))?;
    let minutes = parts
        .next()
        .ok_or_else(|| AppError::invalid_time(format!("missing minutes in '{input}'")))?;
    let seconds_part = parts
        .next()
        .ok_or_else(|| AppError::invalid_time(format!("missing seconds in '{input}'")))?;
    if parts.next().is_some() {
        return Err(AppError::invalid_time(format!(
            "too many time fields in '{input}'"
        )));
    }
    if hours.len() < 2 {
        return Err(AppError::invalid_time(format!(
            "hours need at least two digits in '{input}'"
        )));
    }
    let hours = parse_component(hours, None, "hours", input)?;
    let minutes = parse_component(minutes, Some(60), "minutes", input)?;
    let (seconds_text, fraction_text) = match seconds_part.split_once('.') {
        Some((s, f)) => (s, Some(f)),
        None => (seconds_part, None),
    };
    let seconds = parse_component(seconds_text, Some(60), "seconds", input)?;
    let frac_us = match fraction_text {
        None => 0,
        Some(f) => {
            if f.is_empty() || f.len() > 6 || !f.bytes().all(|b| b.is_ascii_digit()) {
                return Err(AppError::invalid_time(format!(
                    "fractional seconds must have 1 to 6 digits in '{input}'"
                )));
            }
            let mut value: u64 = f.parse().unwrap_or(0);
            for _ in f.len()..6 {
                value *= 10;
            }
            value
        }
    };

    let seconds_total = hours
        .checked_mul(3600)
        .and_then(|v| minutes.checked_mul(60).and_then(|m| v.checked_add(m)))
        .and_then(|v| v.checked_add(seconds))
        .ok_or_else(|| AppError::invalid_time(format!("time overflow in '{input}'")))?;
    seconds_total
        .checked_mul(US_PER_SECOND)
        .and_then(|v| v.checked_add(frac_us))
        .ok_or_else(|| AppError::invalid_time(format!("time overflow in '{input}'")))
}

/// Format microseconds as `HH:MM:SS[.ffffff]`.
pub fn format_time_us(us: u64) -> String {
    let seconds = us / US_PER_SECOND;
    let fraction = us % US_PER_SECOND;
    let hours = seconds / 3600;
    let minutes = (seconds % 3600) / 60;
    let secs = seconds % 60;
    if fraction == 0 {
        format!("{hours:02}:{minutes:02}:{secs:02}")
    } else {
        let text = format!("{fraction:06}");
        let trimmed = text.trim_end_matches('0');
        format!("{hours:02}:{minutes:02}:{secs:02}.{trimmed}")
    }
}

/// Parse `HH:MM:SS[.ffffff]-HH:MM:SS[.ffffff]` into a checked pair.
///
/// Range IDs are assigned by the caller in the order given.
pub fn parse_range_arg(input: &str) -> Result<(u64, u64)> {
    let trimmed = input.trim();
    let (start_text, end_text) = trimmed
        .split_once('-')
        .ok_or_else(|| AppError::invalid_range_spec(format!("range '{input}' needs start-end")))?;
    if end_text.contains('-') {
        return Err(AppError::invalid_range_spec(format!(
            "range '{input}' has more than one dash"
        )));
    }
    let start = parse_time_us(start_text)?;
    let end = parse_time_us(end_text)?;
    Ok((start, end))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_hours_above_23() {
        assert_eq!(parse_time_us("01:00:00").unwrap(), 3_600_000_000);
        assert_eq!(parse_time_us("04:00:00").unwrap(), 14_400_000_000);
        assert_eq!(parse_time_us("100:00:00").unwrap(), 360_000_000_000);
    }

    #[test]
    fn parses_fractional_seconds() {
        assert_eq!(parse_time_us("00:00:06.006").unwrap(), 6_006_000);
        assert_eq!(parse_time_us("00:00:00.000001").unwrap(), 1);
        assert_eq!(parse_time_us("00:00:01.5").unwrap(), 1_500_000);
    }

    #[test]
    fn rejects_invalid_inputs() {
        for bad in [
            "",
            "abc",
            "1:00:00",
            "00:60:00",
            "00:00:60",
            "00:00:01.1234567",
            "-00:00:01",
            "00:00:01-00:00:02",
            "00:00:00.",
        ] {
            assert!(parse_time_us(bad).is_err(), "should reject {bad:?}");
        }
        for bad in ["01:00:00", "a-b", "01:00:00-02:00:00-03:00:00"] {
            assert!(parse_range_arg(bad).is_err(), "should reject {bad:?}");
        }
    }

    #[test]
    fn formats_round_trip() {
        for value in [0u64, 1, 1_500_000, 3_600_000_000, 14_399_999_999] {
            let text = format_time_us(value);
            assert_eq!(parse_time_us(&text).unwrap(), value, "text={text}");
        }
    }

    #[test]
    fn range_arg_splits_at_dash() {
        assert_eq!(
            parse_range_arg("01:00:00-02:00:00").unwrap(),
            (3_600_000_000, 7_200_000_000)
        );
    }
}
