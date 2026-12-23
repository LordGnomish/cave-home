// SPDX-License-Identifier: Apache-2.0
//! Who is at home by the phones that the settings name, the Wi-Fi for guests,
//! and the devices a household wants to pause.
//!
//! What is shown and when somebody has left is as in Home Assistant
//! (`components/unifi`, Apache-2.0); what the console says was read in
//! `aiounifi` (MIT), because Ubiquiti documents only an interface that says
//! neither when a device was active last nor what changes.

use super::address::MacAddress;
use super::console::Station;
use super::hands::Hands;
use super::line::{Ears, Next, Side, Wire};
use super::memory::Memory;
use super::shown::{Shown, Thing, attributes};
use super::words::{Language, Part, nameless, one_line};
use super::{Device, NetworkSettings, refusal};
use crate::error::{Result, UnifiError};
use crate::network::NetworkApi;
use crate::network::types::Envelope;
use crate::transport::{HttpMethod, HttpRequest};
use crate::ws::WsMessage;
use async_trait::async_trait;
use cave_home_hub::{
    Attributes, BoxFuture, Command, Control, ControlError, DeviceInfo, Home, Refused,
};
use cave_home_unifi_network::{Presence, Stay};
use serde_json::{Map, Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tokio::sync::Notify;
use tokio::time::Instant;

/// The name of this family in the home, as in Home Assistant.
const PLATFORM: &str = "unifi";
const MANUFACTURER: &str = "Ubiquiti Networks";

const TRACKER: &str = "device_tracker";
const SWITCH: &str = "switch";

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

/// The longest delay before a phone has left. Whoever was not heard of for a day
/// is somewhere else.
pub const LONGEST_AWAY_AFTER: Duration = Duration::from_secs(24 * 60 * 60);

/// How long the console may say nothing about any phone before it is asked. Its
/// stream can be open and silent (`WEBSOCKET_FALLBACK_INTERVAL` of Home
/// Assistant).
const QUIET: Duration = Duration::from_secs(30);

type Fields = Map<String, Value>;

/// What the home knows a phone by, and the switch for a device.
fn tracker_id(site: &str, address: MacAddress) -> String {
    format!("{site}-{address}")
}

fn block_id(address: MacAddress) -> String {
    format!("{BLOCK}{address}")
}

const BLOCK: &str = "block-";

/// What the home knows the switch for the Wi-Fi `id` by.
fn wifi_id(id: &str) -> String {
    format!("{WIFI}{id}")
}

const WIFI: &str = "wlan-";

/// Take out of the home and out of `memory` whom the settings do not name any
/// more, and the switches that nobody wants: nothing would be left of them but a
/// name. The home does not remember them, as it does what a device has lost for a
/// while. `settings` is `None` if it is to know nothing of the network.
///
/// # Errors
/// [`Refused::Stopped`]
pub fn remove_others(
    home: &Home,
    memory: &Memory,
    settings: Option<&NetworkSettings>,
) -> std::result::Result<(), Refused> {
    let mut named = BTreeSet::new();
    let mut followed = BTreeSet::new();
    if let Some(settings) = settings {
        for Device { address, .. } in &settings.follow {
            named.insert((TRACKER, tracker_id(&settings.site, *address)));
            followed.insert(*address);
        }
        let pausable = settings.pausable.iter();
        named.extend(pausable.map(|device| (SWITCH, block_id(device.address))));
    }
    let has_wifi = settings.is_some_and(|settings| settings.guest_wifi.is_some());
    memory.keep_wireless(&followed);
    for own in home.own_entities(PLATFORM) {
        let domain = match own.domain() {
            TRACKER => TRACKER,
            // Which of them are for guests only the console knows.
            SWITCH if own.unique_id().starts_with(WIFI) && has_wifi => continue,
            SWITCH => SWITCH,
            _ => continue,
        };
        if !named.contains(&(domain, own.unique_id().to_owned())) {
            if let Err(Refused::Stopped) = own.forget() {
                return Err(Refused::Stopped);
            }
        }
    }
    Ok(())
}

/// The way to Network.
pub struct NetworkWire {
    pub station: Arc<Station>,
    pub site: String,
    /// Whether the settings name a device, and whether they want a switch for a
    /// Wi-Fi. What they do not want the console is not asked for.
    has_devices: bool,
    has_wifi: bool,
    /// Whether the console did not have the site when it was asked last.
    is_lost: AtomicBool,
}

/// Everything Network knows that the home wants to know.
pub struct NetworkAll {
    /// The devices that are connected, or were a moment ago.
    active: Vec<Value>,
    /// All devices that have ever been there.
    known: Vec<Value>,
    wifi: Vec<Value>,
    clock: Option<Clock>,
}

/// The time by the clock of the console at one moment, in seconds since 1970.
#[derive(Clone, Copy)]
struct Clock {
    time: i64,
    at: Instant,
}

impl NetworkWire {
    pub fn new(station: Arc<Station>, settings: &NetworkSettings) -> Self {
        Self {
            station,
            site: settings.site.clone(),
            has_devices: !(settings.follow.is_empty() && settings.pausable.is_empty()),
            has_wifi: settings.guest_wifi.is_some(),
            is_lost: AtomicBool::new(false),
        }
    }

    /// What is in this list, and the time by the clock of the console if it says
    /// so.
    async fn list(&self, what: &str) -> Result<(Vec<Value>, Option<Clock>)> {
        let client = &self.station.client;
        let url = client.console().network_site_url(&self.site, what);
        let request = HttpRequest::new(HttpMethod::Get, url);
        let answer = client.send(request, "home/network").await?;
        let at = Instant::now();
        let clock = answer.date().map(|time| Clock { time, at });
        let answer: Envelope<Value> = answer.json_body()?;
        Ok((answer.into_data()?, clock))
    }

    /// The same if the home `wants` it, and nothing otherwise.
    async fn list_if(&self, wants: bool, what: &str) -> Result<(Vec<Value>, Option<Clock>)> {
        if wants {
            self.list(what).await
        } else {
            Ok((Vec::new(), None))
        }
    }

    /// An error if the console does not have the site.
    async fn has_site(&self) -> Result<()> {
        let sites = NetworkApi::new(&self.station.client).sites().await?;
        let is_there = sites.iter().any(|site| site.name == self.site);
        self.is_lost.store(!is_there, Ordering::Relaxed);
        if is_there {
            Ok(())
        } else {
            Err(UnifiError::NoSuchSite(self.site.clone()))
        }
    }

    /// Why the console has refused: it does so as well when it does not have
    /// the site.
    async fn why(&self, refused: UnifiError) -> UnifiError {
        if !matches!(refused, UnifiError::Unauthorized(_)) {
            return refused;
        }
        match self.has_site().await {
            Err(missing @ UnifiError::NoSuchSite(_)) => missing,
            _ => refused,
        }
    }

    /// The devices on the Wi-Fi at this moment without those of the guests: what
    /// somebody of the family may carry.
    pub async fn on_the_wifi(&self) -> Result<Vec<Device>> {
        self.station.client.ensure_session().await?;
        match self.list("stat/sta").await {
            Err(refused) => Err(self.why(refused).await),
            Ok((active, _)) => Ok(active.iter().filter_map(carried).collect()),
        }
    }

    async fn everything(&self) -> Result<NetworkAll> {
        let (active, known, wifi) = tokio::join!(
            self.list_if(self.has_devices, "stat/sta"),
            self.list_if(self.has_devices, "rest/user"),
            self.list_if(self.has_wifi, "rest/wlanconf")
        );
        // An account that may only look does not see how the Wi-Fi is set up.
        // The phones are there all the same.
        let wifi = match wifi {
            Err(UnifiError::Forbidden(_) | UnifiError::Http { status: 0, .. })
                if self.has_devices =>
            {
                Vec::new()
            }
            other => other?.0,
        };
        let (active, clock) = active?;
        Ok(NetworkAll {
            active,
            known: known?.0,
            wifi,
            clock,
        })
    }
}

#[async_trait]
impl Wire for NetworkWire {
    type All = NetworkAll;

    async fn open(&self) -> Result<(Ears, NetworkAll)> {
        let client = &self.station.client;
        client.ensure_session().await?;
        if self.is_lost.load(Ordering::Relaxed) {
            // To try it all the same would be to sign in once more each time.
            self.has_site().await?;
        }
        // First listen, then look: what changes in between is heard.
        let url = client.console().network_events_ws_url(&self.site);
        let stream = match self.station.listen(url).await {
            Err(refused) => return Err(self.why(refused).await),
            Ok(stream) => stream,
        };
        Ok((Ears::new([stream]), self.look().await?))
    }

    async fn look(&self) -> Result<NetworkAll> {
        match self.everything().await {
            Err(refused) => Err(self.why(refused).await),
            all => all,
        }
    }

    fn is_open(&self) {
        self.station.gate.is_open();
    }
}

/// A device that the settings name.
#[derive(Default)]
struct Client {
    /// Its name, if it says who is at home.
    followed: Option<String>,
    /// Its name, if it can be paused.
    pausable: Option<String>,
    /// What the console has told about it.
    fields: Fields,
    stay: Stay,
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
    /// Those that the settings name. Of all others nothing is kept.
    clients: BTreeMap<MacAddress, Client>,
    /// By id.
    wifi: BTreeMap<String, Fields>,
    /// The clock of [`Stay`] begins here.
    start: Instant,
    /// `None` if the console does not say how late it is.
    clock: Option<Clock>,
    /// When the console has said something about any phone.
    heard: Instant,
}

impl NetworkSide {
    pub fn new(
        home: Home,
        mut settings: NetworkSettings,
        language: Language,
        memory: Arc<Memory>,
        wire: Arc<NetworkWire>,
        hands: Hands,
        look: Arc<Notify>,
    ) -> Self {
        settings.away_after = settings.away_after.min(LONGEST_AWAY_AFTER);
        let mut clients = BTreeMap::<MacAddress, Client>::new();
        let name = |device: &Device| {
            one_line(&device.name).unwrap_or_else(|| nameless(device.address, language))
        };
        for device in &settings.follow {
            clients.entry(device.address).or_default().followed = Some(name(device));
        }
        for device in &settings.pausable {
            clients.entry(device.address).or_default().pausable = Some(name(device));
        }
        Self {
            settings,
            language,
            memory,
            wire,
            hands,
            look,
            shown: Shown::new(home, PLATFORM),
            clients,
            wifi: BTreeMap::new(),
            start: Instant::now(),
            clock: None,
            heard: Instant::now(),
        }
    }

    fn now(&self) -> Duration {
        self.start.elapsed()
    }

    /// The console has said something about a device it knows, wherever that
    /// is. Returns its address if the settings name it.
    fn hear_known(&mut self, device: &Value) -> Option<MacAddress> {
        let address = address(&device["mac"])?;
        let client = self.clients.get_mut(&address)?;
        merge(&mut client.fields, device.as_object()?);
        let is_wireless = device["is_wired"] == json!(false);
        if is_wireless && client.followed.is_some() && self.memory.remember_wireless(address) {
            self.wire.station.gate.keep();
        }
        Some(address)
    }

    /// The same about a device that is connected.
    fn hear_active(&mut self, device: &Value) -> Option<MacAddress> {
        let address = self.hear_known(device)?;
        // One that has left may be listed as if it were plugged in.
        let is_wired = device["is_wired"] == json!(true);
        let is_mistaken = is_wired && self.memory.is_wireless(address);
        let (now, delay) = (self.now(), self.settings.away_after);
        let silent_for = self.since(device["last_seen"].as_i64());
        let client = self.clients.get_mut(&address);
        if let Some(client) = client.filter(|_| !is_mistaken) {
            client.stay.heard_of(now, silent_for, delay);
        }
        Some(address)
    }

    /// How long ago `last_seen` was, which is a time by the clock of the
    /// console, in seconds since 1970. No time at all means long ago.
    ///
    /// Either clock may be wrong, that of the hub or that of the console, and be
    /// put right while the home listens. So both count, and the one that says
    /// less: a wrong clock keeps somebody at home for longer, and sends nobody
    /// away.
    fn since(&self, last_seen: Option<i64>) -> Duration {
        let Some(last_seen) = last_seen else {
            return Duration::MAX;
        };
        let there = self.clock.map(|Clock { time, at }| {
            let since = i64::try_from(at.elapsed().as_secs()).unwrap_or(i64::MAX);
            time.saturating_add(since)
        });
        let here = seconds();
        let now = there.map_or(here, |there| there.min(here));
        let seconds = now.saturating_sub(last_seen);
        Duration::from_secs(u64::try_from(seconds).unwrap_or(0))
    }

    /// Have the home show the device at `address` as it is.
    fn show_client(&mut self, address: MacAddress) -> std::result::Result<(), Refused> {
        let Some(client) = self.clients.get(&address) else {
            return Ok(());
        };
        let name = client.followed.as_ref().or(client.pausable.as_ref());
        let device = name.map(|name| DeviceInfo {
            connections: vec![("mac".to_owned(), address.to_string())],
            manufacturer: text(&client.fields, "oui").and_then(one_line),
            name: Some(name.clone()),
            ..DeviceInfo::default()
        });
        if let Some(name) = &client.pausable {
            let unique_id = block_id(address);
            let thing = Thing {
                domain: SWITCH,
                unique_id: unique_id.clone(),
                name: Part::NetworkAccess.name(name, self.language),
                device: device.clone(),
            };
            let control = self.control(Switch::Client(address));
            self.shown.add(thing, || Some(control))?;
            let is_paused = client.fields.get("blocked") == Some(&json!(true));
            let state = if is_paused { "off" } else { "on" };
            let more = attributes(json!({"device_class": "switch"}));
            self.shown.report(SWITCH, &unique_id, state, more)?;
        }
        if let Some(name) = &client.followed {
            let unique_id = tracker_id(&self.wire.site, address);
            let thing = Thing {
                domain: TRACKER,
                unique_id: unique_id.clone(),
                name: name.clone(),
                device,
            };
            self.shown.add(thing, || None)?;
            let presence = client.stay.presence();
            let state = match presence {
                Presence::Home => "home",
                Presence::Away => "not_home",
            };
            let more = tracker_attributes(&client.fields, address, presence);
            self.shown.report(TRACKER, &unique_id, state, more)?;
        }
        Ok(())
    }

    /// Have the home show the Wi-Fi `id` if it is one for guests, and no switch
    /// for it if it is not, or is not any more.
    fn show_wifi(&mut self, id: &str) -> std::result::Result<(), Refused> {
        let Some(fields) = self.wifi.get(id) else {
            return Ok(());
        };
        let name = text(fields, "name").unwrap_or_default().to_owned();
        let is_marked = fields.get("is_guest").and_then(Value::as_bool) == Some(true);
        let guests = self.settings.guest_wifi.as_ref();
        let is_wanted = guests.is_some_and(|names| is_marked || names.contains(&name));
        let is_on = fields.get("enabled").and_then(Value::as_bool);
        let unique_id = wifi_id(id);
        let (Some(name), true) = (one_line(&name), is_wanted) else {
            return self.shown.remove(SWITCH, &unique_id);
        };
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
        self.show_client(address)
    }

    /// The console does not know this device any more. The settings still name
    /// it, so it stays in the home, and nobody is there with it.
    fn hear_deleted(&mut self, device: &Value) -> std::result::Result<(), Refused> {
        let Some(address) = address(&device["mac"]) else {
            return Ok(());
        };
        if let Some(client) = self.clients.get_mut(&address) {
            client.fields = Fields::new();
            client.stay = Stay::default();
        }
        self.show_client(address)
    }
}

impl Side for NetworkSide {
    type All = NetworkAll;

    fn show(&mut self, all: NetworkAll, is_new: bool) -> std::result::Result<(), Refused> {
        self.clock = all.clock;
        self.heard = Instant::now();
        let (now, delay) = (self.now(), self.settings.away_after);
        if is_new {
            // Nobody has listened. Whoever was at home then is given time: the
            // console may have started a moment ago and not know them yet.
            for client in self.clients.values_mut() {
                client.stay.may_be_leaving(now, delay);
            }
        }
        for device in &all.known {
            self.hear_known(device);
        }
        for device in &all.active {
            self.hear_active(device);
        }
        let addresses: Vec<MacAddress> = self.clients.keys().copied().collect();
        for address in addresses {
            self.show_client(address)?;
        }

        let before: Vec<String> = self.wifi.keys().cloned().collect();
        self.wifi = all.wifi.iter().filter_map(wifi).collect();
        for id in before {
            if !self.wifi.contains_key(&id) {
                self.shown.hide(SWITCH, &wifi_id(&id))?;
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
                // One that is not in the list has been heard all the same.
                "sta:sync" => put(&mut all.active, "mac", item, false),
                "user:sync" | "user:add" => {
                    put(&mut all.active, "mac", item, false);
                    put(&mut all.known, "mac", item, about == "user:add");
                }
                "user:delete" => {
                    for list in [&mut all.active, &mut all.known] {
                        list.retain(|client| client["mac"] != item["mac"]);
                    }
                }
                "events" | "event" => {
                    let is_blocked = match item["key"].as_str().and_then(what_happened) {
                        Some("Blocked") => true,
                        Some("Unblocked") => false,
                        _ => continue,
                    };
                    let address = who(item).map(|address| address.to_string());
                    let item = json!({"mac": address, "blocked": is_blocked});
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
        if about == "sta:sync" {
            self.heard = Instant::now();
        }
        for item in message["data"].as_array().into_iter().flatten() {
            match about {
                "sta:sync" => {
                    if let Some(address) = self.hear_active(item) {
                        self.show_client(address)?;
                    }
                }
                "user:sync" | "user:add" => {
                    if let Some(address) = self.hear_known(item) {
                        self.show_client(address)?;
                    }
                }
                "user:delete" => self.hear_deleted(item)?,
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
                        self.shown.remove(SWITCH, &wifi_id(&id))?;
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
        let left: Vec<MacAddress> = self
            .clients
            .iter_mut()
            .filter_map(|(address, client)| client.stay.check(now).then_some(*address))
            .collect();
        for address in left {
            self.show_client(address)?;
        }
        Ok(())
    }

    fn next_look(&self) -> Option<Instant> {
        // A Wi-Fi says by itself that it is switched.
        (!self.clients.is_empty()).then(|| self.heard + QUIET)
    }
}

/// Something about the network that can be switched.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Switch {
    /// A device: on while it may use the network.
    Client(MacAddress),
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
                        let address = address.to_string();
                        network.unblock_client(&wire.site, &address).await
                    }
                    Switch::Client(address) => {
                        let address = address.to_string();
                        network.block_client(&wire.site, &address).await
                    }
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

/// The time by the clock of the hub, in seconds since 1970.
fn seconds() -> i64 {
    let now = SystemTime::now().duration_since(UNIX_EPOCH);
    i64::try_from(now.unwrap_or_default().as_secs()).unwrap_or(i64::MAX)
}

/// The MAC address in `value`.
fn address(value: &Value) -> Option<MacAddress> {
    value.as_str()?.parse().ok()
}

/// A device in the list of those that are connected, `None` if it has a cable or is
/// that of a guest.
fn carried(active: &Value) -> Option<Device> {
    if active["is_wired"] != json!(false) || active["is_guest"] == json!(true) {
        return None;
    }
    let address = address(&active["mac"])?;
    let fields = active.as_object()?;
    let mut names = ["name", "hostname"].into_iter();
    let name = names.find_map(|name| one_line(text(fields, name)?));
    Some(Device {
        name: name.unwrap_or_else(|| nameless(address, Language::English)),
        address,
    })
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
fn who(event: &Value) -> Option<MacAddress> {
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

fn tracker_attributes(fields: &Fields, address: MacAddress, presence: Presence) -> Attributes {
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
    shown.insert("mac".to_owned(), json!(address.to_string()));
    shown
}

#[cfg(test)]
mod tests {
    use super::super::console::parts::Parts;
    use super::*;
    use crate::testing::TestResult;
    use crate::testing::house::{MIRA, TELEVISION, phone};
    use std::time::Duration;
    use tokio::time::{Instant, advance};

    /// The side of a home with these settings.
    fn side(parts: &Parts, settings: NetworkSettings) -> NetworkSide {
        let wire = Arc::new(NetworkWire::new(parts.station.clone(), &settings));
        NetworkSide::new(
            parts.home.clone(),
            settings,
            Language::English,
            parts.memory.clone(),
            wire,
            parts.hands.clone(),
            Arc::default(),
        )
    }

    /// A Wi-Fi says by itself that it is switched, and nobody else is looked for.
    #[tokio::test]
    async fn a_home_that_follows_nobody_looks_at_nothing_in_between() -> TestResult {
        let parts = Parts::new()?;
        let side = side(&parts, NetworkSettings::default());
        assert_eq!(side.next_look(), None);
        parts.stop().await
    }

    /// As long as the console talks about the phones, it is not asked. When it
    /// says nothing about any of them, half a minute is long enough.
    #[tokio::test(start_paused = true)]
    async fn the_phones_are_looked_at_when_nothing_is_said_about_them() -> TestResult {
        let parts = Parts::new()?;
        let mira = Device {
            name: "Mira".to_owned(),
            address: MIRA.parse()?,
        };
        let settings = NetworkSettings {
            follow: vec![mira],
            ..NetworkSettings::default()
        };
        let mut side = side(&parts, settings);
        let all = || NetworkAll {
            active: vec![phone(MIRA, "Mira")],
            known: Vec::new(),
            wifi: Vec::new(),
            clock: None,
        };
        side.show(all(), true)?;
        let left = |side: &NetworkSide| {
            let next = side.next_look();
            next.map(|next| (next - Instant::now()).as_secs())
        };
        assert_eq!(left(&side), Some(30));
        advance(Duration::from_secs(20)).await;
        for (about, data, wanted) in [
            ("device:sync", json!({"mac": "00:00:5e:00:53:f0"}), 10),
            ("sta:sync", phone(TELEVISION, "Television"), 30),
        ] {
            let message = json!({"meta": {"message": about}, "data": [data]});
            side.hear(&WsMessage::Text(message.to_string()))?;
            assert_eq!(left(&side), Some(wanted), "{about}");
        }
        advance(Duration::from_secs(29)).await;
        side.show(all(), false)?;
        assert_eq!(left(&side), Some(30));
        parts.stop().await
    }
}
