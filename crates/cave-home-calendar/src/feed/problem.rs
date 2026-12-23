// SPDX-License-Identifier: Apache-2.0
//! What is wrong with a calendar, and in which line. The sentences are for the
//! person at the hub. None of them says what an event is about.

use std::fmt;
use thiserror::Error;

/// Something in a calendar that cannot be used.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Problem {
    /// Counted from 1.
    pub line: usize,
    pub what: What,
}

/// See [`Problem`].
#[derive(Debug, Clone, PartialEq, Eq, Error)]
#[non_exhaustive]
pub enum What {
    #[error("this is no calendar — one begins with `BEGIN:VCALENDAR`")]
    NoCalendar,
    #[error("the calendar is longer than {} megabytes", super::MAX_BYTES / 1024 / 1024)]
    TooLong,
    #[error("the calendar stops here in the middle — its last line has to be `END:VCALENDAR`")]
    Stops,
    #[error("this line is no line of a calendar, and is left out")]
    NoLine,
    #[error("something ends here that has not begun")]
    WrongEnd,
    #[error("some letters cannot be read — save the calendar as UTF-8")]
    Letters,
    #[error("the event that begins here does not say when, and is left out")]
    NoStart,
    #[error("`{0}` is no day and no time, and the event is left out")]
    NoTime(String),
    #[error("`{0}` is no day and no time, and is left out")]
    NoDate(String),
    #[error("`{0}` does not say how long the event takes, and the event is left out")]
    NoLength(String),
    #[error(
        "the event begins on a day and ends at a time, or the other way round, and is left out"
    )]
    DayAndTime,
    #[error("`{0}` does not say how the event repeats, and the event is left out")]
    NoRule(String),
    #[error("nobody knows the time zone `{0}`, and its times are taken for those of your home")]
    NoZone(String),
}

impl Problem {
    pub(super) const fn new(line: usize, what: What) -> Self {
        Self { line, what }
    }
}

impl fmt::Display for Problem {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "line {}: {}", self.line, self.what)
    }
}

impl std::error::Error for Problem {}

/// The beginning of `text`, short enough for a line in the log and without
/// anything that would make another line of it.
pub(super) fn cut(text: &str) -> String {
    const MOST: usize = 40;
    let mut letters = text.trim().chars().map(|letter| {
        if letter.is_control() {
            '\u{fffd}'
        } else {
            letter
        }
    });
    let mut short: String = letters.by_ref().take(MOST).collect();
    if letters.next().is_some() {
        short.push('…');
    }
    short
}
