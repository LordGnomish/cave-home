// SPDX-License-Identifier: Apache-2.0
//! A device as the home has it: its entities, their names and what they belong
//! to, and the difference between that and what the home knows already.

use super::kinds::{Kind, Shows, entities};
use super::member::Order;
use super::picture::{BASIC, BRIDGED, Picture, one_line};
use super::states::{Shown, locked_by, press, presses, shown};
use super::wish::{Way, Wish};
use super::words::Language;
use crate::im::EventReport;
use cave_home_hub::{
    BoxFuture, Command, Control, ControlError, DeviceInfo, Home, NewEntity, Refused,
};
use serde_json::json;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use time::OffsetDateTime;
use time::macros::format_description;
use tokio::sync::{mpsc, oneshot};

/// The name of this device family in the home.
pub const PLATFORM: &str = "matter";
const LOG: &str = "cave_home_matter";

/// The clusters whose events are shown.
pub const SWITCHES: u32 = 0x3B;
pub const LOCKS: u32 = 0x101;
/// A lock says who has used it.
const LOCK_OPERATION: u32 = 2;

/// How an entity is told from the others of its device.
type Key = (u16, &'static str);

/// An entity as the home has it.
struct Entity {
    id: String,
    new: NewEntity,
    kind: Kind,
    /// What was reported last, `None` while the device cannot be reached.
    reported: Option<Shown>,
}

/// The entities of one device.
pub struct Things {
    home: Home,
    language: Language,
    /// What the device is called in the network, which nobody else is.
    instance: String,
    orders: mpsc::Sender<Order>,
    entities: BTreeMap<Key, Entity>,
    /// Who has used each lock last.
    used_by: BTreeMap<u16, &'static str>,
    /// Whether what the home remembers of the device from before has been
    /// compared with what it is.
    is_tidy: bool,
}

/// The way from the home to one entity.
struct Outlet {
    endpoint: u16,
    way: Way,
    orders: mpsc::Sender<Order>,
}

impl Control for Outlet {
    fn command(&self, command: Command) -> BoxFuture<'_, Result<(), ControlError>> {
        Box::pin(ask(&self.orders, self.endpoint, self.way, command.into()))
    }
}

/// The error for a device that nobody listens to any more.
pub fn ended() -> ControlError {
    ControlError::Unreachable("your home does not listen to it".to_owned())
}

/// Have the device do something, and wait until it has answered.
pub async fn ask(
    orders: &mpsc::Sender<Order>,
    endpoint: u16,
    way: Way,
    wish: Wish,
) -> Result<(), ControlError> {
    let (answer, answered) = oneshot::channel();
    let order = Order {
        endpoint,
        way,
        wish,
        answer,
    };
    orders.send(order).await.map_err(|_| ended())?;
    answered.await.unwrap_or_else(|_| Err(ended()))
}

impl Things {
    pub const fn new(
        home: Home,
        language: Language,
        instance: String,
        orders: mpsc::Sender<Order>,
    ) -> Self {
        Self {
            home,
            language,
            instance,
            orders,
            entities: BTreeMap::new(),
            used_by: BTreeMap::new(),
            is_tidy: false,
        }
    }

    pub fn ids(&self) -> Vec<String> {
        let mut ids: Vec<_> = self.entities.values().map(|one| one.id.clone()).collect();
        ids.sort_unstable();
        ids
    }

    /// The entity `id`: its endpoint, and how it is told something.
    pub fn way(&self, id: &str) -> Option<(u16, Option<Way>)> {
        let mut entities = self.entities.iter();
        let ((endpoint, _), entity) = entities.find(|(_, entity)| entity.id == id)?;
        Some((*endpoint, entity.kind.way()))
    }

    /// What the device is called.
    pub fn name(&self, picture: &Picture) -> String {
        self.device(picture, 0).name.unwrap_or_default()
    }

    /// The identifier of the thing that `endpoint` belongs to.
    fn identity(&self, picture: &Picture, endpoint: u16) -> String {
        if picture.is_bridged(endpoint) {
            format!("{}-{endpoint}", self.instance)
        } else {
            format!("{}-MatterNodeDevice", self.instance)
        }
    }

    /// The device that `whole` stands for.
    fn device(&self, picture: &Picture, whole: u16) -> DeviceInfo {
        let is_bridged = picture.is_bridged(whole);
        let line = |attribute| {
            if is_bridged {
                picture.line(whole, BRIDGED, attribute)
            } else {
                picture.line(0, BASIC, attribute)
            }
        };
        let identifier = |name: String| (PLATFORM.to_owned(), name);
        let identity = |endpoint| format!("deviceid_{}", self.identity(picture, endpoint));
        let mut identifiers = vec![identifier(identity(whole))];
        // Numbers of devices that are only for tests are all the same.
        let serial = line(15).filter(|serial| !serial.to_lowercase().contains("test"));
        if let Some(serial) = &serial {
            identifiers.push(identifier(format!("serial_{serial}")));
        }
        let (label, product) = (line(14), line(3));
        let name = line(5)
            .or_else(|| label.clone())
            .or_else(|| product.clone());
        DeviceInfo {
            identifiers,
            manufacturer: line(1).or_else(|| picture.line(0, BASIC, 1)),
            model: label.or(product),
            // A device without a name is still something in the home.
            name: name.or_else(|| Some("Matter".to_owned())),
            sw_version: line(10),
            hw_version: line(8),
            serial_number: serial,
            via_device: is_bridged.then(|| identifier(identity(0))),
            ..DeviceInfo::default()
        }
    }

    /// `kind` of `endpoint` as an entity of the home.
    fn entity(&self, picture: &Picture, endpoint: u16, kind: &Kind) -> NewEntity {
        let whole = picture.whole(endpoint);
        let device = self.device(picture, whole);
        let (cluster, attribute) = kind.about;
        // Several outlets of one plug strip are told apart by their numbers.
        let is_one_of_many =
            !picture.is_bridge() && picture.is_repeated(endpoint, cluster, attribute);
        let own = device.name.clone().unwrap_or_default();
        let part = kind.part.text(self.language);
        let name = match (kind.is_always_named, is_one_of_many) {
            (_, true) => format!("{own} {part} ({endpoint})"),
            (true, false) => format!("{own} {part}"),
            (false, false) => own,
        };
        NewEntity {
            platform: PLATFORM.to_owned(),
            unique_id: format!(
                "{}-{endpoint}-{}-{cluster}-{attribute}",
                self.identity(picture, whole),
                kind.key
            ),
            domain: kind.domain.to_owned(),
            name: one_line(&name).unwrap_or(name),
            device: Some(device),
        }
    }

    /// Whether the thing `endpoint` belongs to can be reached: a bridge says it
    /// about what is behind it.
    fn is_reachable(picture: &Picture, endpoint: u16) -> bool {
        let whole = picture.whole(endpoint);
        let said = picture.get(whole, BRIDGED, 17);
        !picture.is_bridged(whole) || said.and_then(crate::tlv::Value::truth) != Some(false)
    }

    /// Have the home know the device as `picture` shows it.
    ///
    /// # Errors
    /// [`Refused::Stopped`]: there is no home any more to tell anything.
    pub fn show(&mut self, picture: &Picture) -> Result<(), Refused> {
        let mut there = BTreeSet::new();
        for endpoint in picture.endpoints() {
            for kind in entities(picture, endpoint) {
                let key = (endpoint, kind.key);
                there.insert(key);
                // One whose value nobody has said yet may never have one.
                if !self.entities.contains_key(&key) && kind.is_empty(picture, endpoint) {
                    continue;
                }
                self.show_one(picture, endpoint, &kind)?;
            }
        }
        let gone: Vec<Key> = self.entities.keys().copied().collect();
        for key in gone.into_iter().filter(|key| !there.contains(key)) {
            if let Some(entity) = self.entities.remove(&key) {
                unless_stopped(&self.home.remove_entity(&entity.id))?;
            }
        }
        if !self.is_tidy {
            self.is_tidy = true;
            self.remove_others()?;
        }
        Ok(())
    }

    fn show_one(&mut self, picture: &Picture, endpoint: u16, kind: &Kind) -> Result<(), Refused> {
        let key = (endpoint, kind.key);
        let new = self.entity(picture, endpoint, kind);
        let before = self.entities.remove(&key);
        let mut entity = match before {
            Some(entity) if entity.new == new => entity,
            before => {
                let control = kind.way().map(|way| {
                    let orders = self.orders.clone();
                    let outlet: Arc<dyn Control> = Arc::new(Outlet {
                        endpoint,
                        way,
                        orders,
                    });
                    outlet
                });
                let id = match self.home.add_entity(new.clone(), control) {
                    Ok(id) => id,
                    Err(Refused::Stopped) => return Err(Refused::Stopped),
                    Err(error) => {
                        tracing::error!(target: LOG, "{error}");
                        return Ok(());
                    }
                };
                Entity {
                    id,
                    new,
                    kind: *kind,
                    reported: before.and_then(|entity| entity.reported),
                }
            }
        };
        let told = if Self::is_reachable(picture, endpoint) {
            let shown = self.shown(picture, endpoint, kind, entity.reported.as_ref());
            report(&self.home, &mut entity, shown)
        } else {
            entity.reported = None;
            self.home.set_available(&entity.id, false)
        };
        // One that somebody has removed there is added again when the device has
        // something new to say.
        match told {
            Err(Refused::Stopped) => return Err(Refused::Stopped),
            Err(_) => {}
            Ok(()) => {
                self.entities.insert(key, entity);
            }
        }
        Ok(())
    }

    /// What the entity shows now. A button keeps what was done with it last.
    fn shown(
        &self,
        picture: &Picture,
        endpoint: u16,
        kind: &Kind,
        before: Option<&Shown>,
    ) -> Shown {
        let (mut state, mut attributes) = shown(picture, endpoint, kind);
        if let (Shows::Button, Some((was, had))) = (kind.shows, before) {
            state.clone_from(was);
            let types = attributes.remove("event_types");
            attributes.clone_from(had);
            attributes.extend(types.map(|types| ("event_types".to_owned(), types)));
        }
        if kind.shows == Shows::Lock {
            let by = self.used_by.get(&endpoint).copied().unwrap_or("Unknown");
            attributes.insert("changed_by".to_owned(), json!(by));
        }
        (state, attributes)
    }

    /// Something has happened at the device.
    ///
    /// # Errors
    /// [`Refused::Stopped`]
    pub fn happened(&mut self, picture: &Picture, event: &EventReport) -> Result<(), Refused> {
        let endpoint = event.endpoint;
        match (event.cluster, event.event) {
            (LOCKS, LOCK_OPERATION) => {
                self.used_by.insert(endpoint, locked_by(&event.data));
                self.show(picture)
            }
            (SWITCHES, number) => {
                let Some((kind, details)) = press(number, &event.data) else {
                    return Ok(());
                };
                // Some say things that they do not list.
                if !presses(picture, endpoint).contains(&kind) {
                    return Ok(());
                }
                let mut entities = self.entities.iter_mut();
                let is_it =
                    |key: &Key, one: &Entity| key.0 == endpoint && one.kind.shows == Shows::Button;
                let Some((_, entity)) = entities.find(|(key, one)| is_it(key, one)) else {
                    return Ok(());
                };
                let (_, mut attributes) = shown(picture, endpoint, &entity.kind);
                attributes.extend(details);
                attributes.insert("event_type".to_owned(), json!(kind));
                unless_stopped(&report(&self.home, entity, (Some(now()), attributes)))
            }
            _ => Ok(()),
        }
    }

    /// Nobody can reach the device.
    ///
    /// # Errors
    /// [`Refused::Stopped`]
    pub fn hide(&mut self) -> Result<(), Refused> {
        for entity in self.entities.values_mut() {
            entity.reported = None;
            unless_stopped(&self.home.set_available(&entity.id, false))?;
        }
        Ok(())
    }

    /// Whether `unique_id` is that of an entity of this device.
    fn is_ours(&self, platform: &str, unique_id: &str) -> bool {
        platform == PLATFORM && unique_id.starts_with(&self.instance)
    }

    /// Remove what the home remembers of the device from before its last start,
    /// and the device has not got any more.
    fn remove_others(&self) -> Result<(), Refused> {
        let ids: BTreeSet<_> = self.entities.values().map(|one| &one.id).collect();
        for known in self.home.entities().list() {
            if self.is_ours(&known.platform, &known.unique_id) && !ids.contains(&known.entity_id) {
                unless_stopped(&self.home.remove_entity(&known.entity_id))?;
            }
        }
        Ok(())
    }

    /// Remove everything the home has of the device.
    ///
    /// # Errors
    /// [`Refused::Stopped`]
    pub fn remove(&mut self) -> Result<(), Refused> {
        self.entities.clear();
        for known in self.home.entities().list() {
            if self.is_ours(&known.platform, &known.unique_id) {
                unless_stopped(&self.home.remove_entity(&known.entity_id))?;
            }
        }
        Ok(())
    }
}

/// Tell the home what an entity shows, if that is something else than before.
fn report(home: &Home, entity: &mut Entity, shown: Shown) -> Result<(), Refused> {
    if entity.reported.as_ref() != Some(&shown) {
        let state = shown.0.as_deref().unwrap_or("unknown");
        home.report(&entity.id, state, shown.1.clone())?;
        entity.reported = Some(shown);
    }
    Ok(())
}

/// An error only if the home has stopped. If it does not know an entity any
/// more, somebody else has removed it.
const fn unless_stopped(told: &Result<(), Refused>) -> Result<(), Refused> {
    match told {
        Err(Refused::Stopped) => Err(Refused::Stopped),
        _ => Ok(()),
    }
}

/// The time, as Home Assistant writes it in the state of an event.
fn now() -> String {
    let form = format_description!(
        "[year]-[month]-[day]T[hour]:[minute]:[second].[subsecond digits:3]+00:00"
    );
    OffsetDateTime::now_utc().format(form).unwrap_or_default()
}
