// SPDX-License-Identifier: Apache-2.0
//! The moments and lengths of time somebody writes into a request.

use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;

/// The seconds in `text`: `30s`, `10m`, `1h30m`, `2 days`.
pub fn length(text: &str) -> Option<u64> {
    let mut rest = text.trim();
    if rest.is_empty() {
        return None;
    }
    let mut sum: u64 = 0;
    while !rest.is_empty() {
        let digits = rest.bytes().take_while(u8::is_ascii_digit).count();
        let number: u64 = rest[..digits].parse().ok()?;
        rest = rest[digits..].trim_start();
        let letters = rest.bytes().take_while(u8::is_ascii_alphabetic).count();
        let unit = match rest[..letters].to_lowercase().as_str() {
            "s" | "sec" | "secs" | "second" | "seconds" => 1,
            "m" | "min" | "mins" | "minute" | "minutes" => 60,
            "h" | "hour" | "hours" => 60 * 60,
            "d" | "day" | "days" => 24 * 60 * 60,
            _ => return None,
        };
        sum = sum.checked_add(number.checked_mul(unit)?)?;
        rest = rest[letters..].trim_start();
    }
    Some(sum)
}

/// The moment in `text`, seen from `now`: seconds since 1970, a length of
/// time, or a date and a time as RFC 3339 has it.
pub fn moment(text: &str, now: u64) -> Option<u64> {
    let text = text.trim();
    if let Ok(seconds) = text.parse() {
        return Some(seconds);
    }
    if let Some(length) = length(text) {
        return now.checked_add(length);
    }
    let moment = OffsetDateTime::parse(text, &Rfc3339).ok()?;
    u64::try_from(moment.unix_timestamp()).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lengths_have_a_unit() {
        assert_eq!(length("30s"), Some(30));
        assert_eq!(length("1h30m"), Some(5400));
        assert_eq!(length("2 days"), Some(172_800));
        for text in ["", "5", "m", "5 years", "-5m", "99999999999999999999s", "ü"] {
            assert_eq!(length(text), None, "{text}");
        }
    }

    #[test]
    fn a_moment_is_a_number_a_length_or_a_date() {
        assert_eq!(moment("1700000000", 5), Some(1_700_000_000));
        assert_eq!(moment("10m", 1000), Some(1600));
        assert_eq!(moment("2023-11-14T23:13:20+01:00", 5), Some(1_700_000_000));
        assert_eq!(moment("tomorrow", 5), None);
        assert_eq!(moment("1969-01-01T00:00:00Z", 5), None);
    }
}
