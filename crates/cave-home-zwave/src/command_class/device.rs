// SPDX-License-Identifier: Apache-2.0
//! What a device says about itself: Configuration, Notification and Battery.

use super::state::switch_octet;
use super::{CommandClass, out_of_range, unknown};
use crate::error::{ZwaveError, ZwaveResult};
use crate::sensor_decode::{self, FixedPoint};
use crate::wire::{Body, mask_of, numbers_of};

/// A number of the settings of a device, in as many octets as the device wants.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Setting {
    /// One octet.
    One(i8),
    /// Two octets.
    Two(i16),
    /// Four octets.
    Four(i32),
}

impl Setting {
    /// The number, with its sign.
    #[must_use]
    pub const fn value(self) -> i32 {
        match self {
            Self::One(value) => value as i32,
            Self::Two(value) => value as i32,
            Self::Four(value) => value,
        }
    }

    fn read(size: u8, body: &mut Body<'_>) -> ZwaveResult<Self> {
        let size = size & 0x07;
        let count = match size {
            1 | 2 | 4 => usize::from(size),
            _ => return Err(ZwaveError::BadValueSize { size }),
        };
        Ok(match *body.octets(count)? {
            [only] => Self::One(i8::from_be_bytes([only])),
            [high, low] => Self::Two(i16::from_be_bytes([high, low])),
            [a, b, c, d] => Self::Four(i32::from_be_bytes([a, b, c, d])),
            _ => return Err(ZwaveError::BadValueSize { size }),
        })
    }

    fn write(self, frame: &mut Vec<u8>) {
        match self {
            Self::One(value) => {
                frame.push(1);
                frame.extend(value.to_be_bytes());
            }
            Self::Two(value) => {
                frame.push(2);
                frame.extend(value.to_be_bytes());
            }
            Self::Four(value) => {
                frame.push(4);
                frame.extend(value.to_be_bytes());
            }
        }
    }
}

/// Configuration (0x70): the settings of a device, each with a number that only
/// its manual explains.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Configuration {
    /// Change a setting.
    Set {
        /// Its number.
        parameter: u8,
        /// What it is to be. `None`: what it was when the device was new.
        value: Option<Setting>,
    },
    /// What is this setting?
    Get(u8),
    /// This is what it is.
    Report {
        /// Its number.
        parameter: u8,
        /// What it is.
        value: Setting,
    },
}

impl Configuration {
    const DEFAULT: u8 = 0x80;

    pub(super) fn read(command: u8, body: &mut Body<'_>) -> ZwaveResult<Self> {
        match command {
            0x04 => {
                let parameter = body.octet()?;
                let size = body.octet()?;
                let value = Setting::read(size, body)?;
                Ok(Self::Set {
                    parameter,
                    value: (size & Self::DEFAULT == 0).then_some(value),
                })
            }
            0x05 => Ok(Self::Get(body.octet()?)),
            0x06 => {
                let parameter = body.octet()?;
                let size = body.octet()?;
                let value = Setting::read(size, body)?;
                Ok(Self::Report { parameter, value })
            }
            _ => Err(unknown(CommandClass::Configuration, command)),
        }
    }

    pub(super) fn write(&self, frame: &mut Vec<u8>) {
        match self {
            Self::Set { parameter, value } => {
                frame.extend([0x04, *parameter]);
                match value {
                    Some(value) => value.write(frame),
                    // The device reads no number then, but wants to see one.
                    None => frame.extend([Self::DEFAULT | 1, 0]),
                }
            }
            Self::Get(parameter) => frame.extend([0x05, *parameter]),
            Self::Report { parameter, value } => {
                frame.extend([0x06, *parameter]);
                value.write(frame);
            }
        }
    }
}

/// Something that has happened, or a state that has changed.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Event {
    /// What it is about: 1 smoke, 5 water, 6 doors and locks, 7 burglars …
    pub notification_type: u8,
    /// Whether the device tells such things of itself: 0xFF yes, 0 no.
    pub status: u8,
    /// What has happened. 0: what was before is over.
    pub event: u8,
    /// What else there is to say, up to 31 octets. With event 0 it is the event
    /// that is over.
    pub parameters: Vec<u8>,
    /// A number that grows with every report.
    pub sequence: Option<u8>,
}

/// Notification (0x71), which was called Alarm once.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Notification {
    /// Which events do you know for this type?
    EventSupportedGet(u8),
    /// It knows these.
    EventSupportedReport {
        /// The type.
        notification_type: u8,
        /// The events. None: it does not know the type.
        events: Vec<u8>,
    },
    /// Has this happened?
    Get {
        /// The number a maker has given it before there were types, or 0.
        alarm_type: u8,
        /// The type; 0xFF is whatever is waiting. Only from version 2 on.
        notification_type: Option<u8>,
        /// The event. Only from version 3 on.
        event: Option<u8>,
    },
    /// This has happened.
    Report {
        /// The number a maker has given it before there were types, or 0.
        alarm_type: u8,
        /// What belongs to that number.
        alarm_level: u8,
        /// What everybody understands, from version 2 on.
        event: Option<Event>,
    },
    /// Tell such things of yourself, or do not.
    Set {
        /// The type.
        notification_type: u8,
        /// Tell them?
        on: bool,
    },
    /// Which types do you know?
    SupportedGet,
    /// It knows these.
    SupportedReport {
        /// Whether it has numbers of its maker as well.
        has_alarm_types: bool,
        /// The types.
        types: Vec<u8>,
    },
}

impl Notification {
    /// The type that asks for whatever is waiting.
    const ANY: u8 = 0xFF;
    const HAS_SEQUENCE: u8 = 0x80;
    const MOST: usize = 0x1F;

    pub(super) fn read(command: u8, body: &mut Body<'_>) -> ZwaveResult<Self> {
        match command {
            0x01 => Ok(Self::EventSupportedGet(body.octet()?)),
            0x02 => {
                let notification_type = body.octet()?;
                let count = usize::from(body.if_any().unwrap_or(0)) & Self::MOST;
                Ok(Self::EventSupportedReport {
                    notification_type,
                    events: numbers_of(body.octets(count)?, 0),
                })
            }
            0x04 => {
                let alarm_type = body.octet()?;
                let notification_type = body.if_any();
                Ok(Self::Get {
                    alarm_type,
                    notification_type,
                    event: body
                        .if_any()
                        .filter(|_| notification_type != Some(Self::ANY)),
                })
            }
            0x05 => {
                let alarm_type = body.octet()?;
                let alarm_level = body.octet()?;
                // A report is of the old form, or has all of the new one.
                let event = match body.octets(5) {
                    Ok(octets) => Some(Self::read_event(octets, body)?),
                    Err(_) => None,
                };
                Ok(Self::Report {
                    alarm_type,
                    alarm_level,
                    event,
                })
            }
            0x06 => Ok(Self::Set {
                notification_type: body.octet()?,
                on: body.octet()? == switch_octet(true),
            }),
            0x07 => Ok(Self::SupportedGet),
            0x08 => {
                let first = body.octet()?;
                let count = usize::from(first) & Self::MOST;
                if count == 0 {
                    return Err(out_of_range("notification_types", first));
                }
                Ok(Self::SupportedReport {
                    has_alarm_types: first & 0x80 != 0,
                    types: numbers_of(body.octets(count)?, 0),
                })
            }
            _ => Err(unknown(CommandClass::Notification, command)),
        }
    }

    /// An event from its five octets and what follows. The first of the five
    /// was the number of a sensor once.
    fn read_event(octets: &[u8], body: &mut Body<'_>) -> ZwaveResult<Event> {
        let form = octets[4];
        let parameters = body.octets(usize::from(form) & Self::MOST)?.to_vec();
        let sequence = match form & Self::HAS_SEQUENCE {
            0 => None,
            _ => Some(body.octet()?),
        };
        Ok(Event {
            status: octets[1],
            notification_type: octets[2],
            event: octets[3],
            parameters,
            sequence,
        })
    }

    pub(super) fn write(&self, frame: &mut Vec<u8>) {
        match self {
            Self::EventSupportedGet(notification_type) => frame.extend([0x01, *notification_type]),
            Self::EventSupportedReport {
                notification_type,
                events,
            } => {
                frame.extend([0x02, *notification_type]);
                write_mask(frame, 0, events);
            }
            Self::Get {
                alarm_type,
                notification_type,
                event,
            } => {
                frame.extend([0x04, *alarm_type]);
                if let Some(notification_type) = notification_type {
                    frame.extend([*notification_type, event.unwrap_or(0)]);
                }
            }
            Self::Report {
                alarm_type,
                alarm_level,
                event,
            } => {
                frame.extend([0x05, *alarm_type, *alarm_level]);
                if let Some(event) = event {
                    frame.extend([0, event.status, event.notification_type, event.event]);
                    let place = frame.len();
                    frame.push(event.sequence.map_or(0, |_| Self::HAS_SEQUENCE));
                    for octet in event.parameters.iter().take(Self::MOST) {
                        frame[place] += 1;
                        frame.push(*octet);
                    }
                    frame.extend(event.sequence);
                }
            }
            Self::Set {
                notification_type,
                on,
            } => frame.extend([0x06, *notification_type, switch_octet(*on)]),
            Self::SupportedGet => frame.push(0x07),
            Self::SupportedReport {
                has_alarm_types,
                types,
            } => {
                frame.push(0x08);
                write_mask(frame, u8::from(*has_alarm_types) << 7, types);
                if types.is_empty() {
                    // At least one octet has to follow.
                    if let Some(count) = frame.last_mut() {
                        *count |= 1;
                    }
                    frame.push(0);
                }
            }
        }
    }
}

/// The bits for `numbers` behind their count, which shares its octet with
/// `first`.
fn write_mask(frame: &mut Vec<u8>, first: u8, numbers: &[u8]) {
    let place = frame.len();
    frame.push(first);
    if !numbers.is_empty() {
        for octet in mask_of(numbers, 0).into_iter().take(Notification::MOST) {
            frame[place] += 1;
            frame.push(octet);
        }
    }
}

/// What a battery is doing.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Charging {
    /// It is used.
    Discharging,
    /// It is being charged.
    Charging,
    /// It is full and kept so.
    Maintaining,
    /// The fourth number, which has no meaning.
    Reserved,
}

/// Whether a battery has to be changed or charged.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Replace {
    /// No.
    No,
    /// Soon.
    Soon,
    /// Now.
    Now,
}

/// How a battery is, from version 2 on.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Condition([u8; 2]);

impl Condition {
    const fn is(self, place: usize, bit: u8) -> bool {
        self.0[place] & bit != 0
    }

    /// What it is doing.
    #[must_use]
    pub const fn charging(self) -> Charging {
        match self.0[0] >> 6 {
            0 => Charging::Discharging,
            1 => Charging::Charging,
            2 => Charging::Maintaining,
            _ => Charging::Reserved,
        }
    }

    /// Whether it can be charged.
    #[must_use]
    pub const fn rechargeable(self) -> bool {
        self.is(0, 0x20)
    }

    /// Whether the device has mains power as well.
    #[must_use]
    pub const fn backup(self) -> bool {
        self.is(0, 0x10)
    }

    /// Whether it is too hot.
    #[must_use]
    pub const fn overheating(self) -> bool {
        self.is(0, 0x08)
    }

    /// Whether its fluid is low.
    #[must_use]
    pub const fn low_fluid(self) -> bool {
        self.is(0, 0x04)
    }

    /// Whether it has to be changed or charged.
    #[must_use]
    pub const fn replace(self) -> Replace {
        match self.0[0] & 0x03 {
            0 => Replace::No,
            1 => Replace::Soon,
            _ => Replace::Now,
        }
    }

    /// Whether it is not in the device; the level says nothing then.
    #[must_use]
    pub const fn disconnected(self) -> bool {
        self.is(1, 0x01)
    }

    /// Whether it is too cold.
    #[must_use]
    pub const fn low_temperature(self) -> bool {
        self.is(1, 0x02)
    }
}

/// The level that says that a battery is nearly empty.
pub const BATTERY_LOW: u8 = 0xFF;

/// Battery (0x80).
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Battery {
    /// How full is it?
    Get,
    /// This is how full it is.
    Report {
        /// 0 to 100 percent, or [`BATTERY_LOW`].
        level: u8,
        /// What else there is to say, from version 2 on.
        condition: Option<Condition>,
    },
    /// How well is it?
    HealthGet,
    /// This is how well it is.
    HealthReport {
        /// How much it holds of what it held when it was new, in percent.
        capacity: Option<u8>,
        /// How warm it is.
        temperature: Option<FixedPoint>,
    },
}

impl Battery {
    /// For a capacity that is not known.
    const NO_CAPACITY: u8 = 0xFF;

    pub(super) fn read(command: u8, body: &mut Body<'_>) -> ZwaveResult<Self> {
        match command {
            0x02 => Ok(Self::Get),
            0x03 => match body.octet()? {
                level @ (0..=100 | BATTERY_LOW) => Ok(Self::Report {
                    level,
                    condition: body
                        .octets(2)
                        .ok()
                        .map(|octets| Condition([octets[0], octets[1]])),
                }),
                level => Err(out_of_range("battery_level", level)),
            },
            0x04 => Ok(Self::HealthGet),
            0x05 => {
                let capacity = body.octet()?;
                Ok(Self::HealthReport {
                    capacity: (capacity != Self::NO_CAPACITY).then_some(capacity),
                    temperature: match body.some()?[0] {
                        0 => None,
                        _ => Some(sensor_decode::decode(body.rest())?),
                    },
                })
            }
            _ => Err(unknown(CommandClass::Battery, command)),
        }
    }

    pub(super) fn write(&self, frame: &mut Vec<u8>) {
        match self {
            Self::Get => frame.push(0x02),
            Self::Report { level, condition } => {
                frame.extend([0x03, *level]);
                frame.extend(condition.iter().flat_map(|condition| condition.0));
            }
            Self::HealthGet => frame.push(0x04),
            Self::HealthReport {
                capacity,
                temperature,
            } => {
                frame.extend([0x05, capacity.unwrap_or(Self::NO_CAPACITY)]);
                match temperature {
                    Some(temperature) => temperature.write(frame),
                    None => frame.push(0),
                }
            }
        }
    }
}
