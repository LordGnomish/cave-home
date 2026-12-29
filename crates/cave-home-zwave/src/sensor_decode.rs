// SPDX-License-Identifier: Apache-2.0
// Portions of node-zwave-js (MIT): copyright 2018-2024 AlCalzone
//! The Z-Wave fixed-point value encoding shared by Multilevel Sensor, Meter and
//! Thermostat Setpoint.
//!
//! Several Command Classes encode a real-world number the same way: a single
//! **metadata byte** followed by 1, 2 or 4 octets of a big-endian **signed**
//! integer. The metadata byte packs three fields (per the Z-Wave Command Class
//! specification, "Encapsulated Command Encoding"):
//!
//! ```text
//!   bit 7 6 5 | 4 3 | 2 1 0
//!     precision | scale | size
//! ```
//!
//! - **size** (bits 0–2): number of value octets — 1, 2 or 4. Other widths are
//!   illegal.
//! - **scale** (bits 3–4): which unit scale the value is in (its meaning is
//!   Command-Class-specific — e.g. Celsius vs Fahrenheit for temperature).
//! - **precision** (bits 5–7): number of decimal digits. The transmitted
//!   integer is the real value multiplied by `10^precision`, so the real value
//!   is `raw / 10^precision`.
//!
//! Example: the bytes `0x22 0x00 0xF4` describe precision = 1, scale = 0,
//! size = 2, raw = 0x00F4 = 244, hence 24.4 (e.g. 24.4 °C).

// This module is, by definition, byte-level fixed-point arithmetic: it
// reinterprets octets as signed two's-complement integers and scales them to
// `f64`. Every cast below is deliberate and range-checked before it runs
// (encode bounds-checks against the target width; decode reads exactly the
// declared number of octets). The lossy/sign-change cast lints are therefore
// expected here and silenced with intent rather than worked around.
#![allow(
    clippy::cast_possible_truncation,
    clippy::cast_possible_wrap,
    clippy::cast_sign_loss,
    clippy::cast_precision_loss
)]

use crate::error::{ZwaveError, ZwaveResult};

/// A number as the devices write it: whole tenths or hundredths, and the scale.
///
/// It can only be made in a form that can be sent.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct FixedPoint {
    raw: i32,
    scale: u8,
    precision: u8,
    size: u8,
}

impl FixedPoint {
    /// `value` with as many digits after the point as it has, 7 at most, in as
    /// few octets as hold it.
    ///
    /// # Errors
    /// [`ZwaveError::OutOfRange`] if `scale` is above 3 or the number too large.
    pub fn of(value: f64, scale: u8) -> ZwaveResult<Self> {
        // 0.1 + 0.2 has one digit after the point and not seventeen.
        let near = (value.abs() * 64.0 * f64::EPSILON).max(1e-9);
        let precision = (0..7)
            .find(|digits| {
                let shift = 10f64.powi(i32::from(*digits));
                ((value * shift).round() / shift - value).abs() < near
            })
            .unwrap_or(7);
        Self::with(value, precision, scale, 1)
            .or_else(|_| Self::with(value, precision, scale, 2))
            .or_else(|_| Self::with(value, precision, scale, 4))
    }

    /// `value` in exactly this form.
    ///
    /// # Errors
    /// [`ZwaveError`] if there is no such form, or the number does not fit.
    pub fn with(value: f64, precision: u8, scale: u8, size: u8) -> ZwaveResult<Self> {
        compose_meta(precision, scale, size)?;
        let raw = (value * 10f64.powi(i32::from(precision))).round();
        let (least, most) = match size {
            1 => (f64::from(i8::MIN), f64::from(i8::MAX)),
            2 => (f64::from(i16::MIN), f64::from(i16::MAX)),
            _ => (f64::from(i32::MIN), f64::from(i32::MAX)),
        };
        if !(least..=most).contains(&raw) {
            return Err(ZwaveError::OutOfRange {
                field: "value",
                value: raw.abs() as u32,
            });
        }
        Ok(Self {
            raw: raw as i32,
            scale,
            precision,
            size,
        })
    }

    /// The number.
    #[must_use]
    pub fn value(&self) -> f64 {
        f64::from(self.raw) / 10f64.powi(i32::from(self.precision))
    }

    /// Which unit it is in, 0 to 3; what that means says the command.
    #[must_use]
    pub const fn scale(&self) -> u8 {
        self.scale
    }

    /// How many digits it has after the point, 0 to 7.
    #[must_use]
    pub const fn precision(&self) -> u8 {
        self.precision
    }

    /// How many octets the number takes: 1, 2 or 4.
    #[must_use]
    pub const fn size(&self) -> u8 {
        self.size
    }

    /// The same number in another unit scale. Only the lowest two bits fit.
    pub(crate) const fn in_scale(mut self, scale: u8) -> Self {
        self.scale = scale & 0x03;
        self
    }

    /// Another number in the same form, from its octets alone.
    pub(crate) const fn like(mut self, octets: &[u8]) -> Self {
        self.raw = signed(octets);
        self
    }

    /// The octets of the number alone.
    pub(crate) fn number(self) -> Vec<u8> {
        self.raw.to_be_bytes()[4 - usize::from(self.size)..].to_vec()
    }

    /// The octets: form and number.
    pub(crate) fn write(self, frame: &mut Vec<u8>) {
        frame.push((self.precision << 5) | (self.scale << 3) | self.size);
        frame.extend(self.number());
    }
}

/// Split a metadata byte into `(precision, scale, size)`.
#[must_use]
pub const fn split_meta(meta: u8) -> (u8, u8, u8) {
    let precision = (meta >> 5) & 0b0000_0111;
    let scale = (meta >> 3) & 0b0000_0011;
    let size = meta & 0b0000_0111;
    (precision, scale, size)
}

/// Compose a metadata byte from its three fields.
///
/// # Errors
/// Returns [`ZwaveError`] if `precision > 7`, `scale > 3`, or `size` is not one
/// of 1/2/4.
pub fn compose_meta(precision: u8, scale: u8, size: u8) -> ZwaveResult<u8> {
    if precision > 7 {
        return Err(ZwaveError::OutOfRange {
            field: "precision",
            value: u32::from(precision),
        });
    }
    if scale > 3 {
        return Err(ZwaveError::OutOfRange {
            field: "scale",
            value: u32::from(scale),
        });
    }
    if !matches!(size, 1 | 2 | 4) {
        return Err(ZwaveError::BadValueSize { size });
    }
    Ok((precision << 5) | (scale << 3) | size)
}

/// One, two or four octets as a big-endian, two's-complement number.
const fn signed(octets: &[u8]) -> i32 {
    match *octets {
        [only] => only as i8 as i32,
        [high, low] => i16::from_be_bytes([high, low]) as i32,
        [a, b, c, d] => i32::from_be_bytes([a, b, c, d]),
        _ => 0,
    }
}

/// Decode a metadata byte + value octets into a [`FixedPoint`].
///
/// `bytes` must begin at the metadata byte; any trailing bytes beyond the value
/// are ignored (a Command Class may carry more fields after the value).
///
/// # Errors
/// - [`ZwaveError::Truncated`] if `bytes` is empty or shorter than `1 + size`.
/// - [`ZwaveError::BadValueSize`] if the size field is not 1, 2 or 4.
pub fn decode(bytes: &[u8]) -> ZwaveResult<FixedPoint> {
    let &meta = bytes
        .first()
        .ok_or(ZwaveError::Truncated { need: 1, got: 0 })?;
    let (precision, scale, size) = split_meta(meta);
    if !matches!(size, 1 | 2 | 4) {
        return Err(ZwaveError::BadValueSize { size });
    }
    let size_us = size as usize;
    if bytes.len() < 1 + size_us {
        return Err(ZwaveError::Truncated {
            need: 1 + size_us,
            got: bytes.len(),
        });
    }
    let raw = signed(&bytes[1..=size_us]);
    Ok(FixedPoint {
        raw,
        scale,
        precision,
        size,
    })
}

/// Encode a real value into a metadata byte + big-endian signed value octets.
///
/// The caller chooses `precision`, `scale` and `size`. The value is multiplied
/// by `10^precision` and rounded to the nearest integer before being packed.
///
/// # Errors
/// - [`ZwaveError`] from [`compose_meta`] on illegal precision/scale/size.
/// - [`ZwaveError::OutOfRange`] if the scaled value does not fit the chosen
///   signed width.
pub fn encode(value: f64, precision: u8, scale: u8, size: u8) -> ZwaveResult<Vec<u8>> {
    let number = FixedPoint::with(value, precision, scale, size)?;
    let mut out = Vec::with_capacity(1 + size as usize);
    number.write(&mut out);
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    #[test]
    fn split_meta_matches_spec_layout() {
        // precision=1 (0b001), scale=0 (0b00), size=2 (0b010) => 0b001_00_010 = 0x22
        assert_eq!(split_meta(0x22), (1, 0, 2));
        // precision=2, scale=1, size=4 => 0b010_01_100 = 0x4C
        assert_eq!(split_meta(0x4C), (2, 1, 4));
    }

    #[test]
    fn temperature_24_4_celsius() -> TestResult {
        // 0x22 = precision 1, scale 0 (Celsius), size 2; 0x00F4 = 244 => 24.4
        let fp = decode(&[0x22, 0x00, 0xF4])?;
        assert!((fp.value() - 24.4).abs() < 1e-9);
        assert_eq!(fp.scale(), 0);
        assert_eq!(fp.precision(), 1);
        assert_eq!(fp.size(), 2);
        Ok(())
    }

    #[test]
    fn negative_temperature_two_complement() -> TestResult {
        // precision 1, size 2, raw 0xFF38 = -200 => -20.0
        let fp = decode(&[0x22, 0xFF, 0x38])?;
        assert!((fp.value() - (-20.0)).abs() < 1e-9);
        Ok(())
    }

    #[test]
    fn humidity_single_byte_no_fraction() -> TestResult {
        // precision 0, scale 0, size 1, raw 0x2A = 42 => 42 %
        let fp = decode(&[0x01, 0x2A])?;
        assert!((fp.value() - 42.0).abs() < 1e-9);
        assert_eq!(fp.precision(), 0);
        assert_eq!(fp.size(), 1);
        Ok(())
    }

    #[test]
    fn luminance_four_byte() -> TestResult {
        // precision 0, scale 1 (lux), size 4, raw 0x0001_86A0 = 100000 => 100000 lux
        let fp = decode(&[0x0C, 0x00, 0x01, 0x86, 0xA0])?;
        assert!((fp.value() - 100_000.0).abs() < 1e-9);
        assert_eq!(fp.scale(), 1);
        assert_eq!(fp.size(), 4);
        Ok(())
    }

    #[test]
    fn rejects_empty_and_truncated() {
        assert_eq!(decode(&[]), Err(ZwaveError::Truncated { need: 1, got: 0 }));
        // size 2 announced but only one value byte present.
        assert_eq!(
            decode(&[0x22, 0x00]),
            Err(ZwaveError::Truncated { need: 3, got: 2 })
        );
    }

    #[test]
    fn rejects_illegal_size() {
        // size field = 3 (0b011) is not 1/2/4.
        assert_eq!(
            decode(&[0x03, 0x00, 0x00, 0x00]),
            Err(ZwaveError::BadValueSize { size: 3 })
        );
    }

    #[test]
    fn encode_then_decode_roundtrips() -> TestResult {
        let bytes = encode(24.4, 1, 0, 2)?;
        assert_eq!(bytes, vec![0x22, 0x00, 0xF4]);
        let fp = decode(&bytes)?;
        assert!((fp.value() - 24.4).abs() < 1e-9);
        Ok(())
    }

    #[test]
    fn encode_rejects_overflow() {
        // 5000 with precision 0 does not fit a signed byte.
        assert!(encode(5000.0, 0, 0, 1).is_err());
        // but fits two octets.
        assert!(encode(5000.0, 0, 0, 2).is_ok());
    }

    #[test]
    fn compose_meta_rejects_bad_fields() {
        assert_eq!(compose_meta(2, 1, 4), Ok(0x4C));
        assert!(compose_meta(8, 0, 2).is_err());
        assert!(compose_meta(0, 4, 2).is_err());
        assert_eq!(
            compose_meta(0, 0, 3),
            Err(ZwaveError::BadValueSize { size: 3 })
        );
    }

    #[test]
    fn a_number_takes_the_shortest_form() -> TestResult {
        // As node-zwave-js 15.34.1 writes them.
        for (value, scale, octets) in [
            (21.5, 0, vec![0x22, 0x00, 0xD7]),
            (-4.1, 0, vec![0x21, 0xD7]),
            (68.0, 1, vec![0x09, 0x44]),
            (500.0, 0, vec![0x02, 0x01, 0xF4]),
            (100_000.0, 1, vec![0x0C, 0x00, 0x01, 0x86, 0xA0]),
            (0.1 + 0.2, 0, vec![0x21, 0x03]),
            (1e-7, 0, vec![0xE1, 0x01]),
        ] {
            let mut written = Vec::new();
            FixedPoint::of(value, scale)?.write(&mut written);
            assert_eq!(written, octets, "{value}");
        }
        Ok(())
    }

    #[test]
    fn a_number_that_cannot_be_sent_is_no_number() {
        assert!(FixedPoint::of(3e9, 0).is_err());
        assert!(FixedPoint::of(f64::NAN, 0).is_err());
        assert!(FixedPoint::of(f64::INFINITY, 0).is_err());
        assert!(FixedPoint::of(20.0, 4).is_err());
    }
}
