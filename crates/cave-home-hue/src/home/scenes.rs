// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 cave-home contributors
// Source: home-assistant/core@2026.5.2 homeassistant/components/hue/scene.py
// Source: home-assistant/core@2026.5.2 homeassistant/components/hue/services.yaml (activate_scene)
// Source: home-assistant/core@2026.5.2 homeassistant/components/scene/__init__.py (turn_on)
//! Choosing a scene of the Hue app: `scene.turn_on`, and `hue.activate_scene`
//! with everything Hue has for it.
//!
//! The home has no scenes of its own yet, so these services come with the
//! lamps and go with them. A `scene.turn_on` that somebody else has registered
//! stays as it is.

use super::light::{LONGEST_TRANSITION, Now, milliseconds};
use super::link::Link;
use super::view::PLATFORM;
use cave_home_automation::service::service_handler;
use cave_home_automation::state::valid_entity_id;
use cave_home_automation::{HassError, SupportsResponse};
use cave_home_hub::{ControlError, Home};
use parking_lot::Mutex;
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::ops::RangeInclusive;
use std::sync::Arc;
use std::time::Duration;

/// The services, each with what it takes besides whom it is for.
const SERVICES: [(&str, &str, &[&str]); 2] = [
    ("scene", "turn_on", &["transition"]),
    (
        "hue",
        "activate_scene",
        &["transition", "dynamic", "speed", "brightness"],
    ),
];

const TARGETS: [&str; 3] = ["entity_id", "area_id", "device_id"];

/// The way to each scene, by its entity id.
pub type Scenes = Arc<Mutex<BTreeMap<String, SceneWay>>>;

/// The way to a scene.
#[derive(Clone)]
pub struct SceneWay {
    pub link: Arc<Link>,
    /// The id of its resource.
    pub id: String,
    /// Whether it changes with the time of the day by itself.
    pub is_smart: bool,
    pub now: Arc<Mutex<Now>>,
}

/// How a scene is to be shown. What is `None` is as the scene has it.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
struct Wanted {
    transition: Option<Duration>,
    /// Whether the lamps go on changing among the colours of the scene.
    is_dynamic: bool,
    /// How fast they do, from 0 to 1. It stays with the scene.
    speed: Option<f64>,
    /// In percent.
    brightness: Option<f64>,
}

impl SceneWay {
    async fn choose(&self, wanted: Wanted) -> Result<(), ControlError> {
        if self.is_smart {
            let body = json!({"recall": {"action": "activate"}});
            self.link.send("smart_scene", &self.id, body).await?;
        } else {
            if let Some(speed) = wanted.speed {
                let body = json!({ "speed": speed });
                self.link.send("scene", &self.id, body).await?;
            }
            let action = if wanted.is_dynamic {
                "dynamic_palette"
            } else {
                "active"
            };
            let mut recall = json!({ "action": action });
            if let Some(transition) = wanted.transition {
                let duration = milliseconds(transition).min(LONGEST_TRANSITION);
                recall["duration"] = json!(duration);
            }
            if let Some(brightness) = wanted.brightness {
                recall["dimming"] = json!({ "brightness": brightness });
            }
            let body = json!({ "recall": recall });
            self.link.send("scene", &self.id, body).await?;
        }
        self.now.lock().chosen = Some(super::shown::now());
        self.link.chosen.notify_one();
        Ok(())
    }
}

/// The services this adapter has added to a home, for as long as this is
/// there.
pub struct Services {
    home: Home,
    added: Vec<(&'static str, &'static str)>,
}

impl Services {
    pub fn add_to(home: &Home, scenes: &Scenes) -> Self {
        let mut added = Vec::new();
        for (domain, service, takes) in SERVICES {
            if home.services().has_service(domain, service) {
                continue;
            }
            let read = move |data: &Value| {
                Call::read(data, takes).map_err(|why| {
                    HassError::ServiceValidationError(format!("{domain}.{service} {why}"))
                })
            };
            let (ways, of) = (scenes.clone(), home.clone());
            let handler = service_handler(move |call| {
                let (ways, home) = (ways.clone(), of.clone());
                async move {
                    let call = read(&call.data)?;
                    let chosen = call.scenes(&home, &ways);
                    // The bridge takes one after the other anyway.
                    let mut failed = Vec::new();
                    for (id, way) in chosen {
                        if let Err(error) = way.choose(call.wanted).await {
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
            let schema = Arc::new(move |data: &Value| read(data).map(|_| data.clone()));
            let response = SupportsResponse::None;
            home.services()
                .register(domain, service, handler, Some(schema), response);
            added.push((domain, service));
        }
        Self {
            home: home.clone(),
            added,
        }
    }
}

impl Drop for Services {
    fn drop(&mut self) {
        for (domain, service) in &self.added {
            self.home.services().remove(domain, service);
        }
    }
}

/// A call of one of the services.
struct Call {
    /// `None` for all scenes.
    entities: Option<Vec<String>>,
    rooms: Vec<String>,
    devices: Vec<String>,
    wanted: Wanted,
}

impl Call {
    /// # Errors
    /// What is wrong with it: the rest of a sentence that begins with the name
    /// of the service.
    fn read(data: &Value, takes: &[&str]) -> Result<Self, String> {
        let given = |name: &str| data.get(name).filter(|value| !value.is_null());
        let mut names = data.as_object().into_iter().flat_map(|data| data.keys());
        if let Some(name) =
            names.find(|name| !takes.contains(&name.as_str()) && !TARGETS.contains(&name.as_str()))
        {
            return Err(format!("does not take `{name}`"));
        }
        let number = |name: &str, within: RangeInclusive<f64>| {
            let number = given(name).map(|value| {
                let text = value.as_str().and_then(|text| text.trim().parse().ok());
                let number = value.as_f64().or(text);
                number
                    .filter(|number| within.contains(number))
                    .ok_or_else(|| {
                        let (least, most) = (within.start(), within.end());
                        format!("takes a number from {least} to {most} for `{name}`")
                    })
            });
            number.transpose()
        };
        let ids = |name| given(name).map(list).transpose();
        let entities = ids("entity_id")?.map(|ids| {
            let small = ids.into_iter().map(|id| id.to_lowercase());
            small.collect::<Vec<_>>()
        });
        let (rooms, devices) = (ids("area_id")?, ids("device_id")?);
        let is_all = entities.as_ref().is_some_and(|ids| *ids == ["all"]);
        let is_none = entities.as_ref().is_some_and(|ids| *ids == ["none"]);
        let are_ids = entities.iter().flatten().all(|id| valid_entity_id(id));
        let is_for_nobody = entities.is_none() && rooms.is_none() && devices.is_none();
        if is_for_nobody || !(is_all || is_none || are_ids) {
            return Err("needs an `entity_id`, an `area_id` or a `device_id`".to_owned());
        }
        let is_dynamic = match given("dynamic") {
            None => false,
            Some(value) => value
                .as_bool()
                .ok_or("takes `true` or `false` for `dynamic`")?,
        };
        Ok(Self {
            entities: (!is_all).then(|| entities.unwrap_or_default()),
            rooms: rooms.unwrap_or_default(),
            devices: devices.unwrap_or_default(),
            wanted: Wanted {
                transition: number("transition", 0.0..=6553.0)?.map(Duration::from_secs_f64),
                is_dynamic,
                speed: number("speed", 0.0..=100.0)?.map(|percent| percent / 100.0),
                brightness: number("brightness", 1.0..=255.0)?
                    .map(|brightness| brightness / 255.0 * 100.0),
            },
        })
    }

    /// The scenes it is for. The log names those that are not there.
    fn scenes(&self, home: &Home, ways: &Scenes) -> Vec<(String, SceneWay)> {
        let ways = ways.lock();
        let is_meant = |id: &String| {
            let Some(entities) = &self.entities else {
                return true;
            };
            let room = home.entities().area_of(id).map(|room| room.id);
            let device = home.entities().get(id).and_then(|entity| entity.device_id);
            entities.contains(id)
                || room.is_some_and(|room| self.rooms.contains(&room))
                || device.is_some_and(|device| self.devices.contains(&device))
        };
        // Its id may be that of something else by now.
        let is_there = |id: &String, way: &SceneWay| {
            let known = home.entities().get(id);
            known.is_some_and(|known| known.platform == PLATFORM && known.unique_id == way.id)
                && !home.states().is_state(id, "unavailable")
        };
        let chosen: Vec<(String, SceneWay)> = ways
            .iter()
            .filter(|(id, way)| is_meant(id) && is_there(id, way))
            .map(|(id, way)| (id.clone(), way.clone()))
            .collect();
        drop(ways);
        for id in self.entities.iter().flatten().filter(|id| *id != "none") {
            if !chosen.iter().any(|(known, _)| known == id) {
                tracing::warn!(
                    target: "cave_home_hue",
                    "the scene {id} is missing or not available"
                );
            }
        }
        chosen
    }
}

/// One text, several with commas between them, or a list.
fn list(given: &Value) -> Result<Vec<String>, String> {
    let wrong = || "needs an `entity_id`, an `area_id` or a `device_id` that is one".to_owned();
    match given {
        Value::String(text) => Ok(text.split(',').map(|id| id.trim().to_owned()).collect()),
        Value::Array(list) => list
            .iter()
            .map(|id| id.as_str().map(str::to_owned).ok_or_else(wrong))
            .collect(),
        _ => Err(wrong()),
    }
}
