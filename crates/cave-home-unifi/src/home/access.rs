// SPDX-License-Identifier: Apache-2.0
//! The doors: whether they are locked and closed, who came in, who rings, and
//! opening one for a moment.
//!
//! What the console says is in its API reference
//! (<https://assets.identity.ui.com/unifi-access/api_reference.pdf>); the
//! messages about the state of a door are not, and were read in
//! `py-unifi-access` (MIT). What is shown is as in Home Assistant
//! (`components/unifi_access`, Apache-2.0), with one difference: a door is a
//! `lock` there is a state of, where Home Assistant has a button.

use super::console::Gate;
use super::hands::Hands;
use super::line::{Ears, Next, Side, Wire};
use super::refusal;
use super::shown::{Shown, Thing, attributes};
use super::words::{Language, Part, one_line};
use crate::access::AccessClient;
use crate::access::types::WireDoor;
use crate::error::Result;
use crate::transport::ReqwestTransport;
use crate::ws::{TungsteniteConnector, WsConnector, WsMessage, WsRequest};
use async_trait::async_trait;
use cave_home_hub::command::Lock;
use cave_home_hub::{
    Attributes, BoxFuture, Command, Control, ControlError, DeviceInfo, Home, Refused,
};
use cave_home_unifi_access::{DoorPosition, LockState};
use parking_lot::Mutex;
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashMap, VecDeque};
use std::sync::Arc;
use std::time::Duration;
use tokio::time::Instant;

/// The name of this family in the home, as in Home Assistant.
const PLATFORM: &str = "unifi_access";
const MANUFACTURER: &str = "Ubiquiti";

const LOCK: &str = "lock";
const SENSOR: &str = "binary_sensor";
const EVENT: &str = "event";

/// How many doors the home has room for.
pub const MAX_DOORS: usize = 128;

/// The console may tell of one passage in two ways. How long after the first one
/// the second one may come: both say when the passage was
/// (`_ACCESS_EVENT_DEDUP_WINDOW` of Home Assistant), or one of them does not.
const TWICE: Duration = Duration::from_secs(10);
const TWICE_WITHOUT_A_TIME: Duration = Duration::from_secs(3);

/// How many passages at one door are remembered for that.
const PASSAGES: usize = 16;

/// The way to Access. It has a port, a certificate and a token of its own.
pub struct AccessWire {
    client: AccessClient<ReqwestTransport>,
    connector: TungsteniteConnector,
    pub gate: Gate,
    /// What matters about each door when somebody wants something of it, by id.
    reach: Mutex<BTreeMap<String, Reach>>,
}

/// What can be done about a door from afar.
#[derive(Clone, Copy, Default)]
struct Reach {
    /// Only one with a hub can be opened.
    has_hub: bool,
    is_locked: bool,
}

/// Everything Access knows that the home wants to know.
pub struct AccessAll {
    doors: Vec<WireDoor>,
    /// The door of each reader and hub.
    devices: HashMap<String, String>,
}

impl AccessWire {
    pub fn new(client: AccessClient<ReqwestTransport>, gate: Gate) -> Self {
        Self {
            client,
            connector: gate.connector(),
            gate,
            reach: Mutex::default(),
        }
    }

    /// Open a door for the moment that the console gives it.
    pub async fn unlock(&self, door: &str) -> Result<()> {
        self.client.unlock(door).await
    }
}

#[async_trait]
impl Wire for AccessWire {
    type All = AccessAll;

    async fn open(&self) -> Result<(Ears, AccessAll)> {
        // First listen, then look: what changes in between is heard.
        let request = WsRequest::access_notifications(self.client.config());
        let stream = self.connector.connect(request).await?;
        Ok((Ears::new([stream]), self.look().await?))
    }

    async fn look(&self) -> Result<AccessAll> {
        let (doors, devices) = tokio::join!(self.client.wire_doors(), self.client.devices());
        // Without them the home does not know at which door a reader is. The
        // console says it later as well.
        let devices = devices.unwrap_or_else(|error| {
            tracing::debug!(target: "cave_home_unifi", "the readers are not known: {error}");
            Vec::new()
        });
        Ok(AccessAll {
            doors: doors?,
            devices: devices
                .into_iter()
                .map(|device| (device.id, device.location_id))
                .collect(),
        })
    }

    fn is_open(&self) {
        self.gate.is_open();
    }
}

/// A door, as far as the console has told.
struct Door {
    name: String,
    lock: LockState,
    position: DoorPosition,
    /// Whether it has a hub. Only then it can be opened from afar.
    has_hub: bool,
    /// Who was let in last.
    opened_by: Option<String>,
    /// The last passages, the oldest first.
    passages: VecDeque<Passage>,
    /// The last call at the door.
    call: Option<String>,
}

/// Somebody was let in at a door, or was not.
struct Passage {
    /// When the home has heard of it.
    heard: Instant,
    /// Which kind of message has told of it.
    told: &'static str,
    /// When it was, by the clock of the console, if that says so.
    time: Option<i64>,
    details: Attributes,
}

impl Passage {
    /// The console tells of it now.
    fn told(told: &'static str, time: &Value, details: Attributes) -> Self {
        Self {
            heard: Instant::now(),
            told,
            time: time.as_i64().filter(|time| *time != 0),
            details,
        }
    }

    /// Whether `later`, which was told after this one, is the same.
    fn is_same(&self, later: &Self) -> bool {
        let after = later.heard.saturating_duration_since(self.heard);
        let is_same_time = match (self.time, later.time) {
            (Some(before), Some(now)) => before == now && after < TWICE,
            _ => self.told != later.told && after < TWICE_WITHOUT_A_TIME,
        };
        let is_same = |what: &str| self.details.get(what) == later.details.get(what);
        is_same_time && is_same("actor") && is_same("result")
    }
}

/// What the home has of Access.
pub struct AccessSide {
    language: Language,
    wire: Arc<AccessWire>,
    hands: Hands,
    shown: Shown,
    /// By id.
    doors: BTreeMap<String, Door>,
    /// The door of each reader and hub.
    devices: HashMap<String, String>,
}

impl AccessSide {
    pub fn new(home: Home, language: Language, wire: Arc<AccessWire>, hands: Hands) -> Self {
        Self {
            language,
            wire,
            hands,
            shown: Shown::new(home, PLATFORM),
            doors: BTreeMap::new(),
            devices: HashMap::new(),
        }
    }

    /// Have the home show the door `id` as it is.
    fn show_door(&mut self, id: &str) -> std::result::Result<(), Refused> {
        let Some(door) = self.doors.get(id) else {
            return Ok(());
        };
        let device = DeviceInfo {
            identifiers: vec![(PLATFORM.to_owned(), id.to_owned())],
            manufacturer: Some(MANUFACTURER.to_owned()),
            name: Some(door.name.clone()),
            ..DeviceInfo::default()
        };
        let thing = |domain, unique_id: &str, name| Thing {
            domain,
            unique_id: unique_id.to_owned(),
            name,
            device: Some(device.clone()),
        };
        let language = self.language;
        let part = |part: Part| part.name(&door.name, language);

        let lock = format!("{id}-lock");
        let handle: Arc<dyn Control> = Arc::new(Handle {
            door: id.to_owned(),
            wire: self.wire.clone(),
            hands: self.hands.clone(),
        });
        self.shown
            .add(thing(LOCK, &lock, door.name.clone()), || Some(handle))?;
        let reach = Reach {
            has_hub: door.has_hub,
            is_locked: door.lock == LockState::Locked,
        };
        self.wire.reach.lock().insert(id.to_owned(), reach);
        let state = match door.lock {
            LockState::Locked => "locked",
            LockState::Unlocked => "unlocked",
            LockState::Unknown => "unknown",
        };
        // 1 says that it can be opened (`LockEntityFeature.OPEN`).
        let mut more = attributes(json!({"supported_features": u8::from(door.has_hub)}));
        if let Some(who) = &door.opened_by {
            more.insert("changed_by".to_owned(), json!(who));
        }
        self.shown.report(LOCK, &lock, state, more)?;

        // Without a sensor nobody knows whether the door is closed.
        let sensor = format!("{id}-access_door_dps");
        let is_known = self.shown.is_known(SENSOR, &sensor);
        if is_known || door.position != DoorPosition::Unknown {
            self.shown
                .add(thing(SENSOR, &sensor, part(Part::Opening)), || None)?;
            let state = match door.position {
                DoorPosition::Open => "on",
                DoorPosition::Closed => "off",
                DoorPosition::Unknown => "unknown",
            };
            let more = attributes(json!({"device_class": "door"}));
            self.shown.report(SENSOR, &sensor, state, more)?;
        }

        for (key, name, types) in EVENTS {
            let unique_id = format!("{id}-{key}");
            self.shown
                .add(thing(EVENT, &unique_id, part(name)), || None)?;
            self.shown
                .listen(&unique_id, event_attributes(key, types))?;
        }
        Ok(())
    }

    /// The console says how a door is now: only what has changed about it, or
    /// all of it.
    fn hear_door(&mut self, id: &str, state: &Value) -> std::result::Result<Next, Refused> {
        let Some(door) = self.doors.get_mut(id) else {
            return Ok(Next::LookAgain);
        };
        door.lock = lock(state).unwrap_or(door.lock);
        door.position = position(state).unwrap_or(door.position);
        self.show_door(id)?;
        Ok(Next::Listen)
    }

    /// Somebody rings at the door `id`. The console may say it twice, with the
    /// same `call`.
    fn hear_ring(&mut self, id: &str, call: &str) -> std::result::Result<Next, Refused> {
        let Some(door) = self.doors.get_mut(id) else {
            return Ok(Next::LookAgain);
        };
        let is_same = !call.is_empty() && door.call.as_deref() == Some(call);
        door.call = Some(call.to_owned());
        if !is_same {
            self.happens(id, "doorbell", "ring", Attributes::new())?;
        }
        Ok(Next::Listen)
    }

    /// Somebody was let in at the door `id`, or was not.
    fn hear_passage(&mut self, id: &str, passage: Passage) -> std::result::Result<Next, Refused> {
        let Some(door) = self.doors.get_mut(id) else {
            return Ok(Next::LookAgain);
        };
        if door.passages.iter().any(|known| known.is_same(&passage)) {
            return Ok(Next::Listen);
        }
        let details = passage.details.clone();
        if door.passages.len() >= PASSAGES {
            door.passages.pop_front();
        }
        door.passages.push_back(passage);
        let is_granted = details.get("result") == Some(&json!("ACCESS"));
        let kind = if is_granted {
            door.opened_by = details
                .get("actor")
                .and_then(Value::as_str)
                .map(str::to_owned);
            "access_granted"
        } else {
            "access_denied"
        };
        self.happens(id, "access", kind, details)?;
        self.show_door(id)?;
        Ok(Next::Listen)
    }

    fn happens(
        &mut self,
        id: &str,
        key: &str,
        kind: &str,
        details: Attributes,
    ) -> std::result::Result<(), Refused> {
        let types = EVENTS.iter().find(|(known, ..)| *known == key);
        let types = types.map_or(&[][..], |(_, _, types)| types);
        let attributes = event_attributes(key, types);
        self.shown
            .happens(&format!("{id}-{key}"), kind, details, attributes)
    }

    /// The door with this name.
    fn door_called(&self, name: &str) -> Option<String> {
        let name = one_line(name)?;
        let mut doors = self.doors.iter();
        doors
            .find(|(_, door)| door.name == name)
            .map(|(id, _)| id.clone())
    }

    /// The door of a reader or a hub.
    fn door_of(&self, device: &Value) -> Option<String> {
        self.devices.get(device.as_str()?).cloned()
    }

    /// The door that a message calls `id`. A hub with only one door (UAH-DOOR)
    /// gives its own address for it.
    fn door_meant(&self, id: &Value) -> Option<String> {
        let id = id.as_str().filter(|id| !id.is_empty())?;
        let door = self
            .devices
            .get(id)
            .filter(|_| !self.doors.contains_key(id));
        Some(door.map_or(id, String::as_str).to_owned())
    }

    /// The devices in `list` belong to the door `id`.
    fn belong(&mut self, list: &Value, id: &str) {
        for device in list.as_array().into_iter().flatten().take(MAX_DOORS) {
            if let Some(device) = device.as_str() {
                self.devices.insert(device.to_owned(), id.to_owned());
            }
        }
    }

    /// The door that an entry of the log is about: it is named there, or the device
    /// at it is, or the hub that has said it.
    fn door_of_log(&self, log: &Value, hub: &Value) -> Option<String> {
        let targets = || log["target"].as_array().into_iter().flatten();
        let named = targets().find(|target| target["type"] == "door");
        let named = named.and_then(|door| self.door_meant(&door["id"]));
        named.or_else(|| {
            let mut devices = targets().map(|target| &target["id"]).chain([hub]);
            devices.find_map(|device| self.door_of(device))
        })
    }

    fn hear_message(&mut self, message: &Value) -> std::result::Result<Next, Refused> {
        let data = &message["data"];
        let word = |value: &Value| value.as_str().unwrap_or_default().to_owned();
        match message["event"].as_str().unwrap_or_default() {
            "access.data.device.location_update_v2" | "access.data.v2.location.update" => {
                let is_door = data["location_type"].as_str().unwrap_or("door") == "door";
                let id = word(&data["id"]);
                if !is_door || id.is_empty() {
                    return Ok(Next::Listen);
                }
                self.belong(&data["device_ids"], &id);
                let known = self.doors.get(&id).map(|door| door.name.clone());
                let name = data["name"].as_str().and_then(one_line);
                let next = self.hear_door(&id, &data["state"])?;
                // It has got another name.
                let is_renamed = name.is_some() && known.is_some() && name != known;
                Ok(if is_renamed { Next::LookAgain } else { next })
            }
            "access.data.v2.device.update" => {
                let states = data["location_states"].as_array().into_iter().flatten();
                let mut next = Next::Listen;
                for state in states.take(MAX_DOORS) {
                    let id = word(&state["location_id"]);
                    if id.is_empty() {
                        continue;
                    }
                    self.belong(&json!([data["id"]]), &id);
                    if self.hear_door(&id, state)? == Next::LookAgain {
                        next = Next::LookAgain;
                    }
                }
                Ok(next)
            }
            "access.data.device.update" => {
                let door = word(&data["door"]["unique_id"]);
                if !door.is_empty() {
                    self.belong(&json!([data["unique_id"]]), &door);
                }
                Ok(Next::Listen)
            }
            "access.hw.door_bell" => {
                let door = word(&data["door_id"]);
                self.hear_ring(&door, &word(&data["request_id"]))
            }
            "access.remote_view" => {
                let door = self
                    .door_of(&data["device_id"])
                    .or_else(|| self.door_of(&data["connected_uah_id"]))
                    .or_else(|| self.door_called(data["door_name"].as_str()?));
                let call = word(&data["request_id"]);
                door.map_or(Ok(Next::Listen), |door| self.hear_ring(&door, &call))
            }
            "access.logs.insights.add" => {
                let entry = &data["metadata"];
                let details = passage(
                    &entry["actor"]["display_name"],
                    &entry["authentication"]["display_name"],
                    &data["result"],
                    &first(&entry["opened_direction"])["display_name"],
                );
                let doors = match &entry["door"] {
                    Value::Array(doors) => doors.as_slice(),
                    door => std::slice::from_ref(door),
                };
                let doors = doors.iter().take(MAX_DOORS);
                let doors: Vec<String> = doors
                    .filter_map(|door| self.door_meant(&door["id"]))
                    .collect();
                let mut next = Next::Listen;
                for door in &doors {
                    let passage = Passage::told("insight", &data["published"], details.clone());
                    if self.hear_passage(door, passage)? == Next::LookAgain {
                        next = Next::LookAgain;
                    }
                }
                Ok(next)
            }
            "access.logs.add" => {
                let log = &data["_source"];
                let Some(door) = self.door_of_log(log, &message["event_object_id"]) else {
                    return Ok(Next::Listen);
                };
                let mut targets = log["target"].as_array().into_iter().flatten();
                let way = targets.find(|target| target["id"] == "door_entry_method");
                let details = passage(
                    &log["actor"]["display_name"],
                    &log["authentication"]["credential_provider"],
                    &log["event"]["result"],
                    &way.unwrap_or(&Value::Null)["display_name"],
                );
                let passage = Passage::told("log", &log["event"]["published"], details);
                self.hear_passage(&door, passage)
            }
            _ => Ok(Next::Listen),
        }
    }
}

/// What the console says, if it is a message.
fn said(message: &WsMessage) -> Option<Value> {
    let WsMessage::Text(text) = message else {
        return None;
    };
    // It says "Hello" now and then, which is no JSON.
    serde_json::from_str(text).ok()
}

/// The lock in the state of a door, `None` if it says nothing about that.
fn lock(state: &Value) -> Option<LockState> {
    match state["lock"].as_str()? {
        "locked" | "lock" => Some(LockState::Locked),
        "unlocked" | "unlock" => Some(LockState::Unlocked),
        _ => None,
    }
}

/// Whether a door stands open, `None` if its state says nothing about that.
fn position(state: &Value) -> Option<DoorPosition> {
    match state["dps"].as_str()? {
        "open" => Some(DoorPosition::Open),
        "close" => Some(DoorPosition::Closed),
        _ => None,
    }
}

/// The way from the home to a door. It locks by itself a moment after it was
/// opened, so `lock.unlock` and `lock.open` are the same for it, and nobody has
/// to lock it.
struct Handle {
    door: String,
    wire: Arc<AccessWire>,
    hands: Hands,
}

impl Control for Handle {
    fn command(&self, command: Command) -> BoxFuture<'_, std::result::Result<(), ControlError>> {
        Box::pin(async move {
            let Command::Lock(wanted, _) = command else {
                return Err(ControlError::NotSupported);
            };
            let reach = self.wire.reach.lock().get(&self.door).copied();
            let reach = reach.unwrap_or_default();
            match wanted {
                Lock::Unlock | Lock::Open if reach.has_hub => {}
                Lock::Unlock | Lock::Open => return Err(ControlError::NotSupported),
                // It is as it was wanted.
                Lock::Lock if reach.is_locked => return Ok(()),
                Lock::Lock => {
                    let why = "the door locks by itself a moment after it was opened";
                    return Err(ControlError::Unsuitable(why.to_owned()));
                }
            }
            let (wire, door) = (self.wire.clone(), self.door.clone());
            let done = self.hands.work(async move { wire.unlock(&door).await });
            done.await.map_err(|error| refusal(&error))
        })
    }
}

impl Side for AccessSide {
    type All = AccessAll;

    fn show(&mut self, all: AccessAll, _is_new: bool) -> std::result::Result<(), Refused> {
        self.devices.extend(all.devices);
        let mut before = std::mem::take(&mut self.doors);
        for wire in all.doors.into_iter().take(MAX_DOORS) {
            let id = wire.id.clone();
            let name = one_line(&wire.name).or_else(|| one_line(wire.full_name.as_deref()?));
            let (Some(name), false) = (name, id.is_empty()) else {
                continue;
            };
            let known = before.remove(&id);
            let (opened_by, passages, call) = known
                .map(|door| (door.opened_by, door.passages, door.call))
                .unwrap_or_default();
            let door = Door {
                name,
                lock: wire.lock_state(),
                position: wire.door_position(),
                has_hub: wire.is_bind_hub.unwrap_or(true),
                opened_by,
                passages,
                call,
            };
            self.doors.insert(id, door);
        }
        // Not removed: a console that has just started may not know all of
        // them yet, and with a door goes the name a person has given it.
        for id in before.into_keys() {
            self.shown.hide(LOCK, &format!("{id}-lock"))?;
            self.shown.hide(SENSOR, &format!("{id}-access_door_dps"))?;
            for (key, ..) in EVENTS {
                self.shown.hide(EVENT, &format!("{id}-{key}"))?;
            }
        }
        let doors: Vec<String> = self.doors.keys().cloned().collect();
        self.devices.retain(|_, door| doors.contains(door));
        doors.iter().try_for_each(|id| self.show_door(id))
    }

    fn catch_up(all: &mut AccessAll, message: &WsMessage) {
        let Some(message) = said(message) else {
            return;
        };
        let data = &message["data"];
        let states: Vec<(&Value, &Value)> = match message["event"].as_str().unwrap_or_default() {
            "access.data.device.location_update_v2" | "access.data.v2.location.update" => {
                vec![(&data["id"], &data["state"])]
            }
            "access.data.v2.device.update" => {
                let states = data["location_states"].as_array().into_iter().flatten();
                states.map(|state| (&state["location_id"], state)).collect()
            }
            _ => Vec::new(),
        };
        for (id, state) in states {
            let mut doors = all.doors.iter_mut();
            let Some(door) = doors.find(|door| *id == door.id.as_str()) else {
                continue;
            };
            // In the list these words are a little different.
            match lock(state) {
                Some(LockState::Locked) => door.door_lock_relay_status = Some("lock".to_owned()),
                Some(_) => door.door_lock_relay_status = Some("unlock".to_owned()),
                None => {}
            }
            if position(state).is_some() {
                door.door_position_status = state["dps"].as_str().map(str::to_owned);
            }
        }
    }

    fn hear(&mut self, message: &WsMessage) -> std::result::Result<Next, Refused> {
        said(message).map_or(Ok(Next::Listen), |message| self.hear_message(&message))
    }

    fn away(&mut self) -> std::result::Result<(), Refused> {
        self.shown.hide_all()
    }
}

/// What can happen at a door: what Home Assistant tells it by, its name, and
/// the kinds of it.
const EVENTS: [(&str, Part, &[&str]); 2] = [
    ("access", Part::Access, &["access_granted", "access_denied"]),
    ("doorbell", Part::Doorbell, &["ring"]),
];

fn event_attributes(key: &str, types: &[&str]) -> Attributes {
    let mut shown = attributes(json!({"event_types": types}));
    if key == "doorbell" {
        shown.insert("device_class".to_owned(), json!("doorbell"));
    }
    shown
}

/// The first one if there are several.
fn first(value: &Value) -> &Value {
    match value {
        Value::Array(several) => several.first().unwrap_or(&Value::Null),
        one => one,
    }
}

/// What is known about a passage, with the names of Home Assistant. What the
/// console leaves out is left out.
fn passage(who: &Value, how: &Value, result: &Value, way: &Value) -> Attributes {
    let parts = [
        ("actor", who),
        ("authentication", how),
        ("result", result),
        ("direction", way),
    ];
    let known = parts.into_iter().filter_map(|(name, value)| {
        let text = one_line(value.as_str()?)?;
        Some((name.to_owned(), json!(text)))
    });
    known.collect()
}
