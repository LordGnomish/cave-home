// SPDX-License-Identifier: Apache-2.0
//! When something happened, in words.

use crate::label::Lang;
use crate::words;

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
        let time = format!("{}:{:02}", self.hour, self.minute);
        let day = match self.days_ago {
            0 => return time,
            1 => words::YESTERDAY.text(lang).to_owned(),
            days => {
                let month = usize::from(self.month).checked_sub(1);
                let month = month.and_then(|month| words::MONTHS.get(month));
                let month = month.map_or("", |month| month.text(lang));
                let point = if lang == Lang::De { "." } else { "" };
                let date = format!("{}{point} {month}", self.day);
                if days < ANOTHER_YEAR {
                    date
                } else {
                    format!("{date} {}", self.year)
                }
            }
        };
        format!("{day}, {time}")
    }
}
