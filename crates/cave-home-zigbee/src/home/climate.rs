// SPDX-License-Identifier: Apache-2.0
//! Valves of radiators, thermostats and air conditioners: Thermostat (ZCL
//! revision 8, 6.3).
//!
//! The attributes are those of `components/climate` of Home Assistant 2026.12.3.

use cave_home_hub::command::{Climate, HvacMode, Temperature};
use cave_home_hub::feature::climate as can;
use cave_home_hub::{Attributes, BoxFuture, Command, Control, ControlError};
use serde_json::{Value, json};

use super::entities::Values;
use super::lights::{nearest, refused};
use crate::mesh::{
    CLIMATE, COOL_TO, Eui64, HEAT_TO, LOCAL_TEMPERATURE, Mesh, RUNNING_STATE, SYSTEM_MODE,
    Thermostat,
};
use crate::zcl::data_type::AttributeValue;

/// Hundredths of a degree in degrees (6.3.2.2.1.1).
fn degrees(hundredths: i16) -> f64 {
    f64::from(hundredths) / 100.0
}

/// Degrees in hundredths of a degree.
fn hundredths(degrees: f64) -> i16 {
    let size: i16 = nearest(degrees.abs() * 100.0, i16::MAX);
    if degrees < 0.0 { -size } else { size }
}

/// What it can be told to do, besides being off.
fn modes(kind: Thermostat) -> Vec<HvacMode> {
    let mut modes = Vec::new();
    if kind.heats() {
        modes.push(HvacMode::Heat);
    }
    if kind.cools() {
        modes.push(HvacMode::Cool);
    }
    if modes.len() == 2 {
        modes.push(HvacMode::HeatCool);
    }
    modes
}

/// What a `SystemMode` is in the home (Table 6-16).
const fn mode(kind: Thermostat, system: u64) -> Option<HvacMode> {
    Some(match system {
        0 => HvacMode::Off,
        // One that can do only one of the two does that.
        1 if !kind.cools() => HvacMode::Heat,
        1 if !kind.heats() => HvacMode::Cool,
        1 => HvacMode::HeatCool,
        3 | 6 => HvacMode::Cool,
        4 | 5 => HvacMode::Heat,
        7 => HvacMode::FanOnly,
        8 => HvacMode::Dry,
        _ => return None,
    })
}

/// The limits of the temperature in `mode`.
fn limits(kind: Thermostat, mode: Option<HvacMode>) -> (f64, f64) {
    let (least, most) = match mode {
        Some(HvacMode::Cool) => kind.cool,
        Some(HvacMode::Heat) => kind.heat,
        _ if !kind.cools() => kind.heat,
        _ if !kind.heats() => kind.cool,
        _ => (kind.heat.0, kind.cool.1),
    };
    (degrees(least), degrees(most))
}

pub fn state(kind: Thermostat, value: &Values<'_>) -> (String, Attributes) {
    let mode = value(CLIMATE, SYSTEM_MODE)
        .and_then(AttributeValue::as_u64)
        .and_then(|system| mode(kind, system));
    let temperature = |attribute| {
        let told = value(CLIMATE, attribute)?.as_i64()?;
        i16::try_from(told).ok().map(degrees)
    };
    let mut words = vec![HvacMode::Off.word()];
    words.extend(modes(kind).into_iter().map(HvacMode::word));
    if let Some(mode) = mode.filter(|mode| !words.contains(&mode.word())) {
        // Somebody has chosen it at the device.
        words.push(mode.word());
    }
    let mut features = can::TARGET_TEMPERATURE | can::TURN_ON | can::TURN_OFF;
    if kind.heats() && kind.cools() {
        features |= can::TARGET_TEMPERATURE_RANGE;
    }
    let (least, most) = limits(kind, mode);
    let is_between = mode == Some(HvacMode::HeatCool);
    let target = match mode {
        _ if is_between => None,
        Some(HvacMode::Cool) => temperature(COOL_TO),
        _ if kind.heats() => temperature(HEAT_TO),
        _ => temperature(COOL_TO),
    };
    let mut attributes = Attributes::from([
        ("hvac_modes".to_owned(), json!(words)),
        ("supported_features".to_owned(), json!(features)),
        ("temperature_unit".to_owned(), json!("°C")),
        ("min_temp".to_owned(), json!(least)),
        ("max_temp".to_owned(), json!(most)),
        ("temperature".to_owned(), json!(target)),
        (
            "current_temperature".to_owned(),
            json!(temperature(LOCAL_TEMPERATURE)),
        ),
    ]);
    if kind.heats() && kind.cools() {
        for (name, attribute) in [("target_temp_low", HEAT_TO), ("target_temp_high", COOL_TO)] {
            let target = temperature(attribute).filter(|_| is_between);
            attributes.insert(name.to_owned(), json!(target));
        }
    }
    let running = value(CLIMATE, RUNNING_STATE).and_then(AttributeValue::as_u64);
    if let Some(running) = running {
        // Two stages of heat, two of cold and three of the fan (Table 6-24).
        let action = match running {
            _ if mode == Some(HvacMode::Off) => "off",
            on if on & 0x09 != 0 => "heating",
            on if on & 0x12 != 0 => "cooling",
            on if on & 0x64 != 0 => "fan",
            _ => "idle",
        };
        attributes.insert("hvac_action".to_owned(), Value::from(action));
    }
    let state = mode.map_or("unknown", HvacMode::word);
    (state.to_owned(), attributes)
}

/// The way to a thermostat.
pub struct Heater {
    pub mesh: Mesh,
    pub address: Eui64,
    pub endpoint: u8,
    pub kind: Thermostat,
}

impl Heater {
    /// The attribute with which it takes up `wanted`.
    fn to_mode(&self, wanted: HvacMode) -> Result<(u16, AttributeValue), ControlError> {
        let system = match wanted {
            HvacMode::Off => 0,
            wanted if !modes(self.kind).contains(&wanted) => {
                return Err(ControlError::NotSupported);
            }
            HvacMode::HeatCool => 1,
            HvacMode::Cool => 3,
            _ => 4,
        };
        Ok((SYSTEM_MODE, AttributeValue::Enum8(system)))
    }

    /// Which temperature counts at the moment.
    async fn counts(&self) -> Result<u16, ControlError> {
        if !self.kind.cools() {
            return Ok(HEAT_TO);
        }
        if !self.kind.heats() {
            return Ok(COOL_TO);
        }
        let read = self
            .mesh
            .read_now(self.address, self.endpoint, CLIMATE, &[SYSTEM_MODE])
            .await;
        let values = read.map_err(refused)?;
        let system = values.first().and_then(|(_, value)| value.as_u64());
        let is_cooling = system.and_then(|system| mode(self.kind, system)) == Some(HvacMode::Cool);
        Ok(if is_cooling { COOL_TO } else { HEAT_TO })
    }

    async fn obey(&self, wanted: Climate) -> Result<(), ControlError> {
        let to = |attribute, degrees| (attribute, AttributeValue::Int16(hundredths(degrees)));
        let writes = match wanted {
            Climate::Off => vec![self.to_mode(HvacMode::Off)?],
            Climate::On(mode) => {
                let usual = if self.kind.heats() {
                    HvacMode::Heat
                } else {
                    HvacMode::Cool
                };
                vec![self.to_mode(mode.unwrap_or(usual))?]
            }
            Climate::Mode(mode) => vec![self.to_mode(mode)?],
            Climate::Temperature { to: target, mode } => {
                let mut writes = match target {
                    Temperature::To(degrees) => {
                        let attribute = match mode {
                            Some(HvacMode::Cool) => COOL_TO,
                            Some(HvacMode::Heat) => HEAT_TO,
                            _ => self.counts().await?,
                        };
                        vec![to(attribute, degrees)]
                    }
                    Temperature::Between(low, high) if self.kind.heats() && self.kind.cools() => {
                        vec![to(HEAT_TO, low), to(COOL_TO, high)]
                    }
                    Temperature::Between(..) => return Err(ControlError::NotSupported),
                };
                if let Some(mode) = mode {
                    writes.push(self.to_mode(mode)?);
                }
                writes
            }
            _ => return Err(ControlError::NotSupported),
        };
        let written = self
            .mesh
            .write(self.address, self.endpoint, CLIMATE, writes)
            .await;
        written.map_err(refused)
    }
}

impl Control for Heater {
    fn command(&self, command: Command) -> BoxFuture<'_, Result<(), ControlError>> {
        Box::pin(async move {
            match command {
                Command::Climate(wanted) => self.obey(wanted).await,
                _ => Err(ControlError::NotSupported),
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_temperature_goes_there_and_back() {
        for (warm, expected) in [(21.5, 2150), (0.0, 0), (-5.25, -525), (1e9, i16::MAX)] {
            assert_eq!(hundredths(warm), expected);
        }
        assert!((degrees(-525) + 5.25).abs() < f64::EPSILON);
    }

    #[test]
    fn whoever_can_only_heat_heats_by_itself() {
        let of = |sequence| Thermostat {
            sequence,
            heat: (500, 3000),
            cool: (1600, 3200),
        };
        assert_eq!(mode(of(2), 1), Some(HvacMode::Heat));
        assert_eq!(mode(of(0), 1), Some(HvacMode::Cool));
        assert_eq!(mode(of(4), 1), Some(HvacMode::HeatCool));
        assert_eq!(mode(of(4), 9), None);
        assert_eq!(limits(of(0), Some(HvacMode::Off)), (16.0, 32.0));
        assert_eq!(limits(of(4), Some(HvacMode::HeatCool)), (5.0, 32.0));
    }
}
