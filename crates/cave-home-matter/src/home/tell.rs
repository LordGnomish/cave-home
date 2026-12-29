// SPDX-License-Identifier: Apache-2.0
//! What somebody wants of a device, and what the device is told for it, as Home
//! Assistant does it (`components/matter/{light,switch,cover,lock,climate}.py`).

use super::closures;
use super::picture::{BASIC, FEATURES, Picture, one_line};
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
    Closure,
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
            // A garage door is a door as well.
            Self::Lock | Self::Closure => Some(FRESH),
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

/// The lowest and the highest level of a lamp. One that has no room between
/// them gets those that most lamps have.
pub fn levels(picture: &Picture, endpoint: u16) -> (f64, f64) {
    let level = |attribute, else_: u8| {
        let known = picture.number::<u8>(endpoint, LEVEL, attribute);
        f64::from(known.filter(|level| *level != 0).unwrap_or(else_))
    };
    let (least, most) = (level(2, 1), level(3, 254));
    if most > least {
        (least, most)
    } else {
        (1.0, 254.0)
    }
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
                // One that has only slats turns them with the same commands.
                Cover::Open | Cover::OpenTilt => (0, nothing()),
                Cover::Close | Cover::CloseTilt => (1, nothing()),
                Cover::Stop | Cover::StopTilt => (2, nothing()),
                Cover::Position(open) => (5, closed(open.get())),
                Cover::TiltPosition(open) => (8, closed(open.get())),
            };
            vec![Tell::Do(command(COVERING, number), fields)]
        }
        (Way::Closure, Asked::Cover(cover)) => closures::tell(picture, endpoint, *cover)?,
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

/// Whether locking `endpoint` fails because its door is open, as far as anybody
/// can tell.
pub fn has_open_door(picture: &Picture, endpoint: u16, asked: &Asked) -> bool {
    let is_open = picture.number(endpoint, DOOR_LOCK, 3) == Some(0_u8);
    is_open && matches!(asked, Asked::Lock(Lock::Lock, _))
}

/// Whether a thermostat with a switch of its own is switched off with it.
pub fn has_no_power(picture: &Picture, endpoint: u16) -> bool {
    picture.get(endpoint, ON_OFF, 0) == Some(&Value::Bool(false))
}

/// The mode the thermostat `endpoint` is in, as the home shows it. It is off without
/// power, and in a mode that the home has no word for.
pub fn mode(picture: &Picture, endpoint: u16) -> Option<HvacMode> {
    let mode = known(picture.number(endpoint, THERMOSTAT, 0x1C)?);
    let mode = mode.filter(|_| !has_no_power(picture, endpoint));
    Some(mode.unwrap_or(HvacMode::Off))
}

/// The modes of a thermostat, by their numbers (4.3.7.10 of the application
/// clusters), and the features they need. For two of them there is none.
const MODES: [(u8, HvacMode, u32); 6] = [
    (0, HvacMode::Off, 0),
    (4, HvacMode::Heat, 0x01),
    (3, HvacMode::Cool, 0x02),
    (8, HvacMode::Dry, 0),
    (7, HvacMode::FanOnly, 0),
    (1, HvacMode::HeatCool, 0x20),
];

/// The feature of a thermostat that it has presets.
pub const HAS_PRESETS: u32 = 0x100;

/// Whether the device is one of those that can heat and cool and have only one
/// temperature for both (`SINGLE_SETPOINT_DEVICES` in `climate.py`).
pub fn has_one_goal(picture: &Picture) -> bool {
    let number = |attribute| picture.number::<u16>(0, BASIC, attribute);
    let products = [0x8000..=0x800E, 0x8010..=0x8014, 0x8020..=0x8029];
    let product = number(4).filter(|_| number(2) == Some(0x1209));
    product.is_some_and(|product| products.iter().any(|some| some.contains(&product)))
}

/// Devices that can dry and blow, by the numbers of the maker and the product,
/// and one that can only blow (`SUPPORT_DRY_MODE_DEVICES` and
/// `SUPPORT_FAN_MODE_DEVICES`).
const DRY_AND_BLOW: [(u16, u16); 6] = [
    (0x0001, 0x0108),
    (0x0001, 0x010A),
    (0x0001, 0x013F),
    (0x118C, 0x2022),
    (0x138C, 0x0101),
    (0x138C, 0x3601),
];
const ONLY_BLOWS: (u16, u16) = (0x131A, 0x1000);

/// The modes the thermostat `endpoint` has, and their numbers.
pub fn modes(picture: &Picture, endpoint: u16) -> impl Iterator<Item = (u8, HvacMode)> {
    let number = |attribute| picture.number::<u16>(0, BASIC, attribute);
    let device = number(2).zip(number(4)).unwrap_or_default();
    let dries = has_one_goal(picture) || DRY_AND_BLOW.contains(&device);
    let blows = dries || device == ONLY_BLOWS;
    let features: u32 = picture
        .number(endpoint, THERMOSTAT, FEATURES)
        .unwrap_or_default();
    let has = move |(number, mode, needs)| {
        let has = match mode {
            HvacMode::Dry => dries,
            HvacMode::FanOnly => blows,
            _ => features & needs == needs,
        };
        has.then_some((number, mode))
    };
    MODES.into_iter().filter_map(has)
}

/// The presets of the thermostat `endpoint`: what they are called, and what the
/// device calls them. The last one is none. If several have a name, it is that of
/// the last of them.
pub fn presets(picture: &Picture, endpoint: u16) -> Vec<(String, Value)> {
    let said = picture.get(endpoint, THERMOSTAT, 0x50);
    let said = said.and_then(Value::items).unwrap_or_default();
    let mut presets: Vec<(String, Value)> = Vec::new();
    for (number, preset) in (1..=u8::MAX).zip(said) {
        let known = match preset.get(1).and_then(Value::number::<u8>) {
            Some(1) => Some("home"),
            Some(2) => Some("away"),
            Some(3) => Some("sleep"),
            Some(4) => Some("wake"),
            Some(5) => Some("vacation"),
            Some(6) => Some("going_to_sleep"),
            _ => None,
        };
        let own = || preset.get(2)?.text().and_then(one_line);
        let is_free = |name: &String| presets.iter().all(|(other, _)| other != name);
        let numbered = || (u16::from(number)..).map(|number| format!("Preset{number}"));
        let name = known.map(str::to_owned).or_else(own);
        let name = name
            .or_else(|| numbered().find(is_free))
            .unwrap_or_default();
        let handle = preset.get(0).cloned().unwrap_or(Value::Null);
        presets.push((name, handle));
    }
    presets.push((NO_PRESET.to_owned(), Value::Null));
    presets
}

/// The mode a thermostat is in when it says `number`.
pub const fn known(number: u8) -> Option<HvacMode> {
    Some(match number {
        0 => HvacMode::Off,
        1 => HvacMode::HeatCool,
        // Cooling, and cooling ahead of time.
        3 | 6 => HvacMode::Cool,
        // Heating, and heating in an emergency.
        4 | 5 => HvacMode::Heat,
        7 => HvacMode::FanOnly,
        8 => HvacMode::Dry,
        _ => return None,
    })
}

const NO_PRESET: &str = "none";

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
    let take_up = |wanted: HvacMode| {
        let mode = modes(picture, endpoint).find(|(_, mode)| *mode == wanted);
        let (number, _) = mode.ok_or(ControlError::NotSupported)?;
        Ok(set(0x1C, Value::from(number)))
    };
    let does = mode(picture, endpoint);
    let can = |wanted: &HvacMode| modes(picture, endpoint).any(|(_, one)| one == *wanted);
    Ok(match asked {
        Climate::On(_) if does.is_some_and(|does| does != HvacMode::Off) => vec![],
        Climate::On(mode) => {
            let has_no_power = has_no_power(picture, endpoint);
            let mut all = Vec::new();
            if has_no_power {
                let on = Command {
                    endpoint,
                    cluster: ON_OFF,
                    command: 1,
                };
                all.push(Tell::Do(on, nothing()));
            }
            // With power it goes on with that.
            let next = picture.number(endpoint, THERMOSTAT, 0x1C).and_then(known);
            let next = next.filter(|next| *next != HvacMode::Off && can(next));
            if !(has_no_power && next.is_some()) {
                // What it did last, or what the home would choose.
                let last = picture.last_mode(endpoint).and_then(known).filter(can);
                all.push(take_up(last.or(*mode).ok_or(ControlError::NotSupported)?)?);
            }
            all
        }
        Climate::Mode(mode) => vec![take_up(*mode)?],
        Climate::Preset(name) => {
            let mut presets = presets(picture, endpoint).into_iter().rev();
            let preset = presets.find(|(preset, _)| preset == name);
            let (_, handle) = preset.ok_or(ControlError::NotSupported)?;
            let command = Command {
                endpoint,
                cluster: THERMOSTAT,
                command: 6,
            };
            vec![Tell::Do(command, numbers([handle]))]
        }
        Climate::Off => vec![take_up(HvacMode::Off)?],
        Climate::Temperature { to, mode } => {
            let mut all: Vec<_> = mode.map(take_up).transpose()?.into_iter().collect();
            let is_cooling = mode.or(does) == Some(HvacMode::Cool);
            match to {
                Temperature::To(to) if is_cooling => all.push(degrees(COOLS_TO, *to)),
                Temperature::To(to) => all.push(degrees(HEATS_TO, *to)),
                Temperature::Between(low, high) => {
                    all.extend([degrees(HEATS_TO, *low), degrees(COOLS_TO, *high)]);
                }
            }
            all
        }
        Climate::Humidity(_)
        | Climate::FanMode(_)
        | Climate::SwingMode(_)
        | Climate::SwingHorizontalMode(_) => return Err(ControlError::NotSupported),
    })
}
