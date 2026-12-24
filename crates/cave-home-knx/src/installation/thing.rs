// SPDX-License-Identifier: Apache-2.0
//! The things in a house, with their groups.

use super::problem::Part;
use crate::GroupAddress;
use crate::dpt::dpt20::{ControllerMode, OperationMode};
use crate::value::ValueType;
use std::time::Duration;

/// The groups of one field. The hub speaks to the first one and asks it; to the
/// others it only listens.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Groups(pub Vec<GroupAddress>);

impl Groups {
    pub fn first(&self) -> Option<GroupAddress> {
        self.0.first().copied()
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// The first one as Home Assistant writes it into an id.
    fn id(&self) -> String {
        self.first()
            .map_or_else(|| "None".to_owned(), |group| group.to_string())
    }
}

/// When the hub asks for a value.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Sync {
    Never,
    /// Whenever there is a new connection.
    Once,
    /// The same, and when nobody has told it for so long.
    Expire(Duration),
    /// The same, and again and again after so long.
    Every(Duration),
}

impl Sync {
    /// What Home Assistant does if the file says nothing: an hour.
    pub const DEFAULT: Self = Self::Expire(Duration::from_secs(60 * 60));
}

/// One thing in the house.
#[derive(Debug, Clone, PartialEq)]
pub struct Entity {
    pub line: usize,
    /// Where a person finds that line.
    pub place: String,
    pub name: String,
    /// When everything it has an address for is asked.
    pub sync: Sync,
    pub kind: Kind,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Kind {
    Light(Box<Light>),
    Switch {
        address: Groups,
        state: Groups,
        invert: bool,
        answers: bool,
        device_class: Option<&'static str>,
    },
    Cover(Box<Cover>),
    Climate(Box<Climate>),
    Sensor {
        state: Groups,
        value: ValueType,
        unit: Option<String>,
        device_class: Option<&'static str>,
        state_class: Option<&'static str>,
    },
    BinarySensor {
        state: Groups,
        invert: bool,
        reset_after: Option<Duration>,
        device_class: Option<&'static str>,
    },
    Scene {
        address: Groups,
        number: u8,
    },
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Light {
    pub address: Groups,
    pub state: Groups,
    pub brightness: Groups,
    pub brightness_state: Groups,
    pub white: Option<White>,
    pub colors: Option<Colors>,
}

/// Whites from warm to cold.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct White {
    pub address: Groups,
    pub state: Groups,
    pub form: WhiteForm,
    /// In kelvin, the warmest and the coldest. The second is above the first.
    pub least: u16,
    pub most: u16,
}

/// How a white is written on the bus.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WhiteForm {
    /// In kelvin, as a whole number of two bytes.
    Whole,
    /// In kelvin, as a decimal number of two bytes.
    Decimal,
    /// From 0 for the warmest to 255 for the coldest.
    Part,
}

/// The groups a lamp has for its color.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Colors {
    Rgb {
        address: Groups,
        state: Groups,
    },
    Rgbw {
        address: Groups,
        state: Groups,
    },
    Xyy {
        address: Groups,
        state: Groups,
    },
    HueAndSaturation {
        hue: Groups,
        hue_state: Groups,
        saturation: Groups,
        saturation_state: Groups,
    },
    /// A dimmer for red, green and blue, and perhaps one for white.
    Each(Vec<Dimmer>),
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Dimmer {
    pub address: Groups,
    pub state: Groups,
    pub brightness: Groups,
    pub brightness_state: Groups,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Cover {
    pub long: Groups,
    pub short: Groups,
    pub stop: Groups,
    pub position: Groups,
    pub position_state: Groups,
    pub angle: Groups,
    pub angle_state: Groups,
    /// From one end to the other.
    pub time_down: Duration,
    pub time_up: Duration,
    pub invert_updown: bool,
    pub invert_position: bool,
    pub invert_angle: bool,
    pub device_class: Option<&'static str>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Climate {
    pub temperature: Groups,
    pub target: Groups,
    pub target_state: Groups,
    pub shift: Groups,
    pub shift_state: Groups,
    /// Whether the shift is sent as a temperature and not as a number of
    /// steps; `None` until the thermostat has shown it.
    pub shift_is_temperature: Option<bool>,
    pub shift_min: f64,
    pub shift_max: f64,
    pub step: f64,
    pub min_temp: Option<f64>,
    pub max_temp: Option<f64>,
    pub operation_mode: Groups,
    pub operation_mode_state: Groups,
    pub comfort: Groups,
    pub standby: Groups,
    pub economy: Groups,
    pub protection: Groups,
    /// Those a person can choose; `None` for all there are.
    pub operation_modes: Option<Vec<OperationMode>>,
    pub status: Groups,
    pub status_state: Groups,
    pub controller_mode: Groups,
    pub controller_mode_state: Groups,
    pub heat_cool: Groups,
    pub heat_cool_state: Groups,
    pub controller_modes: Option<Vec<ControllerMode>>,
    /// What it does as long as the thermostat does not say it, in the words of
    /// Home Assistant.
    pub default_mode: &'static str,
    pub on_off: Groups,
    pub on_off_state: Groups,
    pub on_off_invert: bool,
    pub active: Groups,
    pub valve: Groups,
    pub humidity: Groups,
}

impl Kind {
    pub const fn part(&self) -> Part {
        match self {
            Self::Light(_) => Part::Light,
            Self::Switch { .. } => Part::Switch,
            Self::Cover(_) => Part::Cover,
            Self::Climate(_) => Part::Climate,
            Self::Sensor { .. } => Part::Sensor,
            Self::BinarySensor { .. } => Part::BinarySensor,
            Self::Scene { .. } => Part::Scene,
        }
    }

    /// The id Home Assistant gives it (`unique_id` in the files of
    /// `components/knx`), so that a home that moves here keeps its ids.
    pub fn unique_id(&self) -> String {
        match self {
            Self::Light(light) => match &light.colors {
                Some(Colors::Each(dimmers)) if light.address.is_empty() => {
                    let dimmers = dimmers.iter().take(3);
                    let ids: Vec<String> = dimmers.map(|dimmer| dimmer.brightness.id()).collect();
                    ids.join("_")
                }
                _ => light.address.id(),
            },
            Self::Switch { address, .. } => address.id(),
            Self::Sensor { state, .. } | Self::BinarySensor { state, .. } => state.id(),
            Self::Cover(cover) => format!("{}_{}", cover.long.id(), cover.position.id()),
            Self::Climate(climate) => format!(
                "{}_{}_{}_{}",
                climate.temperature.id(),
                climate.target_state.id(),
                climate.target.id(),
                climate.shift.id()
            ),
            Self::Scene { address, number } => format!("{}_{number}", address.id()),
        }
    }
}
