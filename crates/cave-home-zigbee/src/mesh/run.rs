// SPDX-License-Identifier: Apache-2.0
//! The network from the start of the stick to its end, again and again.

use std::future::Future;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

use tokio::sync::OwnedMutexGuard;
use tokio::sync::mpsc::Receiver;
use tokio::sync::oneshot;
use tokio::time::{Instant, MissedTickBehavior, interval, sleep, timeout};

use super::abilities::LOCK;
use super::device::NOWHERE;
use super::file::{Devices, Key, StoredNetwork};
use super::interview::{BASIC, KEEP_ALIVE, POLL_CONTROL, ZCL_VERSION, is_asked_by_buttons};
use super::talk::{Letter, Urgency};
use super::{
    Device, Endpoint, Eui64, HOME_AUTOMATION, HUB_ENDPOINT, Inner, Known, MeshError, MeshEvent,
    MeshStatus, Question, Refresh, Stage, State, addresses, zdo,
};
use crate::attribute_reporting::ReportAttributes;
use crate::ezsp::ncp::{
    ApsFrame, Callback, DeviceUpdate, Incoming, Ncp, NcpError, NetworkParameters, Status,
};
use crate::ias_zone::{
    EnrollResponseCode, IAS_ZONE_CLUSTER_ID as IAS_ZONE, IasZoneCommand,
    ZoneStatusChangeNotification, attribute_id as zone_attribute, notification_id,
};
use crate::pairing::{GLOBAL_LINK_KEY_ZB3, InstallCode};
use crate::zcl::data_type::{AttributeValue, ZclDataType};
use crate::zcl::frame::{Direction, FrameType, ZclFrame};

/// How long a stick may take until its network is up, and for a scan.
const NETWORK: Duration = Duration::from_secs(15);

/// How long a device that sleeps is to look for its messages often, in quarters of
/// a second: ten seconds, the default of the document (ZCL revision 8, 3.16.4.2).
/// More than its maker allows it refuses altogether.
const FAST_POLL: u16 = 40;
const QUARTER: Duration = Duration::from_millis(250);

/// `sl_zigbee_ezsp_config_id_t`: what the stick is to have room for. A stick
/// that has no room for as much keeps what it has.
const CONFIGURATION: [(u8, u16); 10] = [
    // APS_UNICAST_MESSAGE_COUNT: more than this hub ever has on their way.
    (0x03, 32),
    // STACK_PROFILE 2, Zigbee PRO, and SECURITY_LEVEL 5 (Zigbee R23, 4.5.1.1.1).
    (0x0c, 2),
    (0x0d, 5),
    // MAX_END_DEVICE_CHILDREN
    (0x11, 32),
    // INDIRECT_TRANSMISSION_TIMEOUT, in milliseconds: how long a message waits
    // for a device that sleeps. One that expects something asks for it at least
    // every 7.5 seconds (Base Device Behavior 3.0.1, 6.8).
    (0x12, 7680),
    // TRUST_CENTER_ADDRESS_CACHE_SIZE: devices that join at the same time.
    (0x19, 4),
    // KEY_TABLE_SIZE: each device gets a key of its own.
    (0x1e, 128),
    // APPLICATION_ZDO_FLAGS: hear of announcements. The stick goes on
    // answering questions by itself.
    (0x2a, 0x01),
    // TRANSIENT_KEY_TIMEOUT_S: as long as devices can join at most.
    (0x36, 300),
    // TC_REJOINS_USING_WELL_KNOWN_KEY_TIMEOUT_S: never. A device that comes
    // back without the network key needs the key it was given.
    (0x38, 0),
];

/// `sl_zigbee_ezsp_policy_id_t` and `sl_zigbee_ezsp_decision_id_t`.
mod policy {
    pub const TRUST_CENTER: u8 = 0x00;
    pub const TC_KEY_REQUEST: u8 = 0x05;
    pub const APP_KEY_REQUEST: u8 = 0x06;

    /// Devices that have been here may come back with their own key.
    pub const REJOINS: u8 = 0x02;
    /// And others may join.
    pub const JOINS: u8 = REJOINS | 0x01;
    /// But only with a code.
    pub const JOINS_WITH_CODE: u8 = JOINS | 0x10;
    /// Every Zigbee 3.0 device asks for a key of its own after it has joined
    /// (Base Device Behavior 3.0.1, 10.3).
    pub const GENERATE_NEW_KEY: u8 = 0x52;
    pub const DENY_APP_KEYS: u8 = 0x60;
}

/// `sl_zigbee_initial_security_bitmask_t`.
mod security {
    /// One link key for joining, the network key is there, and it is only
    /// given away encrypted.
    pub const FORM: u16 = 0x0004 | 0x0100 | 0x0200 | 0x0800;
    pub const NO_FRAME_COUNTER_RESET: u16 = 0x1000;
}

/// `SL_ZIGBEE_EZSP_VALUE_NWK_FRAME_COUNTER`
const FRAME_COUNTER: u8 = 0x23;
/// By how much more a stick that has forgotten its network goes on than it was
/// when it was asked last. It is asked every [`COUNTER_LOOK`].
const COUNTER_AHEAD: u32 = 1_000_000;
const COUNTER_LOOK: Duration = Duration::from_secs(600);

/// All routers and the coordinator (Zigbee R23, Table 3-76).
const ALL_ROUTERS: u16 = 0xfffc;

/// How often devices are written down at most.
const SAVE: Duration = Duration::from_millis(500);
/// How many messages of an unknown device are kept until it is known.
const STRANGER_MESSAGES: usize = 8;
/// How long a removed device is not listened to: it may say a last word after it
/// has left, and that does not bring it back.
const FAREWELL: Duration = Duration::from_secs(60);
/// How long a repeat of a command with the same number is no new one.
const REPEAT: Duration = Duration::from_secs(2);

impl Inner {
    /// Start `task`, which ends with the network.
    pub fn spawn(&self, task: impl Future<Output = ()> + Send + 'static) {
        let mut tasks = self.tasks.lock();
        while tasks.try_join_next().is_some() {}
        if !*self.stopped.borrow() {
            tasks.spawn(task);
        }
        drop(tasks);
    }

    pub async fn run(self: Arc<Self>) {
        let mut pause = self.config.timing.retry;
        loop {
            let (worked, error) = match self.start_stick().await {
                Ok((ncp, callbacks)) => (true, self.serve(ncp, callbacks).await),
                Err(error) => (false, error),
            };
            self.ncp.send_replace(None);
            self.questions.lock().clear();
            self.sent.lock().clear();
            self.with(|state| {
                state.open = None;
                for address in addresses(state, |known| known.available) {
                    state.set_available(address, false);
                }
            });
            let reason = error.to_string();
            let news = self.status.send_if_modified(|status| {
                let waiting = MeshStatus::Waiting(reason.clone());
                std::mem::replace(status, waiting.clone()) != waiting
            });
            if news {
                tracing::warn!(target: "cave_home_zigbee", "{reason}");
            }
            if let MeshError::Stick(error) = &error {
                tracing::debug!(target: "cave_home_zigbee", "{error}");
            }
            if worked {
                pause = self.config.timing.retry;
            }
            let is_in_the_way = matches!(
                error,
                MeshError::OtherNetwork
                    | MeshError::OtherStick
                    | MeshError::NetworkFileMissing { .. }
            );
            self.is_in_the_way.store(is_in_the_way, Ordering::Release);
            tokio::select! {
                () = sleep(pause) => {}
                () = self.hurry.notified() => {}
            }
            pause = (pause * 2).min(self.config.timing.retry_most);
        }
    }

    /// Write devices down soon after they have changed.
    pub async fn save(self: Arc<Self>) {
        loop {
            self.changed.notified().await;
            sleep(SAVE).await;
            if let Err(error) = self.save_devices().await {
                tracing::error!(target: "cave_home_zigbee", "{error}");
            }
        }
    }

    pub async fn save_devices(&self) -> Result<(), MeshError> {
        // Before the list is taken: one who writes later writes a newer one.
        let turn = self.disk.clone().lock_owned().await;
        let mut kept = self.with(|state| Devices {
            devices: state
                .devices
                .values()
                .map(|known| known.device.clone())
                .collect(),
            gone: state.gone.clone(),
        });
        kept.devices.sort_by_key(|device| device.address);
        self.on_disk_in(turn, move |folder| folder.save_devices(&kept))
            .await
    }

    async fn on_disk<T: Send + 'static>(
        &self,
        what: impl FnOnce(super::file::Folder) -> Result<T, MeshError> + Send + 'static,
    ) -> Result<T, MeshError> {
        let turn = self.disk.clone().lock_owned().await;
        self.on_disk_in(turn, what).await
    }

    /// The turn is over when the disk is done, also if nobody waits for it any
    /// more.
    async fn on_disk_in<T: Send + 'static>(
        &self,
        turn: OwnedMutexGuard<()>,
        what: impl FnOnce(super::file::Folder) -> Result<T, MeshError> + Send + 'static,
    ) -> Result<T, MeshError> {
        let folder = self.folder.clone();
        let task = move || {
            let done = what(folder);
            drop(turn);
            done
        };
        tokio::task::spawn_blocking(task)
            .await
            .unwrap_or(Err(MeshError::NotReady))
    }

    /// Bring the stick to where it was when this hub used it last, or start a
    /// new network with it.
    async fn start_stick(&self) -> Result<(Ncp, Receiver<Callback>), MeshError> {
        let port = &self.config.port;
        let line = port.open().await.map_err(|reason| MeshError::NoStick {
            port: port.clone(),
            reason,
        })?;
        let (ncp, mut callbacks) = Ncp::connect(line).await?;
        for (which, value) in CONFIGURATION {
            match ncp.configure(which, value).await {
                Err(error @ NcpError::Gone(_)) => return Err(error.into()),
                Err(error) => {
                    tracing::debug!(target: "cave_home_zigbee", "{which:#04x}: {error}");
                }
                Ok(()) => {}
            }
        }
        // 0x0005 is a configuration tool (Zigbee Lighting & Occupancy and Home
        // Automation, "Device IDs"). The clusters are those devices look for:
        // a button for On/Off and Level, a sensor for IAS Zone.
        ncp.add_endpoint(
            HUB_ENDPOINT,
            HOME_AUTOMATION,
            0x0005,
            &[0x0000, 0x0003, 0x0005, 0x0006, 0x0008, KEEP_ALIVE, 0x0300],
            &[
                0x0001,
                0x0003,
                0x0006,
                0x0008,
                POLL_CONTROL,
                0x0101,
                0x0102,
                0x0201,
                0x0300,
                0x0400,
                0x0402,
                0x0405,
                0x0406,
                0x0500,
            ],
        )
        .await?;
        for (which, decision) in [
            (policy::TRUST_CENTER, policy::REJOINS),
            (policy::TC_KEY_REQUEST, policy::GENERATE_NEW_KEY),
            (policy::APP_KEY_REQUEST, policy::DENY_APP_KEYS),
        ] {
            ncp.set_policy(which, decision).await?;
        }
        let address = Eui64(ncp.eui64().await?);
        let stored = self.on_disk(|folder| folder.network()).await?;
        let other_stick = |stored: &StoredNetwork| stored.stick != address;
        // Only once, and only for this.
        let is_agreed = self.is_agreed.load(Ordering::Acquire);
        let is_other = stored.as_ref().is_some_and(other_stick);
        if is_other && !is_agreed {
            return Err(MeshError::OtherStick);
        }
        // The network of another stick stays with that one.
        let stored = stored.filter(|_| !is_other);
        if stored.is_none() && !is_agreed && self.with(|state| !state.devices.is_empty()) {
            let path = self.folder.network_file();
            return Err(MeshError::NetworkFileMissing { path });
        }
        let mut stored = stored;
        if ncp.resume_network().await? {
            wait_for(&mut callbacks, Status::NetworkUp).await?;
            let there = ncp.network_parameters().await?;
            let is_ours =
                |stored: &StoredNetwork| stored.extended_pan_id.0 == there.extended_pan_id;
            if !stored.as_ref().is_some_and(is_ours) {
                if !is_agreed {
                    return Err(MeshError::OtherNetwork);
                }
                ncp.leave_network().await?;
                wait_for(&mut callbacks, Status::NetworkDown).await?;
                stored = Some(self.form(&ncp, &mut callbacks, address, stored).await?);
            }
        } else {
            stored = Some(self.form(&ncp, &mut callbacks, address, stored).await?);
        }
        let channel = stored.map_or(0, |stored| stored.channel);
        self.is_in_the_way.store(false, Ordering::Release);
        self.with(|state| state.hub = Some(address));
        self.status.send_replace(MeshStatus::Running {
            protocol: ncp.protocol(),
            channel,
        });
        tracing::info!(target: "cave_home_zigbee", "the Zigbee network is running");
        Ok((ncp, callbacks))
    }

    /// Form the network `stored`, which the stick has forgotten, or a new one.
    async fn form(
        &self,
        ncp: &Ncp,
        callbacks: &mut Receiver<Callback>,
        address: Eui64,
        stored: Option<StoredNetwork>,
    ) -> Result<StoredNetwork, MeshError> {
        let is_new = stored.is_none();
        let (network, options) = if let Some(mut network) = stored {
            network.frame_counter = network.frame_counter.saturating_add(COUNTER_AHEAD);
            ncp.set_value(FRAME_COUNTER, &network.frame_counter.to_le_bytes())
                .await?;
            (network, security::FORM | security::NO_FRAME_COUNTER_RESET)
        } else {
            let network = StoredNetwork {
                stick: address,
                pan_id: random_id()?,
                extended_pan_id: Eui64(u64::from_le_bytes(random()?)),
                channel: quietest(ncp, callbacks).await?,
                network_key: Key(random()?),
                frame_counter: 0,
            };
            (network, security::FORM)
        };
        if is_new {
            // First of all: whoever finds the new network in the folder cannot
            // tell whose the devices there are.
            self.with(State::begin_anew);
            self.save_devices().await?;
        }
        // Before the stick has it: a network nobody knows the key of can only
        // be thrown away.
        let keep = network.clone();
        self.on_disk(move |folder| folder.save_network(&keep))
            .await?;
        ncp.set_initial_security(options, &GLOBAL_LINK_KEY_ZB3, &network.network_key.0, 0)
            .await?;
        ncp.form_network(NetworkParameters {
            extended_pan_id: network.extended_pan_id.0,
            pan_id: network.pan_id,
            power: 8,
            channel: network.channel,
        })
        .await?;
        wait_for(callbacks, Status::NetworkUp).await?;
        Ok(network)
    }

    /// Take what the stick tells, until it is gone.
    async fn serve(self: &Arc<Self>, ncp: Ncp, mut callbacks: Receiver<Callback>) -> MeshError {
        self.ncp.send_replace(Some(ncp.clone()));
        self.greet();
        let mut look = interval(self.config.timing.look);
        look.set_missed_tick_behavior(MissedTickBehavior::Delay);
        look.reset();
        let mut counter = interval(COUNTER_LOOK);
        counter.set_missed_tick_behavior(MissedTickBehavior::Delay);
        loop {
            tokio::select! {
                callback = callbacks.recv() => match callback {
                    None => return NcpError::Gone("it is not there any more".to_owned()).into(),
                    Some(Callback::Gone(error)) => return error.into(),
                    Some(Callback::StackStatus(Status::NetworkDown | Status::NotJoined)) => {
                        return NcpError::Gone("it has lost its network".to_owned()).into();
                    }
                    Some(callback) => self.take(callback),
                },
                _ = look.tick() => {
                    self.look_around();
                    // A line can be cut without a word. A question to the stick
                    // finds out, and ends this if there is no answer.
                    let ncp = ncp.clone();
                    self.spawn(async move { let _ = ncp.eui64().await; });
                }
                _ = counter.tick() => {
                    let (inner, ncp) = (self.clone(), ncp.clone());
                    self.spawn(async move { inner.keep_counter(&ncp).await });
                }
            }
        }
    }

    /// After a start, find out how the devices are.
    fn greet(self: &Arc<Self>) {
        let ready = |known: &Known| known.is_ready() && !known.device.left;
        let (unfinished, known) = self.with(|state| {
            for address in addresses(state, ready) {
                // One that sleeps cannot be asked now. It is believed to be
                // there until it has said nothing for long.
                let sleepy = state.devices.get_mut(&address).is_some_and(|known| {
                    known.heard = Some(Instant::now());
                    known.device.is_sleepy()
                });
                if sleepy {
                    state.set_available(address, true);
                }
            }
            (
                addresses(state, |known| known.device.stage == Stage::New),
                addresses(state, ready),
            )
        });
        for address in unfinished {
            let inner = self.clone();
            self.spawn(async move { inner.knock(address).await });
        }
        for address in known {
            let inner = self.clone();
            self.spawn(async move { inner.renew(address, Urgency::Look).await });
        }
    }

    async fn keep_counter(&self, ncp: &Ncp) {
        let Ok(value) = ncp.value(FRAME_COUNTER).await else {
            return;
        };
        let Some(counter) = value.first_chunk().copied().map(u32::from_le_bytes) else {
            return;
        };
        let kept = self
            .on_disk(move |folder| {
                if let Some(mut network) = folder.network()? {
                    network.frame_counter = network.frame_counter.max(counter);
                    folder.save_network(&network)?;
                }
                Ok(())
            })
            .await;
        if let Err(error) = kept {
            tracing::error!(target: "cave_home_zigbee", "{error}");
        }
    }

    /// Find those of which nothing has been heard for long.
    pub fn look_around(self: &Arc<Self>) {
        let timing = self.config.timing;
        let now = Instant::now();
        let since = |known: &Known| {
            known
                .heard
                .map_or(Duration::MAX, |heard| now.saturating_duration_since(heard))
        };
        // Those that sleep are asked when they are awake.
        let to_learn = self.with(|state| {
            addresses(state, |known| {
                known.available
                    && known.device.stage == Stage::Configured
                    && known
                        .learned
                        .is_none_or(|last| last.elapsed() >= timing.learn)
                    && known.device.endpoints.iter().any(Endpoint::is_changeable)
            })
        });
        for address in to_learn {
            let inner = self.clone();
            self.spawn(async move { inner.learn_again(address).await });
        }
        let silent = self.with(|state| {
            state.forget_silent(now);
            state.count_from_now();
            let is_gone = |known: &Known| {
                known.device.is_sleepy()
                    && known.available
                    && since(known) >= timing.sleeper_silence
            };
            for address in addresses(state, is_gone) {
                state.set_available(address, false);
            }
            let silent = addresses(state, |known| {
                let device = &known.device;
                let is_asked =
                    known.looks.open || known.refresh != Refresh::Over || known.interviewed;
                !device.is_sleepy()
                    && !device.left
                    && since(known) >= timing.silence
                    && !is_asked
                    && known.looks.next.is_none_or(|next| next <= now)
            });
            for address in &silent {
                if let Some(known) = state.devices.get_mut(address) {
                    let looks = &mut known.looks;
                    looks.open = true;
                    looks.next = Some(now + looks.pause(timing.look));
                    looks.count += 1;
                }
            }
            silent
        });
        for address in silent {
            let inner = self.clone();
            self.spawn(async move {
                let endpoint = inner.with_known(address, |known| {
                    let device = &known.device;
                    let endpoint = device.serving(BASIC).or_else(|| device.endpoints.first());
                    endpoint.map(|endpoint| endpoint.id)
                });
                if inner.with_known(address, |known| known.is_ready()) == Some(false) {
                    inner.knock(address).await;
                } else if let Some(endpoint) = endpoint.flatten() {
                    // An answer of whatever kind is heard, and none is noted
                    // where the question is asked.
                    let _ = inner
                        .read(address, endpoint, BASIC, &[ZCL_VERSION], Urgency::Look)
                        .await;
                }
                inner.with_known(address, |known| known.looks.open = false);
            });
        }
    }

    fn take(self: &Arc<Self>, callback: Callback) {
        match callback {
            Callback::Sent { tag, delivered } => {
                let waiting = self.sent.lock().remove(&tag);
                if let Some(waiting) = waiting {
                    // Whoever has sent it may not wait any longer.
                    let _ = waiting.send(delivered);
                }
            }
            Callback::Device {
                short,
                eui64,
                update,
            } => self.device_update(Eui64(eui64), short, update),
            Callback::Message(message) => self.message(message),
            _ => {}
        }
    }

    fn device_update(self: &Arc<Self>, address: Eui64, short: u16, update: DeviceUpdate) {
        if update == DeviceUpdate::Left {
            self.with(|state| {
                if let Some(known) = state.devices.get_mut(&address) {
                    known.device.left = true;
                    state.set_available(address, false);
                }
            });
            self.changed.notify_one();
            return;
        }
        if update == DeviceUpdate::Join {
            // Somebody has let it in, also one that was removed before.
            self.with(|state| {
                state.removed.remove(&address);
                state.gone.remove(&address);
            });
        }
        self.at(address, short);
        if update == DeviceUpdate::SecuredRejoin {
            // It has the key of the network, so this is a word of its own.
            self.heard(address);
        }
        if update == DeviceUpdate::Join {
            // It has been set back, and knows nothing of what it was told.
            self.with(|state| state.tell(&MeshEvent::Joined(address)));
            self.with_known(address, |known| {
                known.joins += 1;
                if known.device.stage == Stage::Configured {
                    known.device.stage = Stage::Described;
                }
            });
            self.changed.notify_one();
            // It says so to everybody in a moment. That can be lost.
            let inner = self.clone();
            self.spawn(async move {
                sleep(inner.config.timing.settle).await;
                inner.interview(address);
            });
        }
    }

    /// The device `address` has the address `short` now. Returns whether it is
    /// one to listen to.
    ///
    /// One that somebody has removed is not, until it is added again. It may
    /// have had no power when it was told to leave, so it is told once more.
    pub fn at(self: &Arc<Self>, address: Eui64, short: u16) -> bool {
        let mut is_to_leave = false;
        let is_news = self.with(|state| {
            let now = Instant::now();
            let is_over = |at: &Instant| now.saturating_duration_since(*at) >= FAREWELL;
            state.removed.retain(|_, at| !is_over(at));
            if state.hub == Some(address) || state.removed.contains_key(&address) {
                return None;
            }
            if state.gone.get(&address) == Some(&None) {
                state.removed.insert(address, now);
                is_to_leave = true;
                return None;
            }
            let State {
                devices, shorts, ..
            } = state;
            let is_new = !devices.contains_key(&address);
            let known = devices
                .entry(address)
                .or_insert_with(|| Known::new(Device::new(address, short)));
            let device = &mut known.device;
            if shorts.get(&device.short) == Some(&address) {
                shorts.remove(&device.short);
            }
            state.gone.remove(&address);
            let earlier = shorts.insert(short, address);
            let before = std::mem::replace(&mut device.short, short);
            // An address belongs to one device. Who had it before is
            // somewhere else, and what is meant for it must not arrive here.
            if let Some(earlier) = earlier.filter(|earlier| *earlier != address) {
                if let Some(known) = state.devices.get_mut(&earlier) {
                    known.device.short = NOWHERE;
                }
                state.set_available(earlier, false);
            }
            if is_new {
                state.forget_silent(now);
            }
            Some(is_new || before != short)
        });
        if is_to_leave {
            let inner = self.clone();
            self.spawn(async move {
                inner.see_off(address, short).await;
            });
        }
        if is_news == Some(true) {
            self.changed.notify_one();
        }
        is_news.is_some()
    }

    /// The device `address` has said something.
    fn heard(self: &Arc<Self>, address: Eui64) {
        let (back, had_left) = self.with(|state| {
            let Some(known) = state.devices.get_mut(&address) else {
                return (false, false);
            };
            known.heard = Some(Instant::now());
            known.looks.count = 0;
            known.looks.next = None;
            let had_left = std::mem::replace(&mut known.device.left, false);
            known.awake.notify_waiters();
            let back = known.is_ready() && !known.available;
            if back {
                state.set_available(address, true);
            }
            (back, had_left)
        });
        if had_left {
            self.changed.notify_one();
        }
        self.interview(address);
        if back {
            let inner = self.clone();
            self.spawn(async move { inner.renew(address, Urgency::Question).await });
        }
    }

    fn message(self: &Arc<Self>, incoming: Incoming) {
        let aps = incoming.aps;
        if aps.profile == 0 {
            if aps.cluster == zdo::cluster::DEVICE_ANNCE {
                if let Some(news) = zdo::Announcement::read(&incoming.message) {
                    self.at(news.address, news.short);
                    self.heard(news.address);
                }
                return;
            }
            if aps.cluster & zdo::ANSWER != 0 {
                if let Some(sequence) = incoming.message.first() {
                    let question = Question::Zdo {
                        short: incoming.sender,
                        sequence: *sequence,
                    };
                    let waiting = self.asker(question);
                    if let Some(waiting) = waiting {
                        let _ = waiting.send(incoming.message);
                    }
                }
            }
            // A question is a sign of life as well. The stick answers it.
            let known = self.with(|state| state.shorts.get(&incoming.sender).copied());
            if let Some(address) = known {
                self.heard(address);
            }
            return;
        }
        let known = self.with(|state| state.shorts.get(&incoming.sender).copied());
        if let Some(address) = known {
            self.heard(address);
            self.cluster_message(address, incoming);
        } else {
            self.stranger(incoming);
        }
    }

    /// Somebody of whom only the short address is known has said something.
    fn stranger(self: &Arc<Self>, incoming: Incoming) {
        let short = incoming.sender;
        let is_asked = self.with(|state| {
            let is_asked = state.strangers.contains_key(&short);
            let waiting = state.strangers.entry(short).or_default();
            if waiting.len() < STRANGER_MESSAGES {
                waiting.push_back(incoming);
            }
            is_asked
        });
        if is_asked {
            return;
        }
        let inner = self.clone();
        self.spawn(async move {
            let address = inner.who_is(short).await;
            let messages = inner.with(|state| state.strangers.remove(&short));
            if let Some(address) = address.filter(|address| inner.at(*address, short)) {
                inner.heard(address);
                for message in messages.into_iter().flatten() {
                    inner.cluster_message(address, message);
                }
            }
        });
    }

    fn cluster_message(self: &Arc<Self>, address: Eui64, incoming: Incoming) {
        let aps = incoming.aps;
        let Ok(frame) = ZclFrame::decode(&incoming.message) else {
            return;
        };
        let to_client = frame.control.direction == Direction::ServerToClient;
        let is_report =
            frame.control.frame_type == FrameType::ProfileWide && frame.command_id == 0x0a;
        let is_general = frame.control.frame_type == FrameType::ProfileWide;
        if is_general && matches!(frame.command_id, 0x01 | 0x04 | 0x07 | 0x0b) {
            // The answer to a question. There is no answer to an answer.
            let question = Question::Zcl {
                address,
                cluster: aps.cluster,
                sequence: frame.tsn,
            };
            let waiting = self.asker(question);
            if let Some(waiting) = waiting {
                let _ = waiting.send(incoming.message);
            }
            return;
        }
        let is_of_a_lock = aps.cluster == LOCK && to_client && frame.mfr_code.is_none();
        if is_of_a_lock && matches!(frame.command_id, 0x00 | 0x01) {
            // Whether it obeys (ZCL revision 8, 7.3.2.16.1, 7.3.2.16.2).
            let question = Question::Zcl {
                address,
                cluster: aps.cluster,
                sequence: frame.tsn,
            };
            if let Some(waiting) = self.asker(question) {
                let _ = waiting.send(incoming.message.clone());
            }
            self.answer(&incoming, &frame, default_response(&frame, 0x00));
            return;
        }
        if frame.mfr_code.is_some() {
            // Of its maker, whose documents say what it means.
            self.answer(&incoming, &frame, default_response(&frame, 0x81));
            return;
        }
        let mut answer = default_response(&frame, 0x00);
        if is_report {
            if let Ok(report) = ReportAttributes::decode(&frame.payload) {
                self.tell_values(address, aps.source_endpoint, aps.cluster, &report.records);
            }
        } else if is_general {
            answer = if frame.command_id == 0x00 && aps.cluster == KEEP_ALIVE {
                still_there(&frame)
            } else if frame.command_id == 0x00 {
                nothing_to_read(&frame)
            } else {
                default_response(&frame, 0x81)
            };
        } else if aps.cluster == IAS_ZONE && to_client {
            match frame.command_id {
                notification_id::ZONE_STATUS_CHANGE_NOTIFICATION => {
                    if let Ok(news) = ZoneStatusChangeNotification::parse(&frame.payload) {
                        let bits = news.zone_status.bits().to_le_bytes().to_vec();
                        let value = AttributeValue::Raw(ZclDataType::Bitmap16, bits);
                        let values = [(zone_attribute::ZONE_STATUS, value)];
                        self.tell_values(address, aps.source_endpoint, IAS_ZONE, &values);
                    }
                }
                notification_id::ZONE_ENROLL_REQUEST => {
                    answer = self.enrol_answer(address, aps.source_endpoint, &frame);
                }
                _ => {}
            }
        } else if aps.cluster == POLL_CONTROL && to_client && frame.command_id == 0x00 {
            // A sleeping device asks whether the hub is there (Check-in). While
            // something waits for it, it is to look for its messages often (ZCL
            // revision 8, 3.16.5.3): whoever keeps them for it does so for a few
            // seconds alone.
            let [low, high] = FAST_POLL.to_le_bytes();
            let payload = if self.is_wanted(address) {
                let (inner, endpoint) = (self.clone(), aps.source_endpoint);
                self.spawn(async move { inner.let_sleep(address, endpoint).await });
                vec![1, low, high]
            } else {
                vec![0, 0, 0]
            };
            answer = ZclFrame::cluster_specific(frame.tsn, 0x00, payload);
            answer.control.disable_default_response = true;
        } else if is_of_a_lock && frame.command_id == 0x20 {
            // Something has happened at the door (7.3.2.16.27). How it is now, the
            // lock says when it is asked.
            let inner = self.clone();
            self.spawn(async move { inner.something_happened(address).await });
        } else if !to_client && is_asked_by_buttons(aps.cluster) {
            self.button(address, aps, &frame);
        } else {
            answer = default_response(&frame, 0x81);
        }
        self.answer(&incoming, &frame, answer);
    }

    /// Whether something waits for a device.
    fn is_wanted(&self, address: Eui64) -> bool {
        let is_held = self.with_known(address, |known| Arc::strong_count(&known.wanted) > 1);
        is_held.unwrap_or(false)
    }

    /// Tell a device that it can sleep again, as soon as nothing has waited for it
    /// for a moment (Fast Poll Stop, ZCL revision 8, 3.16.5.4). After its time it
    /// does so by itself.
    async fn let_sleep(&self, address: Eui64, endpoint: u8) {
        let end = Instant::now() + QUARTER * u32::from(FAST_POLL);
        let mut quiet = 0;
        while quiet < 2 {
            sleep(QUARTER).await;
            if Instant::now() >= end {
                return;
            }
            quiet = if self.is_wanted(address) {
                0
            } else {
                quiet + 1
            };
        }
        let short = self.with_known(address, |known| known.device.short);
        let message = |sequence, _: u16| {
            let mut frame = ZclFrame::cluster_specific(sequence, 0x01, Vec::new());
            frame.control.disable_default_response = true;
            frame.encode()
        };
        let letter = Letter {
            endpoint,
            profile: HOME_AUTOMATION,
            cluster: POLL_CONTROL,
            message: &message,
        };
        if let Some(short) = short {
            self.tell_once(short, &letter).await;
        }
    }

    fn button(&self, address: Eui64, aps: ApsFrame, frame: &ZclFrame) {
        let now = Instant::now();
        let this = (aps.cluster, frame.tsn);
        self.with(|state| {
            let known = state.devices.get_mut(&address);
            let last = known.and_then(|known| known.last_command.replace((this.0, this.1, now)));
            let is_repeat = |(cluster, tsn, at)| {
                (cluster, tsn) == this && now.saturating_duration_since(at) < REPEAT
            };
            if !last.is_some_and(is_repeat) {
                state.tell(&MeshEvent::Command {
                    address,
                    endpoint: aps.source_endpoint,
                    cluster: aps.cluster,
                    command: frame.command_id,
                    payload: frame.payload.clone(),
                });
            }
        });
    }

    fn enrol_answer(&self, address: Eui64, endpoint: u8, frame: &ZclFrame) -> ZclFrame {
        let number = self
            .with_known(address, |known| known.device.endpoint(endpoint)?.zone)
            .flatten()
            .map(|zone| zone.number);
        let answer = IasZoneCommand::ZoneEnrollResponse {
            code: if number.is_some() {
                EnrollResponseCode::Success
            } else {
                // Not before it has told what it is.
                EnrollResponseCode::NoEnrollPermit
            },
            zone_id: number.unwrap_or(0xff),
        };
        let mut answer =
            ZclFrame::cluster_specific(frame.tsn, answer.command_id(), answer.encode_payload());
        answer.control.disable_default_response = true;
        answer
    }

    /// Send `answer` to the question `frame`, if it is to have one (ZCL
    /// revision 8, 2.5.12.2): not to a message to everybody, and not to one
    /// that needs no confirmation.
    fn answer(self: &Arc<Self>, incoming: &Incoming, frame: &ZclFrame, answer: ZclFrame) {
        let is_confirmation =
            answer.control.frame_type == FrameType::ProfileWide && answer.command_id == 0x0b;
        let is_fine = answer.payload.last() == Some(&0);
        if !incoming.unicast
            || (is_confirmation && is_fine && frame.control.disable_default_response)
        {
            return;
        }
        let (inner, short, aps) = (self.clone(), incoming.sender, incoming.aps);
        self.spawn(async move { inner.reply(short, aps, &answer).await });
    }

    /// Let devices join, with the code of one of them or without. If nobody
    /// waits for the end of this any more, nobody joins.
    pub async fn open(
        self: &Arc<Self>,
        time: Duration,
        code: Option<(Eui64, &InstallCode)>,
    ) -> Result<(), MeshError> {
        let seconds = u8::try_from(time.as_secs()).unwrap_or(u8::MAX);
        if !(1..=254).contains(&seconds) {
            return Err(MeshError::Duration);
        }
        let ncp = self.ncp.borrow().clone().ok_or(MeshError::NotReady)?;
        let number = self.with(|state| {
            state.opened += 1;
            state.open = Some(state.opened);
            state.opened
        });
        let key = code.map(|(address, code)| (address, code.link_key()));
        let (tell, told) = oneshot::channel();
        let (thank, thanked) = oneshot::channel();
        let inner = self.clone();
        // What has been begun at the stick is not left half done.
        self.spawn(async move {
            let opened = inner.open_now(&ncp, number, seconds, key).await;
            let is_open = opened.is_ok();
            // It can be told, and whoever waits be gone before they hear it.
            if tell.send(opened).is_ok() && is_open && thanked.await.is_ok() {
                sleep(time).await;
            }
            if let Err(error) = inner.close(Some(number)).await {
                // The stick and the routers count the time themselves, and a
                // stick that is started again lets nobody join.
                tracing::debug!(target: "cave_home_zigbee", "{error}");
            }
        });
        let opened = told.await.unwrap_or(Err(MeshError::NotReady));
        let _ = thank.send(());
        opened
    }

    async fn open_now(
        &self,
        ncp: &Ncp,
        number: u64,
        seconds: u8,
        key: Option<(Eui64, [u8; 16])>,
    ) -> Result<(), MeshError> {
        let _turn = self.door.lock().await;
        if self.with(|state| state.open != Some(number)) {
            // Somebody has closed it, or opened it anew.
            return Err(MeshError::NotReady);
        }
        let decision = if let Some((address, key)) = key {
            match ncp.allow_with_key(address.0, &key).await {
                Err(NcpError::Unknown(_)) => return Err(MeshError::CodeNotPossible),
                done => done?,
            }
            policy::JOINS_WITH_CODE
        } else {
            policy::JOINS
        };
        ncp.set_policy(policy::TRUST_CENTER, decision).await?;
        self.let_join(ncp, seconds).await
    }

    /// Let nobody join any more, unless somebody has opened the network again
    /// after the time with `number`.
    pub async fn close(&self, number: Option<u64>) -> Result<(), MeshError> {
        if number.is_none() {
            // Whoever is about to open it need not.
            self.with(|state| state.open = None);
        }
        let _turn = self.door.lock().await;
        let is_over = self.with(|state| {
            let is_over = if number.is_none() {
                state.open.is_none()
            } else {
                state.open == number
            };
            if is_over {
                state.open = None;
            }
            is_over
        });
        if !is_over {
            return Ok(());
        }
        let ncp = self.ncp.borrow().clone().ok_or(MeshError::NotReady)?;
        ncp.set_policy(policy::TRUST_CENTER, policy::REJOINS)
            .await?;
        self.let_join(&ncp, 0).await
    }

    /// Have the stick and all routers let devices join for `seconds` (Base
    /// Device Behavior 3.0.1, 8.1).
    async fn let_join(&self, ncp: &Ncp, seconds: u8) -> Result<(), MeshError> {
        ncp.permit_joining(seconds).await?;
        let aps = ApsFrame {
            profile: 0,
            cluster: zdo::cluster::MGMT_PERMIT_JOINING,
            source_endpoint: 0,
            destination_endpoint: 0,
            options: 0,
        };
        let message = zdo::permit_joining(self.next_sequence(), seconds);
        // Nobody waits for its tag. It is not that of another message, because
        // it is taken from the same numbers.
        let tag = self.tag.fetch_add(1, Ordering::Relaxed);
        ncp.send_broadcast(ALL_ROUTERS, aps, tag, &message).await?;
        Ok(())
    }

    /// Tell the device `address`, which is at `short`, to leave. Returns whether
    /// it has heard that.
    async fn see_off(&self, address: Eui64, short: u16) -> bool {
        let message = |sequence, _: u16| zdo::leave(sequence, address);
        let letter = super::talk::Letter {
            endpoint: 0,
            profile: 0,
            cluster: zdo::cluster::MGMT_LEAVE,
            message: &message,
        };
        self.tell_once(short, &letter).await
    }

    pub async fn remove(&self, address: Eui64) -> Result<bool, MeshError> {
        if self.with_known(address, |_| ()).is_none() {
            return Err(MeshError::NoDevice);
        }
        let short = self.with_known(address, |known| known.device.short);
        let told = match short {
            Some(short) => self.see_off(address, short).await,
            None => false,
        };
        self.with(|state| {
            if let Some(known) = state.devices.remove(&address) {
                let short = known.device.short;
                state.shorts.remove(&short);
                state.removed.insert(address, Instant::now());
                state.gone.insert(address, None);
                state.tell(&MeshEvent::Removed(address));
            }
        });
        self.save_devices().await?;
        Ok(told)
    }
}

/// Wait until the stick says that its network is as `status` says.
async fn wait_for(callbacks: &mut Receiver<Callback>, status: Status) -> Result<(), MeshError> {
    let waited = timeout(NETWORK, async {
        loop {
            match callbacks.recv().await {
                Some(Callback::StackStatus(now)) if now == status => return Ok(()),
                Some(Callback::Gone(error)) => return Err(error),
                Some(_) => {}
                None => return Err(NcpError::Gone("it is not there any more".to_owned())),
            }
        }
    });
    let late = || NcpError::Gone("its network does not start".to_owned());
    Ok(waited.await.unwrap_or_else(|_| Err(late()))?)
}

/// The channel on which it is quietest, of those that lie between the usual
/// ones of Wi-Fi, and the lowest.
async fn quietest(ncp: &Ncp, callbacks: &mut Receiver<Callback>) -> Result<u8, MeshError> {
    const CHANNELS: [u8; 4] = [15, 20, 25, 11];
    let mask = CHANNELS.iter().fold(0, |mask, channel| mask | 1 << channel);
    if ncp.scan_energy(mask, 3).await.is_err() {
        return Ok(CHANNELS[0]);
    }
    let mut found: Vec<(i8, u8)> = Vec::new();
    let scan = timeout(NETWORK, async {
        loop {
            match callbacks.recv().await {
                Some(Callback::Energy { channel, rssi }) => found.push((rssi, channel)),
                Some(Callback::ScanComplete) => return Ok(()),
                Some(Callback::Gone(error)) => return Err(error),
                Some(_) => {}
                None => return Err(NcpError::Gone("it is not there any more".to_owned())),
            }
        }
    });
    if let Ok(scanned) = scan.await {
        scanned?;
    }
    let quietest = found
        .into_iter()
        .filter(|(_, channel)| CHANNELS.contains(channel))
        .min();
    Ok(quietest.map_or(CHANNELS[0], |(_, channel)| channel))
}

fn random<const N: usize>() -> Result<[u8; N], MeshError> {
    let mut bytes = [0; N];
    getrandom::fill(&mut bytes).map_err(|error| MeshError::NoKey(error.to_string()))?;
    Ok(bytes)
}

/// A PAN id: any number but 0xffff, which stands for all (IEEE 802.15.4).
fn random_id() -> Result<u16, MeshError> {
    Ok(u16::from_le_bytes(random()?) % 0xffff)
}

/// ZCL revision 8, 2.5.12: `status` for the command in `frame`.
fn default_response(frame: &ZclFrame, status: u8) -> ZclFrame {
    let mut answer = ZclFrame::profile_wide(frame.tsn, 0x0b, vec![frame.command_id, status]);
    turn_round(&mut answer, frame);
    answer
}

/// The answer to a device that wants to know whether the hub is there: how often it
/// is to ask, ten minutes and up to five more, which are the defaults (ZCL revision
/// 8, Table 3-142).
fn still_there(frame: &ZclFrame) -> ZclFrame {
    let mut records = Vec::new();
    for id in frame.payload.chunks_exact(2) {
        records.extend_from_slice(id);
        match u16::from_le_bytes([id[0], id[1]]) {
            0x0000 => records.extend([0x00, 0x20, 10]),
            0x0001 => records.extend([0x00, 0x21, 0x2c, 0x01]),
            _ => records.push(0x86),
        }
    }
    let mut answer = ZclFrame::profile_wide(frame.tsn, 0x01, records);
    turn_round(&mut answer, frame);
    answer
}

/// The answer to a question for attributes of the hub: it has none of them
/// (ZCL revision 8, 2.6.3, `UNSUPPORTED_ATTRIBUTE`).
fn nothing_to_read(frame: &ZclFrame) -> ZclFrame {
    let records = frame
        .payload
        .chunks_exact(2)
        .flat_map(|id| [id[0], id[1], 0x86])
        .collect();
    let mut answer = ZclFrame::profile_wide(frame.tsn, 0x01, records);
    turn_round(&mut answer, frame);
    answer
}

const fn turn_round(answer: &mut ZclFrame, question: &ZclFrame) {
    answer.control.disable_default_response = true;
    answer.control.mfr_specific = question.control.mfr_specific;
    answer.mfr_code = question.mfr_code;
    answer.control.direction = match question.control.direction {
        Direction::ClientToServer => Direction::ServerToClient,
        Direction::ServerToClient => Direction::ClientToServer,
    };
}
