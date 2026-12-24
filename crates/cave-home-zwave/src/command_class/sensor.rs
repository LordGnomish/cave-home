// SPDX-License-Identifier: Apache-2.0
//! What a device measures: Binary Sensor and Multilevel Sensor.

use super::state::switch_octet;
use super::wire::{Body, mask_of, numbers_of};
use super::{CommandClass, out_of_range, unknown};
use crate::error::ZwaveResult;
use crate::sensor_decode::{self, FixedPoint};

/// Binary Sensor (0x30): yes or no.
///
/// Newer devices say the same with [`Notification`](super::Notification). The
/// kinds: 1 general, 2 smoke, 3 CO,
/// 4 CO2, 5 heat, 6 water, 7 frost, 8 opened by force, 9 other, 10 door or
/// window, 11 tilt, 12 movement, 13 broken glass; 0xFF is any.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum BinarySensor {
    /// Which kinds does it have?
    SupportedGet,
    /// How is it? With a kind only from version 2 on.
    Get(Option<u8>),
    /// This is how it is.
    Report {
        /// Yes?
        on: bool,
        /// The kind, from version 2 on.
        sensor_type: Option<u8>,
    },
    /// It has these kinds.
    SupportedReport(Vec<u8>),
}

impl BinarySensor {
    pub(super) fn read(command: u8, body: &mut Body<'_>) -> ZwaveResult<Self> {
        match command {
            0x01 => Ok(Self::SupportedGet),
            0x02 => Ok(Self::Get(body.if_any())),
            0x03 => {
                let on = body.octet()? == switch_octet(true);
                match body.if_any() {
                    Some(kind @ (0 | 14..=0xFE)) => Err(out_of_range("sensor_type", kind)),
                    sensor_type => Ok(Self::Report { on, sensor_type }),
                }
            }
            0x04 => {
                let mut kinds = numbers_of(body.some()?, 0);
                // There is no kind 0.
                kinds.retain(|kind| *kind != 0);
                Ok(Self::SupportedReport(kinds))
            }
            _ => Err(unknown(CommandClass::BinarySensor, command)),
        }
    }

    pub(super) fn write(&self, frame: &mut Vec<u8>) {
        match self {
            Self::SupportedGet => frame.push(0x01),
            Self::Get(sensor_type) => {
                frame.push(0x02);
                frame.extend(sensor_type);
            }
            Self::Report { on, sensor_type } => {
                frame.extend([0x03, switch_octet(*on)]);
                frame.extend(sensor_type);
            }
            Self::SupportedReport(kinds) => {
                frame.push(0x04);
                frame.extend(mask_of(kinds, 0));
            }
        }
    }
}

/// Multilevel Sensor (0x31): numbers, each with a kind (1 temperature of the
/// air, 3 brightness, 4 power, 5 humidity …) and a scale of that kind.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum MultilevelSensor {
    /// Which kinds does it have?
    SupportedGet,
    /// It has these kinds.
    SupportedReport(Vec<u8>),
    /// Which scales does it know for this kind?
    ScaleGet(u8),
    /// It knows these scales for a kind.
    ScaleReport {
        /// The kind.
        sensor_type: u8,
        /// The scales, 0 to 3.
        scales: Vec<u8>,
    },
    /// What do you measure? With a kind and a scale from version 5 on.
    Get(Option<(u8, u8)>),
    /// This is what it measures.
    Report {
        /// The kind.
        sensor_type: u8,
        /// The number and its scale.
        reading: FixedPoint,
    },
}

impl MultilevelSensor {
    pub(super) fn read(command: u8, body: &mut Body<'_>) -> ZwaveResult<Self> {
        match command {
            0x01 => Ok(Self::SupportedGet),
            0x02 => Ok(Self::SupportedReport(numbers_of(body.some()?, 1))),
            0x03 => Ok(Self::ScaleGet(body.octet()?)),
            0x04 => Ok(Self::Get(
                body.octets(2)
                    .ok()
                    .map(|octets| (octets[0], octets[1] >> 3 & 0x03)),
            )),
            0x05 => Ok(Self::Report {
                sensor_type: body.octet()?,
                reading: sensor_decode::decode(body.rest())?,
            }),
            0x06 => Ok(Self::ScaleReport {
                sensor_type: body.octet()?,
                scales: numbers_of(&[body.octet()? & 0x0F], 0),
            }),
            _ => Err(unknown(CommandClass::MultilevelSensor, command)),
        }
    }

    pub(super) fn write(&self, frame: &mut Vec<u8>) {
        match self {
            Self::SupportedGet => frame.push(0x01),
            Self::SupportedReport(kinds) => {
                frame.push(0x02);
                frame.extend(mask_of(kinds, 1));
            }
            Self::ScaleGet(sensor_type) => frame.extend([0x03, *sensor_type]),
            Self::ScaleReport {
                sensor_type,
                scales,
            } => frame.extend([0x06, *sensor_type, mask_of(scales, 0)[0] & 0x0F]),
            Self::Get(which) => {
                frame.push(0x04);
                if let Some((sensor_type, scale)) = which {
                    frame.extend([*sensor_type, (scale & 0x03) << 3]);
                }
            }
            Self::Report {
                sensor_type,
                reading,
            } => {
                frame.extend([0x05, *sensor_type]);
                reading.write(frame);
            }
        }
    }
}
