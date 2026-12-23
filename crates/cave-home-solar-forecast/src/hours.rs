// SPDX-License-Identifier: Apache-2.0
//! What several roofs make between two moments, by the clock and not by the
//! sun.
//!
//! Moments are in seconds after the beginning of 1970, so that the hours of a
//! day are the hours of the house, whatever its time zone does.

use crate::array::PvArray;
use crate::forecast::Site;
use crate::irradiance::DEFAULT_CLEAR_SKY_TRANSMITTANCE;
use crate::night::{day_of_year, sun_at};

/// How often the sun is looked at, in seconds. In five minutes it moves by
/// little more than a degree.
const STEP_S: i64 = 300;
const HOUR_S: f64 = 3600.0;
const DAY_S: i64 = 24 * 3600;

/// What the `roofs` at `site` give at the moment `unix`, in kW, when `clouds`
/// (0 to 1) cover the sky.
#[must_use]
pub fn power_at(site: Site, roofs: &[PvArray], unix: i64, clouds: f64) -> f64 {
    let sun = sun_at(site, unix);
    let day = day_of_year(unix.div_euclid(DAY_S));
    let power = roofs.iter().map(|roof| {
        let light = roof.plane_of_array_w_m2(sun, day, DEFAULT_CLEAR_SKY_TRANSMITTANCE);
        roof.ac_power_kw(light, clouds.clamp(0.0, 1.0))
    });
    power.sum()
}

/// What they make from `start` to `end`, in kWh.
#[must_use]
pub fn energy_between(site: Site, roofs: &[PvArray], start: i64, end: i64, clouds: f64) -> f64 {
    let mut energy = 0.0;
    let mut from = start;
    while from < end {
        let to = (from + STEP_S).min(end);
        let length = f64::from(u16::try_from(to - from).unwrap_or(0));
        // The sun in the middle of a step stands for all of it.
        energy += power_at(site, roofs, from + (to - from) / 2, clouds) * length / HOUR_S;
        from = to;
    }
    energy
}

/// When they give most between `start` and `end`. `None` if the sun does not
/// shine on them.
#[must_use]
pub fn peak_between(site: Site, roofs: &[PvArray], start: i64, end: i64) -> Option<i64> {
    let (mut best, mut peak) = (0.0, None);
    let mut moment = start;
    while moment < end {
        let power = power_at(site, roofs, moment, 0.0);
        if power > best {
            (best, peak) = (power, Some(moment));
        }
        moment += STEP_S;
    }
    peak
}
