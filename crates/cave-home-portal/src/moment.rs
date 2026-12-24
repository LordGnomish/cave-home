// SPDX-License-Identifier: Apache-2.0
//! When something happened, in words.

use crate::label::Lang;
use crate::words::{self, Words};

/// From so many days on the year is said as well. Before that nobody takes a
/// day of the last year for one of this year.
const ANOTHER_YEAR: u32 = 300;

/// A moment on the clock of the home. The server reads it there; this crate
/// knows no clock.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Moment {
    /// How long ago that was in days of the calendar: 0 is today, and 1 is
    /// yesterday, even if it is an hour ago.
    pub days_ago: u32,
    pub year: i32,
    /// 1 is January.
    pub month: u8,
    pub day: u8,
    pub hour: u8,
    pub minute: u8,
}

impl Moment {
    /// `14:20`, `yesterday, 14:20`, `20 December, 14:20`.
    pub(crate) fn text(self, lang: Lang) -> String {
        let day = match self.days_ago {
            0 => return self.time(),
            1 => words::YESTERDAY.text(lang).to_owned(),
            days if days < ANOTHER_YEAR => self.date(lang),
            _ => format!("{} {}", self.date(lang), self.year),
        };
        format!("{day}, {}", self.time())
    }

    /// `14:20`.
    pub(crate) fn time(self) -> String {
        format!("{}:{:02}", self.hour, self.minute)
    }

    /// `20 December`.
    pub(crate) fn date(self, lang: Lang) -> String {
        let month = usize::from(self.month).checked_sub(1);
        let month = month.and_then(|month| words::MONTHS.get(month));
        let month = month.map_or("", |month| month.text(lang));
        let point = if lang == Lang::De { "." } else { "" };
        format!("{}{point} {month}", self.day)
    }

    /// Which day of the week it is (Sakamoto's method, for the Gregorian
    /// calendar).
    pub(crate) fn weekday(self) -> Words {
        const SHIFT: [i32; 12] = [0, 3, 2, 5, 0, 3, 5, 1, 4, 6, 2, 4];
        let year = self.year - i32::from(self.month < 3);
        let month = usize::from(self.month).checked_sub(1);
        let shift = month.and_then(|month| SHIFT.get(month)).unwrap_or(&0);
        let leap = year.div_euclid(4) - year.div_euclid(100) + year.div_euclid(400);
        let day = (year + leap + shift + i32::from(self.day)).rem_euclid(7);
        words::WEEKDAYS[usize::try_from(day).unwrap_or(0)]
    }
}
