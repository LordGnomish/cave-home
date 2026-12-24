// SPDX-License-Identifier: Apache-2.0
//! A moment, and what the clocks of the home show at it.

use cave_home_hub::Clock;
use jiff::Timestamp;
use jiff::civil::DateTime;
use jiff::tz::TimeZone;
use std::time::Duration;
use time::{Date, Month, OffsetDateTime, PrimitiveDateTime, Time, UtcOffset};

/// The time zone of the home, for any date.
#[derive(Debug, Clone)]
pub struct Zone(TimeZone);

/// The moment something happens in the home.
#[derive(Debug, Clone)]
pub struct Now {
    pub moment: OffsetDateTime,
    /// How long the clock has been running, which nobody can set.
    pub running: Duration,
    pub zone: Zone,
}

impl Zone {
    /// The zone `name`, or that of this computer if there is no such name.
    pub fn named(name: Option<&str>) -> Self {
        let named = name.and_then(|name| TimeZone::get(name).ok());
        Self(named.unwrap_or_else(TimeZone::system))
    }

    /// `moment` as the clocks of the home show it.
    pub fn show(&self, moment: OffsetDateTime) -> OffsetDateTime {
        let offset = Timestamp::from_second(moment.unix_timestamp())
            .map_or(0, |moment| self.0.to_offset(moment).seconds());
        moment.to_offset(UtcOffset::from_whole_seconds(offset).unwrap_or(UtcOffset::UTC))
    }

    /// Whether the clocks have shown the time of `now` once already, an hour ago:
    /// they were turned back since then.
    pub fn is_again(&self, now: OffsetDateTime) -> bool {
        let shown = self.show(now);
        self.moment(PrimitiveDateTime::new(shown.date(), shown.time())) < now
    }

    /// The last moment at which the clocks show `shown`.
    pub fn last_moment(&self, shown: PrimitiveDateTime) -> OffsetDateTime {
        let last = civil(shown).and_then(|civil| {
            let moment = self.0.to_ambiguous_timestamp(civil).later().ok()?;
            OffsetDateTime::from_unix_timestamp(moment.as_second()).ok()
        });
        let is_right = |moment: &OffsetDateTime| {
            let last = self.show(*moment);
            PrimitiveDateTime::new(last.date(), last.time()) == whole(shown)
        };
        let last = last.filter(is_right);
        last.map_or_else(|| self.moment(shown), |last| self.show(last))
    }

    /// The moment at which the clocks show `shown`. If they do so twice it is
    /// the first time, and if they never do, the time that was meant before
    /// they were turned.
    pub fn moment(&self, shown: PrimitiveDateTime) -> OffsetDateTime {
        let civil = civil(shown);
        let offset = civil.map_or(0, |civil| {
            let moment = self.0.to_ambiguous_timestamp(civil).compatible();
            moment.map_or(0, |moment| self.0.to_offset(moment).seconds())
        });
        // Of a time that is left out, the offset is that of before.
        let before = civil.and_then(|civil| {
            let ambiguous = self.0.to_ambiguous_timestamp(civil);
            match ambiguous.offset() {
                jiff::tz::AmbiguousOffset::Gap { before, .. } => Some(before.seconds()),
                _ => None,
            }
        });
        let offset = UtcOffset::from_whole_seconds(before.unwrap_or(offset));
        self.show(shown.assume_offset(offset.unwrap_or(UtcOffset::UTC)))
    }
}

/// `shown` without the parts of its second.
fn whole(shown: PrimitiveDateTime) -> PrimitiveDateTime {
    shown.replace_nanosecond(0).unwrap_or(shown)
}

fn civil(shown: PrimitiveDateTime) -> Option<DateTime> {
    let (date, time) = (shown.date(), shown.time());
    DateTime::new(
        i16::try_from(date.year()).ok()?,
        i8::try_from(u8::from(date.month())).ok()?,
        i8::try_from(date.day()).ok()?,
        i8::try_from(time.hour()).ok()?,
        i8::try_from(time.minute()).ok()?,
        i8::try_from(time.second()).ok()?,
        i32::try_from(time.nanosecond()).ok()?,
    )
    .ok()
}

impl Now {
    /// What the clock of the home shows.
    pub fn of(clock: &Clock, zone: &Zone) -> Self {
        Self {
            moment: clock.now().to_offset(UtcOffset::UTC),
            running: clock.running(),
            zone: zone.clone(),
        }
    }

    /// As the clocks of the home show it.
    pub fn shown(&self) -> OffsetDateTime {
        self.zone.show(self.moment)
    }

    /// The moment, without the parts of the second that runs.
    pub const fn second(&self) -> OffsetDateTime {
        whole_second(self.moment)
    }

    pub fn today(&self) -> Date {
        self.shown().date()
    }
}

pub const fn whole_second(moment: OffsetDateTime) -> OffsetDateTime {
    moment.replace_time(
        match Time::from_hms(moment.hour(), moment.minute(), moment.second()) {
            Ok(time) => time,
            Err(_) => moment.time(),
        },
    )
}

/// `moment` as Python writes it (`datetime.isoformat`).
pub fn iso(moment: OffsetDateTime) -> String {
    let (hours, minutes, _) = moment.offset().as_hms();
    let sign = if moment.offset().is_negative() {
        '-'
    } else {
        '+'
    };
    let (hours, minutes) = (hours.unsigned_abs(), minutes.unsigned_abs());
    format!(
        "{}T{}{sign}{hours:02}:{minutes:02}",
        day(moment.date()),
        clock(moment.time())
    )
}

/// `2026-12-24`
pub fn day(date: Date) -> String {
    let (year, month, day) = date.to_calendar_date();
    let month = u8::from(month);
    format!("{year:04}-{month:02}-{day:02}")
}

/// `07:30:00`, with the parts of a second if there are any.
pub fn clock(time: Time) -> String {
    let (hour, minute, second, micro) = time.as_hms_micro();
    if micro == 0 {
        format!("{hour:02}:{minute:02}:{second:02}")
    } else {
        format!("{hour:02}:{minute:02}:{second:02}.{micro:06}")
    }
}

/// The first of January 1970, for a clock that shows nothing better.
pub const EPOCH: Date = match Date::from_calendar_date(1970, Month::January, 1) {
    Ok(date) => date,
    Err(_) => Date::MIN,
};

#[cfg(test)]
mod tests {
    use super::*;
    use time::macros::datetime;

    #[test]
    fn a_moment_is_shown_as_the_clocks_show_it() {
        let zone = Zone::named(Some("Europe/Berlin"));
        for (shown, moment) in [
            (datetime!(2025-01-15 12:00), datetime!(2025-01-15 11:00 UTC)),
            (datetime!(2025-07-15 12:00), datetime!(2025-07-15 10:00 UTC)),
            // Left out in spring, and there twice in autumn.
            (datetime!(2025-03-30 2:30), datetime!(2025-03-30 1:30 UTC)),
            (datetime!(2025-10-26 2:30), datetime!(2025-10-26 0:30 UTC)),
        ] {
            assert_eq!(zone.moment(shown), moment, "{shown}");
        }
        for (moment, is_again) in [
            (datetime!(2025-10-26 0:30 UTC), false),
            (datetime!(2025-10-26 1:30 UTC), true),
            (datetime!(2025-10-26 2:30 UTC), false),
            (datetime!(2025-03-30 1:30 UTC), false),
        ] {
            assert_eq!(zone.is_again(moment), is_again, "{moment}");
        }
        let (night, evening) = (datetime!(2025-10-26 2:30), datetime!(2025-10-26 20:30));
        assert_eq!(zone.last_moment(night), datetime!(2025-10-26 1:30 UTC));
        assert_eq!(zone.last_moment(evening), datetime!(2025-10-26 19:30 UTC));
        let shown = zone.show(datetime!(2025-07-15 10:00:00.5 UTC));
        assert_eq!(iso(shown), "2025-07-15T12:00:00.500000+02:00");
        assert_eq!(iso(whole_second(shown)), "2025-07-15T12:00:00+02:00");
    }
}
