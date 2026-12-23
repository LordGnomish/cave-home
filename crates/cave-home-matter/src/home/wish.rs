// SPDX-License-Identifier: Apache-2.0
//! What somebody wants of a device, and what the device is told for it, as Home
//! Assistant does it (`components/matter/{light,switch,cover,lock,climate}.py`,
//! release 2026.5.2).

use super::picture::{COMMANDS, FEATURES, Picture};
use crate::im::{Attribute, Command, nothing};
use crate::tlv::Value;
use cave_home_hub::{Command as Asked, ControlError};
use std::num::NonZeroU8;

/// What a device can be asked for. The services of the home know on, off and a
/// brightness; the rest is here until they know it as well.
#[derive(Debug, Clone, PartialEq)]
pub enum Wish {
    On {
        /// How bright, from 1 to 255, or as the device likes.
        brightness: Option<NonZeroU8>,
        color: Option<Color>,
    },
    Off,
    /// A blind, a curtain or a shutter.
    Open,
    Close,
    Stop,
    /// How far it is open, from 0 to 100.
    Position(u8),
    Tilt(u8),
    Lock,
    Unlock,
    /// Unlock a door and pull its latch.
    OpenDoor,
    /// In degrees Celsius.
    Temperature(f64),
    /// `off`, `heat`, `cool` or `heat_cool`.
    Mode(String),
}

/// A colour, in one of the three ways a lamp can understand it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Color {
    /// The hue from 0 to 360, and the saturation from 0 to 100.
    Hs(f64, f64),
    /// A place in the CIE 1931 diagram, each number from 0 to 1.
    Xy(f64, f64),
    /// White, in Kelvin.
    Kelvin(u32),
}

impl From<Asked> for Wish {
    fn from(asked: Asked) -> Self {
        match asked {
            Asked::TurnOn { brightness } => Self::On {
                brightness,
                color: None,
            },
            Asked::TurnOff => Self::Off,
        }
    }
}

/// What an entity can be asked for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Way {
    Light,
    Switch,
    Cover,
    Lock,
    Climate,
}

/// One thing to tell a device.
#[derive(Debug, Clone, PartialEq)]
pub enum Tell {
    Do(Command, Value),
    /// The same for something that may not be held back.
    DoAtOnce(Command, Value),
    Set(Attribute, Value),
}

const ON_OFF: u32 = 0x06;
const LEVEL: u32 = 0x08;
const COLOR: u32 = 0x300;
const DOOR_LOCK: u32 = 0x101;
const COVERING: u32 = 0x102;
const THERMOSTAT: u32 = 0x201;

/// The feature of a lock that can pull the latch as well.
const CAN_UNBOLT: u32 = 0x1000;

/// The highest number for a white there is (3.2.7.8 of the application
/// clusters).
const MOST_MIREDS: u32 = 65_279;

/// `value`, which is between two whole numbers of the type `N`, rounded as
/// Python does it: from the middle to the even neighbour.
pub fn rounded<N: TryFrom<i64> + Default>(value: f64) -> N {
    let text = format!("{:.0}", value.round_ties_even());
    let whole = text.parse::<i64>().ok();
    whole
        .and_then(|whole| N::try_from(whole).ok())
        .unwrap_or_default()
}

/// The lowest and the highest level of a lamp.
pub fn levels(picture: &Picture, endpoint: u16) -> (f64, f64) {
    let level = |attribute, else_: u8| {
        let known = picture.number::<u8>(endpoint, LEVEL, attribute);
        f64::from(known.filter(|level| *level != 0).unwrap_or(else_))
    };
    (level(2, 1), level(3, 254))
}

fn numbers(numbers: impl IntoIterator<Item = Value>) -> Value {
    Value::structure((0..).zip(numbers.into_iter().map(Some)))
}

/// What to tell the device for `wish`, for the entity `way` of `endpoint`.
///
/// # Errors
/// It has no such function.
pub fn tell(
    picture: &Picture,
    endpoint: u16,
    way: Way,
    wish: &Wish,
) -> Result<Vec<Tell>, ControlError> {
    let command = |cluster, command| Command {
        endpoint,
        cluster,
        command,
    };
    let switch = |is_on: bool| Tell::Do(command(ON_OFF, u32::from(is_on)), nothing());
    let cannot = || ControlError::NotSupported;
    Ok(match (way, wish) {
        (Way::Switch, Wish::On { color: None, .. }) => vec![switch(true)],
        (Way::Switch | Way::Light, Wish::Off) => vec![switch(false)],
        (Way::Light, Wish::On { brightness, color }) => {
            // First what it looks like, so that it does not go on as it was.
            let mut all = Vec::new();
            if let Some(color) = color {
                all.push(paint(picture, endpoint, *color)?);
            }
            let can_dim = picture.get(endpoint, LEVEL, 0).is_some()
                && picture.kinds(endpoint) != [super::kinds::ON_OFF_LIGHT];
            match brightness {
                Some(brightness) if can_dim => {
                    let (least, most) = levels(picture, endpoint);
                    let part = f64::from(brightness.get()) / 255.0;
                    let level: u8 = rounded(part.mul_add(most - least, least));
                    let fields = [Value::from(level), 0_u16.into(), 0_u8.into(), 0_u8.into()];
                    all.push(Tell::Do(command(LEVEL, 4), numbers(fields)));
                }
                _ => all.push(switch(true)),
            }
            all
        }
        (Way::Cover, wish) => {
            let accepted = picture.get(endpoint, COVERING, COMMANDS);
            let accepted = accepted.and_then(Value::items).unwrap_or_default();
            let can = |number: u32| accepted.contains(&Value::from(number));
            // The home says how far it is open, the device how far it is closed.
            let closed = |open: u8| numbers([Value::from(u16::from(100 - open.min(100)) * 100)]);
            let (number, fields) = match wish {
                Wish::Open => (0, nothing()),
                Wish::Close => (1, nothing()),
                Wish::Stop => (2, nothing()),
                Wish::Position(open) if can(5) => (5, closed(*open)),
                Wish::Tilt(open) if can(8) => (8, closed(*open)),
                _ => return Err(cannot()),
            };
            vec![Tell::Do(command(COVERING, number), fields)]
        }
        (Way::Lock, wish) => {
            let features = picture.number(endpoint, DOOR_LOCK, FEATURES).unwrap_or(0);
            let has_latch = features & CAN_UNBOLT != 0;
            let number = match wish {
                Wish::Lock => 0,
                Wish::Unlock if has_latch => 0x27,
                Wish::Unlock => 1,
                Wish::OpenDoor if has_latch => 1,
                _ => return Err(cannot()),
            };
            vec![Tell::DoAtOnce(command(DOOR_LOCK, number), nothing())]
        }
        (Way::Climate, wish) => vec![warm(picture, endpoint, wish)?],
        _ => return Err(cannot()),
    })
}

/// Give a lamp a colour, if it can have it in this way.
fn paint(picture: &Picture, endpoint: u16, color: Color) -> Result<Tell, ControlError> {
    let can: u16 = picture.number(endpoint, COLOR, 0x400A).unwrap_or(0);
    // At once, and also while the lamp is off.
    let rest = [Value::from(0_u16), 1_u8.into(), 1_u8.into()];
    let point = |part: f64| {
        Value::from(rounded::<u16>(
            (part * 65_536.0).trunc().clamp(0.0, 65_279.0),
        ))
    };
    let (bit, number, fields) = match color {
        Color::Hs(hue, saturation) => {
            let hue = rounded::<u8>((hue / 360.0 * 254.0).trunc().clamp(0.0, 254.0));
            let saturation = (saturation / 100.0 * 254.0).trunc().clamp(0.0, 254.0);
            let fields = vec![Value::from(hue), rounded::<u8>(saturation).into()];
            (0x01, 6, fields)
        }
        Color::Xy(x, y) => (0x08, 7, vec![point(x), point(y)]),
        Color::Kelvin(kelvin) => {
            let mireds = (1_000_000 / kelvin.max(1)).min(MOST_MIREDS);
            (0x10, 10, vec![Value::from(mireds)])
        }
    };
    if can & bit == 0 {
        return Err(ControlError::NotSupported);
    }
    let command = Command {
        endpoint,
        cluster: COLOR,
        command: number,
    };
    let fields = fields.into_iter().chain(rest);
    Ok(Tell::Do(command, numbers(fields)))
}

/// The modes of a thermostat, by their numbers (4.3.7.10 of the application
/// clusters) and names, and the features they need.
pub const MODES: [(u8, &str, u32); 4] = [
    (0, "off", 0),
    (4, "heat", 0x01),
    (3, "cool", 0x02),
    (1, "heat_cool", 0x20),
];

fn warm(picture: &Picture, endpoint: u16, wish: &Wish) -> Result<Tell, ControlError> {
    let at = |attribute| Attribute {
        endpoint,
        cluster: THERMOSTAT,
        attribute,
    };
    match wish {
        Wish::Temperature(degrees) if (-50.0..=100.0).contains(degrees) => {
            let is_cooling = picture.number(endpoint, THERMOSTAT, 0x1C) == Some(3_u8);
            let setpoint = at(if is_cooling { 0x11 } else { 0x12 });
            if picture
                .get(endpoint, THERMOSTAT, setpoint.attribute)
                .is_none()
            {
                return Err(ControlError::NotSupported);
            }
            Ok(Tell::Set(setpoint, Value::Signed(rounded(degrees * 100.0))))
        }
        Wish::Mode(name) => {
            let features: u32 = picture
                .number(endpoint, THERMOSTAT, FEATURES)
                .unwrap_or_default();
            let mode = MODES.iter().find(|(_, known, _)| known == name);
            let mode = mode.filter(|(_, _, needs)| features & needs == *needs);
            let (number, ..) = mode.ok_or(ControlError::NotSupported)?;
            Ok(Tell::Set(at(0x1C), Value::from(*number)))
        }
        _ => Err(ControlError::NotSupported),
    }
}
