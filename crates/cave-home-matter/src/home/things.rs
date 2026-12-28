// SPDX-License-Identifier: Apache-2.0
//! A device as the home has it: its entities, their names and what they belong
//! to, and the difference between that and what the home knows already.

use super::kinds::{Kind, Shows, entities};
use super::member::{Order, away, unsure};
use super::names;
use super::picture::{BASIC, BRIDGED, Changes, Picture, one_line};
use super::states::{Shown, locked_by, press, presses, shown};
use super::tell::Way;
use super::words::Language;
use crate::im::EventReport;
use cave_home_hub::{
    BoxFuture, Command, Control, ControlError, DeviceInfo, Home, NewEntity, OwnEntity, Refused,
};
use serde_json::json;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use time::OffsetDateTime;
use time::macros::format_description;
use tokio::sync::{mpsc, oneshot};
use tokio::time::timeout;

/// The name of this device family in the home.
pub const PLATFORM: &str = "matter";
const LOG: &str = "cave_home_matter";

/// What a device is called that has no name.
const NAMELESS: &str = "Matter";

/// The clusters whose events are shown.
pub const SWITCHES: u32 = 0x3B;
pub const LOCKS: u32 = 0x101;
/// A lock says who has used it.
const LOCK_OPERATION: u32 = 2;

/// How an entity is told from the others of its device.
type Key = (u16, &'static str);

/// An entity as the home has it.
struct Entity {
    own: OwnEntity,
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
    /// Whether somebody has removed an entity the device still has.
    is_incomplete: bool,
}

/// The way from the home to one entity.
struct Outlet {
    endpoint: u16,
    way: Way,
    orders: mpsc::Sender<Order>,
}

impl Control for Outlet {
    fn command(&self, asked: Command) -> BoxFuture<'_, Result<(), ControlError>> {
        Box::pin(async move {
            let ended = || ControlError::Unreachable("your home does not listen to it".to_owned());
            let (answer, answered) = oneshot::channel();
            let is_out = Arc::new(AtomicBool::new(false));
            let order = Order {
                endpoint: self.endpoint,
                way: self.way,
                asked,
                is_out: is_out.clone(),
                answer,
            };
            let done = async {
                self.orders.send(order).await.map_err(|_| ended())?;
                answered.await.unwrap_or_else(|_| Err(ended()))
            };
            // Whoever looks after the device gives up an order nobody waits for.
            let Some(limit) = self.way.counts_for() else {
                return done.await;
            };
            let done = timeout(limit, done).await.unwrap_or_else(|_| Err(away()));
            match done {
                Err(ControlError::Unreachable(_)) if is_out.load(Ordering::Relaxed) => {
                    Err(unsure())
                }
                done => done,
            }
        })
    }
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
            is_incomplete: false,
        }
    }

    /// The ids of all entities, also of those the device has not shown since
    /// the last start.
    pub fn ids(&self) -> Vec<String> {
        let mut ids: Vec<_> = self.known().filter_map(|one| one.id()).collect();
        ids.sort_unstable();
        ids
    }

    /// What the device is called.
    pub fn name(&self, picture: &Picture) -> String {
        if !picture.is_empty() {
            return self.device(picture, 0).name.unwrap_or_default();
        }
        // It has not answered since the last start. The home may remember.
        let own = format!("deviceid_{}-MatterNodeDevice", self.instance);
        let own = (PLATFORM.to_owned(), own);
        let all = self.home.devices().list();
        let device = all.into_iter().find(|one| one.identifiers.contains(&own));
        let name = device.and_then(|device| device.name_by_user.or(device.name));
        name.unwrap_or_else(|| NAMELESS.to_owned())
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
        // Some bridges give each of their devices the number of their own.
        let serial = serial
            .filter(|serial| !is_bridged || picture.line(0, BASIC, 15).as_ref() != Some(serial));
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
            name: name.or_else(|| Some(NAMELESS.to_owned())),
            sw_version: line(10),
            hw_version: line(8),
            serial_number: serial,
            suggested_area: picture.room(whole),
            via_device: is_bridged.then(|| identifier(identity(0))),
            ..DeviceInfo::default()
        }
    }

    fn unique_id(&self, picture: &Picture, endpoint: u16, kind: &Kind) -> String {
        let whole = self.identity(picture, picture.whole(endpoint));
        let (cluster, attribute) = kind.about;
        format!("{whole}-{endpoint}-{}-{cluster}-{attribute}", kind.key)
    }

    /// `kind` of `endpoint` as an entity of the home.
    fn entity(&self, picture: &Picture, endpoint: u16, kind: &Kind) -> NewEntity {
        let device = self.device(picture, picture.whole(endpoint));
        let mut own = device.name.clone().unwrap_or_default();
        // The outlets of a strip may have names. What belongs to one of them is
        // called like it.
        let outlets = names::outlets(picture);
        let outlet = names::outlet_of(picture, &outlets, endpoint);
        if let Some(name) = outlet.and_then(|outlet| outlets.get(&outlet)) {
            own = format!("{own} {}", name.text(self.language));
        }
        // Several of a kind in one device are told apart by their numbers.
        let is_like_it = |other: &u16| {
            *other != endpoint
                && picture.bridged(*other) == picture.bridged(endpoint)
                && names::outlet_of(picture, &outlets, *other) == outlet
        };
        let mut same = picture.with(kind.about);
        let is_one_of_many = outlet != Some(endpoint) && same.any(|other| is_like_it(&other));
        let part = kind.part.text(self.language);
        let name = if kind.is_always_named || is_one_of_many {
            let given = names::given(picture, endpoint).filter(|_| outlet.is_none());
            let number = is_one_of_many.then(|| endpoint.to_string());
            given.or(number).map_or_else(
                || format!("{own} {part}"),
                |more| format!("{own} {part} ({more})"),
            )
        } else {
            own
        };
        NewEntity {
            platform: PLATFORM.to_owned(),
            unique_id: self.unique_id(picture, endpoint, kind),
            domain: kind.domain.to_owned(),
            name: one_line(&name).unwrap_or(name),
            device: Some(device),
        }
    }

    /// Whether the thing `endpoint` belongs to can be reached: a bridge says it
    /// about what is behind it.
    fn is_reachable(picture: &Picture, endpoint: u16) -> bool {
        let said = picture.get(picture.whole(endpoint), BRIDGED, 17);
        said.and_then(crate::tlv::Value::truth) != Some(false)
    }

    /// Have the home know the device as `picture` shows it, of which `changes`
    /// is new.
    ///
    /// # Errors
    /// [`Refused::Stopped`]: there is no home any more to tell anything.
    pub fn show(&mut self, picture: &Picture, changes: &Changes) -> Result<(), Refused> {
        let endpoints = match changes {
            Changes::Of(places) if !self.is_incomplete => {
                // Nothing has come, and nothing has gone. A whole can show what
                // its parts say.
                let wholes = places.iter().map(|place| picture.whole(*place));
                let places: BTreeSet<u16> = places.iter().copied().chain(wholes).collect();
                let shown: Vec<_> = self
                    .entities
                    .iter()
                    .map(|(key, one)| (key.0, one.kind))
                    .collect();
                for (endpoint, kind) in shown {
                    if places.contains(&endpoint) {
                        self.show_one(picture, endpoint, &kind)?;
                    }
                }
                return Ok(());
            }
            _ => picture.endpoints(),
        };
        self.is_incomplete = false;
        // What the home remembers from before the last start.
        let name = |one: &OwnEntity| (one.domain().to_owned(), one.unique_id().to_owned());
        let mut before = BTreeMap::new();
        if !self.is_tidy {
            before.extend(self.known().map(|one| (name(&one), one)));
        }
        let mut there = BTreeSet::new();
        for endpoint in endpoints.iter().copied() {
            for kind in entities(picture, endpoint) {
                let key = (endpoint, kind.key);
                there.insert(key);
                let id = (
                    kind.domain.to_owned(),
                    self.unique_id(picture, endpoint, &kind),
                );
                let is_known = before.remove(&id).is_some() || self.entities.contains_key(&key);
                // One whose value nobody has said yet may never have one.
                if !is_known && kind.is_empty(picture, endpoint) {
                    continue;
                }
                self.show_one(picture, endpoint, &kind)?;
            }
        }
        // A lock may not have said what it can do. Then the contact at its door is
        // still there.
        let is_unsure = |endpoint| picture.is_unsure(endpoint) && endpoints.contains(&endpoint);
        let had = self.entities.iter().map(|(key, one)| (*key, one.kind));
        let others: Vec<(Key, Kind)> = had.filter(|(key, _)| !there.contains(key)).collect();
        for (key, kind) in others {
            if is_unsure(key.0) {
                self.show_one(picture, key.0, &kind)?;
            } else if let Some(entity) = self.entities.remove(&key) {
                // A bridge may give its number to another one later.
                unless_stopped(&entity.own.forget())?;
            }
        }
        if !self.is_tidy {
            self.is_tidy = true;
            for own in before.values() {
                if endpoint_in(own.unique_id()).is_some_and(is_unsure) {
                    // It is looked at again when the device has said more.
                    self.is_tidy = false;
                } else {
                    // The device has not got it any more.
                    unless_stopped(&own.forget())?;
                }
            }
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
                let own = match self.home.add(new.clone(), control) {
                    Ok(own) => own,
                    Err(Refused::Stopped) => return Err(Refused::Stopped),
                    Err(error) => {
                        tracing::error!(target: LOG, "a Matter device cannot be shown: {error} — start your home again, and update it if that does not help");
                        return Ok(());
                    }
                };
                Entity {
                    own,
                    new,
                    kind: *kind,
                    reported: before.and_then(|entity| entity.reported),
                }
            }
        };
        let told = if Self::is_reachable(picture, endpoint) {
            let shown = self.shown(picture, endpoint, kind, entity.reported.as_ref());
            report(&mut entity, shown)
        } else {
            entity.reported = None;
            entity.own.set_available(false)
        };
        // One that somebody has removed there is added again when the device has
        // something new to say.
        match told {
            Err(Refused::Stopped) => return Err(Refused::Stopped),
            Err(_) => self.is_incomplete = true,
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
                self.show(picture, &Changes::Of([endpoint].into()))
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
                unless_stopped(&report(entity, (Some(now()), attributes)))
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
            unless_stopped(&entity.own.set_available(false))?;
        }
        Ok(())
    }

    /// What the home remembers of the device, also from before its last start.
    fn known(&self) -> impl Iterator<Item = OwnEntity> {
        let all = self.home.own_entities(PLATFORM);
        all.into_iter()
            .filter(|one| one.unique_id().starts_with(&self.instance))
    }

    /// Remove everything the home has of the device.
    ///
    /// # Errors
    /// [`Refused::Stopped`]
    pub fn remove(&mut self) -> Result<(), Refused> {
        self.entities.clear();
        for known in self.known() {
            unless_stopped(&known.forget())?;
        }
        Ok(())
    }
}

/// Which endpoint the entity with this [unique id](Things::unique_id) is of.
fn endpoint_in(unique_id: &str) -> Option<u16> {
    unique_id.rsplit('-').nth(3)?.parse().ok()
}

/// Tell the home what an entity shows, if that is something else than before.
fn report(entity: &mut Entity, shown: Shown) -> Result<(), Refused> {
    if entity.reported.as_ref() != Some(&shown) {
        let state = shown.0.as_deref().unwrap_or("unknown");
        entity.own.report(state, shown.1.clone())?;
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::TestResult;

    /// Whoever wants a door open is sent to look at it only if the lock may have
    /// heard of that.
    #[tokio::test]
    async fn only_a_lock_that_may_have_heard_it_is_to_be_looked_at() -> TestResult {
        for (is_out, expected) in [(false, away()), (true, unsure())] {
            let (orders, mut taken) = mpsc::channel(1);
            let outlet = Outlet {
                endpoint: 1,
                way: Way::Lock,
                orders,
            };
            let asked = Command::Lock(cave_home_hub::command::Lock::Unlock, None);
            let member = async {
                let order: Order = taken.recv().await?;
                order.is_out.store(is_out, Ordering::Relaxed);
                order.answer.send(Err(away())).ok()
            };
            let (told, answered) = tokio::join!(outlet.command(asked), member);
            answered.ok_or("nobody waits for the answer")?;
            assert_eq!(told, Err(expected));
        }
        Ok(())
    }
}
