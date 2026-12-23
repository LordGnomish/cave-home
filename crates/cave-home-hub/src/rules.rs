// SPDX-License-Identifier: Apache-2.0
//! What the home does for its rules: it tells them when it starts and stops,
//! and which rooms and devices there are.

use crate::home::{Inner, PATIENCE};
use cave_home_automation::template::places::{Area, Device, Entity, Places};
use cave_home_automation::{Context, EventOrigin};
use cave_home_core::DeviceEntry;
use serde_json::{Map, Value, json};
use std::sync::{Arc, Weak};
use std::time::Duration;
use tokio::runtime::Runtime;

/// How long after its start the home tells the rules that it has started.
/// Until then the program adds the rules, and the devices have a moment to
/// answer: before that, every lamp is `unavailable`. Home Assistant tells it
/// when all of its parts are set up, which nobody here says.
const SETTLING: Duration = Duration::from_secs(10);

/// How often the stop looks whether the rules for it are done.
const LOOK: Duration = Duration::from_millis(5);

/// The two events of a start, one after the other, and that of a stop
/// (`const.py`, release 2026.5.2).
const START: [&str; 2] = ["homeassistant_start", "homeassistant_started"];
const STOP: &str = "homeassistant_stop";

impl Inner {
    /// Offer the rules what they need of the home.
    pub fn serve_rules(self: &Arc<Self>, runtime: &Runtime) {
        self.engine.offer_services();
        self.states.set_places(Rooms(Arc::downgrade(self)));
        let (home, settled) = (Arc::downgrade(self), self.states.clock().sleep(SETTLING));
        runtime.spawn(async move {
            settled.await;
            if let Some(home) = home.upgrade() {
                for event in START {
                    home.tell(event);
                }
            }
        });
    }

    fn tell(&self, event: &str) {
        self.bus.in_turn(&mut || {
            self.bus
                .fire_parts(event, json!({}), EventOrigin::Local, Context::new());
        });
    }

    /// Tell the rules that the home stops, and wait for what they do then, but
    /// not for ever. What rules were doing before ends.
    pub fn tell_the_stop(&self, runtime: &Runtime) {
        let is_heard = |(event, count): &(String, usize)| event == STOP && *count > 0;
        if !self.bus.async_listeners().iter().any(is_heard) {
            return;
        }
        self.engine.end_runs();
        self.tell(STOP);
        let done = async {
            while self.engine.is_at_work() {
                tokio::time::sleep(LOOK).await;
            }
        };
        let is_done = runtime.block_on(async { tokio::time::timeout(PATIENCE, done).await });
        if is_done.is_err() {
            tracing::warn!(
                target: "cave_home_hub",
                "a rule for the stop of the home takes too long, and the home stops without it"
            );
        }
    }
}

/// The rooms and devices of the home as they are when a template asks.
struct Rooms(Weak<Inner>);

impl Places for Rooms {
    fn areas(&self) -> Vec<Area> {
        let areas = self.0.upgrade().map(|home| home.known.read().areas.list());
        let area = |area: cave_home_core::AreaEntry| Area {
            id: area.id,
            name: area.name,
        };
        areas.into_iter().flatten().map(area).collect()
    }

    fn devices(&self) -> Vec<Device> {
        let devices = self.0.upgrade();
        let devices = devices.map(|home| home.known.read().devices.list());
        devices.into_iter().flatten().map(device).collect()
    }

    fn entities(&self) -> Vec<Entity> {
        let entities = self.0.upgrade();
        let entities = entities.map(|home| home.known.read().entities.list());
        let entity = |entity: cave_home_core::RegistryEntry| Entity {
            entity_id: entity.entity_id,
            device_id: entity.device_id,
            area_id: entity.area_id,
        };
        entities.into_iter().flatten().map(entity).collect()
    }
}

fn device(device: DeviceEntry) -> Device {
    let name = device.display_name().map(str::to_owned);
    let area_id = device.area_id.clone();
    let id = device.id.clone();
    // The fields have the names that Home Assistant gives them. Those without
    // a value are not among them, which a template cannot tell from nothing.
    let attributes = match serde_json::to_value(device) {
        Ok(Value::Object(attributes)) => attributes,
        _ => Map::new(),
    };
    Device {
        id,
        name,
        area_id,
        attributes,
    }
}
