// SPDX-License-Identifier: Apache-2.0
//! `SunSpec` model 160: the strings of panels at one inverter, each with its
//! own power (<https://github.com/sunspec/models>, `json/model_160.json`).
//!
//! Eight registers for all of them (the scale factors for current, voltage,
//! power and energy first, the number of strings at 6), then 20 for each:
//! ```text
//!   0  ID     1  IDStr (8)    9  DCA    10  DCV    11  DCW    12  DCWH (2)
//! ```

use crate::fault::DecodeError;
use crate::point;
use crate::scale::ScaleFactor;

const HEAD: usize = 8;
const EACH: usize = 20;
/// More strings than any inverter has. What a device says beyond them is not
/// read.
const MOST_STRINGS: usize = 64;

/// What one string says. `None` is what it does not say.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct StringReading {
    /// What the installer has called it, or nothing.
    pub name: String,
    pub power_w: Option<f64>,
    pub energy_wh: Option<f64>,
    pub voltage_v: Option<f64>,
    pub current_a: Option<f64>,
}

/// Decode model 160.
///
/// # Errors
/// [`DecodeError::OutOfBounds`] if there are fewer registers than strings.
pub fn decode_strings(payload: &[u16]) -> Result<Vec<StringReading>, DecodeError> {
    let scale = |offset| -> Result<ScaleFactor, DecodeError> {
        let exponent = point::sunssf(payload, offset)?;
        Ok(exponent.map_or_else(ScaleFactor::unity, ScaleFactor::new))
    };
    let (current, voltage, power, energy) = (scale(0)?, scale(1)?, scale(2)?, scale(3)?);
    let count = usize::from(point::uint16(payload, 6)?.unwrap_or(0));
    let count = count.min(MOST_STRINGS);
    let all = HEAD + EACH * count;
    let strings = payload.get(HEAD..all).ok_or(DecodeError::OutOfBounds {
        offset: all,
        len: payload.len(),
    })?;
    let read = |string: &[u16]| {
        let value = |offset, scale: ScaleFactor| -> Result<Option<f64>, DecodeError> {
            Ok(point::uint16(string, offset)?.map(|raw| scale.apply_u16(raw)))
        };
        Ok(StringReading {
            name: point::text(string, 1, 8)?,
            current_a: value(9, current)?,
            voltage_v: value(10, voltage)?,
            power_w: value(11, power)?,
            energy_wh: point::acc32(string, 12)?.map(|raw| energy.apply_u32(raw)),
        })
    };
    strings.chunks_exact(EACH).map(read).collect()
}
