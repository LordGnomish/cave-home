// SPDX-License-Identifier: Apache-2.0
//! Who is at home by their phones, the Wi-Fi for guests, and the devices a
//! household wants to pause.
//!
//! What is shown and when somebody has left is as in Home Assistant 2026.5.2
//! (`components/unifi`, Apache-2.0); what the console says was read in
//! `aiounifi` 90 (MIT), because Ubiquiti documents only an interface that says
//! neither when a device was active last nor what changes.

use super::console::Station;
use super::hands::Hands;
use super::line::{Ears, Next, Side, Wire};
use super::memory::Memory;
use super::shown::{Shown, Thing, attributes};
use super::words::{Language, Part, nameless, one_line};
use super::{NetworkSettings, refusal};
use crate::error::{Result, UnifiError};
use crate::network::NetworkApi;
use crate::network::types::Envelope;
use crate::ws::WsMessage;
use async_trait::async_trait;
use cave_home_hub::{
    Attributes, BoxFuture, Command, Control, ControlError, DeviceInfo, Home, Refused,
};
use cave_home_unifi_network::{Presence, Stay};
use serde_json::{Map, Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tokio::sync::Notify;
use tokio::time::Instant;

/// The name of this family in the home, as in Home Assistant.
const PLATFORM: &str = "unifi";
const MANUFACTURER: &str = "Ubiquiti Networks";

const TRACKER: &str = "device_tracker";
const SWITCH: &str = "switch";

/// How many phones the home remembers. A home network as routers set it up has
/// this many addresses, and what the home has got to know stays in its file.
pub const MAX_PHONES: usize = 254;

/// How many devices are followed at all, with those the home does not show.
const MAX_CLIENTS: usize = 4096;

/// What a phone has besides its state while it is at home, and what it has
/// always (`CLIENT_CONNECTED_ATTRIBUTES` and `CLIENT_STATIC_ATTRIBUTES`,
/// `components/unifi/device_tracker.py`).
const AT_HOME: [&str; 12] = [
    "_is_guest_by_uap",
    "ap_mac",
    "authorized",
    "essid",
    "ip",
    "is_11r",
    "is_guest",
    "note",
    "qos_policy_applied",
    "radio",
    "radio_proto",
    "vlan",
];
const ALWAYS: [&str; 3] = ["mac", "name", "oui"];

type Fields = Map<String, Value>;

/// The way to Network.
pub struct NetworkWire {
    pub station: Arc<Station>,
    pub site: String,
}

/// Everything Network knows that the home wants to know.
pub struct NetworkAll {
    /// The devices that are connected, or were a moment ago.
    active: Vec<Value>,
    /// All devices that have ever been there.
    known: Vec<Value>,
    wifi: Vec<Value>,
}

impl NetworkWire {
    async fn list(&self, what: &str) -> Result<Vec<Value>> {
        let client = &self.station.client;
        let url = client.console().network_site_url(&self.site, what);
        let answer: Envelope<Value> = client.get_json(url, "home/network").await?;
        answer.into_data()
    }
}

#[async_trait]
impl Wire for NetworkWire {
    type All = NetworkAll;

    async fn open(&self) -> Result<(Ears, NetworkAll)> {
        let client = &self.station.client;
        client.ensure_session().await?;
        // First listen, then look: what changes in between is heard.
        let url = client.console().network_events_ws_url(&self.site);
        let stream = self.station.listen(url).await?;
        Ok((Ears::new([stream]), self.look().await?))
    }

    async fn look(&self) -> Result<NetworkAll> {
        let (active, known, wifi) = tokio::join!(
            self.list("stat/sta"),
            self.list("rest/user"),
            self.list("rest/wlanconf")
        );
        // An account that may only look does not see how the Wi-Fi is set up.
        // The phones are there all the same.
        let wifi = match wifi {
            Err(UnifiError::Forbidden(_) | UnifiError::Http { status: 0, .. }) => Vec::new(),
            other => other?,
        };
        Ok(NetworkAll {
            active: active?,
            known: known?,
            wifi,
        })
    }

    fn is_open(&self) {
        self.station.gate.is_open();
    }
}

/// A device in the network, as far as the console has told.
#[derive(Default)]
struct Client {
    fields: Fields,
    stay: Stay,
    /// Whether the home shows whether it is there.
    is_tracked: bool,
}

/// What the home has of Network.
pub struct NetworkSide {
    pub settings: NetworkSettings,
    pub language: Language,
    pub memory: Arc<Memory>,
    pub wire: Arc<NetworkWire>,
    pub hands: Hands,
    pub look: Arc<Notify>,
    shown: Shown,
    /// By MAC address.
    clients: BTreeMap<String, Client>,
    /// By id.
    wifi: BTreeMap<String, Fields>,
    /// The clock of [`Stay`] begins here.
    start: Instant,
    is_said_full: bool,
}

impl NetworkSide {
    pub fn new(
        home: Home,
        settings: NetworkSettings,
        language: Language,
        memory: Arc<Memory>,
        wire: Arc<NetworkWire>,
        hands: Hands,
        look: Arc<Notify>,
    ) -> Self {
        Self {
            settings: settings.tidy(),
            language,
            memory,
            wire,
            hands,
            look,
            shown: Shown::new(home, PLATFORM),
            clients: BTreeMap::new(),
            wifi: BTreeMap::new(),
            start: Instant::now(),
            is_said_full: false,
        }
    }

    fn now(&self) -> Duration {
        self.start.elapsed()
    }

    /// What the home knows a phone by.
    fn tracker_id(&self, address: &str) -> String {
        format!("{}-{address}", self.wire.site)
    }

    /// The device at `address` has been on the Wi-Fi.
    fn remember_wireless(&self, address: &str) {
        if self.memory.remember_wireless(address) {
            self.wire.station.gate.keep();
        }
    }

    /// The console has said something about a device that is connected.
    /// Returns its address.
    fn hear_active(&mut self, client: &Value) -> Option<String> {
        let (address, fields) = device(client)?;
        if self.clients.len() >= MAX_CLIENTS && !self.clients.contains_key(&address) {
            return None;
        }
        let is_wired = fields.get("is_wired").and_then(Value::as_bool);
        if is_wired == Some(false) {
            self.remember_wireless(&address);
        }
        // One that has left may be listed as if it were plugged in.
        let is_mistaken = is_wired == Some(true) && self.memory.is_wireless(&address);
        let last_seen = fields.get("last_seen").and_then(Value::as_u64);
        let (now, delay) = (self.now(), self.settings.away_after);
        let client = self.clients.entry(address.clone()).or_default();
        merge(&mut client.fields, &fields);
        if !is_mistaken {
            client.stay.heard_of(now, since(last_seen), delay);
        }
        Some(address)
    }

    /// Whether the home is to show whether the device is there: a phone of the
    /// household, or one that the household has named.
    fn is_wanted(&self, address: &str) -> bool {
        if let Some(named) = &self.settings.devices {
            return named.iter().any(|named| named == address);
        }
        let Some(client) = self.clients.get(address) else {
            return false;
        };
        let is_guest = client.fields.get("is_guest").and_then(Value::as_bool) == Some(true);
        let wifi = text(&client.fields, "essid");
        let is_ours = self.settings.wifi.is_empty()
            || wifi.is_some_and(|wifi| self.settings.wifi.iter().any(|ours| ours == wifi));
        self.memory.is_wireless(address) && !is_guest && is_ours
    }

    /// Have the home show the device at `address` as it is.
    fn show_client(&mut self, address: &str) -> std::result::Result<(), Refused> {
        let is_wanted = self.is_wanted(address);
        let trackers = self.clients.values().filter(|client| client.is_tracked);
        let has_room = trackers.count() < MAX_PHONES;
        let Some(client) = self.clients.get_mut(address) else {
            return Ok(());
        };
        if is_wanted && !client.is_tracked {
            client.is_tracked = has_room;
            if !has_room && !self.is_said_full {
                self.is_said_full = true;
                tracing::warn!(
                    target: "cave_home_unifi",
                    "your home has room for {MAX_PHONES} phones, and all of it is taken; name the \
                     ones that matter in the settings of your home"
                );
            }
        }
        let name = client_name(&client.fields, address, self.language);
        let is_paused = client.fields.get("blocked").and_then(Value::as_bool) == Some(true);
        let presence = client.stay.presence();
        let fields = client.fields.clone();
        let is_tracked = client.is_tracked;

        let may_pause = self.settings.pausable.iter().any(|named| named == address);
        let device = may_pause.then(|| DeviceInfo {
            connections: vec![("mac".to_owned(), address.to_owned())],
            manufacturer: text(&fields, "oui").and_then(one_line),
            name: Some(name.clone()),
            ..DeviceInfo::default()
        });
        if may_pause {
            let unique_id = format!("block-{address}");
            let thing = Thing {
                domain: SWITCH,
                unique_id: unique_id.clone(),
                name: Part::NetworkAccess.name(&name, self.language),
                device: device.clone(),
            };
            let switch = Switch::Client(address.to_owned());
            let control = self.control(switch);
            self.shown.add(thing, || Some(control))?;
            let state = if is_paused { "off" } else { "on" };
            let more = attributes(json!({"device_class": "switch"}));
            self.shown.report(SWITCH, &unique_id, state, more)?;
        }
        if is_tracked {
            let unique_id = self.tracker_id(address);
            let thing = Thing {
                domain: TRACKER,
                unique_id: unique_id.clone(),
                name,
                device,
            };
            self.shown.add(thing, || None)?;
            let state = match presence {
                Presence::Home => "home",
                Presence::Away => "not_home",
            };
            let more = tracker_attributes(&fields, address, presence);
            self.shown.report(TRACKER, &unique_id, state, more)?;
        }
        Ok(())
    }

    /// Have the home show the Wi-Fi `id` if it is one for guests.
    fn show_wifi(&mut self, id: &str) -> std::result::Result<(), Refused> {
        let Some(fields) = self.wifi.get(id) else {
            return Ok(());
        };
        let name = text(fields, "name").unwrap_or_default().to_owned();
        let is_marked = fields.get("is_guest").and_then(Value::as_bool) == Some(true);
        let is_named = self.settings.guest_wifi.contains(&name);
        let is_on = fields.get("enabled").and_then(Value::as_bool);
        let (Some(name), true) = (one_line(&name), is_marked || is_named) else {
            return Ok(());
        };
        let unique_id = format!("wlan-{id}");
        let thing = Thing {
            domain: SWITCH,
            unique_id: unique_id.clone(),
            name: name.clone(),
            device: Some(DeviceInfo {
                identifiers: vec![(PLATFORM.to_owned(), id.to_owned())],
                manufacturer: Some(MANUFACTURER.to_owned()),
                model: Some("UniFi WLAN".to_owned()),
                name: Some(name),
                ..DeviceInfo::default()
            }),
        };
        let control = self.control(Switch::Wifi(id.to_owned()));
        self.shown.add(thing, || Some(control))?;
        let state = match is_on {
            Some(true) => "on",
            Some(false) => "off",
            None => "unknown",
        };
        let more = attributes(json!({"device_class": "switch"}));
        self.shown.report(SWITCH, &unique_id, state, more)
    }

    fn control(&self, switch: Switch) -> Arc<dyn Control> {
        Arc::new(Lever {
            switch,
            wire: self.wire.clone(),
            hands: self.hands.clone(),
            look: self.look.clone(),
        })
    }

    /// Something that has happened, with the device it has happened to.
    fn hear_event(&mut self, event: &Value) -> std::result::Result<(), Refused> {
        let (Some(happened), Some(address)) =
            (event["key"].as_str().and_then(what_happened), who(event))
        else {
            return Ok(());
        };
        let (now, delay) = (self.now(), self.settings.away_after);
        let Some(client) = self.clients.get_mut(&address) else {
            return Ok(());
        };
        match happened {
            "Connected" | "Roam" | "RoamRadio" => client.stay.connected(now, delay),
            "Disconnected" => client.stay.may_be_leaving(now, delay),
            "Blocked" => {
                client.fields.insert("blocked".to_owned(), json!(true));
            }
            "Unblocked" => {
                client.fields.insert("blocked".to_owned(), json!(false));
            }
            _ => return Ok(()),
        }
        self.show_client(&address)
    }

    /// The console does not know this device any more.
    fn forget_client(&mut self, address: &str) -> std::result::Result<(), Refused> {
        self.clients.remove(address);
        let tracker = self.tracker_id(address);
        self.shown.remove(TRACKER, &tracker)?;
        self.shown.remove(SWITCH, &format!("block-{address}"))
    }
}

impl Side for NetworkSide {
    type All = NetworkAll;

    fn show(&mut self, all: NetworkAll, is_new: bool) -> std::result::Result<(), Refused> {
        let (now, delay) = (self.now(), self.settings.away_after);
        if is_new {
            // Nobody has listened. Whoever was at home then is given time: the
            // console may have started a moment ago and not know them yet.
            for client in self.clients.values_mut() {
                client.stay.may_be_leaving(now, delay);
            }
        }
        // Those the home knows from before, and those the household has named:
        // they are shown also while they are away.
        let site = format!("{}-", self.wire.site);
        let known: BTreeSet<String> = self
            .shown
            .known(TRACKER)
            .into_iter()
            .filter_map(|id| id.strip_prefix(&site).map(str::to_owned))
            .collect();
        let named = self.settings.devices.iter().flatten();
        let named = named.chain(&self.settings.pausable).cloned();
        let wanted: BTreeSet<String> = named.chain(known.iter().cloned()).collect();
        for client in &all.known {
            let Some((address, fields)) = device(client) else {
                continue;
            };
            if fields.get("is_wired").and_then(Value::as_bool) == Some(false) {
                self.remember_wireless(&address);
            }
            if wanted.contains(&address) || self.clients.contains_key(&address) {
                let client = self.clients.entry(address).or_default();
                merge(&mut client.fields, &fields);
            }
        }
        for client in &all.active {
            self.hear_active(client);
        }
        let addresses: Vec<String> = self.clients.keys().cloned().collect();
        for address in addresses {
            // One that the home knows from before is shown again, whatever
            // Wi-Fi it is on.
            let is_known = self.settings.devices.is_none() && known.contains(&address);
            if let Some(client) = self.clients.get_mut(&address).filter(|_| is_known) {
                client.is_tracked = true;
            }
            self.show_client(&address)?;
        }

        let before: Vec<String> = self.wifi.keys().cloned().collect();
        self.wifi = all.wifi.iter().filter_map(wifi).collect();
        for id in before {
            if !self.wifi.contains_key(&id) {
                self.shown.hide(SWITCH, &format!("wlan-{id}"))?;
            }
        }
        let wifi: Vec<String> = self.wifi.keys().cloned().collect();
        for id in wifi {
            self.show_wifi(&id)?;
        }
        Ok(())
    }

    fn catch_up(all: &mut NetworkAll, message: &WsMessage) {
        let Some(message) = said(message) else {
            return;
        };
        let about = message["meta"]["message"].as_str().unwrap_or_default();
        for item in message["data"].as_array().into_iter().flatten() {
            match about {
                // One that is new is known already.
                "sta:sync" => put(&mut all.active, "mac", item, false),
                "user:sync" => {
                    put(&mut all.active, "mac", item, false);
                    put(&mut all.known, "mac", item, false);
                }
                "user:delete" => all.active.retain(|client| client["mac"] != item["mac"]),
                "events" | "event" => {
                    let is_blocked = match item["key"].as_str().and_then(what_happened) {
                        Some("Blocked") => true,
                        Some("Unblocked") => false,
                        _ => continue,
                    };
                    let item = json!({"mac": who(item), "blocked": is_blocked});
                    put(&mut all.active, "mac", &item, false);
                    put(&mut all.known, "mac", &item, false);
                }
                "wlanconf:sync" | "wlanconf:add" => put(&mut all.wifi, "_id", item, true),
                "wlanconf:delete" => all.wifi.retain(|wifi| wifi["_id"] != item["_id"]),
                _ => {}
            }
        }
    }

    fn hear(&mut self, message: &WsMessage) -> std::result::Result<Next, Refused> {
        let Some(message) = said(message) else {
            return Ok(Next::Listen);
        };
        let about = message["meta"]["message"].as_str().unwrap_or_default();
        for item in message["data"].as_array().into_iter().flatten() {
            match about {
                "sta:sync" => {
                    if let Some(address) = self.hear_active(item) {
                        self.show_client(&address)?;
                    }
                }
                "user:sync" => {
                    if let Some((address, fields)) = device(item) {
                        if let Some(client) = self.clients.get_mut(&address) {
                            merge(&mut client.fields, &fields);
                            self.show_client(&address)?;
                        }
                    }
                }
                "user:delete" => {
                    if let Some((address, _)) = device(item) {
                        self.forget_client(&address)?;
                    }
                }
                "events" | "event" => self.hear_event(item)?,
                "wlanconf:sync" | "wlanconf:add" => {
                    if let Some((id, fields)) = wifi(item) {
                        merge(self.wifi.entry(id.clone()).or_default(), &fields);
                        self.show_wifi(&id)?;
                    }
                }
                "wlanconf:delete" => {
                    if let Some((id, _)) = wifi(item) {
                        self.wifi.remove(&id);
                        self.shown.remove(SWITCH, &format!("wlan-{id}"))?;
                    }
                }
                _ => {}
            }
        }
        Ok(Next::Listen)
    }

    fn away(&mut self) -> std::result::Result<(), Refused> {
        self.shown.hide_all()
    }

    fn next_moment(&self) -> Option<Instant> {
        let clients = self.clients.values();
        let next = clients.filter_map(|client| client.stay.leaves_at()).min()?;
        Some(self.start + next)
    }

    fn moment(&mut self) -> std::result::Result<(), Refused> {
        let now = self.now();
        let left: Vec<String> = self
            .clients
            .iter_mut()
            .filter_map(|(address, client)| client.stay.check(now).then(|| address.clone()))
            .collect();
        for address in left {
            self.show_client(&address)?;
        }
        Ok(())
    }
}

/// Something about the network that can be switched.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Switch {
    /// A device, by its address: on while it may use the network.
    Client(String),
    /// A Wi-Fi, by its id.
    Wifi(String),
}

/// The way from the home to a [`Switch`].
struct Lever {
    switch: Switch,
    wire: Arc<NetworkWire>,
    hands: Hands,
    look: Arc<Notify>,
}

impl Control for Lever {
    fn command(&self, command: Command) -> BoxFuture<'_, std::result::Result<(), ControlError>> {
        Box::pin(async move {
            let is_on = match command {
                Command::TurnOn(_) => true,
                Command::TurnOff(_) => false,
                _ => return Err(ControlError::NotSupported),
            };
            let (wire, switch) = (self.wire.clone(), self.switch.clone());
            let done = self.hands.work(async move {
                let network = NetworkApi::new(&wire.station.client);
                match switch {
                    Switch::Client(address) if is_on => {
                        network.unblock_client(&wire.site, &address).await
                    }
                    Switch::Client(address) => network.block_client(&wire.site, &address).await,
                    Switch::Wifi(id) => network.set_wlan_enabled(&wire.site, &id, is_on).await,
                }
            });
            done.await.map_err(|error| refusal(&error))?;
            // Not every console says by itself that a device is paused.
            self.look.notify_one();
            Ok(())
        })
    }
}

/// How long ago `last_seen` was, in seconds since 1970. A clock that is ahead
/// of the one of the hub means now, and none at all means long ago.
fn since(last_seen: Option<u64>) -> Duration {
    let Some(last_seen) = last_seen else {
        return Duration::MAX;
    };
    let now = SystemTime::now().duration_since(UNIX_EPOCH);
    now.unwrap_or_default()
        .saturating_sub(Duration::from_secs(last_seen))
}

/// The MAC address in `value`, in small letters.
fn address(value: &Value) -> Option<String> {
    let text = value.as_str()?.to_ascii_lowercase();
    let is_one = text.len() == 17 && text.split(':').count() == 6;
    is_one.then_some(text)
}

/// A device the console tells about, with its address.
fn device(client: &Value) -> Option<(String, Fields)> {
    Some((address(&client["mac"])?, client.as_object()?.clone()))
}

/// A Wi-Fi the console tells about, with its id. Its password is left out.
fn wifi(wifi: &Value) -> Option<(String, Fields)> {
    let id = wifi["_id"].as_str().filter(|id| !id.is_empty())?;
    let fields = ["name", "enabled", "is_guest"]
        .iter()
        .filter_map(|field| Some(((*field).to_owned(), wifi.get(*field)?.clone())))
        .collect();
    Some((id.to_owned(), fields))
}

/// What the console says, if it is a message.
fn said(message: &WsMessage) -> Option<Value> {
    let WsMessage::Text(text) = message else {
        return None;
    };
    let message = serde_json::from_str(text).ok();
    if message.is_none() {
        tracing::debug!(target: "cave_home_unifi", "a message of Network that is none");
    }
    message
}

/// `Connected` for `EVT_WU_Connected`: what it is about is in front, W for
/// Wi-Fi.
fn what_happened(key: &str) -> Option<&str> {
    key.rsplit('_').next()
}

/// The address of the device that an event is about.
fn who(event: &Value) -> Option<String> {
    let names = ["user", "client", "guest"];
    names.iter().find_map(|who| address(&event[*who]))
}

/// Work what `item` says into the one of `items` that has the same `id`. If
/// there is none it is added if it `may_be_new`.
fn put(items: &mut Vec<Value>, id: &str, item: &Value, may_be_new: bool) {
    let known = items.iter_mut().find(|known| known[id] == item[id]);
    match (known.and_then(Value::as_object_mut), item.as_object()) {
        (Some(known), Some(new)) => merge(known, new),
        (None, Some(_)) if may_be_new => items.push(item.clone()),
        _ => {}
    }
}

fn merge(known: &mut Fields, new: &Fields) {
    for (name, value) in new {
        known.insert(name.clone(), value.clone());
    }
}

fn text<'f>(fields: &'f Fields, name: &str) -> Option<&'f str> {
    let text = fields.get(name)?.as_str()?;
    (!text.is_empty()).then_some(text)
}

/// The name the household has given a device, or the one it has given itself.
fn client_name(fields: &Fields, address: &str, language: Language) -> String {
    ["name", "hostname"]
        .iter()
        .find_map(|name| text(fields, name).and_then(one_line))
        .unwrap_or_else(|| nameless(address, language))
}

fn tracker_attributes(fields: &Fields, address: &str, presence: Presence) -> Attributes {
    let mut shown = attributes(json!({"source_type": "router"}));
    for (field, name) in [("ip", "ip"), ("hostname", "host_name")] {
        if let Some(text) = text(fields, field) {
            shown.insert(name.to_owned(), json!(text));
        }
    }
    let now: &[&str] = if presence.is_home() { &AT_HOME } else { &[] };
    for name in now.iter().chain(&ALWAYS) {
        if let Some(value) = fields.get(*name) {
            shown.insert((*name).to_owned(), value.clone());
        }
    }
    shown.insert("mac".to_owned(), json!(address));
    shown
}
