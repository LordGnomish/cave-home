// SPDX-License-Identifier: Apache-2.0
//! What somebody can want of a thing, and how the services of Home Assistant
//! say it.

use crate::colors::{HueSaturation, Rgb, Xy};
use serde_json::Value;
use thiserror::Error;

/// What somebody wants of a thing.
///
/// The home itself can ask a light only for a brightness. Everything else a
/// device can do is here, for the services this crate adds to the home and for
/// whoever calls [`MqttDiscovery::ask`](crate::MqttDiscovery::ask).
#[derive(Debug, Clone, PartialEq)]
pub enum Wish {
    /// Switch on a light, a switch, or the heating as it was last.
    TurnOn(LightWish),
    /// Switch it off. A light can take some seconds for it.
    TurnOff {
        transition: Option<f64>,
    },
    Open,
    Close,
    Stop,
    /// Open what is closed, close what is open, stop what moves; or switch
    /// the heating on or off.
    Toggle,
    /// How far open, from 0 to 100.
    Position(u8),
    OpenTilt,
    CloseTilt,
    StopTilt,
    ToggleTilt,
    /// How far tilted, from 0 to 100.
    TiltPosition(u8),
    Lock {
        code: Option<String>,
    },
    Unlock {
        code: Option<String>,
    },
    /// Pull the latch of a door as well.
    Unlatch {
        code: Option<String>,
    },
    /// The temperatures to be reached, in degrees Celsius.
    Temperature {
        target: Option<f64>,
        low: Option<f64>,
        high: Option<f64>,
        mode: Option<String>,
    },
    /// The relative humidity to be reached, in percent.
    Humidity(u8),
    Mode(String),
    Preset(String),
    Fan(String),
    Swing(String),
    SwingHorizontal(String),
    Press,
    /// The value of a number.
    Value(f64),
    /// One of the options of a choice.
    Choose(String),
    ChooseFirst,
    ChooseLast,
    /// The option behind the one that is chosen, or the first behind the last
    /// one.
    ChooseNext {
        is_circle: bool,
    },
    ChoosePrevious {
        is_circle: bool,
    },
}

/// How a light is to be when it is on. What is left out stays as it is.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct LightWish {
    /// From 1 to 255.
    pub brightness: Option<u8>,
    pub kelvin: Option<u32>,
    pub color: Option<Color>,
    /// White next to its colors, from 1 to 255.
    pub white: Option<u8>,
    pub effect: Option<String>,
    /// In seconds.
    pub transition: Option<f64>,
    pub flash: Option<Flash>,
}

/// A color, in the form the light has.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Color {
    /// Hue from 0 to 360 and saturation from 0 to 100.
    Hs(HueSaturation),
    Xy(Xy),
    Rgb(Rgb),
    Rgbw([u8; 4]),
    /// Red, green, blue, cold white and warm white.
    Rgbww([u8; 5]),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Flash {
    Short,
    Long,
}

/// Why a device was not asked.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum AskError {
    /// It has no such function.
    #[error("the device cannot do that")]
    NotSupported,
    /// It has the function, and not this value for it.
    #[error("the device does not have this value")]
    Value,
    /// A door is opened with a code, and it is another one.
    #[error("the code is not right")]
    Code,
    /// The device wants its commands put together in a way that is not
    /// possible for this one.
    #[error("the command could not be put together the way the device wants it")]
    Template,
    /// None of the devices that have introduced themselves has this entity.
    #[error("no device that has introduced itself is `{0}`")]
    NoEntity(String),
    /// There is no way to it at the moment, for this reason.
    #[error("the device cannot be reached: {0}")]
    Unreachable(String),
    /// Several were asked, and these could not be. The others have been.
    #[error("{0}")]
    Several(String),
}

/// The services that this crate adds to a home that does not have them, by
/// domain.
pub const SERVICES: [(&str, &[&str]); 6] = [
    (
        "cover",
        &[
            "open_cover",
            "close_cover",
            "stop_cover",
            "toggle",
            "set_cover_position",
            "open_cover_tilt",
            "close_cover_tilt",
            "stop_cover_tilt",
            "toggle_cover_tilt",
            "set_cover_tilt_position",
        ],
    ),
    ("lock", &["lock", "unlock", "open"]),
    (
        "climate",
        &[
            "turn_on",
            "turn_off",
            "toggle",
            "set_temperature",
            "set_humidity",
            "set_hvac_mode",
            "set_preset_mode",
            "set_fan_mode",
            "set_swing_mode",
            "set_swing_horizontal_mode",
        ],
    ),
    ("button", &["press"]),
    ("number", &["set_value"]),
    (
        "select",
        &[
            "select_option",
            "select_first",
            "select_last",
            "select_next",
            "select_previous",
        ],
    ),
];

impl Wish {
    /// What a call of `domain.service` with `data` wants, in the words of Home
    /// Assistant.
    ///
    /// # Errors
    /// What is wrong with the call: the rest of a sentence that begins with
    /// the name of the service.
    pub fn from_service(domain: &str, service: &str, data: &Value) -> Result<Self, String> {
        check_names(domain, service, data)?;
        let data = Data(data);
        let code = || data.text("code");
        let is_circle = data.0.get("cycle") != Some(&Value::Bool(false));
        Ok(match (domain, service) {
            ("light", "turn_on") => {
                let light = data.light()?;
                // On with no light at all is off.
                if light.brightness == Some(0) || light.white == Some(0) {
                    Self::TurnOff {
                        transition: light.transition,
                    }
                } else {
                    Self::TurnOn(light)
                }
            }
            ("light", "turn_off") => Self::TurnOff {
                transition: data.number("transition", 0.0, 6553.0)?,
            },
            ("switch" | "climate", "turn_on") => Self::TurnOn(LightWish::default()),
            ("switch" | "climate", "turn_off") => Self::TurnOff { transition: None },
            ("switch" | "climate" | "cover", "toggle") => Self::Toggle,
            ("cover", "open_cover") => Self::Open,
            ("cover", "close_cover") => Self::Close,
            ("cover", "stop_cover") => Self::Stop,
            ("cover", "set_cover_position") => {
                Self::Position(needed("position", data.percent("position")?)?)
            }
            ("cover", "open_cover_tilt") => Self::OpenTilt,
            ("cover", "close_cover_tilt") => Self::CloseTilt,
            ("cover", "stop_cover_tilt") => Self::StopTilt,
            ("cover", "toggle_cover_tilt") => Self::ToggleTilt,
            ("cover", "set_cover_tilt_position") => {
                Self::TiltPosition(needed("tilt_position", data.percent("tilt_position")?)?)
            }
            ("lock", "lock") => Self::Lock { code: code()? },
            ("lock", "unlock") => Self::Unlock { code: code()? },
            ("lock", "open") => Self::Unlatch { code: code()? },
            ("climate", "set_temperature") => {
                let degrees = |name| data.number(name, -300.0, 10_000.0);
                let target = degrees("temperature")?;
                let low = degrees("target_temp_low")?;
                let high = degrees("target_temp_high")?;
                if target.is_none() && (low.is_none() || high.is_none()) {
                    return Err("needs a `temperature`".to_owned());
                }
                Self::Temperature {
                    target,
                    low,
                    high,
                    mode: data.text("hvac_mode")?,
                }
            }
            ("climate", "set_humidity") => {
                Self::Humidity(needed("humidity", data.percent("humidity")?)?)
            }
            ("climate", "set_hvac_mode") => Self::Mode(data.needed_text("hvac_mode")?),
            ("climate", "set_preset_mode") => Self::Preset(data.needed_text("preset_mode")?),
            ("climate", "set_fan_mode") => Self::Fan(data.needed_text("fan_mode")?),
            ("climate", "set_swing_mode") => Self::Swing(data.needed_text("swing_mode")?),
            ("climate", "set_swing_horizontal_mode") => {
                Self::SwingHorizontal(data.needed_text("swing_horizontal_mode")?)
            }
            ("button", "press") => Self::Press,
            ("number", "set_value") => {
                Self::Value(needed("value", data.number("value", f64::MIN, f64::MAX)?)?)
            }
            ("select", "select_option") => Self::Choose(data.needed_text("option")?),
            ("select", "select_first") => Self::ChooseFirst,
            ("select", "select_last") => Self::ChooseLast,
            ("select", "select_next") => Self::ChooseNext { is_circle },
            ("select", "select_previous") => Self::ChoosePrevious { is_circle },
            _ => return Err("is not known".to_owned()),
        })
    }
}

/// Something a service does not take is an error, so that nobody takes it for
/// done.
fn check_names(domain: &str, service: &str, data: &Value) -> Result<(), String> {
    let known: &[&str] = match (domain, service) {
        ("light", "turn_on") => &[
            "brightness",
            "color_temp_kelvin",
            "hs_color",
            "xy_color",
            "rgb_color",
            "rgbw_color",
            "rgbww_color",
            "white",
            "effect",
            "transition",
            "flash",
        ],
        ("light", "turn_off") => &["transition"],
        ("cover", "set_cover_position") => &["position"],
        ("cover", "set_cover_tilt_position") => &["tilt_position"],
        ("lock", _) => &["code"],
        ("climate", "set_temperature") => &[
            "temperature",
            "target_temp_low",
            "target_temp_high",
            "hvac_mode",
        ],
        ("climate", "set_humidity") => &["humidity"],
        ("climate", "set_hvac_mode") => &["hvac_mode"],
        ("climate", "set_preset_mode") => &["preset_mode"],
        ("climate", "set_fan_mode") => &["fan_mode"],
        ("climate", "set_swing_mode") => &["swing_mode"],
        ("climate", "set_swing_horizontal_mode") => &["swing_horizontal_mode"],
        ("number", _) => &["value"],
        ("select", "select_option") => &["option"],
        ("select", "select_next" | "select_previous") => &["cycle"],
        _ => &[],
    };
    let names = data.as_object().into_iter().flat_map(|data| data.keys());
    match names
        .into_iter()
        .find(|name| *name != "entity_id" && !known.contains(&&***name))
    {
        Some(name) => Err(format!("does not take `{name}`")),
        None => Ok(()),
    }
}

/// The names and values of a call.
#[derive(Clone, Copy)]
struct Data<'a>(&'a Value);

impl<'a> Data<'a> {
    fn given(self, name: &str) -> Option<&'a Value> {
        self.0.get(name).filter(|value| !value.is_null())
    }

    fn text(self, name: &str) -> Result<Option<String>, String> {
        self.given(name)
            .map(|value| {
                crate::text::json(value).ok_or_else(|| format!("takes a text for `{name}`"))
            })
            .transpose()
    }

    fn needed_text(self, name: &str) -> Result<String, String> {
        needed(name, self.text(name)?)
    }

    fn number(self, name: &str, least: f64, most: f64) -> Result<Option<f64>, String> {
        self.given(name)
            .map(|value| {
                as_number(value)
                    .filter(|number| (least..=most).contains(number))
                    .ok_or_else(|| format!("takes a number for `{name}`"))
            })
            .transpose()
    }

    fn whole(self, name: &str, most: u32) -> Result<Option<u32>, String> {
        let number = self.number(name, 0.0, f64::from(most))?;
        Ok(number.map(|number| whole(number).unwrap_or(most)))
    }

    fn byte(self, name: &str) -> Result<Option<u8>, String> {
        let whole = self.whole(name, 255)?;
        Ok(whole.map(|whole| u8::try_from(whole).unwrap_or(u8::MAX)))
    }

    fn percent(self, name: &str) -> Result<Option<u8>, String> {
        let whole = self.whole(name, 100)?;
        Ok(whole.map(|whole| u8::try_from(whole).unwrap_or(100)))
    }

    /// A list of numbers from 0 up to those of `most`.
    fn numbers<const N: usize>(
        self,
        name: &str,
        most: [f64; N],
    ) -> Result<Option<[f64; N]>, String> {
        let read = |value: &Value| {
            let list = value.as_array().filter(|list| list.len() == N)?;
            let mut numbers = [0.0; N];
            for ((number, value), most) in numbers.iter_mut().zip(list).zip(most) {
                *number = as_number(value).filter(|number| (0.0..=most).contains(number))?;
            }
            Some(numbers)
        };
        self.given(name)
            .map(|value| read(value).ok_or_else(|| format!("takes {N} numbers for `{name}`")))
            .transpose()
    }

    fn bytes<const N: usize>(self, name: &str) -> Result<Option<[u8; N]>, String> {
        let numbers = self.numbers(name, [255.0; N])?;
        let byte = |number| whole(number).and_then(|whole| u8::try_from(whole).ok());
        Ok(numbers.map(|numbers| numbers.map(|number| byte(number).unwrap_or(u8::MAX))))
    }

    fn light(self) -> Result<LightWish, String> {
        let mut colors = [
            self.numbers("hs_color", [360.0, 100.0])?.map(Color::Hs),
            self.numbers("xy_color", [1.0, 1.0])?.map(Color::Xy),
            self.bytes("rgb_color")?.map(Color::Rgb),
            self.bytes("rgbw_color")?.map(Color::Rgbw),
            self.bytes("rgbww_color")?.map(Color::Rgbww),
        ]
        .into_iter()
        .flatten();
        let color = colors.next();
        if colors.next().is_some() {
            return Err("takes one color".to_owned());
        }
        Ok(LightWish {
            brightness: self.byte("brightness")?,
            kelvin: self
                .whole("color_temp_kelvin", 1_000_000)?
                .filter(|kelvin| *kelvin > 0),
            color,
            white: self.byte("white")?,
            effect: self.text("effect")?,
            transition: self.number("transition", 0.0, 6553.0)?,
            flash: match self.text("flash")?.as_deref() {
                None => None,
                Some("short") => Some(Flash::Short),
                Some("long") => Some(Flash::Long),
                Some(_) => return Err("takes `short` or `long` for `flash`".to_owned()),
            },
        })
    }
}

fn needed<T>(name: &str, value: Option<T>) -> Result<T, String> {
    value.ok_or_else(|| format!("needs a `{name}`"))
}

fn as_number(value: &Value) -> Option<f64> {
    match value {
        Value::String(text) => crate::text::read_float(text),
        value => value.as_f64(),
    }
}

/// `number` without what is behind its point.
fn whole(number: f64) -> Option<u32> {
    u32::try_from(crate::text::whole(number)?).ok()
}
