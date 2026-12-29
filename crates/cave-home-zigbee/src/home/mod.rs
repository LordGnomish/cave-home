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
//! | On/Off, and it is a lamp | `light`, with `brightness`, whites and colours as far as it has them |
//! | On/Off, and it is none | `switch` |
//! | Window Covering | `cover`, with a position and slats as far as it has them |
//! | Thermostat | `climate`: `heat`, `cool`, `heat_cool`, as far as it can |
//! | Door Lock | `lock`, which asks for a code if the lock wants one |
//! | IAS Zone | `binary_sensor`: `opening`, `motion`, `smoke`, `moisture`, `carbon_monoxide`, `vibration`, `glass_break` |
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
//! 2026.12.3).
//!
//! # Lamps
//!
//! A lamp says what it can do, and `light.turn_on` and `light.turn_off` of the
//! home ask it for that: `brightness`, colours and whites, `transition`,
//! `flash`, and the effect `colorloop` if it can run through its colours by
//! itself.
//!
//! One that goes off slowly keeps its lowest level (ZCL revision 8,
//! 3.10.2.1.1). The hub remembers how bright it was and gives it that when it
//! is switched on through the home. When it is switched on by hand, or after a
//! restart of the hub, it comes back as dark as it was last.

mod climate;
mod covers;
mod entities;
mod lights;
mod locks;

use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;
use std::time::Duration;

use cave_home_hub::{Context, Control, Event, EventOrigin, Home, OwnEntity, Refused};
use serde_json::json;
use time::OffsetDateTime;
use time::macros::format_description;
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};
use tokio::sync::oneshot;
use tokio::task::JoinHandle;

use crate::mesh::{Device, Eui64, LOCK, LOCK_STATE, Mesh, MeshEvent};
use crate::zcl::data_type::AttributeValue;
use entities::{Thing, What};

pub use entities::EVENT_TYPES;

/// The name of this device family in the home.
pub const PLATFORM: &str = "zigbee";
/// The type of the events on the bus of the home that buttons fire.
pub const EVENT: &str = "zigbee_event";

/// The device behind the entity `entity_id`, if that is one of this family. It
/// need not be in the network any more.
#[must_use]
pub fn device_of(home: &Home, entity_id: &str) -> Option<Eui64> {
    let mut own = home.own_entities(PLATFORM).into_iter();
    address_of(&own.find(|own| own.id().as_deref() == Some(entity_id))?)
}

/// What the home knows of the device `address`, in the order of the entity ids.
#[must_use]
pub fn things_of(home: &Home, address: Eui64) -> Vec<OwnEntity> {
    let own = home.own_entities(PLATFORM).into_iter();
    own.filter(|own| address_of(own) == Some(address)).collect()
}

/// The address with which the unique id of an entity begins.
fn address_of(own: &OwnEntity) -> Option<Eui64> {
    own.unique_id().get(..16)?.parse().ok()
}

/// The Zigbee devices of a home, from the start to the stop.
///
/// It is to be [stopped](Self::stop), before the network and the home are. One
/// that is only dropped ends as well.
#[derive(Debug)]
pub struct Zigbee {
    stop: oneshot::Sender<()>,
    running: JoinHandle<()>,
}

/// How often things are removed that nobody expects back.
const DAY: Duration = Duration::from_secs(24 * 3600);

/// An entity that has been added.
struct Added {
    own: OwnEntity,
    thing: Thing,
}

/// What has been told about a device.
#[derive(Default)]
struct Told {
    entities: Vec<Added>,
    /// By endpoint, cluster and attribute.
    values: BTreeMap<(u8, u16, u16), AttributeValue>,
    device: Option<Device>,
    before: lights::Before,
    locks: locks::Watches,
    available: bool,
}

struct Adapter {
    home: Home,
    mesh: Mesh,
    devices: HashMap<Eui64, Told>,
    /// Tells of a lock that is to be shown otherwise.
    news: UnboundedSender<(Eui64, u8)>,
}

impl Zigbee {
    /// Keep `home` up to date with the devices of `mesh`, until it is stopped
    /// or one of the two ends. It runs on the runtime this is called on.
    ///
    /// A home has one Zigbee network. Whatever it knows from Zigbee belongs to
    /// this one.
    #[must_use = "it ends when nobody holds it"]
    pub fn start(home: Home, mesh: Mesh) -> Self {
        let (stop, stopped) = oneshot::channel();
        let (news, changed) = unbounded_channel();
        let adapter = Adapter {
            home,
            mesh,
            devices: HashMap::new(),
            news,
        };
        Self {
            stop,
            running: tokio::spawn(adapter.run(stopped, changed)),
        }
    }

    /// Stop, and wait until nothing of it runs any more. The devices stay in
    /// the home and are `unavailable`.
    pub async fn stop(self) {
        // Nobody hears it if it has ended already.
        let _ = self.stop.send(());
        if let Err(error) = self.running.await {
            tracing::error!(
                target: "cave_home_zigbee",
                "the Zigbee devices ended: {error} — start your home again"
            );
        }
    }
}

impl Adapter {
    async fn run(
        mut self,
        stopped: oneshot::Receiver<()>,
        changed: UnboundedReceiver<(Eui64, u8)>,
    ) {
        let (known, events) = self.mesh.subscribe();
        // The only error is that the home has stopped, and then this is over.
        if self.begin(known).is_ok() {
            tokio::select! {
                _ = stopped => {}
                Err(_) = self.follow(events, changed) => {}
                else => {}
            }
        }
        let entities = self.devices.values().flat_map(|told| &told.entities);
        for Added { own, .. } in entities {
            if ended(own.set_available(false)).is_err() {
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

    /// Remove what the home knows of devices that nobody expects back, also if
    /// that is from before the last start.
    fn clear(&self) -> Result<(), Refused> {
        for own in self.home.own_entities(PLATFORM) {
            if address_of(&own).is_some_and(|address| self.mesh.is_gone(address)) {
                ended(own.remove())?;
            }
        }
        Ok(())
    }

    /// The network of the devices is gone. Their things stay as they are and
    /// cannot be reached, until the devices are added again.
    fn lost(&mut self) -> Result<(), Refused> {
        for told in std::mem::take(&mut self.devices).into_values() {
            for Added { own, .. } in told.entities {
                ended(own.set_available(false))?;
            }
        }
        Ok(())
    }

    /// Take what the network tells, until it ends.
    async fn follow(
        &mut self,
        mut events: UnboundedReceiver<MeshEvent>,
        mut changed: UnboundedReceiver<(Eui64, u8)>,
    ) -> Result<(), Refused> {
        let mut day = tokio::time::interval(DAY);
        // Often enough that nobody waits much longer than the lock itself.
        let mut look = tokio::time::interval(self.mesh.timing().lock_silence / 5);
        loop {
            let event = tokio::select! {
                // First what the locks say, then what is to be shown of it.
                biased;
                event = events.recv() => event,
                Some(place) = changed.recv() => {
                    self.lock(place)?;
                    continue;
                }
                _ = look.tick() => {
                    self.look_at_locks();
                    continue;
                }
                _ = day.tick() => {
                    self.clear()?;
                    continue;
                }
            };
            let Some(event) = event else {
                return Ok(());
            };
            match event {
                // What it is comes in a moment.
                MeshEvent::Joined(_) => {}
                MeshEvent::Device(device) => self.device(device)?,
                MeshEvent::Available { address, available } => {
                    self.available(address, available)?;
                }
                MeshEvent::Removed(address) => self.removed(address)?,
                MeshEvent::NewNetwork => self.lost()?,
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
    }

    /// A device has told what it is: add its entities, or bring what has
    /// changed about them.
    fn device(&mut self, device: Device) -> Result<(), Refused> {
        let told = self.devices.entry(device.address).or_default();
        let has_battery = told.values.keys().any(|place| entities::is_battery(*place));
        let things = entities::things(&device, has_battery);
        let mut added = Vec::new();
        for thing in things {
            let control = if let What::Lock(_) = thing.what {
                let place = (device.address, thing.endpoint);
                let watch = told.locks.entry(thing.endpoint);
                let watch =
                    watch.or_insert_with(|| Arc::new(locks::Watch::new(place, self.news.clone())));
                Some(Arc::new(locks::Door {
                    mesh: self.mesh.clone(),
                    watch: watch.clone(),
                }) as Arc<dyn Control>)
            } else {
                control(&self.mesh, &device, &thing, &mut told.before)
            };
            let entity = entities::entity(&device, &thing);
            // What is away at a start is so from the beginning on. It does not go
            // away then, for which somebody may have a rule.
            let own = if told.available {
                self.home.add(entity, control)
            } else {
                self.home.add_unavailable(entity, control)
            };
            let own = match own {
                Ok(own) => own,
                Err(Refused::Stopped) => return Err(Refused::Stopped),
                Err(error) => {
                    tracing::error!(
                        target: "cave_home_zigbee",
                        "a Zigbee device cannot be shown: {error} — start your home again, and \
                         update it if that does not help"
                    );
                    continue;
                }
            };
            added.push(Added { own, thing });
        }
        // What it has no more nobody tells anything about.
        for gone in &told.entities {
            let is_same = |new: &Added| {
                let (new, gone) = (&new.own, &gone.own);
                (new.domain(), new.unique_id()) == (gone.domain(), gone.unique_id())
            };
            if !added.iter().any(is_same) {
                ended(gone.own.set_available(false))?;
            }
        }
        told.entities = added;
        told.device = Some(device);
        if told.available {
            for added in &told.entities {
                show(&self.home, told, added)?;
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
            told.locks.values().for_each(|lock| lock.is_away());
        }
        for added in &told.entities {
            ended(added.own.set_available(available))?;
            if available {
                show(&self.home, told, added)?;
            }
        }
        Ok(())
    }

    /// Show the lock at `endpoint` of a device as it is now.
    fn lock(&self, (address, endpoint): (Eui64, u8)) -> Result<(), Refused> {
        let Some(told) = self.devices.get(&address).filter(|told| told.available) else {
            return Ok(());
        };
        let is_it = |added: &&Added| {
            added.thing.endpoint == endpoint && matches!(added.thing.what, What::Lock(_))
        };
        for added in told.entities.iter().filter(is_it) {
            show(&self.home, told, added)?;
        }
        Ok(())
    }

    /// Ask the locks of which nothing has been heard for long.
    fn look_at_locks(&self) {
        for told in self.devices.values().filter(|told| told.available) {
            for added in &told.entities {
                if let What::Lock(lock) = added.thing.what {
                    if let Some(watch) = told.locks.get(&added.thing.endpoint) {
                        watch.look(&self.mesh, lock);
                    }
                }
            }
        }
    }

    fn removed(&mut self, address: Eui64) -> Result<(), Refused> {
        let told = self.devices.remove(&address);
        for Added { own, .. } in told.into_iter().flat_map(|told| told.entities) {
            ended(own.remove())?;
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
        let concerned = |added: &&Added| {
            let thing = &added.thing;
            thing.endpoint == place.0 && thing.what.shows(place.1, place.2)
        };
        // Only values that are shown are kept, and those that say something
        // before their entity is there.
        if !entities::comes_early(place) && !told.entities.iter().any(|added| concerned(&added)) {
            return Ok(());
        }
        let lock = told.locks.get(&place.0);
        if let Some(lock) = lock.filter(|_| (place.1, place.2) == (LOCK, LOCK_STATE)) {
            lock.heard(&value);
        }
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
        let attributes = entities::button(Some(&pressed));
        ended(button.own.report(&now(), attributes))?;
        // Nobody can have a rule for one that has been removed.
        let Some(entity_id) = button.own.id() else {
            return Ok(());
        };
        let mut data = json!({
            "entity_id": entity_id,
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

/// The way to `thing`, if it can be asked for something.
fn control(
    mesh: &Mesh,
    device: &Device,
    thing: &Thing,
    before: &mut lights::Before,
) -> Option<Arc<dyn Control>> {
    let (mesh, address, endpoint) = (mesh.clone(), device.address, thing.endpoint);
    Some(match thing.what {
        What::Cover(cover) => Arc::new(covers::Blind {
            mesh,
            address,
            endpoint,
            cover,
        }),
        What::Climate(kind) => Arc::new(climate::Heater {
            mesh,
            address,
            endpoint,
            kind,
        }),
        _ => Arc::new(lights::Lamp::new(mesh, device, thing, before)?),
    })
}

/// Report how an entity is, as far as the device has told.
fn show(home: &Home, told: &Told, added: &Added) -> Result<(), Refused> {
    let is_unknown = || {
        let id = added.own.id();
        id.is_some_and(|id| home.states().is_state(&id, "unknown"))
    };
    if added.thing.what == What::Button && !is_unknown() {
        // When it was pressed last stays.
        return Ok(());
    }
    let value =
        |cluster: u16, attribute: u16| told.values.get(&(added.thing.endpoint, cluster, attribute));
    let instead = told.locks.get(&added.thing.endpoint);
    let instead = instead.filter(|_| matches!(added.thing.what, What::Lock(_)));
    let instead = instead.and_then(|lock| lock.instead());
    match entities::state(&added.thing.what, &value) {
        Some((_, attributes)) if instead.is_some() => {
            ended(added.own.report(instead.unwrap_or_default(), attributes))
        }
        Some((state, attributes)) => ended(added.own.report(&state, attributes)),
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mesh::{Endpoint, MeshConfig, Port, Stage};
    use cave_home_hub::HomeConfig;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    /// An adapter whose network has no stick.
    fn adapter(folder: &std::path::Path) -> Result<Adapter, Box<dyn std::error::Error>> {
        let home = Home::start(HomeConfig {
            data_dir: folder.to_owned(),
        })?;
        let port = Port::Network {
            // Nobody listens there.
            address: "127.0.0.1:1".to_owned(),
        };
        Ok(Adapter {
            home,
            mesh: Mesh::start(MeshConfig::new(port, folder))?,
            devices: HashMap::new(),
            news: unbounded_channel().0,
        })
    }

    async fn stop(adapter: Adapter, folder: &std::path::Path) -> TestResult {
        adapter.mesh.stop().await?;
        adapter.home.stop().await?;
        std::fs::remove_dir_all(folder)?;
        Ok(())
    }

    fn serving(id: u8, inputs: Vec<u16>) -> Endpoint {
        Endpoint {
            id,
            profile: 0x0104,
            device_type: 0x0102,
            inputs,
            outputs: Vec::new(),
            zone: None,
            colour: None,
            cover: None,
            climate: None,
            lock: None,
            checks_in: false,
        }
    }

    /// What a device has no more nobody can tell anything about.
    #[tokio::test]
    async fn what_a_device_has_no_more_is_unavailable() -> TestResult {
        let folder = std::env::temp_dir().join(format!("cave-home-no-more-{}", std::process::id()));
        let mut adapter = adapter(&folder)?;
        let address = Eui64(7);
        let mut plug = Device::new(address, 1);
        plug.stage = Stage::Configured;
        plug.endpoints = vec![serving(1, vec![6]), serving(2, vec![6])];
        let both = plug.clone();
        plug.endpoints.pop();
        let states = |adapter: &Adapter| {
            let own = &adapter.home.own_entities(PLATFORM);
            let mut own: Vec<_> = own
                .iter()
                .filter_map(|own| {
                    let state = adapter.home.states().get(&own.id()?)?.state;
                    Some((own.unique_id().to_owned(), state))
                })
                .collect();
            own.sort();
            own.into_iter().map(|(_, state)| state).collect::<Vec<_>>()
        };
        adapter.device(both.clone())?;
        adapter.available(address, true)?;
        for endpoint in [1, 2] {
            adapter.value(address, (endpoint, 6, 0), AttributeValue::Boolean(true))?;
        }
        assert_eq!(states(&adapter), ["on", "on"]);
        adapter.device(plug)?;
        assert_eq!(states(&adapter), ["on", "unavailable"]);
        // It is there again, and is as it says.
        adapter.device(both)?;
        assert_eq!(states(&adapter), ["on", "on"]);
        stop(adapter, &folder).await
    }

    /// Only values that are shown are kept, whatever a device reports besides.
    #[tokio::test]
    async fn what_nobody_sees_is_not_kept() -> TestResult {
        let folder = std::env::temp_dir().join(format!("cave-home-kept-{}", std::process::id()));
        let mut adapter = adapter(&folder)?;
        let address = Eui64(7);
        let mut lamp = Device::new(address, 1);
        lamp.stage = Stage::Configured;
        lamp.endpoints = vec![serving(1, vec![1, 6, 8, 0x300, 0x402, 0x500])];
        adapter.device(lamp)?;
        for cluster in [0, 1, 6, 8, 0x300, 0x402, 0x500] {
            for attribute in 0..0x5000 {
                let place = (1, cluster, attribute);
                adapter.value(address, place, AttributeValue::Uint8(1))?;
            }
        }
        let kept = adapter.devices.get(&address).ok_or("it is not known")?;
        let kept: Vec<_> = kept.values.keys().map(|(_, c, a)| (*c, *a)).collect();
        let colour = [0, 1, 3, 4, 7, 8, 0x4002].map(|attribute| (0x300, attribute));
        let others = [(1, 0x21), (6, 0), (8, 0)];
        let shown = [&others[..], &colour, &[(0x402, 0), (0x500, 2)]].concat();
        assert_eq!(kept, shown);
        stop(adapter, &folder).await
    }
}
