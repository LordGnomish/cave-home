// SPDX-License-Identifier: Apache-2.0
//! The rooms and devices of a home in a template: `area_entities('Kitchen')`.
//!
//! The engine knows neither. A home that has them says so
//! ([`StateMachine::set_places`](crate::state::StateMachine::set_places)).
//!
//! # Upstream: `homeassistant/helpers/template/extensions/{areas,devices}.py`

use minijinja::value::{Rest, Value};
use minijinja::{Environment, Error};
use serde_json::{Map, Value as Json};

use super::python::{error, is_equal};
use super::states::{Home, there};
use crate::state::valid_entity_id;

/// A room, which Home Assistant calls an area.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Area {
    pub id: String,
    pub name: String,
}

/// A device, as templates see it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Device {
    pub id: String,
    /// What a person calls it, or else what it calls itself.
    pub name: Option<String>,
    pub area_id: Option<String>,
    /// What `device_attr` answers: `manufacturer`, `model` and the like.
    pub attributes: Map<String, Json>,
}

/// Where an entity belongs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entity {
    pub entity_id: String,
    pub device_id: Option<String>,
    /// Its own room, not that of its device.
    pub area_id: Option<String>,
}

/// What a home knows about its rooms and devices. It is asked each time.
pub trait Places: Send + Sync {
    fn areas(&self) -> Vec<Area>;
    fn devices(&self) -> Vec<Device>;
    fn entities(&self) -> Vec<Entity>;

    /// One device by its id. A home that can find it without a look at all of
    /// them says how: this is asked at each change of an entity.
    fn device(&self, id: &str) -> Option<Device> {
        self.devices().into_iter().find(|device| device.id == id)
    }

    /// One entity by its id, for which the same holds.
    fn entity(&self, id: &str) -> Option<Entity> {
        self.entities().into_iter().find(|e| e.entity_id == id)
    }
}

/// One look at all of them.
struct Look {
    areas: Vec<Area>,
    devices: Vec<Device>,
    entities: Vec<Entity>,
}

impl Look {
    fn at(home: &Home) -> Result<Self, Error> {
        let home = there(home)?;
        let places = home.places();
        Ok(Self {
            areas: places.map(Places::areas).unwrap_or_default(),
            devices: places.map(Places::devices).unwrap_or_default(),
            entities: places.map(Places::entities).unwrap_or_default(),
        })
    }

    fn device(&self, id: &str) -> Option<&Device> {
        self.devices.iter().find(|device| device.id == id)
    }

    fn entity(&self, id: &str) -> Option<&Entity> {
        let is_it = |entity: &&Entity| entity.entity_id == id;
        self.entities
            .iter()
            .find(is_it)
            .filter(|_| valid_entity_id(id))
    }

    fn device_of(&self, entity_id: &str) -> Option<&Device> {
        self.device(self.entity(entity_id)?.device_id.as_deref()?)
    }

    /// The room `what` names: the name of a room, an entity or a device.
    fn area_id(&self, what: &str) -> Option<String> {
        let folded = |name: &str| name.to_lowercase().replace(' ', "");
        let named = |area: &&Area| folded(&area.name) == folded(what);
        if let Some(area) = self.areas.iter().find(named) {
            return Some(area.id.clone());
        }
        if let Some(entity) = self.entity(what) {
            let of_device = || self.device_of(what)?.area_id.clone();
            if entity.area_id.is_some() || entity.device_id.is_some() {
                return entity.area_id.clone().or_else(of_device);
            }
        }
        self.device(what)?.area_id.clone()
    }

    fn area_name(&self, what: &str) -> Option<String> {
        let name = |id: &str| {
            let area = self.areas.iter().find(|area| area.id == id)?;
            Some(area.name.clone())
        };
        name(what).or_else(|| {
            let entity = self.entity(what).and_then(|entity| entity.area_id.clone());
            let device = || self.device_of(what).or_else(|| self.device(what));
            let area = entity.or_else(|| device()?.area_id.clone())?;
            name(&area)
        })
    }

    /// The room that has `what` as its id or its name.
    fn area(&self, what: &str) -> Option<String> {
        if self.area_name(what).is_some() {
            Some(what.to_owned())
        } else {
            self.area_id(what)
        }
    }

    fn area_entities(&self, what: &str) -> Vec<String> {
        let Some(area) = self.area(what) else {
            return Vec::new();
        };
        let is_there = |of: &Option<String>| of.as_deref() == Some(area.as_str());
        let own = self
            .entities
            .iter()
            .filter(|entity| is_there(&entity.area_id));
        let devices = self
            .devices
            .iter()
            .filter(|device| is_there(&device.area_id));
        let theirs = devices.flat_map(|device| {
            self.entities.iter().filter(|entity| {
                entity.area_id.is_none() && entity.device_id.as_ref() == Some(&device.id)
            })
        });
        own.chain(theirs)
            .map(|entity| entity.entity_id.clone())
            .collect()
    }

    fn area_devices(&self, what: &str) -> Vec<String> {
        let area = self.area(what);
        let devices = self.devices.iter();
        devices
            .filter(|device| area.is_some() && device.area_id == area)
            .map(|device| device.id.clone())
            .collect()
    }

    fn device_id(&self, what: &str) -> Option<String> {
        if let Some(entity) = self.entity(what) {
            return entity.device_id.clone();
        }
        let named = |device: &&Device| device.name.as_deref() == Some(what);
        Some(self.devices.iter().find(named)?.id.clone())
    }

    fn attribute(&self, what: &str, name: &str) -> Value {
        let device = if what.contains('.') {
            self.device_id(what).and_then(|id| self.device(&id))
        } else {
            self.device(what)
        };
        let Some(device) = device else {
            return Value::from(());
        };
        match name {
            "id" => Value::from(device.id.clone()),
            "area_id" => Value::from(device.area_id.clone()),
            _ => Value::from_serialize(device.attributes.get(name)),
        }
    }
}

type Ask = fn(&Look, &str) -> Value;

/// Puts the functions of this file into `env`, for the rooms of `home`.
pub fn register(env: &mut Environment<'static>, home: &Home) {
    let look = home.clone();
    env.add_function("areas", move || -> Result<Vec<String>, Error> {
        let areas = Look::at(&look)?.areas;
        Ok(areas.into_iter().map(|area| area.id).collect())
    });
    let functions: [(&str, Ask); 7] = [
        ("area_id", |look, what| Value::from(look.area_id(what))),
        ("area_name", |look, what| Value::from(look.area_name(what))),
        ("area_entities", |look, what| {
            Value::from(look.area_entities(what))
        }),
        ("area_devices", |look, what| {
            Value::from(look.area_devices(what))
        }),
        ("device_id", |look, what| Value::from(look.device_id(what))),
        ("device_name", |look, what| {
            let device = look.device(what).or_else(|| look.device_of(what));
            Value::from(device.and_then(|device| device.name.clone()))
        }),
        ("device_entities", |look, what| {
            let entities = look.entities.iter();
            let of_it = entities.filter(|entity| entity.device_id.as_deref() == Some(what));
            Value::from(of_it.map(|e| e.entity_id.clone()).collect::<Vec<_>>())
        }),
    ];
    for (name, ask) in functions {
        let look = home.clone();
        let ask = move |what: Value| -> Result<Value, Error> {
            Ok(ask(&Look::at(&look)?, &what.to_string()))
        };
        env.add_function(name, ask.clone());
        env.add_filter(name, ask);
    }
    let look = home.clone();
    let attribute = move |what: Value, name: &str| -> Result<Value, Error> {
        let what = what
            .as_str()
            .ok_or_else(|| error("`device_attr` needs the id of a device or of an entity"))?;
        Ok(Look::at(&look)?.attribute(what, name))
    };
    env.add_function("device_attr", attribute.clone());
    env.add_filter("device_attr", attribute.clone());
    let is_attribute = move |what: Value, name: &str, wanted: Rest<Value>| {
        let wanted = wanted.first().cloned().unwrap_or_default();
        Ok::<bool, Error>(is_equal(&attribute(what, name)?, &wanted))
    };
    env.add_function("is_device_attr", is_attribute.clone());
    env.add_test("is_device_attr", is_attribute);
}
