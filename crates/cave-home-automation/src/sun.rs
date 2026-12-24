// SPDX-License-Identifier: Apache-2.0
// Portions of Astral (Apache-2.0): copyright Simon Kennedy and the authors of Astral
//! Where the sun stands over a place, and when it rises and sets there.
//!
//! The formulas are those of the solar calculator of NOAA
//! (<https://gml.noaa.gov/grad/solcalc/calcdetails.html>), after Meeus. How
//! they are put together, and what the air at the horizon does to the light,
//! is as in `astral` 2.2 (Apache-2.0, <https://github.com/sffjunkie/astral>,
//! `src/astral/sun.py`), with which Home Assistant calculates: a rule for the
//! sunset starts in both in the same second.
//!
//! In a summer night in the far north the sun does not set, and in a winter
//! night there it does not rise. There is no [event](on) on such a day, and
//! the [next](next) one may be months away. Within half a degree of a pole the
//! formulas find no sunrise and no sunset at all (from 89.6 degrees on none in
//! fifty years), so a rule that waits for one never starts there.

use time::{Date, Duration, OffsetDateTime, Time};

use crate::num::i64_to_f64;
use crate::place::Place;

/// What the sun does once a day in most places on most days.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SunEvent {
    /// It comes up to where this light begins.
    Dawn(Light),
    Sunrise,
    /// It is as high as it gets on this day, at the pole as well.
    Noon,
    Sunset,
    /// It goes down to where this light ends.
    Dusk(Light),
    /// It is as low as it gets in the night in which this day begins.
    Midnight,
}

/// How far the sun is below the horizon, or above it, by the light it gives.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Light {
    /// 18 degrees below the horizon: all stars can be seen until then.
    Astronomical,
    /// 12 degrees below: the horizon can be seen.
    Nautical,
    /// 6 degrees below: one can read outside. This is what people call dawn
    /// and dusk.
    Civil,
    /// 10 degrees above the horizon: the sun is not low any more.
    Day,
}

impl Light {
    const fn degrees_below(self) -> f64 {
        match self {
            Self::Astronomical => 18.0,
            Self::Nautical => 12.0,
            Self::Civil => 6.0,
            Self::Day => -10.0,
        }
    }
}

/// Where the sun stands, in degrees.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Position {
    /// Above the horizon, as one sees it: the air lifts a low sun by half a
    /// degree.
    pub elevation: f64,
    /// From north by way of east.
    pub azimuth: f64,
}

/// A sun that is lower than this cannot be seen (`components/sun/entity.py`,
/// release 2026.5.2).
pub const HORIZON: f64 = -0.833;

/// How much of the sky the sun takes to each side of its middle.
const RADIUS: f64 = 32.0 / (60.0 * 2.0);

/// Close to the poles all directions are south, or north. The formulas stop
/// here.
const LAST_LATITUDE: f64 = 89.8;

const MINUTES_OF_A_DAY: f64 = 1440.0;

/// Whether the sun is on its way up or down.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Way {
    Up,
    Down,
}

/// When `event` is at `place` on the day `date`, in UTC. `None` if it is not
/// on that day.
///
/// The day is the one the sun makes there: in the far west of a day its sunset
/// is on the next date of UTC, and at the edge of a summer without nights it
/// can be a little after midnight on the clocks of the place as well.
#[must_use]
pub fn on(event: SunEvent, date: Date, place: &Place) -> Option<OffsetDateTime> {
    let minutes = match event {
        SunEvent::Dawn(light) => crossing(light.degrees_below(), Way::Up, date, place)?,
        SunEvent::Sunrise => crossing(RADIUS, Way::Up, date, place)?,
        SunEvent::Sunset => crossing(RADIUS, Way::Down, date, place)?,
        SunEvent::Dusk(light) => crossing(light.degrees_below(), Way::Down, date, place)?,
        SunEvent::Noon => {
            let sun = Sun::at(century(date, 0.0));
            whole_seconds(4.0f64.mul_add(-place.longitude(), 720.0) - sun.ahead)
        }
        SunEvent::Midnight => {
            let sun = Sun::at(century(date, 0.5 - place.longitude() / 360.0));
            whole_seconds(4.0f64.mul_add(-place.longitude(), -sun.ahead))
        }
    };
    let start = date.with_time(Time::MIDNIGHT).assume_utc();
    start.checked_add(Duration::seconds_f64(minutes * 60.0))
}

/// The first `event` at `place` behind `moment`, in UTC. `None` if there is
/// none within a year.
#[must_use]
pub fn next(event: SunEvent, moment: OffsetDateTime, place: &Place) -> Option<OffsetDateTime> {
    // Two days before: an event of one day can come after a midnight and a
    // half, and midnight itself before the day begins.
    let first = moment.to_offset(time::UtcOffset::UTC).date();
    let first = first.checked_sub(Duration::days(2))?;
    (0..370)
        .map_while(|day| first.checked_add(Duration::days(day)))
        .filter_map(|date| on(event, date, place))
        .find(|found| *found > moment)
}

/// Where the sun stands over `place` at `moment`, to the second.
#[must_use]
pub fn position(moment: OffsetDateTime, place: &Place) -> Position {
    let moment = moment.to_offset(time::UtcOffset::UTC);
    let (hour, minute, second) = moment.to_hms();
    let minutes = f64::from(hour).mul_add(60.0, f64::from(minute)) + f64::from(second) / 60.0;
    let sun = Sun::at(century(moment.date(), minutes / MINUTES_OF_A_DAY));
    // How far the earth has turned since the sun was in the south.
    let by_the_sun = 4.0f64.mul_add(place.longitude(), minutes) + sun.ahead;
    let turned = by_the_sun.rem_euclid(MINUTES_OF_A_DAY) / 4.0 - 180.0;

    let (sin_lat, cos_lat) = latitude(place).to_radians().sin_cos();
    let (sin_dec, cos_dec) = sun.declination.to_radians().sin_cos();
    let high = sin_lat.mul_add(sin_dec, cos_lat * cos_dec * turned.to_radians().cos());
    let zenith = high.clamp(-1.0, 1.0).acos();
    let aside = cos_lat * zenith.sin();
    let azimuth = if aside.abs() > 0.001 {
        let from_south = sin_lat.mul_add(zenith.cos(), -sin_dec) / aside;
        let angle = 180.0 - from_south.clamp(-1.0, 1.0).acos().to_degrees();
        if turned > 0.0 { 360.0 - angle } else { angle }
    } else if place.latitude() > 0.0 {
        180.0
    } else {
        0.0
    };
    let elevation = 90.0 - zenith.to_degrees();
    Position {
        elevation: elevation + lifted(elevation),
        azimuth: azimuth.rem_euclid(360.0),
    }
}

/// The two numbers about the sun that count on earth.
struct Sun {
    /// How far north of the equator it stands, in degrees.
    declination: f64,
    /// How many minutes a sundial is ahead of a clock.
    ahead: f64,
}

impl Sun {
    /// `t` is in hundreds of years since noon on the first day of 2000.
    fn at(t: f64) -> Self {
        let mean_longitude = t
            .mul_add(t.mul_add(0.000_303_2, 36_000.769_83), 280.466_46)
            .rem_euclid(360.0);
        let anomaly = t.mul_add(t.mul_add(-0.000_153_7, 35_999.050_29), 357.529_11);
        let eccentricity = t.mul_add(-t.mul_add(0.000_000_126_7, 0.000_042_037), 0.016_708_634);

        let m = anomaly.to_radians();
        let centre = [
            m.sin() * t.mul_add(-t.mul_add(0.000_014, 0.004_817), 1.914_602),
            (2.0 * m).sin() * t.mul_add(-0.000_101, 0.019_993),
            (3.0 * m).sin() * 0.000_289,
        ]
        .iter()
        .sum::<f64>();
        let node = t.mul_add(-1934.136, 125.04).to_radians();
        let longitude = node
            .sin()
            .mul_add(-0.004_78, mean_longitude + centre - 0.005_69);

        let seconds = t.mul_add(-t.mul_add(t.mul_add(-0.001_813, 0.000_59), 46.815), 21.448);
        let tilt = 0.002_56f64.mul_add(node.cos(), 23.0 + (26.0 + seconds / 60.0) / 60.0);
        let tilt = tilt.to_radians();
        let declination = (tilt.sin() * longitude.to_radians().sin()).asin();

        let y = (tilt / 2.0).tan().powi(2);
        let l = mean_longitude.to_radians();
        let ahead = [
            y * (2.0 * l).sin(),
            -2.0 * eccentricity * m.sin(),
            4.0 * eccentricity * y * m.sin() * (2.0 * l).cos(),
            -0.5 * y * y * (4.0 * l).sin(),
            -1.25 * eccentricity * eccentricity * (2.0 * m).sin(),
        ]
        .iter()
        .sum::<f64>();
        Self {
            declination: declination.to_degrees(),
            ahead: ahead.to_degrees() * 4.0,
        }
    }
}

/// The hundreds of years from noon on 1 January 2000 to `date`, and `days`
/// more.
fn century(date: Date, days: f64) -> f64 {
    const FIRST: i32 = 2_451_545;
    (f64::from(date.to_julian_day() - FIRST) - 0.5 + days) / 36_525.0
}

/// The minutes from the beginning of `date` in UTC to the moment in which the
/// sun is `below` degrees below the horizon of `place`.
fn crossing(below: f64, way: Way, date: Date, place: &Place) -> Option<f64> {
    let zenith = 90.0 + below + further(place.height());
    let refraction = lifted(90.0 - zenith);
    // The sun moves on during the day. So where it was when the day began
    // gives a first answer, and where it is then the one that counts. `astral`
    // takes the air into account with another sign in the first one, which
    // decides on the days around a sun that does not set.
    let first = minutes_at(zenith - refraction, 0.0, way, date, place)?;
    minutes_at(zenith + refraction, first, way, date, place)
}

/// The same for the `zenith`, with the sun where it is `since` minutes after
/// the beginning of the day.
fn minutes_at(zenith: f64, since: f64, way: Way, date: Date, place: &Place) -> Option<f64> {
    let sun = Sun::at(century(date, since / MINUTES_OF_A_DAY));
    let (sin_lat, cos_lat) = latitude(place).to_radians().sin_cos();
    let (sin_dec, cos_dec) = sun.declination.to_radians().sin_cos();
    let cos_turned = sin_lat.mul_add(-sin_dec, zenith.to_radians().cos()) / (cos_lat * cos_dec);
    if !(-1.0..=1.0).contains(&cos_turned) {
        return None;
    }
    let turned = match way {
        Way::Up => cos_turned.acos(),
        Way::Down => -cos_turned.acos(),
    };
    Some(4.0f64.mul_add(-place.longitude() - turned.to_degrees(), 720.0) - sun.ahead)
}

const fn latitude(place: &Place) -> f64 {
    place.latitude().clamp(-LAST_LATITUDE, LAST_LATITUDE)
}

/// How many degrees further around the earth somebody sees who is `height`
/// metres up.
fn further(height: f64) -> f64 {
    const EARTH: f64 = 6_356_900.0;
    if height > 0.0 {
        (EARTH / (EARTH + height)).acos().to_degrees()
    } else {
        0.0
    }
}

/// By how many degrees the air lifts something that is `elevation` degrees
/// above the horizon.
fn lifted(elevation: f64) -> f64 {
    let te = elevation.to_radians().tan();
    let seconds = if elevation >= 85.0 {
        0.0
    } else if elevation > 5.0 {
        58.1 / te - 0.07 / te.powi(3) + 0.000_086 / te.powi(5)
    } else if elevation > -0.575 {
        let inner = elevation.mul_add(elevation.mul_add(0.711, -12.79), 103.4);
        elevation.mul_add(elevation.mul_add(inner, -518.2), 1735.0)
    } else {
        -20.774 / te
    };
    seconds / 3600.0
}

/// `minutes` without what is less than a second.
fn whole_seconds(minutes: f64) -> f64 {
    i64_to_f64(Duration::seconds_f64(minutes * 60.0).whole_seconds()) / 60.0
}
