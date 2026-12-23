// SPDX-License-Identifier: Apache-2.0
//! Times of day and days of the week, as a rule names them.

use serde::{Deserialize, Serialize};
use time::Time;

/// A day of the week, `mon` to `sun` (`WEEKDAYS` in `const.py`, release
/// 2026.5.2).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Weekday {
    Mon,
    Tue,
    Wed,
    Thu,
    Fri,
    Sat,
    Sun,
}

impl From<time::Weekday> for Weekday {
    fn from(day: time::Weekday) -> Self {
        match day {
            time::Weekday::Monday => Self::Mon,
            time::Weekday::Tuesday => Self::Tue,
            time::Weekday::Wednesday => Self::Wed,
            time::Weekday::Thursday => Self::Thu,
            time::Weekday::Friday => Self::Fri,
            time::Weekday::Saturday => Self::Sat,
            time::Weekday::Sunday => Self::Sun,
        }
    }
}

/// `7:05`, `07:05` or `07:05:30` as a time of day.
pub fn time_of_day(text: &str) -> Option<Time> {
    let number = |digits: &str| -> Option<u8> {
        let is_number =
            (1..=2).contains(&digits.len()) && digits.bytes().all(|b| b.is_ascii_digit());
        digits.parse().ok().filter(|_| is_number)
    };
    let mut parts = text.trim().split(':');
    let (hour, minute) = (number(parts.next()?)?, number(parts.next()?)?);
    let second = parts.next().map_or(Some(0), number)?;
    match parts.next() {
        None => Time::from_hms(hour, minute, second).ok(),
        Some(_) => None,
    }
}
