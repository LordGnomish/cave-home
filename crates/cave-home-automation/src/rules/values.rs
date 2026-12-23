// SPDX-License-Identifier: Apache-2.0
//! What a text in a rule stands for.
//!
//! Home Assistant reads its files by the rules of YAML 1.1, most other
//! programs by those of YAML 1.2, and people by neither. Where the three
//! agree the value is taken; where they do not, the text is
//! [`Scalar::Unsure`] or [`Scalar::Word`] and the person is asked to say it
//! in a way that has one meaning.

use std::time::Duration;

use serde_json::Number;

/// The longest wait: Tokio's timers go "to 68719476734 milliseconds
/// (approximately 2.2 years)" (`tokio::time::sleep`).
pub(crate) const LONGEST_WAIT: u64 = 68_719_476_734;

/// A text without quotes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Scalar {
    /// `true` or `false`.
    Bool(bool),
    /// `on`, `off`, `yes`, `no`: yes or no in YAML 1.1, a word in YAML 1.2.
    Word(bool),
    Number(Number),
    /// A number that is read in more than one way.
    Unsure,
    Text,
}

/// What `text` without quotes stands for where any value can stand.
pub(super) fn scalar(text: &str) -> Scalar {
    match text {
        "true" | "True" | "TRUE" => return Scalar::Bool(true),
        "false" | "False" | "FALSE" => return Scalar::Bool(false),
        "yes" | "Yes" | "YES" | "on" | "On" | "ON" => return Scalar::Word(true),
        "no" | "No" | "NO" | "off" | "Off" | "OFF" => return Scalar::Word(false),
        _ => {}
    }
    let unsigned = text.strip_prefix(['-', '+']).unwrap_or(text);
    if matches!(
        unsigned,
        ".inf" | ".Inf" | ".INF" | ".nan" | ".NaN" | ".NAN"
    ) {
        return Scalar::Unsure;
    }
    let starts_like_a_number = unsigned
        .strip_prefix('.')
        .unwrap_or(unsigned)
        .starts_with(|c: char| c.is_ascii_digit());
    if !starts_like_a_number {
        return Scalar::Text;
    }
    let (whole, fraction) = unsigned
        .split_once('.')
        .map_or((unsigned, None), |(whole, fraction)| {
            (whole, Some(fraction))
        });
    let digits = |part: &str| part.bytes().all(|b| b.is_ascii_digit());
    if digits(whole) && fraction.is_none_or(digits) {
        let number = match fraction {
            _ if whole.len() > 1 && whole.starts_with('0') => None,
            None => whole_number(text),
            Some(_) => text.parse().ok().and_then(Number::from_f64),
        };
        return number.map_or(Scalar::Unsure, Scalar::Number);
    }
    // Digits in groups (1_000), other bases (0x1F, 0b1, 0o17) and powers of
    // ten (1e3) are where the two versions of YAML part.
    let grouped = |part: &str| part.bytes().all(|b| b.is_ascii_digit() || b == b'_');
    let other_base = unsigned
        .strip_prefix("0x")
        .or_else(|| unsigned.strip_prefix("0o"))
        .or_else(|| unsigned.strip_prefix("0b"))
        .is_some_and(|rest| {
            !rest.is_empty() && rest.bytes().all(|b| b.is_ascii_hexdigit() || b == b'_')
        });
    let is_unsure = (grouped(whole) && fraction.is_none_or(grouped))
        || other_base
        || unsigned.parse::<f64>().is_ok();
    if is_unsure {
        Scalar::Unsure
    } else {
        Scalar::Text
    }
}

fn whole_number(text: &str) -> Option<Number> {
    let signed = text.parse::<i64>().ok().map(Number::from);
    signed.or_else(|| text.parse::<u64>().ok().map(Number::from))
}

/// What `text` says where only yes or no can stand, with quotes or without
/// (`cv.boolean` of Home Assistant takes the same words).
pub(super) fn yes_or_no(text: &str) -> Option<bool> {
    match text.trim().to_ascii_lowercase().as_str() {
        "1" | "true" | "yes" | "on" | "enable" => Some(true),
        "0" | "false" | "no" | "off" | "disable" => Some(false),
        _ => None,
    }
}

/// `text` as a number, where only a number can stand.
pub(super) fn number(text: &str) -> Option<f64> {
    let text = text.trim();
    text.parse().ok().filter(|n: &f64| n.is_finite())
}

/// Whether `text` without quotes is a number that starts with a zero: `010`
/// is eight in YAML 1.1 and ten in YAML 1.2.
pub(super) fn has_leading_zero(text: &str) -> bool {
    let digits = text.strip_prefix(['-', '+']).unwrap_or(text);
    digits.len() > 1 && digits.starts_with('0') && digits.bytes().all(|b| b.is_ascii_digit())
}

/// Whether `text` starts with a quotation mark that is none for YAML.
pub(super) fn has_printed_quotes(text: &str) -> bool {
    text.starts_with(['“', '”', '„', '‟', '‘', '’', '‚', '‛', '«', '»'])
}

/// Whether `text` has a character in it that cannot be seen or looks like an
/// ordinary space: web pages and messengers put them into what is copied
/// from them.
pub(super) fn has_invisible(text: &str) -> bool {
    text.chars().any(|c| {
        (c.is_whitespace() && !c.is_ascii())
            || matches!(
                c,
                '\u{ad}'
                    | '\u{200b}'
                    | '\u{200e}'
                    | '\u{200f}'
                    | '\u{202a}'..='\u{202e}'
                    | '\u{2060}'..='\u{2069}'
                    | '\u{feff}'
            )
    })
}

/// Whether `text` has a template in it, by the rule Home Assistant has
/// (`is_template_string`).
pub(super) fn is_template(text: &str) -> bool {
    text.contains("{{") || text.contains("{%") || text.contains("{#")
}

/// Whether `text` without quotes is a number of seconds for YAML 1.1 and
/// hours and minutes for a person: `5:00` is 300 for Home Assistant, which
/// it takes for five minutes, and `"5:00"` is five hours. With seconds
/// (`1:30:00`) both come to the same, and with a zero in front (`01:30`) it
/// is a text for both.
pub(super) fn is_hours_or_minutes(text: &str) -> bool {
    text.split_once(':').is_some_and(|(first, second)| {
        first.starts_with(|c: char| ('1'..='9').contains(&c))
            && first.bytes().all(|b| b.is_ascii_digit() || b == b'_')
            && (1..=2).contains(&second.len())
            && second.bytes().all(|b| b.is_ascii_digit())
    })
}

/// The seconds of a duration in one text: a number of them, or hours and
/// minutes with a colon between them, and perhaps seconds behind those
/// (described at <https://www.home-assistant.io/docs/automation/durations/>).
pub(super) fn seconds(text: &str) -> Option<f64> {
    let whole = |part: &str| {
        let is_number = part.bytes().all(|b| b.is_ascii_digit());
        part.parse::<u32>()
            .ok()
            .filter(|_| is_number)
            .map(f64::from)
    };
    let parts: Vec<&str> = text.trim().split(':').collect();
    let seconds = match parts.as_slice() {
        [seconds] => number(seconds)?,
        [hours, minutes] => whole(hours)?.mul_add(3600.0, whole(minutes)? * 60.0),
        [hours, minutes, seconds] if seconds.starts_with(|c: char| c.is_ascii_digit()) => {
            whole(hours)?.mul_add(3600.0, whole(minutes)?.mul_add(60.0, number(seconds)?))
        }
        _ => return None,
    };
    (seconds >= 0.0).then_some(seconds)
}

/// A wait of `seconds`, to the nearest millisecond, or `None` if that is
/// longer than a rule can wait.
pub(super) fn milliseconds(seconds: f64) -> Option<u64> {
    let duration = Duration::try_from_secs_f64(seconds + 0.000_5).ok()?;
    u64::try_from(duration.as_millis())
        .ok()
        .filter(|ms| *ms <= LONGEST_WAIT)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_with_one_meaning_are_numbers() {
        for text in ["0", "-0", "7", "-3", "+5", "255", "18446744073709551615"] {
            assert!(matches!(scalar(text), Scalar::Number(_)), "{text}");
        }
        for (text, expected) in [("0.5", 0.5), (".5", 0.5), ("5.", 5.0), ("-21.50", -21.5)] {
            assert_eq!(
                Number::from_f64(expected).map(Scalar::Number),
                Some(scalar(text)),
                "{text}"
            );
        }
    }

    #[test]
    fn numbers_with_several_meanings_are_unsure() {
        for text in [
            "0123",
            "-007",
            "00.5",
            "1_000",
            "0x1F",
            "0b11",
            "0o17",
            "1e3",
            "1.5e+3",
            ".inf",
            "-.inf",
            ".nan",
            "18446744073709551616",
            "1_0.5",
        ] {
            assert_eq!(scalar(text), Scalar::Unsure, "{text}");
        }
    }

    #[test]
    fn everything_else_is_a_text() {
        for text in [
            "home",
            "7:30",
            "2026-12-23",
            "192.0.2.1",
            "5GHz",
            "-",
            "+",
            ".",
            "..",
            "-a",
            "0x",
            "0xZZ",
            "1.2.3",
            "inf",
            "nan",
            "y",
            "n",
            "None",
            "1,5",
            "1 2",
        ] {
            assert_eq!(scalar(text), Scalar::Text, "{text}");
        }
    }

    #[test]
    fn durations_in_one_text() {
        for (text, expected) in [
            ("5", Some(5.0)),
            ("1.5", Some(1.5)),
            ("01:00", Some(3600.0)),
            ("00:90", Some(5400.0)),
            ("48:00", Some(172_800.0)),
            ("00:01:30", Some(90.0)),
            ("00:00:01.5", Some(1.5)),
            ("-1", None),
            ("-00:05", None),
            ("00:-5", None),
            ("00:00:-5", None),
            ("00:00:nan", None),
            ("1:2:3:4", None),
            ("1:", None),
            (":1", None),
            ("", None),
            ("inf", None),
            ("five", None),
        ] {
            assert_eq!(seconds(text), expected, "{text}");
        }
    }

    #[test]
    fn a_wait_has_a_longest_time() {
        assert_eq!(milliseconds(0.0), Some(0));
        assert_eq!(milliseconds(0.000_4), Some(0));
        assert_eq!(milliseconds(0.001), Some(1));
        assert_eq!(milliseconds(90_061.001), Some(90_061_001));
        assert_eq!(milliseconds(68_719_476.734), Some(LONGEST_WAIT));
        assert_eq!(milliseconds(68_719_477.0), None);
        assert_eq!(milliseconds(1e300), None);
    }

    #[test]
    fn hours_and_minutes_that_yaml_reads_as_seconds() {
        for text in ["5:00", "12:30", "1:5", "9:59"] {
            assert!(is_hours_or_minutes(text), "{text}");
        }
        for text in [
            "05:00", "0:35", "1:30:00", "5", "a:b", "5:000", "5:", "-5:00",
        ] {
            assert!(!is_hours_or_minutes(text), "{text}");
        }
    }
}
