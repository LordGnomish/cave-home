// SPDX-License-Identifier: Apache-2.0
//! Meter (0x32): what has been used, and what is used now.

use super::{CommandClass, unknown};
use crate::error::ZwaveResult;
use crate::sensor_decode::{self, FixedPoint};
use crate::wire::{Body, mask_of, numbers_of};

/// Which way what is measured flows.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Rate {
    /// The meter does not say.
    Unspecified,
    /// Used by the home.
    Consumed,
    /// Made by the home, by solar panels for example.
    Produced,
    /// The fourth number, which has no meaning.
    Reserved,
}

impl Rate {
    const fn read(bits: u8) -> Self {
        match bits & 0x03 {
            0 => Self::Unspecified,
            1 => Self::Consumed,
            2 => Self::Produced,
            _ => Self::Reserved,
        }
    }
}

/// One number of a meter.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct MeterReading {
    /// What is measured: 1 electricity, 2 gas, 3 water, 4 heating, 5 cooling.
    pub meter_type: u8,
    /// Which way it flows.
    pub rate: Rate,
    /// The unit, 0 to 262. For electricity: 0 kWh, 1 kVAh, 2 W, 3 pulses, 4 V,
    /// 5 A, 6 the power factor, 7 kVar, 8 kVarh.
    pub scale: u16,
    /// The number. Its own scale is only a part of [`Self::scale`].
    pub value: FixedPoint,
}

/// Units from here on are written with an octet more.
const LONG_SCALE: u16 = 7;

/// A unit in its two parts: three bits, and an octet if they are all set.
fn parts(scale: u16) -> (u8, Option<u8>) {
    match u8::try_from(scale) {
        Ok(short @ 0..=6) => (short, None),
        _ => (7, Some(u8::try_from(scale - LONG_SCALE).unwrap_or(u8::MAX))),
    }
}

impl MeterReading {
    /// The reading, but for the second part of its unit, which stands behind
    /// everything else.
    fn read(body: &mut Body<'_>) -> ZwaveResult<Self> {
        let first = body.octet()?;
        let value = sensor_decode::decode(body.rest())?;
        body.octets(1 + usize::from(value.size()))?;
        Ok(Self {
            meter_type: first & 0x1F,
            rate: Rate::read(first >> 5),
            scale: u16::from(first >> 7 << 2 | value.scale()),
            value,
        })
    }

    fn read_long_scale(&mut self, body: &mut Body<'_>) -> ZwaveResult<()> {
        if self.scale == LONG_SCALE {
            self.scale += u16::from(body.octet()?);
        }
        Ok(())
    }

    fn write(&self, frame: &mut Vec<u8>) {
        let (short, _) = parts(self.scale);
        frame.push((self.meter_type & 0x1F) | (self.rate as u8) << 5 | short >> 2 << 7);
        self.value.in_scale(short).write(frame);
    }
}

/// What the meter said before.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Before {
    /// How many seconds ago. `None`: it does not know.
    pub seconds: Option<u16>,
    /// The number then.
    pub value: Option<FixedPoint>,
}

/// Meter (0x32).
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Meter {
    /// What do you measure? With a direction and a unit from version 2 on.
    Get(Option<(Rate, u16)>),
    /// This is what it measures.
    Report {
        /// The number now.
        reading: MeterReading,
        /// The one before, from version 2 on.
        before: Option<Before>,
    },
    /// What can you measure?
    SupportedGet,
    /// It can measure this.
    SupportedReport {
        /// What is measured, as in [`MeterReading::meter_type`].
        meter_type: u8,
        /// Whether it can be set back to zero.
        can_reset: bool,
        /// The units it knows.
        scales: Vec<u8>,
        /// The directions it knows. None means that it does not say.
        rates: Vec<Rate>,
    },
    /// Begin again: with everything, or one unit from this number on.
    Reset(Option<MeterReading>),
}

impl Meter {
    /// For a time that is not known.
    const NO_TIME: u16 = 0xFFFF;

    pub(super) fn read(command: u8, body: &mut Body<'_>) -> ZwaveResult<Self> {
        match command {
            0x01 => {
                let Some(what) = body.if_any() else {
                    return Ok(Self::Get(None));
                };
                let mut scale = u16::from(what >> 3 & 0x07);
                if scale == LONG_SCALE {
                    scale += u16::from(body.octet()?);
                }
                Ok(Self::Get(Some((Rate::read(what >> 6), scale))))
            }
            0x02 => {
                let mut reading = MeterReading::read(body)?;
                let before = body
                    .octets(2)
                    .ok()
                    .map(|octets| u16::from_be_bytes([octets[0], octets[1]]))
                    .map(|seconds| Before {
                        seconds: (seconds != Self::NO_TIME).then_some(seconds),
                        value: if seconds == 0 {
                            None
                        } else {
                            let size = usize::from(reading.value.size());
                            let octets = body.octets(size).ok();
                            octets.map(|octets| reading.value.like(octets))
                        },
                    });
                reading.read_long_scale(body)?;
                Ok(Self::Report { reading, before })
            }
            0x03 => Ok(Self::SupportedGet),
            0x04 => {
                let first = body.octet()?;
                let short = body.octet()?;
                let mut scales = numbers_of(&[short & 0x7F], 0);
                if short & 0x80 != 0 {
                    let count = usize::from(body.octet()?);
                    // Bit 7 of the first octet is taken, so 7 is the next.
                    scales.extend(numbers_of(body.octets(count)?, 7));
                }
                Ok(Self::SupportedReport {
                    meter_type: first & 0x1F,
                    can_reset: first & 0x80 != 0,
                    scales,
                    rates: numbers_of(&[first >> 5 & 0x03], 1)
                        .into_iter()
                        .map(Rate::read)
                        .collect(),
                })
            }
            0x05 if body.rest().is_empty() => Ok(Self::Reset(None)),
            0x05 => {
                let mut reading = MeterReading::read(body)?;
                reading.read_long_scale(body)?;
                Ok(Self::Reset(Some(reading)))
            }
            _ => Err(unknown(CommandClass::Meter, command)),
        }
    }

    pub(super) fn write(&self, frame: &mut Vec<u8>) {
        match self {
            Self::Get(what) => {
                frame.push(0x01);
                if let Some((rate, scale)) = what {
                    let (short, long) = parts(*scale);
                    frame.push((*rate as u8) << 6 | short << 3);
                    frame.extend(long);
                }
            }
            Self::Report { reading, before } => {
                frame.push(0x02);
                reading.write(frame);
                let (_, long) = parts(reading.scale);
                if let Some(before) = before {
                    let seconds = before.seconds.unwrap_or(Self::NO_TIME);
                    frame.extend(seconds.to_be_bytes());
                    if let Some(value) = before.value.filter(|_| seconds != 0) {
                        frame.extend(value.number());
                    }
                }
                frame.extend(long);
            }
            Self::SupportedGet => frame.push(0x03),
            Self::SupportedReport {
                meter_type,
                can_reset,
                scales,
                rates,
            } => {
                let directions = rates.iter().fold(0, |bits, rate| bits | *rate as u8) << 5;
                let first = (meter_type & 0x1F) | directions | u8::from(*can_reset) << 7;
                let (short, long): (Vec<_>, Vec<_>) = scales.iter().partition(|scale| **scale < 7);
                frame.extend([0x04, first, mask_of(&short, 0)[0]]);
                if !long.is_empty() {
                    let place = frame.len() - 1;
                    frame[place] |= 0x80;
                    let long = mask_of(&long, 7);
                    frame.extend(u8::try_from(long.len()));
                    frame.extend(long);
                }
            }
            Self::Reset(reading) => {
                frame.push(0x05);
                if let Some(reading) = reading {
                    reading.write(frame);
                    frame.extend(parts(reading.scale).1);
                }
            }
        }
    }
}
