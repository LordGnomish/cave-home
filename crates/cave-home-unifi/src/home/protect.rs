// SPDX-License-Identifier: Apache-2.0
//! Who rings, and what the cameras see.
//!
//! With the name and the password of a local account the home hears the same
//! stream as the pages of the console; it is not documented and was read in
//! `uiprotect` (MIT). With an API key it uses the interface that is
//! documented (<https://developer.ui.com/protect>), which does not say whether
//! a camera records and cannot change that or its privacy.
//!
//! What is shown is as in Home Assistant (`components/unifiprotect`,
//! Apache-2.0). It has the sensors for movement and for what was recognised
//! from the documented interface only, and no doorbell with a key alone.

use super::console::Station;
use super::hands::Hands;
use super::line::{Ears, Next, Side, Wire};
use super::memory::{Before, Memory};
use super::pictures::Pictures;
use super::refusal;
use super::shown::{Shown, Thing, attributes};
use super::words::{Language, Part, one_line};
use crate::error::{Result, UnifiError};
use crate::protect::update::{Action, Update};
use crate::transport::{HttpMethod, HttpRequest};
use crate::ws::WsMessage;
use async_trait::async_trait;
use cave_home_hub::{
    Attributes, BoxFuture, Command, Control, ControlError, DeviceInfo, Home, Refused,
};
use cave_home_unifi_protect::{Change, Sight, SmartDetectType, Watch};
use parking_lot::Mutex;
use serde_json::{Value, json};
use std::collections::{BTreeMap, VecDeque};
use std::sync::Arc;
use std::time::Duration;
use tokio::time::Instant;

/// The name of this family in the home, as in Home Assistant.
const PLATFORM: &str = "unifiprotect";
const MANUFACTURER: &str = "Ubiquiti";

const CAMERA: &str = "camera";
const SENSOR: &str = "binary_sensor";
const SELECT: &str = "select";
const SWITCH: &str = "switch";
const EVENT: &str = "event";

/// How many cameras the home has room for. The largest console takes fewer.
pub const MAX_CAMERAS: usize = 128;

/// When a camera records, in the order in which Home Assistant offers it.
pub const RECORDING_MODES: [&str; 5] = ["adaptive", "always", "never", "schedule", "detections"];
const NEVER: &str = "never";

/// The name of the zone that covers the whole picture. Home Assistant uses the
/// same, so the privacy that one of them has turned on is seen by the other
/// (`PRIVACY_ZONE_NAME` of `uiprotect`).
const PRIVACY_ZONE: &str = "pyufp_privacy_zone";

/// How often the cameras are looked at although the console has said nothing
/// (`DEVICE_UPDATE_INTERVAL` of `uiprotect`).
const LOOK_EVERY: Duration = Duration::from_secs(15 * 60);

/// How many rings are remembered, so that one is not heard twice.
const RINGS: usize = 32;

/// The cameras as the console has described them, by id.
type Cameras = Arc<Mutex<BTreeMap<String, Value>>>;

/// The way to Protect.
pub struct ProtectWire {
    pub station: Arc<Station>,
    pub cameras: Cameras,
}

/// Everything Protect knows that the home wants to know.
pub struct ProtectAll {
    cameras: Vec<Value>,
    /// The console itself: some of its settings are for all cameras.
    console: Value,
}

impl ProtectWire {
    pub fn new(station: Arc<Station>) -> Self {
        Self {
            station,
            cameras: Cameras::default(),
        }
    }

    async fn everything(&self) -> Result<Value> {
        let client = &self.station.client;
        let url = client.console().protect_url("bootstrap");
        client.get_json(url, "home/protect").await
    }

    /// Have the console change what is in `changes` about a camera.
    pub async fn change(&self, camera: &str, changes: &Value) -> Result<()> {
        let client = &self.station.client;
        let url = client.console().protect_url(&format!("cameras/{camera}"));
        let request = HttpRequest::new(HttpMethod::Patch, url).json(changes)?;
        client.send(request, "home/camera").await.map(|_| ())
    }

    /// Have a camera record in this `mode`.
    pub async fn record(&self, camera: &str, mode: &str) -> Result<()> {
        let is_shared = self
            .cameras
            .lock()
            .get(camera)
            .is_some_and(|camera| camera["useGlobal"] == json!(true));
        if is_shared {
            return Err(UnifiError::InvalidArgument(
                "the camera records as the console does for all cameras".to_owned(),
            ));
        }
        let changes = json!({"recordingSettings": {"mode": mode}});
        self.change(camera, &changes).await
    }

    /// Ask for a picture of the moment.
    pub async fn picture(&self, camera: &str) -> Result<crate::transport::HttpResponse> {
        let client = &self.station.client;
        let console = client.console();
        let url = if self.station.has_key {
            console.protect_integration_url(&format!("cameras/{camera}/snapshot"))
        } else {
            // A new picture and not the last one the console has shown.
            console.protect_url(&format!("cameras/{camera}/snapshot?force=true"))
        };
        let request = HttpRequest::new(HttpMethod::Get, url);
        client.send(request, "home/picture").await
    }
}

#[async_trait]
impl Wire for ProtectWire {
    type All = ProtectAll;

    async fn open(&self) -> Result<(Ears, ProtectAll)> {
        let client = &self.station.client;
        client.ensure_session().await?;
        let console = client.console();
        if self.station.has_key {
            let streams: [_; 2] = tokio::try_join!(
                self.station
                    .listen(console.protect_subscribe_ws_url("events")),
                self.station
                    .listen(console.protect_subscribe_ws_url("devices")),
            )?
            .into();
            return Ok((Ears::new(streams), self.look().await?));
        }
        // The stream goes on from where this answer ends.
        let everything = self.everything().await?;
        let mut url = console.protect_updates_ws_url();
        if let Some(last) = everything["lastUpdateId"].as_str() {
            url = url::Url::parse_with_params(&url, [("lastUpdateId", last)])
                .map_err(|error| UnifiError::Decode(error.to_string()))?
                .into();
        }
        let stream = self.station.listen(url).await?;
        Ok((Ears::new([stream]), everything.into()))
    }

    async fn look(&self) -> Result<ProtectAll> {
        if !self.station.has_key {
            return self.everything().await.map(Into::into);
        }
        let client = &self.station.client;
        let url = client.console().protect_integration_url("cameras");
        Ok(ProtectAll {
            cameras: client.get_json(url, "home/protect").await?,
            console: Value::Null,
        })
    }

    fn is_open(&self) {
        self.station.gate.is_open();
    }
}

impl From<Value> for ProtectAll {
    fn from(mut everything: Value) -> Self {
        let mut take = |name: &str| everything.get_mut(name).map(Value::take);
        let cameras = match take("cameras") {
            Some(Value::Array(cameras)) => cameras,
            _ => Vec::new(),
        };
        Self {
            cameras,
            console: take("nvr").unwrap_or_default(),
        }
    }
}

/// What the home has of Protect.
pub struct ProtectSide {
    language: Language,
    memory: Arc<Memory>,
    wire: Arc<ProtectWire>,
    hands: Hands,
    pictures: Pictures,
    shown: Shown,
    watch: Watch,
    /// The clock of `watch` begins here.
    start: Instant,
    /// When the home has seen all of it.
    looked: Instant,
    /// The settings for all cameras.
    console: Value,
    /// The last rings, the oldest first.
    rings: VecDeque<String>,
}

/// What a camera is at the moment.
struct View {
    /// What tells it from all others, for ever.
    address: String,
    name: String,
    device: DeviceInfo,
    is_connected: bool,
    /// `recording` or `idle`, `None` if there is no picture.
    picture: Option<&'static str>,
    /// `None` if the console does not say.
    mode: Option<String>,
    is_doorbell: bool,
    /// Whether it says when something moves.
    sees_motion: bool,
    /// What it can recognise, and whether it does.
    recognises: Vec<(SmartDetectType, bool)>,
    /// `None` if it has no such function.
    is_private: Option<bool>,
}

impl View {
    /// The camera itself for the home.
    fn camera(&self, unique_id: &str) -> Thing {
        Thing {
            domain: CAMERA,
            unique_id: unique_id.to_owned(),
            name: self.name.clone(),
            device: Some(self.device.clone()),
        }
    }

    /// Something about the camera for the home.
    fn thing(
        &self,
        domain: &'static str,
        unique_id: &str,
        part: Part,
        language: Language,
    ) -> Thing {
        Thing {
            domain,
            name: part.name(&self.name, language),
            ..self.camera(unique_id)
        }
    }
}

impl ProtectSide {
    pub fn new(
        home: Home,
        language: Language,
        memory: Arc<Memory>,
        wire: Arc<ProtectWire>,
        hands: Hands,
        pictures: Pictures,
    ) -> Self {
        Self {
            language,
            memory,
            wire,
            hands,
            pictures,
            shown: Shown::new(home, PLATFORM),
            watch: Watch::default(),
            start: Instant::now(),
            looked: Instant::now(),
            console: Value::Null,
            rings: VecDeque::new(),
        }
    }

    fn now(&self) -> Duration {
        self.start.elapsed()
    }

    /// The camera `id` as the console has described it last.
    fn camera(&self, id: &str) -> Option<Value> {
        self.wire.cameras.lock().get(id).cloned()
    }

    /// What tells the camera `id` from all others, for ever.
    fn address(&self, id: &str) -> Option<String> {
        self.camera(id)?["mac"].as_str().and_then(one_line)
    }

    /// Have the home show the camera `id` as it is.
    fn show_camera(&mut self, id: &str) -> std::result::Result<(), Refused> {
        let Some(view) = self.camera(id).and_then(|camera| self.view(&camera)) else {
            // The console has let it go, if it ever was one of its own.
            return self
                .address(id)
                .map_or(Ok(()), |address| self.hide_camera(&address));
        };
        let language = self.language;
        let picture = format!("{}_0", view.address);
        let own = self.shown.add(view.camera(&picture), || None)?;
        if let Some(own) = own {
            self.pictures.has(id, own);
        }
        if let Some(state) = view.picture.filter(|_| view.is_connected) {
            let more = json!({
                "brand": MANUFACTURER, "model_name": view.device.model,
                "motion_detection": view.sees_motion,
            });
            self.shown
                .report(CAMERA, &picture, state, attributes(more))?;
        } else {
            self.shown.hide(CAMERA, &picture)?;
        }

        let motion = format!("{}_motion", view.address);
        self.shown
            .add(view.thing(SENSOR, &motion, Part::Motion, language), || None)?;
        self.show_sight(id, &view, Sight::Motion, view.sees_motion)?;
        for (kind, is_on) in &view.recognises {
            let Some((key, name)) = sensor(Sight::Known(*kind)) else {
                continue;
            };
            let unique_id = format!("{}_{key}", view.address);
            self.shown
                .add(view.thing(SENSOR, &unique_id, name, language), || None)?;
            self.show_sight(id, &view, Sight::Known(*kind), *is_on)?;
        }

        let bell = format!("{}_doorbell", view.address);
        // With a key the console does not say which camera is a doorbell. One
        // that has rung is one.
        if view.is_doorbell || self.shown.is_known(EVENT, &bell) {
            self.shown
                .add(view.thing(EVENT, &bell, Part::Doorbell, language), || None)?;
            if view.is_connected {
                self.shown.listen(&bell, bell_attributes())?;
            } else {
                self.shown.hide(EVENT, &bell)?;
            }
        }

        self.show_settings(id, &view)
    }

    /// Have the home show when the camera `id` records, and its privacy, if the
    /// console says so.
    fn show_settings(&mut self, id: &str, view: &View) -> std::result::Result<(), Refused> {
        if let Some(mode) = &view.mode {
            let unique_id = format!("{}_recording_mode", view.address);
            let recorder: Arc<dyn Control> = Arc::new(Recorder {
                camera: id.to_owned(),
                wire: self.wire.clone(),
                hands: self.hands.clone(),
            });
            self.shown.add(
                view.thing(SELECT, &unique_id, Part::RecordingMode, self.language),
                || Some(recorder),
            )?;
            if view.is_connected {
                let more = attributes(json!({"options": RECORDING_MODES}));
                self.shown.report(SELECT, &unique_id, mode, more)?;
            } else {
                self.shown.hide(SELECT, &unique_id)?;
            }
        }
        if let Some(is_private) = view.is_private {
            let unique_id = format!("{}_privacy_mode", view.address);
            let curtain = Curtain {
                camera: id.to_owned(),
                address: view.address.clone(),
                wire: self.wire.clone(),
                hands: self.hands.clone(),
                memory: self.memory.clone(),
            };
            let curtain: Arc<dyn Control> = Arc::new(curtain);
            self.shown.add(
                view.thing(SWITCH, &unique_id, Part::Privacy, self.language),
                || Some(curtain),
            )?;
            if view.is_connected {
                let state = if is_private { "on" } else { "off" };
                let before = self.memory.before_privacy(&view.address);
                let more = before.filter(|_| is_private).map(|before| {
                    json!({"prev_mic_level": before.microphone, "prev_record_mode": before.recording})
                });
                let more = attributes(more.unwrap_or_default());
                self.shown.report(SWITCH, &unique_id, state, more)?;
            } else {
                self.shown.hide(SWITCH, &unique_id)?;
            }
        }
        Ok(())
    }

    /// Have the home show whether the camera `id` sees this now. `is_on`:
    /// whether it would say so.
    fn show_sight(
        &mut self,
        id: &str,
        view: &View,
        sight: Sight,
        is_on: bool,
    ) -> std::result::Result<(), Refused> {
        let Some((key, _)) = sensor(sight) else {
            return Ok(());
        };
        let unique_id = format!("{}_{key}", view.address);
        if !view.is_connected || !is_on {
            return self.shown.hide(SENSOR, &unique_id);
        }
        // What it was told when the event began has more in it.
        let is_seen = self.watch.is_seen(id, sight);
        if is_seen && self.shown.is_available(SENSOR, &unique_id) {
            return Ok(());
        }
        let state = if is_seen { "on" } else { "off" };
        self.shown
            .report(SENSOR, &unique_id, state, sight_attributes(sight))
    }

    /// The camera `camera` for the home, `None` if it is none of this console.
    fn view(&self, camera: &Value) -> Option<View> {
        let is = |name: &str| camera[name] == json!(true);
        if camera["isAdopted"] == json!(false) || is("isAdoptedByOther") {
            return None;
        }
        let word = |name: &str| camera[name].as_str().and_then(one_line);
        let address = word("mac")?;
        let model = word("marketName").or_else(|| word("type"));
        let name = word("name")
            .or_else(|| model.clone())
            .unwrap_or_else(|| "UniFi".to_owned());
        let device = DeviceInfo {
            identifiers: vec![(PLATFORM.to_owned(), address.clone())],
            connections: vec![("mac".to_owned(), with_colons(&address))],
            manufacturer: Some(MANUFACTURER.to_owned()),
            model,
            name: Some(name.clone()),
            sw_version: word("firmwareVersion"),
            ..DeviceInfo::default()
        };

        let features = &camera["featureFlags"];
        // A camera can go by the settings for all of them.
        let settings = |name: &str| {
            let shared = &self.console["globalCameraSettings"][name];
            if is("useGlobal") && shared.is_object() {
                shared
            } else {
                &camera[name]
            }
        };
        let recording = settings("recordingSettings");
        let mode = recording["mode"].as_str();
        // One that never records does not say what it sees either.
        let is_awake = mode != Some(NEVER);
        let types = |list: &Value| -> Vec<SmartDetectType> {
            let list = list.as_array().into_iter().flatten();
            list.filter_map(|name| SmartDetectType::parse(name.as_str()?))
                .collect()
        };
        let enabled = types(&settings("smartDetectSettings")["objectTypes"]);
        let recognises = types(&features["smartDetectTypes"])
            .into_iter()
            .map(|kind| (kind, is_awake && enabled.contains(&kind)))
            .collect();
        let zones = camera["privacyZones"].as_array();
        let is_private = zones
            .filter(|_| features["hasPrivacyMask"] == json!(true))
            .map(|zones| zones.iter().any(|zone| zone["name"] == PRIVACY_ZONE));
        let kind = camera["type"].as_str().unwrap_or_default();
        Some(View {
            is_connected: camera["state"] == "CONNECTED",
            // One without its lens sees nothing.
            picture: (features["lensType"] != "none").then_some(if is("isRecording") {
                "recording"
            } else {
                "idle"
            }),
            is_doorbell: features["isDoorbell"] == json!(true)
                || kind.to_lowercase().contains("doorbell"),
            sees_motion: is_awake && recording["enableMotionDetection"] != json!(false),
            mode: mode.map(str::to_owned),
            recognises,
            is_private,
            address,
            name,
            device,
        })
    }

    /// Take in what the console says about one thing.
    fn hear_update(&mut self, update: Update) -> std::result::Result<Next, Refused> {
        match (update.model.as_str(), update.action) {
            ("event", Action::Add | Action::Update) => self.hear_event(&update),
            ("event", Action::Remove) => {
                let over = self.watch.ends(&update.id);
                self.tell(over, None)?;
                Ok(Next::Listen)
            }
            ("camera", Action::Remove) => {
                let camera = self.wire.cameras.lock().remove(&update.id);
                if let Some(address) = camera.as_ref().and_then(|camera| camera["mac"].as_str()) {
                    self.remove_camera(address)?;
                }
                Ok(Next::Listen)
            }
            ("camera", _) => {
                let known = self.camera(&update.id);
                let Some(mut camera) = known else {
                    return Ok(Next::LookAgain);
                };
                merge(&mut camera, update.data);
                self.wire.cameras.lock().insert(update.id.clone(), camera);
                self.show_camera(&update.id)?;
                Ok(Next::Listen)
            }
            ("nvr", Action::Update) => {
                let is_for_all = !update.data["globalCameraSettings"].is_null();
                merge(&mut self.console, update.data);
                if is_for_all {
                    self.show_cameras()?;
                }
                Ok(Next::Listen)
            }
            _ => Ok(Next::Listen),
        }
    }

    fn show_cameras(&mut self) -> std::result::Result<(), Refused> {
        let ids: Vec<String> = self.wire.cameras.lock().keys().cloned().collect();
        ids.iter().try_for_each(|id| self.show_camera(id))
    }

    /// Nobody knows how anything about the camera with this address is.
    fn hide_camera(&mut self, address: &str) -> std::result::Result<(), Refused> {
        let mut entities = entities(address).into_iter();
        entities.try_for_each(|(domain, unique_id)| self.shown.hide(domain, &unique_id))
    }

    fn remove_camera(&mut self, address: &str) -> std::result::Result<(), Refused> {
        let mut entities = entities(address).into_iter();
        entities.try_for_each(|(domain, unique_id)| self.shown.remove(domain, &unique_id))
    }

    /// Something has begun, goes on or is over.
    fn hear_event(&mut self, update: &Update) -> std::result::Result<Next, Refused> {
        let event = &update.data;
        let mut place = ["camera", "cameraId", "device"].iter();
        let camera = place.find_map(|name| event[*name].as_str());
        let camera = camera
            .or_else(|| self.watch.camera_of(&update.id))
            .map(str::to_owned);
        let Some(camera) = camera else {
            return Ok(Next::Listen);
        };
        let Some(view) = self.camera(&camera).and_then(|camera| self.view(&camera)) else {
            // A new camera, or something else that has events.
            let is_new = matches!(event["type"].as_str(), Some("ring" | "motion"))
                || event["type"]
                    .as_str()
                    .is_some_and(|kind| kind.starts_with("smartDetect"));
            return Ok(if is_new {
                Next::LookAgain
            } else {
                Next::Listen
            });
        };
        let known = event["smartDetectTypes"].as_array().into_iter().flatten();
        let known = known.filter_map(|name| SmartDetectType::parse(name.as_str()?));
        let now = self.now();
        let changes = match (event["type"].as_str(), update.action) {
            // Something short may be told in one message when it is over
            // (`_synthesize_born_closed_event` of `uiprotect`).
            (Some("ring"), action) => {
                if action == Action::Add || !event["end"].is_null() {
                    self.hear_ring(&update.id, &view)?;
                }
                return Ok(Next::Listen);
            }
            (Some("motion"), Action::Add) => {
                self.watch
                    .begins(&update.id, &camera, &[Sight::Motion], now)
            }
            (
                Some("smartDetectZone" | "smartDetectLine" | "smartDetectLoiterZone"),
                Action::Add,
            ) => {
                let sights: Vec<Sight> = known.map(Sight::Known).collect();
                self.watch.begins(&update.id, &camera, &sights, now)
            }
            _ => {
                let sights: Vec<Sight> = known.map(Sight::Known).collect();
                self.watch.more_about(&update.id, &sights, now)
            }
        };
        let over = if event["end"].is_null() {
            Vec::new()
        } else {
            self.watch.ends(&update.id)
        };
        // One that is over already when it is heard of was seen all the same.
        self.tell(changes.into_iter().chain(over), Some(update))?;
        Ok(Next::Listen)
    }

    /// Have the home show what has begun or ended, because of `event` if there
    /// is one.
    fn tell(
        &mut self,
        changes: impl IntoIterator<Item = Change>,
        event: Option<&Update>,
    ) -> std::result::Result<(), Refused> {
        for change in changes {
            let Some((key, _)) = sensor(change.sight) else {
                continue;
            };
            let Some(address) = self.address(&change.camera) else {
                continue;
            };
            let unique_id = format!("{address}_{key}");
            // While it is not to say what it sees, it is not available.
            if !self.shown.is_available(SENSOR, &unique_id) {
                continue;
            }
            let mut more = sight_attributes(change.sight);
            if let Some(event) = event.filter(|_| change.is_seen) {
                more.insert("event_id".to_owned(), json!(event.id));
                if let Some(score) = event.data["score"].as_u64() {
                    more.insert("event_score".to_owned(), json!(score));
                }
            }
            let state = if change.is_seen { "on" } else { "off" };
            self.shown.report(SENSOR, &unique_id, state, more)?;
        }
        Ok(())
    }

    /// Somebody has pressed the button of the camera `view`.
    fn hear_ring(&mut self, event: &str, view: &View) -> std::result::Result<(), Refused> {
        if self.rings.iter().any(|ring| ring == event) {
            return Ok(());
        }
        if self.rings.len() >= RINGS {
            self.rings.pop_front();
        }
        self.rings.push_back(event.to_owned());
        let unique_id = format!("{}_doorbell", view.address);
        let bell = view.thing(EVENT, &unique_id, Part::Doorbell, self.language);
        self.shown.add(bell, || None)?;
        let details = attributes(json!({"event_id": event}));
        self.shown
            .happens(&unique_id, "ring", details, bell_attributes())
    }
}

impl Side for ProtectSide {
    type All = ProtectAll;

    fn show(&mut self, all: ProtectAll, is_new: bool) -> std::result::Result<(), Refused> {
        if is_new {
            // What has ended meanwhile was not heard.
            self.watch.forget();
        }
        self.looked = Instant::now();
        self.console = all.console;
        let cameras: BTreeMap<String, Value> = all
            .cameras
            .into_iter()
            .filter_map(|camera| Some((camera["id"].as_str()?.to_owned(), camera)))
            .take(MAX_CAMERAS)
            .collect();
        let before = std::mem::replace(&mut *self.wire.cameras.lock(), cameras);
        let gone: Vec<Value> = before
            .into_iter()
            .filter(|(id, _)| !self.wire.cameras.lock().contains_key(id))
            .map(|(_, camera)| camera)
            .collect();
        for camera in gone {
            // It may come back: only what the console says is gone is removed.
            if let Some(address) = camera["mac"].as_str().and_then(one_line) {
                self.hide_camera(&address)?;
            }
        }
        self.show_cameras()?;
        Ok(())
    }

    fn catch_up(all: &mut ProtectAll, message: &WsMessage) {
        for update in updates(message) {
            let mut cameras = all.cameras.iter_mut();
            let known = cameras.find(|camera| camera["id"] == update.id.as_str());
            match (update.model.as_str(), update.action, known) {
                ("camera", Action::Remove, _) => {
                    all.cameras
                        .retain(|camera| camera["id"] != update.id.as_str());
                }
                ("camera", _, Some(camera)) => merge(camera, update.data),
                ("nvr", Action::Update, _) => merge(&mut all.console, update.data),
                _ => {}
            }
        }
    }

    fn hear(&mut self, message: &WsMessage) -> std::result::Result<Next, Refused> {
        let mut next = Next::Listen;
        for update in updates(message) {
            if self.hear_update(update)? == Next::LookAgain {
                next = Next::LookAgain;
            }
        }
        Ok(next)
    }

    fn away(&mut self) -> std::result::Result<(), Refused> {
        self.shown.hide_all()
    }

    fn next_moment(&self) -> Option<Instant> {
        Some(self.start + self.watch.next_end()?)
    }

    fn moment(&mut self) -> std::result::Result<(), Refused> {
        let over = self.watch.ends_by(self.now());
        self.tell(over, None)
    }

    fn next_look(&self) -> Option<Instant> {
        Some(self.looked + LOOK_EVERY)
    }
}

/// The way from the home to when a camera records.
struct Recorder {
    camera: String,
    wire: Arc<ProtectWire>,
    hands: Hands,
}

impl Control for Recorder {
    fn command(&self, command: Command) -> BoxFuture<'_, std::result::Result<(), ControlError>> {
        Box::pin(async move {
            // The home has compared it with the `options`.
            let Command::Select(mode) = command else {
                return Err(ControlError::NotSupported);
            };
            let (wire, camera) = (self.wire.clone(), self.camera.clone());
            let done = self
                .hands
                .work(async move { wire.record(&camera, &mode).await });
            done.await.map_err(|error| refusal(&error))
        })
    }
}

/// The way from the home to the privacy of a camera: a zone that covers its
/// whole picture, no sound and no recording (`Camera.set_privacy` of
/// `uiprotect`, `ProtectPrivacyModeSwitch` of Home Assistant).
struct Curtain {
    camera: String,
    /// What tells the camera from all others, for ever.
    address: String,
    wire: Arc<ProtectWire>,
    hands: Hands,
    memory: Arc<Memory>,
}

impl Curtain {
    /// What the console has to change, `None` if it knows no such camera.
    fn changes(&self, is_on: bool) -> Option<Value> {
        let camera = self.wire.cameras.lock().get(&self.camera).cloned()?;
        let zones = camera["privacyZones"].as_array()?;
        let is_shared = camera["useGlobal"] == json!(true);
        let is_whole = |zone: &&Value| zone["name"] == PRIVACY_ZONE;
        let mut others: Vec<Value> = zones
            .iter()
            .filter(|zone| !is_whole(zone))
            .cloned()
            .collect();
        if !is_on {
            // As it was before, or as a camera is when nobody has changed it.
            let before = self.memory.before_privacy(&self.address);
            let before = before.unwrap_or_else(|| Before {
                microphone: 100,
                recording: "always".to_owned(),
                is_shared,
            });
            return Some(json!({
                "useGlobal": before.is_shared,
                "privacyZones": others,
                "micVolume": before.microphone,
                "recordingSettings": {"mode": before.recording},
            }));
        }
        if others.len() == zones.len() {
            let before = Before {
                microphone: camera["micVolume"].as_u64().unwrap_or(100),
                recording: camera["recordingSettings"]["mode"]
                    .as_str()
                    .unwrap_or("always")
                    .to_owned(),
                is_shared,
            };
            self.memory.remember_before_privacy(&self.address, before);
        }
        let last = others.iter().filter_map(|zone| zone["id"].as_i64()).max();
        others.push(json!({
            "id": last.map_or(0, |last| last + 1),
            "name": PRIVACY_ZONE,
            "color": "#85BCEC",
            "points": [[0, 0], [1, 0], [1, 1], [0, 1]],
        }));
        Some(json!({
            "useGlobal": false,
            "privacyZones": others,
            "micVolume": 0,
            "recordingSettings": {"mode": NEVER},
        }))
    }
}

impl Control for Curtain {
    fn command(&self, command: Command) -> BoxFuture<'_, std::result::Result<(), ControlError>> {
        Box::pin(async move {
            let is_on = match command {
                Command::TurnOn(_) => true,
                Command::TurnOff(_) => false,
                _ => return Err(ControlError::NotSupported),
            };
            let changes = self.changes(is_on).ok_or(ControlError::NotSupported)?;
            let (wire, camera) = (self.wire.clone(), self.camera.clone());
            let done = self.hands.work(async move {
                // How the camera was is in the file before it is changed.
                let _ = wire.station.gate.kept().await;
                wire.change(&camera, &changes).await
            });
            done.await.map_err(|error| refusal(&error))
        })
    }
}

/// Everything a camera of this console can be seen to see.
const SIGHTS: [Sight; 4] = [
    Sight::Motion,
    Sight::Known(SmartDetectType::Person),
    Sight::Known(SmartDetectType::Vehicle),
    Sight::Known(SmartDetectType::Animal),
];

/// What Home Assistant tells the sensor for `sight` by, and its name. `None`
/// for what the home does not show.
const fn sensor(sight: Sight) -> Option<(&'static str, Part)> {
    Some(match sight {
        Sight::Motion => ("motion", Part::Motion),
        Sight::Known(SmartDetectType::Person) => ("smart_obj_person", Part::Person),
        Sight::Known(SmartDetectType::Vehicle) => ("smart_obj_vehicle", Part::Vehicle),
        Sight::Known(SmartDetectType::Animal) => ("smart_obj_animal", Part::Animal),
        Sight::Known(_) => return None,
    })
}

/// The domains and unique ids of everything the home can have of a camera.
fn entities(address: &str) -> Vec<(&'static str, String)> {
    let sensors = SIGHTS.into_iter().filter_map(sensor);
    let sensors = sensors.map(|(key, _)| (SENSOR, key));
    let others = [
        (CAMERA, "0"),
        (EVENT, "doorbell"),
        (SELECT, "recording_mode"),
        (SWITCH, "privacy_mode"),
    ];
    sensors
        .chain(others)
        .map(|(domain, key)| (domain, format!("{address}_{key}")))
        .collect()
}

fn sight_attributes(sight: Sight) -> Attributes {
    if sight == Sight::Motion {
        attributes(json!({"device_class": "motion"}))
    } else {
        Attributes::new()
    }
}

fn bell_attributes() -> Attributes {
    attributes(json!({"device_class": "doorbell", "event_types": ["ring"]}))
}

/// The address as the home has it for every device: in small letters, with
/// colons.
fn with_colons(address: &str) -> String {
    let digits: Vec<char> = address
        .to_ascii_lowercase()
        .chars()
        .filter(char::is_ascii_hexdigit)
        .collect();
    let pairs: Vec<String> = digits.chunks(2).map(|pair| pair.iter().collect()).collect();
    pairs.join(":")
}

/// Have `new` in `known`. What is an object in both is merged in the same way.
fn merge(known: &mut Value, new: Value) {
    match (known, new) {
        (Value::Object(known), Value::Object(new)) => {
            for (name, value) in new {
                merge(known.entry(name).or_insert(Value::Null), value);
            }
        }
        // A message without anything new.
        (_, Value::Null) => {}
        (known, new) => *known = new,
    }
}

/// What a message of the console says.
fn updates(message: &WsMessage) -> Vec<Update> {
    match message {
        WsMessage::Binary(bytes) => match Update::parse(bytes) {
            Ok(update) => vec![update],
            Err(error) => {
                tracing::debug!(target: "cave_home_unifi", "{error}");
                Vec::new()
            }
        },
        WsMessage::Text(text) => documented(text),
        _ => Vec::new(),
    }
}

/// The updates in a message of the documented interface: about one thing, or
/// the same about several, whose ids stand in a list then.
fn documented(text: &str) -> Vec<Update> {
    let Ok(mut message) = serde_json::from_str::<Value>(text) else {
        tracing::debug!(target: "cave_home_unifi", "a message of Protect that is none");
        return Vec::new();
    };
    let action = match message["type"].as_str() {
        Some("add") => Action::Add,
        Some("update") => Action::Update,
        Some("remove") => Action::Remove,
        _ => return Vec::new(),
    };
    let item = message.get_mut("item").map(Value::take).unwrap_or_default();
    let model = item["modelKey"].as_str().unwrap_or_default().to_owned();
    let ids = match &item["id"] {
        Value::Array(several) => several.as_slice(),
        one => std::slice::from_ref(one),
    };
    ids.iter()
        .take(MAX_CAMERAS)
        .filter_map(Value::as_str)
        .map(|id| {
            let mut data = item.clone();
            data["id"] = json!(id);
            Update {
                action,
                model: model.clone(),
                id: id.to_owned(),
                data,
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::super::console::parts::Parts;
    use super::*;
    use crate::testing::TestResult;
    use crate::testing::house::doorbell;
    use std::time::Duration;
    use tokio::time::{Instant, advance};

    /// The cameras of a home, without the way to them.
    fn side(parts: &Parts) -> std::result::Result<ProtectSide, Refused> {
        let wire = Arc::new(ProtectWire::new(parts.station.clone()));
        let mut side = ProtectSide::new(
            parts.home.clone(),
            Language::English,
            parts.memory.clone(),
            wire.clone(),
            parts.hands.clone(),
            Pictures::new(Some(wire), parts.hands.clone()),
        );
        let all = ProtectAll {
            cameras: vec![doorbell()],
            console: Value::Null,
        };
        side.show(all, true)?;
        Ok(side)
    }

    /// Something about a camera may have been missed.
    #[tokio::test(start_paused = true)]
    async fn the_cameras_are_looked_at_every_quarter_of_an_hour() -> TestResult {
        let parts = Parts::new()?;
        let side = side(&parts)?;
        let next = side.next_look().ok_or("never")?;
        assert_eq!((next - Instant::now()).as_secs(), 900);
        parts.stop().await
    }

    /// A camera sees something, and its end is never told.
    #[tokio::test(start_paused = true)]
    async fn what_never_ends_is_over_after_half_an_hour() -> TestResult {
        let parts = Parts::new()?;
        let mut side = side(&parts)?;
        let state = || {
            let states = parts.home.states();
            Some(states.get("binary_sensor.front_door_motion")?.state)
        };
        assert_eq!(state().as_deref(), Some("off"));
        let item = json!({"id": "m1", "modelKey": "event", "type": "motion", "start": 1,
            "device": "cam-door"});
        let message = json!({"type": "add", "item": item}).to_string();
        side.hear(&WsMessage::Text(message))?;
        assert_eq!(state().as_deref(), Some("on"));
        let ends = side.next_moment().ok_or("it goes on for ever")?;
        assert_eq!((ends - Instant::now()).as_secs(), 1800);
        advance(Duration::from_secs(1799)).await;
        side.moment()?;
        assert_eq!(state().as_deref(), Some("on"));
        advance(Duration::from_secs(1)).await;
        side.moment()?;
        assert_eq!(state().as_deref(), Some("off"));
        assert_eq!(side.next_moment(), None);
        parts.stop().await
    }
}
