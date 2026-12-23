// SPDX-License-Identifier: Apache-2.0
//! What somebody wants of a device, and what the device is told for it, as Home
//! Assistant does it (`components/matter/{light,switch,cover,lock,climate}.py`,
//! release 2026.5.2).

use super::picture::{BASIC, COMMANDS, FEATURES, Picture};
use crate::im::{Attribute, Command, nothing};
use crate::tlv::Value;
use cave_home_hub::command::{Color, Cover, TurnOn};
use cave_home_hub::{Command as Asked, ControlError};
use std::time::Duration;

/// What a device can be asked for: what the home knows to ask, and the rest of
/// it until the home knows that as well.
#[derive(Debug, Clone, PartialEq)]
pub enum Wish {
    /// Of a lamp, a plug or a blind.
    Home(Asked),
    Lock,
    Unlock,
    /// Unlock a door and pull its latch.
    OpenDoor,
    /// In degrees Celsius.
    Temperature(f64),
    /// `off`, `heat`, `cool` or `heat_cool`.
    Mode(String),
}

impl From<Asked> for Wish {
    fn from(asked: Asked) -> Self {
        Self::Home(asked)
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

/// Lamps that do not get to the end when they are given time: the numbers of
/// the maker and the product, and the versions of the hardware and the
/// software (`TRANSITION_BLOCKLIST` in `light.py`).
const HAVE_NO_TIME: [(u16, u16, &str, &str); 18] = [
    (4107, 8475, "v1.0", "v1.0"),
    (4107, 8550, "v1.0", "v1.0"),
    (4107, 8551, "v1.0", "v1.0"),
    (4107, 8571, "v1.0", "v1.0"),
    (4107, 8656, "v1.0", "v1.0"),
    (4448, 36866, "V1", "V1.0.0.5"),
    (4456, 1011, "1.0.0", "2.00.00"),
    (4488, 260, "1.0", "1.0.0"),
    (4488, 514, "1.0", "1.0.0"),
    (4921, 42, "1.0", "1.01.060"),
    (4921, 43, "1.0", "1.01.060"),
    (4999, 24875, "1.0", "27.0"),
    (4999, 25057, "1.0", "27.0"),
    (5009, 514, "1.0", "1.0.0"),
    (5010, 769, "3.0", "1.0.0"),
    (5130, 544, "v0.4", "6.7.196e9d4e08-14"),
    (5127, 4232, "ver_0.1", "v1.00.51"),
    (5245, 1412, "1.0", "1.0.21"),
];

/// Whether a lamp can be given time to change.
pub fn has_time(picture: &Picture, endpoint: u16) -> bool {
    if picture.is_bridged(picture.whole(endpoint)) {
        return true;
    }
    let number = |attribute| picture.number::<u16>(0, BASIC, attribute);
    let line = |attribute| picture.line(0, BASIC, attribute);
    let (maker, product, hardware, software) = (number(2), number(4), line(8), line(10));
    !HAVE_NO_TIME.iter().any(|known| {
        (maker, product) == (Some(known.0), Some(known.1))
            && hardware.as_deref() == Some(known.2)
            && software.as_deref() == Some(known.3)
    })
}

/// In tenths of a second, as a lamp counts.
fn tenths(time: Duration) -> Value {
    Value::from(u16::try_from(time.as_millis() / 100).unwrap_or(u16::MAX))
}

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
        (Way::Switch, Wish::Home(Asked::TurnOn(_))) => vec![switch(true)],
        (Way::Switch | Way::Light, Wish::Home(Asked::TurnOff(_))) => vec![switch(false)],
        (Way::Light, Wish::Home(Asked::TurnOn(on))) => light(picture, endpoint, on)?,
        (Way::Cover, Wish::Home(Asked::Cover(cover))) => {
            let accepted = picture.get(endpoint, COVERING, COMMANDS);
            let accepted = accepted.and_then(Value::items).unwrap_or_default();
            let can = |number: u32| accepted.contains(&Value::from(number));
            // The home says how far it is open, the device how far it is closed.
            let closed = |open: u8| numbers([Value::from(u16::from(100 - open) * 100)]);
            let (number, fields) = match cover {
                Cover::Open => (0, nothing()),
                Cover::Close => (1, nothing()),
                Cover::Stop => (2, nothing()),
                Cover::Position(open) if can(5) => (5, closed(open.get())),
                Cover::TiltPosition(open) if can(8) => (8, closed(open.get())),
                Cover::Position(_)
                | Cover::TiltPosition(_)
                | Cover::OpenTilt
                | Cover::CloseTilt
                | Cover::StopTilt => return Err(cannot()),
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

fn light(picture: &Picture, endpoint: u16, on: &TurnOn) -> Result<Vec<Tell>, ControlError> {
    let time = on.transition.filter(|_| has_time(picture, endpoint));
    let time = tenths(time.unwrap_or_default());
    let command = |cluster, command| Command {
        endpoint,
        cluster,
        command,
    };
    let mut all = Vec::new();
    // First what it looks like, so that it does not go on as it was.
    if let Some(color) = on.color {
        all.push(paint(picture, endpoint, color, time.clone())?);
    }
    let can_dim = picture.get(endpoint, LEVEL, 0).is_some()
        && picture.kinds(endpoint) != [super::kinds::ON_OFF_LIGHT];
    if let Some(brightness) = on.brightness.filter(|_| can_dim) {
        let (least, most) = levels(picture, endpoint);
        let part = f64::from(brightness.get()) / 255.0;
        let level: u8 = rounded(part.mul_add(most - least, least));
        let fields = [Value::from(level), time, 0_u8.into(), 0_u8.into()];
        all.push(Tell::Do(command(LEVEL, 4), numbers(fields)));
    } else {
        all.push(Tell::Do(command(ON_OFF, 1), nothing()));
    }
    Ok(all)
}

/// Give a lamp a colour, if it can have it in this way.
fn paint(
    picture: &Picture,
    endpoint: u16,
    color: Color,
    time: Value,
) -> Result<Tell, ControlError> {
    let can: u16 = picture.number(endpoint, COLOR, 0x400A).unwrap_or(0);
    // Also while the lamp is off.
    let rest = [time, 1_u8.into(), 1_u8.into()];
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
        // The home asks only for what the lamp has said it can.
        Color::Rgb(..) | Color::Rgbw(..) | Color::Rgbww(..) | Color::White => {
            return Err(ControlError::NotSupported);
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
