// SPDX-License-Identifier: Apache-2.0
//! Days, times and lengths as a calendar writes them (RFC 5545, sections 3.3.4
//! to 3.3.6 and 3.3.14).

use super::zone::Zone;
use cave_home_automation::clock::Clock;
use jiff::SignedDuration;
use jiff::civil::{Date, DateTime, Time};
use std::sync::Arc;
use time::OffsetDateTime;

/// A second, counted from the beginning of 1970 in Greenwich.
pub type Second = i64;

/// Whose clock shows a time.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Whose {
    /// That of the home, wherever it is.
    Home,
    Greenwich,
    Zone(Arc<Zone>),
}

/// When something is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum When {
    Day(Date),
    Time(DateTime, Whose),
}

impl When {
    /// What the clock on the wall shows then. A day begins at midnight.
    pub const fn wall(&self) -> DateTime {
        match self {
            Self::Day(day) => day.to_datetime(Time::midnight()),
            Self::Time(wall, _) => *wall,
        }
    }

    pub const fn is_day(&self) -> bool {
        matches!(self, Self::Day(_))
    }

    /// The same clock, which shows `wall`.
    pub fn at(&self, wall: DateTime) -> Self {
        match self {
            Self::Day(_) => Self::Day(wall.date()),
            Self::Time(_, whose) => Self::Time(wall, whose.clone()),
        }
    }

    /// What its clock shows at `second`, in a home with this one. It can be
    /// wrong by some hours next to a night in which clocks are turned.
    pub fn wall_at(&self, second: Second, clock: &Clock) -> DateTime {
        match self {
            Self::Time(_, Whose::Greenwich) => wall_in_greenwich(second),
            Self::Time(_, Whose::Zone(zone)) => zone.wall(second),
            Self::Time(_, Whose::Home) | Self::Day(_) => {
                let offset = shown(clock, second).offset().whole_seconds();
                wall_in_greenwich(second.saturating_add(offset.into()))
            }
        }
    }

    /// Which second that is for a home with this clock.
    pub fn second(&self, clock: &Clock) -> Second {
        match self {
            Self::Time(wall, Whose::Greenwich) => greenwich(*wall),
            Self::Time(wall, Whose::Zone(zone)) => zone.second(*wall),
            Self::Time(wall, Whose::Home) => at_home(clock, *wall),
            Self::Day(_) => at_home(clock, self.wall()),
        }
    }
}

/// `wall` as if it were the time in Greenwich.
pub fn greenwich(wall: DateTime) -> Second {
    let day = Date::constant(1970, 1, 1).duration_until(wall.date());
    let time = Time::midnight().duration_until(wall.time());
    day.as_secs() + time.as_secs()
}

/// What a clock in Greenwich shows at `second`. A moment that no calendar can
/// name is the last one that it can, or the first.
pub fn wall_in_greenwich(second: Second) -> DateTime {
    let start = Date::constant(1970, 1, 1).to_datetime(Time::midnight());
    let moment = start.checked_add(SignedDuration::from_secs(second));
    moment.unwrap_or(if second > 0 {
        DateTime::MAX
    } else {
        DateTime::MIN
    })
}

/// `second` as the clock of the home shows it. The year is one of those a
/// calendar can name.
pub fn shown(clock: &Clock, second: Second) -> OffsetDateTime {
    let moment = OffsetDateTime::from_unix_timestamp(second);
    clock.show(moment.unwrap_or(OffsetDateTime::UNIX_EPOCH))
}

/// Which second it is when the clock of the home shows `wall`: the first of
/// two, and for a time that the clock leaves out, as if it had not been turned
/// yet.
fn at_home(clock: &Clock, wall: DateTime) -> Second {
    const DAY: Second = 86_400;
    let shown_as = greenwich(wall);
    let offset = |second| Second::from(shown(clock, second).offset().whole_seconds());
    let before = offset(shown_as - DAY);
    let first = shown_as - before;
    if offset(first) == before {
        return first;
    }
    let second = shown_as - offset(shown_as + DAY);
    if second + offset(second) == shown_as {
        second
    } else {
        first
    }
}

/// The digits of `text` as a number, if there is nothing else in it.
fn number<T: std::str::FromStr>(text: Option<&str>) -> Option<T> {
    let text = text.filter(|text| text.bytes().all(|byte| byte.is_ascii_digit()))?;
    text.parse().ok()
}

/// `20270105`, `20270105T090000` or `20270105T090000Z`. The time is that of
/// `whose` unless it says that it is that of Greenwich.
pub fn when(text: &str, whose: &Whose) -> Option<When> {
    let text = text.trim();
    let (day, time) = text
        .split_once(['T', 't'])
        .map_or((text, None), |(day, time)| (day, Some(time)));
    if day.len() != 8 {
        return None;
    }
    let (year, month) = (number(day.get(..4))?, number(day.get(4..6))?);
    let day = Date::new(year, month, number(day.get(6..))?).ok()?;
    let Some(time) = time else {
        return Some(When::Day(day));
    };
    let (time, whose) = time
        .strip_suffix(['Z', 'z'])
        .map_or_else(|| (time, whose.clone()), |time| (time, Whose::Greenwich));
    if time.len() != 6 {
        return None;
    }
    let (hour, minute) = (number(time.get(..2))?, number(time.get(2..4))?);
    // Now and then a minute has a second more, which no clock here shows.
    let second = number::<i8>(time.get(4..)).filter(|second| *second <= 60)?;
    let time = Time::new(hour, minute, second.min(59), 0).ok()?;
    Some(When::Time(day.to_datetime(time), whose))
}

/// `P1D`, `PT1H30M`, `P2W`: days, and seconds that have passed. Some leave out
/// the `T`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Length {
    pub days: i64,
    pub seconds: i64,
}

/// More than anybody plans for, and few enough to count with.
const MOST_SECONDS: i64 = 200 * 366 * 86_400;

pub fn length(text: &str) -> Option<Length> {
    let text = text.trim().to_ascii_uppercase();
    let (sign, text) = text
        .strip_prefix('-')
        .map_or((1, text.as_str()), |text| (-1, text));
    let mut rest = text.strip_prefix('+').unwrap_or(text).strip_prefix('P')?;
    let mut length = Length {
        days: 0,
        seconds: 0,
    };
    let mut is_time = false;
    let mut says_nothing = true;
    while !rest.is_empty() {
        if let Some(time) = rest.strip_prefix('T').filter(|_| !is_time) {
            (rest, is_time) = (time, true);
            continue;
        }
        let place = rest.find(|letter: char| !letter.is_ascii_digit())?;
        let count: i64 = rest.get(..place)?.parse().ok()?;
        let (unit, behind) = rest.get(place..)?.split_at_checked(1)?;
        // Days are in front of hours.
        if is_time && matches!(unit, "W" | "D") {
            return None;
        }
        is_time = !matches!(unit, "W" | "D");
        let (part, unit) = match unit {
            "W" => (&mut length.days, 7),
            "D" => (&mut length.days, 1),
            "H" => (&mut length.seconds, 3600),
            "M" => (&mut length.seconds, 60),
            "S" => (&mut length.seconds, 1),
            _ => return None,
        };
        *part = part.checked_add(count.checked_mul(unit)?.checked_mul(sign)?)?;
        (rest, says_nothing) = (behind, false);
    }
    let whole = length.days.checked_mul(86_400)?;
    let whole = whole.checked_add(length.seconds)?;
    (!says_nothing && whole.abs() <= MOST_SECONDS).then_some(length)
}

/// `+0130`, `-053000`: how far a clock is in front of that of Greenwich, in
/// seconds.
pub fn offset(text: &str) -> Option<i64> {
    let text = text.trim();
    let (sign, digits) = match text.split_at_checked(1)? {
        ("+", digits) => (1, digits),
        ("-", digits) => (-1, digits),
        _ => return None,
    };
    let part = |from: usize| number::<i64>(digits.get(from..from + 2));
    let seconds = match digits.len() {
        4 => 0,
        6 => part(4)?,
        _ => return None,
    };
    let offset = part(0)? * 3600 + part(2)? * 60 + seconds;
    (offset < 86_400).then_some(sign * offset)
}
