// SPDX-License-Identifier: Apache-2.0
//! What the home asks of lamps and switches.

use std::sync::Arc;

use cave_home_automation::service::{SupportsResponse, service_handler};
use cave_home_hub::{BoxFuture, Command, Control, ControlError, HassError, Home};
use serde_json::Value;

use super::entities::{LightKind, Thing, What, level};
use super::{Lamps, PLATFORM};
use crate::color_control::{COLOR_CONTROL_CLUSTER_ID as COLOUR, ColorCommand};
use crate::level_control::{LEVEL_CONTROL_CLUSTER_ID as LEVEL, LevelCommand};
use crate::mesh::{Device, Eui64, Mesh, MeshError};
use crate::onoff::{ON_OFF_CLUSTER_ID as ON_OFF, OnOffCommand};

const SET_LIGHT: &str = "set_light";

/// How long a lamp takes to get to a brightness or a colour, in tenths of a
/// second. Ours: long enough not to be a jump.
const TRANSITION: u16 = 4;

/// The way to a lamp or a switch.
#[derive(Clone)]
pub struct Lamp {
    mesh: Mesh,
    address: Eui64,
    endpoint: u8,
    kind: LightKind,
}

impl Lamp {
    /// The way to `thing`, if it can be switched.
    pub fn new(mesh: Mesh, device: &Device, thing: &Thing) -> Option<Self> {
        let kind = match thing.what {
            What::Light(kind) => kind,
            What::Switch => LightKind {
                dims: false,
                colour: None,
            },
            _ => return None,
        };
        Some(Self {
            mesh,
            address: device.address,
            endpoint: thing.endpoint,
            kind,
        })
    }

    async fn send(&self, cluster: u16, id: u8, payload: &[u8]) -> Result<(), ControlError> {
        let sent = self
            .mesh
            .command(self.address, self.endpoint, cluster, id, payload)
            .await;
        sent.map_err(|error| match error {
            MeshError::Refused => ControlError::NotSupported,
            error => ControlError::Unreachable(error.to_string()),
        })
    }

    async fn switch(&self, command: OnOffCommand) -> Result<(), ControlError> {
        let payload = command.encode_payload();
        self.send(ON_OFF, command.command_id(), &payload).await
    }

    /// Switch it on, at this brightness if it can be dimmed.
    async fn on(&self, brightness: Option<u8>) -> Result<(), ControlError> {
        let Some(brightness) = brightness.filter(|_| self.kind.dims) else {
            return self.switch(OnOffCommand::On).await;
        };
        // "with On/Off": it goes on with this one.
        let command = LevelCommand::MoveToLevel {
            level: level(brightness),
            transition_time: TRANSITION,
            with_on_off: true,
        };
        let payload = command.encode_payload();
        self.send(LEVEL, command.command_id(), &payload).await
    }

    async fn show(&self, look: Look) -> Result<(), ControlError> {
        let colour = self.kind.colour.ok_or(ControlError::NotSupported)?;
        let command = match look.colour {
            Shade::Mired(mired) if colour.has_temperature() => {
                ColorCommand::MoveToColorTemperature {
                    color_temp_mireds: mired.max(colour.coldest).min(colour.warmest),
                    transition_time: TRANSITION,
                }
            }
            Shade::Point(x, y) if colour.has_xy() => ColorCommand::MoveToColor {
                color_x: x,
                color_y: y,
                transition_time: TRANSITION,
            },
            _ => return Err(ControlError::NotSupported),
        };
        // First on: a lamp that is off takes no colour (ZCL revision 8,
        // 5.2.2.2.1.10).
        self.on(look.brightness).await?;
        let payload = command.encode_payload();
        self.send(COLOUR, command.command_id(), &payload).await
    }
}

impl Control for Lamp {
    fn command(&self, command: Command) -> BoxFuture<'_, Result<(), ControlError>> {
        Box::pin(async move {
            if let Command::TurnOn { brightness, .. } = command {
                self.on(brightness.map(Into::into)).await
            } else if command == Command::TurnOff {
                self.switch(OnOffCommand::Off).await
            } else {
                Err(ControlError::NotSupported)
            }
        })
    }
}

/// How a lamp is to look.
#[derive(Clone, Copy)]
struct Look {
    brightness: Option<u8>,
    colour: Shade,
}

#[derive(Clone, Copy)]
enum Shade {
    /// White, in mired.
    Mired(u16),
    /// A point of the CIE diagram, 65536 for 1.
    Point(u16, u16),
}

/// Register `zigbee.set_light` with the home.
pub fn register(home: &Home, lamps: &Lamps) {
    let lamps = lamps.clone();
    let handler = service_handler(move |call| {
        let lamps = lamps.clone();
        async move {
            let (ids, look) = read(&call.data).map_err(invalid)?;
            let mut asked = Vec::new();
            for id in ids {
                let lamp = lamps.lock().get(&id).cloned();
                let lamp = lamp.ok_or_else(|| invalid(format!("knows no lamp `{id}`")))?;
                asked.push((id, lamp));
            }
            let mut failed = Vec::new();
            for (id, lamp) in asked {
                if let Err(error) = lamp.show(look).await {
                    failed.push(format!("{id}: {error}"));
                }
            }
            if failed.is_empty() {
                Ok(None)
            } else {
                Err(HassError::Other(failed.join("; ")))
            }
        }
    });
    let schema = Arc::new(|data: &Value| {
        read(data).map_err(invalid)?;
        Ok(data.clone())
    });
    home.services().register(
        PLATFORM,
        SET_LIGHT,
        handler,
        Some(schema),
        SupportsResponse::None,
    );
}

pub fn unregister(home: &Home) {
    home.services().remove(PLATFORM, SET_LIGHT);
}

fn invalid(why: impl std::fmt::Display) -> HassError {
    HassError::ServiceValidationError(format!("{PLATFORM}.{SET_LIGHT} {why}"))
}

/// The lamps and the look in the data of a call.
fn read(data: &Value) -> Result<(Vec<String>, Look), String> {
    const KNOWN: [&str; 4] = ["entity_id", "brightness", "color_temp_kelvin", "xy_color"];
    let fields = data.as_object().ok_or("takes names with values")?;
    if let Some(name) = fields.keys().find(|name| !KNOWN.contains(&name.as_str())) {
        return Err(format!("does not take `{name}`"));
    }
    let ids = match fields.get("entity_id") {
        Some(Value::String(id)) => vec![id.clone()],
        Some(Value::Array(ids)) => ids
            .iter()
            .map(|id| id.as_str().map(str::to_owned))
            .collect::<Option<_>>()
            .ok_or("takes a list of entity ids")?,
        _ => return Err("needs an `entity_id`".to_owned()),
    };
    let brightness = match fields.get("brightness") {
        None => None,
        Some(value) => {
            let value = value.as_u64().and_then(|value| u8::try_from(value).ok());
            let value = value.filter(|value| *value > 0);
            Some(value.ok_or("takes a `brightness` from 1 to 255")?)
        }
    };
    let colour = match (fields.get("color_temp_kelvin"), fields.get("xy_color")) {
        (Some(kelvin), None) => {
            let mired = kelvin.as_u64().and_then(|kelvin| {
                // Rounded to the nearest one.
                u16::try_from((1_000_000 + kelvin / 2).checked_div(kelvin)?).ok()
            });
            Shade::Mired(mired.ok_or("takes a `color_temp_kelvin` above 15")?)
        }
        (None, Some(point)) => {
            // The nearest of the numbers there are.
            let part = |place: usize| {
                let value = point.get(place)?.as_f64()?;
                (0..=0xfeff_u16).find(|part| f64::from(*part) + 0.5 > value * 65_536.0)
            };
            let is_point = point.as_array().is_some_and(|parts| parts.len() == 2);
            let is_positive =
                |place: usize| point[place].as_f64().is_some_and(|value| value >= 0.0);
            let point = part(0)
                .zip(part(1))
                .filter(|_| is_point && is_positive(0) && is_positive(1));
            let (x, y) = point.ok_or("takes two numbers from 0 to 0.99 for `xy_color`")?;
            Shade::Point(x, y)
        }
        _ => return Err("takes either `color_temp_kelvin` or `xy_color`".to_owned()),
    };
    Ok((ids, Look { brightness, colour }))
}
