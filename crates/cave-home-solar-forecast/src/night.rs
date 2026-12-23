// SPDX-License-Identifier: Apache-2.0
//! Whether it is night at the house, which is when an inverter sleeps.
//!
//! Many inverters have no power at night and are gone from the network. That
//! is no error, and one that is gone at noon is one. The difference is where
//! the sun is, or, if nobody has said where the house is, what the inverter
//! has said last.

use crate::forecast::Site;
use crate::sun_position::{SunPosition, sun_position_at, true_solar_time_h};

/// So low above the horizon, in degrees, the sun may be too weak for an
/// inverter: it goes to sleep before sunset and gets up after sunrise.
pub const LOW_SUN_DEG: f64 = 10.0;

/// An inverter that has said good night is not missed for so many seconds: a
/// day. Where the house is, is not known then.
pub const LONGEST_SLEEP_S: i64 = 24 * 3600;

const DAY_S: i64 = 24 * 3600;

/// Where the sun is at `site`, `unix` seconds after the beginning of 1970.
#[must_use]
pub fn sun_at(site: Site, unix: i64) -> SunPosition {
    let day_of_year = day_of_year(unix.div_euclid(DAY_S));
    // Less than a day, which any float has room for.
    let seconds = u32::try_from(unix.rem_euclid(DAY_S)).unwrap_or(0);
    let hour = f64::from(seconds) / 3600.0;
    let solar = true_solar_time_h(hour, site.longitude_deg(), day_of_year);
    sun_position_at(site.latitude_deg(), day_of_year, solar)
}

/// The day of the year, from 1, that is `days` days after 1970-01-01.
///
/// Every 400 years have 146097 days, and within them a leap year comes every
/// four years but for three times at the turn of a century.
#[must_use]
pub fn day_of_year(days: i64) -> u16 {
    // From 1 March of a year that can be divided by 400, so that the leap day
    // is the last of its year.
    let of_era = (days + 719_468).rem_euclid(146_097);
    let year = (of_era - of_era / 1460 + of_era / 36_524 - of_era / 146_096) / 365;
    let of_march_year = of_era - (365 * year + year / 4 - year / 100);
    // January and February belong to the next year.
    let day = if of_march_year >= 306 {
        of_march_year - 306
    } else {
        let next = year % 4 == 0 && (year % 100 != 0 || year == 0);
        of_march_year + 59 + i64::from(next)
    };
    u16::try_from(day + 1).unwrap_or(1)
}

/// Whether an inverter that does not answer may be asleep `now`.
///
/// `said_good_night` is when it has last said that it has nothing to do.
/// Times are in seconds after the beginning of 1970.
#[must_use]
pub fn may_sleep(site: Option<Site>, said_good_night: Option<i64>, now: i64) -> bool {
    let Some(site) = site else {
        return said_good_night.is_some_and(|then| (then..then + LONGEST_SLEEP_S).contains(&now));
    };
    let sun = sun_at(site, now).elevation_deg;
    sun <= 0.0 || (sun < LOW_SUN_DEG && said_good_night.is_some())
}
