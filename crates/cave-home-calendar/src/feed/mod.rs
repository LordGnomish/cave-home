// SPDX-License-Identifier: Apache-2.0
//! A calendar as others keep it: the text of an iCalendar file (RFC 5545), and
//! the events of a home that come of it.
//!
//! ```
//! use cave_home_automation::clock::Clock;
//! use cave_home_calendar::feed::Calendar;
//! use time::macros::datetime;
//!
//! let text = "BEGIN:VCALENDAR\r\n\
//!     BEGIN:VEVENT\r\n\
//!     SUMMARY:Paper\r\n\
//!     DTSTART;VALUE=DATE:20270107\r\n\
//!     RRULE:FREQ=MONTHLY;BYDAY=1TH\r\n\
//!     END:VEVENT\r\n\
//!     END:VCALENDAR\r\n";
//! let read = Calendar::read(text.as_bytes())?;
//! let clock = Clock::system().in_zone("Europe/Istanbul")?;
//! let next = read.calendar.next(&clock, datetime!(2027-01-08 0:00 UTC));
//! assert_eq!(next.map(|event| event.start_text()).as_deref(), Some("2027-02-04"));
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! ```

mod lines;
mod problem;
mod read;
mod repeat;
mod series;
mod when;
mod zone;

pub use problem::{Problem, What};
pub(crate) use read::LONGEST_TEXT;
pub use read::Read;
pub use series::Event;

use cave_home_automation::clock::Clock;
use repeat::Effort;
use series::{Asked, Series};
use std::fmt;
use std::time::Duration;
use time::OffsetDateTime;

/// The longest calendar that is read. One of a family with twenty years in it
/// has a tenth of that.
pub const MAX_BYTES: usize = 10 * 1024 * 1024;

/// How far into the future the next event is looked for.
const AHEAD: [i64; 4] = [8, 70, 400, 5 * 366];

/// A calendar that has been read. It is the same whatever the clocks show, and
/// in every zone.
#[derive(Clone)]
pub struct Calendar {
    name: Option<String>,
    refresh: Option<Duration>,
    series: Vec<Series>,
}

/// Says nothing about what a family does.
impl fmt::Debug for Calendar {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Calendar")
            .field("events", &self.series.len())
            .finish_non_exhaustive()
    }
}

impl Calendar {
    /// Reads the text of a calendar. What is wrong in it is told with its line,
    /// and everything else counts.
    ///
    /// # Errors
    /// It is no calendar, it is too long, or its end is missing.
    pub fn read(bytes: &[u8]) -> Result<Read, Problem> {
        read::read(bytes)
    }

    /// What the calendar calls itself.
    #[must_use]
    pub fn name(&self) -> Option<&str> {
        self.name.as_deref()
    }

    /// How often whoever keeps the calendar wants it to be read.
    #[must_use]
    pub const fn refresh(&self) -> Option<Duration> {
        self.refresh
    }

    /// The events that are at some time between `from` and `to`, in the order
    /// in which they begin, and not more than `most`.
    #[must_use]
    pub fn events(
        &self,
        clock: &Clock,
        from: OffsetDateTime,
        to: OffsetDateTime,
        most: usize,
    ) -> Vec<Event> {
        self.found(clock, from, to, most).0
    }

    /// The same, and whether everything has been looked at.
    fn found(
        &self,
        clock: &Clock,
        from: OffsetDateTime,
        to: OffsetDateTime,
        most: usize,
    ) -> (Vec<Event>, bool) {
        let effort = Effort::new();
        let asked = Asked {
            from: from.unix_timestamp(),
            // A part of a second at the end counts.
            to: to.unix_timestamp() + i64::from(to.nanosecond() > 0),
            most,
            effort: &effort,
        };
        let events = self.series.iter();
        let mut events: Vec<Event> = events
            .flat_map(|series| series.events(clock, asked))
            .collect();
        events.sort_by_key(|event| (event.start, event.end));
        events.truncate(most);
        (events, !effort.is_short())
    }

    /// The first event that is not over at `now`: one that goes on, or the next
    /// one in the coming five years.
    #[must_use]
    pub fn next(&self, clock: &Clock, now: OffsetDateTime) -> Option<Event> {
        AHEAD.iter().find_map(|days| {
            let to = now.checked_add(time::Duration::days(*days))?;
            self.events(clock, now, to, 1).into_iter().next()
        })
    }

    /// Whether the events around `now` are all of them. In a calendar that
    /// repeats some of them every second, say, others may be missing, so that
    /// the home has time for something else.
    #[must_use]
    pub fn is_complete(&self, clock: &Clock, now: OffsetDateTime) -> bool {
        let to = now.saturating_add(time::Duration::days(AHEAD[0]));
        self.found(clock, now, to, 1).1
    }
}

/// What the clock of the home shows at `moment`.
pub(crate) fn home_wall(clock: &Clock, moment: OffsetDateTime) -> jiff::civil::DateTime {
    let second = moment.unix_timestamp();
    let offset = when::shown(clock, second).offset().whole_seconds();
    when::wall_in_greenwich(second.saturating_add(offset.into()))
}

/// Which second it is when the clock of the home shows `wall`.
pub(crate) fn home_second(clock: &Clock, wall: jiff::civil::DateTime) -> i64 {
    when::When::Time(wall, when::Whose::Home).second(clock)
}
