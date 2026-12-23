// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 cave-home contributors
//
//! `SunSpec` meter models: 201 to 204 with whole numbers and scale factors,
//! 211 to 214 with floating point numbers.
//!
//! The four of each kind are for one phase, split phase, and three phases with
//! and without a neutral wire. The sums that are read here sit at the same
//! place in all of them (<https://github.com/sunspec/models>,
//! `json/model_201.json` to `json/model_214.json`):
//! ```text
//!                                     201 to 204             211 to 214
//!  W         Total real power         16 int16   (SF @ 20)    26 float32
//!  TotWhExp  Total energy exported    36 acc32   (SF @ 52)    58 float32
//!  TotWhImp  Total energy imported    44 acc32   (SF @ 52)    66 float32
//!  Evt       Meter event flags       103 bitfield32          122 bitfield32
//! ```

use crate::fault::DecodeError;
use crate::point;
use crate::scale::ScaleFactor;

/// A decoded meter reading in physical units. All measurements have had their
/// scale factors applied. `None` means the device did not implement that point
/// (a `SunSpec` sentinel).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MeterReading {
    /// Total real (active) power, watts (signed; sign convention is the
    /// meter's).
    pub total_real_power_w: Option<f64>,
    /// Total real energy imported (consumed from the grid), watt-hours.
    pub total_energy_imported_wh: Option<f64>,
    /// Total real energy exported (fed to the grid), watt-hours.
    pub total_energy_exported_wh: Option<f64>,
    /// Whether any meter event flag is set.
    pub has_event: bool,
}

impl MeterReading {
    /// Registers of the models 201 to 204, through `Evt`.
    const INT_MIN_LEN: usize = 105;
    /// Registers of the models 211 to 214, through `Evt`.
    const FLOAT_MIN_LEN: usize = 124;

    /// Decode a meter model with whole numbers (201 to 204).
    ///
    /// # Errors
    /// [`DecodeError::UnsupportedModel`] if `model_id` is another one, and
    /// [`DecodeError::OutOfBounds`] if the payload is too short to reach the
    /// event flags.
    pub fn decode_integer(model_id: u16, payload: &[u16]) -> Result<Self, DecodeError> {
        if !(201..=204).contains(&model_id) {
            return Err(DecodeError::UnsupportedModel { model_id });
        }
        at_least(payload, Self::INT_MIN_LEN)?;
        let scale = |offset| -> Result<ScaleFactor, DecodeError> {
            let exponent = point::sunssf(payload, offset)?;
            Ok(exponent.map_or_else(ScaleFactor::unity, ScaleFactor::new))
        };
        let (power, energy) = (scale(20)?, scale(52)?);
        let sum = |offset| -> Result<Option<f64>, DecodeError> {
            Ok(point::acc32(payload, offset)?.map(|raw| energy.apply_u32(raw)))
        };
        Ok(Self {
            total_real_power_w: point::int16(payload, 16)?.map(|raw| power.apply_i16(raw)),
            total_energy_exported_wh: sum(36)?,
            total_energy_imported_wh: sum(44)?,
            has_event: point::bitfield32(payload, 103)? != 0,
        })
    }

    /// Decode a meter model with floating point numbers (211 to 214).
    ///
    /// # Errors
    /// Those of [`decode_integer`](Self::decode_integer).
    pub fn decode_float(model_id: u16, payload: &[u16]) -> Result<Self, DecodeError> {
        if !(211..=214).contains(&model_id) {
            return Err(DecodeError::UnsupportedModel { model_id });
        }
        at_least(payload, Self::FLOAT_MIN_LEN)?;
        let value = |offset| -> Result<Option<f64>, DecodeError> {
            Ok(point::float32(payload, offset)?.map(f64::from))
        };
        Ok(Self {
            total_real_power_w: value(26)?,
            total_energy_exported_wh: value(58)?,
            total_energy_imported_wh: value(66)?,
            has_event: point::bitfield32(payload, 122)? != 0,
        })
    }
}

const fn at_least(payload: &[u16], registers: usize) -> Result<(), DecodeError> {
    if payload.len() < registers {
        return Err(DecodeError::OutOfBounds {
            offset: registers,
            len: payload.len(),
        });
    }
    Ok(())
}

/// Decode any supported meter model from its payload, dispatching on the model
/// id: 201 to 204 and 211 to 214.
///
/// # Errors
/// [`DecodeError::UnsupportedModel`] if `model_id` is not a known meter model,
/// and [`DecodeError::OutOfBounds`] if the payload is too short.
pub fn decode_meter(model_id: u16, payload: &[u16]) -> Result<MeterReading, DecodeError> {
    match model_id {
        201..=204 => MeterReading::decode_integer(model_id, payload),
        211..=214 => MeterReading::decode_float(model_id, payload),
        _ => Err(DecodeError::UnsupportedModel { model_id }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    fn build_meter_203() -> Vec<u16> {
        let mut p = vec![0u16; 105];
        p[16] = 1500u16; // W raw
        p[20] = 0; // W_SF
        p[36] = 0x0000;
        p[37] = 0x2710; // TotWhExp = 10_000
        p[44] = 0x0001;
        p[45] = 0x86A0; // TotWhImp = 100_000
        p[52] = 0; // TotWh_SF
        p[103] = 0;
        p[104] = 0;
        p
    }

    #[test]
    fn power_scaled() -> TestResult {
        let p = build_meter_203();
        let r = MeterReading::decode_integer(203, &p)?;
        assert!((r.total_real_power_w.ok_or("point is implemented")? - 1500.0).abs() < 1e-6);
        Ok(())
    }

    #[test]
    fn unimplemented_power_is_none() -> TestResult {
        let mut p = build_meter_203();
        p[16] = point::INT16_NA;
        let r = MeterReading::decode_integer(203, &p)?;
        assert!(r.total_real_power_w.is_none());
        Ok(())
    }

    #[test]
    fn event_bit_present() -> TestResult {
        let mut p = build_meter_203();
        p[104] = 0x0004;
        let r = MeterReading::decode_integer(203, &p)?;
        assert!(r.has_event);
        Ok(())
    }

    #[test]
    fn wrong_model_rejected() {
        let p = build_meter_203();
        assert!(matches!(
            MeterReading::decode_integer(103, &p),
            Err(DecodeError::UnsupportedModel { model_id: 103 })
        ));
    }

    #[test]
    fn truncated_is_out_of_bounds() {
        let p = vec![0u16; 30];
        assert!(matches!(
            decode_meter(203, &p),
            Err(DecodeError::OutOfBounds { .. })
        ));
    }
}
