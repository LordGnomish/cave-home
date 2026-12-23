// SPDX-License-Identifier: Apache-2.0
//! `SunSpec` battery models: 124 (basic storage controls), 802 (battery bank)
//! and 713 (storage capacity). The places of the values are those of
//! <https://github.com/sunspec/models>:
//! ```text
//!                      124              802              713
//!  state of charge      6 (SF @ 20)      9 (SF @ 54)      2 (SF @ 6)
//!  charge status        9               14                -
//!  power                -               45 (SF @ 61)      -
//!  state of the bank    -               20                4
//! ```

use crate::fault::DecodeError;
use crate::point;
use crate::scale::ScaleFactor;

/// What a battery does (`ChaSt` of the models 124 and 802).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChargeState {
    Off,
    Empty,
    Discharging,
    Charging,
    Full,
    Holding,
    Testing,
}

impl ChargeState {
    /// The state for the register value, `None` if there is none.
    #[must_use]
    pub const fn from_register(raw: u16) -> Option<Self> {
        Some(match raw {
            1 => Self::Off,
            2 => Self::Empty,
            3 => Self::Discharging,
            4 => Self::Charging,
            5 => Self::Full,
            6 => Self::Holding,
            7 => Self::Testing,
            _ => return None,
        })
    }
}

/// What a battery says about itself. `None` is what it does not say.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct BatteryReading {
    pub charge_percent: Option<f64>,
    /// In watts. Above 0 it gives, below 0 it is charged.
    pub power_w: Option<f64>,
    pub state: Option<ChargeState>,
    pub has_fault: Option<bool>,
}

/// The state of a battery bank of model 802 that has a fault.
const BANK_FAULT: u16 = 99;
/// The state of a storage of model 713 that has an error.
const STORAGE_ERROR: u16 = 2;

/// Decode a battery model (124, 713 or 802).
///
/// # Errors
/// [`DecodeError::UnsupportedModel`] for another model, and
/// [`DecodeError::OutOfBounds`] if the payload is too short.
pub fn decode_battery(model_id: u16, payload: &[u16]) -> Result<BatteryReading, DecodeError> {
    let scaled = |value: usize, scale: usize| -> Result<Option<f64>, DecodeError> {
        let scale =
            point::sunssf(payload, scale)?.map_or_else(ScaleFactor::unity, ScaleFactor::new);
        Ok(point::uint16(payload, value)?.map(|raw| scale.apply_u16(raw)))
    };
    let state = |offset| -> Result<Option<ChargeState>, DecodeError> {
        Ok(point::uint16(payload, offset)?.and_then(ChargeState::from_register))
    };
    match model_id {
        124 => Ok(BatteryReading {
            charge_percent: scaled(6, 20)?,
            state: state(9)?,
            ..BatteryReading::default()
        }),
        713 => Ok(BatteryReading {
            charge_percent: scaled(2, 6)?,
            has_fault: point::uint16(payload, 4)?.map(|state| state == STORAGE_ERROR),
            ..BatteryReading::default()
        }),
        802 => {
            let state = state(14)?;
            let scale =
                point::sunssf(payload, 61)?.map_or_else(ScaleFactor::unity, ScaleFactor::new);
            let power = point::int16(payload, 45)?.map(|raw| scale.apply_i16(raw).abs());
            Ok(BatteryReading {
                charge_percent: scaled(9, 54)?,
                power_w: power.and_then(|power| flow(state, power)),
                state,
                has_fault: point::uint16(payload, 20)?.map(|state| state == BANK_FAULT),
            })
        }
        _ => Err(DecodeError::UnsupportedModel { model_id }),
    }
}

/// `power` with the sign of its direction. The model says of its power that it
/// flows to or from the bank, and not which of the two is above 0, so what the
/// bank says that it does decides.
fn flow(state: Option<ChargeState>, power: f64) -> Option<f64> {
    match state {
        Some(ChargeState::Discharging) => Some(power),
        Some(ChargeState::Charging) => Some(-power),
        Some(ChargeState::Off | ChargeState::Empty | ChargeState::Full | ChargeState::Holding) => {
            Some(0.0)
        }
        Some(ChargeState::Testing) | None => (power == 0.0).then_some(0.0),
    }
}
