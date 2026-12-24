// SPDX-License-Identifier: Apache-2.0
//! Color Switch (0x33): the parts a coloured light is mixed of.

use super::state::Duration;
use super::wire::{Body, mask_of, numbers_of};
use super::{CommandClass, LevelChange, out_of_range, unknown};
use crate::error::ZwaveResult;

/// Color Switch (0x33). The parts: 0 warm white, 1 cold white, 2 red, 3 green,
/// 4 blue, 5 amber, 6 cyan, 7 purple, 8 a number in a list of the device.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ColorSwitch {
    /// Which parts does it have?
    SupportedGet,
    /// It has these parts.
    SupportedReport(Vec<u8>),
    /// How strong is this part?
    Get(u8),
    /// This is how strong a part is.
    Report {
        /// Which part.
        component: u8,
        /// How strong it is, 0 to 255.
        current: u8,
        /// How strong it will be, and when. Only newer devices say that.
        change: Option<(u8, Option<Duration>)>,
    },
    /// Make some parts this strong; the others stay.
    Set {
        /// The parts and how strong they are to be, 31 at most.
        components: Vec<(u8, u8)>,
        /// How long it may take. `None` writes the form of version 1, which
        /// has no duration.
        duration: Option<Duration>,
    },
    /// Begin to make one part stronger or weaker.
    StartLevelChange {
        /// Stronger or weaker?
        direction: LevelChange,
        /// Which part.
        component: u8,
        /// Begin at this strength …
        start_level: u8,
        /// … or not, but at the one it has now.
        ignore_start_level: bool,
        /// How long all the way takes. `None` writes the form before version
        /// 3, which has no duration.
        duration: Option<Duration>,
    },
    /// Leave this part as it is now.
    StopLevelChange(u8),
}

impl ColorSwitch {
    const LAST_COMPONENT: u8 = 8;
    const MOST: usize = 0x1F;

    pub(super) fn read(command: u8, body: &mut Body<'_>) -> ZwaveResult<Self> {
        match command {
            0x01 => Ok(Self::SupportedGet),
            0x02 => Ok(Self::SupportedReport(numbers_of(body.octets(2)?, 0))),
            0x03 => Ok(Self::Get(body.octet()?)),
            0x04 => {
                let component = body.octet()?;
                let current = body.octet()?;
                if component > Self::LAST_COMPONENT {
                    return Err(out_of_range("color_component", component));
                }
                Ok(Self::Report {
                    component,
                    current,
                    change: body
                        .octets(2)
                        .ok()
                        .map(|octets| (octets[0], Duration::in_report(octets[1]))),
                })
            }
            0x05 => {
                let count = usize::from(body.octet()?) & Self::MOST;
                let components = body.octets(count * 2)?;
                Ok(Self::Set {
                    components: components
                        .chunks_exact(2)
                        .map(|pair| (pair[0], pair[1]))
                        .collect(),
                    duration: body.if_any().map(Duration::in_order),
                })
            }
            0x06 => {
                let control = body.octet()?;
                Ok(Self::StartLevelChange {
                    direction: LevelChange::read(control),
                    component: body.octet()?,
                    start_level: body.octet()?,
                    ignore_start_level: control & LevelChange::IGNORE_START != 0,
                    duration: body.if_any().map(Duration::in_order),
                })
            }
            0x07 => Ok(Self::StopLevelChange(body.octet()?)),
            _ => Err(unknown(CommandClass::ColorSwitch, command)),
        }
    }

    pub(super) fn write(&self, frame: &mut Vec<u8>) {
        match self {
            Self::SupportedGet => frame.push(0x01),
            Self::SupportedReport(components) => {
                let mut mask = mask_of(components, 0);
                mask.resize(2, 0);
                frame.push(0x02);
                frame.extend(mask);
            }
            Self::Get(component) => frame.extend([0x03, *component]),
            Self::Report {
                component,
                current,
                change,
            } => {
                frame.extend([0x04, *component, *current]);
                if let Some((target, duration)) = change {
                    let duration = duration.unwrap_or(Duration::Unknown);
                    frame.extend([*target, duration.for_report()]);
                }
            }
            Self::Set {
                components,
                duration,
            } => {
                let place = frame.len() + 1;
                frame.extend([0x05, 0]);
                for (component, strength) in components.iter().take(Self::MOST) {
                    frame[place] += 1;
                    frame.extend([*component, *strength]);
                }
                frame.extend(duration.map(Duration::for_order));
            }
            Self::StartLevelChange {
                direction,
                component,
                start_level,
                ignore_start_level,
                duration,
            } => {
                let control = direction.octet(*ignore_start_level);
                frame.extend([0x06, control, *component, *start_level]);
                frame.extend(duration.map(Duration::for_order));
            }
            Self::StopLevelChange(component) => frame.extend([0x07, *component]),
        }
    }
}
