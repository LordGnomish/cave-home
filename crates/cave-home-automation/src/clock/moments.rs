// SPDX-License-Identifier: Apache-2.0
//! When something is due: at times a clock shows, or with the sun.

use std::fmt;

use time::{Duration, OffsetDateTime};

use super::Face;
use super::times::Times;
use crate::sun::{self, SunEvent};

/// The two events of the sun a rule can name.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Horizon {
    Sunrise,
    Sunset,
}

impl Horizon {
    pub const fn name(self) -> &'static str {
        match self {
            Self::Sunrise => "sunrise",
            Self::Sunset => "sunset",
        }
    }

    pub const fn event(self) -> SunEvent {
        match self {
            Self::Sunrise => SunEvent::Sunrise,
            Self::Sunset => SunEvent::Sunset,
        }
    }
}

/// What tells a time by the sun from a time of day.
const PREFIX: &str = "sun:";

/// A sunrise or a sunset, or some time before or after it.
///
/// Where a rule names a time of day it can name this, as a text:
/// `sun:sunset`, `sun:sunset+00:30:00`, `sun:sunrise-01:15:00.500`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SunTime {
    pub horizon: Horizon,
    /// How much later. Before it, if this is negative.
    pub offset: Duration,
}

impl SunTime {
    /// `None` for any other text.
    pub fn from_text(text: &str) -> Option<Self> {
        let text = text.strip_prefix(PREFIX)?;
        let (horizon, offset) = [Horizon::Sunrise, Horizon::Sunset]
            .into_iter()
            .find_map(|horizon| Some((horizon, text.strip_prefix(horizon.name())?)))?;
        if offset.is_empty() {
            let offset = Duration::ZERO;
            return Some(Self { horizon, offset });
        }
        let (is_later, length) = match (offset.strip_prefix('+'), offset.strip_prefix('-')) {
            (Some(length), _) => (true, length),
            (_, Some(length)) => (false, length),
            _ => return None,
        };
        let (length, thousandths) = length.split_once('.').unwrap_or((length, "000"));
        if thousandths.len() != 3 {
            return None;
        }
        let mut numbers = length.split(':').chain([thousandths]).map(|digits| {
            let is_number = digits.len() >= 2 && digits.bytes().all(|b| b.is_ascii_digit());
            digits.parse::<u32>().ok().filter(|_| is_number)
        });
        let mut next = || numbers.next().flatten().map(i64::from);
        let (hours, minutes, seconds, thousandths) = (next()?, next()?, next()?, next()?);
        if numbers.next().is_some() {
            return None;
        }
        let length = Duration::hours(hours)
            + Duration::minutes(minutes)
            + Duration::seconds(seconds)
            + Duration::milliseconds(thousandths);
        let offset = if is_later { length } else { -length };
        Some(Self { horizon, offset })
    }

    /// The first second from the one of `moment` on in which it is due.
    fn next(self, moment: OffsetDateTime, face: &Face) -> Option<OffsetDateTime> {
        let place = (*face.place.read())?;
        // Due is the first full second that is not in front of the event. So
        // the event is looked for behind the second in front of this one.
        let before = moment.replace_nanosecond(0).ok()? - Duration::SECOND;
        let event = self.horizon.event();
        let found = sun::next(event, before.checked_sub(self.offset)?, &place)?;
        let due = found.checked_add(self.offset)?;
        let full = due.replace_nanosecond(0).ok()?;
        Some(if full < due {
            full + Duration::SECOND
        } else {
            full
        })
    }
}

/// As [`from_text`](SunTime::from_text) reads it. What is less than a
/// thousandth of a second is left out.
impl fmt::Display for SunTime {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{PREFIX}{}", self.horizon.name())?;
        let thousandths = self.offset.whole_milliseconds();
        if thousandths == 0 {
            return Ok(());
        }
        let sign = if thousandths < 0 { '-' } else { '+' };
        let (seconds, thousandths) = (
            thousandths.unsigned_abs() / 1000,
            thousandths.unsigned_abs() % 1000,
        );
        let (minutes, hours) = (seconds / 60 % 60, seconds / 3600);
        write!(f, "{sign}{hours:02}:{minutes:02}:{:02}", seconds % 60)?;
        if thousandths > 0 {
            write!(f, ".{thousandths:03}")?;
        }
        Ok(())
    }
}

/// When an alarm rings.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Moments {
    /// Whenever the clock shows one of these times.
    Shown(Times),
    BySun(SunTime),
    /// Once, whatever the clock shows then.
    Once(OffsetDateTime),
}

impl From<Times> for Moments {
    fn from(times: Times) -> Self {
        Self::Shown(times)
    }
}

impl Moments {
    /// The first of them from the second of `moment` on. With the sun there is
    /// none for a clock that does not know its place.
    pub(super) fn next(&self, moment: OffsetDateTime, face: &Face) -> Option<OffsetDateTime> {
        match self {
            Self::Shown(times) => times.next(moment, face.zone()),
            Self::BySun(time) => time.next(moment, face),
            Self::Once(at) => (at.unix_timestamp() >= moment.unix_timestamp()).then_some(*at),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_time_by_the_sun_as_a_text() {
        for (text, horizon, milliseconds) in [
            ("sun:sunrise", Horizon::Sunrise, 0),
            ("sun:sunset", Horizon::Sunset, 0),
            ("sun:sunset+00:30:00", Horizon::Sunset, 1_800_000),
            ("sun:sunset-01:15:20", Horizon::Sunset, -4_520_000),
            ("sun:sunrise+120:00:00.050", Horizon::Sunrise, 432_000_050),
        ] {
            let time = SunTime {
                horizon,
                offset: Duration::milliseconds(milliseconds),
            };
            assert_eq!(SunTime::from_text(text), Some(time), "{text}");
            assert_eq!(time.to_string(), text);
        }
        for text in [
            "",
            "sun:noon",
            "17:30",
            "sunset",
            "sun:Sunset",
            "sun:sunset ",
            "sun:sunset00:30:00",
            "sun:sunset+",
            "sun:sunset+30",
            "sun:sunset+00:30",
            "sun:sunset+-0:30:00",
            "sun:sunset+00:30:00.5",
            "sun:sunset+00:30:00:00",
            "sun:sunset+99999999999:00:00",
        ] {
            assert_eq!(SunTime::from_text(text), None, "{text}");
        }
    }
}
