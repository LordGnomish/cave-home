// SPDX-License-Identifier: Apache-2.0
//! What switches a thing on and off, or to a level: Basic, Binary Switch and
//! Multilevel Switch.

use super::state::{Duration, Report, switch_octet};
use super::wire::Body;
use super::{CommandClass, LevelChange, unknown};
use crate::error::ZwaveResult;

/// Basic (0x20): what every device understands somehow.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Basic {
    /// Go to 0 to 99 percent; 0xFF is on. Some devices give other numbers a
    /// meaning of their own.
    Set(u8),
    /// How is it?
    Get,
    /// This is how it is.
    Report(Report<u8>),
}

impl Basic {
    pub(super) fn read(command: u8, body: &mut Body<'_>) -> ZwaveResult<Self> {
        match command {
            0x01 => Ok(Self::Set(body.octet()?)),
            0x02 => Ok(Self::Get),
            0x03 => {
                let said = body.rest().first().copied();
                let report = Report::read_level(body)?;
                // Nothing else is in such a report: one without a meaning is
                // no report.
                match (report.current, said) {
                    (None, Some(level)) => Err(super::out_of_range("basic_value", level)),
                    _ => Ok(Self::Report(report)),
                }
            }
            _ => Err(unknown(CommandClass::Basic, command)),
        }
    }

    pub(super) fn write(&self, frame: &mut Vec<u8>) {
        match self {
            Self::Set(level) => frame.extend([0x01, *level]),
            Self::Get => frame.push(0x02),
            Self::Report(report) => {
                frame.push(0x03);
                report.write_level(frame);
            }
        }
    }
}

/// Binary Switch (0x25): on or off.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum BinarySwitch {
    /// Switch on or off.
    Set {
        /// On?
        on: bool,
        /// How long it may take. `None` writes the form of version 1, which
        /// has no duration.
        duration: Option<Duration>,
    },
    /// Is it on?
    Get,
    /// This is how it is.
    Report(Report<bool>),
}

impl BinarySwitch {
    pub(super) fn read(command: u8, body: &mut Body<'_>) -> ZwaveResult<Self> {
        match command {
            0x01 => Ok(Self::Set {
                on: body.octet()? != 0,
                duration: body.if_any().map(Duration::in_order),
            }),
            0x02 => Ok(Self::Get),
            0x03 => Report::read_switch(body).map(Self::Report),
            _ => Err(unknown(CommandClass::BinarySwitch, command)),
        }
    }

    pub(super) fn write(&self, frame: &mut Vec<u8>) {
        match self {
            Self::Set { on, duration } => {
                frame.extend([0x01, switch_octet(*on)]);
                frame.extend(duration.map(Duration::for_order));
            }
            Self::Get => frame.push(0x02),
            Self::Report(report) => {
                frame.push(0x03);
                report.write_switch(frame);
            }
        }
    }
}

/// Multilevel Switch (0x26): dimmers, and the motors of blinds.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum MultilevelSwitch {
    /// Go to a level.
    Set {
        /// 0 to 99 percent; 0xFF is the level before it was switched off.
        level: u8,
        /// How long it may take. `None` writes the form of version 1, which
        /// has no duration.
        duration: Option<Duration>,
    },
    /// Which level is it?
    Get,
    /// This is the level.
    Report(Report<u8>),
    /// Begin to go up or down.
    StartLevelChange {
        /// Up or down?
        direction: LevelChange,
        /// Begin at this level …
        start_level: u8,
        /// … or not, but where it is now.
        ignore_start_level: bool,
        /// How long all the way from 0 to 99 takes. `None` writes the form of
        /// version 1, which has no duration.
        duration: Option<Duration>,
    },
    /// Stop where it is.
    StopLevelChange,
    /// What does it move?
    SupportedGet,
    /// What its two directions are: 2 down and up, 3 closed and open …
    SupportedReport(u8),
}

impl MultilevelSwitch {
    pub(super) fn read(command: u8, body: &mut Body<'_>) -> ZwaveResult<Self> {
        match command {
            0x01 => Ok(Self::Set {
                level: body.octet()?,
                duration: body.if_any().map(Duration::in_order),
            }),
            0x02 => Ok(Self::Get),
            0x03 => Report::read_level(body).map(Self::Report),
            0x04 => {
                let control = body.octet()?;
                Ok(Self::StartLevelChange {
                    direction: LevelChange::read(control),
                    start_level: body.octet()?,
                    ignore_start_level: control & LevelChange::IGNORE_START != 0,
                    duration: body.if_any().map(Duration::in_order),
                })
            }
            0x05 => Ok(Self::StopLevelChange),
            0x06 => Ok(Self::SupportedGet),
            0x07 => Ok(Self::SupportedReport(body.octet()? & 0x1F)),
            _ => Err(unknown(CommandClass::MultilevelSwitch, command)),
        }
    }

    pub(super) fn write(&self, frame: &mut Vec<u8>) {
        match self {
            Self::Set { level, duration } => {
                frame.extend([0x01, *level]);
                frame.extend(duration.map(Duration::for_order));
            }
            Self::Get => frame.push(0x02),
            Self::Report(report) => {
                frame.push(0x03);
                report.write_level(frame);
            }
            Self::StartLevelChange {
                direction,
                start_level,
                ignore_start_level,
                duration,
            } => {
                frame.extend([0x04, direction.octet(*ignore_start_level), *start_level]);
                frame.extend(duration.map(Duration::for_order));
            }
            Self::StopLevelChange => frame.push(0x05),
            Self::SupportedGet => frame.push(0x06),
            Self::SupportedReport(directions) => frame.extend([0x07, directions & 0x1F]),
        }
    }
}
