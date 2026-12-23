// SPDX-License-Identifier: Apache-2.0
//! The devices of a [`Mesh`] in the [`Home`].
//!
//! A device that has told what it is becomes entities, what it reports becomes
//! their states, and what the home wants of it becomes commands. Only the
//! device says what its state is. One that cannot be reached is `unavailable`,
//! and `unknown` from when it is back until it has said how it is.
//!
//! | What a device serves | in the home |
//! |---|---|
//! | On/Off, and it is a lamp | `light`, with `brightness`, `color_temp_kelvin` and `xy_color` as far as it has them |
//! | On/Off, and it is none | `switch` |
//! | IAS Zone | `binary_sensor`: `opening`, `motion`, `smoke`, `moisture`, `carbon_monoxide`, `vibration` |
//! | Occupancy Sensing | `binary_sensor`: `occupancy` |
//! | Temperature, Relative Humidity, Illuminance | `sensor` in °C, % and lx |
//! | Power Configuration | `sensor`: `battery` in %, once the device has told a value |
//! | *uses* On/Off, Level Control, Scenes | `event`, and [`EVENT`] on the bus |
//!
//! # Buttons
//!
//! Whenever a button is pressed, the bus of the home has an event of the type
//! [`EVENT`] with these data, for an automation to begin with:
//!
//! ```yaml
//! triggers:
//!   - trigger: event
//!     event_type: zigbee_event
//!     event_data:
//!       entity_id: event.button_in_the_hall
//!       event_type: toggle
//! ```
//!
//! `event_type` is one of [`EVENT_TYPES`]. The state of the entity is the time
//! it was pressed last, as Home Assistant has it (`components/event`, release
//! 2026.5.2).
//!
//! # Colours
//!
//! The home has no command for the colour of a lamp yet, so there is a service
//! for that here: `zigbee.set_light` takes an `entity_id` or a list of them, and
//! `color_temp_kelvin` or `xy_color`, and `brightness` if wanted. It switches
//! the lamp on, because a lamp that is off takes no colour.

mod entities;
mod lights;

use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

use cave_home_hub::{Attributes, Context, Control, Event, EventOrigin, Home, Refused};
use parking_lot::Mutex;
use serde_json::json;
use time::OffsetDateTime;
use time::macros::format_description;
use tokio::sync::mpsc::UnboundedReceiver;
use tokio::sync::oneshot;
use tokio::task::JoinHandle;

use crate::mesh::{Device, Eui64, Mesh, MeshEvent};
use crate::zcl::data_type::AttributeValue;
use entities::{Thing, What};

pub use entities::EVENT_TYPES;

/// The name of this device family in the home.
pub const PLATFORM: &str = "zigbee";
/// The type of the events on the bus of the home that buttons fire.
pub const EVENT: &str = "zigbee_event";

/// The Zigbee devices of a home, from the start to the stop.
///
/// It is to be [stopped](Self::stop), before the network and the home are. One
/// that is only dropped ends as well.
#[derive(Debug)]
pub struct Zigbee {
    stop: oneshot::Sender<()>,
    running: JoinHandle<()>,
}

/// The lamps by their entity ids, for the service.
type Lamps = Arc<Mutex<HashMap<String, lights::Lamp>>>;

/// An entity that has been added.
struct Added {
    entity_id: String,
    thing: Thing,
}

/// What has been told about a device.
#[derive(Default)]
struct Told {
    entities: Vec<Added>,
    /// By endpoint, cluster and attribute.
    values: BTreeMap<(u8, u16, u16), AttributeValue>,
    device: Option<Device>,
    available: bool,
}

struct Adapter {
    home: Home,
    mesh: Mesh,
    devices: HashMap<Eui64, Told>,
    lamps: Lamps,
}

impl Zigbee {
    /// Keep `home` up to date with the devices of `mesh`, until it is stopped
    /// or one of the two ends. It runs on the runtime this is called on.
    #[must_use = "it ends when nobody holds it"]
    pub fn start(home: Home, mesh: Mesh) -> Self {
        let (stop, stopped) = oneshot::channel();
        let lamps = Lamps::default();
        lights::register(&home, &lamps);
        let adapter = Adapter {
            home,
            mesh,
            devices: HashMap::new(),
            lamps,
        };
        Self {
            stop,
            running: tokio::spawn(adapter.run(stopped)),
        }
    }

    /// Stop, and wait until nothing of it runs any more. The devices stay in
    /// the home and are `unavailable`.
    pub async fn stop(self) {
        // Nobody hears it if it has ended already.
        let _ = self.stop.send(());
        if let Err(error) = self.running.await {
            tracing::error!(target: "cave_home_zigbee", "the Zigbee devices ended: {error}");
        }
    }
}

impl Adapter {
    async fn run(mut self, stopped: oneshot::Receiver<()>) {
        let (known, events) = self.mesh.subscribe();
        // The only error is that the home has stopped, and then this is over.
        if self.begin(known).is_ok() {
            tokio::select! {
                _ = stopped => {}
                Err(_) = self.follow(events) => {}
                else => {}
            }
        }
        lights::unregister(&self.home);
        let entities = self.devices.values().flat_map(|told| &told.entities);
        for Added { entity_id, .. } in entities {
            if self.home.set_available(entity_id, false).is_err() {
                return;
            }
        }
    }

    fn begin(&mut self, known: Vec<(Device, bool)>) -> Result<(), Refused> {
        for (device, available) in known {
            let address = device.address;
            self.device(device)?;
            self.available(address, available)?;
        }
        Ok(())
    }

    /// Take what the network tells, until it ends.
    async fn follow(&mut self, mut events: UnboundedReceiver<MeshEvent>) -> Result<(), Refused> {
        while let Some(event) = events.recv().await {
            match event {
                MeshEvent::Device(device) => self.device(device)?,
                MeshEvent::Available { address, available } => {
                    self.available(address, available)?;
                }
                MeshEvent::Removed(address) => self.removed(address)?,
                MeshEvent::Value {
                    address,
                    endpoint,
                    cluster,
                    attribute,
                    value,
                } => self.value(address, (endpoint, cluster, attribute), value)?,
                MeshEvent::Command {
                    address,
                    endpoint,
                    cluster,
                    command,
                    payload,
                } => self.command(address, endpoint, cluster, command, &payload)?,
            }
        }
        Ok(())
    }

    /// A device has told what it is: add its entities, or bring what has
    /// changed about them.
    fn device(&mut self, device: Device) -> Result<(), Refused> {
        let told = self.devices.entry(device.address).or_default();
        let has_battery = told.values.keys().any(|place| entities::is_battery(*place));
        let things = entities::things(&device, has_battery);
        let mut added = Vec::new();
        for thing in things {
            let lamp = lights::Lamp::new(self.mesh.clone(), &device, &thing);
            let control: Option<Arc<dyn Control>> = match (&thing.what, &lamp) {
                (What::Light(_) | What::Switch, Some(lamp)) => Some(Arc::new(lamp.clone())),
                _ => None,
            };
            let entity = entities::entity(&device, &thing);
            let entity_id = match self.home.add_entity(entity, control) {
                Ok(entity_id) => entity_id,
                Err(Refused::Stopped) => return Err(Refused::Stopped),
                Err(error) => {
                    tracing::error!(target: "cave_home_zigbee", "{error}");
                    continue;
                }
            };
            if let (What::Light(_), Some(lamp)) = (&thing.what, lamp) {
                self.lamps.lock().insert(entity_id.clone(), lamp);
            }
            added.push(Added { entity_id, thing });
        }
        // What it is not any more goes.
        for before in &told.entities {
            if !added.iter().any(|now| now.entity_id == before.entity_id) {
                self.lamps.lock().remove(&before.entity_id);
                ended(self.home.remove_entity(&before.entity_id))?;
            }
        }
        told.entities = added;
        told.device = Some(device);
        for added in &told.entities {
            if told.available {
                show(&self.home, told, added)?;
            } else {
                ended(self.home.set_available(&added.entity_id, false))?;
            }
        }
        Ok(())
    }

    fn available(&mut self, address: Eui64, available: bool) -> Result<(), Refused> {
        let Some(told) = self.devices.get_mut(&address) else {
            return Ok(());
        };
        told.available = available;
        if !available {
            // It may be otherwise when it is back.
            told.values.retain(|place, _| entities::is_battery(*place));
        }
        for added in &told.entities {
            ended(self.home.set_available(&added.entity_id, available))?;
            if available {
                show(&self.home, told, added)?;
            }
        }
        Ok(())
    }

    fn removed(&mut self, address: Eui64) -> Result<(), Refused> {
        let told = self.devices.remove(&address);
        for Added { entity_id, .. } in told.into_iter().flat_map(|told| told.entities) {
            self.lamps.lock().remove(&entity_id);
            ended(self.home.remove_entity(&entity_id))?;
        }
        Ok(())
    }

    fn value(
        &mut self,
        address: Eui64,
        place: (u8, u16, u16),
        value: AttributeValue,
    ) -> Result<(), Refused> {
        let told = self.devices.entry(address).or_default();
        let is_first = told.values.insert(place, value).is_none();
        if is_first && entities::is_battery(place) {
            if let Some(device) = told.device.clone() {
                // Now it is known that it has one that it can measure.
                return self.device(device);
            }
        }
        let told = &*told;
        if !told.available {
            return Ok(());
        }
        let concerned = |added: &&Added| {
            let thing = &added.thing;
            thing.endpoint == place.0 && thing.what.shows(place.1, place.2)
        };
        for added in told.entities.iter().filter(concerned) {
            show(&self.home, told, added)?;
        }
        Ok(())
    }

    fn command(
        &self,
        address: Eui64,
        endpoint: u8,
        cluster: u16,
        command: u8,
        payload: &[u8],
    ) -> Result<(), Refused> {
        let Some(told) = self.devices.get(&address) else {
            return Ok(());
        };
        let is_button =
            |added: &&Added| added.thing.endpoint == endpoint && added.thing.what == What::Button;
        let Some(button) = told.entities.iter().find(is_button) else {
            return Ok(());
        };
        let Some(pressed) = entities::pressed(cluster, command, payload) else {
            return Ok(());
        };
        let mut attributes = Attributes::from([
            ("event_types".to_owned(), json!(EVENT_TYPES)),
            ("device_class".to_owned(), json!("button")),
            ("event_type".to_owned(), json!(pressed.event_type)),
        ]);
        if let Some(scene) = pressed.scene {
            attributes.insert("scene".to_owned(), json!(scene));
        }
        ended(self.home.report(&button.entity_id, &now(), attributes))?;
        let mut data = json!({
            "entity_id": button.entity_id,
            "device": address.to_string(),
            "endpoint": endpoint,
            "event_type": pressed.event_type,
        });
        if let Some(scene) = pressed.scene {
            data["scene"] = json!(scene);
        }
        let event = Event::new(EVENT.to_owned(), data, EventOrigin::Local, Context::new());
        self.home.bus().fire(event);
        Ok(())
    }
}

/// Report how an entity is, as far as the device has told.
fn show(home: &Home, told: &Told, added: &Added) -> Result<(), Refused> {
    let value =
        |cluster: u16, attribute: u16| told.values.get(&(added.thing.endpoint, cluster, attribute));
    match entities::state(&added.thing.what, &value) {
        Some((state, attributes)) => ended(home.report(&added.entity_id, &state, attributes)),
        None => Ok(()),
    }
}

/// Whether the home has stopped. Any other refusal is about one entity, which
/// somebody else has removed.
fn ended(done: Result<(), Refused>) -> Result<(), Refused> {
    match done {
        Err(Refused::Stopped) => Err(Refused::Stopped),
        Err(error) => {
            tracing::debug!(target: "cave_home_zigbee", "{error}");
            Ok(())
        }
        Ok(()) => Ok(()),
    }
}

/// The time, as Home Assistant writes that of an event: in UTC and to the
/// millisecond (`EventEntity.state`, `components/event/__init__.py`).
fn now() -> String {
    let format = format_description!(
        "[year]-[month]-[day]T[hour]:[minute]:[second].[subsecond digits:3]+00:00"
    );
    // The parts of the time that are asked for are always there.
    OffsetDateTime::now_utc().format(format).unwrap_or_default()
}
