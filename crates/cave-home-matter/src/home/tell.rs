// SPDX-License-Identifier: Apache-2.0
//! What somebody wants of a device, and what the device is told for it, as Home
//! Assistant does it (`components/matter/{light,switch,cover,lock,climate}.py`,
//! release 2026.5.2).

use super::picture::{BASIC, FEATURES, Picture};
use crate::im::{Attribute, Command, nothing};
use crate::tlv::Value;
use cave_home_hub::command::{Climate, Color, Cover, HvacMode, Lock, Temperature, TurnOn};
use cave_home_hub::{Command as Asked, ControlError};
use std::time::Duration;

/// What an entity can be asked for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Way {
    Light,
    Switch,
    Cover,
    Lock,
    Climate,
}

/// How long an order counts that is for now. A door that opens when nobody
/// thinks of it any more is worse than one that stays closed.
const FRESH: Duration = Duration::from_secs(10);

impl Way {
    /// How long an order for this counts, `None` if it does not matter: a lamp
    /// may well come on a little later.
    pub const fn counts_for(self) -> Option<Duration> {
        match self {
            Self::Lock => Some(FRESH),
            Self::Light | Self::Switch | Self::Cover | Self::Climate => None,
        }
    }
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
pub const CAN_UNBOLT: u32 = 0x1000;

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

/// What to tell the device for `asked`, for the entity `way` of `endpoint`.
///
/// The home asks only for what the entity has said that it can do.
///
/// # Errors
/// It has no such function.
pub fn tell(
    picture: &Picture,
    endpoint: u16,
    way: Way,
    asked: &Asked,
) -> Result<Vec<Tell>, ControlError> {
    let command = |cluster, command| Command {
        endpoint,
        cluster,
        command,
    };
    let switch = |is_on: bool| Tell::Do(command(ON_OFF, u32::from(is_on)), nothing());
    Ok(match (way, asked) {
        (Way::Switch, Asked::TurnOn(_)) => vec![switch(true)],
        (Way::Switch | Way::Light, Asked::TurnOff(_)) => vec![switch(false)],
        (Way::Light, Asked::TurnOn(on)) => light(picture, endpoint, on)?,
        (Way::Cover, Asked::Cover(cover)) => {
            // The home says how far it is open, the device how far it is closed.
            let closed = |open: u8| numbers([Value::from(u16::from(100 - open) * 100)]);
            let (number, fields) = match cover {
                Cover::Open => (0, nothing()),
                Cover::Close => (1, nothing()),
                Cover::Stop => (2, nothing()),
                Cover::Position(open) => (5, closed(open.get())),
                Cover::TiltPosition(open) => (8, closed(open.get())),
                Cover::OpenTilt | Cover::CloseTilt | Cover::StopTilt => {
                    return Err(ControlError::NotSupported);
                }
            };
            vec![Tell::Do(command(COVERING, number), fields)]
        }
        (Way::Lock, Asked::Lock(lock, code)) => {
            let features = picture.number(endpoint, DOOR_LOCK, FEATURES).unwrap_or(0);
            let has_latch = features & CAN_UNBOLT != 0;
            let number = match lock {
                Lock::Lock => 0,
                Lock::Unlock if has_latch => 0x27,
                // It opens the door as well if there is a latch.
                Lock::Unlock | Lock::Open => 1,
            };
            let code = code
                .as_ref()
                .map(|code| Value::from(code.as_str().as_bytes()));
            let fields = Value::structure([(0, code)]);
            vec![Tell::DoAtOnce(command(DOOR_LOCK, number), fields)]
        }
        (Way::Climate, Asked::Climate(climate)) => warm(picture, endpoint, climate)?,
        _ => return Err(ControlError::NotSupported),
    })
}

fn light(picture: &Picture, endpoint: u16, on: &TurnOn) -> Result<Vec<Tell>, ControlError> {
    let time = tenths(on.transition.unwrap_or_default());
    let command = |cluster, command| Command {
        endpoint,
        cluster,
        command,
    };
    let mut all = Vec::new();
    // First what it looks like, so that it does not go on as it was.
    if let Some(color) = on.color {
        all.push(paint(endpoint, color, time.clone())?);
    }
    if let Some(brightness) = on.brightness {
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

/// Give a lamp a colour.
fn paint(endpoint: u16, color: Color, time: Value) -> Result<Tell, ControlError> {
    // Also while the lamp is off.
    let rest = [time, 1_u8.into(), 1_u8.into()];
    let point = |part: f64| {
        Value::from(rounded::<u16>(
            (part * 65_536.0).trunc().clamp(0.0, 65_279.0),
        ))
    };
    let (number, fields) = match color {
        Color::Hs(hue, saturation) => {
            let hue = rounded::<u8>((hue / 360.0 * 254.0).trunc().clamp(0.0, 254.0));
            let saturation = (saturation / 100.0 * 254.0).trunc().clamp(0.0, 254.0);
            let fields = vec![Value::from(hue), rounded::<u8>(saturation).into()];
            (6, fields)
        }
        Color::Xy(x, y) => (7, vec![point(x), point(y)]),
        Color::Kelvin(kelvin) => {
            let mireds = (1_000_000 / kelvin.max(1)).min(MOST_MIREDS);
            (10, vec![Value::from(mireds)])
        }
        // No Matter lamp says that it knows these.
        Color::Rgb(..) | Color::Rgbw(..) | Color::Rgbww(..) | Color::White => {
            return Err(ControlError::NotSupported);
        }
    };
    let command = Command {
        endpoint,
        cluster: COLOR,
        command: number,
    };
    let fields = fields.into_iter().chain(rest);
    Ok(Tell::Do(command, numbers(fields)))
}

/// The modes of a thermostat, by their numbers (4.3.7.10 of the application
/// clusters), and the features they need.
pub const MODES: [(u8, HvacMode, u32); 4] = [
    (0, HvacMode::Off, 0),
    (4, HvacMode::Heat, 0x01),
    (3, HvacMode::Cool, 0x02),
    (1, HvacMode::HeatCool, 0x20),
];

/// Where a thermostat has the temperature it heats to, and the one it cools to.
const HEATS_TO: u32 = 0x12;
const COOLS_TO: u32 = 0x11;

fn warm(picture: &Picture, endpoint: u16, asked: &Climate) -> Result<Vec<Tell>, ControlError> {
    let set = |attribute, value| {
        let at = Attribute {
            endpoint,
            cluster: THERMOSTAT,
            attribute,
        };
        Tell::Set(at, value)
    };
    let degrees = |attribute, degrees: f64| set(attribute, Value::Signed(rounded(degrees * 100.0)));
    let features: u32 = picture
        .number(endpoint, THERMOSTAT, FEATURES)
        .unwrap_or_default();
    let take_up = |wanted: HvacMode| {
        let mut modes = MODES.iter();
        let mode = modes.find(|(_, mode, needs)| *mode == wanted && features & needs == *needs);
        let (number, ..) = mode.ok_or(ControlError::NotSupported)?;
        Ok(set(0x1C, Value::from(*number)))
    };
    Ok(match asked {
        Climate::On(Some(mode)) | Climate::Mode(mode) => vec![take_up(*mode)?],
        Climate::Off => vec![take_up(HvacMode::Off)?],
        Climate::Temperature { to, mode } => {
            let mut all: Vec<_> = mode.map(take_up).transpose()?.into_iter().collect();
            let is_cooling = mode.map_or_else(
                || picture.number(endpoint, THERMOSTAT, 0x1C) == Some(3_u8),
                |mode| mode == HvacMode::Cool,
            );
            match to {
                Temperature::To(to) if is_cooling => all.push(degrees(COOLS_TO, *to)),
                Temperature::To(to) => all.push(degrees(HEATS_TO, *to)),
                Temperature::Between(low, high) => {
                    all.extend([degrees(HEATS_TO, *low), degrees(COOLS_TO, *high)]);
                }
            }
            all
        }
        Climate::On(None)
        | Climate::Humidity(_)
        | Climate::Preset(_)
        | Climate::FanMode(_)
        | Climate::SwingMode(_)
        | Climate::SwingHorizontalMode(_) => return Err(ControlError::NotSupported),
    })
}
