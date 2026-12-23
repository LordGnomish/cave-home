// SPDX-License-Identifier: Apache-2.0
//! Where something is on the earth, and how far two places are apart.
//!
//! Where a home is belongs to the household. So neither a [`Place`] nor an
//! error about one ever shows its numbers in a text.

use std::fmt;

use thiserror::Error;

/// Where a home is.
#[derive(Clone, Copy, PartialEq)]
pub struct Place {
    latitude: f64,
    longitude: f64,
    height: f64,
}

/// Some numbers are no place.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
pub enum NoPlace {
    #[error("the latitude has to be a number from -90 to 90")]
    Latitude,
    #[error("the longitude has to be a number from -180 to 180")]
    Longitude,
    #[error("the height has to be a number of metres")]
    Height,
}

impl Place {
    /// The place at `latitude` and `longitude`, in degrees, north and east
    /// positive, `height` metres above the sea.
    ///
    /// # Errors
    /// There is no such place on earth.
    pub fn new(latitude: f64, longitude: f64, height: f64) -> Result<Self, NoPlace> {
        if !(-90.0..=90.0).contains(&latitude) {
            Err(NoPlace::Latitude)
        } else if !(-180.0..=180.0).contains(&longitude) {
            Err(NoPlace::Longitude)
        } else if !height.is_finite() {
            Err(NoPlace::Height)
        } else {
            Ok(Self {
                latitude,
                longitude,
                height,
            })
        }
    }

    #[must_use]
    pub const fn latitude(&self) -> f64 {
        self.latitude
    }

    #[must_use]
    pub const fn longitude(&self) -> f64 {
        self.longitude
    }

    /// In metres above the sea.
    #[must_use]
    pub const fn height(&self) -> f64 {
        self.height
    }
}

/// Without the numbers: what is written with `{:?}` ends in a log.
impl fmt::Debug for Place {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Place").finish_non_exhaustive()
    }
}

/// Half the axis of the earth at the equator in metres, and its flattening
/// (WGS 84).
const EQUATOR: f64 = 6_378_137.0;
const FLATTENING: f64 = 1.0 / 298.257_223_563;

/// Two steps closer than this, in radians, are the same: less than a tenth of
/// a millimetre.
const CLOSE: f64 = 1e-12;

/// The metres between two points, each a latitude and a longitude in degrees.
///
/// `None` for two that are nearly opposite on the earth, where this way of
/// calculating finds no answer, and for numbers that are none.
///
/// It is the inverse formula of Vincenty, with which Home Assistant decides
/// who is in a zone (`util/location.py`, release 2026.5.2).
#[must_use]
pub fn distance(from: (f64, f64), to: (f64, f64)) -> Option<f64> {
    let is_a_number = [from.0, from.1, to.0, to.1].iter().all(|n| n.is_finite());
    if !is_a_number {
        return None;
    }
    let polar = EQUATOR * (1.0 - FLATTENING);
    // The latitudes on a sphere around the earth.
    let reduced = |latitude: f64| ((1.0 - FLATTENING) * latitude.to_radians().tan()).atan();
    let (sin1, cos1) = reduced(from.0).sin_cos();
    let (sin2, cos2) = reduced(to.0).sin_cos();
    let apart = (to.1 - from.1).to_radians();
    let mut lambda = apart;
    for _ in 0..200 {
        let (sin_lambda, cos_lambda) = lambda.sin_cos();
        let north = cos1.mul_add(sin2, -(sin1 * cos2 * cos_lambda));
        let sin_sigma = (cos2 * sin_lambda).hypot(north);
        if sin_sigma <= 0.0 {
            return Some(0.0);
        }
        let cos_sigma = sin1.mul_add(sin2, cos1 * cos2 * cos_lambda);
        let sigma = sin_sigma.atan2(cos_sigma);
        let sin_alpha = cos1 * cos2 * sin_lambda / sin_sigma;
        let cos_sq_alpha = sin_alpha.mul_add(-sin_alpha, 1.0);
        // Zero along the equator, where there is no middle to look at.
        let cos_middle = if cos_sq_alpha > 0.0 {
            cos_sigma - 2.0 * sin1 * sin2 / cos_sq_alpha
        } else {
            0.0
        };
        let middle = 2.0f64.mul_add(cos_middle * cos_middle, -1.0);
        let c = FLATTENING / 16.0
            * cos_sq_alpha
            * FLATTENING.mul_add(3.0f64.mul_add(-cos_sq_alpha, 4.0), 4.0);
        let around = (c * sin_sigma).mul_add((c * cos_sigma).mul_add(middle, cos_middle), sigma);
        let before = lambda;
        lambda = ((1.0 - c) * FLATTENING * sin_alpha).mul_add(around, apart);
        if (lambda - before).abs() < CLOSE {
            let u = cos_sq_alpha * polar.mul_add(-polar, EQUATOR * EQUATOR) / (polar * polar);
            let a = (u / 16384.0).mul_add(
                u.mul_add(u.mul_add(175.0f64.mul_add(-u, 320.0), -768.0), 4096.0),
                1.0,
            );
            let b = u / 1024.0 * u.mul_add(u.mul_add(47.0f64.mul_add(-u, 74.0), -128.0), 256.0);
            let last = b / 6.0
                * cos_middle
                * (4.0 * sin_sigma).mul_add(sin_sigma, -3.0)
                * (4.0 * cos_middle).mul_add(cos_middle, -3.0);
            let less =
                b * sin_sigma * (b / 4.0).mul_add(cos_sigma.mul_add(middle, -last), cos_middle);
            return Some(polar * a * (sigma - less));
        }
    }
    None
}

/// A circle on the earth: what a zone is.
#[derive(Clone, Copy, PartialEq)]
pub struct Circle {
    pub latitude: f64,
    pub longitude: f64,
    /// In metres.
    pub radius: f64,
}

impl Circle {
    /// How far the middle is from `point`, a latitude and a longitude, if
    /// somebody who is there, give or take `accuracy` metres, is inside.
    ///
    /// The doubt counts for being inside: somebody whose telephone knows no
    /// better than "somewhere around here" is here (`in_zone`,
    /// `components/zone/__init__.py`, release 2026.5.2).
    #[must_use]
    pub fn distance_inside(&self, point: (f64, f64), accuracy: f64) -> Option<f64> {
        distance(point, (self.latitude, self.longitude))
            .filter(|distance| distance - accuracy < self.radius)
    }
}

/// Without the numbers, as for a [`Place`].
impl fmt::Debug for Circle {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Circle").finish_non_exhaustive()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Against `homeassistant.util.location.distance` of release 2026.5.2.
    #[test]
    fn distances_are_those_of_home_assistant() {
        for (from, to, expected) in [
            ((41.01, 28.98), (41.01, 28.98), Some(0.0)),
            ((0.0, 0.0), (0.0, 180.0), None),
            ((0.0, 0.0), (0.5, 179.7), None),
            ((0.0, 0.0), (0.0, 1.0), Some(111_319.491)),
            ((90.0, 0.0), (-90.0, 0.0), Some(20_003_931.459)),
            ((41.0, 179.999), (41.0, -179.999), Some(168.27)),
            ((-41.9257, 15.9225), (-41.92474, 15.92366), Some(143.624)),
            (
                (-69.5154, -175.2595),
                (-69.7979, -175.57138),
                Some(33_759.88),
            ),
            ((79.3032, -10.7051), (79.27573, -10.54354), Some(4544.438)),
            ((-55.9014, 48.5498), (-55.86404, 48.93858), Some(24_683.449)),
            ((34.2607, 151.5955), (34.2643, 151.59484), Some(403.937)),
            ((69.6939, 136.392), (69.6937, 136.39184), Some(23.157)),
            (
                (-69.8463, 127.4193),
                (-72.18787, 129.12986),
                Some(268_517.832),
            ),
        ] {
            let found = distance(from, to);
            let is_same = match (found, expected) {
                (Some(found), Some(expected)) => (found - expected).abs() < 0.001,
                (found, expected) => found == expected,
            };
            assert!(is_same, "{from:?} to {to:?}: {found:?}, not {expected:?}");
        }
        assert_eq!(distance((f64::NAN, 0.0), (0.0, 0.0)), None);
    }

    #[test]
    fn numbers_that_are_no_place() -> Result<(), NoPlace> {
        for (latitude, longitude, height, expected) in [
            (90.1, 0.0, 0.0, NoPlace::Latitude),
            (f64::NAN, 0.0, 0.0, NoPlace::Latitude),
            (0.0, -180.5, 0.0, NoPlace::Longitude),
            (0.0, f64::INFINITY, 0.0, NoPlace::Longitude),
            (0.0, 0.0, f64::NAN, NoPlace::Height),
        ] {
            let place = Place::new(latitude, longitude, height);
            assert_eq!(place, Err(expected), "{latitude} {longitude} {height}");
        }
        Place::new(-90.0, 180.0, -430.0)?;
        Ok(())
    }

    /// Whoever writes a place into a log does not write where it is.
    #[test]
    fn a_place_does_not_say_where_it_is() -> Result<(), NoPlace> {
        let circle = Circle {
            latitude: 41.01,
            longitude: 28.98,
            radius: 77.0,
        };
        let shown = format!("{:?} {circle:?}", Place::new(41.01, 28.98, 40.0)?);
        assert_eq!(shown, "Place { .. } Circle { .. }");
        Ok(())
    }

    #[test]
    fn doubt_counts_for_being_inside() {
        let zone = Circle {
            latitude: 0.0,
            longitude: 0.0,
            radius: 100.0,
        };
        // A thousandth of a degree is 111.3 metres there.
        let there = (0.0, 0.001);
        assert_eq!(zone.distance_inside(there, 0.0), None);
        assert_eq!(zone.distance_inside(there, 11.0), None);
        assert!(zone.distance_inside(there, 12.0).is_some());
        assert!(zone.distance_inside((0.0, 0.000_8), 0.0).is_some());
    }
}
